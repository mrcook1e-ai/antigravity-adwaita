use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::PreviewItem;

use super::super::{PreviewEvent, PreviewEventHandler, emit_preview_event};
use super::editor::{EditableTabHandle, build_editable_file_view};
use super::search::SearchBarHandle;

const MAX_CSV_STORED_ROWS: usize = 5_000;
const MAX_CSV_DISPLAY_ROWS: usize = 500;
const MAX_RENDERED_TREE_NODES: usize = 1_500;
const STRUCTURED_SEARCH_DEBOUNCE_MS: u64 = 120;

fn contains_prelowered(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_empty() {
        return false;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let nb = needle_lower.as_bytes();
        let hb = haystack.as_bytes();
        if nb.len() > hb.len() {
            return false;
        }
        return hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn wire_debounced_search_changed(
    search_entry: &gtk::SearchEntry,
    lifecycle_owner: &impl IsA<gtk::Widget>,
    callback: Rc<dyn Fn()>,
) {
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    {
        let timer_ref = Rc::clone(&timer);
        let cb = Rc::clone(&callback);
        search_entry.connect_search_changed(move |_| {
            if let Some(id) = timer_ref.borrow_mut().take() {
                id.remove();
            }
            let cb_run = Rc::clone(&cb);
            let timer_clear = Rc::downgrade(&timer_ref);
            let id = glib::timeout_add_local_once(
                Duration::from_millis(STRUCTURED_SEARCH_DEBOUNCE_MS),
                move || {
                    if let Some(t) = timer_clear.upgrade() {
                        t.borrow_mut().take();
                    }
                    cb_run();
                },
            );
            *timer_ref.borrow_mut() = Some(id);
        });
    }
    let timer_destroy = Rc::clone(&timer);
    lifecycle_owner.connect_destroy(move |_| {
        if let Some(id) = timer_destroy.borrow_mut().take() {
            id.remove();
        }
    });
}

pub(in crate::ui::preview_pane) fn is_csv_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("tsv"))
}

pub(in crate::ui::preview_pane) fn is_structured_tree_extension(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        e.eq_ignore_ascii_case("json")
            || e.eq_ignore_ascii_case("yaml")
            || e.eq_ignore_ascii_case("yml")
    })
}

fn is_yaml_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::preview_pane) struct CsvTable {
    pub delimiter: char,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total_rows: usize,
    pub truncated: bool,
}

fn detect_csv_delimiter(input: &str) -> char {
    let candidates = [',', ';', '\t'];
    let mut scores = [0usize; 3];
    let mut in_quotes = false;
    let mut lines_checked = 0usize;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                chars.next();
            } else {
                in_quotes = !in_quotes;
            }
            continue;
        }
        if !in_quotes {
            if ch == '\n' {
                lines_checked += 1;
                if lines_checked >= 5 {
                    break;
                }
            } else {
                for (idx, &cand) in candidates.iter().enumerate() {
                    if ch == cand {
                        scores[idx] += 1;
                    }
                }
            }
        }
    }

    let mut best_idx = 0usize;
    for idx in 1..candidates.len() {
        if scores[idx] > scores[best_idx] {
            best_idx = idx;
        }
    }
    candidates[best_idx]
}

/// Pure RFC-4180 CSV/TSV parser supporting quoted cells, `""` escapes, multiline quotes,
/// and delimiter auto-detection (`,`, `;`, `\t`).
pub(in crate::ui::preview_pane) fn parse_delimited_table(
    input: &str,
    force_tab: bool,
) -> CsvTable {
    let text = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let delimiter = if force_tab {
        '\t'
    } else {
        detect_csv_delimiter(text)
    };

    if text.trim().is_empty() {
        return CsvTable {
            delimiter,
            headers: Vec::new(),
            rows: Vec::new(),
            total_rows: 0,
            truncated: false,
        };
    }

    let mut headers: Vec<String> = Vec::new();
    let mut has_headers = false;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut total_rows = 0usize;
    let mut truncated = false;

    let mut current_row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut just_closed_quote = false;
    let mut chars = text.chars().peekable();

    let flush_row = |row: Vec<String>,
                     has_hdr: &mut bool,
                     hdrs: &mut Vec<String>,
                     data_rows: &mut Vec<Vec<String>>,
                     total: &mut usize,
                     trunc: &mut bool| {
        if !*has_hdr {
            *hdrs = row;
            *has_hdr = true;
        } else {
            *total += 1;
            if data_rows.len() < MAX_CSV_STORED_ROWS {
                data_rows.push(row);
            } else {
                *trunc = true;
            }
        }
    };

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    in_quotes = false;
                    just_closed_quote = true;
                }
            } else {
                cell.push(ch);
            }
            continue;
        }

        if just_closed_quote {
            just_closed_quote = false;
            if ch == delimiter {
                current_row.push(std::mem::take(&mut cell));
                continue;
            } else if ch == '\r' || ch == '\n' {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                current_row.push(std::mem::take(&mut cell));
                flush_row(
                    std::mem::take(&mut current_row),
                    &mut has_headers,
                    &mut headers,
                    &mut rows,
                    &mut total_rows,
                    &mut truncated,
                );
                continue;
            }
        }

        if ch == '"' && cell.is_empty() {
            in_quotes = true;
        } else if ch == delimiter {
            current_row.push(std::mem::take(&mut cell));
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            current_row.push(std::mem::take(&mut cell));
            // Skip completely blank trailing/separator line only at the very end
            let is_single_empty = current_row.len() == 1 && current_row[0].is_empty();
            if !(is_single_empty && chars.peek().is_none()) {
                flush_row(
                    std::mem::take(&mut current_row),
                    &mut has_headers,
                    &mut headers,
                    &mut rows,
                    &mut total_rows,
                    &mut truncated,
                );
            } else {
                current_row.clear();
            }
        } else {
            cell.push(ch);
        }
    }

    if !cell.is_empty() || !current_row.is_empty() || in_quotes || just_closed_quote {
        current_row.push(cell);
        flush_row(
            current_row,
            &mut has_headers,
            &mut headers,
            &mut rows,
            &mut total_rows,
            &mut truncated,
        );
    }

    let max_cols = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    while headers.len() < max_cols {
        let col_num = (headers.len() + 1).to_string();
        headers.push(i18n::tf("preview.structured.col_default", &[("n", &col_num)]));
    }
    for row in &mut rows {
        while row.len() < max_cols {
            row.push(String::new());
        }
    }

    CsvTable {
        delimiter,
        headers,
        rows,
        total_rows,
        truncated,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortDirection {
    Asc,
    Desc,
}

fn compare_csv_cells(a: &str, b: &str) -> std::cmp::Ordering {
    let at = a.trim();
    let bt = b.trim();
    if at.is_empty() && bt.is_empty() {
        return std::cmp::Ordering::Equal;
    }
    if at.is_empty() {
        return std::cmp::Ordering::Greater;
    }
    if bt.is_empty() {
        return std::cmp::Ordering::Less;
    }
    if let (Ok(na), Ok(nb)) = (at.parse::<f64>(), bt.parse::<f64>())
        && na.is_finite()
        && nb.is_finite()
    {
        return na.total_cmp(&nb);
    }
    at.to_lowercase().cmp(&bt.to_lowercase())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::preview_pane) enum NodeKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::preview_pane) struct StructuredNode {
    pub key: String,
    pub kind: NodeKind,
    pub summary: String,
    pub raw_value: String,
    pub json_path: String,
    pub children: Vec<StructuredNode>,
}

impl StructuredNode {
    fn to_json_value(&self) -> serde_json::Value {
        match self.kind {
            NodeKind::Null => serde_json::Value::Null,
            NodeKind::Bool => serde_json::Value::Bool(self.raw_value == "true"),
            NodeKind::Number => {
                if let Ok(i) = self.raw_value.parse::<i64>() {
                    serde_json::Value::Number(i.into())
                } else if let Ok(u) = self.raw_value.parse::<u64>() {
                    serde_json::Value::Number(u.into())
                } else if let Ok(f) = self.raw_value.parse::<f64>()
                    && let Some(n) = serde_json::Number::from_f64(f)
                {
                    serde_json::Value::Number(n)
                } else {
                    serde_json::Value::String(self.raw_value.clone())
                }
            }
            NodeKind::String => serde_json::Value::String(self.raw_value.clone()),
            NodeKind::Array => serde_json::Value::Array(
                self.children.iter().map(StructuredNode::to_json_value).collect(),
            ),
            NodeKind::Object => {
                let mut map = serde_json::Map::with_capacity(self.children.len());
                for ch in &self.children {
                    map.insert(ch.key.clone(), ch.to_json_value());
                }
                serde_json::Value::Object(map)
            }
        }
    }

    fn format_copy_value(&self) -> String {
        match self.kind {
            NodeKind::Object | NodeKind::Array => {
                serde_json::to_string_pretty(&self.to_json_value())
                    .unwrap_or_else(|_| self.summary.clone())
            }
            _ => self.raw_value.clone(),
        }
    }
}

