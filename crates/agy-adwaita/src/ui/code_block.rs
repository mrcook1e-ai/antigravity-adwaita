use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use sourceview5 as sv;
use sourceview5::prelude::*;

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind};

const SHORT_CODE_MAX_LINES: i32 = 16;
const CONSTANT_HEIGHT_MIN_LINES: i32 = 32;
const CODE_BLOCK_MAX_HEIGHT_PX: i32 = 320;
/// Skip GtkSourceView regex syntax highlighting on very large code blocks (>128 KB)
/// or ultra-long single lines (>8 KB) to avoid multi-second main-thread stalls.
const MAX_SYNTAX_HIGHLIGHT_BYTES: usize = 128 * 1024;
const MAX_SYNTAX_HIGHLIGHT_LINE_BYTES: usize = 8 * 1024;
const MAX_LANGUAGE_CACHE_ENTRIES: usize = 256;
const DARK_REGISTRY_PRUNE_STEP: usize = 32;

#[derive(Default)]
struct DarkNotifyRegistry {
    connected: bool,
    buffers: Vec<glib::WeakRef<sv::Buffer>>,
    next_prune_len: usize,
}

thread_local! {
    static LANGUAGE_CACHE: RefCell<HashMap<String, Option<sv::Language>>> =
        RefCell::new(HashMap::new());
    static SCHEME_CACHE: RefCell<(Option<Option<sv::StyleScheme>>, Option<Option<sv::StyleScheme>>)> =
        const { RefCell::new((None, None)) };
    static DARK_NOTIFY_REGISTRY: RefCell<DarkNotifyRegistry> =
        RefCell::new(DarkNotifyRegistry::default());
}

fn has_overlong_line(code: &str) -> bool {
    code.len() > MAX_SYNTAX_HIGHLIGHT_LINE_BYTES
        && code
            .split('\n')
            .any(|line| line.len() > MAX_SYNTAX_HIGHLIGHT_LINE_BYTES)
}

fn should_disable_syntax_highlight(code: &str) -> bool {
    code.len() > MAX_SYNTAX_HIGHLIGHT_BYTES || has_overlong_line(code)
}

fn format_language_badge(display_label: &str) -> String {
    if display_label.eq_ignore_ascii_case("mermaid") {
        i18n::t("chat.code.mermaid_badge").to_string()
    } else {
        display_label.to_string()
    }
}

/// Normalizes a Markdown fenced-code info string (e.g. `"rust,no_run"`, `"py"`, `"tsx"`)
/// into `(display_badge_label, optional_gtksourceview_language_id)`.
pub fn normalize_language_id(info: &str) -> (String, Option<&'static str>) {
    let token = info
        .trim()
        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or("")
        .trim();

    if token.is_empty() {
        return ("text".to_string(), None);
    }

    let lower = token.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "rs" | "rust" => Some("rust"),
        "py" | "python" | "python3" => Some("python3"),
        "js" | "javascript" | "mjs" | "cjs" => Some("js"),
        "jsx" => Some("jsx"),
        "ts" | "typescript" => Some("typescript"),
        "tsx" => Some("typescript-jsx"),
        "sh" | "bash" | "zsh" | "shell" | "console" => Some("sh"),
        "fish" => Some("fish"),
        "yml" | "yaml" => Some("yaml"),
        "toml" => Some("toml"),
        "json" | "jsonc" | "jsonl" => Some("json"),
        "md" | "markdown" => Some("markdown"),
        "c" | "h" => Some("c"),
        "c++" | "cpp" | "cc" | "cxx" | "hpp" => Some("cpp"),
        "cs" | "csharp" | "c#" => Some("c-sharp"),
        "go" | "golang" => Some("go"),
        "java" => Some("java"),
        "kt" | "kotlin" => Some("kotlin"),
        "swift" => Some("swift"),
        "rb" | "ruby" => Some("ruby"),
        "php" => Some("php"),
        "lua" => Some("lua"),
        "sql" | "postgres" | "postgresql" | "sqlite" => Some("sql"),
        "html" | "htm" => Some("html"),
        "xml" | "svg" => Some("xml"),
        "css" => Some("css"),
        "scss" => Some("scss"),
        "diff" | "patch" => Some("diff"),
        "dockerfile" | "docker" => Some("docker"),
        "makefile" | "make" => Some("makefile"),
        "cmake" => Some("cmake"),
        "ini" | "cfg" | "conf" => Some("ini"),
        "nix" => Some("nix"),
        "proto" | "protobuf" => Some("protobuf"),
        "graphql" | "gql" => Some("graphql"),
        "meson" => Some("meson"),
        "vala" => Some("vala"),
        _ => None,
    };

    (token.to_string(), mapped)
}

