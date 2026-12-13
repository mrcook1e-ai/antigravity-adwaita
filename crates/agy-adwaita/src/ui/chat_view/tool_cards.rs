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

use crate::i18n;
use crate::state::{
    PreviewItem, PreviewObjectKind, compact_path, folder_display_name, truncate_chars,
};

use super::media_card::{
    build_model_audio_card, build_model_image_card, build_scrollable_terminal_output,
    extract_terminal_output,
};

const MAX_INLINE_DIFF_LINES: usize = 14;
const MAX_INLINE_OUTPUT_CHARS: usize = 600;
const MAX_INLINE_TERMINAL_CHARS: usize = 16 * 1024;
pub(super) const MAX_STORED_OUTPUT_BYTES: usize = 256 * 1024;
pub(super) const MAX_STORED_DIFF_BYTES: usize = 512 * 1024;

pub(super) fn cap_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

pub(super) fn count_diff_lines_fast(old_text: &str, new_text: &str) -> (usize, usize) {
    if old_text.len().saturating_add(new_text.len()) > MAX_STORED_DIFF_BYTES {
        let old_lines = old_text.lines().count();
        let new_lines = new_text.lines().count();
        return if new_lines >= old_lines {
            (new_lines - old_lines, 0)
        } else {
            (0, old_lines - new_lines)
        };
    }
    let diff = TextDiff::from_lines(old_text, new_text);
    let mut added = 0usize;
    let mut removed = 0usize;
    for group in diff.grouped_ops(2) {
        for op in group {
            for change in diff.iter_changes(&op) {
                match change.tag() {
                    ChangeTag::Insert => added += 1,
                    ChangeTag::Delete => removed += 1,
                    ChangeTag::Equal => {}
                }
            }
        }
    }
    (added, removed)
}

enum DeferredBodyChunk {
    Diff {
        preview: PreviewItem,
    },
    Terminal {
        cmd_label: String,
        output: String,
        exit_code: Option<i64>,
        failed: bool,
    },
    ShortText(String),
    Image {
        data: String,
        mime_type: String,
        uri: Option<String>,
    },
    Audio {
        data: String,
        mime_type: String,
    },
    StatusLine(String),
}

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
    pending_body: Rc<RefCell<Option<Vec<DeferredBodyChunk>>>>,
    latest_preview: Rc<RefCell<Option<PreviewItem>>>,
    on_register_object: Rc<dyn Fn(PreviewItem)>,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    is_failed: Rc<Cell<bool>>,
}

impl StandaloneToolCard {
    pub(super) fn new(
        info: &ToolCallInfo,
        replaying: bool,
        register_preview: bool,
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
            "agy-world-symbolic"
        } else {
            tool_kind_icon(info.kind.as_ref(), &info.title)
        };
        let spinner = adw::Spinner::new();
        let status_icon = gtk::Image::from_icon_name(kind_icon_name);
        status_icon.set_visible(false);

        let raw_command = extract_command_text(info.kind.as_ref(), info.raw_input.as_ref());
        let nice_title = format_capsule_title(info);
        let sub_opt = tool_subtitle(info.kind.as_ref(), info.raw_input.as_ref(), &info.locations);

        // Avoid showing the exact same shell command twice (truncated in title + full in subtitle).
        let title_prefix = nice_title.trim_end_matches('…');
        let subtitle_duplicates_title = sub_opt.as_deref().is_some_and(|sub| {
            sub == nice_title || (!title_prefix.is_empty() && sub.starts_with(title_prefix))
        });

        let (display_title, display_subtitle) = if subtitle_duplicates_title {
            (sub_opt.unwrap_or(nice_title), None)
        } else {
            (nice_title, sub_opt)
        };
        let has_subtitle = display_subtitle.is_some();