fn find_node_by_json_path<'a>(
    node: &'a StructuredNode,
    target_path: &str,
) -> Option<&'a StructuredNode> {
    if node.json_path == target_path {
        return Some(node);
    }
    let rest = target_path.strip_prefix(&node.json_path)?;
    if !rest.is_empty() && !rest.starts_with('.') && !rest.starts_with('[') {
        return None;
    }
    for child in &node.children {
        if let Some(found) = find_node_by_json_path(child, target_path) {
            return Some(found);
        }
    }
    None
}

fn format_child_json_path(parent_path: &str, key: &str) -> String {
    let is_ident = !key.is_empty()
        && key
            .chars()
            .enumerate()
            .all(|(i, c)| (i == 0 && (c.is_ascii_alphabetic() || c == '_')) || (i > 0 && (c.is_ascii_alphanumeric() || c == '_')));
    if is_ident {
        format!("{parent_path}.{key}")
    } else {
        let escaped = key.replace('\\', "\\\\").replace('"', "\\\"");
        format!("{parent_path}[\"{escaped}\"]")
    }
}

fn truncate_scalar_preview(s: &str, max_chars: usize) -> String {
    let one_line = s.replace('\n', "⏎");
    let mut chars = one_line.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn serde_value_to_node(key: String, json_path: String, val: &serde_json::Value) -> StructuredNode {
    match val {
        serde_json::Value::Null => StructuredNode {
            key,
            kind: NodeKind::Null,
            summary: "null".to_string(),
            raw_value: "null".to_string(),
            json_path,
            children: Vec::new(),
        },
        serde_json::Value::Bool(b) => {
            let s = b.to_string();
            StructuredNode {
                key,
                kind: NodeKind::Bool,
                summary: s.clone(),
                raw_value: s,
                json_path,
                children: Vec::new(),
            }
        }
        serde_json::Value::Number(n) => {
            let s = n.to_string();
            StructuredNode {
                key,
                kind: NodeKind::Number,
                summary: s.clone(),
                raw_value: s,
                json_path,
                children: Vec::new(),
            }
        }
        serde_json::Value::String(s) => StructuredNode {
            key,
            kind: NodeKind::String,
            summary: format!("\"{}\"", truncate_scalar_preview(s, 72)),
            raw_value: s.clone(),
            json_path,
            children: Vec::new(),
        },
        serde_json::Value::Array(items) => {
            let children: Vec<StructuredNode> = items
                .iter()
                .enumerate()
                .map(|(idx, item)| {
                    serde_value_to_node(
                        format!("[{idx}]"),
                        format!("{json_path}[{idx}]"),
                        item,
                    )
                })
                .collect();
            let summary = if children.is_empty() {
                "[]".to_string()
            } else {
                format!("[{}]", children.len())
            };
            StructuredNode {
                key,
                kind: NodeKind::Array,
                summary,
                // Keep container raw_value empty; serialize lazily on copy click.
                raw_value: String::new(),
                json_path,
                children,
            }
        }
        serde_json::Value::Object(map) => {
            let children: Vec<StructuredNode> = map
                .iter()
                .map(|(k, v)| {
                    serde_value_to_node(
                        k.clone(),
                        format_child_json_path(&json_path, k),
                        v,
                    )
                })
                .collect();
            let summary = if children.is_empty() {
                "{}".to_string()
            } else {
                format!("{{{}}}", children.len())
            };
            StructuredNode {
                key,
                kind: NodeKind::Object,
                summary,
                raw_value: String::new(),
                json_path,
                children,
            }
        }
    }
}

pub(in crate::ui::preview_pane) fn parse_json_tree(input: &str) -> Result<StructuredNode, String> {
    let trimmed = input.strip_prefix('\u{FEFF}').unwrap_or(input).trim();
    if trimmed.is_empty() {
        return Err(i18n::t("preview.structured.json_empty").to_string());
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| {
        i18n::tf(
            "preview.structured.json_syntax_err",
            &[
                ("line", &e.line().to_string()),
                ("col", &e.column().to_string()),
                ("err", &e.to_string()),
            ],
        )
    })?;
    Ok(serde_value_to_node("$".to_string(), "$".to_string(), &val))
}

#[derive(Debug, Clone)]
enum YamlVal {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Seq(Vec<YamlVal>),
    Map(Vec<(String, YamlVal)>),
}

impl YamlVal {
    fn to_structured_node(&self, key: String, json_path: String) -> StructuredNode {
        match self {
            YamlVal::Null => StructuredNode {
                key,
                kind: NodeKind::Null,
                summary: "null".to_string(),
                raw_value: "null".to_string(),
                json_path,
                children: Vec::new(),
            },
            YamlVal::Bool(b) => {
                let s = b.to_string();
                StructuredNode {
                    key,
                    kind: NodeKind::Bool,
                    summary: s.clone(),
                    raw_value: s,
                    json_path,
                    children: Vec::new(),
                }
            }
            YamlVal::Number(n) => StructuredNode {
                key,
                kind: NodeKind::Number,
                summary: n.clone(),
                raw_value: n.clone(),
                json_path,
                children: Vec::new(),
            },
            YamlVal::String(s) => StructuredNode {
                key,
                kind: NodeKind::String,
                summary: format!("\"{}\"", truncate_scalar_preview(s, 72)),
                raw_value: s.clone(),
                json_path,
                children: Vec::new(),
            },
            YamlVal::Seq(items) => {
                let children: Vec<StructuredNode> = items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| v.to_structured_node(format!("[{i}]"), format!("{json_path}[{i}]")))
                    .collect();
                let summary = if children.is_empty() {
                    "[]".to_string()
                } else {
                    format!("[{}]", children.len())
                };
                StructuredNode {
                    key,
                    kind: NodeKind::Array,
                    summary,
                    raw_value: String::new(),
                    json_path,
                    children,
                }
            }
            YamlVal::Map(entries) => {
                let children: Vec<StructuredNode> = entries
                    .iter()
                    .map(|(k, v)| {
                        v.to_structured_node(k.clone(), format_child_json_path(&json_path, k))
                    })
                    .collect();
                let summary = if children.is_empty() {
                    "{}".to_string()
                } else {
                    format!("{{{}}}", children.len())
                };
                StructuredNode {
                    key,
                    kind: NodeKind::Object,
                    summary,
                    raw_value: String::new(),
                    json_path,
                    children,
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
struct YamlLine<'a> {
    line_no: usize,
    indent: usize,
    trimmed: &'a str,
}

fn strip_yaml_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;

    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'{' => brace_depth += 1,
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'#' if brace_depth == 0
                && bracket_depth == 0
                && (i == 0 || bytes[i - 1].is_ascii_whitespace()) =>
            {
                return s[..i].trim_end();
            }
            _ => {}
        }
        i += 1;
    }
    s.trim_end()
}

fn split_yaml_mapping_entry(s: &str) -> Result<Option<(&str, &str)>, String> {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;

    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'{' => brace_depth += 1,
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b':' if brace_depth == 0 && bracket_depth == 0 => {
                let next_is_sep = i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace();
                if next_is_sep {
                    let key_part = s[..i].trim();
                    let val_part = s[i + 1..].trim();
                    if key_part.is_empty() {
                        return Err(i18n::t("preview.structured.yaml_empty_key").to_string());
                    }
                    return Ok(Some((key_part, val_part)));
                }
            }
            _ => {}
        }
        i += 1;
    }

    if in_double || in_single {
        return Err(i18n::t("preview.structured.yaml_unclosed_quote").to_string());
    }
    Ok(None)
}

fn unquote_yaml_string(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if let Some(inner) = t.strip_prefix('"') {
        let inner = inner
            .strip_suffix('"')
            .ok_or_else(|| i18n::t("preview.structured.yaml_unclosed_dquote").to_string())?;
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch != '\\' {
                out.push(ch);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('/') => out.push('/'),
                Some('0') => out.push('\0'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let code = u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .ok_or_else(|| {
                            i18n::tf("preview.structured.yaml_bad_escape_u", &[("hex", &hex)])
                        })?;
                    out.push(code);
                }
                Some(other) => out.push(other),
                None => {
                    return Err(i18n::t("preview.structured.yaml_truncated_escape").to_string());
                }
            }
        }
        return Ok(out);
    }
    if let Some(inner) = t.strip_prefix('\'') {
        let inner = inner
            .strip_suffix('\'')
            .ok_or_else(|| i18n::t("preview.structured.yaml_unclosed_squote").to_string())?;
        return Ok(inner.replace("''", "'"));
    }
    Ok(t.to_string())
}

