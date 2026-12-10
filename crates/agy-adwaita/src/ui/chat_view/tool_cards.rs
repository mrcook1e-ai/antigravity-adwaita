use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use agy_acp::{
    ContentBlock, PermissionRequest, ToolCallContent, ToolCallInfo, ToolCallStatus,
    ToolCallUpdateInfo, ToolKind,
};
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use similar::{ChangeTag, TextDiff};

use crate::state::{
    PreviewItem, PreviewObjectKind, compact_path, folder_display_name, truncate_chars,
};

use super::media_card::{
    build_model_audio_card, build_model_image_card, build_scrollable_terminal_output,
    extract_terminal_output,
};

const MAX_INLINE_DIFF_LINES: usize = 14;
const MAX_INLINE_OUTPUT_CHARS: usize = 600;

pub(super) fn is_web_tool(info: &ToolCallInfo) -> bool {
    if matches!(info.kind, Some(ToolKind::Fetch)) {
        return true;
    }
    let lower = info.title.to_ascii_lowercase();
    if lower.contains("search_web")
        || lower.contains("google")
        || lower.contains("web search")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("fetch")
    {
        return true;
    }
    if let Some(raw) = &info.raw_input
        && (raw.get("url").is_some()
            || raw.get("domain").is_some()
            || raw.get("query").is_some() && matches!(info.kind, Some(ToolKind::Search) | None))
    {
        if let Some(q) = raw.get("url").and_then(|v| v.as_str())
            && (q.starts_with("http://") || q.starts_with("https://"))
        {
            return true;
        }
        if raw.get("domain").is_some() {
            return true;
        }
    }
    false
}

/// Auto-collapsed hairline capsule for file diffs, terminal commands, and standalone tool steps:
/// - Collapsed by default into a single clean pill (`[icon] filename.rs  +5 -2  [👁] ▸`) so diffs
///   never bloat the conversation stream.
/// - Clicking the capsule expands a compact inline preview (capped at 14 diff lines / 240 px).
/// - Clicking `[👁]` opens the FULL untruncated diff / command log / file in the right Preview Pane.
pub(super) struct StandaloneToolCard {
    tool_call_id: String,
    kind: Option<ToolKind>,
    raw_command: Option<String>,
    spinner: adw::Spinner,
    status_icon: gtk::Image,
    kind_icon_name: &'static str,
    title_label: gtk::Label,
    subtitle_label: gtk::Label,
    stat_add: gtk::Label,
    stat_del: gtk::Label,
    chevron: gtk::Image,
    preview_btn: gtk::Button,
    revealer: gtk::Revealer,
    body_box: gtk::Box,
    latest_preview: Rc<RefCell<Option<PreviewItem>>>,
    on_register_object: Rc<dyn Fn(PreviewItem)>,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    is_failed: Rc<Cell<bool>>,
}

impl StandaloneToolCard {
    pub(super) fn new(
        info: &ToolCallInfo,
        replaying: bool,
        session_cwd: Option<&Path>,
        on_register_object: Rc<dyn Fn(PreviewItem)>,
        on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    ) -> (gtk::Box, Self) {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["step-capsule"])
            .build();

        let header_outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();

        let header_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();

        let kind_icon_name = if is_web_tool(info) {
            "web-browser-symbolic"
        } else {
            tool_kind_icon(info.kind.as_ref(), &info.title)
        };
        let spinner = adw::Spinner::new();
        let status_icon = gtk::Image::from_icon_name(kind_icon_name);
        status_icon.set_visible(false);

        let raw_command = extract_command_text(info.kind.as_ref(), info.raw_input.as_ref());
        let nice_title = format_capsule_title(info);

