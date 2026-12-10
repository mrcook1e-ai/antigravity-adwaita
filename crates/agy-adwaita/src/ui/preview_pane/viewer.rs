use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::{gdk, gio};
use gtk::prelude::*;
use libadwaita as adw;
use similar::TextDiff;

use crate::state::{PreviewItem, PreviewObjectKind, RightModuleId, compact_path};
use crate::ui::code_block::build_source_view;
use crate::ui::markdown::{MarkdownCallbacks, MarkdownView};

use super::tabs::{OpenTabOutcome, format_tab_title};
use super::{PreviewEvent, PreviewPane, TabPageSlot, build_empty_placeholder, emit_preview_event};

const MAX_PREVIEW_FILE_BYTES: u64 = 512 * 1024;

impl PreviewPane {
    /// Opens `item` in a tab inside `Просмотр` (focusing existing tab if already open)
    /// and registers/updates it in the `Объекты` list.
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
        self.open_or_focus_tab(item);
        self.activate_module(RightModuleId::Preview);
    }

    /// Opens a new tab for `item`, or focuses (and optionally refreshes) an existing tab.
    pub(super) fn open_or_focus_tab(&self, item: PreviewItem) {
        let outcome = self.tab_state.borrow_mut().open_or_focus(item.clone());
        match outcome {
            OpenTabOutcome::Opened { .. } => {
                let container = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(0)
                    .vexpand(true)
                    .hexpand(true)
                    .build();
                self.populate_tab_container(&container, &item);

                let page = self.tab_view.append(&container);
                apply_page_metadata(&page, &item, false);

                self.tab_pages.borrow_mut().insert(
                    item.id.clone(),
                    TabPageSlot {
                        page: page.clone(),
                        container,
                    },
                );
                self.tab_view.set_selected_page(&page);
                self.sync_tab_chrome();
            }
            OpenTabOutcome::FocusedAndUpdated { .. } => {
                let slot = self.tab_pages.borrow().get(&item.id).cloned();
                if let Some(slot) = slot {
                    self.populate_tab_container(&slot.container, &item);
                    let dirty = self
                        .tab_state
                        .borrow()
                        .get(&item.id)
                        .is_some_and(|e| e.dirty);
                    apply_page_metadata(&slot.page, &item, dirty);
                    self.tab_view.set_selected_page(&slot.page);
                }
            }
            OpenTabOutcome::FocusedUnchanged { .. } => {
                let (slot, should_reload) = {
                    let dirty = self
                        .tab_state
                        .borrow()
                        .get(&item.id)
                        .is_some_and(|e| e.dirty);
                    let slot = self.tab_pages.borrow().get(&item.id).cloned();
                    (slot, !dirty && is_disk_backed(&item.kind))
                };
                if let Some(slot) = slot {
                    if should_reload {
                        self.populate_tab_container(&slot.container, &item);
                    }
                    self.tab_view.set_selected_page(&slot.page);
                }
            }
        }
    }

    /// Refreshes an already-open clean tab if background session objects updated its content.
    pub(super) fn sync_open_tab_item(&self, item: &PreviewItem) {
        if self.tab_state.borrow_mut().sync_existing_item(item).is_some() {
            let slot = self.tab_pages.borrow().get(&item.id).cloned();
            if let Some(slot) = slot {
                self.populate_tab_container(&slot.container, item);
                apply_page_metadata(&slot.page, item, false);
            }
        }
    }

    pub fn has_open_tabs(&self) -> bool {
        !self.tab_state.borrow().is_empty()
    }

    /// Returns `true` when `Просмотр` is currently visible in the layout and has an open tab.
    pub fn can_close_active_tab(&self) -> bool {
        if !self.has_open_tabs() {
            return false;
        }
        let lay = self.layout.borrow();
        if lay.is_stacked() {
            !lay.hidden_modules.contains(&RightModuleId::Preview)
                && !lay.collapsed_modules.contains(&RightModuleId::Preview)
        } else {
            self.active_module.get() == RightModuleId::Preview
        }
    }

    pub fn close_active_tab(&self) -> bool {
        if let Some(page) = self.tab_view.selected_page() {
            self.tab_view.close_page(&page);
            true
        } else {
            false
        }
    }

    pub(super) fn close_tab_by_id(&self, id: &str) {
        let page = self.tab_pages.borrow().get(id).map(|s| s.page.clone());
        if let Some(page) = page {
            self.tab_view.close_page(&page);
        }
    }

    pub(super) fn close_other_tabs(&self, keep_id: &str) {
        let pages: Vec<adw::TabPage> = {
            let ids = self.tab_state.borrow().other_tab_ids(keep_id);
            let map = self.tab_pages.borrow();
            ids.into_iter()
                .filter_map(|id| map.get(&id).map(|slot| slot.page.clone()))
                .collect()
        };
        for page in pages {
            self.tab_view.close_page(&page);
        }
    }

    pub(super) fn close_all_tabs(&self) {
        let pages: Vec<adw::TabPage> = {
            let ids = self.tab_state.borrow().all_tab_ids();
            let map = self.tab_pages.borrow();
            ids.into_iter()
                .filter_map(|id| map.get(&id).map(|slot| slot.page.clone()))
                .collect()
        };
        for page in pages {
            self.tab_view.close_page(&page);
        }
    }

    pub(super) fn sync_tab_chrome(&self) {
        let count = self.tab_state.borrow().len();
        self.preview_stack
            .set_visible_child_name(if count > 0 { "tabs" } else { "empty" });
        self.set_module_badge(RightModuleId::Preview, (count > 0).then_some(count));
        self.tab_menu_close_others_btn.set_sensitive(count > 1);
        self.ctx_close_others_action.set_enabled(count > 1);
    }

    /// Clears session-scoped panels (`Объекты`, `Агент`) while keeping open `Просмотр` tabs.
    pub fn clear_session_data(&self) {
        self.items.borrow_mut().clear();
        self.rebuild_objects_list();
        self.set_agent_state(&[], &[]);
    }

    fn clear_container(container: &gtk::Box) {
        while let Some(child) = container.first_child() {
            container.remove(&child);
        }
    }

    pub(super) fn populate_tab_container(&self, container: &gtk::Box, item: &PreviewItem) {
        Self::clear_container(container);

        // Compact single-line path & actions strip (filename is already shown in the active tab)
        let meta_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-sub-bar", "preview-path-bar"])
            .build();

        let path_text = item
            .subtitle
            .as_deref()
            .or(item.badge.as_deref())
            .unwrap_or(&item.title);
        let path_lbl = gtk::Label::builder()
            .label(path_text)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .tooltip_text(path_text)
            .css_classes(["dim-label", "caption", "monospace"])
            .build();
        meta_bar.append(&path_lbl);

        if let Some(badge) = &item.badge
            && item.subtitle.is_some()
        {
            let badge_lbl = gtk::Label::builder()
                .label(badge)
                .valign(gtk::Align::Center)
                .css_classes(["caption", "dim-label", "monospace"])
                .build();
            meta_bar.append(&badge_lbl);
        }

        if let Some(copy_text) = extract_copyable_text(&item.kind) {
            let copy_btn = gtk::Button::builder()
                .icon_name("edit-copy-symbolic")
                .tooltip_text("Копировать содержимое")
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let eh_toast = Rc::clone(&self.event_handler);
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&copy_text);
                }
                emit_preview_event(
                    &eh_toast,
                    PreviewEvent::Toast("Содержимое скопировано".to_string()),
                );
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
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let eh_open = Rc::clone(&self.event_handler);
            open_btn.connect_clicked(move |_| {
                emit_preview_event(&eh_open, PreviewEvent::OpenExternalFile(path.clone()));
            });
            meta_bar.append(&open_btn);
        }

        container.append(&meta_bar);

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
                container.append(&body);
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
                container.append(&scroller);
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
                container.append(&scroller);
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
                container.append(&col);
            }
            PreviewObjectKind::Image { path } => {
                self.append_image_view(container, path);
            }
            PreviewObjectKind::File { path } => {
                self.append_file_view(container, path);
            }
            PreviewObjectKind::MarkdownText { markdown } => {
                self.append_markdown_view(container, markdown, None);
            }
        }
    }

    fn append_image_view(&self, container: &gtk::Box, path: &Path) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "image-missing-symbolic",
                "Файл не найден",
                &compact_path(path),
            );
            container.append(&empty);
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
        container.append(&wrap);
    }

    fn append_file_view(&self, container: &gtk::Box, path: &Path) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "dialog-warning-symbolic",
                "Файл недоступен",
                &format!("Не найден на диске: {}", compact_path(path)),
            );
            container.append(&empty);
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
            self.append_image_view(container, path);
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
            container.append(&empty);
            return;
        }

        let Ok(bytes) = std::fs::read(path) else {
            let empty = build_empty_placeholder(
                "dialog-error-symbolic",
                "Ошибка чтения файла",
                &compact_path(path),
            );
            container.append(&empty);
            return;
        };

        if bytes.iter().take(4096).any(|&b| b == 0) {
            let empty = build_empty_placeholder(
                "text-x-generic-symbolic",
                "Бинарный файл",
                "Используйте кнопку «Открыть» в шапке панели для запуска в системном приложении.",
            );
            container.append(&empty);
            return;
        }

        let content = String::from_utf8_lossy(&bytes).into_owned();
        if ext == "md" || ext == "markdown" {
            self.append_markdown_view(container, &content, path.parent().map(Path::to_path_buf));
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
            container.append(&scroller);
        }
    }

    fn append_markdown_view(&self, container: &gtk::Box, markdown: &str, cwd: Option<PathBuf>) {
        let eh_toast = Rc::clone(&self.event_handler);
        let eh_uri = Rc::clone(&self.event_handler);
        let callbacks = MarkdownCallbacks {
            on_toast: Rc::new(move |msg| {
                emit_preview_event(&eh_toast, PreviewEvent::Toast(msg.to_string()));
            }),
            on_open_uri: Rc::new(move |uri| {
                emit_preview_event(&eh_uri, PreviewEvent::OpenUri(uri.to_string()));
            }),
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
        container.append(&scroller);
    }
}

fn apply_page_metadata(page: &adw::TabPage, item: &PreviewItem, dirty: bool) {
    page.set_title(&format_tab_title(&item.title, dirty));
    page.set_tooltip(item.subtitle.as_deref().unwrap_or(&item.title));
    let icon = gio::ThemedIcon::new(item.icon_name);
    page.set_icon(Some(&icon));
}

fn is_disk_backed(kind: &PreviewObjectKind) -> bool {
    matches!(
        kind,
        PreviewObjectKind::File { .. } | PreviewObjectKind::Image { .. }
    )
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