/// Native syntax-highlighted code block powered by `GtkSourceView 5`, with language badge,
/// Copy button + toast feedback, automatic Adwaita Light/Dark scheme switching, and
/// incremental append updates during LLM streaming.
pub struct CodeBlockWidget {
    root: gtk::Box,
    lang_label: gtk::Label,
    lines_label: gtk::Label,
    scrolled: gtk::ScrolledWindow,
    buffer: sv::Buffer,
    current_info: Rc<RefCell<String>>,
    current_code: String,
    has_language: bool,
    overlong_line_seen: bool,
    last_line_count: i32,
    constant_height_mode: bool,
}

impl CodeBlockWidget {
    pub fn new(
        info: &str,
        code: &str,
        show_line_numbers: bool,
        on_toast: Rc<dyn Fn(&str)>,
        on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    ) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["code-block-card"])
            .build();

        let display_code = code.strip_suffix('\n').unwrap_or(code);
        let (init_disp, _) = normalize_language_id(info);

        // Header bar with language badge + line count + Preview + Copy button
        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["code-block-header"])
            .build();

        let lang_label = gtk::Label::builder()
            .label(format_language_badge(&init_disp))
            .halign(gtk::Align::Start)
            .css_classes(["caption", "monospace", "dim-label"])
            .build();

        let lines_label = gtk::Label::builder()
            .label("")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .visible(false)
            .css_classes(["caption", "dim-label"])
            .build();

        header.append(&lang_label);
        header.append(&lines_label);

        let current_info = Rc::new(RefCell::new(info.to_string()));
        let overlong_line_seen = has_overlong_line(display_code);
        let disable_hl = display_code.len() > MAX_SYNTAX_HIGHLIGHT_BYTES || overlong_line_seen;
        let (view, buffer, has_language) =
            build_source_view_core(info, display_code, show_line_numbers, false, !disable_hl);

        if let Some(preview_cb) = on_preview {
            let is_mermaid_init = init_disp.eq_ignore_ascii_case("mermaid");
            let preview_btn = if is_mermaid_init {
                let inner = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(5)
                    .build();
                inner.append(&gtk::Image::from_icon_name("agy-eye-symbolic"));
                inner.append(
                    &gtk::Label::builder()
                        .label(i18n::t("chat.code.diagram_btn"))
                        .css_classes(["caption"])
                        .build(),
                );
                gtk::Button::builder()
                    .child(&inner)
                    .tooltip_text(i18n::t("chat.code.open_mermaid_tooltip"))
                    .focus_on_click(false)
                    .css_classes(["flat", "code-copy-btn"])
                    .build()
            } else {
                gtk::Button::builder()
                    .icon_name("agy-eye-symbolic")
                    .tooltip_text(i18n::t("chat.code.open_preview_tooltip"))
                    .focus_on_click(false)
                    .css_classes(["flat", "code-copy-btn"])
                    .build()
            };
            let buf_weak = buffer.downgrade();
            let info_for_prev = Rc::clone(&current_info);
            preview_btn.connect_clicked(move |_| {
                let Some(buf) = buf_weak.upgrade() else {
                    return;
                };
                let code_txt = buf
                    .text(&buf.start_iter(), &buf.end_iter(), false)
                    .to_string();
                let raw_info = info_for_prev.borrow().clone();
                let (disp_lang, _) = normalize_language_id(&raw_info);
                let line_cnt = code_txt.lines().count().max(1);
                let lower = disp_lang.to_ascii_lowercase();
                if lower == "mermaid" {
                    preview_cb(PreviewItem {
                        id: format!("mermaid:{}:{}", code_txt.len(), line_cnt),
                        title: i18n::t("chat.code.mermaid_title").to_string(),
                        subtitle: Some(i18n::tn("chat.code.lines", line_cnt)),
                        icon_name: "agy-eye-symbolic",
                        badge: Some("mermaid".to_string()),
                        kind: PreviewObjectKind::Mermaid {
                            source: code_txt,
                            file_path: None,
                        },
                    });
                } else if matches!(lower.as_str(), "latex" | "tex" | "math") {
                    preview_cb(PreviewItem {
                        id: format!("latex:{}:{}", code_txt.len(), line_cnt),
                        title: i18n::t("chat.code.latex_title").to_string(),
                        subtitle: Some(i18n::tn("chat.code.lines", line_cnt)),
                        icon_name: "agy-math-symbolic",
                        badge: Some("LaTeX".to_string()),
                        kind: PreviewObjectKind::Latex { source: code_txt },
                    });
                } else {
                    preview_cb(PreviewItem {
                        id: format!("code:{}:{}:{}", disp_lang, code_txt.len(), line_cnt),
                        title: i18n::tf("chat.code.title_with_lang", &[("lang", &disp_lang)]),
                        subtitle: Some(i18n::tn("chat.code.lines", line_cnt)),
                        icon_name: "agy-file-text-symbolic",
                        badge: Some(disp_lang.clone()),
                        kind: PreviewObjectKind::Code {
                            lang: raw_info,
                            code: code_txt,
                        },
                    });
                }
            });
            header.append(&preview_btn);
        }

        let copy_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .build();
        let copy_icon = gtk::Image::from_icon_name("agy-copy-symbolic");
        let copy_text = gtk::Label::builder()
            .label(i18n::t("chat.code.copy"))
            .css_classes(["caption"])
            .build();
        copy_inner.append(&copy_icon);
        copy_inner.append(&copy_text);

        let copy_btn = gtk::Button::builder()
            .child(&copy_inner)
            .tooltip_text(i18n::t("chat.code.copy_tooltip"))
            .focus_on_click(false)
            .css_classes(["flat", "code-copy-btn"])
            .build();

        header.append(&copy_btn);
        root.append(&header);

        // Copy button action (weak refs prevent widget/buffer reference cycles)
        let buf_weak = buffer.downgrade();
        let lbl_weak_click = copy_text.downgrade();
        let ic_weak_click = copy_icon.downgrade();
        copy_btn.connect_clicked(move |_| {
            let Some(buf) = buf_weak.upgrade() else {
                return;
            };
            let text = buf.text(&buf.start_iter(), &buf.end_iter(), false);
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&text);
            }
            on_toast(i18n::t("chat.code.copied_toast"));

            if let Some(lbl) = lbl_weak_click.upgrade() {
                lbl.set_label(i18n::t("chat.code.copied"));
            }
            if let Some(ic) = ic_weak_click.upgrade() {
                ic.set_icon_name(Some("agy-circle-check-symbolic"));
            }
            let lbl_weak = lbl_weak_click.clone();
            let ic_weak = ic_weak_click.clone();
            glib::timeout_add_local_once(Duration::from_millis(1400), move || {
                if let Some(lbl) = lbl_weak.upgrade() {
                    lbl.set_label(i18n::t("chat.code.copy"));
                }
                if let Some(ic) = ic_weak.upgrade() {
                    ic.set_icon_name(Some("agy-copy-symbolic"));
                }
            });
        });

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .propagate_natural_height(true)
            .max_content_height(CODE_BLOCK_MAX_HEIGHT_PX)
            .child(&view)
            .build();

        root.append(&scrolled);

        let init_lines = buffer.line_count();
        let mut widget = Self {
            root,
            lang_label,
            lines_label,
            scrolled,
            buffer,
            current_info,
            current_code: display_code.to_string(),
            has_language,
            overlong_line_seen,
            last_line_count: 0,
            constant_height_mode: false,
        };
        widget.sync_line_metrics(init_lines);
        widget
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn update(&mut self, info: &str, code: &str) {
        if info != self.current_info.borrow().as_str() {
            self.set_language(info);
        }
        self.set_code(code);
    }

    /// Fast-path append used when an open fenced code block receives streaming bytes
    /// directly without re-parsing the entire block.
    pub(crate) fn append_streaming_body(&mut self, raw_code: &str) {
        let display_code = raw_code.strip_suffix('\n').unwrap_or(raw_code);
        self.apply_code_update(display_code, true);
    }

    #[cfg(test)]
    pub(crate) fn is_syntax_highlighted(&self) -> bool {
        self.buffer.is_highlight_syntax()
    }

    fn set_language(&mut self, info: &str) {
        *self.current_info.borrow_mut() = info.to_string();
        let (display_label, _) = normalize_language_id(info);
        self.lang_label.set_label(&format_language_badge(&display_label));
        let allow_hl =
            self.current_code.len() <= MAX_SYNTAX_HIGHLIGHT_BYTES && !self.overlong_line_seen;
        self.has_language = apply_language_internal(&self.buffer, info, allow_hl);
    }

    fn set_code(&mut self, raw_code: &str) {
        let display_code = raw_code.strip_suffix('\n').unwrap_or(raw_code);
        self.apply_code_update(display_code, false);
    }

    fn apply_code_update(&mut self, display_code: &str, known_append: bool) {
        if display_code.len() == self.current_code.len()
            && (known_append || display_code == self.current_code)
        {
            return;
        }

        let is_append = if known_append {
            let prev_len = self.current_code.len();
            let tail_chk_start = prev_len.saturating_sub(16);
            let ok = display_code.len() > prev_len
                && display_code.is_char_boundary(prev_len)
                && display_code.as_bytes().get(tail_chk_start..prev_len)
                    == self.current_code.as_bytes().get(tail_chk_start..prev_len);
            debug_assert!(!ok || display_code.starts_with(&self.current_code));
            ok
        } else {
            !self.current_code.is_empty() && display_code.starts_with(&self.current_code)
        };

        if is_append {
            let delta = &display_code[self.current_code.len()..];
            if !self.overlong_line_seen {
                let prev_tail_len = self
                    .current_code
                    .rfind('\n')
                    .map_or(self.current_code.len(), |p| self.current_code.len() - p - 1);
                let delta_overlong = if let Some(first_nl) = delta.find('\n') {
                    prev_tail_len + first_nl > MAX_SYNTAX_HIGHLIGHT_LINE_BYTES
                        || has_overlong_line(&delta[first_nl + 1..])
                } else {
                    prev_tail_len + delta.len() > MAX_SYNTAX_HIGHLIGHT_LINE_BYTES
                };
                if delta_overlong {
                    self.overlong_line_seen = true;
                }
            }

            let disable_hl =
                display_code.len() > MAX_SYNTAX_HIGHLIGHT_BYTES || self.overlong_line_seen;
            if disable_hl && self.buffer.is_highlight_syntax() {
                self.buffer.set_highlight_syntax(false);
            }

            let mut end_iter = self.buffer.end_iter();
            self.buffer.insert(&mut end_iter, delta);
            self.current_code.push_str(delta);
        } else {
            self.overlong_line_seen = has_overlong_line(display_code);
            let disable_hl =
                display_code.len() > MAX_SYNTAX_HIGHLIGHT_BYTES || self.overlong_line_seen;
            if disable_hl {
                if self.buffer.is_highlight_syntax() {
                    self.buffer.set_highlight_syntax(false);
                }
            } else if self.has_language && !self.buffer.is_highlight_syntax() {
                self.buffer.set_highlight_syntax(true);
            }

            self.buffer.set_text(display_code);
            self.current_code.clear();
            self.current_code.push_str(display_code);
        }

        let lines = self.buffer.line_count();
        self.sync_line_metrics(lines);
    }

    fn sync_line_metrics(&mut self, lines: i32) {
        if lines == self.last_line_count {
            return;
        }
        self.last_line_count = lines;

        if lines > 1 {
            self.lines_label
                .set_label(&i18n::tn("chat.code.lines_short", lines as usize));
            if !self.lines_label.is_visible() {
                self.lines_label.set_visible(true);
            }
        } else if self.lines_label.is_visible() {
            self.lines_label.set_visible(false);
        }

        // Keep short code blocks from hijacking the parent chat ScrolledWindow wheel.
        let need_vscroll = lines > SHORT_CODE_MAX_LINES;
        let policy = if need_vscroll {
            gtk::PolicyType::Automatic
        } else {
            gtk::PolicyType::Never
        };
        if self.scrolled.vscrollbar_policy() != policy {
            self.scrolled.set_vscrollbar_policy(policy);
        }

        // Above CONSTANT_HEIGHT_MIN_LINES, natural height always exceeds CODE_BLOCK_MAX_HEIGHT_PX,
        // so switching off propagate_natural_height makes GTK4 size measurement O(1).
        let use_constant_height = lines > CONSTANT_HEIGHT_MIN_LINES;
        if use_constant_height != self.constant_height_mode {
            self.constant_height_mode = use_constant_height;
            if use_constant_height {
                self.scrolled.set_propagate_natural_height(false);
                self.scrolled
                    .set_min_content_height(CODE_BLOCK_MAX_HEIGHT_PX);
            } else {
                self.scrolled.set_min_content_height(-1);
                self.scrolled.set_propagate_natural_height(true);
            }
        }
    }
}