        let title_label = gtk::Label::builder()
            .label(&nice_title)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["capsule-title"])
            .build();

        let subtitle_label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["dim-label", "caption"])
            .visible(false)
            .build();

        if let Some(sub) =
            tool_subtitle(info.kind.as_ref(), info.raw_input.as_ref(), &info.locations)
            && sub != nice_title
        {
            subtitle_label.set_label(&sub);
            subtitle_label.set_visible(true);
        }

        let stat_add = gtk::Label::builder()
            .css_classes(["diff-stat-add"])
            .visible(false)
            .build();
        let stat_del = gtk::Label::builder()
            .css_classes(["diff-stat-del"])
            .visible(false)
            .build();

        let chevron = gtk::Image::from_icon_name("pan-end-symbolic");
        chevron.add_css_class("dim-label");
        chevron.set_visible(false);

        header_inner.append(&spinner);
        header_inner.append(&status_icon);
        header_inner.append(&title_label);
        header_inner.append(&subtitle_label);
        header_inner.append(&stat_add);
        header_inner.append(&stat_del);
        header_inner.append(&chevron);

        let toggle_btn = gtk::Button::builder()
            .child(&header_inner)
            .hexpand(true)
            .focus_on_click(false)
            .tooltip_text(&info.title)
            .css_classes(["flat", "step-capsule-btn"])
            .build();

        let preview_btn = gtk::Button::builder()
            .icon_name("view-reveal-symbolic")
            .tooltip_text("Открыть полностью в панели предпросмотра")
            .focus_on_click(false)
            .visible(false)
            .margin_end(4)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        header_outer.append(&toggle_btn);
        header_outer.append(&preview_btn);
        card.append(&header_outer);

        let body_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["step-capsule-body"])
            .build();

        // Always starts collapsed into a sleek 1-line capsule!
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(false)
            .child(&body_box)
            .build();
        card.append(&revealer);

        let rev_clone = revealer.clone();
        let chev_clone = chevron.clone();
        let body_clone = body_box.clone();
        toggle_btn.connect_clicked(move |_| {
            if body_clone.first_child().is_none() {
                return;
            }
            let next = !rev_clone.reveals_child();
            rev_clone.set_reveal_child(next);
            chev_clone.set_icon_name(Some(if next {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
        });

        let latest_preview: Rc<RefCell<Option<PreviewItem>>> = Rc::new(RefCell::new(None));
        if let Some(open_cb) = on_open_preview.clone() {
            let item_ref = Rc::clone(&latest_preview);
            preview_btn.connect_clicked(move |_| {
                if let Some(item) = item_ref.borrow().clone() {
                    open_cb(item);
                }
            });
        }

        let widget = Self {
            tool_call_id: info.tool_call_id.clone(),
            kind: info.kind.clone(),
            raw_command,
            spinner,
            status_icon,
            kind_icon_name,
            title_label,
            subtitle_label,
            stat_add,
            stat_del,
            chevron,
            preview_btn,
            revealer,
            body_box,
            latest_preview,
            on_register_object,
            on_open_preview,
            is_failed: Rc::new(Cell::new(false)),
        };

        // Pre-register file path if known even before diff content arrives
        if let Some(file_path) = extract_tool_file_path(info, session_cwd)
            && file_path.is_file()
        {
            let item = PreviewItem {
                id: format!("tool:{}", info.tool_call_id),
                title: folder_display_name(&file_path),
                subtitle: Some(compact_path(&file_path)),
                icon_name: kind_icon_name,
                badge: None,
                kind: PreviewObjectKind::File { path: file_path },
            };
            *widget.latest_preview.borrow_mut() = Some(item);
            widget
                .preview_btn
                .set_visible(widget.on_open_preview.is_some());
        }

        widget.apply_status(info.status.as_ref(), replaying);
        widget.apply_content(&info.content, info.raw_output.as_ref(), &info.extra);
        (card, widget)
    }

    pub(super) fn update(&self, update: &ToolCallUpdateInfo, replaying: bool) {
        if let Some(title) = &update.title {
            self.title_label.set_label(&clean_file_title(title));
        }
        if let Some(status) = &update.status {
            self.apply_status(Some(status), replaying);
        }
        if let Some(content) = &update.content {
            self.apply_content(content, update.raw_output.as_ref(), &update.extra);
        } else if update.raw_output.is_some() || !update.extra.is_empty() {
            let (maybe_out, exit_code) =
                extract_terminal_output("", update.raw_output.as_ref(), &update.extra);
            if let Some(out) = maybe_out {
                self.apply_terminal_fallback_output(&out, exit_code);
            }
        }
    }

    pub(super) fn finalize_spinner(&self) {
        if self.spinner.is_visible() {
            self.spinner.set_visible(false);
            self.status_icon.set_icon_name(Some(self.kind_icon_name));
            self.status_icon.add_css_class("tool-kind-icon");
            self.status_icon.set_visible(true);
        }
    }

    fn apply_status(&self, status: Option<&ToolCallStatus>, replaying: bool) {
        match status {
            Some(ToolCallStatus::Completed) => {
                self.is_failed.set(false);
                self.spinner.set_visible(false);
                self.status_icon.set_icon_name(Some(self.kind_icon_name));
                self.status_icon.remove_css_class("tool-status-fail");
                self.status_icon.remove_css_class("tool-kind-icon");
                self.status_icon.add_css_class("tool-status-ok");
                self.status_icon.set_visible(true);
            }
            Some(ToolCallStatus::Failed) => {
                self.is_failed.set(true);
                self.spinner.set_visible(false);
                self.status_icon
                    .set_icon_name(Some("dialog-error-symbolic"));
                self.status_icon.remove_css_class("tool-kind-icon");
                self.status_icon.remove_css_class("tool-status-ok");
                self.status_icon.add_css_class("tool-status-fail");
                self.status_icon.set_visible(true);
            }
            _ if replaying => {
                self.spinner.set_visible(false);
                self.status_icon.set_icon_name(Some(self.kind_icon_name));
                self.status_icon.remove_css_class("tool-status-ok");
                self.status_icon.remove_css_class("tool-status-fail");
                self.status_icon.add_css_class("tool-kind-icon");
                self.status_icon.set_visible(true);
            }
            _ => {
                self.spinner.set_visible(true);
                self.status_icon.set_visible(false);
            }
        }
    }

    fn apply_terminal_fallback_output(&self, output: &str, exit_code: Option<i64>) {
        let trimmed = output.trim();
        if trimmed.is_empty() {
            return;
        }
        while let Some(c) = self.body_box.first_child() {
            self.body_box.remove(&c);
        }
        let cmd = self
            .raw_command
            .clone()
            .unwrap_or_else(|| self.title_label.label().to_string());
        let failed = self.is_failed.get() || exit_code.is_some_and(|c| c != 0);
        let lines = trimmed.lines().count();
        let preview_item = PreviewItem {
            id: format!("out:{}", self.tool_call_id),
            title: truncate_chars(&cmd, 46),
            subtitle: Some(format!("{lines} строк вывода")),
            icon_name: "utilities-terminal-symbolic",
            badge: Some(format!("{lines}L")),
            kind: PreviewObjectKind::CommandOutput {
                command: cmd.clone(),
                output: trimmed.to_string(),
                failed,
            },
        };
        let on_full = self.on_open_preview.clone().map(|cb| {
            let item = preview_item.clone();
            let f: Rc<dyn Fn()> = Rc::new(move || cb(item.clone()));
            f
        });
        let term_box =
            build_scrollable_terminal_output(&truncate_chars(&cmd, 56), trimmed, exit_code, failed, None, on_full);
        self.body_box.append(&term_box);

        *self.latest_preview.borrow_mut() = Some(preview_item.clone());
        self.preview_btn
            .set_visible(self.on_open_preview.is_some());
        (self.on_register_object)(preview_item);
        self.chevron.set_visible(true);
    }

    fn apply_content(
        &self,
        items: &[ToolCallContent],
        raw_output: Option<&serde_json::Value>,
        extra: &serde_json::Map<String, serde_json::Value>,
    ) {
        if items.is_empty() {
            return;
        }
        while let Some(c) = self.body_box.first_child() {
            self.body_box.remove(&c);
        }

        let mut total_added = 0usize;
        let mut total_removed = 0usize;
        let mut rendered_any = false;
        let mut first_diff_preview: Option<PreviewItem> = None;
        let mut collected_output = String::new();
        let (_, inferred_exit_code) = extract_terminal_output("", raw_output, extra);

        for item in items {
            match item {
                ToolCallContent::Diff {
                    path,
                    old_text,
                    new_text,
                } => {
                    let p = PathBuf::from(path);
                    let base_name = folder_display_name(&p);
                    self.title_label.set_label(&base_name);
                    let compact = compact_path(&p);
                    if compact != base_name {
                        self.subtitle_label.set_label(&compact);
                        self.subtitle_label.set_visible(true);
                    }
                    let old_s = old_text.as_deref().unwrap_or("");
                    let (diff_widget, added, removed, was_truncated) =
                        build_inline_diff_widget(old_s, new_text);
                    total_added += added;
                    total_removed += removed;
                    self.body_box.append(&diff_widget);

                    let badge = format_diff_badge(added, removed);
                    let preview_obj = PreviewItem {
                        id: format!("diff:{}:{path}", self.tool_call_id),
                        title: base_name,
                        subtitle: Some(compact),
                        icon_name: "document-edit-symbolic",
                        badge,
                        kind: PreviewObjectKind::Diff {
                            path: path.clone(),
                            old_text: old_s.to_string(),
                            new_text: new_text.clone(),
                            added,
                            removed,
                        },
                    };

                    if was_truncated
                        && let Some(open_cb) = self.on_open_preview.clone()
                    {
                        let p_item = preview_obj.clone();
                        let open_full = gtk::Button::builder()
                            .label("Открыть весь diff в панели →")
                            .halign(gtk::Align::Start)
                            .focus_on_click(false)
                            .css_classes(["flat", "caption", "capsule-more-link"])
                            .build();
                        open_full.connect_clicked(move |_| open_cb(p_item.clone()));
                        self.body_box.append(&open_full);
                    }

                    if first_diff_preview.is_none() {
                        first_diff_preview = Some(preview_obj);
                    }
                    rendered_any = true;
                }
                ToolCallContent::Content { content } => match content {
                    ContentBlock::Image {
                        data,
                        mime_type,
                        uri,
                    } => {
                        if let Some(img_card) = build_model_image_card(
                            data,
                            mime_type,
                            uri.as_deref(),
                            self.on_open_preview.clone(),
                            Some(Rc::clone(&self.on_register_object)),
                        ) {
                            self.body_box.append(&img_card);
                            rendered_any = true;
                        }
                    }
                    ContentBlock::Audio { data, mime_type } => {
                        if let Some(audio_card) =
                            build_model_audio_card(data, mime_type, Rc::new(|_| {}))
                        {
                            self.body_box.append(&audio_card);
                            rendered_any = true;
                        }
                    }
                    _ => {
                        if let Some(t) = content.as_text() {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                if !collected_output.is_empty() {
                                    collected_output.push('\n');
                                }
                                collected_output.push_str(trimmed);

                                let line_count = trimmed.lines().count();
                                let use_terminal_view = matches!(self.kind, Some(ToolKind::Execute))
                                    || line_count > 4
                                    || trimmed.len() > 260;

                                if use_terminal_view {
                                    let cmd_lbl = self
                                        .raw_command
                                        .clone()
                                        .unwrap_or_else(|| self.title_label.label().to_string());
                                    let on_full = self.on_open_preview.clone().map(|cb| {
                                        let preview_ref = Rc::clone(&self.latest_preview);
                                        let f: Rc<dyn Fn()> = Rc::new(move || {
                                            if let Some(it) = preview_ref.borrow().clone() {
                                                cb(it);
                                            }
                                        });
                                        f
                                    });
                                    let term_w = build_scrollable_terminal_output(
                                        &truncate_chars(&cmd_lbl, 56),
                                        trimmed,
                                        inferred_exit_code,
                                        self.is_failed.get(),
                                        None,
                                        on_full,
                                    );
                                    self.body_box.append(&term_w);
                                } else {
                                    let snippet = truncate_chars(trimmed, MAX_INLINE_OUTPUT_CHARS);
                                    let lbl = gtk::Label::builder()
                                        .label(&snippet)
                                        .halign(gtk::Align::Fill)
                                        .xalign(0.0)
                                        .wrap(true)
                                        .wrap_mode(gtk::pango::WrapMode::WordChar)
                                        .selectable(true)
                                        .css_classes(["permission-preview"])
                                        .build();
                                    self.body_box.append(&lbl);
                                }
                                rendered_any = true;
                            }
                        }
                    }
                },
                ToolCallContent::Terminal { terminal_id } => {
                    let (term_out, exit_code) =
                        extract_terminal_output(terminal_id, raw_output, extra);
                    let cmd_lbl = self
                        .raw_command
                        .clone()
                        .unwrap_or_else(|| format!("Терминал · {terminal_id}"));
                    if let Some(out_text) = term_out {
                        let trimmed = out_text.trim();
                        if !trimmed.is_empty() {
                            if !collected_output.is_empty() {
                                collected_output.push('\n');
                            }
                            collected_output.push_str(trimmed);
                            let on_full = self.on_open_preview.clone().map(|cb| {
                                let preview_ref = Rc::clone(&self.latest_preview);
                                let f: Rc<dyn Fn()> = Rc::new(move || {
                                    if let Some(it) = preview_ref.borrow().clone() {
                                        cb(it);
                                    }
                                });
                                f
                            });
                            let term_w = build_scrollable_terminal_output(
                                &truncate_chars(&cmd_lbl, 56),
                                trimmed,
                                exit_code,
                                self.is_failed.get() || exit_code.is_some_and(|c| c != 0),
                                None,
                                on_full,
                            );
                            self.body_box.append(&term_w);
                            rendered_any = true;
                        }
                    } else {
                        let status_line = if self.spinner.is_visible() {
                            format!("Терминал {terminal_id} · выполняется…")
                        } else {
                            format!("Терминал {terminal_id} · нет вывода")
                        };
                        let lbl = gtk::Label::builder()
                            .label(status_line)
                            .halign(gtk::Align::Start)
                            .css_classes(["dim-label", "caption", "monospace"])
                            .build();
                        self.body_box.append(&lbl);
                        rendered_any = true;
                    }
                }
                ToolCallContent::Other(_) => {}
            }
        }

        if total_added > 0 {
            self.stat_add.set_label(&format!("+{total_added}"));
            self.stat_add.set_visible(true);
        }
        if total_removed > 0 {
            self.stat_del.set_label(&format!("-{total_removed}"));
            self.stat_del.set_visible(true);
        }

        // Register the primary inspectable object for the right Preview Pane
        let registered = if let Some(diff_item) = first_diff_preview {
            Some(diff_item)
        } else if !collected_output.is_empty() {
            let cmd = self
                .raw_command
                .clone()
                .unwrap_or_else(|| self.title_label.label().to_string());
            let title = truncate_chars(&cmd, 46);
            let lines = collected_output.lines().count();
            Some(PreviewItem {
                id: format!("out:{}", self.tool_call_id),
                title,
                subtitle: Some(format!("{lines} строк вывода")),
                icon_name: if matches!(self.kind, Some(ToolKind::Execute)) {
                    "utilities-terminal-symbolic"
                } else {
                    self.kind_icon_name
                },
                badge: Some(format!("{lines}L")),
                kind: PreviewObjectKind::CommandOutput {
                    command: cmd,
                    output: collected_output,
                    failed: self.is_failed.get(),
                },
            })
        } else {
            None
        };

        if let Some(item) = registered {
            *self.latest_preview.borrow_mut() = Some(item.clone());
            self.preview_btn
                .set_visible(self.on_open_preview.is_some());
            (self.on_register_object)(item);
        }

        self.chevron.set_visible(rendered_any);
        if !rendered_any {
            self.revealer.set_reveal_child(false);
        }
    }
}

