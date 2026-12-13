#![cfg_attr(not(feature = "preview-webkit"), allow(dead_code))]

#[cfg(feature = "preview-webkit")]
use std::cell::RefCell;
#[cfg(feature = "preview-webkit")]
use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
#[cfg(feature = "preview-webkit")]
use gtk::gio;
use libadwaita as adw;
#[cfg(feature = "preview-webkit")]
use webkit6::prelude::*;

use crate::i18n;
#[cfg(not(feature = "preview-webkit"))]
use crate::state::compact_path;
use crate::state::PreviewItem;

#[cfg(not(feature = "preview-webkit"))]
use super::super::build_empty_placeholder;
use super::super::{PreviewEvent, PreviewEventHandler, PreviewPane, emit_preview_event};
use super::editor::EditableTabHandle;
#[cfg(not(feature = "preview-webkit"))]
use super::render::append_readonly_source_view;
use super::search::SearchBarHandle;

#[cfg(feature = "preview-webkit")]
const MAX_CONSOLE_ENTRIES: usize = 500;
#[cfg(feature = "preview-webkit")]
const TABLET_VIEWPORT_WIDTH: i32 = 768;
#[cfg(feature = "preview-webkit")]
const MOBILE_VIEWPORT_WIDTH: i32 = 390;

#[cfg(feature = "preview-webkit")]
const AGY_CONSOLE_USER_SCRIPT: &str = r#"(() => {
    if (window.__agyConsoleInstalled) return;
    window.__agyConsoleInstalled = true;

    const MAX_LEN = 4000;
    const truncate = (s) => (s.length > MAX_LEN ? s.slice(0, MAX_LEN) + '…' : s);

    const serializeArg = (arg) => {
        if (typeof arg === 'string') return arg;
        if (arg instanceof Error) {
            return arg.stack || (arg.name + ': ' + arg.message);
        }
        if (arg === undefined) return 'undefined';
        if (arg === null) return 'null';
        if (typeof arg === 'symbol' || typeof arg === 'function') return String(arg);
        try {
            const json = JSON.stringify(arg);
            return json === undefined ? String(arg) : json;
        } catch (_e) {
            return String(arg);
        }
    };

    const post = (level, message, source, line, col) => {
        try {
            const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.agyConsole;
            if (!handler) return;
            handler.postMessage(JSON.stringify({
                level: String(level || 'log'),
                message: truncate(String(message || '')),
                source: source ? String(source) : null,
                line: typeof line === 'number' && line > 0 ? line : null,
                col: typeof col === 'number' && col > 0 ? col : null
            }));
        } catch (_e) {}
    };

    const wrapConsole = (method, level) => {
        const orig = console[method] ? console[method].bind(console) : null;
        console[method] = (...args) => {
            try {
                const msg = args.map(serializeArg).join(' ');
                post(level, msg, null, null, null);
            } catch (_e) {}
            if (orig) orig(...args);
        };
    };

    wrapConsole('log', 'log');
    wrapConsole('debug', 'log');
    wrapConsole('info', 'info');
    wrapConsole('warn', 'warn');
    wrapConsole('error', 'error');

    window.addEventListener('error', (event) => {
        if (event && event.target && event.target !== window) {
            const el = event.target;
            const tag = el.tagName ? el.tagName.toLowerCase() : 'resource';
            const url = el.src || el.href || '';
            post('error', 'Failed to load <' + tag + '>' + (url ? ': ' + url : ''), url || null, null, null);
            return;
        }
        const msg = (event && event.error && event.error.stack)
            ? event.error.stack
            : (event && event.message ? event.message : 'Uncaught script error');
        post('error', msg, event && event.filename, event && event.lineno, event && event.colno);
    }, true);

    window.addEventListener('unhandledrejection', (event) => {
        const reason = event ? event.reason : undefined;
        const msg = 'Unhandled Promise rejection: ' + serializeArg(reason);
        post('error', msg, null, null, null);
    });
})();"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::preview_pane) enum ConsoleLevel {
    Log,
    Info,
    Warn,
    Error,
}

impl ConsoleLevel {
    fn from_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "info" => Self::Info,
            "warn" | "warning" => Self::Warn,
            "error" | "err" => Self::Error,
            _ => Self::Log,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Log => "LOG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }

    fn is_problem(self) -> bool {
        matches!(self, Self::Warn | Self::Error)
    }

    #[cfg(feature = "preview-webkit")]
    fn css_class(self) -> &'static str {
        match self {
            Self::Log => "web-console-level-log",
            Self::Info => "web-console-level-info",
            Self::Warn => "web-console-level-warn",
            Self::Error => "web-console-level-error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::preview_pane) struct ConsoleLogEntry {
    pub level: ConsoleLevel,
    pub message: String,
    pub source: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

/// Returns `true` if `path` has an `.html` or `.htm` extension (case-insensitive).
pub(in crate::ui::preview_pane) fn is_html_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

/// Normalizes user-entered preview URLs.
///
/// Allows `http://`, `https://`, `file://`, and `about:blank`; auto-prepends `http://` for local
/// dev hosts (`localhost`, `127.0.0.1`, `[::1]` with optional `:port` and path); rejects empty
/// strings, whitespace-containing values, and dangerous schemes like `javascript:` / `vbscript:`.
pub(in crate::ui::preview_pane) fn normalize_preview_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }

    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Some("about:blank".to_string());
    }

    if let Some((scheme, rest)) = split_http_scheme(trimmed) {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        parse_host_and_port(authority)?;
        return Some(format!("{scheme}://{rest}"));
    }

    if let Some(rest) = strip_ascii_prefix(trimmed, "file://") {
        if rest.starts_with('/') || strip_ascii_prefix(rest, "localhost/").is_some() {
            return Some(format!("file://{rest}"));
        }
        return None;
    }

    normalize_bare_local_host(trimmed)
}

/// Pure security sandbox check for frame navigations inside the isolated preview.
///
/// - Always allows `about:blank`, `about:srcdoc`, `data:`, `blob:`, and loopback `http(s)://`
///   origins (`localhost`, `127.0.0.1`, `[::1]`).
/// - For `file://`: percent-decodes the path, normalizes `..`/`.` and symlinks, and allows ONLY
///   when contained inside `allowed_root`.
/// - Rejects external `http(s)://` sites and all other schemes (`javascript:`, `ftp:`, etc.).
pub(in crate::ui::preview_pane) fn is_allowed_policy_uri(
    uri: &str,
    allowed_root: Option<&Path>,
) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower == "about:blank"
        || lower.starts_with("about:blank#")
        || lower == "about:srcdoc"
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
    {
        return true;
    }

    if let Some(host) = extract_http_host(trimmed) {
        return is_loopback_host(&host);
    }

    if lower.starts_with("file://") {
        let Some(root) = allowed_root else {
            return false;
        };
        let Some(target_path) = decode_file_uri(trimmed) else {
            return false;
        };
        let norm_target = normalize_for_containment(&target_path);
        let norm_root = normalize_for_containment(root);
        return norm_target.starts_with(&norm_root);
    }

    false
}

/// Parses JSON emitted by the injected `agyConsole` `UserScript`.
pub(in crate::ui::preview_pane) fn parse_console_message_json(raw: &str) -> Option<ConsoleLogEntry> {
    let val: serde_json::Value = serde_json::from_str(raw.trim()).ok()?;
    let obj = val.as_object()?;
    let level = obj
        .get("level")
        .and_then(|v| v.as_str())
        .map(ConsoleLevel::from_str)
        .unwrap_or(ConsoleLevel::Log);
    let message = obj
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let source = obj
        .get("source")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let line = obj
        .get("line")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let col = obj
        .get("col")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);

    Some(ConsoleLogEntry {
        level,
        message,
        source,
        line,
        col,
    })
}

