use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;
use vte4::prelude::*;

use crate::ui::preview_pane::{PreviewEvent, PreviewEventHandler, emit_preview_event};

pub const PCRE2_CASELESS: u32 = 0x0000_0008;
pub const PCRE2_MULTILINE: u32 = 0x0000_0400;

/// PCRE2 pattern matching relative/absolute/tilde/file-URI paths with optional `:line` / `:line:col`.
/// Avoids matching inside HTTP(S) URLs (`://`) and pure version numbers (`v0.10.0`, `127.0.0.1`).
pub const FILE_LINK_PATTERN: &str = concat!(
    r#"(?:https?|wss?|ftp)://[^\s'"<>()\[\]{}]*(*SKIP)(*FAIL)"#,
    r"|",
    r"(?<![A-Za-z0-9._/-]|://)",
    r"(?:",
    r"file://(?:[A-Za-z0-9._-]+)?/(?:[A-Za-z0-9._@-]+/)*[A-Za-z0-9._-]+(?::[0-9]+(?::[0-9]+)?)?",
    r"|",
    r"(?:(?:~|\.\.?)?/|(?:[A-Za-z0-9._@-]+/)+)(?!/)(?:[A-Za-z0-9._@-]+/)*[A-Za-z0-9._-]+(?::[0-9]+(?::[0-9]+)?)?",
    r"|",
    r"[A-Za-z0-9_-][A-Za-z0-9._-]*\.[A-Za-z][A-Za-z0-9]{1,11}(?::[0-9]+(?::[0-9]+)?)?",
    r"|",
    r"[A-Za-z0-9_-][A-Za-z0-9._-]*\.[A-Za-z]:[0-9]+(?::[0-9]+)?",
    r")"
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFileLink {
    pub raw_path: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

pub fn vte_default_regex_flags() -> u32 {
    vte4::ffi::VTE_REGEX_FLAGS_DEFAULT as u32
}

/// Compiles the terminal `file:line` match regex for `vte4::Terminal::match_add_regex`.
pub fn compile_file_link_regex() -> Option<vte4::Regex> {
    let flags = vte_default_regex_flags() | PCRE2_MULTILINE;
    let regex = vte4::Regex::for_match(FILE_LINK_PATTERN, flags).ok()?;
    let _ = regex.jit(0);
    Some(regex)
}

/// Escapes PCRE2 metacharacters so literal buffer searches never fail on `[`, `(`, `.`, etc.
pub fn escape_pcre2_literal(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 2);
    for ch in query.chars() {
        if matches!(
            ch,
            '\\' | '.' | '^' | '$' | '|' | '?' | '*' | '+' | '(' | ')' | '[' | ']' | '{' | '}'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Compiles a literal PCRE2 search regex for `vte4::Terminal::search_set_regex`.
pub fn compile_search_regex(query: &str, case_sensitive: bool) -> Option<vte4::Regex> {
    if query.is_empty() {
        return None;
    }
    let escaped = escape_pcre2_literal(query);
    let mut flags = vte_default_regex_flags() | PCRE2_MULTILINE;
    if !case_sensitive {
        flags |= PCRE2_CASELESS;
    }
    let regex = vte4::Regex::for_search(&escaped, flags).ok()?;
    let _ = regex.jit(0);
    Some(regex)
}

/// Parses a matched terminal path token (with optional `:line`, `:line:col`, or `#L12` fragment).
pub fn parse_file_link(matched: &str) -> Option<ParsedFileLink> {
    let trimmed = matched
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | ',' | ';'));
    if trimmed.is_empty() {
        return None;
    }

    let without_trailing_colon = trimmed.strip_suffix(':').unwrap_or(trimmed);
    if without_trailing_colon.is_empty() {
        return None;
    }

    // Reject non-file URLs (`http://`, `https://`, etc.)
    if without_trailing_colon.contains("://") && !without_trailing_colon.starts_with("file://") {
        return None;
    }

    let mut body = if let Some(rest) = without_trailing_colon.strip_prefix("file://") {
        // Handle `file:///abs/path` and `file://host/abs/path`
        let slash_idx = rest.find('/')?;
        &rest[slash_idx..]
    } else {
        without_trailing_colon
    };

    // Strip optional `#L12` / `#L12-L20` fragment if present (e.g. OSC 8 file hyperlinks)
    let mut fragment_line: Option<usize> = None;
    if let Some((before_hash, frag)) = body.split_once('#') {
        body = before_hash;
        fragment_line = parse_hash_line_fragment(frag);
    }

    let (raw_path, colon_line, column) = split_trailing_line_col(body);
    let clean_path = raw_path.trim();
    if clean_path.is_empty() || clean_path.contains('\0') {
        return None;
    }

    Some(ParsedFileLink {
        raw_path: clean_path.to_string(),
        line: colon_line.or(fragment_line),
        column,
    })
}

fn parse_hash_line_fragment(frag: &str) -> Option<usize> {
    let first = frag.split('-').next().unwrap_or(frag).trim();
    let digits = first
        .strip_prefix('L')
        .or_else(|| first.strip_prefix('l'))
        .unwrap_or(first);
    let digits = digits.split(['C', 'c', ':']).next().unwrap_or(digits);
    digits.parse::<usize>().ok().filter(|&n| n > 0)
}

fn split_trailing_line_col(input: &str) -> (&str, Option<usize>, Option<usize>) {
    let Some((prefix1, tail1)) = input.rsplit_once(':') else {
        return (input, None, None);
    };
    let Ok(num1) = parse_ascii_digits(tail1) else {
        return (input, None, None);
    };

    if let Some((prefix2, tail2)) = prefix1.rsplit_once(':')
        && !prefix2.is_empty()
        && let Ok(num2) = parse_ascii_digits(tail2)
    {
        return (prefix2, num2.filter(|&n| n > 0), num1.filter(|&n| n > 0));
    }

    if prefix1.is_empty() {
        (input, None, None)
    } else {
        (prefix1, num1.filter(|&n| n > 0), None)
    }
}

fn parse_ascii_digits(s: &str) -> Result<Option<usize>, ()> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    Ok(s.parse::<usize>().ok())
}

/// Resolves a parsed path against `tab_cwd`, falling back to `workspace_cwd`, verifying `is_file()`.
pub fn resolve_terminal_file_path(
    raw_path: &str,
    tab_cwd: Option<&Path>,
    workspace_cwd: Option<&Path>,
) -> Option<PathBuf> {
    let clean = raw_path.trim();
    if clean.is_empty() || clean.contains('\0') {
        return None;
    }

    let expanded = expand_tilde_path(clean).unwrap_or_else(|| PathBuf::from(clean));
    if expanded.is_absolute() {
        return verify_existing_file(expanded);
    }

    for base in [tab_cwd, workspace_cwd].into_iter().flatten() {
        if base.as_os_str().is_empty() {
            continue;
        }
        if let Some(found) = verify_existing_file(base.join(&expanded)) {
            return Some(found);
        }
    }

    // Handle `git diff` `a/path` and `b/path` prefixes when not matched literally
    if let Some(stripped) = clean.strip_prefix("a/").or_else(|| clean.strip_prefix("b/")) {
        for base in [tab_cwd, workspace_cwd].into_iter().flatten() {
            if base.as_os_str().is_empty() {
                continue;
            }
            if let Some(found) = verify_existing_file(base.join(stripped)) {
                return Some(found);
            }
        }
    }

    None
}

fn expand_tilde_path(raw: &str) -> Option<PathBuf> {
    if (raw == "~" || raw.starts_with("~/"))
        && let Ok(home) = std::env::var("HOME")
    {
        let tail = raw.strip_prefix("~/").unwrap_or("");
        return Some(if tail.is_empty() {
            PathBuf::from(home)
        } else {
            PathBuf::from(home).join(tail)
        });
    }
    None
}

fn verify_existing_file(candidate: PathBuf) -> Option<PathBuf> {
    if candidate.is_file() {
        Some(std::fs::canonicalize(&candidate).unwrap_or(candidate))
    } else {
        None
    }
}

/// Registers clickable `file:line` regex matching + `Ctrl+Click` handling on a `vte4::Terminal`.
pub(super) fn attach_link_matcher(
    terminal: &vte4::Terminal,
    tab_cwd: &Rc<RefCell<PathBuf>>,
    workspace_cwd: &Rc<RefCell<PathBuf>>,
    event_handler: &PreviewEventHandler,
) {
    let match_tag = compile_file_link_regex().map(|regex| {
        let tag = terminal.match_add_regex(&regex, 0);
        terminal.match_set_cursor_name(tag, "pointer");
        tag
    });

    let click = gtk::GestureClick::builder()
        .button(1)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();

    let tab_cwd = Rc::clone(tab_cwd);
    let workspace_cwd = Rc::clone(workspace_cwd);
    let eh = Rc::clone(event_handler);
    click.connect_pressed(move |gesture, n_press, x, y| {
        if n_press != 1 {
            return;
        }
        let mods = gesture.current_event_state() & gtk::accelerator_get_default_mod_mask();
        if !mods.contains(gdk::ModifierType::CONTROL_MASK) {
            return;
        }
        let Some(term) = gesture
            .widget()
            .and_then(|w| w.downcast::<vte4::Terminal>().ok())
        else {
            return;
        };

        // 1. Check native OSC 8 hyperlink first
        if let Some(uri) = term.check_hyperlink_at(x, y) {
            let uri_str = uri.as_str();
            if uri_str.starts_with("file://") {
                if let Some(parsed) = parse_file_link(uri_str)
                    && let Some(path) = resolve_terminal_file_path(
                        &parsed.raw_path,
                        Some(&tab_cwd.borrow()),
                        Some(&workspace_cwd.borrow()),
                    )
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    emit_preview_event(
                        &eh,
                        PreviewEvent::OpenWorkspaceFileAtLine {
                            path,
                            line: parsed.line,
                        },
                    );
                    return;
                }
            } else if uri_str.starts_with("http://") || uri_str.starts_with("https://") {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                emit_preview_event(&eh, PreviewEvent::OpenUri(uri_str.to_string()));
                return;
            }
        }

        // 2. Check regex `file:line` match
        let Some(expected_tag) = match_tag else {
            return;
        };
        let (matched, tag) = term.check_match_at(x, y);
        if tag != expected_tag {
            return;
        }
        let Some(matched_str) = matched else {
            return;
        };
        if let Some(parsed) = parse_file_link(matched_str.as_str())
            && let Some(path) = resolve_terminal_file_path(
                &parsed.raw_path,
                Some(&tab_cwd.borrow()),
                Some(&workspace_cwd.borrow()),
            )
        {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            emit_preview_event(
                &eh,
                PreviewEvent::OpenWorkspaceFileAtLine {
                    path,
                    line: parsed.line,
                },
            );
        }
    });

    terminal.add_controller(click);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        ParsedFileLink, compile_file_link_regex, compile_search_regex, escape_pcre2_literal,
        parse_file_link, resolve_terminal_file_path,
    };

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "agy_vte_links_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn parses_relative_and_absolute_paths_with_optional_line_and_col() {
        assert_eq!(
            parse_file_link("crates/agy-adwaita/src/main.rs:42:10"),
            Some(ParsedFileLink {
                raw_path: "crates/agy-adwaita/src/main.rs".into(),
                line: Some(42),
                column: Some(10),
            })
        );
        assert_eq!(
            parse_file_link("src/foo.rs:15"),
            Some(ParsedFileLink {
                raw_path: "src/foo.rs".into(),
                line: Some(15),
                column: None,
            })
        );
        assert_eq!(
            parse_file_link("/abs/path/bar.py:7"),
            Some(ParsedFileLink {
                raw_path: "/abs/path/bar.py".into(),
                line: Some(7),
                column: None,
            })
        );
        assert_eq!(
            parse_file_link("Cargo.toml"),
            Some(ParsedFileLink {
                raw_path: "Cargo.toml".into(),
                line: None,
                column: None,
            })
        );
        assert_eq!(
            parse_file_link("file://localhost/tmp/test.rs#L25-L30"),
            Some(ParsedFileLink {
                raw_path: "/tmp/test.rs".into(),
                line: Some(25),
                column: None,
            })
        );
        assert_eq!(
            parse_file_link("src/foo.rs:0"),
            Some(ParsedFileLink {
                raw_path: "src/foo.rs".into(),
                line: None,
                column: None,
            })
        );
        assert_eq!(parse_file_link("https://example.com/foo.rs:10"), None);
    }

    #[test]
    fn resolves_relative_against_tab_cwd_with_workspace_fallback() {
        let root = unique_temp_dir("resolve");
        let sub = root.join("sub");
        fs::create_dir_all(sub.join("nested")).expect("mkdir sub/nested");
        fs::create_dir_all(root.join("crates")).expect("mkdir crates");

        let tab_file = sub.join("nested/mod.rs");
        let ws_file = root.join("crates/lib.rs");
        fs::write(&tab_file, "// tab").expect("write tab file");
        fs::write(&ws_file, "// ws").expect("write ws file");

        assert_eq!(
            resolve_terminal_file_path("nested/mod.rs", Some(&sub), Some(&root)),
            Some(fs::canonicalize(&tab_file).unwrap())
        );
        // Falls back to workspace root when not present in tab_cwd
        assert_eq!(
            resolve_terminal_file_path("crates/lib.rs", Some(&sub), Some(&root)),
            Some(fs::canonicalize(&ws_file).unwrap())
        );
        // Handles git diff a/ and b/ prefixes
        assert_eq!(
            resolve_terminal_file_path("b/crates/lib.rs", Some(&sub), Some(&root)),
            Some(fs::canonicalize(&ws_file).unwrap())
        );
        // Rejects directories and nonexistent files
        assert_eq!(
            resolve_terminal_file_path("nested", Some(&sub), Some(&root)),
            None
        );
        assert_eq!(
            resolve_terminal_file_path("missing.rs", Some(&sub), Some(&root)),
            None
        );
        // Absolute path
        assert_eq!(
            resolve_terminal_file_path(
                tab_file.to_str().unwrap(),
                Some(&root),
                Some(&root)
            ),
            Some(fs::canonicalize(&tab_file).unwrap())
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn vte_pcre2_regexes_compile_and_match_expected_tokens() {
        let link_re = compile_file_link_regex().expect("FILE_LINK_PATTERN must compile");
        const PCRE2_SUBSTITUTE_GLOBAL: u32 = 0x0000_0100;

        let mark = |s: &str| {
            link_re
                .substitute(s, "[$0]", PCRE2_SUBSTITUTE_GLOBAL)
                .expect("pcre2 substitute")
                .to_string()
        };

        assert_eq!(
            mark("  --> crates/agy-adwaita/src/main.rs:42:10"),
            "  --> [crates/agy-adwaita/src/main.rs:42:10]"
        );
        assert_eq!(
            mark("error in src/foo.rs:15: bad"),
            "error in [src/foo.rs:15]: bad"
        );
        assert_eq!(
            mark("File \"/abs/path/bar.py:7\", line 7"),
            "File \"[/abs/path/bar.py:7]\", line 7"
        );
        assert_eq!(
            mark("see Cargo.toml and README.md:12"),
            "see [Cargo.toml] and [README.md:12]"
        );
        assert_eq!(
            mark("https://example.com/foo/bar.rs:10 and http://localhost:3000/src/app.tsx"),
            "https://example.com/foo/bar.rs:10 and http://localhost:3000/src/app.tsx"
        );
        assert_eq!(
            mark("file:///abs/path/bar.py:7 and ./scripts/run.sh:3 and ~/notes/todo.md:9"),
            "[file:///abs/path/bar.py:7] and [./scripts/run.sh:3] and [~/notes/todo.md:9]"
        );
        assert_eq!(
            mark("v0.10.0 and 127.0.0.1 e.g. test"),
            "v0.10.0 and 127.0.0.1 e.g. test"
        );

        assert!(compile_search_regex("", false).is_none());
        assert!(compile_search_regex("error[E0425]: foo.rs(12)", false).is_some());
        assert!(compile_search_regex("MainWindow", true).is_some());
        assert_eq!(
            escape_pcre2_literal("a[0].rs?"),
            r"a\[0\]\.rs\?"
        );
    }
}
