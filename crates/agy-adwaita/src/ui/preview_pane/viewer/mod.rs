pub(in crate::ui::preview_pane) mod diagrams;
pub(in crate::ui::preview_pane) mod diff_view;
mod editor;
pub(in crate::ui::preview_pane) mod media;
mod render;
mod search;
pub(in crate::ui::preview_pane) mod structured;
pub(in crate::ui::preview_pane) mod transcript_view;
pub(in crate::ui::preview_pane) mod versions;
pub(in crate::ui::preview_pane) mod web_preview;

use std::path::Path;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind, RightModuleId, compact_path};

use self::diagrams::{
    build_latex_preview, build_mermaid_file_preview, build_mermaid_preview, is_mermaid_extension,
};
use self::diff_view::{build_interactive_diff_view, build_structured_diff_view};
use self::editor::{buffer_text, build_editable_file_view};
use self::media::{
    build_image_viewer, build_inline_image_viewer, build_pdf_viewer, build_svg_viewer,
    build_video_viewer, is_pdf_extension, is_raster_image_extension, is_svg_extension,
    is_video_extension,
};
use self::render::{
    FileLoadError, MAX_PREVIEW_FILE_BYTES, append_command_output_view, append_copy_button,
    append_readonly_source_view, append_search_toggle_button, extract_file_path,
    has_copyable_source, read_copyable_text, read_editable_text_file, render_markdown_into_pad,
};
use self::structured::{
    build_csv_viewer, build_json_yaml_viewer, is_csv_extension, is_structured_tree_extension,
};
use self::transcript_view::build_subagent_transcript_view;
use self::versions::{append_save_as_button, append_version_selector};
use self::web_preview::{build_html_file_preview, build_web_preview_view, is_html_extension};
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
        self.artifact_versions.borrow_mut().record(&item);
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
        self.artifact_versions.borrow_mut().record(&item);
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
                let (editor, search) =
                    self.populate_tab_container(&container, &page, &item, None);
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
                        self.populate_tab_container(&slot.container, &slot.page, &item, None);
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
                            let (editor, search) = self.populate_tab_container(
                                &slot.container,
                                &slot.page,
                                &item,
                                None,
                            );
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
            self.artifact_versions.borrow_mut().record(item);
            let slot = self.tab_pages.borrow().get(&item.id).cloned();
            if let Some(slot) = slot {
                let (editor, search) =
                    self.populate_tab_container(&slot.container, &slot.page, item, None);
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

    /// Clears session-scoped panels (`Объекты`, `Агент`, artifact versions) while keeping open `Просмотр` tabs.
    pub fn clear_session_data(&self) {
        self.items.borrow_mut().clear();
        self.artifact_versions.borrow_mut().clear();
        self.rebuild_objects_list();
        self.set_agent_state(None, None, &[], &[]);
    }

    fn clear_container(container: &gtk::Box) {
        while let Some(child) = container.first_child() {
            container.remove(&child);
        }
    }

    fn show_historical_version(&self, item: PreviewItem, version: usize) {
        let slot = self.tab_pages.borrow().get(&item.id).cloned();
        if let Some(slot) = slot {
            let dirty = self.tab_state.borrow().is_dirty(&item.id);
            let (editor, search) = self.populate_tab_container(
                &slot.container,
                &slot.page,
                &item,
                Some(version),
            );
            if let Some(entry) = self.tab_pages.borrow_mut().get_mut(&item.id) {
                entry.editor = editor;
                entry.search = search;
            }
            apply_page_metadata(&slot.page, &item, dirty);
        }
    }

    fn populate_tab_container(
        &self,
        container: &gtk::Box,
        page: &adw::TabPage,
        item: &PreviewItem,
        active_version: Option<usize>,
    ) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
        Self::clear_container(container);

        // Compact single-line path & actions strip (filename is already shown in the active tab)
        let meta_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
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
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .tooltip_text(path_text)
            .css_classes(["dim-label", "caption", "monospace"])
            .build();
        meta_bar.append(&path_lbl);

        if let Some(badge) = &item.badge
            && item.subtitle.is_some()
            && !matches!(
                item.kind,
                PreviewObjectKind::File { .. }
                    | PreviewObjectKind::Diff { .. }
                    | PreviewObjectKind::RawDiff { .. }
                    | PreviewObjectKind::WebPreview { .. }
                    | PreviewObjectKind::SubagentTranscript { .. }
            )
        {
            let badge_lbl = gtk::Label::builder()
                .label(badge)
                .tooltip_text(badge)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(16)
                .valign(gtk::Align::Center)
                .css_classes(["caption", "dim-label", "monospace"])
                .build();
            meta_bar.append(&badge_lbl);
        }

        // Artifact version selector (`v1`, `v2`, `v3`) when multiple session snapshots exist
        {
            let pane_ver = self.clone();
            append_version_selector(
                &meta_bar,
                &self.artifact_versions,
                &item.id,
                active_version,
                Rc::new(move |ver_item, ver_num| {
                    pane_ver.show_historical_version(ver_item, ver_num);
                }),
            );
        }

        container.append(&meta_bar);

        let mut editor_handle: Option<EditableTabHandle> = None;
        let mut search_handle: Option<SearchBarHandle> = None;

        let pane_comments = self.clone();
        let on_comments_changed: Rc<dyn Fn()> = Rc::new(move || {
            pane_comments.sync_review_comments();
        });

        let workspace_cwd_opt = {
            let p = self.workspace_cwd.borrow().clone();
            (!p.as_os_str().is_empty()).then_some(p)
        };

        // Main content dispatcher
        match &item.kind {
            PreviewObjectKind::Diff {
                path,
                old_text,
                new_text,
                added,
                removed,
            } => {
                let body = build_structured_diff_view(
                    path,
                    old_text,
                    new_text,
                    *added,
                    *removed,
                    Rc::clone(&self.review_comments),
                    &self.event_handler,
                    on_comments_changed,
                );
                container.append(&body);
            }
            PreviewObjectKind::RawDiff {
                rel_path,
                diff_text,
                allow_hunk_ops,
                ..
            } => {
                let body = build_interactive_diff_view(
                    rel_path.as_deref(),
                    diff_text,
                    *allow_hunk_ops,
                    Rc::clone(&self.review_comments),
                    &self.event_handler,
                    on_comments_changed,
                );
                container.append(&body);
            }
            PreviewObjectKind::Code { lang, code } => {
                let lang_token = lang
                    .trim()
                    .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if lang_token == "mermaid" {
                    search_handle =
                        build_mermaid_preview(container, &meta_bar, code, &self.event_handler);
                } else if matches!(lang_token.as_str(), "latex" | "tex" | "math") {
                    search_handle =
                        build_latex_preview(container, &meta_bar, code, &self.event_handler);
                } else {
                    let search = append_readonly_source_view(container, lang, code);
                    append_search_toggle_button(&meta_bar, &search);
                    search_handle = Some(search);
                }
            }
            PreviewObjectKind::CommandOutput {
                command,
                output,
                failed,
            } => {
                append_command_output_view(container, command, output, *failed);
            }
            PreviewObjectKind::Image { path } => {
                if is_svg_extension(path) {
                    let (ed, sr) = build_svg_viewer(self, container, &meta_bar, page, item, path);
                    editor_handle = ed;
                    search_handle = sr;
                } else {
                    build_image_viewer(container, &meta_bar, path, &self.event_handler);
                }
            }
            PreviewObjectKind::InlineImage {
                mime_type, bytes, ..
            } => {
                build_inline_image_viewer(container, &meta_bar, bytes, mime_type, &self.event_handler);
            }
            PreviewObjectKind::SubagentTranscript {
                conversation_id,
                parent_session_id,
                role,
                roster_name,
                type_name,
                model,
                prompt_preview,
                output_preview,
                is_swarm,
                is_active,
            } => {
                build_subagent_transcript_view(
                    container,
                    &meta_bar,
                    conversation_id.as_deref(),
                    parent_session_id,
                    role,
                    roster_name.as_deref(),
                    type_name.as_deref(),
                    model.as_deref(),
                    prompt_preview.as_deref(),
                    output_preview.as_deref(),
                    *is_swarm,
                    *is_active,
                    workspace_cwd_opt,
                    &self.code_line_numbers,
                    &self.event_handler,
                );
            }
            PreviewObjectKind::File { path } => {
                let (ed, sr) = self.append_file_view(
                    container,
                    &meta_bar,
                    page,
                    item,
                    path,
                    workspace_cwd_opt.as_deref(),
                );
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
                    workspace_cwd_opt,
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
                build_web_preview_view(
                    container,
                    &meta_bar,
                    url.as_deref(),
                    html_path.as_deref(),
                    workspace_cwd_opt.as_deref(),
                    &self.event_handler,
                );
            }
            PreviewObjectKind::Mermaid { source, file_path } => {
                if let Some(path) = file_path
                    && let Ok(content) = read_editable_text_file(path)
                {
                    let (ed, sr) = build_mermaid_file_preview(
                        self, container, &meta_bar, page, item, path, &content,
                    );
                    editor_handle = ed;
                    search_handle = sr;
                } else {
                    search_handle =
                        build_mermaid_preview(container, &meta_bar, source, &self.event_handler);
                }
            }
            PreviewObjectKind::Latex { source } => {
                search_handle =
                    build_latex_preview(container, &meta_bar, source, &self.event_handler);
            }
        }

        let live_text_getter: Option<Rc<dyn Fn() -> String>> = editor_handle.as_ref().map(|ed| {
            let buf_w = ed.buffer().downgrade();
            let f: Rc<dyn Fn() -> String> = Rc::new(move || {
                buf_w.upgrade().map(|b| buffer_text(&b)).unwrap_or_default()
            });
            f
        });

        // Save As button for every artifact type
        append_save_as_button(&meta_bar, item, live_text_getter.clone(), &self.event_handler);

        if let Some(getter) = live_text_getter {
            append_copy_button(&meta_bar, &self.event_handler, move || Some(getter()));
        } else if has_copyable_source(&item.kind) {
            let kind_for_copy = item.kind.clone();
            append_copy_button(&meta_bar, &self.event_handler, move || {
                read_copyable_text(&kind_for_copy)
            });
        }

        if let Some(path) = extract_file_path(&item.kind)
            && path.exists()
        {
            let open_btn = gtk::Button::builder()
                .icon_name("agy-external-link-symbolic")
                .tooltip_text(i18n::t("preview.viewer.open_system_tip"))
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
        workspace_cwd: Option<&Path>,
    ) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "agy-alert-triangle-symbolic",
                i18n::t("preview.common.file_unavailable"),
                &i18n::tf("preview.common.not_found_on_disk", &[("path", &compact_path(path))]),
            );
            container.append(&empty);
            return (None, None);
        }

        if is_svg_extension(path) {
            return build_svg_viewer(self, container, meta_bar, page, item, path);
        }

        if is_raster_image_extension(path) {
            build_image_viewer(container, meta_bar, path, &self.event_handler);
            return (None, None);
        }

        if is_video_extension(path) {
            build_video_viewer(container, path);
            return (None, None);
        }

        if is_pdf_extension(path) {
            build_pdf_viewer(container, path, &self.event_handler);
            return (None, None);
        }

        match read_editable_text_file(path) {
            Ok(content) => {
                if is_html_extension(path) {
                    return build_html_file_preview(
                        self,
                        container,
                        meta_bar,
                        page,
                        item,
                        path,
                        &content,
                        workspace_cwd,
                    );
                }
                if is_mermaid_extension(path) {
                    return build_mermaid_file_preview(
                        self, container, meta_bar, page, item, path, &content,
                    );
                }
                if is_csv_extension(path) {
                    return build_csv_viewer(self, container, meta_bar, page, item, path, &content);
                }
                if is_structured_tree_extension(path) {
                    return build_json_yaml_viewer(
                        self, container, meta_bar, page, item, path, &content,
                    );
                }
                let built =
                    build_editable_file_view(self, container, meta_bar, page, item, path, &content);
                (Some(built.editor), Some(built.search))
            }
            Err(FileLoadError::Missing) => {
                container.append(&build_empty_placeholder(
                    "agy-alert-triangle-symbolic",
                    i18n::t("preview.common.file_unavailable"),
                    &i18n::tf("preview.common.not_found_on_disk", &[("path", &compact_path(path))]),
                ));
                (None, None)
            }
            Err(FileLoadError::TooLarge(meta_size)) => {
                let limit_kb = MAX_PREVIEW_FILE_BYTES / 1024;
                container.append(&build_empty_placeholder(
                    "agy-file-text-symbolic",
                    i18n::t("preview.viewer.file_too_large_title"),
                    &i18n::tf(
                        "preview.viewer.file_too_large_desc",
                        &[
                            ("size", &format!("{:.1}", meta_size as f64 / 1024.0)),
                            ("limit", &limit_kb.to_string()),
                        ],
                    ),
                ));
                (None, None)
            }
            Err(FileLoadError::ReadFailed) => {
                container.append(&build_empty_placeholder(
                    "agy-alert-circle-symbolic",
                    i18n::t("preview.common.file_read_error"),
                    &compact_path(path),
                ));
                (None, None)
            }
            Err(FileLoadError::Binary) => {
                container.append(&build_empty_placeholder(
                    "agy-file-text-symbolic",
                    i18n::t("preview.viewer.binary_title"),
                    i18n::t("preview.viewer.binary_desc"),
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
