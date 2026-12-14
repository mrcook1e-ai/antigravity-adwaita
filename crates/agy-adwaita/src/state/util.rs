use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::i18n;

static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Returns `~/.config/agy-adwaita` (respecting `XDG_CONFIG_HOME`).
pub(super) fn app_config_dir() -> Option<PathBuf> {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("agy-adwaita"))
}

/// Returns `~/.local/share/agy-adwaita` (respecting `XDG_DATA_HOME`).
pub(super) fn app_data_dir() -> Option<PathBuf> {
    let base = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".local/share"))
        })?;
    Some(base.join("agy-adwaita"))
}

/// Returns `~/.cache/agy-adwaita` (respecting `XDG_CACHE_HOME`, falling back to temp dir).
pub(super) fn app_cache_dir() -> PathBuf {
    std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("agy-adwaita")
}

/// Atomically writes raw `bytes` to `path` via a unique sibling `.tmp` file.
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("state.json");
    let tmp = path.with_file_name(format!(".{file_name}.{pid}.{seq}.tmp"));
    if let Err(err) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Atomically writes `value` as pretty JSON to `path` via a unique sibling `.tmp` file.
pub(super) fn write_json_atomic<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> std::io::Result<()> {
    let content = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    write_bytes_atomic(path, &content)
}

/// Expands a leading `~` or `~/` against `$HOME` if set.
pub(super) fn expand_tilde_str(raw: &str) -> Option<PathBuf> {
    if raw == "~" || raw.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") {
            let tail = raw.strip_prefix("~/").unwrap_or("");
            return Some(if tail.is_empty() {
                PathBuf::from(home)
            } else {
                PathBuf::from(home).join(tail)
            });
        }
    }
    None
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Strips an optional `file://[localhost]` prefix and percent-decodes UTF-8 escapes
/// (such as `agy acp`'s `/home/user/%D0%9F%D1%80%D0%BE%D0%B5%D0%BA%D1%82%D1%8B/app`)
/// when the raw path does not already exist verbatim on disk.
fn decode_uri_encoded_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (is_file_uri, body) = if let Some(rest) = trimmed.strip_prefix("file://") {
        let path_part = if rest.starts_with("localhost/") {
            &rest["localhost".len()..]
        } else if rest.starts_with('/') {
            rest
        } else {
            let idx = rest.find('/')?;
            &rest[idx..]
        };
        (true, path_part)
    } else {
        (false, trimmed)
    };

    if !is_file_uri && Path::new(body).exists() {
        return None;
    }

    if !body.contains('%') {
        return is_file_uri.then(|| PathBuf::from(body));
    }

    let raw_bytes = body.as_bytes();
    let mut out = Vec::with_capacity(raw_bytes.len());
    let mut changed = is_file_uri;
    let mut i = 0;
    while i < raw_bytes.len() {
        if raw_bytes[i] == b'%'
            && i + 2 < raw_bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(raw_bytes[i + 1]), hex_val(raw_bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            changed = true;
            continue;
        }
        out.push(raw_bytes[i]);
        i += 1;
    }

    if !changed {
        return None;
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded.is_empty() || decoded.contains('\0') {
        return None;
    }
    Some(PathBuf::from(decoded))
}

/// Normalizes a session `cwd` reported by an ACP server (decoding `file://` URIs and
/// percent-encoded UTF-8 paths returned by `agy acp` for non-ASCII / space-containing dirs).
pub fn decode_acp_cwd(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::new();
    }
    let decoded = decode_uri_encoded_path(trimmed).unwrap_or_else(|| PathBuf::from(trimmed));
    normalize_dir_path(&decoded)
}

pub fn normalize_dir_path(path: &Path) -> PathBuf {
    let expanded = path
        .to_str()
        .and_then(|s| expand_tilde_str(s).or_else(|| decode_uri_encoded_path(s)))
        .unwrap_or_else(|| path.to_path_buf());
    std::fs::canonicalize(&expanded).unwrap_or(expanded)
}

