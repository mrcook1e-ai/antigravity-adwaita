pub(in crate::ui::preview_pane) mod diagrams;
pub(in crate::ui::preview_pane) mod diff_view;
mod editor;
pub(in crate::ui::preview_pane) mod media;
mod render;
mod search;
pub(in crate::ui::preview_pane) mod structured;
pub(in crate::ui::preview_pane) mod versions;
pub(in crate::ui::preview_pane) mod web_preview;

use std::path::Path;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{PreviewItem, PreviewObjectKind, RightModuleId, compact_path};

use self::editor::build_editable_file_view;
use self::render::{
    FileLoadError, MAX_PREVIEW_FILE_BYTES, append_command_output_view, append_copy_button,
    append_image_view, append_readonly_source_view, append_search_toggle_button,
    build_full_diff_view, extract_copyable_text, extract_file_path, read_editable_text_file,
    render_markdown_into_pad,
};
use super::tabs::{OpenTabOutcome, format_tab_title};
use super::{PreviewEvent, PreviewPane, TabPageSlot, build_empty_placeholder, emit_preview_event};

pub(in crate::ui::preview_pane) use self::editor::EditableTabHandle;
pub(in crate::ui::preview_pane) use self::search::SearchBarHandle;

impl PreviewPane {
    /// Opens `item` in a tab inside `Просмотр` (focusing existing tab if already open)
    /// and registers/updates it in the `Объекты` list.
    pub fn show_item(&self, item: PreviewItem) {
        self.open_file_at_line(item, None);
    }

    /// Opens or focuses `item` in `Просмотр` and, if `line` is `Some`, switches Markdown tabs
    /// to source mode and scrolls/moves cursor onto the 1-based line.
    pub fn open_file_at_line(&self, item: PreviewItem, line: Option<usize>) {
        {
            let mut list = self.items.borrow_mut();
            if let Some(existing) = list.iter_mut().find(|it| it.id == item.id) {
                *existing = item.clone();
            } else {
                list.insert(0, item.clone());
            }
        }
        self.rebuild_objects_list();
        self.open_or_focus_tab(item.clone());
        self.activate_module(RightModuleId::Preview);

        if let Some(target_line) = line {
            let editor = self
                .tab_pages
                .borrow()
                .get(&item.id)
                .and_then(|s| s.editor.clone());
            if let Some(ed) = editor {
                ed.jump_to_line(target_line);
            }
        }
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
                let page = self.tab_view.append(&container);
                let (editor, search) = self.populate_tab_container(&container, &page, &item);
                apply_page_metadata(&page, &item, false);

                self.tab_pages.borrow_mut().insert(
                    item.id.clone(),
                    TabPageSlot {
                        page: page.clone(),
                        container,
                        editor,
                        search,
                    },
                );
                self.tab_view.set_selected_page(&page);
                self.sync_tab_chrome();
            }
            OpenTabOutcome::FocusedAndUpdated { .. } => {
                let slot = self.tab_pages.borrow().get(&item.id).cloned();
                if let Some(slot) = slot {
                    let dirty = self.tab_state.borrow().is_dirty(&item.id);
                    let (editor, search) =
                        self.populate_tab_container(&slot.container, &slot.page, &item);
                    if let Some(entry) = self.tab_pages.borrow_mut().get_mut(&item.id) {
                        entry.editor = editor;
                        entry.search = search;
                    }
                    apply_page_metadata(&slot.page, &item, dirty);
                    self.tab_view.set_selected_page(&slot.page);
                }
            }
            OpenTabOutcome::FocusedUnchanged { .. } => {
                let (slot, dirty) = {
                    let dirty = self.tab_state.borrow().is_dirty(&item.id);
                    let slot = self.tab_pages.borrow().get(&item.id).cloned();
                    (slot, dirty)
                };
                if let Some(slot) = slot {
                    if !dirty && is_disk_backed(&item.kind) {
                        let reloaded_in_place = slot
                            .editor
                            .as_ref()
                            .is_some_and(|ed| ed.reload_from_disk_if_changed(self).is_ok());
                        if !reloaded_in_place {
                            let (editor, search) =
                                self.populate_tab_container(&slot.container, &slot.page, &item);
                            if let Some(entry) = self.tab_pages.borrow_mut().get_mut(&item.id) {
                                entry.editor = editor;
                                entry.search = search;
                            }
                        }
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
                let (editor, search) =
                    self.populate_tab_container(&slot.container, &slot.page, item);
                if let Some(entry) = self.tab_pages.borrow_mut().get_mut(&item.id) {
                    entry.editor = editor;
                    entry.search = search;
                }
                apply_page_metadata(&slot.page, item, false);
            }
        }
    }

