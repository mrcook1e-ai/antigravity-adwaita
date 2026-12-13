use std::fmt::{self, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ROTATED_FILES: usize = 2;

static INSTALLED: OnceLock<()> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFilter {
    default_level: Level,
    directives: Vec<(String, Level)>,
}

impl LogFilter {
    pub fn parse(spec: &str, fallback: Level) -> Self {
        let mut default_level = fallback;
        let mut directives = Vec::new();

        for raw in spec.split(',') {
            let part = raw.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((target, lvl)) = part.split_once('=') {
                let target = target.trim();
                if !target.is_empty()
                    && let Some(level) = parse_level(lvl.trim())
                {
                    directives.push((target.to_string(), level));
                }
            } else if let Some(level) = parse_level(part) {
                default_level = level;
            }
        }

        // Longest target prefix wins for specificity.
        directives.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

        Self {
            default_level,
            directives,
        }
    }

    pub fn enabled(&self, target: &str, level: &Level) -> bool {
        let max_level = self
            .directives
            .iter()
            .find(|(prefix, _)| {
                target == prefix
                    || target
                        .strip_prefix(prefix.as_str())
                        .is_some_and(|rest| rest.starts_with("::"))
            })
            .map(|(_, lvl)| *lvl)
            .unwrap_or(self.default_level);

        *level <= max_level
    }
}

fn parse_level(s: &str) -> Option<Level> {
    match s.to_ascii_lowercase().as_str() {
        "error" => Some(Level::ERROR),
        "warn" | "warning" => Some(Level::WARN),
        "info" => Some(Level::INFO),
        "debug" => Some(Level::DEBUG),
        "trace" => Some(Level::TRACE),
        _ => None,
    }
}

pub fn app_log_path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("agy-adwaita").join("app.log")
}

/// Installs the global file + optional stderr `tracing` subscriber once.
pub fn init() {
    INSTALLED.get_or_init(|| {
        let env_spec = std::env::var("AGY_LOG")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("RUST_LOG")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });

        let mirror_stderr = env_spec.is_some();
        let filter = match env_spec {
            Some(spec) => LogFilter::parse(&spec, Level::INFO),
            None => LogFilter::parse("info", Level::INFO),
        };

        let subscriber = FileTracingSubscriber::new(
            app_log_path(),
            MAX_LOG_BYTES,
            MAX_ROTATED_FILES,
            filter,
            mirror_stderr,
        );
        let _ = tracing::subscriber::set_global_default(subscriber);
    });
}

#[derive(Default)]
struct LogWriterState {
    dir_created: bool,
    file: Option<File>,
    current_bytes: u64,
}

struct FileTracingSubscriber {
    path: PathBuf,
    max_bytes: u64,
    max_backups: usize,
    filter: LogFilter,
    mirror_stderr: bool,
    write_lock: Mutex<LogWriterState>,
    next_span_id: AtomicU64,
}

impl FileTracingSubscriber {
    fn new(
        path: PathBuf,
        max_bytes: u64,
        max_backups: usize,
        filter: LogFilter,
        mirror_stderr: bool,
    ) -> Self {
        Self {
            path,
            max_bytes,
            max_backups,
            filter,
            mirror_stderr,
            write_lock: Mutex::new(LogWriterState::default()),
            next_span_id: AtomicU64::new(1),
        }
    }

    fn write_line(&self, line: &str) {
        if self.mirror_stderr {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(line.as_bytes());
        }

        let Ok(mut state) = self.write_lock.lock() else {
            return;
        };

        if !state.dir_created {
            if let Some(parent) = self.path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            state.dir_created = true;
        }

        if state.file.is_some() && state.current_bytes >= self.max_bytes {
            state.file.take();
            let _ = rotate_if_needed(&self.path, self.max_bytes, self.max_backups);
            state.current_bytes = 0;
        }

        if state.file.is_none() {
            let _ = rotate_if_needed(&self.path, self.max_bytes, self.max_backups);
            let existing_len = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
            match OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
            {
                Ok(file) => {
                    state.file = Some(file);
                    state.current_bytes = existing_len;
                }
                Err(_) => return,
            }
        }

        let bytes = line.as_bytes();
        if let Some(file) = state.file.as_mut() {
            if file.write_all(bytes).is_ok() {
                state.current_bytes = state.current_bytes.saturating_add(bytes.len() as u64);
            } else {
                // Reopen cleanly on the next event if write failed.
                state.file.take();
            }
        }
    }
}