/// Reusable read-only `GtkSourceView 5` constructor with automatic Adwaita Light/Dark scheme syncing.
pub fn build_source_view(
    lang_hint: &str,
    code: &str,
    show_line_numbers: bool,
) -> (sv::View, sv::Buffer) {
    build_source_view_internal(lang_hint, code, show_line_numbers, false)
}

/// Editable `GtkSourceView 5` constructor for local file editing in `Просмотр`.
///
/// Initial content is inserted inside an irreversible action so `Undo` cannot revert
/// the freshly loaded file back to an empty buffer.
pub fn build_editable_source_view(
    lang_hint: &str,
    code: &str,
    show_line_numbers: bool,
) -> (sv::View, sv::Buffer) {
    build_source_view_internal(lang_hint, code, show_line_numbers, true)
}

fn build_source_view_internal(
    lang_hint: &str,
    code: &str,
    show_line_numbers: bool,
    editable: bool,
) -> (sv::View, sv::Buffer) {
    let allow_hl = !should_disable_syntax_highlight(code);
    let (view, buffer, _) =
        build_source_view_core(lang_hint, code, show_line_numbers, editable, allow_hl);
    (view, buffer)
}

fn build_source_view_core(
    lang_hint: &str,
    code: &str,
    show_line_numbers: bool,
    editable: bool,
    allow_highlight: bool,
) -> (sv::View, sv::Buffer, bool) {
    let buffer = sv::Buffer::new(None);
    buffer.set_highlight_matching_brackets(editable);
    apply_adwaita_scheme(&buffer, adw::StyleManager::default().is_dark());
    let has_language = apply_language_internal(&buffer, lang_hint, allow_highlight);

    if editable {
        buffer.set_enable_undo(false);
        buffer.begin_irreversible_action();
        if !code.is_empty() {
            buffer.set_text(code);
        }
        buffer.end_irreversible_action();
        buffer.set_enable_undo(true);
    } else {
        buffer.set_enable_undo(false);
        if !code.is_empty() {
            buffer.set_text(code);
        }
    }

    let view = sv::View::with_buffer(&buffer);
    view.set_editable(editable);
    view.set_cursor_visible(editable);
    view.set_highlight_current_line(editable);
    view.set_auto_indent(editable);
    view.set_tab_width(4);
    view.set_show_line_numbers(show_line_numbers);
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::None);
    view.set_left_margin(12);
    view.set_right_margin(12);
    view.set_top_margin(10);
    view.set_bottom_margin(10);
    view.set_hexpand(true);
    view.add_css_class("code-block-view");
    if editable {
        view.add_css_class("code-editor-view");
    }

    register_dark_sync(&buffer);

    (view, buffer, has_language)
}