fn parse_yaml_scalar(raw: &str) -> Result<YamlVal, String> {
    let t = raw.trim();
    if t.is_empty() || t == "~" || matches!(t, "null" | "Null" | "NULL") {
        return Ok(YamlVal::Null);
    }
    if (t.starts_with('"') && t.len() >= 2) || (t.starts_with('\'') && t.len() >= 2) {
        return Ok(YamlVal::String(unquote_yaml_string(t)?));
    }
    if t.starts_with('"') || t.starts_with('\'') {
        return Err(i18n::t("preview.structured.yaml_scalar_quote").to_string());
    }
    if matches!(t, "true" | "True" | "TRUE") {
        return Ok(YamlVal::Bool(true));
    }
    if matches!(t, "false" | "False" | "FALSE") {
        return Ok(YamlVal::Bool(false));
    }
    if is_yaml_number_token(t) {
        return Ok(YamlVal::Number(t.to_string()));
    }
    Ok(YamlVal::String(t.to_string()))
}

fn is_yaml_number_token(t: &str) -> bool {
    if t.starts_with("0x") || t.starts_with("0X") {
        return t.len() > 2 && t[2..].chars().all(|c| c.is_ascii_hexdigit());
    }
    if t.parse::<i64>().is_ok() {
        return true;
    }
    if let Ok(f) = t.parse::<f64>() {
        return f.is_finite()
            && t.bytes()
                .any(|b| b.is_ascii_digit());
    }
    false
}

struct FlowParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> FlowParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<YamlVal, String> {
        self.skip_ws();
        let Some(ch) = self.rest().chars().next() else {
            return Ok(YamlVal::Null);
        };
        match ch {
            '[' => self.parse_seq(),
            '{' => self.parse_map(),
            '"' | '\'' => {
                let s = self.parse_quoted()?;
                Ok(YamlVal::String(s))
            }
            _ => {
                let start = self.pos;
                while let Some(c) = self.rest().chars().next() {
                    if matches!(c, ',' | ']' | '}') {
                        break;
                    }
                    self.pos += c.len_utf8();
                }
                parse_yaml_scalar(self.src[start..self.pos].trim())
            }
        }
    }

    fn parse_quoted(&mut self) -> Result<String, String> {
        let quote = self
            .rest()
            .chars()
            .next()
            .ok_or_else(|| i18n::t("preview.structured.yaml_expected_quote").to_string())?;
        let start = self.pos;
        self.pos += quote.len_utf8();
        while let Some(c) = self.rest().chars().next() {
            if quote == '"' && c == '\\' {
                self.pos += 1;
                if let Some(esc) = self.rest().chars().next() {
                    self.pos += esc.len_utf8();
                }
                continue;
            }
            if quote == '\'' && c == '\'' {
                self.pos += 1;
                if self.rest().starts_with('\'') {
                    self.pos += 1;
                    continue;
                }
                return unquote_yaml_string(&self.src[start..self.pos]);
            }
            self.pos += c.len_utf8();
            if c == quote {
                return unquote_yaml_string(&self.src[start..self.pos]);
            }
        }
        Err(i18n::t("preview.structured.yaml_flow_unclosed_str").to_string())
    }

    fn parse_seq(&mut self) -> Result<YamlVal, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with(']') {
                self.pos += 1;
                return Ok(YamlVal::Seq(items));
            }
            if self.rest().is_empty() {
                return Err(i18n::t("preview.structured.yaml_unclosed_bracket").to_string());
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if !self.rest().starts_with(']') {
                return Err(i18n::t("preview.structured.yaml_expected_comma_bracket").to_string());
            }
        }
    }

    fn parse_map(&mut self) -> Result<YamlVal, String> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with('}') {
                self.pos += 1;
                return Ok(YamlVal::Map(entries));
            }
            if self.rest().is_empty() {
                return Err(i18n::t("preview.structured.yaml_unclosed_brace").to_string());
            }
            let key = if self.rest().starts_with('"') || self.rest().starts_with('\'') {
                self.parse_quoted()?
            } else {
                let start = self.pos;
                while let Some(c) = self.rest().chars().next() {
                    if matches!(c, ':' | ',' | '}') {
                        break;
                    }
                    self.pos += c.len_utf8();
                }
                self.src[start..self.pos].trim().to_string()
            };
            if key.is_empty() {
                return Err(i18n::t("preview.structured.yaml_flow_empty_key").to_string());
            }
            self.skip_ws();
            if !self.rest().starts_with(':') {
                return Err(i18n::tf(
                    "preview.structured.yaml_expected_colon",
                    &[("key", &key)],
                ));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if !self.rest().starts_with('}') {
                return Err(i18n::t("preview.structured.yaml_expected_comma_brace").to_string());
            }
        }
    }
}

fn parse_yaml_flow(raw: &str) -> Result<YamlVal, String> {
    let mut parser = FlowParser::new(raw.trim());
    let val = parser.parse_value()?;
    parser.skip_ws();
    if !parser.rest().is_empty() {
        return Err(i18n::tf(
            "preview.structured.yaml_trailing_flow",
            &[("rest", parser.rest())],
        ));
    }
    Ok(val)
}

struct YamlBlockParser<'a> {
    lines: Vec<YamlLine<'a>>,
    idx: usize,
    anchors: HashMap<String, YamlVal>,
}

