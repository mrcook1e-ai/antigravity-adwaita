use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;

use crate::state::PreviewObjectKind;
use crate::ui::code_block::build_source_view;
use crate::ui::markdown::{MarkdownCallbacks, MarkdownView};

use super::super::{PreviewEvent, PreviewEventHandler, emit_preview_event};
use super::search::SearchBarHandle;

pub(super) const MAX_PREVIEW_FILE_BYTES: u64 = 512 * 1024;

pub(super) enum FileLoadError {
    Missing,
    TooLarge(u64),
    ReadFailed,
    Binary,
}

pub(super) fn read_editable_text_file(path: &Path) -> Result<String, FileLoadError> {
    if !path.is_file() {
        return Err(FileLoadError::Missing);
    }
    let meta_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if meta_size > MAX_PREVIEW_FILE_BYTES {
        return Err(FileLoadError::TooLarge(meta_size));
    }
    let bytes = std::fs::read(path).map_err(|_| FileLoadError::ReadFailed)?;
    if bytes.iter().take(4096).any(|&b| b == 0) {
        return Err(FileLoadError::Binary);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn append_search_toggle_button(meta_bar: &gtk::Box, search: &SearchBarHandle) {
    let search_btn = gtk::Button::builder()
        .icon_name("agy-search-symbolic")
        .tooltip_text("Поиск (Ctrl+F)")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let sw = search.downgrade();
    search_btn.connect_clicked(move |_| {
        if let Some(sr) = sw.upgrade() {
            sr.reveal_and_focus();
        }
    });
    meta_bar.append(&search_btn);
}

pub(super) fn append_copy_button<F: Fn() -> Option<String> + 'static>(
    meta_bar: &gtk::Box,
    event_handler: &PreviewEventHandler,
    get_text: F,
) {
    let copy_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text("Копировать содержимое")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let eh_toast = Rc::clone(event_handler);
    copy_btn.connect_clicked(move |_| {
        let Some(text) = get_text() else {
            emit_preview_event(
                &eh_toast,
                PreviewEvent::Toast(
                    "Не удалось скопировать: файл бинарный, отсутствует или больше 512 КБ"
                        .to_string(),
                ),
            );
            return;
        };
        if let Some(display) = gdk::Display::default() {
            display.clipboard().set_text(&text);
        }
        emit_preview_event(
            &eh_toast,
            PreviewEvent::Toast("Содержимое скопировано".to_string()),
        );
    });
    meta_bar.append(&copy_btn);
}

pub(super) fn append_readonly_source_view(
    container: &gtk::Box,
    lang_hint: &str,
    code: &str,
) -> SearchBarHandle {
    let (view, buf) = build_source_view(lang_hint, code, true);
    let search = SearchBarHandle::new(view.clone(), buf);
    container.append(&search.revealer);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&view)
        .build();
    container.append(&scroller);
    search
}

pub(super) fn append_command_output_view(
    container: &gtk::Box,
    command: &str,
    output: &str,
    failed: bool,
) {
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
        .css_classes(if failed {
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

pub(super) fn render_markdown_into_pad(
    pad: &gtk::Box,
    markdown: &str,
    cwd: Option<PathBuf>,
    code_line_numbers: &Rc<Cell<bool>>,
    event_handler: &PreviewEventHandler,
) {
    while let Some(child) = pad.first_child() {
        pad.remove(&child);
    }
    let eh_toast = Rc::clone(event_handler);
    let eh_uri = Rc::clone(event_handler);
    let eh_prev = Rc::clone(event_handler);
    let eh_diag = Rc::clone(event_handler);
    let callbacks = MarkdownCallbacks {
        on_toast: Rc::new(move |msg| {
            emit_preview_event(&eh_toast, PreviewEvent::Toast(msg.to_string()));
        }),
        on_open_uri: Rc::new(move |uri| {
            emit_preview_event(&eh_uri, PreviewEvent::OpenUri(uri.to_string()));
        }),
        on_preview: Some(Rc::new(move |item| {
            emit_preview_event(&eh_prev, PreviewEvent::OpenPreviewItem(item));
        })),
        render_inline_diagram: Some(Rc::new(move |kind, src| {
            super::diagrams::build_inline_diagram_card(kind, src, &eh_diag)
        })),
        session_cwd: cwd,
        code_line_numbers: Rc::clone(code_line_numbers),
    };
    let mut md_view = MarkdownView::new(callbacks);
    md_view.push_chunk(markdown);
    md_view.finish();
    pad.append(md_view.widget());
}

pub(super) fn has_copyable_source(kind: &PreviewObjectKind) -> bool {
    !matches!(
        kind,
        PreviewObjectKind::Image { .. }
            | PreviewObjectKind::InlineImage { .. }
            | PreviewObjectKind::SubagentTranscript { .. }
    )
}

pub(super) fn read_copyable_text(kind: &PreviewObjectKind) -> Option<String> {
    match kind {
        PreviewObjectKind::Code { code, .. } => Some(code.clone()),
        PreviewObjectKind::CommandOutput { output, .. } => Some(output.clone()),
        PreviewObjectKind::MarkdownText { markdown } => Some(markdown.clone()),
        PreviewObjectKind::Diff { new_text, .. } => Some(new_text.clone()),
        PreviewObjectKind::RawDiff { diff_text, .. } => Some(diff_text.clone()),
        PreviewObjectKind::File { path } => read_editable_text_file(path).ok(),
        PreviewObjectKind::Image { .. }
        | PreviewObjectKind::InlineImage { .. }
        | PreviewObjectKind::SubagentTranscript { .. } => None,
        PreviewObjectKind::WebPreview { url, html_path } => url
            .clone()
            .or_else(|| html_path.as_ref().and_then(|p| read_editable_text_file(p).ok())),
        PreviewObjectKind::Mermaid { source, .. } | PreviewObjectKind::Latex { source } => {
            Some(source.clone())
        }
    }
}

pub(super) fn extract_file_path(kind: &PreviewObjectKind) -> Option<PathBuf> {
    match kind {
        PreviewObjectKind::Diff { path, .. } => Some(PathBuf::from(path)),
        PreviewObjectKind::RawDiff { path, .. }
        | PreviewObjectKind::File { path }
        | PreviewObjectKind::Image { path } => Some(path.clone()),
        PreviewObjectKind::WebPreview {
            html_path: Some(path),
            ..
        }
        | PreviewObjectKind::Mermaid {
            file_path: Some(path),
            ..
        } => Some(path.clone()),
        _ => None,
    }
}