/// Formats captured console entries for attaching to the chat prompt.
///
/// Prefers `warn`/`error` entries; if none are present, falls back to captured `log`/`info`
/// entries; returns `None` if no console entries exist.
pub(in crate::ui::preview_pane) fn format_console_entries_for_chat(
    entries: &[ConsoleLogEntry],
) -> Option<String> {
    if entries.is_empty() {
        return None;
    }

    let problems: Vec<&ConsoleLogEntry> = entries
        .iter()
        .filter(|e| e.level.is_problem())
        .collect();
    let (selected, header): (Vec<&ConsoleLogEntry>, Option<&str>) = if problems.is_empty() {
        (
            entries.iter().collect(),
            Some(i18n::t("preview.web.no_errors_prefix")),
        )
    } else {
        (problems, None)
    };

    let mut lines = Vec::with_capacity(selected.len() + usize::from(header.is_some()));
    if let Some(h) = header {
        lines.push(h.to_string());
    }
    for entry in selected {
        lines.push(format_single_console_line(entry));
    }
    Some(lines.join("\n"))
}

fn format_single_console_line(entry: &ConsoleLogEntry) -> String {
    let loc = match (&entry.source, entry.line, entry.col) {
        (Some(src), Some(l), Some(c)) => format!(" ({src}:{l}:{c})"),
        (Some(src), Some(l), None) => format!(" ({src}:{l})"),
        (Some(src), None, _) => format!(" ({src})"),
        (None, Some(l), Some(c)) => i18n::tf(
            "preview.web.console_line_col",
            &[("line", &l.to_string()), ("col", &c.to_string())],
        ),
        (None, Some(l), None) => {
            i18n::tf("preview.web.console_line", &[("line", &l.to_string())])
        }
        (None, None, _) => String::new(),
    };
    format!("[{}] {}{loc}", entry.level.tag(), entry.message)
}

#[cfg(feature = "preview-webkit")]
fn count_console_errors(entries: &VecDeque<ConsoleLogEntry>) -> usize {
    entries
        .iter()
        .filter(|e| matches!(e.level, ConsoleLevel::Error))
        .count()
}

fn strip_ascii_prefix<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let pb = prefix.as_bytes();
    let ib = input.as_bytes();
    if ib.get(..pb.len()).is_some_and(|head| head.eq_ignore_ascii_case(pb)) {
        // SAFETY: `pb` is pure ASCII so `pb.len()` is guaranteed to be a UTF-8 char boundary.
        Some(&input[pb.len()..])
    } else {
        None
    }
}

fn split_http_scheme(uri: &str) -> Option<(&'static str, &str)> {
    if let Some(rest) = strip_ascii_prefix(uri, "http://") {
        Some(("http", rest))
    } else if let Some(rest) = strip_ascii_prefix(uri, "https://") {
        Some(("https", rest))
    } else {
        None
    }
}

fn parse_host_and_port(authority: &str) -> Option<(String, Option<u16>)> {
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let close_idx = after_open.find(']')?;
        let inner = &after_open[..close_idx];
        if inner.is_empty()
            || !inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        let host = format!("[{}]", inner.to_ascii_lowercase());
        let tail = &after_open[close_idx + 1..];
        let port = if tail.is_empty() {
            None
        } else if let Some(port_str) = tail.strip_prefix(':') {
            Some(parse_valid_port(port_str)?)
        } else {
            return None;
        };
        return Some((host, port));
    }

    if let Some((host, port_str)) = authority.split_once(':') {
        if host.is_empty() || port_str.contains(':') || !is_valid_host_chars(host) {
            return None;
        }
        let port = parse_valid_port(port_str)?;
        Some((host.to_ascii_lowercase(), Some(port)))
    } else if is_valid_host_chars(authority) {
        Some((authority.to_ascii_lowercase(), None))
    } else {
        None
    }
}

fn parse_valid_port(raw: &str) -> Option<u16> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u16>().ok().filter(|&p| p > 0)
}

fn is_valid_host_chars(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

fn normalize_bare_local_host(trimmed: &str) -> Option<String> {
    let authority_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
    let (authority, suffix) = trimmed.split_at(authority_end);
    let (host, port) = parse_host_and_port(authority)?;
    if !is_loopback_host(&host) {
        return None;
    }
    Some(match port {
        Some(p) => format!("http://{host}:{p}{suffix}"),
        None => format!("http://{host}{suffix}"),
    })
}

fn extract_http_host(uri: &str) -> Option<String> {
    let (_scheme, rest) = split_http_scheme(uri)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let (host, _port) = parse_host_and_port(authority)?;
    Some(host)
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

#[cfg(feature = "preview-webkit")]
fn is_same_explicit_host(uri: &str, explicit_host: Option<&str>) -> bool {
    fn strip_www(h: &str) -> &str {
        h.strip_prefix("www.").unwrap_or(h)
    }
    let Some(expected) = explicit_host else {
        return false;
    };
    let Some(actual) = extract_http_host(uri) else {
        return false;
    };
    actual == expected || strip_www(&actual) == strip_www(expected)
}

fn decode_file_uri(uri: &str) -> Option<PathBuf> {
    let rest = strip_ascii_prefix(uri, "file://")?;
    let raw_path = if rest.starts_with('/') {
        rest
    } else if let Some(after_host) = strip_ascii_prefix(rest, "localhost")
        && after_host.starts_with('/')
    {
        after_host
    } else {
        return None;
    };
    let before_query = raw_path.split(['?', '#']).next().unwrap_or(raw_path);
    let decoded_bytes = percent_decode_bytes(before_query);
    if decoded_bytes.contains(&0) {
        return None;
    }
    let decoded_str = String::from_utf8(decoded_bytes).ok()?;
    if !decoded_str.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(decoded_str))
}

fn percent_decode_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

fn normalize_for_containment(path: &Path) -> PathBuf {
    let lexical = normalize_lexical(path);
    if let Ok(canon) = std::fs::canonicalize(&lexical) {
        return canon;
    }
    let mut ancestor = lexical.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while let Some(parent) = ancestor.parent() {
        if let Some(name) = ancestor.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            let mut full = canon_parent;
            for seg in tail.into_iter().rev() {
                full.push(seg);
            }
            return full;
        }
        ancestor = parent;
    }
    lexical
}

fn resolve_allowed_root(html_path: Option<&Path>, workspace_cwd: Option<&Path>) -> Option<PathBuf> {
    match (html_path, workspace_cwd) {
        (Some(p), Some(ws)) => {
            let parent = p.parent().unwrap_or(p);
            let norm_parent = normalize_for_containment(parent);
            let norm_ws = normalize_for_containment(ws);
            if norm_parent.starts_with(&norm_ws) {
                Some(ws.to_path_buf())
            } else {
                Some(parent.to_path_buf())
            }
        }
        (Some(p), None) => Some(p.parent().unwrap_or(p).to_path_buf()),
        (None, Some(ws)) => Some(ws.to_path_buf()),
        (None, None) => None,
    }
}

#[cfg(feature = "preview-webkit")]
fn path_to_file_uri(path: &Path, is_dir: bool) -> String {
    let abs = if path.is_absolute() {
        normalize_lexical(path)
    } else if let Ok(cwd) = std::env::current_dir() {
        normalize_lexical(&cwd.join(path))
    } else {
        path.to_path_buf()
    };
    let raw = abs.to_string_lossy();
    let mut uri = String::from("file://");
    for &b in raw.as_bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if safe {
            uri.push(b as char);
        } else {
            uri.push('%');
            uri.push(hex_upper(b >> 4));
            uri.push(hex_upper(b & 0x0f));
        }
    }
    if is_dir && !uri.ends_with('/') {
        uri.push('/');
    }
    uri
}

#[cfg(feature = "preview-webkit")]
fn hex_upper(v: u8) -> char {
    match v {
        0..=9 => (b'0' + v) as char,
        _ => (b'A' + (v - 10)) as char,
    }
}

