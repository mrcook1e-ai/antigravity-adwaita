use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use sourceview5 as sv;
use sourceview5::prelude::*;

use crate::state::{PreviewItem, PreviewObjectKind};

const SHORT_CODE_MAX_LINES: i32 = 16;
/// Skip GtkSourceView regex syntax highlighting on very large code blocks (>128 KB)
/// to avoid multi-second main-thread stalls on minified bundles or giant logs.
const MAX_SYNTAX_HIGHLIGHT_BYTES: usize = 128 * 1024;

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

        // Header bar with language badge + line count + Preview + Copy button
        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["code-block-header"])
            .build();

        let lang_label = gtk::Label::builder()
            .label("text")
            .halign(gtk::Align::Start)
            .css_classes(["caption", "monospace", "dim-label"])
            .build();

        let lines_label = gtk::Label::builder()
            .label("")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["caption", "dim-label"])
            .build();

        header.append(&lang_label);
        header.append(&lines_label);

        let current_info = Rc::new(RefCell::new(String::new()));
        let (view, buffer) = build_source_view("", "", show_line_numbers);

        if let Some(preview_cb) = on_preview {
            let (init_disp, _) = normalize_language_id(info);
            let is_mermaid_init = init_disp.eq_ignore_ascii_case("mermaid");
            let preview_btn = if is_mermaid_init {
                let inner = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(5)
                    .build();
                inner.append(&gtk::Image::from_icon_name("agy-eye-symbolic"));
                inner.append(
                    &gtk::Label::builder()
                        .label("Диаграмма")
                        .css_classes(["caption"])
                        .build(),
                );
                gtk::Button::builder()
                    .child(&inner)
                    .tooltip_text("Открыть визуальную диаграмму Mermaid в панели предпросмотра")
                    .focus_on_click(false)
                    .css_classes(["flat", "code-copy-btn"])
                    .build()
            } else {
                gtk::Button::builder()
                    .icon_name("agy-eye-symbolic")
                    .tooltip_text("Открыть в панели предпросмотра")
                    .focus_on_click(false)
                    .css_classes(["flat", "code-copy-btn"])
                    .build()
            };
            let buf_for_prev = buffer.clone();
            let info_for_prev = Rc::clone(&current_info);
            preview_btn.connect_clicked(move |_| {
                let code_txt = buf_for_prev
                    .text(&buf_for_prev.start_iter(), &buf_for_prev.end_iter(), false)
                    .to_string();
                let raw_info = info_for_prev.borrow().clone();
                let (disp_lang, _) = normalize_language_id(&raw_info);
                let line_cnt = code_txt.lines().count().max(1);
                let lower = disp_lang.to_ascii_lowercase();
                if lower == "mermaid" {
                    preview_cb(PreviewItem {
                        id: format!("mermaid:{}:{}", code_txt.len(), line_cnt),
                        title: "Диаграмма Mermaid".to_string(),
                        subtitle: Some(format!("{line_cnt} строк")),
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
                        title: "Формула LaTeX".to_string(),
                        subtitle: Some(format!("{line_cnt} строк")),
                        icon_name: "agy-math-symbolic",
                        badge: Some("LaTeX".to_string()),
                        kind: PreviewObjectKind::Latex { source: code_txt },
                    });
                } else {
                    preview_cb(PreviewItem {
                        id: format!("code:{}:{}:{}", disp_lang, code_txt.len(), line_cnt),
                        title: format!("Код ({disp_lang})"),
                        subtitle: Some(format!("{line_cnt} строк")),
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
            .label("Копировать")
            .css_classes(["caption"])
            .build();
        copy_inner.append(&copy_icon);
        copy_inner.append(&copy_text);

        let copy_btn = gtk::Button::builder()
            .child(&copy_inner)
            .tooltip_text("Скопировать блок кода")
            .focus_on_click(false)
            .css_classes(["flat", "code-copy-btn"])
            .build();

        header.append(&copy_btn);
        root.append(&header);

        // Copy button action
        let buf_for_copy = buffer.clone();
        let copy_lbl_clone = copy_text.clone();
        let copy_icon_clone = copy_icon.clone();
        copy_btn.connect_clicked(move |_| {
            let text = buf_for_copy.text(
                &buf_for_copy.start_iter(),
                &buf_for_copy.end_iter(),
                false,
            );
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&text);
            }
            on_toast("Код скопирован");

            copy_lbl_clone.set_label("Скопировано");
            copy_icon_clone.set_icon_name(Some("agy-circle-check-symbolic"));
            let lbl_weak = copy_lbl_clone.downgrade();
            let ic_weak = copy_icon_clone.downgrade();
            glib::timeout_add_local_once(Duration::from_millis(1400), move || {
                if let Some(lbl) = lbl_weak.upgrade() {
                    lbl.set_label("Копировать");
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
            .max_content_height(320)
            .child(&view)
            .build();

        root.append(&scrolled);

        let mut widget = Self {
            root,
            lang_label,
            lines_label,
            scrolled,
            buffer,
            current_info,
            current_code: String::new(),
        };
        widget.set_language(info);
        widget.set_code(code);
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

    fn set_language(&mut self, info: &str) {
        *self.current_info.borrow_mut() = info.to_string();
        let (display_label, _) = normalize_language_id(info);
        let badge = if display_label.eq_ignore_ascii_case("mermaid") {
            "mermaid · диаграмма".to_string()
        } else {
            display_label
        };
        self.lang_label.set_label(&badge);
        apply_language_to_buffer(&self.buffer, info);
    }

    fn set_code(&mut self, raw_code: &str) {
        let display_code = raw_code.strip_suffix('\n').unwrap_or(raw_code);
        if display_code == self.current_code {
            return;
        }

        if display_code.len() > MAX_SYNTAX_HIGHLIGHT_BYTES && self.buffer.is_highlight_syntax() {
            self.buffer.set_highlight_syntax(false);
        }

        if !self.current_code.is_empty() && display_code.starts_with(&self.current_code) {
            let delta = &display_code[self.current_code.len()..];
            let mut end_iter = self.buffer.end_iter();
            self.buffer.insert(&mut end_iter, delta);
        } else {
            self.buffer.set_text(display_code);
        }

        self.current_code.clear();
        self.current_code.push_str(display_code);

        let lines = self.buffer.line_count();
        if lines > 1 {
            self.lines_label.set_label(&format!("· {lines} стр."));
            self.lines_label.set_visible(true);
        } else {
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
    let buffer = sv::Buffer::new(None);
    buffer.set_highlight_matching_brackets(editable);
    apply_adwaita_scheme(&buffer, adw::StyleManager::default().is_dark());
    apply_language_to_buffer(&buffer, lang_hint);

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
        if code.len() > MAX_SYNTAX_HIGHLIGHT_BYTES {
            buffer.set_highlight_syntax(false);
        }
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

    // Keep Light/Dark syntax scheme synced for the exact lifetime of the GTK view widget.
    let style_mgr = adw::StyleManager::default();
    let buf_weak = buffer.downgrade();
    let handler_id = style_mgr.connect_dark_notify(move |mgr| {
        if let Some(buf) = buf_weak.upgrade() {
            apply_adwaita_scheme(&buf, mgr.is_dark());
        }
    });
    let handler_slot = Rc::new(RefCell::new(Some(handler_id)));
    view.connect_destroy(move |_| {
        if let Some(id) = handler_slot.borrow_mut().take() {
            adw::StyleManager::default().disconnect(id);
        }
    });

    (view, buffer)
}

pub fn apply_language_to_buffer(buffer: &sv::Buffer, lang_hint: &str) {
    let (display_label, mapped_id) = normalize_language_id(lang_hint);
    let lang_mgr = sv::LanguageManager::default();
    let resolved = mapped_id
        .and_then(|id| lang_mgr.language(id))
        .or_else(|| {
            let raw = display_label.to_ascii_lowercase();
            if raw == "text" {
                None
            } else {
                lang_mgr
                    .language(&raw)
                    .or_else(|| lang_mgr.guess_language(Some(&format!("file.{raw}")), None))
            }
        });

    buffer.set_highlight_syntax(resolved.is_some());
    buffer.set_language(resolved.as_ref());
}

fn apply_adwaita_scheme(buffer: &sv::Buffer, is_dark: bool) {
    let scheme_mgr = sv::StyleSchemeManager::default();
    let preferred = if is_dark { "Adwaita-dark" } else { "Adwaita" };
    let scheme = scheme_mgr
        .scheme(preferred)
        .or_else(|| scheme_mgr.scheme(if is_dark { "oblivion" } else { "classic" }));
    buffer.set_style_scheme(scheme.as_ref());
}

#[cfg(test)]
mod tests {
    use super::normalize_language_id;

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
}
