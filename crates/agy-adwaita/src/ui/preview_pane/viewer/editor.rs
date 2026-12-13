use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use sourceview5 as sv;

use crate::i18n;
use crate::state::{PreviewItem, folder_display_name};
use crate::ui::code_block::build_editable_source_view;

use super::super::tabs::PreviewTabState;
use super::super::{PreviewEvent, PreviewEventHandler, PreviewPane, emit_preview_event};
use super::render::{read_editable_text_file, render_markdown_into_pad};
use super::search::{SearchBarHandle, WeakSearchBarHandle};

/// Converts a 1-based line number into a 0-based `GtkTextBuffer` line index clamped to `[0, line_count - 1]`.
pub fn clamp_line_to_index(one_based_line: usize, line_count: i32) -> i32 {
    if line_count <= 0 {
        return 0;
    }
    let zero_based = one_based_line.saturating_sub(1);
    let max_idx = (line_count - 1) as usize;
    zero_based.min(max_idx) as i32
}

pub fn is_markdown_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

pub fn write_editor_file(path: &Path, content: &str) -> std::io::Result<()> {
    std::fs::write(path, content.as_bytes())
}

pub fn is_text_modified(baseline: &str, current: &str) -> bool {
    baseline != current
}

pub(super) fn buffer_text(buffer: &sv::Buffer) -> String {
    buffer
        .text(&buffer.start_iter(), &buffer.end_iter(), false)
        .to_string()
}

#[derive(Clone)]
struct MarkdownModeState {
    code_toggle: gtk::ToggleButton,
    rendered_pad: gtk::Box,
    cwd: Option<PathBuf>,
    code_line_numbers: Rc<Cell<bool>>,
    event_handler: PreviewEventHandler,
}

#[derive(Clone)]
struct WeakMarkdownModeState {
    code_toggle: glib::WeakRef<gtk::ToggleButton>,
    rendered_pad: glib::WeakRef<gtk::Box>,
    cwd: Option<PathBuf>,
    code_line_numbers: Weak<Cell<bool>>,
    event_handler: Weak<RefCell<Option<Rc<dyn Fn(PreviewEvent)>>>>,
}

impl MarkdownModeState {
    fn downgrade(&self) -> WeakMarkdownModeState {
        WeakMarkdownModeState {
            code_toggle: self.code_toggle.downgrade(),
            rendered_pad: self.rendered_pad.downgrade(),
            cwd: self.cwd.clone(),
            code_line_numbers: Rc::downgrade(&self.code_line_numbers),
            event_handler: Rc::downgrade(&self.event_handler),
        }
    }
}

impl WeakMarkdownModeState {
    fn upgrade(&self) -> Option<MarkdownModeState> {
        Some(MarkdownModeState {
            code_toggle: self.code_toggle.upgrade()?,
            rendered_pad: self.rendered_pad.upgrade()?,
            cwd: self.cwd.clone(),
            code_line_numbers: self.code_line_numbers.upgrade()?,
            event_handler: self.event_handler.upgrade()?,
        })
    }
}

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct EditableTabHandle {
    tab_id: String,
    path: PathBuf,
    page: adw::TabPage,
    view: sv::View,
    buffer: sv::Buffer,
    baseline_text: Rc<RefCell<String>>,
    baseline_char_count: Rc<Cell<i32>>,
    suppress_changed: Rc<Cell<bool>>,
    save_btn: gtk::Button,
    undo_btn: gtk::Button,
    redo_btn: gtk::Button,
    search_btn: gtk::Button,
    search: SearchBarHandle,
    markdown: Option<MarkdownModeState>,
}

#[derive(Clone)]
struct WeakEditableTabHandle {
    tab_id: String,
    path: PathBuf,
    page: glib::WeakRef<adw::TabPage>,
    view: glib::WeakRef<sv::View>,
    buffer: glib::WeakRef<sv::Buffer>,
    baseline_text: Weak<RefCell<String>>,
    baseline_char_count: Weak<Cell<i32>>,
    suppress_changed: Weak<Cell<bool>>,
    save_btn: glib::WeakRef<gtk::Button>,
    undo_btn: glib::WeakRef<gtk::Button>,
    redo_btn: glib::WeakRef<gtk::Button>,
    search_btn: glib::WeakRef<gtk::Button>,
    search: WeakSearchBarHandle,
    markdown: Option<WeakMarkdownModeState>,
}