impl<'a> YamlBlockParser<'a> {
    fn peek(&self) -> Option<&YamlLine<'a>> {
        self.lines.get(self.idx)
    }

    fn parse_inline_or_anchor(&mut self, text: &str, line_no: usize) -> Result<YamlVal, String> {
        let t = text.trim();
        if let Some(alias_name) = t.strip_prefix('*') {
            let name = alias_name.trim();
            return self.anchors.get(name).cloned().ok_or_else(|| {
                i18n::tf(
                    "preview.structured.yaml_line_unknown_alias",
                    &[("line", &line_no.to_string()), ("name", name)],
                )
            });
        }
        if let Some(rest) = t.strip_prefix('&') {
            let mut split = rest.splitn(2, char::is_whitespace);
            let anchor = split.next().unwrap_or("").trim();
            let tail = split.next().unwrap_or("").trim();
            if anchor.is_empty() {
                return Err(i18n::tf(
                    "preview.structured.yaml_line_empty_anchor",
                    &[("line", &line_no.to_string())],
                ));
            }
            let val = if tail.is_empty() {
                YamlVal::Null
            } else {
                self.parse_inline_value(tail, line_no)?
            };
            self.anchors.insert(anchor.to_string(), val.clone());
            return Ok(val);
        }
        self.parse_inline_value(t, line_no)
    }

    fn parse_inline_value(&self, t: &str, line_no: usize) -> Result<YamlVal, String> {
        let line_s = line_no.to_string();
        if t.starts_with('[') || t.starts_with('{') {
            parse_yaml_flow(t)
                .map_err(|e| i18n::tf("preview.structured.yaml_line_err", &[("line", &line_s), ("err", &e)]))
        } else {
            parse_yaml_scalar(t)
                .map_err(|e| i18n::tf("preview.structured.yaml_line_err", &[("line", &line_s), ("err", &e)]))
        }
    }

    fn parse_block_scalar(
        &mut self,
        header: &str,
        parent_indent: usize,
        raw_all_lines: &[&str],
        header_line_no: usize,
    ) -> String {
        let folded = header.starts_with('>');
        let strip_chomp = header.contains('-');
        let keep_chomp = header.contains('+');

        // Advance past any parsed lines whose line_no falls within the indented block scalar
        let mut collected: Vec<String> = Vec::new();
        let mut content_indent: Option<usize> = None;
        let mut scan_line_no = header_line_no + 1;

        while scan_line_no <= raw_all_lines.len() {
            let raw_line = raw_all_lines[scan_line_no - 1].trim_end_matches('\r');
            if raw_line.trim().is_empty() {
                collected.push(String::new());
                scan_line_no += 1;
                continue;
            }
            let ind = raw_line.bytes().take_while(|&b| b == b' ').count();
            if ind <= parent_indent {
                break;
            }
            let base = *content_indent.get_or_insert(ind);
            let slice_from = base.min(raw_line.len());
            collected.push(raw_line[slice_from..].to_string());
            scan_line_no += 1;
        }

        // Advance self.idx past all lines consumed by the block scalar
        while let Some(next_line) = self.peek() {
            if next_line.line_no < scan_line_no {
                self.idx += 1;
            } else {
                break;
            }
        }

        while !keep_chomp && collected.last().is_some_and(String::is_empty) {
            collected.pop();
        }

        let mut joined = if folded {
            let mut out = String::new();
            for (i, line) in collected.iter().enumerate() {
                if i > 0 {
                    if line.is_empty() || collected[i - 1].is_empty() {
                        out.push('\n');
                    } else {
                        out.push(' ');
                    }
                }
                out.push_str(line);
            }
            out
        } else {
            collected.join("\n")
        };

        if !strip_chomp && !joined.is_empty() {
            joined.push('\n');
        }
        joined
    }

    fn parse_node(
        &mut self,
        min_indent: usize,
        raw_all_lines: &[&str],
    ) -> Result<YamlVal, String> {
        let Some(first) = self.peek().cloned() else {
            return Ok(YamlVal::Null);
        };
        if first.indent < min_indent {
            return Ok(YamlVal::Null);
        }

        if is_yaml_sequence_line(first.trimmed) {
            self.parse_sequence(first.indent, raw_all_lines)
        } else if split_yaml_mapping_entry(first.trimmed)
            .map_err(|e| {
                i18n::tf(
                    "preview.structured.yaml_line_err",
                    &[("line", &first.line_no.to_string()), ("err", &e)],
                )
            })?
            .is_some()
        {
            self.parse_mapping(first.indent, raw_all_lines)
        } else if first.trimmed.starts_with('[') || first.trimmed.starts_with('{') {
            self.idx += 1;
            let collected = self.collect_multiline_flow(first.trimmed, first.line_no)?;
            self.parse_inline_value(&collected, first.line_no)
        } else {
            self.idx += 1;
            self.parse_inline_or_anchor(first.trimmed, first.line_no)
        }
    }

    fn parse_sequence(
        &mut self,
        seq_indent: usize,
        raw_all_lines: &[&str],
    ) -> Result<YamlVal, String> {
        let mut items = Vec::new();
        while let Some(line) = self.peek().cloned() {
            if line.indent < seq_indent {
                break;
            }
            if line.indent > seq_indent {
                return Err(i18n::tf(
                    "preview.structured.yaml_line_seq_indent",
                    &[("line", &line.line_no.to_string())],
                ));
            }
            if !is_yaml_sequence_line(line.trimmed) {
                break;
            }

            self.idx += 1;
            let rest = line.trimmed.strip_prefix('-').unwrap_or("").trim_start();

            if rest.is_empty() {
                let val = if let Some(next) = self.peek()
                    && next.indent > seq_indent
                {
                    self.parse_node(seq_indent + 1, raw_all_lines)?
                } else {
                    YamlVal::Null
                };
                items.push(val);
                continue;
            }

            if is_yaml_block_scalar_header(rest) {
                let text = self.parse_block_scalar(rest, seq_indent, raw_all_lines, line.line_no);
                items.push(YamlVal::String(text));
                continue;
            }

            // Inline mapping inside sequence item (`- key: val`)
            if let Some((raw_k, raw_v)) = split_yaml_mapping_entry(rest).map_err(|e| {
                i18n::tf(
                    "preview.structured.yaml_line_err",
                    &[("line", &line.line_no.to_string()), ("err", &e)],
                )
            })? {
                let item_col = line.indent + 2;
                let first_key = unquote_yaml_string(raw_k).map_err(|e| {
                    i18n::tf(
                        "preview.structured.yaml_line_err",
                        &[("line", &line.line_no.to_string()), ("err", &e)],
                    )
                })?;
                let first_val = self.parse_mapping_value(
                    raw_v,
                    item_col,
                    line.line_no,
                    raw_all_lines,
                )?;
                let mut entries = vec![(first_key, first_val)];

                // Read any continuation keys aligned at item_col
                if let Some(next) = self.peek()
                    && next.indent == item_col
                    && !is_yaml_sequence_line(next.trimmed)
                {
                    if let YamlVal::Map(extra) = self.parse_mapping(item_col, raw_all_lines)? {
                        entries.extend(extra);
                    }
                }
                items.push(YamlVal::Map(entries));
                continue;
            }

            if rest.starts_with('[') || rest.starts_with('{') {
                let collected = self.collect_multiline_flow(rest, line.line_no)?;
                items.push(self.parse_inline_value(&collected, line.line_no)?);
                continue;
            }

            items.push(self.parse_inline_or_anchor(rest, line.line_no)?);
        }
        Ok(YamlVal::Seq(items))
    }

    fn parse_mapping(
        &mut self,
        map_indent: usize,
        raw_all_lines: &[&str],
    ) -> Result<YamlVal, String> {
        let mut entries: Vec<(String, YamlVal)> = Vec::new();
        while let Some(line) = self.peek().cloned() {
            if line.indent < map_indent {
                break;
            }
            if line.indent > map_indent {
                return Err(i18n::tf(
                    "preview.structured.yaml_line_map_indent",
                    &[
                        ("line", &line.line_no.to_string()),
                        ("expected", &map_indent.to_string()),
                        ("got", &line.indent.to_string()),
                    ],
                ));
            }
            if is_yaml_sequence_line(line.trimmed) {
                break;
            }
            let Some((raw_k, raw_v)) = split_yaml_mapping_entry(line.trimmed).map_err(|e| {
                i18n::tf(
                    "preview.structured.yaml_line_err",
                    &[("line", &line.line_no.to_string()), ("err", &e)],
                )
            })?
            else {
                return Err(i18n::tf(
                    "preview.structured.yaml_line_expected_kv",
                    &[("line", &line.line_no.to_string())],
                ));
            };

            self.idx += 1;
            let key = unquote_yaml_string(raw_k).map_err(|e| {
                i18n::tf(
                    "preview.structured.yaml_line_err",
                    &[("line", &line.line_no.to_string()), ("err", &e)],
                )
            })?;
            let val = self.parse_mapping_value(raw_v, map_indent, line.line_no, raw_all_lines)?;

            if key == "<<"
                && let YamlVal::Map(merged) = val
            {
                for (mk, mv) in merged {
                    if !entries.iter().any(|(ek, _)| ek == &mk) {
                        entries.push((mk, mv));
                    }
                }
            } else if let Some(existing) = entries.iter_mut().find(|(ek, _)| ek == &key) {
                existing.1 = val;
            } else {
                entries.push((key, val));
            }
        }
        Ok(YamlVal::Map(entries))
    }

    fn parse_mapping_value(
        &mut self,
        raw_v: &str,
        key_indent: usize,
        line_no: usize,
        raw_all_lines: &[&str],
    ) -> Result<YamlVal, String> {
        let v = raw_v.trim();
        if is_yaml_block_scalar_header(v) {
            let text = self.parse_block_scalar(v, key_indent, raw_all_lines, line_no);
            return Ok(YamlVal::String(text));
        }

        if let Some(rest) = v.strip_prefix('&') {
            let mut split = rest.splitn(2, char::is_whitespace);
            let anchor = split.next().unwrap_or("").trim();
            let tail = split.next().unwrap_or("").trim();
            if anchor.is_empty() {
                return Err(i18n::tf(
                    "preview.structured.yaml_line_empty_anchor",
                    &[("line", &line_no.to_string())],
                ));
            }
            let val = if tail.is_empty() {
                if let Some(next) = self.peek()
                    && next.indent > key_indent
                {
                    self.parse_node(key_indent + 1, raw_all_lines)?
                } else {
                    YamlVal::Null
                }
            } else {
                self.parse_inline_value(tail, line_no)?
            };
            self.anchors.insert(anchor.to_string(), val.clone());
            return Ok(val);
        }

        if v.is_empty() {
            if let Some(next) = self.peek()
                && (next.indent > key_indent
                    || (next.indent == key_indent && is_yaml_sequence_line(next.trimmed)))
            {
                return self.parse_node(next.indent, raw_all_lines);
            }
            return Ok(YamlVal::Null);
        }

        if v.starts_with('[') || v.starts_with('{') {
            let collected = self.collect_multiline_flow(v, line_no)?;
            return self.parse_inline_value(&collected, line_no);
        }

        self.parse_inline_or_anchor(v, line_no)
    }

    fn collect_multiline_flow(&mut self, first: &str, line_no: usize) -> Result<String, String> {
        let mut buf = first.to_string();
        while !flow_delimiters_balanced(&buf) {
            let Some(next) = self.peek().cloned() else {
                return Err(i18n::tf(
                    "preview.structured.yaml_multiline_flow",
                    &[("line", &line_no.to_string())],
                ));
            };
            self.idx += 1;
            buf.push(' ');
            buf.push_str(next.trimmed);
        }
        Ok(buf)
    }
}

fn is_yaml_sequence_line(trimmed: &str) -> bool {
    trimmed == "-" || trimmed.starts_with("- ") || trimmed.starts_with("-\t")
}

fn is_yaml_block_scalar_header(v: &str) -> bool {
    let t = v.trim();
    if !(t.starts_with('|') || t.starts_with('>')) {
        return false;
    }
    t[1..].chars().all(|c| c == '+' || c == '-' || c.is_ascii_digit())
}

fn flow_delimiters_balanced(s: &str) -> bool {
    let mut depth = 0i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if in_double {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_double = false;
            }
        } else if in_single {
            if c == '\'' {
                if i + 1 < chars.len() && chars[i + 1] == '\'' {
                    i += 1;
                } else {
                    in_single = false;
                }
            }
        } else {
            match c {
                '"' => in_double = true,
                '\'' => in_single = true,
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                _ => {}
            }
        }
        i += 1;
    }
    depth <= 0 && !in_single && !in_double
}