pub(super) fn build_inline_diff_widget(
    old_text: &str,
    new_text: &str,
) -> (gtk::ScrolledWindow, usize, usize, bool) {
    let diff = TextDiff::from_lines(old_text, new_text);
    let vbox = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .css_classes(["diff-inner"])
        .build();

    let mut added = 0usize;
    let mut removed = 0usize;
    let mut rendered = 0usize;
    let mut truncated = false;

    for group in diff.grouped_ops(2) {
        for op in group {
            for change in diff.iter_changes(&op) {
                let (prefix, class) = match change.tag() {
                    ChangeTag::Delete => {
                        removed += 1;
                        ("-", Some("diff-del"))
                    }
                    ChangeTag::Insert => {
                        added += 1;
                        ("+", Some("diff-add"))
                    }
                    ChangeTag::Equal => (" ", None),
                };

                if rendered < MAX_INLINE_DIFF_LINES {
                    let line_txt = change.value().trim_end_matches(['\r', '\n']);
                    let lbl = gtk::Label::builder()
                        .label(format!("{prefix} {line_txt}"))
                        .halign(gtk::Align::Fill)
                        .xalign(0.0)
                        .selectable(true)
                        .css_classes(["diff-line"])
                        .build();
                    if let Some(cls) = class {
                        lbl.add_css_class(cls);
                    }
                    vbox.append(&lbl);
                    rendered += 1;
                } else {
                    truncated = true;
                }
            }
        }
    }

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false)
        .propagate_natural_height(true)
        .max_content_height(240)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["diff-box"])
        .child(&vbox)
        .build();

    (scroller, added, removed, truncated)
}