        let title_label = gtk::Label::builder()
            .label(&display_title)
            .halign(gtk::Align::Start)
            .hexpand(!has_subtitle)
            .width_chars(0)
            .single_line_mode(true)
            .lines(1)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["capsule-title"])
            .build();

        let subtitle_label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .hexpand(has_subtitle)
            .width_chars(0)
            .single_line_mode(true)
            .lines(1)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["dim-label", "caption"])
            .visible(has_subtitle)
            .build();

        if let Some(sub) = display_subtitle {
            subtitle_label.set_label(&sub);
        }

        let stat_add = gtk::Label::builder()
            .css_classes(["diff-stat-add"])
            .visible(false)
            .build();
        let stat_del = gtk::Label::builder()
            .css_classes(["diff-stat-del"])
            .visible(false)
            .build();

        let chevron = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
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
            .icon_name("agy-eye-symbolic")
            .tooltip_text(i18n::t("chat.tool.open_full_preview_tooltip"))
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

        let latest_preview: Rc<RefCell<Option<PreviewItem>>> = Rc::new(RefCell::new(None));
        let pending_body: Rc<RefCell<Option<Vec<DeferredBodyChunk>>>> =
            Rc::new(RefCell::new(None));

        let rev_weak = revealer.downgrade();
        let chev_weak = chevron.downgrade();
        let body_weak = body_box.downgrade();
        let pending_clone = Rc::clone(&pending_body);
        let latest_prev_for_toggle = Rc::clone(&latest_preview);
        let on_open_for_toggle = on_open_preview.clone();
        let on_reg_for_toggle = Rc::clone(&on_register_object);
        toggle_btn.connect_clicked(move |_| {
            let (Some(rev_w), Some(chev_w), Some(body_w)) =
                (rev_weak.upgrade(), chev_weak.upgrade(), body_weak.upgrade())
            else {
                return;
            };
            let has_pending = pending_clone.borrow().is_some();
            if body_w.first_child().is_none() && !has_pending {
                return;
            }
            let next = !rev_w.reveals_child();
            if next && let Some(chunks) = pending_clone.borrow_mut().take() {
                materialize_body_chunks(
                    &body_w,
                    chunks,
                    &latest_prev_for_toggle,
                    &on_open_for_toggle,
                    &on_reg_for_toggle,
                );
            }
            rev_w.set_reveal_child(next);
            chev_w.set_icon_name(Some(if next {
                "agy-chevron-down-symbolic"
            } else {
                "agy-chevron-right-symbolic"
            }));
        });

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
            pending_body,
            latest_preview,
            on_register_object,
            on_open_preview,
            is_failed: Rc::new(Cell::new(false)),
        };

        // Pre-register file path if known even before diff content arrives (without main-thread stat()).
        if let Some(file_path) = extract_tool_file_path(info, session_cwd)
            && !file_path.as_os_str().is_empty()
            && !file_path.to_str().is_some_and(|s| s.ends_with('/'))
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
        widget.apply_content(&info.content, info.raw_output.as_ref(), &info.extra, register_preview);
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
            self.apply_content(content, update.raw_output.as_ref(), &update.extra, true);
        } else if update.raw_output.is_some() || !update.extra.is_empty() {
            let (maybe_out, exit_code) =
                extract_terminal_output("", update.raw_output.as_ref(), &update.extra);
            if let Some(out) = maybe_out {
                self.apply_terminal_fallback_output(&out, exit_code, true);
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
                    .set_icon_name(Some("agy-alert-circle-symbolic"));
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

    fn apply_terminal_fallback_output(
        &self,
        output: &str,
        exit_code: Option<i64>,
        register_preview: bool,
    ) {
        let trimmed = output.trim();
        if trimmed.is_empty() {
            return;
        }
        let capped = cap_utf8_bytes(trimmed, MAX_STORED_OUTPUT_BYTES);
        while let Some(c) = self.body_box.first_child() {
            self.body_box.remove(&c);
        }
        let cmd = self
            .raw_command
            .clone()
            .unwrap_or_else(|| self.title_label.label().to_string());
        let failed = self.is_failed.get() || exit_code.is_some_and(|c| c != 0);
        let lines = capped.lines().count();
        let preview_item = PreviewItem {
            id: format!("out:{}", self.tool_call_id),
            title: collapse_single_line(&cmd, 46),
            subtitle: Some(i18n::tn("chat.output.lines", lines)),
            icon_name: "agy-terminal-symbolic",
            badge: Some(format!("{lines}L")),
            kind: PreviewObjectKind::CommandOutput {
                command: cmd.clone(),
                output: capped.clone(),
                failed,
            },
        };

        let chunks = vec![DeferredBodyChunk::Terminal {
            cmd_label: truncate_chars(&cmd, 56),
            output: cap_utf8_bytes(&capped, MAX_INLINE_TERMINAL_CHARS),
            exit_code,
            failed,
        }];

        *self.latest_preview.borrow_mut() = Some(preview_item.clone());
        self.preview_btn
            .set_visible(self.on_open_preview.is_some());
        if register_preview {
            (self.on_register_object)(preview_item);
        }

        if self.revealer.reveals_child() {
            *self.pending_body.borrow_mut() = None;
            materialize_body_chunks(
                &self.body_box,
                chunks,
                &self.latest_preview,
                &self.on_open_preview,
                &self.on_register_object,
            );
        } else {
            *self.pending_body.borrow_mut() = Some(chunks);
        }
        self.chevron.set_visible(true);
    }

    fn apply_content(
        &self,
        items: &[ToolCallContent],
        raw_output: Option<&serde_json::Value>,
        extra: &serde_json::Map<String, serde_json::Value>,
        register_preview: bool,
    ) {
        if items.is_empty() {
            if raw_output.is_some() || !extra.is_empty() {
                let (maybe_out, exit_code) = extract_terminal_output("", raw_output, extra);
                if let Some(out) = maybe_out {
                    self.apply_terminal_fallback_output(&out, exit_code, register_preview);
                }
            }
            return;
        }
        while let Some(c) = self.body_box.first_child() {
            self.body_box.remove(&c);
        }

        let mut total_added = 0usize;
        let mut total_removed = 0usize;
        let mut chunks: Vec<DeferredBodyChunk> = Vec::new();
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
                    let (added, removed) = count_diff_lines_fast(old_s, new_text);
                    total_added += added;
                    total_removed += removed;

                    let old_capped = cap_utf8_bytes(old_s, MAX_STORED_DIFF_BYTES);
                    let new_capped = cap_utf8_bytes(new_text, MAX_STORED_DIFF_BYTES);
                    let badge = format_diff_badge(added, removed);
                    let preview_obj = PreviewItem {
                        id: format!("diff:{}:{path}", self.tool_call_id),
                        title: base_name,
                        subtitle: Some(compact),
                        icon_name: "agy-edit-symbolic",
                        badge,
                        kind: PreviewObjectKind::Diff {
                            path: path.clone(),
                            old_text: old_capped,
                            new_text: new_capped,
                            added,
                            removed,
                        },
                    };

                    chunks.push(DeferredBodyChunk::Diff {
                        preview: preview_obj.clone(),
                    });

                    if first_diff_preview.is_none() {
                        first_diff_preview = Some(preview_obj);
                    }
                }
                ToolCallContent::Content { content } => match content {
                    ContentBlock::Image {
                        data,
                        mime_type,
                        uri,
                    } => {
                        chunks.push(DeferredBodyChunk::Image {
                            data: data.clone(),
                            mime_type: mime_type.clone(),
                            uri: uri.clone(),
                        });
                    }
                    ContentBlock::Audio { data, mime_type } => {
                        chunks.push(DeferredBodyChunk::Audio {
                            data: data.clone(),
                            mime_type: mime_type.clone(),
                        });
                    }
                    _ => {
                        if let Some(t) = content.as_text() {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                if collected_output.len() < MAX_STORED_OUTPUT_BYTES {
                                    if !collected_output.is_empty() {
                                        collected_output.push('\n');
                                    }
                                    let remain =
                                        MAX_STORED_OUTPUT_BYTES.saturating_sub(collected_output.len());
                                    collected_output.push_str(&cap_utf8_bytes(trimmed, remain));
                                }

                                let line_count = trimmed.lines().count();
                                let use_terminal_view = matches!(self.kind, Some(ToolKind::Execute))
                                    || line_count > 4
                                    || trimmed.len() > 260;

                                if use_terminal_view {
                                    let cmd_lbl = self
                                        .raw_command
                                        .clone()
                                        .unwrap_or_else(|| self.title_label.label().to_string());
                                    chunks.push(DeferredBodyChunk::Terminal {
                                        cmd_label: truncate_chars(&cmd_lbl, 56),
                                        output: cap_utf8_bytes(trimmed, MAX_INLINE_TERMINAL_CHARS),
                                        exit_code: inferred_exit_code,
                                        failed: self.is_failed.get(),
                                    });
                                } else {
                                    chunks.push(DeferredBodyChunk::ShortText(truncate_chars(
                                        trimmed,
                                        MAX_INLINE_OUTPUT_CHARS,
                                    )));
                                }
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
                        .unwrap_or_else(|| i18n::tf("chat.tool.terminal_id", &[("id", terminal_id)]));
                    if let Some(out_text) = term_out {
                        let trimmed = out_text.trim();
                        if !trimmed.is_empty() {
                            let capped = cap_utf8_bytes(trimmed, MAX_STORED_OUTPUT_BYTES);
                            if collected_output.len() < MAX_STORED_OUTPUT_BYTES {
                                if !collected_output.is_empty() {
                                    collected_output.push('\n');
                                }
                                let remain =
                                    MAX_STORED_OUTPUT_BYTES.saturating_sub(collected_output.len());
                                collected_output.push_str(&cap_utf8_bytes(&capped, remain));
                            }
                            chunks.push(DeferredBodyChunk::Terminal {
                                cmd_label: truncate_chars(&cmd_lbl, 56),
                                output: cap_utf8_bytes(&capped, MAX_INLINE_TERMINAL_CHARS),
                                exit_code,
                                failed: self.is_failed.get() || exit_code.is_some_and(|c| c != 0),
                            });
                        }
                    } else {
                        let status_line = if self.spinner.is_visible() {
                            i18n::tf("chat.tool.terminal_running", &[("id", terminal_id)])
                        } else {
                            i18n::tf("chat.tool.terminal_no_output", &[("id", terminal_id)])
                        };
                        chunks.push(DeferredBodyChunk::StatusLine(status_line));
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
                subtitle: Some(i18n::tn("chat.output.lines", lines)),
                icon_name: if matches!(self.kind, Some(ToolKind::Execute)) {
                    "agy-terminal-symbolic"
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
            if register_preview {
                (self.on_register_object)(item);
            }
        }

        let rendered_any = !chunks.is_empty();
        if rendered_any {
            if self.revealer.reveals_child() {
                *self.pending_body.borrow_mut() = None;
                materialize_body_chunks(
                    &self.body_box,
                    chunks,
                    &self.latest_preview,
                    &self.on_open_preview,
                    &self.on_register_object,
                );
            } else {
                *self.pending_body.borrow_mut() = Some(chunks);
            }
        } else {
            if raw_output.is_some() || !extra.is_empty() {
                let (maybe_out, exit_code) = extract_terminal_output("", raw_output, extra);
                if let Some(out) = maybe_out
                    && !out.trim().is_empty()
                {
                    self.apply_terminal_fallback_output(&out, exit_code, register_preview);
                    return;
                }
            }
            *self.pending_body.borrow_mut() = None;
        }

        self.chevron.set_visible(rendered_any);
        if !rendered_any {
            self.revealer.set_reveal_child(false);
        }
    }
}

fn materialize_body_chunks(
    body_box: &gtk::Box,
    chunks: Vec<DeferredBodyChunk>,
    latest_preview: &Rc<RefCell<Option<PreviewItem>>>,
    on_open_preview: &Option<Rc<dyn Fn(PreviewItem)>>,
    on_register_object: &Rc<dyn Fn(PreviewItem)>,
) {
    while let Some(c) = body_box.first_child() {
        body_box.remove(&c);
    }
    for chunk in chunks {
        match chunk {
            DeferredBodyChunk::Diff { preview } => {
                let (old_text, new_text) = match &preview.kind {
                    PreviewObjectKind::Diff {
                        old_text, new_text, ..
                    } => (old_text.as_str(), new_text.as_str()),
                    _ => ("", ""),
                };
                let (diff_widget, _added, _removed, was_truncated) =
                    build_inline_diff_widget(old_text, new_text);
                body_box.append(&diff_widget);
                if was_truncated
                    && let Some(open_cb) = on_open_preview.clone()
                {
                    let open_full = gtk::Button::builder()
                        .label(i18n::t("chat.tool.open_full_diff_btn"))
                        .halign(gtk::Align::Start)
                        .focus_on_click(false)
                        .css_classes(["flat", "caption", "capsule-more-link"])
                        .build();
                    open_full.connect_clicked(move |_| open_cb(preview.clone()));
                    body_box.append(&open_full);
                }
            }
            DeferredBodyChunk::Terminal {
                cmd_label,
                output,
                exit_code,
                failed,
            } => {
                let on_full = on_open_preview.clone().map(|cb| {
                    let preview_ref = Rc::clone(latest_preview);
                    let f: Rc<dyn Fn()> = Rc::new(move || {
                        if let Some(it) = preview_ref.borrow().clone() {
                            cb(it);
                        }
                    });
                    f
                });
                let term_w = build_scrollable_terminal_output(
                    &cmd_label,
                    &output,
                    exit_code,
                    failed,
                    None,
                    on_full,
                );
                body_box.append(&term_w);
            }
            DeferredBodyChunk::ShortText(snippet) => {
                let lbl = gtk::Label::builder()
                    .label(&snippet)
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .hexpand(true)
                    .width_chars(0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .css_classes(["permission-preview"])
                    .build();
                body_box.append(&lbl);
            }
            DeferredBodyChunk::Image {
                data,
                mime_type,
                uri,
            } => {
                if let Some(img_card) = build_model_image_card(
                    &data,
                    &mime_type,
                    uri.as_deref(),
                    on_open_preview.clone(),
                    Some(Rc::clone(on_register_object)),
                ) {
                    body_box.append(&img_card);
                }
            }
            DeferredBodyChunk::Audio { data, mime_type } => {
                if let Some(audio_card) =
                    build_model_audio_card(&data, &mime_type, Rc::new(|_| {}))
                {
                    body_box.append(&audio_card);
                }
            }
            DeferredBodyChunk::StatusLine(status_line) => {
                let lbl = gtk::Label::builder()
                    .label(status_line)
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .hexpand(true)
                    .width_chars(0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .css_classes(["dim-label", "caption", "monospace"])
                    .build();
                body_box.append(&lbl);
            }
        }
    }
}

/// Extracts the primary inspectable `PreviewItem` (diff or command/tool output) directly from
/// a `ToolCallInfo` so `TaskActivityCard` can register objects in the Preview Pane without
/// eagerly constructing `StandaloneToolCard` GTK widgets.
pub(super) fn extract_preview_item_from_tool_call(info: &ToolCallInfo) -> Option<PreviewItem> {
    let mut collected_output = String::new();
    let failed = matches!(info.status, Some(ToolCallStatus::Failed));
    let kind_icon_name = if is_web_tool(info) {
        "agy-world-symbolic"
    } else {
        tool_kind_icon(info.kind.as_ref(), &info.title)
    };
    let raw_cmd = extract_command_text(info.kind.as_ref(), info.raw_input.as_ref());

    for item in &info.content {
        match item {
            ToolCallContent::Diff {
                path,
                old_text,
                new_text,
            } => {
                let p = PathBuf::from(path);
                let base_name = folder_display_name(&p);
                let compact = compact_path(&p);
                let old_s = old_text.as_deref().unwrap_or("");
                let (added, removed) = count_diff_lines_fast(old_s, new_text);
                return Some(PreviewItem {
                    id: format!("diff:{}:{path}", info.tool_call_id),
                    title: base_name,
                    subtitle: Some(compact),
                    icon_name: "agy-edit-symbolic",
                    badge: format_diff_badge(added, removed),
                    kind: PreviewObjectKind::Diff {
                        path: path.clone(),
                        old_text: cap_utf8_bytes(old_s, MAX_STORED_DIFF_BYTES),
                        new_text: cap_utf8_bytes(new_text, MAX_STORED_DIFF_BYTES),
                        added,
                        removed,
                    },
                });
            }
            ToolCallContent::Content { content } => {
                if let Some(t) = content.as_text() {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() && collected_output.len() < MAX_STORED_OUTPUT_BYTES {
                        if !collected_output.is_empty() {
                            collected_output.push('\n');
                        }
                        let remain = MAX_STORED_OUTPUT_BYTES.saturating_sub(collected_output.len());
                        collected_output.push_str(&cap_utf8_bytes(trimmed, remain));
                    }
                }
            }
            ToolCallContent::Terminal { terminal_id } => {
                let (term_out, _) =
                    extract_terminal_output(terminal_id, info.raw_output.as_ref(), &info.extra);
                if let Some(out) = term_out {
                    let trimmed = out.trim();
                    if !trimmed.is_empty() && collected_output.len() < MAX_STORED_OUTPUT_BYTES {
                        if !collected_output.is_empty() {
                            collected_output.push('\n');
                        }
                        let remain = MAX_STORED_OUTPUT_BYTES.saturating_sub(collected_output.len());
                        collected_output.push_str(&cap_utf8_bytes(trimmed, remain));
                    }
                }
            }
            ToolCallContent::Other(_) => {}
        }
    }

    if collected_output.is_empty()
        && (info.raw_output.is_some() || !info.extra.is_empty())
        && let (Some(out), _) = extract_terminal_output("", info.raw_output.as_ref(), &info.extra)
    {
        let trimmed = out.trim();
        if !trimmed.is_empty() {
            collected_output = cap_utf8_bytes(trimmed, MAX_STORED_OUTPUT_BYTES);
        }
    }

    if collected_output.is_empty() {
        return None;
    }

    let cmd = raw_cmd.unwrap_or_else(|| format_capsule_title(info));
    let lines = collected_output.lines().count();
    Some(PreviewItem {
        id: format!("out:{}", info.tool_call_id),
        title: truncate_chars(&cmd, 46),
        subtitle: Some(i18n::tn("chat.output.lines", lines)),
        icon_name: if matches!(info.kind, Some(ToolKind::Execute)) {
            "agy-terminal-symbolic"
        } else {
            kind_icon_name
        },
        badge: Some(format!("{lines}L")),
        kind: PreviewObjectKind::CommandOutput {
            command: cmd,
            output: collected_output,
            failed,
        },
    })
}

pub(super) fn build_inline_diff_widget(
    old_text: &str,
    new_text: &str,
) -> (gtk::ScrolledWindow, usize, usize, bool) {
    let old_capped = if old_text.len() > MAX_STORED_DIFF_BYTES {
        cap_utf8_bytes(old_text, MAX_STORED_DIFF_BYTES)
    } else {
        String::new()
    };
    let new_capped = if new_text.len() > MAX_STORED_DIFF_BYTES {
        cap_utf8_bytes(new_text, MAX_STORED_DIFF_BYTES)
    } else {
        String::new()
    };
    let old_src = if old_capped.is_empty() {
        old_text
    } else {
        &old_capped
    };
    let new_src = if new_capped.is_empty() {
        new_text
    } else {
        &new_capped
    };
    let diff = TextDiff::from_lines(old_src, new_src);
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

/// Collapses newlines/tabs/runs of whitespace into a single clean line capped at `max_chars`.
pub(super) fn collapse_single_line(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_chars.saturating_mul(2) + 8));
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    truncate_chars(out.trim_end(), max_chars)
}

pub(super) fn clean_file_title(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("File ") {
        let p = Path::new(rest.trim());
        let name = folder_display_name(p);
        if !name.is_empty() && name != rest.trim() {
            return collapse_single_line(&name, 68);
        }
    }
    collapse_single_line(trimmed, 68)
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
        let one_line = collapse_single_line(&cmd, 96);
        if !one_line.is_empty() {
            return Some(one_line);
        }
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

pub(super) fn compact_tool_call_content(items: &[ToolCallContent]) -> Vec<ToolCallContent> {
    items
        .iter()
        .map(|item| match item {
            ToolCallContent::Diff {
                path,
                old_text,
                new_text,
            } => ToolCallContent::Diff {
                path: path.clone(),
                old_text: old_text
                    .as_deref()
                    .map(|s| cap_utf8_bytes(s, MAX_STORED_DIFF_BYTES)),
                new_text: cap_utf8_bytes(new_text, MAX_STORED_DIFF_BYTES),
            },
            ToolCallContent::Content { content } => match content {
                ContentBlock::Text {
                    text,
                    annotations,
                    meta,
                } => ToolCallContent::Content {
                    content: ContentBlock::Text {
                        text: cap_utf8_bytes(text, MAX_STORED_OUTPUT_BYTES),
                        annotations: annotations.clone(),
                        meta: meta.clone(),
                    },
                },
                other => ToolCallContent::Content {
                    content: other.clone(),
                },
            },
            other => other.clone(),
        })
        .collect()
}

pub(super) fn compact_json_value(val: &serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::String(s) if s.len() > MAX_STORED_OUTPUT_BYTES => {
            serde_json::Value::String(cap_utf8_bytes(s, MAX_STORED_OUTPUT_BYTES))
        }
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), compact_json_value(v));
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(compact_json_value).collect())
        }
        other => other.clone(),
    }
}

pub(super) fn compact_tool_call_info(info: &ToolCallInfo) -> ToolCallInfo {
    ToolCallInfo {
        tool_call_id: info.tool_call_id.clone(),
        title: info.title.clone(),
        kind: info.kind.clone(),
        status: info.status.clone(),
        content: compact_tool_call_content(&info.content),
        locations: info.locations.clone(),
        raw_input: info.raw_input.as_ref().map(compact_json_value),
        raw_output: info.raw_output.as_ref().map(compact_json_value),
        extra: info
            .extra
            .iter()
            .map(|(k, v)| (k.clone(), compact_json_value(v)))
            .collect(),
    }
}

pub(super) fn compact_tool_call_update_info(update: &ToolCallUpdateInfo) -> ToolCallUpdateInfo {
    ToolCallUpdateInfo {
        tool_call_id: update.tool_call_id.clone(),
        title: update.title.clone(),
        kind: update.kind.clone(),
        status: update.status.clone(),
        content: update.content.as_deref().map(compact_tool_call_content),
        locations: update.locations.clone(),
        raw_input: update.raw_input.as_ref().map(compact_json_value),
        raw_output: update.raw_output.as_ref().map(compact_json_value),
        extra: update
            .extra
            .iter()
            .map(|(k, v)| (k.clone(), compact_json_value(v)))
            .collect(),
    }
}

pub(super) fn merge_tool_call_update(info: &mut ToolCallInfo, update: &ToolCallUpdateInfo) {
    if let Some(kind) = &update.kind {
        info.kind = Some(kind.clone());
    }
    if let Some(title) = &update.title {
        let trimmed = title.trim();
        if !trimmed.is_empty()
            && (!matches!(info.kind, Some(ToolKind::Execute)) || info.title.trim().is_empty())
        {
            info.title = title.clone();
        }
    }
    if let Some(status) = &update.status {
        info.status = Some(status.clone());
    }
    if let Some(content) = &update.content
        && !content.is_empty()
    {
        info.content = compact_tool_call_content(content);
    }
    if let Some(locations) = &update.locations
        && !locations.is_empty()
    {
        info.locations = locations.clone();
    }
    if let Some(raw_input) = &update.raw_input {
        info.raw_input = Some(compact_json_value(raw_input));
    }
    if let Some(raw_output) = &update.raw_output
        && (!raw_output.is_null() || info.raw_output.is_none())
    {
        info.raw_output = Some(compact_json_value(raw_output));
    }
    for (k, v) in &update.extra {
        info.extra.insert(k.clone(), compact_json_value(v));
    }
}

pub(super) fn merge_tool_call_update_owned(
    info: &mut ToolCallInfo,
    update: ToolCallUpdateInfo,
    compact: bool,
) {
    if let Some(kind) = update.kind {
        info.kind = Some(kind);
    }
    if let Some(title) = update.title {
        let trimmed = title.trim();
        if !trimmed.is_empty()
            && (!matches!(info.kind, Some(ToolKind::Execute)) || info.title.trim().is_empty())
        {
            info.title = title;
        }
    }
    if let Some(status) = update.status {
        info.status = Some(status);
    }
    if let Some(content) = update.content
        && !content.is_empty()
    {
        info.content = if compact {
            compact_tool_call_content(&content)
        } else {
            content
        };
    }
    if let Some(locations) = update.locations
        && !locations.is_empty()
    {
        info.locations = locations;
    }
    if let Some(raw_input) = update.raw_input {
        info.raw_input = Some(if compact {
            compact_json_value(&raw_input)
        } else {
            raw_input
        });
    }
    if let Some(raw_output) = update.raw_output
        && (!raw_output.is_null() || info.raw_output.is_none())
    {
        info.raw_output = Some(if compact {
            compact_json_value(&raw_output)
        } else {
            raw_output
        });
    }
    for (k, v) in update.extra {
        let val = if compact { compact_json_value(&v) } else { v };
        info.extra.insert(k, val);
    }
}

pub(super) fn merge_tool_call_update_into_update_with_mode(
    target: &mut ToolCallUpdateInfo,
    update: ToolCallUpdateInfo,
    compact: bool,
) {
    if let Some(kind) = update.kind {
        target.kind = Some(kind);
    }
    if let Some(title) = update.title
        && !title.trim().is_empty()
    {
        let is_cmd = matches!(target.kind, Some(ToolKind::Execute));
        let has_title = target
            .title
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty());
        if !is_cmd || !has_title {
            target.title = Some(title);
        }
    }
    if let Some(status) = update.status {
        target.status = Some(status);
    }
    if let Some(content) = update.content
        && !content.is_empty()
    {
        target.content = Some(if compact {
            compact_tool_call_content(&content)
        } else {
            content
        });
    }
    if let Some(locations) = update.locations
        && !locations.is_empty()
    {
        target.locations = Some(locations);
    }
    if let Some(raw_input) = update.raw_input {
        target.raw_input = Some(if compact {
            compact_json_value(&raw_input)
        } else {
            raw_input
        });
    }
    if let Some(raw_output) = update.raw_output
        && (!raw_output.is_null() || target.raw_output.is_none())
    {
        target.raw_output = Some(if compact {
            compact_json_value(&raw_output)
        } else {
            raw_output
        });
    }
    for (k, v) in update.extra {
        let val = if compact { compact_json_value(&v) } else { v };
        target.extra.insert(k, val);
    }
}

pub(super) fn tool_kind_icon(kind: Option<&ToolKind>, title: &str) -> &'static str {
    let lower = title.to_ascii_lowercase();
    if lower.contains("search_web") || lower.contains("google") || lower.contains("fetch") {
        return "agy-world-symbolic";
    }
    match kind {
        Some(ToolKind::Read) => "agy-file-text-symbolic",
        Some(ToolKind::Edit) => "agy-edit-symbolic",
        Some(ToolKind::Delete) => "agy-trash-symbolic",
        Some(ToolKind::Move) => "agy-scissors-symbolic",
        Some(ToolKind::Search) => "agy-search-symbolic",
        Some(ToolKind::Execute) => "agy-terminal-symbolic",
        Some(ToolKind::Fetch) => "agy-world-symbolic",
        Some(ToolKind::Think) => "agy-bulb-symbolic",
        _ => "agy-tool-symbolic",
    }
}