/// Pure Rust indentation-aware YAML parser producing a [`StructuredNode`] tree.
pub(in crate::ui::preview_pane) fn parse_yaml_tree(input: &str) -> Result<StructuredNode, String> {
    let clean = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let raw_all_lines: Vec<&str> = clean.lines().collect();

    let mut documents: Vec<Vec<YamlLine<'_>>> = vec![Vec::new()];
    for (idx, raw) in raw_all_lines.iter().enumerate() {
        let line_no = idx + 1;
        let line_no_cr = raw.trim_end_matches('\r');
        let leading_ws: String = line_no_cr.chars().take_while(|c| c.is_whitespace()).collect();
        if leading_ws.contains('\t') {
            return Err(i18n::tf(
                "preview.structured.yaml_tab_indent",
                &[("line", &line_no.to_string())],
            ));
        }
        let no_comment = strip_yaml_comment(line_no_cr);
        let trimmed = no_comment.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "---" || trimmed.starts_with("--- ") {
            if !documents.last().is_some_and(Vec::is_empty) {
                documents.push(Vec::new());
            }
            let after_sep = trimmed.strip_prefix("---").unwrap_or("").trim();
            if !after_sep.is_empty()
                && let Some(doc) = documents.last_mut()
            {
                doc.push(YamlLine {
                    line_no,
                    indent: leading_ws.len() + 4,
                    trimmed: after_sep,
                });
            }
            continue;
        }
        if trimmed == "..." {
            if !documents.last().is_some_and(Vec::is_empty) {
                documents.push(Vec::new());
            }
            continue;
        }
        if let Some(doc) = documents.last_mut() {
            doc.push(YamlLine {
                line_no,
                indent: leading_ws.len(),
                trimmed,
            });
        }
    }

    while documents.len() > 1 && documents.last().is_some_and(Vec::is_empty) {
        documents.pop();
    }

    if documents.len() == 1 && documents[0].is_empty() {
        return Ok(YamlVal::Null.to_structured_node("$".to_string(), "$".to_string()));
    }

    let mut parsed_docs = Vec::with_capacity(documents.len());
    for doc_lines in documents {
        if doc_lines.is_empty() {
            continue;
        }
        let mut parser = YamlBlockParser {
            lines: doc_lines,
            idx: 0,
            anchors: HashMap::new(),
        };
        let val = parser.parse_node(0, &raw_all_lines)?;
        if let Some(leftover) = parser.peek() {
            return Err(i18n::tf(
                "preview.structured.yaml_unexpected_token",
                &[
                    ("line", &leftover.line_no.to_string()),
                    ("token", leftover.trimmed),
                ],
            ));
        }
        parsed_docs.push(val);
    }

    let root = if parsed_docs.len() == 1 {
        parsed_docs.into_iter().next().unwrap_or(YamlVal::Null)
    } else {
        YamlVal::Seq(parsed_docs)
    };
    Ok(root.to_structured_node("$".to_string(), "$".to_string()))
}

pub(in crate::ui::preview_pane) fn build_csv_viewer(
    pane: &super::super::PreviewPane,
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    page: &adw::TabPage,
    item: &PreviewItem,
    path: &Path,
    content: &str,
) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
    let force_tab = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"));

    let mode_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch"])
        .build();
    let table_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.structured.table_btn"))
        .active(true)
        .tooltip_text(i18n::t("preview.structured.table_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let code_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.common.code"))
        .tooltip_text(i18n::t("preview.structured.code_edit_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    code_toggle.set_group(Some(&table_toggle));
    mode_box.append(&table_toggle);
    mode_box.append(&code_toggle);
    meta_bar.append(&mode_box);

    let table_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    let filter_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "structured-toolbar"])
        .build();
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("preview.structured.table_filter_placeholder"))
        .hexpand(true)
        .css_classes(["files-filter-entry"])
        .build();
    let stats_pill = gtk::Label::builder()
        .label("")
        .valign(gtk::Align::Center)
        .css_classes(["caption", "dim-label", "monospace", "structured-count-pill"])
        .build();
    filter_bar.append(&search_entry);
    filter_bar.append(&stats_pill);
    table_page.append(&filter_bar);

    let trunc_banner = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .margin_top(6)
        .margin_start(10)
        .margin_end(10)
        .css_classes(["caption", "dim-label", "structured-trunc-note"])
        .build();
    table_page.append(&trunc_banner);

    let grid_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .vexpand(true)
        .hexpand(true)
        .build();
    let table_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&grid_host)
        .build();
    table_page.append(&table_scroller);

    // Code editor host
    let (code_host, built) = build_code_host_with_toolbar(pane, page, item, path, content);

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(120)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&table_page, Some("table"));
    stack.add_named(&code_host, Some("code"));
    stack.set_visible_child_name("table");
    container.append(&stack);

    let table_state = Rc::new(RefCell::new(parse_delimited_table(content, force_tab)));
    let sort_state: Rc<Cell<Option<(usize, SortDirection)>>> = Rc::new(Cell::new(None));

    let rebuild_grid: Rc<dyn Fn()> = {
        let table_state = Rc::clone(&table_state);
        let sort_state = Rc::clone(&sort_state);
        let search_weak = search_entry.downgrade();
        let stats_pill = stats_pill.clone();
        let trunc_banner = trunc_banner.clone();
        let grid_host = grid_host.clone();
        let self_ref: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));

        let cb: Rc<dyn Fn()> = {
            let self_weak = Rc::downgrade(&self_ref);
            Rc::new(move || {
                while let Some(child) = grid_host.first_child() {
                    grid_host.remove(&child);
                }

                let tbl = table_state.borrow();
                if tbl.headers.is_empty() && tbl.rows.is_empty() {
                    stats_pill.set_label(&i18n::tn("preview.structured.csv_rows", 0));
                    trunc_banner.set_visible(false);
                    let empty = gtk::Label::builder()
                        .label(i18n::t("preview.structured.table_empty"))
                        .margin_top(24)
                        .css_classes(["dim-label", "caption"])
                        .build();
                    grid_host.append(&empty);
                    return;
                }

                let query = search_weak
                    .upgrade()
                    .map(|e| e.text().trim().to_lowercase())
                    .unwrap_or_default();
                let mut indices: Vec<usize> = tbl
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| {
                        query.is_empty()
                            || row.iter().any(|cell| contains_prelowered(cell, &query))
                    })
                    .map(|(i, _)| i)
                    .collect();

                if let Some((col, dir)) = sort_state.get()
                    && col < tbl.headers.len()
                {
                    indices.sort_by(|&ia, &ib| {
                        let ord = compare_csv_cells(&tbl.rows[ia][col], &tbl.rows[ib][col]);
                        match dir {
                            SortDirection::Asc => ord,
                            SortDirection::Desc => ord.reverse(),
                        }
                    });
                }

                let matched_count = indices.len();
                let shown_count = matched_count.min(MAX_CSV_DISPLAY_ROWS);
                let col_count = tbl.headers.len();

                if query.is_empty() {
                    if tbl.total_rows > shown_count {
                        stats_pill.set_label(&i18n::tf(
                            "preview.structured.csv_showing_of",
                            &[
                                ("shown", &shown_count.to_string()),
                                ("total", &tbl.total_rows.to_string()),
                                ("cols", &col_count.to_string()),
                            ],
                        ));
                    } else {
                        stats_pill.set_label(&i18n::tf(
                            "preview.structured.csv_total",
                            &[
                                ("rows", &tbl.total_rows.to_string()),
                                ("cols", &col_count.to_string()),
                            ],
                        ));
                    }
                } else {
                    stats_pill.set_label(&i18n::tf(
                        "preview.structured.csv_found",
                        &[
                            ("matched", &matched_count.to_string()),
                            ("shown", &shown_count.to_string()),
                            ("cols", &col_count.to_string()),
                        ],
                    ));
                }

                if tbl.truncated || matched_count > shown_count {
                    let total_for_banner = if query.is_empty() { tbl.total_rows } else { matched_count };
                    trunc_banner.set_label(&i18n::tf(
                        "preview.structured.csv_limit_notice",
                        &[
                            ("shown", &shown_count.to_string()),
                            ("total", &total_for_banner.to_string()),
                            ("limit", &MAX_CSV_DISPLAY_ROWS.to_string()),
                        ],
                    ));
                    trunc_banner.set_visible(true);
                } else {
                    trunc_banner.set_visible(false);
                }

                let grid = gtk::Grid::builder()
                    .column_spacing(0)
                    .row_spacing(0)
                    .margin_top(6)
                    .margin_bottom(10)
                    .margin_start(8)
                    .margin_end(8)
                    .css_classes(["structured-table-grid"])
                    .build();

                // Clickable header cells
                for (col_idx, hdr) in tbl.headers.iter().enumerate() {
                    let indicator = match sort_state.get() {
                        Some((sc, SortDirection::Asc)) if sc == col_idx => " ▲",
                        Some((sc, SortDirection::Desc)) if sc == col_idx => " ▼",
                        _ => "",
                    };
                    let title = if hdr.is_empty() {
                        let col_num = (col_idx + 1).to_string();
                        i18n::tf("preview.structured.col_default", &[("n", &col_num)])
                    } else {
                        hdr.clone()
                    };
                    let hdr_btn = gtk::Button::builder()
                        .label(format!("{title}{indicator}"))
                        .focus_on_click(false)
                        .tooltip_text(i18n::tf("preview.structured.sort_by_tip", &[("col", &title)]))
                        .css_classes(["flat", "caption", "structured-table-header-btn"])
                        .build();
                    let ss = Rc::clone(&sort_state);
                    let weak_cb = self_weak.clone();
                    hdr_btn.connect_clicked(move |_| {
                        let next = match ss.get() {
                            Some((sc, SortDirection::Asc)) if sc == col_idx => {
                                Some((col_idx, SortDirection::Desc))
                            }
                            Some((sc, SortDirection::Desc)) if sc == col_idx => None,
                            _ => Some((col_idx, SortDirection::Asc)),
                        };
                        ss.set(next);
                        if let Some(cell) = weak_cb.upgrade()
                            && let Some(ref f) = *cell.borrow()
                        {
                            f();
                        }
                    });
                    grid.attach(&hdr_btn, col_idx as i32, 0, 1, 1);
                }

                for (vis_row_idx, &row_idx) in indices.iter().take(MAX_CSV_DISPLAY_ROWS).enumerate() {
                    let row = &tbl.rows[row_idx];
                    let is_alt = vis_row_idx % 2 == 1;
                    for (col_idx, cell_val) in row.iter().enumerate() {
                        let single_line = cell_val.replace('\n', " ↵ ");
                        let lbl = gtk::Label::builder()
                            .label(&single_line)
                            .halign(gtk::Align::Fill)
                            .xalign(0.0)
                            .ellipsize(gtk::pango::EllipsizeMode::End)
                            .max_width_chars(42)
                            .css_classes(if is_alt {
                                vec!["caption", "monospace", "structured-table-cell", "structured-table-row-alt"]
                            } else {
                                vec!["caption", "monospace", "structured-table-cell"]
                            })
                            .build();
                        if cell_val.chars().count() > 36 || cell_val.contains('\n') {
                            lbl.set_tooltip_text(Some(cell_val));
                        }
                        grid.attach(&lbl, col_idx as i32, (vis_row_idx + 1) as i32, 1, 1);
                    }
                }

                grid_host.append(&grid);
            })
        };

        *self_ref.borrow_mut() = Some(Rc::clone(&cb));
        cb
    };

    rebuild_grid();

    wire_debounced_search_changed(&search_entry, &grid_host, Rc::clone(&rebuild_grid));

    wire_code_toggle_and_search(
        &stack,
        "table",
        &code_toggle,
        &built.search,
        &built.editor,
        Rc::new(move |live_text| {
            *table_state.borrow_mut() = parse_delimited_table(live_text, force_tab);
            sort_state.set(None);
            rebuild_grid();
        }),
    );

    (Some(built.editor), Some(built.search))
}