fn resolve_language_cached(lang_hint: &str) -> Option<sv::Language> {
    let (display_label, mapped_id) = normalize_language_id(lang_hint);
    let cache_key = if let Some(id) = mapped_id {
        id.to_string()
    } else {
        let raw = display_label.to_ascii_lowercase();
        if raw == "text" {
            return None;
        }
        raw
    };

    if let Some(hit) = LANGUAGE_CACHE.with(|cell| cell.borrow().get(&cache_key).cloned()) {
        return hit;
    }

    let lang_mgr = sv::LanguageManager::default();
    let resolved = if let Some(id) = mapped_id {
        lang_mgr.language(id)
    } else {
        lang_mgr
            .language(&cache_key)
            .or_else(|| lang_mgr.guess_language(Some(&format!("file.{cache_key}")), None))
    };

    LANGUAGE_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.len() >= MAX_LANGUAGE_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(cache_key, resolved.clone());
    });

    resolved
}

fn apply_language_internal(buffer: &sv::Buffer, lang_hint: &str, allow_highlight: bool) -> bool {
    let resolved = resolve_language_cached(lang_hint);
    let has_language = resolved.is_some();
    buffer.set_highlight_syntax(allow_highlight && has_language);
    buffer.set_language(resolved.as_ref());
    has_language
}