/// Builds the isolated `WebKitGTK6` Web Preview (or native fallback when `preview-webkit` is off).
pub(in crate::ui::preview_pane) fn build_web_preview_view(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    url: Option<&str>,
    html_path: Option<&Path>,
    workspace_cwd: Option<&Path>,
    event_handler: &PreviewEventHandler,
) {
    let allowed_root = resolve_allowed_root(html_path, workspace_cwd);
    let initial_target = resolve_initial_web_target(url, html_path);

    #[cfg(feature = "preview-webkit")]
    {
        build_webkit_preview_ui(
            container,
            meta_bar,
            initial_target,
            allowed_root,
            None,
            event_handler,
        );
    }

    #[cfg(not(feature = "preview-webkit"))]
    {
        let _ = allowed_root;
        build_fallback_web_preview(container, meta_bar, initial_target, html_path, event_handler);
    }
}

/// Builds a live **Просмотр ↔ Код** preview for local `.html` / `.htm` files.
pub(in crate::ui::preview_pane) fn build_html_file_preview(
    pane: &PreviewPane,
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    page: &adw::TabPage,
    item: &PreviewItem,
    path: &Path,
    content: &str,
    workspace_cwd: Option<&Path>,
) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
    let mode_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch"])
        .build();
    let view_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.common.preview"))
        .active(true)
        .focus_on_click(false)
        .tooltip_text(i18n::t("preview.web.html_preview_tip"))
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let code_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.common.code"))
        .focus_on_click(false)
        .tooltip_text(i18n::t("preview.web.html_code_tip"))
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    code_toggle.set_group(Some(&view_toggle));
    mode_box.append(&view_toggle);
    mode_box.append(&code_toggle);
    meta_bar.append(&mode_box);

    let code_actions_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    meta_bar.append(&code_actions_box);

    let code_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();
    let built = super::editor::build_editable_file_view(
        pane,
        &code_host,
        &code_actions_box,
        page,
        item,
        path,
        content,
    );

    let preview_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(120)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&preview_host, Some("rendered"));
    stack.add_named(&code_host, Some("code"));
    stack.set_visible_child_name("rendered");
    container.append(&stack);

    #[cfg(feature = "preview-webkit")]
    let live_reload_cb: Option<Rc<dyn Fn()>> = {
        let allowed_root = resolve_allowed_root(Some(path), workspace_cwd);
        let base_dir = path.parent().unwrap_or(path);
        let base_uri = path_to_file_uri(base_dir, true);
        let ed_for_render = built.editor.clone();
        let preview_meta = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-sub-bar", "web-preview-file-bar"])
            .build();
        preview_meta.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.web.html_preview_title"))
                .halign(gtk::Align::Start)
                .hexpand(true)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        preview_host.append(&preview_meta);

        let web_view = build_webkit_preview_ui(
            &preview_host,
            &preview_meta,
            InitialWebTarget::Html {
                html: content.to_string(),
                base_uri: base_uri.clone(),
                display_uri: path_to_file_uri(path, false),
            },
            allowed_root,
            Some(Rc::new(move || ed_for_render.current_text())),
            &pane.event_handler,
        );
        let ed = built.editor.clone();
        Some(Rc::new(move || {
            let live_html = ed.current_text();
            web_view.load_html(&live_html, Some(&base_uri));
        }))
    };

    #[cfg(not(feature = "preview-webkit"))]
    let live_reload_cb: Option<Rc<dyn Fn()>> = {
        let _ = workspace_cwd;
        let preview_meta = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-sub-bar", "web-preview-file-bar"])
            .build();
        preview_host.append(&preview_meta);
        build_fallback_html_file_preview(
            &preview_host,
            &preview_meta,
            path,
            &code_toggle,
            &pane.event_handler,
        );
        None
    };

    // Switch to Code mode automatically if Ctrl+F opens the inline search bar.
    {
        let ct = code_toggle.clone();
        built.search.revealer.connect_reveal_child_notify(move |rev| {
            if rev.reveals_child() && !ct.is_active() {
                ct.set_active(true);
            }
        });
    }

    {
        let stack_ref = stack.clone();
        let actions_ref = code_actions_box.clone();
        let search_ref = built.search.clone();
        let reload_opt = live_reload_cb;
        code_toggle.connect_toggled(move |btn| {
            let in_code = btn.is_active();
            actions_ref.set_visible(in_code);
            if in_code {
                stack_ref.set_visible_child_name("code");
            } else {
                search_ref.hide_quietly();
                if let Some(reload) = &reload_opt {
                    reload();
                }
                stack_ref.set_visible_child_name("rendered");
            }
        });
    }

    (Some(built.editor), Some(built.search))
}

#[derive(Debug, Clone)]
enum InitialWebTarget {
    Uri(String),
    #[cfg(feature = "preview-webkit")]
    Html {
        html: String,
        base_uri: String,
        display_uri: String,
    },
    #[cfg(not(feature = "preview-webkit"))]
    LocalHtmlFile(PathBuf),
}

fn resolve_initial_web_target(url: Option<&str>, html_path: Option<&Path>) -> InitialWebTarget {
    if let Some(raw_url) = url
        && let Some(norm) = normalize_preview_url(raw_url)
    {
        return InitialWebTarget::Uri(norm);
    }
    if let Some(path) = html_path {
        #[cfg(feature = "preview-webkit")]
        {
            if let Ok(html) = std::fs::read_to_string(path) {
                let base_dir = path.parent().unwrap_or(path);
                return InitialWebTarget::Html {
                    html,
                    base_uri: path_to_file_uri(base_dir, true),
                    display_uri: path_to_file_uri(path, false),
                };
            }
            return InitialWebTarget::Uri(path_to_file_uri(path, false));
        }
        #[cfg(not(feature = "preview-webkit"))]
        {
            return InitialWebTarget::LocalHtmlFile(path.to_path_buf());
        }
    }
    InitialWebTarget::Uri("about:blank".to_string())
}

#[cfg(feature = "preview-webkit")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewportPreset {
    Desktop,
    Tablet,
    Mobile,
}

#[cfg(feature = "preview-webkit")]
impl ViewportPreset {
    fn target_width(self) -> Option<i32> {
        match self {
            Self::Desktop => None,
            Self::Tablet => Some(TABLET_VIEWPORT_WIDTH),
            Self::Mobile => Some(MOBILE_VIEWPORT_WIDTH),
        }
    }
}

#[cfg(feature = "preview-webkit")]
struct WebNavWidgets {
    back_btn: gtk::Button,
    forward_btn: gtk::Button,
    reload_btn: gtk::Button,
    url_entry: gtk::Entry,
    devtools_btn: gtk::Button,
    console_toggle_btn: gtk::ToggleButton,
    console_badge: gtk::Label,
}

#[cfg(feature = "preview-webkit")]
struct ConsoleDrawerWidgets {
    revealer: gtk::Revealer,
    list: gtk::ListBox,
    empty_label: gtk::Label,
    count_label: gtk::Label,
    errors_only_toggle: gtk::ToggleButton,
    clear_btn: gtk::Button,
    close_btn: gtk::Button,
}