#[derive(Clone)]
struct TreeNodeToggle {
    revealer: gtk::Revealer,
    chevron: gtk::Image,
}

pub(in crate::ui::preview_pane) fn build_json_yaml_viewer(
    pane: &super::super::PreviewPane,
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    page: &adw::TabPage,
    item: &PreviewItem,
    path: &Path,
    content: &str,
) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
    let is_yaml = is_yaml_extension(path);

    let mode_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch"])
        .build();
    let tree_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.structured.tree_btn"))
        .active(true)
        .tooltip_text(i18n::t("preview.structured.tree_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let code_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.common.code"))
        .tooltip_text(i18n::t("preview.structured.code_edit_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    code_toggle.set_group(Some(&tree_toggle));
    mode_box.append(&tree_toggle);
    mode_box.append(&code_toggle);
    meta_bar.append(&mode_box);

    let tree_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "structured-toolbar"])
        .build();
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("preview.structured.tree_filter_placeholder"))
        .hexpand(true)
        .css_classes(["files-filter-entry"])
        .build();
    let expand_all_btn = gtk::Button::builder()
        .label(i18n::t("preview.structured.expand_all"))
        .focus_on_click(false)
        .css_classes(["flat", "caption", "preview-mode-btn"])
        .build();
    let collapse_all_btn = gtk::Button::builder()
        .label(i18n::t("preview.structured.collapse_all"))
        .focus_on_click(false)
        .css_classes(["flat", "caption", "preview-mode-btn"])
        .build();
    let count_pill = gtk::Label::builder()
        .label("")
        .valign(gtk::Align::Center)
        .css_classes(["caption", "dim-label", "monospace", "structured-count-pill"])
        .build();
    toolbar.append(&search_entry);
    toolbar.append(&expand_all_btn);
    toolbar.append(&collapse_all_btn);
    toolbar.append(&count_pill);
    tree_page.append(&toolbar);

    let error_banner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(8)
        .margin_start(10)
        .margin_end(10)
        .visible(false)
        .css_classes(["error-card"])
        .build();
    let err_icon = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
    err_icon.add_css_class("tool-status-fail");
    let err_label = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    let err_to_code_btn = gtk::Button::builder()
        .label(i18n::t("preview.common.open_code"))
        .focus_on_click(false)
        .css_classes(["flat", "caption"])
        .build();
    error_banner.append(&err_icon);
    error_banner.append(&err_label);
    error_banner.append(&err_to_code_btn);
    tree_page.append(&error_banner);

    let tree_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(6)
        .margin_bottom(12)
        .margin_start(8)
        .margin_end(8)
        .vexpand(true)
        .hexpand(true)
        .build();
    let tree_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&tree_host)
        .build();
    tree_page.append(&tree_scroller);

    let (code_host, built) = build_code_host_with_toolbar(pane, page, item, path, content);

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(120)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&tree_page, Some("tree"));
    stack.add_named(&code_host, Some("code"));
    stack.set_visible_child_name("tree");
    container.append(&stack);

    let parse_source = move |raw: &str| -> Result<StructuredNode, String> {
        if is_yaml {
            parse_yaml_tree(raw)
        } else {
            parse_json_tree(raw)
        }
    };

    let parsed_state: Rc<RefCell<Result<StructuredNode, String>>> =
        Rc::new(RefCell::new(parse_source(content)));
    let toggles: Rc<RefCell<Vec<TreeNodeToggle>>> = Rc::new(RefCell::new(Vec::new()));

    let rebuild_tree: Rc<dyn Fn()> = {
        let parsed_state = Rc::clone(&parsed_state);
        let toggles = Rc::clone(&toggles);
        let search_weak = search_entry.downgrade();
        let error_banner = error_banner.clone();
        let err_label = err_label.clone();
        let count_pill = count_pill.clone();
        let tree_host = tree_host.clone();
        let eh = Rc::clone(&pane.event_handler);

        Rc::new(move || {
            while let Some(c) = tree_host.first_child() {
                tree_host.remove(&c);
            }
            toggles.borrow_mut().clear();

            match &*parsed_state.borrow() {
                Err(err_msg) => {
                    err_label.set_label(err_msg);
                    error_banner.set_visible(true);
                    count_pill.set_label(i18n::t("preview.structured.error_pill"));
                }
                Ok(root) => {
                    error_banner.set_visible(false);
                    let query = search_weak
                        .upgrade()
                        .map(|e| e.text().trim().to_lowercase())
                        .unwrap_or_default();
                    let display_root: Option<Cow<'_, StructuredNode>> = if query.is_empty() {
                        Some(Cow::Borrowed(root))
                    } else {
                        filter_structured_node(root, &query).map(Cow::Owned)
                    };
                    let Some(display_root) = display_root else {
                        count_pill.set_label(&i18n::tn("preview.structured.nodes", 0));
                        tree_host.append(
                            &gtk::Label::builder()
                                .label(i18n::t("preview.structured.no_matches"))
                                .margin_top(20)
                                .css_classes(["dim-label", "caption"])
                                .build(),
                        );
                        return;
                    };

                    let total_nodes = count_tree_nodes(display_root.as_ref());
                    let mut rendered_count = 0usize;
                    let mut toggles_acc = Vec::new();
                    let expand_all = !query.is_empty();
                    let root_widget = build_tree_node_widget(
                        display_root.as_ref(),
                        0,
                        expand_all,
                        &mut rendered_count,
                        &mut toggles_acc,
                        &parsed_state,
                        &eh,
                    );
                    *toggles.borrow_mut() = toggles_acc;
                    tree_host.append(&root_widget);

                    if total_nodes > rendered_count {
                        count_pill.set_label(&format!("{rendered_count} / {total_nodes}"));
                        tree_host.append(
                            &gtk::Label::builder()
                                .label(i18n::tf(
                                    "preview.structured.nodes_limit_notice",
                                    &[
                                        ("shown", &rendered_count.to_string()),
                                        ("total", &total_nodes.to_string()),
                                    ],
                                ))
                                .halign(gtk::Align::Start)
                                .wrap(true)
                                .margin_top(6)
                                .css_classes(["dim-label", "caption"])
                                .build(),
                        );
                    } else {
                        count_pill.set_label(&i18n::tn("preview.structured.nodes", total_nodes));
                    }
                }
            }
        })
    };

    rebuild_tree();

    wire_debounced_search_changed(&search_entry, &tree_host, Rc::clone(&rebuild_tree));
    {
        let toggles_destroy = Rc::clone(&toggles);
        tree_host.connect_destroy(move |_| {
            toggles_destroy.borrow_mut().clear();
        });
    }
    {
        let toggles = Rc::clone(&toggles);
        expand_all_btn.connect_clicked(move |_| {
            for t in toggles.borrow().iter() {
                t.revealer.set_reveal_child(true);
                t.chevron.set_icon_name(Some("agy-chevron-down-symbolic"));
            }
        });
    }
    {
        let toggles = Rc::clone(&toggles);
        collapse_all_btn.connect_clicked(move |_| {
            for t in toggles.borrow().iter() {
                t.revealer.set_reveal_child(false);
                t.chevron.set_icon_name(Some("agy-chevron-right-symbolic"));
            }
        });
    }
    {
        let code_btn = code_toggle.clone();
        err_to_code_btn.connect_clicked(move |_| {
            code_btn.set_active(true);
        });
    }

    wire_code_toggle_and_search(
        &stack,
        "tree",
        &code_toggle,
        &built.search,
        &built.editor,
        Rc::new(move |live_text| {
            *parsed_state.borrow_mut() = parse_source(live_text);
            rebuild_tree();
        }),
    );

    (Some(built.editor), Some(built.search))
}