    fn is_preview_module_visible(&self) -> bool {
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

    pub fn has_open_tabs(&self) -> bool {
        !self.tab_state.borrow().is_empty()
    }

    /// Returns `true` when `Просмотр` is currently visible in the layout and has an open tab.
    pub fn can_close_active_tab(&self) -> bool {
        self.is_preview_module_visible()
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

    pub fn has_dirty_tabs(&self) -> bool {
        self.tab_state.borrow().has_dirty_tabs()
    }

    pub fn dirty_tab_ids(&self) -> Vec<String> {
        self.tab_state.borrow().dirty_tab_ids()
    }

    pub fn can_save_active_tab(&self) -> bool {
        if !self.is_preview_module_visible() {
            return false;
        }
        let Some(active_id) = self.tab_state.borrow().active_id().map(str::to_string) else {
            return false;
        };
        let dirty = self.tab_state.borrow().is_dirty(&active_id);
        dirty
            && self
                .tab_pages
                .borrow()
                .get(&active_id)
                .is_some_and(|s| s.editor.is_some())
    }

    pub fn save_active_tab(&self) -> bool {
        let active_id = self.tab_state.borrow().active_id().map(str::to_string);
        let Some(id) = active_id else {
            return false;
        };
        self.save_tab_by_id(&id)
    }

    pub fn save_all_dirty_tabs(&self) -> bool {
        for id in self.dirty_tab_ids() {
            if !self.save_tab_by_id(&id) {
                return false;
            }
        }
        true
    }

    pub(super) fn save_tab_by_id(&self, id: &str) -> bool {
        let editor = self
            .tab_pages
            .borrow()
            .get(id)
            .and_then(|s| s.editor.clone());
        editor.is_some_and(|ed| ed.save(self))
    }

    pub fn can_search_active_tab(&self) -> bool {
        if !self.is_preview_module_visible() {
            return false;
        }
        let Some(active_id) = self.tab_state.borrow().active_id().map(str::to_string) else {
            return false;
        };
        self.tab_pages
            .borrow()
            .get(&active_id)
            .is_some_and(|s| s.search.is_some())
    }

    pub fn focus_active_search(&self) -> bool {
        let Some(active_id) = self.tab_state.borrow().active_id().map(str::to_string) else {
            return false;
        };
        let slot = self.tab_pages.borrow().get(&active_id).cloned();
        if let Some(slot) = slot {
            if let Some(ed) = slot.editor {
                ed.switch_to_code_mode();
            }
            if let Some(search) = slot.search {
                search.reveal_and_focus();
                return true;
            }
        }
        false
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

    fn populate_tab_container(
        &self,
        container: &gtk::Box,
        page: &adw::TabPage,
        item: &PreviewItem,
    ) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
        Self::clear_container(container);

        // Compact single-line path & actions strip (filename is already shown in the active tab)
        let meta_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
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
            && !matches!(item.kind, PreviewObjectKind::File { .. })
        {
            let badge_lbl = gtk::Label::builder()
                .label(badge)
                .valign(gtk::Align::Center)
                .css_classes(["caption", "dim-label", "monospace"])
                .build();
            meta_bar.append(&badge_lbl);
        }

        container.append(&meta_bar);

        let mut editor_handle: Option<EditableTabHandle> = None;
        let mut search_handle: Option<SearchBarHandle> = None;

        // Main scrollable content
        match &item.kind {
            PreviewObjectKind::Diff {
                old_text,
                new_text,
                added,
                removed,
                ..
            } => {
                let (body, search) = build_full_diff_view(old_text, new_text, *added, *removed);
                append_search_toggle_button(&meta_bar, &search);
                container.append(&search.revealer);
                container.append(&body);
                search_handle = Some(search);
            }
            PreviewObjectKind::RawDiff { diff_text, .. } => {
                let search = append_readonly_source_view(container, "diff", diff_text);
                append_search_toggle_button(&meta_bar, &search);
                search_handle = Some(search);
            }
            PreviewObjectKind::Code { lang, code } => {
                let search = append_readonly_source_view(container, lang, code);
                append_search_toggle_button(&meta_bar, &search);
                search_handle = Some(search);
            }
            PreviewObjectKind::CommandOutput {
                command,
                output,
                failed,
            } => {
                append_command_output_view(container, command, output, *failed);
            }
            PreviewObjectKind::Image { path } => {
                append_image_view(container, path);
            }
            PreviewObjectKind::File { path } => {
                let (ed, sr) = self.append_file_view(container, &meta_bar, page, item, path);
                editor_handle = ed;
                search_handle = sr;
            }
            PreviewObjectKind::MarkdownText { markdown } => {
                let pad = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .margin_top(12)
                    .margin_bottom(18)
                    .margin_start(14)
                    .margin_end(14)
                    .build();
                render_markdown_into_pad(
                    &pad,
                    markdown,
                    None,
                    &self.code_line_numbers,
                    &self.event_handler,
                );
                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .vscrollbar_policy(gtk::PolicyType::Automatic)
                    .vexpand(true)
                    .hexpand(true)
                    .child(&pad)
                    .build();
                container.append(&scroller);
            }
            PreviewObjectKind::WebPreview { url, html_path } => {
                let desc = url
                    .as_deref()
                    .map(str::to_string)
                    .or_else(|| html_path.as_ref().map(|p| compact_path(p)))
                    .unwrap_or_else(|| "about:blank".to_string());
                container.append(&build_empty_placeholder(
                    "web-browser-symbolic",
                    "Web Preview",
                    &desc,
                ));
            }
            PreviewObjectKind::Mermaid { source, .. } => {
                let search = append_readonly_source_view(container, "mermaid", source);
                append_search_toggle_button(&meta_bar, &search);
                search_handle = Some(search);
            }
            PreviewObjectKind::Latex { source } => {
                let search = append_readonly_source_view(container, "latex", source);
                append_search_toggle_button(&meta_bar, &search);
                search_handle = Some(search);
            }
        }

        if let Some(ed) = &editor_handle {
            let ed_for_copy = ed.clone();
            append_copy_button(&meta_bar, &self.event_handler, move || {
                ed_for_copy.current_text()
            });
        } else if let Some(copy_text) = extract_copyable_text(&item.kind) {
            append_copy_button(&meta_bar, &self.event_handler, move || copy_text.clone());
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

        (editor_handle, search_handle)
    }

    fn append_file_view(
        &self,
        container: &gtk::Box,
        meta_bar: &gtk::Box,
        page: &adw::TabPage,
        item: &PreviewItem,
        path: &Path,
    ) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "dialog-warning-symbolic",
                "Файл недоступен",
                &format!("Не найден на диске: {}", compact_path(path)),
            );
            container.append(&empty);
            return (None, None);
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
            append_image_view(container, path);
            return (None, None);
        }

        match read_editable_text_file(path) {
            Ok(content) => {
                let built =
                    build_editable_file_view(self, container, meta_bar, page, item, path, &content);
                (Some(built.editor), Some(built.search))
            }
            Err(FileLoadError::Missing) => {
                container.append(&build_empty_placeholder(
                    "dialog-warning-symbolic",
                    "Файл недоступен",
                    &format!("Не найден на диске: {}", compact_path(path)),
                ));
                (None, None)
            }
            Err(FileLoadError::TooLarge(meta_size)) => {
                let limit_kb = MAX_PREVIEW_FILE_BYTES / 1024;
                container.append(&build_empty_placeholder(
                    "text-x-generic-symbolic",
                    "Слишком большой файл для предпросмотра",
                    &format!(
                        "Размер {:.1} КБ (лимит {limit_kb} КБ). Используйте кнопку «Открыть» выше.",
                        meta_size as f64 / 1024.0
                    ),
                ));
                (None, None)
            }
            Err(FileLoadError::ReadFailed) => {
                container.append(&build_empty_placeholder(
                    "dialog-error-symbolic",
                    "Ошибка чтения файла",
                    &compact_path(path),
                ));
                (None, None)
            }
            Err(FileLoadError::Binary) => {
                container.append(&build_empty_placeholder(
                    "text-x-generic-symbolic",
                    "Бинарный файл",
                    "Используйте кнопку «Открыть» в шапке панели для запуска в системном приложении.",
                ));
                (None, None)
            }
        }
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