#[cfg(feature = "preview-webkit")]
fn build_webkit_preview_ui(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    initial: InitialWebTarget,
    allowed_root: Option<PathBuf>,
    live_html_provider: Option<Rc<dyn Fn() -> String>>,
    event_handler: &PreviewEventHandler,
) -> webkit6::WebView {
    let session = webkit6::NetworkSession::new_ephemeral();
    let ucm = webkit6::UserContentManager::new();
    ucm.register_script_message_handler("agyConsole", None);
    ucm.add_script(&webkit6::UserScript::new(
        AGY_CONSOLE_USER_SCRIPT,
        webkit6::UserContentInjectedFrames::AllFrames,
        webkit6::UserScriptInjectionTime::Start,
        &[],
        &[],
    ));

    let settings = webkit6::Settings::new();
    settings.set_enable_developer_extras(true);
    settings.set_allow_universal_access_from_file_urls(false);
    settings.set_allow_file_access_from_file_urls(false);
    settings.set_enable_javascript(true);

    let web_view = webkit6::WebView::builder()
        .network_session(&session)
        .user_content_manager(&ucm)
        .settings(&settings)
        .vexpand(true)
        .hexpand(true)
        .build();

    let explicit_allowed_host: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let console_entries: Rc<RefCell<VecDeque<ConsoleLogEntry>>> =
        Rc::new(RefCell::new(VecDeque::new()));
    let console_errors_only: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

    let initial_display_uri = match &initial {
        InitialWebTarget::Uri(u) => {
            if let Some(h) = extract_http_host(u)
                && !is_loopback_host(&h)
            {
                *explicit_allowed_host.borrow_mut() = Some(h);
            }
            u.clone()
        }
        InitialWebTarget::Html { display_uri, .. } => display_uri.clone(),
    };

    let (vp_desktop, vp_tablet, vp_mobile, open_browser_btn) =
        append_viewport_and_browser_controls(meta_bar);

    let nav = build_web_nav_bar(&initial_display_uri, live_html_provider.is_some());
    container.append(&nav.bar);

    let (feedback_bar, screenshot_btn, errors_btn, viewport_status_lbl) = build_feedback_bar();
    container.append(&feedback_bar);

    let progress_bar = gtk::ProgressBar::builder()
        .visible(false)
        .css_classes(["osd", "web-preview-progress"])
        .build();
    container.append(&progress_bar);

    let viewport_frame = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .vexpand(true)
        .hexpand(true)
        .halign(gtk::Align::Fill)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["web-preview-viewport-frame"])
        .build();
    viewport_frame.append(&web_view);

    let viewport_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&viewport_frame)
        .build();
    container.append(&viewport_scroller);

    let drawer = build_console_drawer();
    container.append(&drawer.revealer);

    let rebuild_console_ui: Rc<dyn Fn()> = Rc::new({
        let entries_ref = Rc::clone(&console_entries);
        let errors_only_ref = Rc::clone(&console_errors_only);
        let list = drawer.list.clone();
        let empty = drawer.empty_label.clone();
        let badge = nav.widgets.console_badge.clone();
        let count_lbl = drawer.count_label.clone();
        move || {
            let entries = entries_ref.borrow();
            let err_count = count_console_errors(&entries);
            badge.set_label(&err_count.to_string());
            badge.set_visible(err_count > 0);
            count_lbl.set_label(&i18n::tf(
                "preview.web.console_stats",
                &[
                    ("total", &entries.len().to_string()),
                    ("errors", &err_count.to_string()),
                ],
            ));
            rebuild_console_list(&list, &empty, &entries, *errors_only_ref.borrow());
        }
    });

    let push_console_entry: Rc<dyn Fn(ConsoleLogEntry)> = Rc::new({
        let entries_ref = Rc::clone(&console_entries);
        let rebuild = Rc::clone(&rebuild_console_ui);
        move |entry| {
            {
                let mut q = entries_ref.borrow_mut();
                if q.len() >= MAX_CONSOLE_ENTRIES {
                    q.pop_front();
                }
                q.push_back(entry);
            }
            rebuild();
        }
    });

    wire_webkit_console_and_policy(
        &web_view,
        &ucm,
        allowed_root.clone(),
        Rc::clone(&explicit_allowed_host),
        Rc::clone(&push_console_entry),
        event_handler,
    );
    wire_webkit_navigation_state(
        &web_view,
        &nav.widgets,
        &progress_bar,
        &console_entries,
        &rebuild_console_ui,
        &push_console_entry,
        live_html_provider.is_some(),
    );
    wire_nav_and_feedback_actions(
        &web_view,
        &nav.widgets,
        &open_browser_btn,
        &screenshot_btn,
        &errors_btn,
        &drawer,
        &initial,
        &initial_display_uri,
        allowed_root.clone(),
        explicit_allowed_host,
        console_entries,
        console_errors_only,
        rebuild_console_ui,
        live_html_provider,
        event_handler,
    );
    wire_viewport_toggles(
        &vp_desktop,
        &vp_tablet,
        &vp_mobile,
        &viewport_frame,
        &viewport_scroller,
        &viewport_status_lbl,
    );

    load_initial_target(&web_view, initial, allowed_root.as_deref(), event_handler);
    web_view.connect_destroy(|wv| {
        wv.stop_loading();
        wv.terminate_web_process();
    });
    web_view
}

#[cfg(feature = "preview-webkit")]
struct BuiltNavBar {
    bar: gtk::Box,
    widgets: WebNavWidgets,
}