pub(super) fn format_diff_badge(added: usize, removed: usize) -> Option<String> {
    match (added > 0, removed > 0) {
        (true, true) => Some(format!("+{added} -{removed}")),
        (true, false) => Some(format!("+{added}")),
        (false, true) => Some(format!("-{removed}")),
        (false, false) => None,
    }
}

pub(super) fn clean_file_title(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("File ") {
        let p = Path::new(rest.trim());
        let name = folder_display_name(p);
        if !name.is_empty() && name != rest.trim() {
            return name;
        }
    }
    truncate_chars(trimmed, 68)
}

pub(super) fn format_capsule_title(info: &ToolCallInfo) -> String {
    if let Some(loc) = info.locations.first() {
        let name = folder_display_name(Path::new(&loc.path));
        if !name.is_empty() {
            return name;
        }
    }
    clean_file_title(&info.title)
}

pub(super) fn extract_command_text(
    kind: Option<&ToolKind>,
    raw_input: Option<&serde_json::Value>,
) -> Option<String> {
    if matches!(kind, Some(ToolKind::Execute)) {
        return raw_input
            .and_then(|v| {
                v.get("command")
                    .or_else(|| v.get("cmd"))
                    .or_else(|| v.get("CommandLine"))
            })
            .and_then(|v| v.as_str())
            .map(str::to_string);
    }
    None
}