impl Subscriber for FileTracingSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.filter.enabled(metadata.target(), metadata.level())
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span_id.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        if !self.enabled(meta) {
            return;
        }

        let mut visitor = FieldFormatter::default();
        event.record(&mut visitor);

        let ts = format_utc_timestamp(SystemTime::now());
        let mut line = String::with_capacity(128);
        let _ = write!(line, "{ts} {:<5} {}", meta.level(), meta.target());
        if let Some(msg) = visitor.message {
            let _ = write!(line, ": {msg}");
        }
        if !visitor.fields.is_empty() {
            let _ = write!(line, " {{{}}}", visitor.fields);
        }
        line.push('\n');

        self.write_line(&line);
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[derive(Default)]
struct FieldFormatter {
    message: Option<String>,
    fields: String,
}

impl FieldFormatter {
    fn push_kv(&mut self, name: &str, value: fmt::Arguments<'_>) {
        if name == "message" {
            let mut s = String::new();
            let _ = s.write_fmt(value);
            self.message = Some(s);
            return;
        }
        if !self.fields.is_empty() {
            self.fields.push_str(", ");
        }
        let _ = write!(self.fields, "{name}={value}");
    }
}

impl Visit for FieldFormatter {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.push_kv(field.name(), format_args!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.push_kv(field.name(), format_args!("{value:?}"));
        }
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.push_kv(field.name(), format_args!("{value}"));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.push_kv(field.name(), format_args!("{value}"));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.push_kv(field.name(), format_args!("{value}"));
    }
}

pub fn rotate_if_needed(path: &Path, max_bytes: u64, max_backups: usize) -> std::io::Result<()> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(());
    };
    if meta.len() < max_bytes {
        return Ok(());
    }

    if max_backups == 0 {
        let _ = fs::remove_file(path);
        return Ok(());
    }

    for idx in (1..=max_backups).rev() {
        let dst = rotated_path(path, idx);
        if idx == max_backups {
            let _ = fs::remove_file(&dst);
        }
        let src = if idx == 1 {
            path.to_path_buf()
        } else {
            rotated_path(path, idx - 1)
        };
        if src.exists() {
            let _ = fs::rename(&src, &dst);
        }
    }
    Ok(())
}

fn rotated_path(path: &Path, idx: usize) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".{idx}"));
    PathBuf::from(os)
}

/// Formats `SystemTime` as `YYYY-MM-DDTHH:MM:SS.mmmZ` using Howard Hinnant's civil calendar algorithm.
pub fn format_utc_timestamp(now: SystemTime) -> String {
    let dur = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();

    let days = (total_secs / 86_400) as i64;
    let sod = total_secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;

    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn parses_log_filter_directives_and_specificity() {
        let f = LogFilter::parse("warn,agy_acp=debug,agy_acp::rpc=trace", Level::INFO);
        assert!(f.enabled("other_crate", &Level::WARN));
        assert!(!f.enabled("other_crate", &Level::INFO));
        assert!(f.enabled("agy_acp::client", &Level::DEBUG));
        assert!(!f.enabled("agy_acp::client", &Level::TRACE));
        assert!(f.enabled("agy_acp::rpc", &Level::TRACE));
        // Prefix boundary check: `agy_acp_extra` must not match `agy_acp`.
        assert!(!f.enabled("agy_acp_extra", &Level::DEBUG));
    }

    #[test]
    fn formats_utc_timestamps_accurately() {
        assert_eq!(format_utc_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        // 2024-02-29T12:34:56.789Z (leap day)
        let secs = 1_709_210_096;
        let t = UNIX_EPOCH + Duration::new(secs, 789_000_000);
        assert_eq!(format_utc_timestamp(t), "2024-02-29T12:34:56.789Z");
    }

    #[test]
    fn rotates_log_files_and_captures_tracing_events() {
        let dir = std::env::temp_dir().join(format!("agy-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log_path = dir.join("app.log");

        let sub = FileTracingSubscriber::new(
            log_path.clone(),
            64,
            2,
            LogFilter::parse("debug", Level::INFO),
            false,
        );

        tracing::subscriber::with_default(sub, || {
            tracing::info!(session_id = "s-1", "first log line with enough bytes to trigger rotation");
            tracing::debug!(attempt = 2u64, "second log line after rotation");
            tracing::warn!("third log line after second rotation");
        });

        let current = fs::read_to_string(&log_path).expect("current log file exists");
        assert!(current.contains("third log line"), "got: {current}");
        assert!(rotated_path(&log_path, 1).exists());
        assert!(rotated_path(&log_path, 2).exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