#[cfg(feature = "preview-webkit")]
fn append_viewport_and_browser_controls(
    meta_bar: &gtk::Box,
) -> (gtk::ToggleButton, gtk::ToggleButton, gtk::ToggleButton, gtk::Button) {
    let vp_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch", "web-viewport-switcher"])
        .build();
    let vp_desktop = gtk::ToggleButton::builder()
        .icon_name("agy-device-desktop-symbolic")
        .active(true)
        .focus_on_click(false)
        .tooltip_text(i18n::t("preview.web.viewport_desktop_tip"))
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let vp_tablet = gtk::ToggleButton::builder()
        .icon_name("agy-device-tablet-symbolic")
        .focus_on_click(false)
        .tooltip_text(i18n::t("preview.web.viewport_tablet_tip"))
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let vp_mobile = gtk::ToggleButton::builder()
        .icon_name("agy-device-mobile-symbolic")
        .focus_on_click(false)
        .tooltip_text(i18n::t("preview.web.viewport_mobile_tip"))
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    vp_tablet.set_group(Some(&vp_desktop));
    vp_mobile.set_group(Some(&vp_desktop));
    vp_box.append(&vp_desktop);
    vp_box.append(&vp_tablet);
    vp_box.append(&vp_mobile);
    meta_bar.append(&vp_box);

    let open_browser_btn = gtk::Button::builder()
        .icon_name("agy-world-symbolic")
        .tooltip_text(i18n::t("preview.web.open_external_browser_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    meta_bar.append(&open_browser_btn);

    (vp_desktop, vp_tablet, vp_mobile, open_browser_btn)
}

#[cfg(feature = "preview-webkit")]
fn build_web_nav_bar(initial_uri: &str, is_live_buffer: bool) -> BuiltNavBar {
    let bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "web-preview-nav-bar"])
        .build();

    let back_btn = gtk::Button::builder()
        .icon_name("agy-arrow-left-symbolic")
        .tooltip_text(i18n::t("preview.web.back_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let forward_btn = gtk::Button::builder()
        .icon_name("agy-arrow-right-symbolic")
        .tooltip_text(i18n::t("preview.web.forward_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let reload_btn = gtk::Button::builder()
        .icon_name("agy-refresh-symbolic")
        .tooltip_text(i18n::t("preview.web.reload_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let url_entry = gtk::Entry::builder()
        .text(initial_uri)
        .placeholder_text(i18n::t("preview.web.url_placeholder"))
        .hexpand(true)
        .editable(!is_live_buffer)
        .css_classes(["web-preview-url-entry"])
        .build();
    let devtools_btn = gtk::Button::builder()
        .icon_name("agy-adjustments-symbolic")
        .tooltip_text(i18n::t("preview.web.devtools_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let console_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    let console_badge = gtk::Label::builder()
        .label("0")
        .visible(false)
        .css_classes(["caption", "web-console-error-badge"])
        .build();
    console_inner.append(&gtk::Image::from_icon_name("agy-terminal-symbolic"));
    console_inner.append(&console_badge);

    let console_toggle_btn = gtk::ToggleButton::builder()
        .child(&console_inner)
        .tooltip_text(i18n::t("preview.web.console_toggle_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "web-console-toggle"])
        .build();

    if !is_live_buffer {
        bar.append(&back_btn);
        bar.append(&forward_btn);
    }
    bar.append(&reload_btn);
    bar.append(&url_entry);
    bar.append(&devtools_btn);
    bar.append(&console_toggle_btn);

    BuiltNavBar {
        bar,
        widgets: WebNavWidgets {
            back_btn,
            forward_btn,
            reload_btn,
            url_entry,
            devtools_btn,
            console_toggle_btn,
            console_badge,
        },
    }
}

#[cfg(feature = "preview-webkit")]
fn build_feedback_bar() -> (gtk::Box, gtk::Button, gtk::Button, gtk::Label) {
    let bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "web-preview-actions-bar"])
        .build();

    let make_btn = |icon: &str, label: &str, tooltip: &str| -> gtk::Button {
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .valign(gtk::Align::Center)
            .build();
        inner.append(&gtk::Image::from_icon_name(icon));
        inner.append(&gtk::Label::builder().label(label).css_classes(["caption"]).build());
        gtk::Button::builder()
            .child(&inner)
            .tooltip_text(tooltip)
            .focus_on_click(false)
            .css_classes(["flat", "web-feedback-btn"])
            .build()
    };

    let screenshot_btn = make_btn(
        "agy-camera-symbolic",
        i18n::t("preview.diagram.screenshot_to_chat"),
        i18n::t("preview.web.screenshot_to_chat_tip"),
    );
    let errors_btn = make_btn(
        "agy-alert-triangle-symbolic",
        i18n::t("preview.web.console_to_chat"),
        i18n::t("preview.web.console_to_chat_tip"),
    );
    let status_lbl = gtk::Label::builder()
        .label(i18n::t("preview.web.viewport_desktop"))
        .halign(gtk::Align::End)
        .hexpand(true)
        .css_classes(["caption", "dim-label", "monospace"])
        .build();

    bar.append(&screenshot_btn);
    bar.append(&errors_btn);
    bar.append(&status_lbl);
    (bar, screenshot_btn, errors_btn, status_lbl)
}

#[cfg(feature = "preview-webkit")]
fn build_console_drawer() -> ConsoleDrawerWidgets {
    let drawer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .height_request(176)
        .css_classes(["web-console-drawer"])
        .build();

    let hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "web-console-header"])
        .build();
    let count_label = gtk::Label::builder()
        .label(i18n::tf(
            "preview.web.console_stats",
            &[("total", "0"), ("errors", "0")],
        ))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption", "dim-label", "monospace"])
        .build();
    let errors_only_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.web.errors_only"))
        .tooltip_text(i18n::t("preview.web.errors_only_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "caption", "web-console-filter-btn"])
        .build();
    let clear_btn = gtk::Button::builder()
        .icon_name("agy-clear-all-symbolic")
        .tooltip_text(i18n::t("preview.web.clear_console_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let close_btn = gtk::Button::builder()
        .icon_name("agy-x-symbolic")
        .tooltip_text(i18n::t("preview.web.hide_console_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    hdr.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.web.console_heading"))
            .css_classes(["caption", "heading"])
            .build(),
    );
    hdr.append(&count_label);
    hdr.append(&errors_only_toggle);
    hdr.append(&clear_btn);
    hdr.append(&close_btn);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["web-console-list"])
        .build();
    let empty_label = gtk::Label::builder()
        .label(i18n::t("preview.web.console_empty"))
        .margin_top(16)
        .margin_bottom(16)
        .css_classes(["dim-label", "caption"])
        .build();
    let scroll_body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    scroll_body.append(&empty_label);
    scroll_body.append(&list);

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&scroll_body)
        .build();

    drawer.append(&hdr);
    drawer.append(&scroller);

    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .transition_duration(140)
        .reveal_child(false)
        .child(&drawer)
        .build();

    ConsoleDrawerWidgets {
        revealer,
        list,
        empty_label,
        count_label,
        errors_only_toggle,
        clear_btn,
        close_btn,
    }
}

#[cfg(feature = "preview-webkit")]
fn rebuild_console_list(
    list: &gtk::ListBox,
    empty_label: &gtk::Label,
    entries: &VecDeque<ConsoleLogEntry>,
    errors_only: bool,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    let mut shown = 0usize;
    for entry in entries.iter() {
        if errors_only && !entry.level.is_problem() {
            continue;
        }
        shown += 1;
        let row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .margin_top(3)
            .margin_bottom(3)
            .margin_start(8)
            .margin_end(8)
            .valign(gtk::Align::Start)
            .build();
        let level_lbl = gtk::Label::builder()
            .label(entry.level.tag())
            .xalign(0.5)
            .valign(gtk::Align::Start)
            .css_classes([
                "caption",
                "monospace",
                "web-console-level",
                entry.level.css_class(),
            ])
            .build();
        let text_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        text_col.append(
            &gtk::Label::builder()
                .label(&entry.message)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .css_classes(["caption", "monospace"])
                .build(),
        );
        if let Some(src) = &entry.source {
            let loc = match (entry.line, entry.col) {
                (Some(l), Some(c)) => format!("{src}:{l}:{c}"),
                (Some(l), None) => format!("{src}:{l}"),
                _ => src.clone(),
            };
            text_col.append(
                &gtk::Label::builder()
                    .label(&loc)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["caption", "dim-label", "monospace"])
                    .build(),
            );
        }
        row_box.append(&level_lbl);
        row_box.append(&text_col);
        list.append(
            &gtk::ListBoxRow::builder()
                .activatable(false)
                .child(&row_box)
                .build(),
        );
    }
    empty_label.set_visible(shown == 0);
}

#[cfg(feature = "preview-webkit")]
fn wire_webkit_console_and_policy(
    web_view: &webkit6::WebView,
    ucm: &webkit6::UserContentManager,
    allowed_root: Option<PathBuf>,
    explicit_allowed_host: Rc<RefCell<Option<String>>>,
    push_console_entry: Rc<dyn Fn(ConsoleLogEntry)>,
    event_handler: &PreviewEventHandler,
) {
    {
        let push = Rc::clone(&push_console_entry);
        ucm.connect_script_message_received(Some("agyConsole"), move |_, value| {
            let json = value.to_str();
            if let Some(entry) = parse_console_message_json(json.as_str()) {
                push(entry);
            }
        });
    }

    let eh_policy = Rc::clone(event_handler);
    let push_warn = Rc::clone(&push_console_entry);
    web_view.connect_decide_policy(move |wv, decision, dtype| {
        if !matches!(
            dtype,
            webkit6::PolicyDecisionType::NavigationAction
                | webkit6::PolicyDecisionType::NewWindowAction
        ) {
            return false;
        }
        let Some(nav) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>() else {
            return false;
        };
        let Some(action) = nav.navigation_action() else {
            return false;
        };
        let Some(uri_gs) = action.request().and_then(|r| r.uri()) else {
            return false;
        };
        let uri = uri_gs.as_str();
        let allowed = is_allowed_policy_uri(uri, allowed_root.as_deref())
            || is_same_explicit_host(uri, explicit_allowed_host.borrow().as_deref());

        if dtype == webkit6::PolicyDecisionType::NewWindowAction {
            decision.ignore();
            if allowed {
                wv.load_uri(uri);
            } else if is_external_browser_uri(uri) {
                emit_preview_event(&eh_policy, PreviewEvent::OpenUri(uri.to_string()));
            }
            return true;
        }

        if allowed {
            decision.use_();
            return true;
        }

        decision.ignore();
        if action.navigation_type() == webkit6::NavigationType::LinkClicked
            && is_external_browser_uri(uri)
        {
            emit_preview_event(&eh_policy, PreviewEvent::OpenUri(uri.to_string()));
        } else {
            push_warn(ConsoleLogEntry {
                level: ConsoleLevel::Warn,
                message: i18n::tf("preview.web.sandbox_blocked", &[("uri", uri)]),
                source: None,
                line: None,
                col: None,
            });
        }
        true
    });
}

#[cfg(feature = "preview-webkit")]
fn wire_webkit_navigation_state(
    web_view: &webkit6::WebView,
    nav: &WebNavWidgets,
    progress_bar: &gtk::ProgressBar,
    console_entries: &Rc<RefCell<VecDeque<ConsoleLogEntry>>>,
    rebuild_console_ui: &Rc<dyn Fn()>,
    push_console_entry: &Rc<dyn Fn(ConsoleLogEntry)>,
    is_live_buf: bool,
) {
    {
        let back = nav.back_btn.clone();
        let forward = nav.forward_btn.clone();
        let entry = nav.url_entry.clone();
        web_view.connect_uri_notify(move |wv| {
            back.set_sensitive(wv.can_go_back());
            forward.set_sensitive(wv.can_go_forward());
            if !is_live_buf
                && !entry.has_focus()
                && let Some(uri) = wv.uri()
            {
                entry.set_text(uri.as_str());
            }
        });
    }

    {
        let prog = progress_bar.clone();
        let back = nav.back_btn.clone();
        let forward = nav.forward_btn.clone();
        web_view.connect_is_loading_notify(move |wv| {
            let loading = wv.is_loading();
            prog.set_visible(loading);
            if !loading {
                prog.set_fraction(0.0);
            }
            back.set_sensitive(wv.can_go_back());
            forward.set_sensitive(wv.can_go_forward());
        });
    }

    {
        let prog = progress_bar.clone();
        web_view.connect_estimated_load_progress_notify(move |wv| {
            prog.set_fraction(wv.estimated_load_progress().clamp(0.0, 1.0));
        });
    }

    {
        let entries_ref = Rc::clone(console_entries);
        let rebuild = Rc::clone(rebuild_console_ui);
        let back = nav.back_btn.clone();
        let forward = nav.forward_btn.clone();
        web_view.connect_load_changed(move |wv, ev| match ev {
            webkit6::LoadEvent::Started => {
                entries_ref.borrow_mut().clear();
                rebuild();
            }
            webkit6::LoadEvent::Finished => {
                back.set_sensitive(wv.can_go_back());
                forward.set_sensitive(wv.can_go_forward());
            }
            _ => {}
        });
    }

    {
        let push = Rc::clone(push_console_entry);
        web_view.connect_load_failed(move |_wv, _ev, failing_uri, err| {
            push(ConsoleLogEntry {
                level: ConsoleLevel::Error,
                message: i18n::tf(
                    "preview.web.load_error",
                    &[("uri", failing_uri), ("err", &err.message())],
                ),
                source: Some(failing_uri.to_string()),
                line: None,
                col: None,
            });
            false
        });
    }
}

#[cfg(feature = "preview-webkit")]
#[allow(clippy::too_many_arguments)]
fn wire_nav_and_feedback_actions(
    web_view: &webkit6::WebView,
    nav: &WebNavWidgets,
    open_browser_btn: &gtk::Button,
    screenshot_btn: &gtk::Button,
    errors_btn: &gtk::Button,
    drawer: &ConsoleDrawerWidgets,
    initial: &InitialWebTarget,
    initial_display_uri: &str,
    allowed_root: Option<PathBuf>,
    explicit_allowed_host: Rc<RefCell<Option<String>>>,
    console_entries: Rc<RefCell<VecDeque<ConsoleLogEntry>>>,
    console_errors_only: Rc<RefCell<bool>>,
    rebuild_console_ui: Rc<dyn Fn()>,
    live_html_provider: Option<Rc<dyn Fn() -> String>>,
    event_handler: &PreviewEventHandler,
) {
    {
        let wv = web_view.clone();
        nav.back_btn.connect_clicked(move |_| wv.go_back());
    }
    {
        let wv = web_view.clone();
        nav.forward_btn.connect_clicked(move |_| wv.go_forward());
    }
    {
        let wv = web_view.clone();
        let fallback_base = match initial {
            InitialWebTarget::Html { base_uri, .. } => Some(base_uri.clone()),
            InitialWebTarget::Uri(_) => None,
        };
        nav.reload_btn.connect_clicked(move |_| {
            if let Some(provider) = &live_html_provider {
                let html = provider();
                wv.load_html(&html, fallback_base.as_deref());
            } else {
                wv.reload();
            }
        });
    }
    {
        let wv = web_view.clone();
        let eh_nav = Rc::clone(event_handler);
        nav.url_entry.connect_activate(move |entry| {
            let raw = entry.text();
            let Some(normalized) = normalize_preview_url(raw.as_str()) else {
                emit_preview_event(
                    &eh_nav,
                    PreviewEvent::Toast(i18n::t("preview.web.invalid_url_toast").to_string()),
                );
                return;
            };
            if normalized.starts_with("file://")
                && !is_allowed_policy_uri(&normalized, allowed_root.as_deref())
            {
                emit_preview_event(
                    &eh_nav,
                    PreviewEvent::Toast(i18n::t("preview.web.outside_workspace_toast").to_string()),
                );
                return;
            }
            if let Some(host) = extract_http_host(&normalized)
                && !is_loopback_host(&host)
            {
                *explicit_allowed_host.borrow_mut() = Some(host);
            }
            entry.set_text(&normalized);
            wv.load_uri(&normalized);
        });
    }
    {
        let wv = web_view.clone();
        let eh_insp = Rc::clone(event_handler);
        nav.devtools_btn.connect_clicked(move |_| {
            if let Some(insp) = wv.inspector() {
                insp.show();
            } else {
                emit_preview_event(
                    &eh_insp,
                    PreviewEvent::Toast(
                        i18n::t("preview.web.devtools_unavailable_toast").to_string(),
                    ),
                );
            }
        });
    }
    {
        let wv = web_view.clone();
        let eh_ext = Rc::clone(event_handler);
        let fallback_uri = initial_display_uri.to_string();
        open_browser_btn.connect_clicked(move |_| {
            let target = wv
                .uri()
                .map(|u| u.to_string())
                .filter(|u| !u.is_empty() && u != "about:blank")
                .unwrap_or_else(|| fallback_uri.clone());
            emit_preview_event(&eh_ext, PreviewEvent::OpenUri(target));
        });
    }

    // Console drawer controls
    {
        let rev = drawer.revealer.clone();
        nav.console_toggle_btn.connect_toggled(move |btn| {
            rev.set_reveal_child(btn.is_active());
        });
    }
    {
        let toggle = nav.console_toggle_btn.clone();
        drawer.close_btn.connect_clicked(move |_| toggle.set_active(false));
    }
    {
        let entries_ref = Rc::clone(&console_entries);
        let rebuild = Rc::clone(&rebuild_console_ui);
        drawer.clear_btn.connect_clicked(move |_| {
            entries_ref.borrow_mut().clear();
            rebuild();
        });
    }
    {
        let err_only_ref = Rc::clone(&console_errors_only);
        let rebuild = Rc::clone(&rebuild_console_ui);
        drawer.errors_only_toggle.connect_toggled(move |btn| {
            *err_only_ref.borrow_mut() = btn.is_active();
            rebuild();
        });
    }

    // Visual Feedback Loop: Screenshot -> chat
    {
        let wv = web_view.clone();
        let eh_shot = Rc::clone(event_handler);
        let fallback_name = initial_display_uri.to_string();
        screenshot_btn.connect_clicked(move |_| {
            let eh = Rc::clone(&eh_shot);
            let uri_label = wv
                .uri()
                .map(|u| u.to_string())
                .unwrap_or_else(|| fallback_name.clone());
            let name = build_screenshot_filename(&uri_label);
            wv.snapshot(
                webkit6::SnapshotRegion::Visible,
                webkit6::SnapshotOptions::NONE,
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(texture) => {
                        let png_bytes = texture.save_to_png_bytes().to_vec();
                        emit_preview_event(&eh, PreviewEvent::AttachScreenshot { name, png_bytes });
                    }
                    Err(err) => {
                        emit_preview_event(
                            &eh,
                            PreviewEvent::Toast(i18n::tf(
                                "preview.common.screenshot_err_toast",
                                &[("err", &err.to_string())],
                            )),
                        );
                    }
                },
            );
        });
    }

    // Visual Feedback Loop: Console errors -> chat
    {
        let wv = web_view.clone();
        let eh_err = Rc::clone(event_handler);
        let fallback_url = initial_display_uri.to_string();
        errors_btn.connect_clicked(move |_| {
            let formatted = {
                let mut q = console_entries.borrow_mut();
                format_console_entries_for_chat(q.make_contiguous())
            };
            match formatted {
                Some(errors) => {
                    let url = wv
                        .uri()
                        .map(|u| u.to_string())
                        .filter(|u| !u.is_empty())
                        .unwrap_or_else(|| fallback_url.clone());
                    emit_preview_event(&eh_err, PreviewEvent::AttachWebConsoleErrors { url, errors });
                }
                None => {
                    emit_preview_event(
                        &eh_err,
                        PreviewEvent::Toast(i18n::t("preview.web.console_empty_toast").to_string()),
                    );
                }
            }
        });
    }
}

#[cfg(feature = "preview-webkit")]
fn wire_viewport_toggles(
    vp_desktop: &gtk::ToggleButton,
    vp_tablet: &gtk::ToggleButton,
    vp_mobile: &gtk::ToggleButton,
    frame: &gtk::Box,
    scroller: &gtk::ScrolledWindow,
    status_lbl: &gtk::Label,
) {
    let apply: Rc<dyn Fn(ViewportPreset)> = Rc::new({
        let frame = frame.clone();
        let scroller = scroller.clone();
        let status_lbl = status_lbl.clone();
        move |preset| match preset.target_width() {
            Some(w) => {
                frame.set_width_request(w);
                frame.set_hexpand(false);
                frame.set_halign(gtk::Align::Center);
                frame.add_css_class("web-preview-frame-constrained");
                scroller.set_hscrollbar_policy(gtk::PolicyType::Automatic);
                status_lbl.set_label(&format!("{w} px"));
            }
            None => {
                frame.set_width_request(-1);
                frame.set_hexpand(true);
                frame.set_halign(gtk::Align::Fill);
                frame.remove_css_class("web-preview-frame-constrained");
                scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
                status_lbl.set_label(i18n::t("preview.web.viewport_desktop"));
            }
        }
    });

    for (btn, preset) in [
        (vp_desktop, ViewportPreset::Desktop),
        (vp_tablet, ViewportPreset::Tablet),
        (vp_mobile, ViewportPreset::Mobile),
    ] {
        let apply_fn = Rc::clone(&apply);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                apply_fn(preset);
            }
        });
    }
}

#[cfg(feature = "preview-webkit")]
fn load_initial_target(
    web_view: &webkit6::WebView,
    initial: InitialWebTarget,
    allowed_root: Option<&Path>,
    event_handler: &PreviewEventHandler,
) {
    match initial {
        InitialWebTarget::Uri(uri) => {
            if uri.starts_with("file://") && !is_allowed_policy_uri(&uri, allowed_root) {
                emit_preview_event(
                    event_handler,
                    PreviewEvent::Toast(i18n::t("preview.web.local_path_outside").to_string()),
                );
                web_view.load_uri("about:blank");
            } else {
                web_view.load_uri(&uri);
            }
        }
        InitialWebTarget::Html { html, base_uri, .. } => {
            web_view.load_html(&html, Some(&base_uri));
        }
    }
}

#[cfg(feature = "preview-webkit")]
fn is_external_browser_uri(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

#[cfg(feature = "preview-webkit")]
fn build_screenshot_filename(uri: &str) -> String {
    if let Some(host) = extract_http_host(uri) {
        let clean: String = host
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
            .collect();
        return format!("preview-{clean}.png");
    }
    if let Some(path) = decode_file_uri(uri)
        && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && !stem.is_empty()
    {
        return format!("preview-{stem}.png");
    }
    "web-preview.png".to_string()
}

#[cfg(not(feature = "preview-webkit"))]
fn build_fallback_web_preview(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    target: InitialWebTarget,
    html_path: Option<&Path>,
    event_handler: &PreviewEventHandler,
) {
    let (target_label, open_event) = match target {
        InitialWebTarget::Uri(uri) => (uri.clone(), PreviewEvent::OpenUri(uri)),
        InitialWebTarget::LocalHtmlFile(path) => (
            compact_path(&path),
            PreviewEvent::OpenExternalFile(path),
        ),
    };

    let open_btn = gtk::Button::builder()
        .icon_name("agy-world-symbolic")
        .tooltip_text(i18n::t("preview.common.open_browser"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let eh_meta = Rc::clone(event_handler);
    let ev_meta = open_event.clone();
    open_btn.connect_clicked(move |_| emit_preview_event(&eh_meta, ev_meta.clone()));
    meta_bar.append(&open_btn);

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .css_classes(["web-fallback-card"])
        .build();
    card.append(&build_empty_placeholder(
        "agy-world-symbolic",
        i18n::t("preview.web.fallback_title"),
        &i18n::tf("preview.web.fallback_desc", &[("target", &target_label)]),
    ));

    let cta_btn = gtk::Button::builder()
        .label(i18n::t("preview.common.open_browser"))
        .halign(gtk::Align::Center)
        .focus_on_click(false)
        .css_classes(["suggested-action", "pill"])
        .build();
    let eh_cta = Rc::clone(event_handler);
    cta_btn.connect_clicked(move |_| emit_preview_event(&eh_cta, open_event.clone()));
    card.append(&cta_btn);

    if let Some(path) = html_path
        && let Ok(source) = std::fs::read_to_string(path)
    {
        container.append(&card);
        let _ = append_readonly_source_view(container, "html", &source);
    } else {
        card.set_vexpand(true);
        container.append(&card);
    }
}

#[cfg(not(feature = "preview-webkit"))]
fn build_fallback_html_file_preview(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    path: &Path,
    code_toggle: &gtk::ToggleButton,
    event_handler: &PreviewEventHandler,
) {
    meta_bar.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.web.fallback_footer"))
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["caption", "dim-label"])
            .build(),
    );

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .vexpand(true)
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(20)
        .margin_end(20)
        .css_classes(["web-fallback-card"])
        .build();

    card.append(&build_empty_placeholder(
        "agy-world-symbolic",
        i18n::t("preview.web.fallback_html_title"),
        &i18n::tf(
            "preview.web.fallback_html_desc",
            &[("name", &compact_path(path))],
        ),
    ));

    let btn_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::Center)
        .build();

    let open_btn = gtk::Button::builder()
        .label(i18n::t("preview.common.open_browser"))
        .focus_on_click(false)
        .css_classes(["suggested-action", "pill"])
        .build();
    let eh = Rc::clone(event_handler);
    let path_buf = path.to_path_buf();
    open_btn.connect_clicked(move |_| {
        emit_preview_event(&eh, PreviewEvent::OpenExternalFile(path_buf.clone()));
    });

    let code_btn = gtk::Button::builder()
        .label(i18n::t("preview.common.open_code"))
        .focus_on_click(false)
        .css_classes(["pill"])
        .build();
    let ct = code_toggle.clone();
    code_btn.connect_clicked(move |_| ct.set_active(true));

    btn_row.append(&open_btn);
    btn_row.append(&code_btn);
    card.append(&btn_row);
    container.append(&card);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        ConsoleLevel, ConsoleLogEntry, format_console_entries_for_chat, is_allowed_policy_uri,
        is_html_extension, normalize_preview_url, parse_console_message_json,
    };

    #[test]
    fn detects_html_extensions_case_insensitively() {
        assert!(is_html_extension(Path::new("index.html")));
        assert!(is_html_extension(Path::new("dist/PAGE.HTML")));
        assert!(is_html_extension(Path::new("legacy.htm")));
        assert!(is_html_extension(Path::new("legacy.HTM")));
        assert!(!is_html_extension(Path::new("script.js")));
        assert!(!is_html_extension(Path::new("styles.css")));
        assert!(!is_html_extension(Path::new("README")));
    }

    #[test]
    fn normalizes_preview_urls_and_rejects_unsafe_inputs() {
        assert_eq!(
            normalize_preview_url("  https://example.com/app?x=1  ").as_deref(),
            Some("https://example.com/app?x=1")
        );
        assert_eq!(
            normalize_preview_url("HTTP://Localhost:3000/test").as_deref(),
            Some("http://Localhost:3000/test")
        );
        assert_eq!(
            normalize_preview_url("about:blank").as_deref(),
            Some("about:blank")
        );
        assert_eq!(
            normalize_preview_url("file:///tmp/demo/index.html").as_deref(),
            Some("file:///tmp/demo/index.html")
        );
        assert_eq!(
            normalize_preview_url("localhost:3000").as_deref(),
            Some("http://localhost:3000")
        );
        assert_eq!(
            normalize_preview_url("127.0.0.1:8080/api").as_deref(),
            Some("http://127.0.0.1:8080/api")
        );
        assert_eq!(
            normalize_preview_url("[::1]:5173").as_deref(),
            Some("http://[::1]:5173")
        );

        assert_eq!(normalize_preview_url(""), None);
        assert_eq!(normalize_preview_url("   "), None);
        assert_eq!(normalize_preview_url("javascript:alert(1)"), None);
        assert_eq!(normalize_preview_url("JAVASCRIPT:alert(1)"), None);
        assert_eq!(normalize_preview_url("java\tscript:alert(1)"), None);
        assert_eq!(normalize_preview_url("vbscript:msgbox(1)"), None);
        assert_eq!(normalize_preview_url("data:text/html,<h1>x</h1>"), None);
        assert_eq!(normalize_preview_url("ftp://example.com/a"), None);
        assert_eq!(normalize_preview_url("http://"), None);
        assert_eq!(normalize_preview_url("http://user@localhost:3000"), None);
        assert_eq!(normalize_preview_url("index.html"), None);
    }

    #[test]
    fn enforces_sandbox_policy_uri_rules() {
        let ws = Path::new("/tmp/agy_test_workspace_virtual");

        // Always allowed internal/loopback URIs
        assert!(is_allowed_policy_uri("about:blank", None));
        assert!(is_allowed_policy_uri("about:blank#anchor", None));
        assert!(is_allowed_policy_uri("data:image/png;base64,AAAA", None));
        assert!(is_allowed_policy_uri("blob:http://localhost:3000/123", None));
        assert!(is_allowed_policy_uri("http://localhost:3000/app", None));
        assert!(is_allowed_policy_uri("https://localhost/app", None));
        assert!(is_allowed_policy_uri("http://127.0.0.1:8080/", None));
        assert!(is_allowed_policy_uri("https://127.0.0.1:8443/", None));
        assert!(is_allowed_policy_uri("http://[::1]:5173/vite", None));
        assert!(is_allowed_policy_uri("https://[::1]:5173/", None));

        // Spoofed loopback hosts must be rejected
        assert!(!is_allowed_policy_uri("http://localhost.evil.com/", None));
        assert!(!is_allowed_policy_uri("http://localhost@evil.com/", None));
        assert!(!is_allowed_policy_uri("https://example.com/page", None));
        assert!(!is_allowed_policy_uri("javascript:alert(1)", None));

        // File URI containment & traversal blocking
        assert!(!is_allowed_policy_uri("file:///etc/passwd", None));
        assert!(is_allowed_policy_uri(
            "file:///tmp/agy_test_workspace_virtual/index.html",
            Some(ws)
        ));
        assert!(is_allowed_policy_uri(
            "file:///tmp/agy_test_workspace_virtual/sub/page.html?v=1#top",
            Some(ws)
        ));
        assert!(!is_allowed_policy_uri("file:///etc/passwd", Some(ws)));
        assert!(!is_allowed_policy_uri(
            "file:///tmp/agy_test_workspace_virtual/../etc/passwd",
            Some(ws)
        ));
        assert!(!is_allowed_policy_uri(
            "file:///tmp/agy_test_workspace_virtual/%2e%2e/etc/passwd",
            Some(ws)
        ));
        assert!(!is_allowed_policy_uri(
            "file:///tmp/agy_test_workspace_virtual_evil/index.html",
            Some(ws)
        ));
        assert!(!is_allowed_policy_uri(
            "file://remote-host/tmp/agy_test_workspace_virtual/index.html",
            Some(ws)
        ));
    }

    #[test]
    fn enforces_real_disk_symlink_containment() {
        let base = std::env::temp_dir().join(format!("agy_webkit_policy_{}", std::process::id()));
        let ws = base.join("ws");
        let outside = base.join("secret.txt");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("ok.html"), "<h1>ok</h1>").unwrap();
        std::fs::write(&outside, "secret").unwrap();

        #[cfg(unix)]
        {
            let link = ws.join("escape.html");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let escape_uri = format!("file://{}", link.display());
            assert!(!is_allowed_policy_uri(&escape_uri, Some(&ws)));
        }

        let ok_uri = format!("file://{}", ws.join("ok.html").display());
        assert!(is_allowed_policy_uri(&ok_uri, Some(&ws)));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_and_formats_console_entries_for_chat() {
        let parsed = parse_console_message_json(
            r#"{"level":"error","message":"ReferenceError: foo is not defined","source":"app.js","line":14,"col":9}"#,
        )
        .expect("valid console payload");
        assert_eq!(parsed.level, ConsoleLevel::Error);
        assert_eq!(parsed.source.as_deref(), Some("app.js"));
        assert_eq!(parsed.line, Some(14));
        assert_eq!(parsed.col, Some(9));

        assert_eq!(format_console_entries_for_chat(&[]), None);

        let logs_only = vec![ConsoleLogEntry {
            level: ConsoleLevel::Log,
            message: "mounted".to_string(),
            source: None,
            line: None,
            col: None,
        }];
        let formatted_logs = format_console_entries_for_chat(&logs_only).unwrap();
        assert!(formatted_logs.contains("[LOG] mounted"));

        let mixed = vec![
            logs_only[0].clone(),
            ConsoleLogEntry {
                level: ConsoleLevel::Warn,
                message: "deprecated api".to_string(),
                source: Some("main.js".to_string()),
                line: Some(3),
                col: None,
            },
            parsed,
        ];
        let formatted_errors = format_console_entries_for_chat(&mixed).unwrap();
        assert!(!formatted_errors.contains("[LOG] mounted"));
        assert!(formatted_errors.contains("[WARN] deprecated api (main.js:3)"));
        assert!(
            formatted_errors.contains("[ERROR] ReferenceError: foo is not defined (app.js:14:9)")
        );
    }

    #[test]
    fn non_ascii_utf8_input_never_panics_on_prefix_slicing() {
        // Multi-byte Cyrillic/emoji characters straddling byte offsets 7..10 must not panic.
        for sample in [
            "привет",
            "поиск.ру",
            "🚀🎉🔥💡✅",
            "пример://тест/страница",
            "file://localhost/привет/мир.html",
            "FILE://LOCALHOST/тест",
            "HTTPS://localhost:8443/путь",
        ] {
            let _ = normalize_preview_url(sample);
            let _ = is_allowed_policy_uri(sample, None);
        }
        assert_eq!(
            normalize_preview_url("FILE://localhost/tmp/мир.html").as_deref(),
            Some("file://localhost/tmp/мир.html")
        );
        assert_eq!(
            super::decode_file_uri("FILE://LOCALHOST/tmp/привет.html"),
            Some(std::path::PathBuf::from("/tmp/привет.html"))
        );
    }
}