pub(super) fn extract_tool_file_path(info: &ToolCallInfo, session_cwd: Option<&Path>) -> Option<PathBuf> {
    let raw_path = info
        .locations
        .first()
        .map(|l| l.path.as_str())
        .or_else(|| {
            info.raw_input.as_ref().and_then(|v| {
                v.get("path")
                    .or_else(|| v.get("Path"))
                    .or_else(|| v.get("file_path"))
                    .and_then(|p| p.as_str())
            })
        })?;
    let p = PathBuf::from(raw_path);
    if p.is_absolute() {
        Some(p)
    } else {
        session_cwd.map(|cwd| cwd.join(p))
    }
}

pub(super) fn tool_subtitle(
    kind: Option<&ToolKind>,
    raw_input: Option<&serde_json::Value>,
    locations: &[agy_acp::ToolCallLocation],
) -> Option<String> {
    if let Some(cmd) = extract_command_text(kind, raw_input) {
        return Some(cmd);
    }
    if let Some(loc) = locations.first() {
        let compact = compact_path(Path::new(&loc.path));
        return Some(match loc.line {
            Some(line) => format!("{compact}:{line}"),
            None => compact,
        });
    }
    None
}

pub(super) fn content_to_display_text(content: &ContentBlock) -> Option<String> {
    match content {
        ContentBlock::Text { text, .. } => Some(text.clone()),
        ContentBlock::ResourceLink { name, uri, .. } => Some(format!("[{name}]({uri})")),
        ContentBlock::Resource { resource } => resource.text.clone(),
        _ => None,
    }
}