impl WeakEditableTabHandle {
    fn upgrade(&self) -> Option<EditableTabHandle> {
        Some(EditableTabHandle {
            tab_id: self.tab_id.clone(),
            path: self.path.clone(),
            page: self.page.upgrade()?,
            view: self.view.upgrade()?,
            buffer: self.buffer.upgrade()?,
            baseline_text: self.baseline_text.upgrade()?,
            baseline_char_count: self.baseline_char_count.upgrade()?,
            suppress_changed: self.suppress_changed.upgrade()?,
            save_btn: self.save_btn.upgrade()?,
            undo_btn: self.undo_btn.upgrade()?,
            redo_btn: self.redo_btn.upgrade()?,
            search_btn: self.search_btn.upgrade()?,
            search: self.search.upgrade()?,
            markdown: self.markdown.as_ref().and_then(WeakMarkdownModeState::upgrade),
        })
    }
}

pub(super) struct EditableFileBuild {
    pub(super) editor: EditableTabHandle,
    pub(super) search: SearchBarHandle,
}

impl EditableTabHandle {
    pub(super) fn buffer(&self) -> &sv::Buffer {
        &self.buffer
    }

    fn downgrade(&self) -> WeakEditableTabHandle {
        WeakEditableTabHandle {
            tab_id: self.tab_id.clone(),
            path: self.path.clone(),
            page: self.page.downgrade(),
            view: self.view.downgrade(),
            buffer: self.buffer.downgrade(),
            baseline_text: Rc::downgrade(&self.baseline_text),
            baseline_char_count: Rc::downgrade(&self.baseline_char_count),
            suppress_changed: Rc::downgrade(&self.suppress_changed),
            save_btn: self.save_btn.downgrade(),
            undo_btn: self.undo_btn.downgrade(),
            redo_btn: self.redo_btn.downgrade(),
            search_btn: self.search_btn.downgrade(),
            search: self.search.downgrade(),
            markdown: self.markdown.as_ref().map(MarkdownModeState::downgrade),
        }
    }
    pub(super) fn current_text(&self) -> String {
        buffer_text(&self.buffer)
    }

    pub(super) fn is_dirty(&self) -> bool {
        if self.buffer.char_count() != self.baseline_char_count.get() {
            return true;
        }
        is_text_modified(&self.baseline_text.borrow(), &buffer_text(&self.buffer))
    }

    pub(super) fn switch_to_code_mode(&self) {
        if let Some(md) = &self.markdown
            && !md.code_toggle.is_active()
        {
            md.code_toggle.set_active(true);
        }
    }

    pub(super) fn jump_to_line(&self, one_based_line: usize) {
        self.switch_to_code_mode();

        let idx = clamp_line_to_index(one_based_line, self.buffer.line_count());
        if let Some(iter) = self.buffer.iter_at_line(idx) {
            self.buffer.place_cursor(&iter);
        }

        let view = self.view.clone();
        let buffer = self.buffer.clone();
        glib::idle_add_local_once(move || {
            let target_idx = clamp_line_to_index(one_based_line, buffer.line_count());
            if let Some(mut iter) = buffer.iter_at_line(target_idx) {
                buffer.place_cursor(&iter);
                view.scroll_to_iter(&mut iter, 0.15, true, 0.0, 0.25);
            }
            view.grab_focus();
        });
    }

    pub(super) fn save(&self, pane: &PreviewPane) -> bool {
        self.save_with_state(&pane.tab_state, &pane.event_handler)
    }

    fn save_with_state(
        &self,
        tab_state: &Rc<RefCell<PreviewTabState>>,
        event_handler: &PreviewEventHandler,
    ) -> bool {
        let text = buffer_text(&self.buffer);
        match write_editor_file(&self.path, &text) {
            Ok(()) => {
                self.baseline_char_count.set(self.buffer.char_count());
                *self.baseline_text.borrow_mut() = text;
                self.sync_dirty_ui(tab_state);
                let filename = folder_display_name(&self.path);
                emit_preview_event(
                    event_handler,
                    PreviewEvent::Toast(i18n::tf(
                        "preview.editor.saved_toast",
                        &[("name", &filename)],
                    )),
                );
                emit_preview_event(
                    event_handler,
                    PreviewEvent::WorkspaceFsChanged { structural: false },
                );
                true
            }
            Err(err) => {
                tracing::warn!(
                    path = %self.path.display(),
                    %err,
                    "failed to save file from preview editor"
                );
                emit_preview_event(
                    event_handler,
                    PreviewEvent::Toast(i18n::tf(
                        "preview.editor.save_error_toast",
                        &[("err", &err.to_string())],
                    )),
                );
                false
            }
        }
    }

