use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;
use similar::TextDiff;

use crate::state::{PreviewItem, PreviewObjectKind, RightModuleId, compact_path};
use crate::ui::code_block::build_source_view;
use crate::ui::markdown::{MarkdownCallbacks, MarkdownView};

use super::{PreviewPane, build_empty_placeholder};

const MAX_PREVIEW_FILE_BYTES: u64 = 512 * 1024;

impl PreviewPane {
    /// Shows `item` immediately in the Preview tab (also registers/updates it in the Objects list).
    pub fn show_item(&self, item: PreviewItem) {
        {
            let mut list = self.items.borrow_mut();
            if let Some(existing) = list.iter_mut().find(|it| it.id == item.id) {
                *existing = item.clone();
            } else {
                list.insert(0, item.clone());
            }
        }
        self.rebuild_objects_list();
        self.render_item(&item);
        self.activate_module(RightModuleId::Preview);
    }

    pub fn clear(&self) {
        self.items.borrow_mut().clear();
        *self.current_id.borrow_mut() = None;
        self.rebuild_objects_list();
        self.render_empty_preview();
        self.set_agent_state(&[], &[]);
    }

    pub(super) fn render_empty_preview(&self) {
        self.clear_preview_container();
        *self.current_id.borrow_mut() = None;
        let empty = build_empty_placeholder(
            "view-reveal-symbolic",
            "Предпросмотр объекта",
            "Нажмите на капсулу diff, блок кода, изображение или ссылку на файл в чате, чтобы открыть полный просмотр.",
        );
        self.preview_container.append(&empty);
    }

    fn clear_preview_container(&self) {
        while let Some(child) = self.preview_container.first_child() {
            self.preview_container.remove(&child);
        }
    }

    pub(super) fn render_item(&self, item: &PreviewItem) {
        self.clear_preview_container();
        *self.current_id.borrow_mut() = Some(item.id.clone());

        // Object meta bar (icon + title + path + Copy / Open external)
        let meta_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .css_classes(["preview-meta-bar"])
            .build();

        let ic = gtk::Image::from_icon_name(item.icon_name);
        ic.add_css_class("sidebar-nav-icon");

        let title_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        let title_lbl = gtk::Label::builder()
            .label(&item.title)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        title_col.append(&title_lbl);

        if let Some(sub) = &item.subtitle {
            let sub_lbl = gtk::Label::builder()
                .label(sub)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .tooltip_text(sub)
                .css_classes(["dim-label", "caption"])
                .build();
            title_col.append(&sub_lbl);
        }

        meta_bar.append(&ic);
        meta_bar.append(&title_col);

        if let Some(copy_text) = extract_copyable_text(&item.kind) {
            let copy_btn = gtk::Button::builder()
                .icon_name("edit-copy-symbolic")
                .tooltip_text("Копировать содержимое")
                .focus_on_click(false)
                .css_classes(["flat", "circular"])
                .build();
            let toast_cb = Rc::clone(&self.on_toast);
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&copy_text);
                }
                toast_cb("Содержимое скопировано");
            });
            meta_bar.append(&copy_btn);
        }

        if let Some(path) = extract_file_path(&item.kind)
            && path.exists()
        {
            let open_btn = gtk::Button::builder()
                .icon_name("document-open-symbolic")
                .tooltip_text("Открыть в системном приложении")
                .focus_on_click(false)
                .css_classes(["flat", "circular"])
                .build();
            let open_cb = Rc::clone(&self.on_open_file);
            open_btn.connect_clicked(move |_| open_cb(path.clone()));
            meta_bar.append(&open_btn);
        }

        self.preview_container.append(&meta_bar);

        // Main scrollable content
        match &item.kind {
            PreviewObjectKind::Diff {
                old_text,
                new_text,
                added,
                removed,
                ..
            } => {
                let body = build_full_diff_view(old_text, new_text, *added, *removed);
                self.preview_container.append(&body);
            }
            PreviewObjectKind::RawDiff { diff_text, .. } => {
                let (view, _buf) = build_source_view("diff", diff_text, true);
                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Automatic)
                    .vscrollbar_policy(gtk::PolicyType::Automatic)
                    .vexpand(true)
                    .hexpand(true)
                    .child(&view)
                    .build();
                self.preview_container.append(&scroller);
            }
            PreviewObjectKind::Code { lang, code } => {
                let (view, _buf) = build_source_view(lang, code, true);
                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Automatic)
                    .vscrollbar_policy(gtk::PolicyType::Automatic)
                    .vexpand(true)
                    .hexpand(true)
                    .child(&view)
                    .build();
                self.preview_container.append(&scroller);
            }
            PreviewObjectKind::CommandOutput {
                command,
                output,
                failed,
            } => {
                let col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(8)
                    .margin_top(10)
                    .margin_bottom(12)
                    .margin_start(12)
                    .margin_end(12)
                    .vexpand(true)
                    .build();

                let cmd_lbl = gtk::Label::builder()
                    .label(format!("$ {command}"))
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .css_classes(if *failed {
                        vec!["permission-preview", "tool-status-fail"]
                    } else {
                        vec!["permission-preview"]
                    })
                    .build();
                col.append(&cmd_lbl);

                let tv = gtk::TextView::builder()
                    .editable(false)
                    .cursor_visible(false)
                    .monospace(true)
                    .wrap_mode(gtk::WrapMode::WordChar)
                    .top_margin(8)
                    .bottom_margin(8)
                    .left_margin(10)
                    .right_margin(10)
                    .css_classes(["preview-output-view"])
                    .build();
                tv.buffer().set_text(output);

                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Automatic)
                    .vscrollbar_policy(gtk::PolicyType::Automatic)
                    .vexpand(true)
                    .hexpand(true)
                    .overflow(gtk::Overflow::Hidden)
                    .css_classes(["diff-box"])
                    .child(&tv)
                    .build();
                col.append(&scroller);
                self.preview_container.append(&col);
            }
            PreviewObjectKind::Image { path } => {
                self.append_image_view(path);
            }
            PreviewObjectKind::File { path } => {
                self.append_file_view(path);
            }
            PreviewObjectKind::MarkdownText { markdown } => {
                self.append_markdown_view(markdown, None);
            }
        }
    }

    fn append_image_view(&self, path: &Path) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "image-missing-symbolic",
                "Файл не найден",
                &compact_path(path),
            );
            self.preview_container.append(&empty);
            return;
        }
        let pic = gtk::Picture::for_filename(path);
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::Contain);
        pic.set_vexpand(true);
        pic.set_hexpand(true);

        let wrap = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .vexpand(true)
            .hexpand(true)
            .build();
        wrap.append(&pic);
        self.preview_container.append(&wrap);
    }

    fn append_file_view(&self, path: &Path) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "dialog-warning-symbolic",
                "Файл недоступен",
                &format!("Не найден на диске: {}", compact_path(path)),
            );
            self.preview_container.append(&empty);
            return;
        }

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp"
        ) {
            self.append_image_view(path);
            return;
        }

        let meta_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if meta_size > MAX_PREVIEW_FILE_BYTES {
            let empty = build_empty_placeholder(
                "text-x-generic-symbolic",
                "Слишком большой файл для предпросмотра",
                &format!(
                    "Размер {:.1} КБ (лимит 512 КБ). Используйте кнопку «Открыть» выше.",
                    meta_size as f64 / 1024.0
                ),
            );
            self.preview_container.append(&empty);
            return;
        }

        let Ok(bytes) = std::fs::read(path) else {
            let empty = build_empty_placeholder(
                "dialog-error-symbolic",
                "Ошибка чтения файла",
                &compact_path(path),
            );
            self.preview_container.append(&empty);
            return;
        };

        if bytes.iter().take(4096).any(|&b| b == 0) {
            let empty = build_empty_placeholder(
                "text-x-generic-symbolic",
                "Бинарный файл",
                "Используйте кнопку «Открыть» в шапке панели для запуска в системном приложении.",
            );
            self.preview_container.append(&empty);
            return;
        }

        let content = String::from_utf8_lossy(&bytes).into_owned();
        if ext == "md" || ext == "markdown" {
            self.append_markdown_view(&content, path.parent().map(Path::to_path_buf));
        } else {
            let lang_hint = if ext.is_empty() {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("text")
            } else {
                ext.as_str()
            };
            let (view, _buf) = build_source_view(lang_hint, &content, true);
            let scroller = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .vexpand(true)
                .hexpand(true)
                .child(&view)
                .build();
            self.preview_container.append(&scroller);
        }
    }

    fn append_markdown_view(&self, markdown: &str, cwd: Option<PathBuf>) {
        let callbacks = MarkdownCallbacks {
            on_toast: Rc::clone(&self.on_toast),
            on_open_uri: Rc::clone(&self.on_open_uri),
            on_preview: None,
            session_cwd: cwd,
            code_line_numbers: Rc::clone(&self.code_line_numbers),
        };
        let mut md_view = MarkdownView::new(callbacks);
        md_view.push_chunk(markdown);
        md_view.finish();

        let pad = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(14)
            .margin_end(14)
            .build();
        pad.append(md_view.widget());

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&pad)
            .build();
        self.preview_container.append(&scroller);
    }
}

