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

const MAX_INLINE_DIFF_LINES: usize = 14;
const MAX_INLINE_OUTPUT_CHARS: usize = 600;

/// Collapsible capsule grouping consecutive `read` / `search` / `fetch` / web-search steps,
/// with smart globe (`web-browser-symbolic`), search (`system-search-symbolic`), or file icons
/// and clickable rows that open referenced files in the right Preview Pane.
struct ExploreGroupItem {
    title: String,
    kind: Option<ToolKind>,
    is_web: bool,
    status: ToolCallStatus,
    row_label: gtk::Label,
    row_spinner: adw::Spinner,
    row_icon: gtk::Image,
}

pub(super) struct ExploreGroupWidget {
    spinner: adw::Spinner,
    group_icon: gtk::Image,
    header_label: gtk::Label,
    rows_box: gtk::Box,
    items: Vec<ExploreGroupItem>,
    on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    session_cwd: Option<PathBuf>,
}

impl ExploreGroupWidget {
    pub(super) fn new(
        first: &ToolCallInfo,
        replaying: bool,
        on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
        session_cwd: Option<PathBuf>,
    ) -> (gtk::Box, Rc<RefCell<Self>>) {
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .build();

        let header_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();

        let spinner = adw::Spinner::new();
        let group_icon = gtk::Image::from_icon_name("system-search-symbolic");
        group_icon.add_css_class("capsule-icon");
        let header_label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption"])
            .build();
        let chevron = gtk::Image::from_icon_name("pan-end-symbolic");

        header_row.append(&spinner);
        header_row.append(&group_icon);
        header_row.append(&header_label);
        header_row.append(&chevron);

        let toggle_btn = gtk::Button::builder()
            .child(&header_row)
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .css_classes(["flat", "quiet-disclosure-btn", "explore-capsule"])
            .build();

        let rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .css_classes(["explore-group-items"])
            .build();

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(130)
            .reveal_child(false)
            .child(&rows_box)
            .build();

        let rev_clone = revealer.clone();
        let chev_clone = chevron.clone();
        toggle_btn.connect_clicked(move |_| {
            let next = !rev_clone.reveals_child();
            rev_clone.set_reveal_child(next);
            chev_clone.set_icon_name(Some(if next {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
        });

        container.append(&toggle_btn);
        container.append(&revealer);

        let group = Rc::new(RefCell::new(Self {
            spinner,
            group_icon,
            header_label,
            rows_box,
            items: Vec::new(),
            on_preview,
            session_cwd,
        }));

        group.borrow_mut().push_item(first, replaying);
        (container, group)
    }

    pub(super) fn push_item(&mut self, info: &ToolCallInfo, replaying: bool) -> usize {
        let status = info.status.clone().unwrap_or_else(|| {
            if replaying {
                ToolCallStatus::Completed
            } else {
                ToolCallStatus::InProgress
            }
        });
        let is_web = is_web_tool(info);
        let running = !replaying
            && !matches!(status, ToolCallStatus::Completed | ToolCallStatus::Failed);

        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["explore-row"])
            .build();

        let row_spinner = adw::Spinner::new();
        row_spinner.set_visible(running);

        let row_icon_name = if is_web {
            "web-browser-symbolic"
        } else {
            tool_kind_icon(info.kind.as_ref(), &info.title)
        };
        let row_icon = gtk::Image::from_icon_name(row_icon_name);
        row_icon.add_css_class("capsule-icon");
        row_icon.set_visible(!running);

        let label_text = format_explore_item_line(&info.title, info.kind.as_ref(), is_web);
        let row_label = gtk::Label::builder()
            .label(&label_text)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();

        row.append(&row_spinner);
        row.append(&row_icon);
        row.append(&row_label);

        // If this read/search step targets a concrete local file, allow opening it in Preview Pane
        let maybe_file = extract_tool_file_path(info, self.session_cwd.as_deref());
        if let (Some(file_path), Some(preview_cb)) = (maybe_file, self.on_preview.clone()) {
            let preview_btn = gtk::Button::builder()
                .icon_name("view-reveal-symbolic")
                .tooltip_text(format!("Открыть {} в панели", folder_display_name(&file_path)))
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            preview_btn.connect_clicked(move |_| {
                preview_cb(PreviewItem {
                    id: format!("file:{}", file_path.display()),
                    title: folder_display_name(&file_path),
                    subtitle: Some(compact_path(&file_path)),
                    icon_name: "text-x-generic-symbolic",
                    badge: file_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase()),
                    kind: PreviewObjectKind::File {
                        path: file_path.clone(),
                    },
                });
            });
            row.append(&preview_btn);
        }

        self.rows_box.append(&row);

        let idx = self.items.len();
        self.items.push(ExploreGroupItem {
            title: info.title.clone(),
            kind: info.kind.clone(),
            is_web,
            status,
            row_label,
            row_spinner,
            row_icon,
        });
        self.refresh_summary();
        idx
    }

    pub(super) fn update_item(
        &mut self,
        idx: usize,
        update: &ToolCallUpdateInfo,
        replaying: bool,
    ) {
        if let Some(item) = self.items.get_mut(idx) {
            if let Some(title) = &update.title {
                item.title = title.clone();
                item.row_label.set_label(&format_explore_item_line(
                    &item.title,
                    item.kind.as_ref(),
                    item.is_web,
                ));
            }
            if let Some(status) = &update.status {
                item.status = status.clone();
                let running = !replaying
                    && !matches!(
                        item.status,
                        ToolCallStatus::Completed | ToolCallStatus::Failed
                    );
                item.row_spinner.set_visible(running);
                item.row_icon.set_visible(!running);
            }
        }
        self.refresh_summary();
    }

    pub(super) fn finalize_spinners(&mut self) {
        for item in &mut self.items {
            if !matches!(item.status, ToolCallStatus::Completed | ToolCallStatus::Failed) {
                item.status = ToolCallStatus::Completed;
            }
            item.row_spinner.set_visible(false);
            item.row_icon.set_visible(true);
        }
        self.refresh_summary();
    }

    fn refresh_summary(&self) {
        let any_running = self
            .items
            .iter()
            .any(|i| !matches!(i.status, ToolCallStatus::Completed | ToolCallStatus::Failed));
        self.spinner.set_visible(any_running);

        let any_web = self.items.iter().any(|i| i.is_web);
        let all_read = !self.items.is_empty()
            && self
                .items
                .iter()
                .all(|i| matches!(i.kind, Some(ToolKind::Read)));

        let icon_name = if any_web {
            "web-browser-symbolic"
        } else if all_read {
            "document-open-symbolic"
        } else {
            "system-search-symbolic"
        };
        self.group_icon.set_icon_name(Some(icon_name));
        self.group_icon.set_visible(!any_running);

        let n = self.items.len();
        let text = if n == 1 {
            let only = &self.items[0];
            if only.is_web {
                if any_running {
                    format!("Ищет в сети: {}", truncate_chars(&only.title, 54))
                } else {
                    format!("Поиск в сети · {}", truncate_chars(&only.title, 54))
                }
            } else {
                truncate_chars(&only.title, 62)
            }
        } else if any_web {
            if any_running {
                format!("Ищет в сети ({n} шагов)…")
            } else {
                format!("Поиск в сети · {n} шагов")
            }
        } else if any_running {
            format!("Исследует {n} шагов…")
        } else {
            format!("Исследовано {n} шагов")
        };
        self.header_label.set_label(&text);
    }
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

fn format_explore_item_line(title: &str, kind: Option<&ToolKind>, is_web: bool) -> String {
    let prefix = if is_web {
        "Веб"
    } else {
        match kind {
            Some(ToolKind::Read) => "Чтение",
            Some(ToolKind::Search) => "Поиск",
            Some(ToolKind::Fetch) => "Запрос",
            _ => "Шаг",
        }
    };
    if title.to_lowercase().starts_with(&prefix.to_lowercase()) {
        title.to_string()
    } else {
        format!("{prefix} · {title}")
    }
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
        widget.apply_content(&info.content);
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
            self.apply_content(content);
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

    fn apply_content(&self, items: &[ToolCallContent]) {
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
                ToolCallContent::Content { content } => {
                    if let Some(t) = content.as_text() {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            if !collected_output.is_empty() {
                                collected_output.push('\n');
                            }
                            collected_output.push_str(trimmed);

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
                            rendered_any = true;
                        }
                    }
                }
                ToolCallContent::Terminal { terminal_id } => {
                    let lbl = gtk::Label::builder()
                        .label(format!("Терминал: {terminal_id}"))
                        .halign(gtk::Align::Start)
                        .css_classes(["dim-label", "caption", "monospace"])
                        .build();
                    self.body_box.append(&lbl);
                    rendered_any = true;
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

pub(super) fn is_groupable_explore_tool(info: &ToolCallInfo) -> bool {
    let has_rich_content = info
        .content
        .iter()
        .any(|c| matches!(c, ToolCallContent::Diff { .. } | ToolCallContent::Terminal { .. }));
    if has_rich_content {
        return false;
    }
    matches!(
        info.kind,
        Some(ToolKind::Read | ToolKind::Search | ToolKind::Fetch)
    ) || is_web_tool(info)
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