fn build_code_host_with_toolbar(
    pane: &super::super::PreviewPane,
    page: &adw::TabPage,
    item: &PreviewItem,
    path: &Path,
    content: &str,
) -> (gtk::Box, super::editor::EditableFileBuild) {
    let code_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();
    let code_toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "structured-code-toolbar"])
        .build();
    let code_hint = gtk::Label::builder()
        .label(i18n::t("preview.structured.source_editor_hint"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();
    code_toolbar.append(&code_hint);
    code_host.append(&code_toolbar);

    let built = build_editable_file_view(pane, &code_host, &code_toolbar, page, item, path, content);
    (code_host, built)
}

fn wire_code_toggle_and_search(
    stack: &gtk::Stack,
    view_page_name: &'static str,
    code_toggle: &gtk::ToggleButton,
    search: &SearchBarHandle,
    editor: &EditableTabHandle,
    on_refresh_view: Rc<dyn Fn(&str)>,
) {
    {
        let code_btn = code_toggle.clone();
        search.revealer.connect_reveal_child_notify(move |rev| {
            if rev.reveals_child() && !code_btn.is_active() {
                code_btn.set_active(true);
            }
        });
    }
    {
        let stack = stack.clone();
        let search = search.clone();
        let editor = editor.clone();
        code_toggle.connect_toggled(move |btn| {
            if btn.is_active() {
                stack.set_visible_child_name("code");
            } else {
                search.hide_quietly();
                let live_text = editor.current_text();
                on_refresh_view(&live_text);
                stack.set_visible_child_name(view_page_name);
            }
        });
    }
}

fn count_tree_nodes(node: &StructuredNode) -> usize {
    1 + node.children.iter().map(count_tree_nodes).sum::<usize>()
}

fn filter_structured_node(node: &StructuredNode, query_lower: &str) -> Option<StructuredNode> {
    if query_lower.is_empty() {
        return Some(node.clone());
    }
    let is_container = matches!(node.kind, NodeKind::Object | NodeKind::Array);
    let self_matches = contains_prelowered(&node.key, query_lower)
        || (!is_container && contains_prelowered(&node.raw_value, query_lower))
        || contains_prelowered(&node.json_path, query_lower);

    if self_matches && node.children.is_empty() {
        return Some(node.clone());
    }

    let filtered_children: Vec<StructuredNode> = node
        .children
        .iter()
        .filter_map(|ch| filter_structured_node(ch, query_lower))
        .collect();

    if self_matches || !filtered_children.is_empty() {
        let mut cloned = node.clone();
        if !filtered_children.is_empty() {
            cloned.children = filtered_children;
        }
        Some(cloned)
    } else {
        None
    }
}

fn value_css_class(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Object | NodeKind::Array => "structured-val-container",
        NodeKind::String => "structured-val-string",
        NodeKind::Number => "structured-val-number",
        NodeKind::Bool => "structured-val-bool",
        NodeKind::Null => "structured-val-null",
    }
}