    pub(super) fn reload_from_disk_if_changed(&self, pane: &PreviewPane) -> Result<(), ()> {
        if self.is_dirty() {
            return Ok(());
        }
        let content = read_editable_text_file(&self.path).map_err(|_| ())?;
        if content == *self.baseline_text.borrow() {
            return Ok(());
        }

        self.suppress_changed.set(true);
        self.buffer.set_enable_undo(false);
        self.buffer.begin_irreversible_action();
        self.buffer.set_text(&content);
        self.buffer.end_irreversible_action();
        self.buffer.set_enable_undo(true);
        self.baseline_char_count.set(self.buffer.char_count());
        *self.baseline_text.borrow_mut() = buffer_text(&self.buffer);
        self.suppress_changed.set(false);

        self.sync_dirty_ui(&pane.tab_state);
        self.undo_btn.set_sensitive(self.buffer.can_undo());
        self.redo_btn.set_sensitive(self.buffer.can_redo());

        if let Some(md) = &self.markdown {
            render_markdown_into_pad(
                &md.rendered_pad,
                &content,
                md.cwd.clone(),
                &md.code_line_numbers,
                &md.event_handler,
            );
        }
        Ok(())
    }

    fn sync_dirty_ui(&self, tab_state: &Rc<RefCell<PreviewTabState>>) {
        let dirty = self.is_dirty();
        if let Some(new_title) = tab_state.borrow_mut().set_dirty(&self.tab_id, dirty) {
            self.page.set_title(&new_title);
        }
        self.save_btn.set_sensitive(dirty);
        if dirty {
            self.save_btn.add_css_class("preview-save-dirty");
            self.save_btn.add_css_class("accent");
        } else {
            self.save_btn.remove_css_class("preview-save-dirty");
            self.save_btn.remove_css_class("accent");
        }
        if let Some(md) = &self.markdown {
            self.save_btn
                .set_visible(md.code_toggle.is_active() || dirty);
        }
    }
}