#[allow(dead_code)]
pub fn apply_language_to_buffer(buffer: &sv::Buffer, lang_hint: &str) {
    apply_language_internal(buffer, lang_hint, true);
}

fn cached_adwaita_scheme(is_dark: bool) -> Option<sv::StyleScheme> {
    SCHEME_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let slot = if is_dark { &mut cache.1 } else { &mut cache.0 };
        if let Some(existing) = slot {
            return existing.clone();
        }
        let scheme_mgr = sv::StyleSchemeManager::default();
        let preferred = if is_dark { "Adwaita-dark" } else { "Adwaita" };
        let scheme = scheme_mgr
            .scheme(preferred)
            .or_else(|| scheme_mgr.scheme(if is_dark { "oblivion" } else { "classic" }));
        *slot = Some(scheme.clone());
        scheme
    })
}

fn apply_adwaita_scheme(buffer: &sv::Buffer, is_dark: bool) {
    let scheme = cached_adwaita_scheme(is_dark);
    buffer.set_style_scheme(scheme.as_ref());
}

fn register_dark_sync(buffer: &sv::Buffer) {
    let should_connect = DARK_NOTIFY_REGISTRY.with(|cell| {
        let mut reg = cell.borrow_mut();
        if reg.buffers.len() >= reg.next_prune_len {
            reg.buffers.retain(|w| w.upgrade().is_some());
            reg.next_prune_len = reg.buffers.len().saturating_add(DARK_REGISTRY_PRUNE_STEP);
        }
        reg.buffers.push(buffer.downgrade());
        if !reg.connected {
            reg.connected = true;
            true
        } else {
            false
        }
    });

    if should_connect {
        adw::StyleManager::default().connect_dark_notify(|mgr| {
            let is_dark = mgr.is_dark();
            let scheme = cached_adwaita_scheme(is_dark);
            let live_buffers: Vec<sv::Buffer> = DARK_NOTIFY_REGISTRY.with(|cell| {
                let mut reg = cell.borrow_mut();
                let mut out = Vec::with_capacity(reg.buffers.len());
                reg.buffers.retain(|w| {
                    if let Some(buf) = w.upgrade() {
                        out.push(buf);
                        true
                    } else {
                        false
                    }
                });
                reg.next_prune_len = reg.buffers.len().saturating_add(DARK_REGISTRY_PRUNE_STEP);
                out
            });
            for buf in live_buffers {
                buf.set_style_scheme(scheme.as_ref());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_SYNTAX_HIGHLIGHT_BYTES, MAX_SYNTAX_HIGHLIGHT_LINE_BYTES, has_overlong_line,
        normalize_language_id, should_disable_syntax_highlight,
    };

    #[test]
    fn normalizes_common_language_aliases() {
        assert_eq!(normalize_language_id("rs"), ("rs".into(), Some("rust")));
        assert_eq!(
            normalize_language_id("rust,no_run"),
            ("rust".into(), Some("rust"))
        );
        assert_eq!(normalize_language_id("py"), ("py".into(), Some("python3")));
        assert_eq!(
            normalize_language_id("tsx"),
            ("tsx".into(), Some("typescript-jsx"))
        );
        assert_eq!(normalize_language_id("bash"), ("bash".into(), Some("sh")));
        assert_eq!(normalize_language_id("yml"), ("yml".into(), Some("yaml")));
        assert_eq!(normalize_language_id("   "), ("text".into(), None));
    }

    #[test]
    fn disables_syntax_highlight_for_huge_or_minified_code_blocks() {
        assert!(!should_disable_syntax_highlight("fn main() {}\nlet x = 1;"));
        let normal_multiline = "let x = 1;\n".repeat(4000);
        assert!(normal_multiline.len() < MAX_SYNTAX_HIGHLIGHT_BYTES);
        assert!(!has_overlong_line(&normal_multiline));
        assert!(!should_disable_syntax_highlight(&normal_multiline));

        let minified_line = "a".repeat(MAX_SYNTAX_HIGHLIGHT_LINE_BYTES + 1);
        assert!(has_overlong_line(&minified_line));
        assert!(should_disable_syntax_highlight(&minified_line));

        let giant = "let x = 1;\n".repeat(MAX_SYNTAX_HIGHLIGHT_BYTES / 11 + 10);
        assert!(should_disable_syntax_highlight(&giant));
    }
}
