use std::path::PathBuf;

use agy_acp::ProxyConfig;

use super::{AppSettings, SandboxMode};
use crate::state::util::{expand_tilde_str, normalize_dir_path};

/// Startup configuration merged from persisted [`AppSettings`] + CLI flag overrides.
#[derive(Debug, Clone)]
pub struct LaunchConfig {
    pub use_mock: bool,
    pub settings: AppSettings,
    pub initial_cwd: PathBuf,
    pub explicit_cwd: bool,
    pub open_file_on_start: Option<PathBuf>,
    pub wire_log_path: Option<PathBuf>,
}

/// Converts a CLI or `.desktop %F` argument (plain path, `~/...`, or `file://...` URI) into a [`PathBuf`].
pub fn parse_cli_path_arg(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
        return PathBuf::from(percent_decode_uri_path(path_part));
    }
    expand_tilde_str(trimmed).unwrap_or_else(|| PathBuf::from(trimmed))
}

fn percent_decode_uri_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl LaunchConfig {
    pub fn from_args<I: IntoIterator<Item = String>>(args: I) -> Self {
        Self::from_args_with_settings(args, AppSettings::load())
    }

    pub(crate) fn from_args_with_settings<I: IntoIterator<Item = String>>(
        args: I,
        mut settings: AppSettings,
    ) -> Self {
        let mut use_mock = false;
        let mut initial_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut explicit_cwd = false;
        let mut open_file_on_start: Option<PathBuf> = None;
        let mut wire_log_path: Option<PathBuf> = None;
        let mut positional_only = false;

        let mut iter = args.into_iter().skip(1);
        while let Some(arg) = iter.next() {
            if !positional_only {
                match arg.as_str() {
                    "--" => {
                        positional_only = true;
                        continue;
                    }
                    "--mock" => {
                        use_mock = true;
                        continue;
                    }
                    "--no-sandbox" => {
                        settings.sandbox_mode = SandboxMode::Disabled;
                        continue;
                    }
                    "--sandbox" => {
                        settings.sandbox_mode = SandboxMode::Enabled;
                        continue;
                    }
                    "--proxy-pool" => {
                        settings.proxy = ProxyConfig::agy_pool();
                        continue;
                    }
                    "--direct" => {
                        settings.proxy = ProxyConfig::direct();
                        continue;
                    }
                    "--system-proxy" => {
                        settings.proxy = ProxyConfig::default();
                        continue;
                    }
                    "--proxy" => {
                        if let Some(url) = iter.next() {
                            settings.proxy = ProxyConfig::manual(url);
                        }
                        continue;
                    }
                    "--cwd" => {
                        if let Some(path) = iter.next() {
                            initial_cwd = parse_cli_path_arg(&path);
                            explicit_cwd = true;
                        }
                        continue;
                    }
                    "--wire-log" => {
                        if let Some(path) = iter.next() {
                            wire_log_path = Some(parse_cli_path_arg(&path));
                        }
                        continue;
                    }
                    s if s.starts_with('-') => continue,
                    _ => {}
                }
            }

            // Positional argument from CLI or `.desktop` `Exec=agy-adwaita %F`
            let candidate = parse_cli_path_arg(&arg);
            if candidate.is_dir() {
                if !explicit_cwd {
                    initial_cwd = candidate;
                    explicit_cwd = true;
                }
            } else if candidate.is_file() {
                let canonical = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                if !explicit_cwd {
                    if let Some(parent) = canonical.parent() {
                        initial_cwd = parent.to_path_buf();
                        explicit_cwd = true;
                    }
                }
                if open_file_on_start.is_none() {
                    open_file_on_start = Some(canonical);
                }
            }
        }

        Self {
            use_mock,
            settings,
            initial_cwd: normalize_dir_path(&initial_cwd),
            explicit_cwd,
            open_file_on_start,
            wire_log_path,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{AppSettings, LaunchConfig, parse_cli_path_arg};

    #[test]
    fn launch_config_handles_desktop_positional_dir_and_file_args() {
        assert_eq!(
            parse_cli_path_arg("file:///tmp/my%20folder/test%20file.rs"),
            PathBuf::from("/tmp/my folder/test file.rs")
        );

        let unique = std::env::temp_dir().join(format!(
            "agy-launch-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&unique);
        let sample_file = unique.join("hello.rs");
        std::fs::write(&sample_file, "fn main() {}\n").unwrap();

        let canon_dir = std::fs::canonicalize(&unique).unwrap();
        let canon_file = std::fs::canonicalize(&sample_file).unwrap();

        // Positional directory argument (`.desktop %F`)
        let cfg_dir = LaunchConfig::from_args_with_settings(
            vec!["agy-adwaita".into(), unique.to_string_lossy().into_owned()],
            AppSettings::default(),
        );
        assert!(cfg_dir.explicit_cwd);
        assert_eq!(cfg_dir.initial_cwd, canon_dir);
        assert!(cfg_dir.open_file_on_start.is_none());

        // Positional `file://` argument sets parent dir as cwd and schedules Preview Pane open
        let cfg_file = LaunchConfig::from_args_with_settings(
            vec![
                "agy-adwaita".into(),
                format!("file://{}", sample_file.display()),
            ],
            AppSettings::default(),
        );
        assert!(cfg_file.explicit_cwd);
        assert_eq!(cfg_file.initial_cwd, canon_dir);
        assert_eq!(cfg_file.open_file_on_start.as_deref(), Some(canon_file.as_path()));

        // Explicit `--cwd` takes precedence over file's parent directory while still opening file
        let other_dir = std::env::temp_dir();
        let cfg_both = LaunchConfig::from_args_with_settings(
            vec![
                "agy-adwaita".into(),
                "--cwd".into(),
                other_dir.to_string_lossy().into_owned(),
                sample_file.to_string_lossy().into_owned(),
            ],
            AppSettings::default(),
        );
        assert!(cfg_both.explicit_cwd);
        assert_eq!(
            cfg_both.initial_cwd,
            std::fs::canonicalize(&other_dir).unwrap_or(other_dir)
        );
        assert_eq!(
            cfg_both.open_file_on_start.as_deref(),
            Some(canon_file.as_path())
        );

        let _ = std::fs::remove_dir_all(&unique);
    }
}