pub(super) fn build_editable_file_view(
    pane: &PreviewPane,
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    page: &adw::TabPage,
    item: &PreviewItem,
    path: &Path,
    content: &str,
) -> EditableFileBuild {
    let is_md = is_markdown_extension(path);
    let lang_hint = if is_md {
        "markdown"
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("text")
            })
    };

    let (view, buffer) = build_editable_source_view(lang_hint, content, true);
    let search = SearchBarHandle::new(view.clone(), buffer.clone());

    let undo_btn = gtk::Button::builder()
        .icon_name("agy-undo-symbolic")
        .tooltip_text(i18n::t("preview.editor.undo_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let redo_btn = gtk::Button::builder()
        .icon_name("agy-redo-symbolic")
        .tooltip_text(i18n::t("preview.editor.redo_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let search_btn = gtk::Button::builder()
        .icon_name("agy-search-symbolic")
        .tooltip_text(i18n::t("preview.editor.search_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let save_btn = gtk::Button::builder()
        .icon_name("agy-save-symbolic")
        .tooltip_text(i18n::t("preview.editor.save_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn", "preview-save-btn"])
        .build();

    let mut markdown_state: Option<MarkdownModeState> = None;

    let code_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&view)
        .build();

    container.append(&search.revealer);

    if is_md {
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
            .tooltip_text(i18n::t("preview.editor.md_preview_tip"))
            .css_classes(["caption", "preview-mode-btn"])
            .build();
        let code_toggle = gtk::ToggleButton::builder()
            .label(i18n::t("preview.common.code"))
            .focus_on_click(false)
            .tooltip_text(i18n::t("preview.editor.md_code_tip"))
            .css_classes(["caption", "preview-mode-btn"])
            .build();
        code_toggle.set_group(Some(&view_toggle));
        mode_box.append(&view_toggle);
        mode_box.append(&code_toggle);
        meta_bar.append(&mode_box);

        undo_btn.set_visible(false);
        redo_btn.set_visible(false);
        search_btn.set_visible(false);
        save_btn.set_visible(false);

        let rendered_pad = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(14)
            .margin_end(14)
            .build();
        let md_cwd = path.parent().map(Path::to_path_buf);
        render_markdown_into_pad(
            &rendered_pad,
            content,
            md_cwd.clone(),
            &pane.code_line_numbers,
            &pane.event_handler,
        );
        let rendered_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&rendered_pad)
            .build();

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .vexpand(true)
            .hexpand(true)
            .build();
        stack.add_named(&rendered_scroller, Some("rendered"));
        stack.add_named(&code_scroller, Some("code"));
        stack.set_visible_child_name("rendered");
        container.append(&stack);

        markdown_state = Some(MarkdownModeState {
            code_toggle: code_toggle.clone(),
            rendered_pad: rendered_pad.clone(),
            cwd: md_cwd.clone(),
            code_line_numbers: Rc::clone(&pane.code_line_numbers),
            event_handler: Rc::clone(&pane.event_handler),
        });

        let pad_w = rendered_pad.downgrade();
        let md_cwd = md_cwd;
        let line_nums_w = Rc::downgrade(&pane.code_line_numbers);
        let eh_w = Rc::downgrade(&pane.event_handler);
        let buf_for_md = buffer.downgrade();
        let view_for_md = view.downgrade();
        let search_for_md = search.downgrade();
        let undo_for_md = undo_btn.downgrade();
        let redo_for_md = redo_btn.downgrade();
        let search_btn_for_md = search_btn.downgrade();
        let save_btn_for_md = save_btn.downgrade();
        let stack_for_md = stack.downgrade();
        code_toggle.connect_toggled(move |btn| {
            let in_code = btn.is_active();
            if let Some(w) = undo_for_md.upgrade() {
                w.set_visible(in_code);
            }
            if let Some(w) = redo_for_md.upgrade() {
                w.set_visible(in_code);
            }
            if let Some(w) = search_btn_for_md.upgrade() {
                w.set_visible(in_code);
            }
            if in_code {
                if let Some(w) = save_btn_for_md.upgrade() {
                    w.set_visible(true);
                }
                if let Some(s) = stack_for_md.upgrade() {
                    s.set_visible_child_name("code");
                }
                if let Some(v) = view_for_md.upgrade() {
                    v.grab_focus();
                }
            } else {
                if let Some(sr) = search_for_md.upgrade() {
                    sr.hide_quietly();
                }
                if let Some(w) = save_btn_for_md.upgrade() {
                    w.set_visible(w.is_sensitive());
                }
                if let (Some(pad), Some(buf), Some(ln), Some(eh)) = (
                    pad_w.upgrade(),
                    buf_for_md.upgrade(),
                    line_nums_w.upgrade(),
                    eh_w.upgrade(),
                ) {
                    let current_md = buffer_text(&buf);
                    render_markdown_into_pad(&pad, &current_md, md_cwd.clone(), &ln, &eh);
                }
                if let Some(s) = stack_for_md.upgrade() {
                    s.set_visible_child_name("rendered");
                }
            }
        });
    } else {
        container.append(&code_scroller);
    }

    meta_bar.append(&undo_btn);
    meta_bar.append(&redo_btn);
    meta_bar.append(&search_btn);
    meta_bar.append(&save_btn);

    let baseline_char_count = Rc::new(Cell::new(buffer.char_count()));
    let baseline_text = Rc::new(RefCell::new(buffer_text(&buffer)));

    let handle = EditableTabHandle {
        tab_id: item.id.clone(),
        path: path.to_path_buf(),
        page: page.clone(),
        view: view.clone(),
        buffer: buffer.clone(),
        baseline_text,
        baseline_char_count,
        suppress_changed: Rc::new(Cell::new(false)),
        save_btn: save_btn.clone(),
        undo_btn: undo_btn.clone(),
        redo_btn: redo_btn.clone(),
        search_btn: search_btn.clone(),
        search: search.clone(),
        markdown: markdown_state,
    };

    wire_editor_signals(&handle, pane);

    EditableFileBuild {
        editor: handle,
        search,
    }
}

fn wire_editor_signals(handle: &EditableTabHandle, pane: &PreviewPane) {
    {
        let hw = handle.downgrade();
        let tab_state_w = Rc::downgrade(&pane.tab_state);
        handle.buffer.connect_changed(move |_| {
            if let (Some(h), Some(tab_state)) = (hw.upgrade(), tab_state_w.upgrade())
                && !h.suppress_changed.get()
            {
                h.sync_dirty_ui(&tab_state);
            }
        });
    }

    {
        let undo_btn_w = handle.undo_btn.downgrade();
        handle.buffer.connect_can_undo_notify(move |buf| {
            if let Some(undo_btn) = undo_btn_w.upgrade() {
                undo_btn.set_sensitive(buf.can_undo());
            }
        });
    }

    {
        let redo_btn_w = handle.redo_btn.downgrade();
        handle.buffer.connect_can_redo_notify(move |buf| {
            if let Some(redo_btn) = redo_btn_w.upgrade() {
                redo_btn.set_sensitive(buf.can_redo());
            }
        });
    }

    {
        let buf_w = handle.buffer.downgrade();
        let view_w = handle.view.downgrade();
        handle.undo_btn.connect_clicked(move |_| {
            if let Some(buf) = buf_w.upgrade()
                && buf.can_undo()
            {
                buf.undo();
            }
            if let Some(view) = view_w.upgrade() {
                view.grab_focus();
            }
        });
    }

    {
        let buf_w = handle.buffer.downgrade();
        let view_w = handle.view.downgrade();
        handle.redo_btn.connect_clicked(move |_| {
            if let Some(buf) = buf_w.upgrade()
                && buf.can_redo()
            {
                buf.redo();
            }
            if let Some(view) = view_w.upgrade() {
                view.grab_focus();
            }
        });
    }

    {
        let hw = handle.downgrade();
        handle.search_btn.connect_clicked(move |_| {
            if let Some(h) = hw.upgrade() {
                h.switch_to_code_mode();
                h.search.reveal_and_focus();
            }
        });
    }

    {
        let hw = handle.downgrade();
        let ts_w = Rc::downgrade(&pane.tab_state);
        let eh_w = Rc::downgrade(&pane.event_handler);
        handle.save_btn.connect_clicked(move |_| {
            if let (Some(h), Some(ts), Some(eh)) = (hw.upgrade(), ts_w.upgrade(), eh_w.upgrade()) {
                h.save_with_state(&ts, &eh);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::render::{FileLoadError, read_editable_text_file};
    use super::{
        clamp_line_to_index, is_markdown_extension, is_text_modified, write_editor_file,
    };

    #[test]
    fn dirty_comparison_clears_when_reverted_to_baseline() {
        assert!(!is_text_modified("fn a() {}\n", "fn a() {}\n"));
        assert!(is_text_modified("fn a() {}\n", "fn b() {}\n"));
        assert!(!is_text_modified("", ""));
    }

    #[test]
    fn reads_text_files_and_rejects_binary_or_missing() {
        let dir = std::env::temp_dir().join(format!("agy_read_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let txt = dir.join("note.md");
        let bin = dir.join("blob.bin");
        let missing = dir.join("absent.rs");

        std::fs::write(&txt, "# Heading\n").unwrap();
        std::fs::write(&bin, [0x7f, 0x45, 0x4c, 0x46, 0x00]).unwrap();

        assert_eq!(read_editable_text_file(&txt).ok().as_deref(), Some("# Heading\n"));
        assert!(matches!(read_editable_text_file(&bin), Err(FileLoadError::Binary)));
        assert!(matches!(read_editable_text_file(&missing), Err(FileLoadError::Missing)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamps_one_based_line_numbers_safely() {
        assert_eq!(clamp_line_to_index(0, 10), 0);
        assert_eq!(clamp_line_to_index(1, 10), 0);
        assert_eq!(clamp_line_to_index(5, 10), 4);
        assert_eq!(clamp_line_to_index(10, 10), 9);
        assert_eq!(clamp_line_to_index(25, 10), 9);
        assert_eq!(clamp_line_to_index(usize::MAX, 10), 9);
        assert_eq!(clamp_line_to_index(4, 0), 0);
        assert_eq!(clamp_line_to_index(4, -3), 0);
    }

    #[test]
    fn detects_markdown_extensions_case_insensitively() {
        assert!(is_markdown_extension(Path::new("README.md")));
        assert!(is_markdown_extension(Path::new("docs/GUIDE.MD")));
        assert!(is_markdown_extension(Path::new("notes.markdown")));
        assert!(!is_markdown_extension(Path::new("src/main.rs")));
        assert!(!is_markdown_extension(Path::new("Makefile")));
    }

    #[test]
    fn write_editor_file_persists_and_reports_errors() {
        let dir = std::env::temp_dir().join(format!("agy_editor_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.rs");

        write_editor_file(&file, "fn main() {}\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn main() {}\n");

        let missing_parent = dir.join("no_such_dir").join("fail.rs");
        assert!(write_editor_file(&missing_parent, "oops").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