/// Short human-friendly folder display name (e.g. `agy-adwaita`).
pub fn folder_display_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Formats path with `~` prefix when inside `$HOME`.
pub fn compact_path(path: &Path) -> String {
    if let Ok(home) = std::env::var("HOME") {
        if let Ok(stripped) = path.strip_prefix(&home) {
            if stripped.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", stripped.display());
        }
    }
    path.display().to_string()
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

/// Formats token counts compactly (`850` -> `"850"`, `10424` -> `"10.4k"`, `1048576` -> `"1.0M"`).
pub fn format_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 10_000 {
        format!("{:.1}k", count as f64 / 1_000.0)
    } else if count >= 1_000 {
        format!("{:.2}k", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Formats integer token counts with thin space thousands separators (`142850` -> `"142 850"`).
pub fn format_number_spaced(count: u64) -> String {
    let s = count.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push('\u{2009}');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn current_unix_iso() -> String {
    format!("unix:{}", current_unix_secs())
}

/// Parses an ISO-8601 / RFC-3339 timestamp (or internal `unix:<secs>`) into Unix seconds.
pub fn parse_iso_to_unix(input: &str) -> Option<i64> {
    let s = input.trim();
    if let Some(raw_secs) = s.strip_prefix("unix:") {
        return raw_secs.parse::<i64>().ok();
    }
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }

    // Parse optional fractional seconds and timezone offset (`Z` or `+HH:MM` / `-HH:MM`)
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        rest = &after_dot[digits..];
    }
    let tz_offset_secs: i64 = if rest.is_empty() || rest.eq_ignore_ascii_case("z") {
        0
    } else if (rest.starts_with('+') || rest.starts_with('-')) && rest.len() >= 6 {
        let sign: i64 = if rest.starts_with('+') { 1 } else { -1 };
        let tz_h: i64 = rest.get(1..3)?.parse().ok()?;
        let tz_m: i64 = rest.get(4..6)?.parse().ok()?;
        sign * (tz_h * 3600 + tz_m * 60)
    } else {
        0
    };

    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec - tz_offset_secs)
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Formats an ISO-8601 timestamp into a localized compact relative label (`just now`, `5m ago`, `2h ago`, `3d ago`).
pub fn format_relative_iso(ts: &str) -> Option<String> {
    let then = parse_iso_to_unix(ts)?;
    Some(format_relative_delta(current_unix_secs().saturating_sub(then)))
}

pub fn format_relative_delta_for(lang: i18n::Lang, delta_secs: i64) -> String {
    let secs = delta_secs.max(0);
    if secs < 90 {
        i18n::t_for(lang, "common.time.just_now").to_string()
    } else if secs < 3_600 {
        let n = (secs / 60).to_string();
        i18n::tf_for(lang, "common.time.minutes_ago", &[("n", &n)])
    } else if secs < 86_400 {
        let n = (secs / 3_600).to_string();
        i18n::tf_for(lang, "common.time.hours_ago", &[("n", &n)])
    } else if secs < 86_400 * 14 {
        let n = (secs / 86_400).to_string();
        i18n::tf_for(lang, "common.time.days_ago", &[("n", &n)])
    } else if secs < 86_400 * 60 {
        let n = (secs / (86_400 * 7)).to_string();
        i18n::tf_for(lang, "common.time.weeks_ago", &[("n", &n)])
    } else {
        let n = (secs / (86_400 * 30)).to_string();
        i18n::tf_for(lang, "common.time.months_ago", &[("n", &n)])
    }
}

pub fn format_relative_delta(delta_secs: i64) -> String {
    format_relative_delta_for(i18n::current_lang(), delta_secs)
}

#[cfg(test)]
mod tests {
    use crate::i18n::Lang;

    use super::{
        decode_acp_cwd, format_relative_delta, format_relative_delta_for, parse_iso_to_unix,
    };

    #[test]
    fn decodes_percent_encoded_cyrillic_and_file_uri_acp_cwds() {
        assert_eq!(
            decode_acp_cwd("/home/user/%D0%9F%D1%80%D0%BE%D0%B5%D0%BA%D1%82%D1%8B/telegram-adwaita"),
            std::path::PathBuf::from("/home/user/Проекты/telegram-adwaita")
        );
        assert_eq!(
            decode_acp_cwd("file:///home/user/%D0%9F%D1%80%D0%BE%D0%B5%D0%BA%D1%82%D1%8B/My%20App"),
            std::path::PathBuf::from("/home/user/Проекты/My App")
        );
        assert_eq!(
            decode_acp_cwd("file://localhost/tmp/demo%20dir"),
            std::path::PathBuf::from("/tmp/demo dir")
        );
        // Invalid UTF-8 escape falls back gracefully without panicking.
        assert_eq!(
            decode_acp_cwd("/tmp/nonexistent-%FF%FE-dir"),
            std::path::PathBuf::from("/tmp/nonexistent-%FF%FE-dir")
        );
    }

    #[test]
    fn parses_rfc3339_and_formats_relative_time() {
        assert_eq!(parse_iso_to_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso_to_unix("2026-12-08T14:00:00+03:00"),
            parse_iso_to_unix("2026-12-08T11:00:00.500Z")
        );

        // Default test language is deterministic English.
        assert_eq!(format_relative_delta(20), "just now");
        assert_eq!(format_relative_delta(300), "5m ago");
        assert_eq!(format_relative_delta(7_200), "2h ago");
        assert_eq!(format_relative_delta(86_400 * 3), "3d ago");
        assert_eq!(format_relative_delta(86_400 * 21), "3w ago");
        assert_eq!(format_relative_delta(86_400 * 90), "3mo ago");

        // Verify all 3 languages deterministically without mutating global ACTIVE_LANG.
        assert_eq!(format_relative_delta_for(Lang::En, 20), "just now");
        assert_eq!(format_relative_delta_for(Lang::En, 300), "5m ago");
        assert_eq!(format_relative_delta_for(Lang::En, 7_200), "2h ago");
        assert_eq!(format_relative_delta_for(Lang::En, 86_400 * 3), "3d ago");
        assert_eq!(format_relative_delta_for(Lang::En, 86_400 * 21), "3w ago");
        assert_eq!(format_relative_delta_for(Lang::En, 86_400 * 90), "3mo ago");

        assert_eq!(format_relative_delta_for(Lang::Ru, 20), "только что");
        assert_eq!(format_relative_delta_for(Lang::Ru, 300), "5м назад");
        assert_eq!(format_relative_delta_for(Lang::Ru, 7_200), "2ч назад");
        assert_eq!(format_relative_delta_for(Lang::Ru, 86_400 * 3), "3д назад");
        assert_eq!(format_relative_delta_for(Lang::Ru, 86_400 * 21), "3н назад");
        assert_eq!(format_relative_delta_for(Lang::Ru, 86_400 * 90), "3 мес назад");

        assert_eq!(format_relative_delta_for(Lang::ZhCn, 20), "刚刚");
        assert_eq!(format_relative_delta_for(Lang::ZhCn, 300), "5 分钟前");
        assert_eq!(format_relative_delta_for(Lang::ZhCn, 7_200), "2 小时前");
        assert_eq!(format_relative_delta_for(Lang::ZhCn, 86_400 * 3), "3 天前");
        assert_eq!(format_relative_delta_for(Lang::ZhCn, 86_400 * 21), "3 周前");
        assert_eq!(format_relative_delta_for(Lang::ZhCn, 86_400 * 90), "3 个月前");
    }

    #[test]
    fn write_bytes_atomic_is_safe_under_concurrent_writes() {
        let dir = std::env::temp_dir().join(format!(
            "agy_atomic_bytes_test_{}_{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("config.json");

        std::thread::scope(|s| {
            for tid in 0..8usize {
                let p = &target;
                s.spawn(move || {
                    for iter in 0..40usize {
                        let payload = format!(r#"{{"thread":{tid},"iter":{iter}}}"#);
                        super::write_bytes_atomic(p, payload.as_bytes()).unwrap();
                    }
                });
            }
        });

        let final_raw = std::fs::read_to_string(&target).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&final_raw).unwrap();
        assert_eq!(parsed.get("iter").and_then(|v| v.as_u64()), Some(39));

        // Ensure no leftover sibling `.tmp` files remain after completion.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