pub(super) fn permission_preview_text(req: &PermissionRequest) -> Option<String> {
    if let Some(raw) = &req.params.tool_call.raw_input {
        if let Some(cmd) = raw.get("command").and_then(|v| v.as_str()) {
            return Some(cmd.to_string());
        }
        if let Ok(pretty) = serde_json::to_string_pretty(raw) {
            return Some(pretty);
        }
    }
    if let Some(items) = &req.params.tool_call.content {
        for item in items {
            if let ToolCallContent::Content { content } = item
                && let Some(t) = content.as_text()
            {
                return Some(t.to_string());
            }
        }
    }
    None
}

pub(super) fn tool_kind_icon(kind: Option<&ToolKind>, title: &str) -> &'static str {
    let lower = title.to_ascii_lowercase();
    if lower.contains("search_web") || lower.contains("google") || lower.contains("fetch") {
        return "web-browser-symbolic";
    }
    match kind {
        Some(ToolKind::Read) => "document-open-symbolic",
        Some(ToolKind::Edit) => "document-edit-symbolic",
        Some(ToolKind::Delete) => "user-trash-symbolic",
        Some(ToolKind::Move) => "edit-cut-symbolic",
        Some(ToolKind::Search) => "system-search-symbolic",
        Some(ToolKind::Execute) => "utilities-terminal-symbolic",
        Some(ToolKind::Fetch) => "web-browser-symbolic",
        Some(ToolKind::Think) => "emoji-objects-symbolic",
        _ => "system-run-symbolic",
    }
}