fn build_tree_node_widget(
    node: &StructuredNode,
    depth: usize,
    expand_all: bool,
    rendered_count: &mut usize,
    toggles: &mut Vec<TreeNodeToggle>,
    parsed_state: &Rc<RefCell<Result<StructuredNode, String>>>,
    event_handler: &PreviewEventHandler,
) -> gtk::Box {
    *rendered_count += 1;

    let wrapper = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .build();

    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["structured-tree-row"])
        .build();

    let has_children = !node.children.is_empty();
    let expanded_initially = has_children && (expand_all || depth < 2);

    let chevron_img = if has_children {
        gtk::Image::from_icon_name(if expanded_initially {
            "agy-chevron-down-symbolic"
        } else {
            "agy-chevron-right-symbolic"
        })
    } else {
        gtk::Image::from_icon_name("agy-chevron-right-symbolic")
    };
    if !has_children {
        chevron_img.set_opacity(0.0);
    }

    let chevron_btn = gtk::Button::builder()
        .child(&chevron_img)
        .focus_on_click(false)
        .sensitive(has_children)
        .css_classes(["flat", "circular", "structured-tree-chevron"])
        .build();
    row.append(&chevron_btn);

    let key_lbl = gtk::Label::builder()
        .label(format!("{}:", node.key))
        .halign(gtk::Align::Start)
        .css_classes(["caption", "monospace", "structured-key"])
        .build();
    row.append(&key_lbl);

    let val_lbl = gtk::Label::builder()
        .label(&node.summary)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "monospace", value_css_class(node.kind)])
        .build();
    if !matches!(node.kind, NodeKind::Object | NodeKind::Array)
        && (node.raw_value.chars().count() > 48 || node.raw_value.contains('\n'))
    {
        val_lbl.set_tooltip_text(Some(&node.raw_value));
    }
    row.append(&val_lbl);

    let copy_val_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text(i18n::t("preview.structured.copy_value_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn", "structured-row-action"])
        .build();
    if matches!(node.kind, NodeKind::Object | NodeKind::Array) {
        let weak_parsed = Rc::downgrade(parsed_state);
        let jp = node.json_path.clone();
        let fallback_summary = node.summary.clone();
        let eh = Rc::clone(event_handler);
        copy_val_btn.connect_clicked(move |_| {
            let copied = weak_parsed
                .upgrade()
                .and_then(|ps| {
                    ps.borrow()
                        .as_ref()
                        .ok()
                        .and_then(|root| find_node_by_json_path(root, &jp))
                        .map(StructuredNode::format_copy_value)
                })
                .unwrap_or_else(|| fallback_summary.clone());
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&copied);
            }
            emit_preview_event(
                &eh,
                PreviewEvent::Toast(i18n::t("preview.structured.value_copied_toast").to_string()),
            );
        });
    } else {
        let raw_val = node.raw_value.clone();
        let eh = Rc::clone(event_handler);
        copy_val_btn.connect_clicked(move |_| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&raw_val);
            }
            emit_preview_event(
                &eh,
                PreviewEvent::Toast(i18n::t("preview.structured.value_copied_toast").to_string()),
            );
        });
    }

    let copy_path_btn = gtk::Button::builder()
        .label("$")
        .tooltip_text(i18n::tf(
            "preview.structured.copy_path_tip",
            &[("path", &node.json_path)],
        ))
        .focus_on_click(false)
        .css_classes(["flat", "caption", "monospace", "capsule-mini-btn", "structured-row-action"])
        .build();
    {
        let jp = node.json_path.clone();
        let eh = Rc::clone(event_handler);
        copy_path_btn.connect_clicked(move |_| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&jp);
            }
            emit_preview_event(
                &eh,
                PreviewEvent::Toast(i18n::tf(
                    "preview.structured.path_copied_toast",
                    &[("path", &jp)],
                )),
            );
        });
    }

    row.append(&copy_val_btn);
    row.append(&copy_path_btn);
    wrapper.append(&row);

    if has_children {
        let children_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .margin_start(14)
            .css_classes(["structured-tree-children"])
            .build();

        for child in &node.children {
            if *rendered_count >= MAX_RENDERED_TREE_NODES {
                break;
            }
            children_box.append(&build_tree_node_widget(
                child,
                depth + 1,
                expand_all,
                rendered_count,
                toggles,
                parsed_state,
                event_handler,
            ));
        }

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(100)
            .reveal_child(expanded_initially)
            .child(&children_box)
            .build();
        wrapper.append(&revealer);

        toggles.push(TreeNodeToggle {
            revealer: revealer.clone(),
            chevron: chevron_img.clone(),
        });

        let toggle_fn = {
            let rev = revealer.clone();
            let img = chevron_img.clone();
            move || {
                let next = !rev.reveals_child();
                rev.set_reveal_child(next);
                img.set_icon_name(Some(if next {
                    "agy-chevron-down-symbolic"
                } else {
                    "agy-chevron-right-symbolic"
                }));
            }
        };
        chevron_btn.connect_clicked(move |_| toggle_fn());
    }

    wrapper
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        NodeKind, compare_csv_cells, is_csv_extension, is_structured_tree_extension,
        parse_delimited_table, parse_json_tree, parse_yaml_tree,
    };

    #[test]
    fn detects_structured_extensions() {
        assert!(is_csv_extension(Path::new("metrics.csv")));
        assert!(is_csv_extension(Path::new("DATA.TSV")));
        assert!(!is_csv_extension(Path::new("config.json")));

        assert!(is_structured_tree_extension(Path::new("package.json")));
        assert!(is_structured_tree_extension(Path::new("Cargo.yaml")));
        assert!(is_structured_tree_extension(Path::new(".github/ci.YML")));
        assert!(!is_structured_tree_extension(Path::new("notes.txt")));
    }

    #[test]
    fn parses_rfc4180_csv_with_quotes_escapes_and_multiline_cells() {
        let input = "\u{FEFF}name,role,notes\r\n\"Alice, M.\",\"admin\",\"Line 1\nLine \"\"2\"\"\"\r\nBob,user,plain\r\n";
        let tbl = parse_delimited_table(input, false);
        assert_eq!(tbl.delimiter, ',');
        assert_eq!(tbl.headers, vec!["name", "role", "notes"]);
        assert_eq!(tbl.total_rows, 2);
        assert!(!tbl.truncated);
        assert_eq!(
            tbl.rows[0],
            vec!["Alice, M.", "admin", "Line 1\nLine \"2\""]
        );
        assert_eq!(tbl.rows[1], vec!["Bob", "user", "plain"]);
    }

    #[test]
    fn auto_detects_semicolon_and_tab_delimiters() {
        let semi = "id;title;count\n1;Alpha;10\n2;Beta;20\n";
        let tbl_semi = parse_delimited_table(semi, false);
        assert_eq!(tbl_semi.delimiter, ';');
        assert_eq!(tbl_semi.headers, vec!["id", "title", "count"]);
        assert_eq!(tbl_semi.rows[1], vec!["2", "Beta", "20"]);

        let tsv = "col1\tcol2\nfoo,bar\tbaz\n";
        let tbl_tsv = parse_delimited_table(tsv, true);
        assert_eq!(tbl_tsv.delimiter, '\t');
        assert_eq!(tbl_tsv.rows[0], vec!["foo,bar", "baz"]);
    }

    #[test]
    fn parses_json_tree_with_types_and_paths() {
        let json = r#"{
            "name": "agy",
            "version": 3,
            "active": true,
            "extra": null,
            "items": ["first", {"nested-key": 42}]
        }"#;
        let root = parse_json_tree(json).unwrap();
        assert_eq!(root.kind, NodeKind::Object);
        assert_eq!(root.json_path, "$");

        let active = root.children.iter().find(|c| c.key == "active").unwrap();
        assert_eq!(active.kind, NodeKind::Bool);
        assert_eq!(active.raw_value, "true");
        assert_eq!(active.json_path, "$.active");

        let items = root.children.iter().find(|c| c.key == "items").unwrap();
        assert_eq!(items.kind, NodeKind::Array);
        assert_eq!(items.children.len(), 2);
        assert_eq!(items.children[1].children[0].key, "nested-key");
        assert_eq!(
            items.children[1].children[0].json_path,
            "$.items[1][\"nested-key\"]"
        );
        assert_eq!(items.children[1].children[0].kind, NodeKind::Number);

        assert!(parse_json_tree("{ invalid json").is_err());
    }

    #[test]
    fn parses_yaml_tree_including_lists_nested_maps_flow_and_blocks() {
        let yaml = r#"
---
# Workflow config
name: "build: test"
on: [push, pull_request]
env:
  RUST_LOG: info # inline comment
  retries: 3
  enabled: true
  nothing: ~
jobs:
  - id: check
    run: |
      cargo check
      cargo test
  - id: clippy
    tags: { fast: true, count: 2 }
"#;
        let root = parse_yaml_tree(yaml).unwrap();
        assert_eq!(root.kind, NodeKind::Object);

        let name = root.children.iter().find(|c| c.key == "name").unwrap();
        assert_eq!(name.kind, NodeKind::String);
        assert_eq!(name.raw_value, "build: test");

        let on = root.children.iter().find(|c| c.key == "on").unwrap();
        assert_eq!(on.kind, NodeKind::Array);
        assert_eq!(on.children.len(), 2);
        assert_eq!(on.children[0].raw_value, "push");

        let env = root.children.iter().find(|c| c.key == "env").unwrap();
        assert_eq!(env.children[0].raw_value, "info");
        assert_eq!(env.children[1].kind, NodeKind::Number);
        assert_eq!(env.children[2].kind, NodeKind::Bool);
        assert_eq!(env.children[3].kind, NodeKind::Null);

        let jobs = root.children.iter().find(|c| c.key == "jobs").unwrap();
        assert_eq!(jobs.children.len(), 2);
        assert_eq!(jobs.children[0].children[0].raw_value, "check");
        assert_eq!(
            jobs.children[0].children[1].raw_value,
            "cargo check\ncargo test\n"
        );
        assert_eq!(
            jobs.children[1].children[1].json_path,
            "$.jobs[1].tags"
        );
    }

    #[test]
    fn rejects_invalid_yaml_cleanly() {
        assert!(parse_yaml_tree("key:\n\tbad_tab: 1\n").is_err());
        assert!(parse_yaml_tree("items: [1, 2\n").is_err());
        assert!(parse_yaml_tree("a: \"unterminated\n").is_err());
    }

    #[test]
    fn parses_multiline_flow_yaml_and_anchors_and_sorts_csv_cells() {
        let json_style_yaml = "{\n  \"service\": \"api\",\n  \"ports\": [\n    8080,\n    8443\n  ]\n}\n";
        let flow_root = parse_yaml_tree(json_style_yaml).unwrap();
        assert_eq!(flow_root.kind, NodeKind::Object);
        assert_eq!(
            flow_root.children.iter().find(|c| c.key == "service").unwrap().raw_value,
            "api"
        );
        let ports = flow_root.children.iter().find(|c| c.key == "ports").unwrap();
        assert_eq!(ports.children.len(), 2);
        assert_eq!(ports.children[1].raw_value, "8443");

        let anchored_yaml = "\
defaults: &def
  timeout: 30
  retries: 2
prod:
  <<: *def
  timeout: 60
";
        let anc_root = parse_yaml_tree(anchored_yaml).unwrap();
        let prod = anc_root.children.iter().find(|c| c.key == "prod").unwrap();
        assert_eq!(prod.children.iter().find(|c| c.key == "timeout").unwrap().raw_value, "60");
        assert_eq!(prod.children.iter().find(|c| c.key == "retries").unwrap().raw_value, "2");

        use std::cmp::Ordering;
        assert_eq!(compare_csv_cells("2", "10"), Ordering::Less);
        assert_eq!(compare_csv_cells("10.5", "2.1"), Ordering::Greater);
        assert_eq!(compare_csv_cells("alpha", "Beta"), Ordering::Less);
        assert_eq!(compare_csv_cells("", "a"), Ordering::Greater);
    }

    #[test]
    fn container_nodes_defer_pretty_serialization_and_resolve_by_json_path() {
        let src = r#"{"a": {"nested": [1, true, "x"]}, "ab": "keep_separate"}"#;
        let root = parse_json_tree(src).unwrap();
        assert_eq!(root.raw_value, "");
        assert_eq!(root.children[0].raw_value, "");

        let found_a = super::find_node_by_json_path(&root, "$.a").unwrap();
        assert_eq!(found_a.key, "a");
        let copied = found_a.format_copy_value();
        let reparsed: serde_json::Value = serde_json::from_str(&copied).unwrap();
        assert_eq!(reparsed["nested"][1], serde_json::json!(true));

        let found_ab = super::find_node_by_json_path(&root, "$.ab").unwrap();
        assert_eq!(found_ab.format_copy_value(), "keep_separate");
    }

    #[test]
    fn filters_structured_tree_and_large_json_without_quadratic_raw_values() {
        let mut items = String::from("[");
        for i in 0..2_000 {
            if i > 0 {
                items.push(',');
            }
            items.push_str(&format!(
                "{{\"id\":{i},\"label\":\"row_{i}\",\"tag\":\"Привет\"}}"
            ));
        }
        items.push(']');

        let root = parse_json_tree(&items).unwrap();
        assert_eq!(root.raw_value, "");
        assert!(root.children.iter().all(|c| c.raw_value.is_empty()));

        let matched = super::filter_structured_node(&root, "row_1999").unwrap();
        assert_eq!(matched.children.len(), 1);
        assert_eq!(matched.children[0].key, "[1999]");

        let cyrillic = super::filter_structured_node(&root, "привет").unwrap();
        assert_eq!(cyrillic.children.len(), 2_000);
    }
}