fn build_full_diff_view(
    old_text: &str,
    new_text: &str,
    added: usize,
    removed: usize,
) -> gtk::Box {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .vexpand(true)
        .hexpand(true)
        .build();

    let stats_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    if added > 0 {
        stats_bar.append(
            &gtk::Label::builder()
                .label(format!("+{added} добавлено"))
                .css_classes(["diff-stat-add"])
                .build(),
        );
    }
    if removed > 0 {
        stats_bar.append(
            &gtk::Label::builder()
                .label(format!("-{removed} удалено"))
                .css_classes(["diff-stat-del"])
                .build(),
        );
    }
    outer.append(&stats_bar);

    let unified = TextDiff::from_lines(old_text, new_text)
        .unified_diff()
        .context_radius(3)
        .to_string();
    let (view, _buf) = build_source_view("diff", &unified, true);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&view)
        .build();

    outer.append(&scroller);
    outer
}

fn extract_copyable_text(kind: &PreviewObjectKind) -> Option<String> {
    match kind {
        PreviewObjectKind::Code { code, .. } => Some(code.clone()),
        PreviewObjectKind::CommandOutput { output, .. } => Some(output.clone()),
        PreviewObjectKind::MarkdownText { markdown } => Some(markdown.clone()),
        PreviewObjectKind::Diff { new_text, .. } => Some(new_text.clone()),
        PreviewObjectKind::RawDiff { diff_text, .. } => Some(diff_text.clone()),
        PreviewObjectKind::File { path } => std::fs::read_to_string(path).ok(),
        PreviewObjectKind::Image { .. } => None,
    }
}

fn extract_file_path(kind: &PreviewObjectKind) -> Option<PathBuf> {
    match kind {
        PreviewObjectKind::Diff { path, .. } => Some(PathBuf::from(path)),
        PreviewObjectKind::RawDiff { path, .. }
        | PreviewObjectKind::File { path }
        | PreviewObjectKind::Image { path } => Some(path.clone()),
        _ => None,
    }
}
