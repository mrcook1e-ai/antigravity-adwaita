use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use agy_acp::{
    AuthMethod, ContentBlock, PermissionOptionKind, PermissionRequest, PlanEntry, PlanEntryStatus,
    SessionUpdate, StopReason, TokenUsage, ToolCallContent, ToolCallInfo, ToolCallStatus,
    ToolCallUpdateInfo, ToolKind,
};
use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use similar::{ChangeTag, TextDiff};

use crate::state::{
    ComposerAttachment, PreviewItem, PreviewObjectKind, SubagentItem, SubagentStatus, TodoItem,
    TodoStatus, compact_path, folder_display_name, format_tokens, truncate_chars,
};
use crate::ui::markdown::{MarkdownCallbacks, MarkdownView, take_smooth_prefix};

const SMOOTH_STREAM_FRAME_MS: u64 = 16;
const THOUGHT_TICK_INTERVAL_MS: u64 = 200;
const MAX_INLINE_DIFF_LINES: usize = 14;
const MAX_INLINE_OUTPUT_CHARS: usize = 600;

/// Sleek collapsible thinking capsule with lightbulb icon (`emoji-objects-symbolic`) and live timer.
struct ThoughtBlockWidget {
    container: gtk::Box,
    header_label: gtk::Label,
    spinner: adw::Spinner,
    thought_icon: gtk::Image,
    disclosure_icon: gtk::Image,
    revealer: gtk::Revealer,
    body_label: gtk::Label,
    started_at: Instant,
    finished: Rc<Cell<bool>>,
    raw_text: String,
    pending_text: String,
}

impl ThoughtBlockWidget {
    fn new() -> Self {
        Self::build_inner(false)
    }

    fn new_replayed() -> Self {
        Self::build_inner(true)
    }

    fn build_inner(replayed: bool) -> Self {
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
        spinner.set_visible(!replayed);

        let thought_icon = gtk::Image::from_icon_name("emoji-objects-symbolic");
        thought_icon.add_css_class("capsule-icon");
        thought_icon.set_visible(replayed);

        let header_label = gtk::Label::builder()
            .label(if replayed {
                "Размышления"
            } else {
                "Размышляет… 0.0с"
            })
            .halign(gtk::Align::Start)
            .css_classes(["caption"])
            .build();
        let disclosure_icon = gtk::Image::from_icon_name("pan-end-symbolic");
        disclosure_icon.set_visible(replayed);

        header_row.append(&spinner);
        header_row.append(&thought_icon);
        header_row.append(&header_label);
        header_row.append(&disclosure_icon);

        let toggle_btn = gtk::Button::builder()
            .child(&header_row)
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .css_classes(["flat", "quiet-disclosure-btn", "thought-capsule"])
            .build();

        let body_label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .css_classes(["thought-body"])
            .build();

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(false)
            .child(&body_label)
            .build();

        let rev_clone = revealer.clone();
        let icon_clone = disclosure_icon.clone();
        toggle_btn.connect_clicked(move |_| {
            let next = !rev_clone.reveals_child();
            rev_clone.set_reveal_child(next);
            icon_clone.set_icon_name(Some(if next {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
        });

        container.append(&toggle_btn);
        container.append(&revealer);

        let started_at = Instant::now();
        let finished = Rc::new(Cell::new(replayed));

        if !replayed {
            let finished_ref = Rc::clone(&finished);
            let label_weak = header_label.downgrade();
            glib::timeout_add_local(Duration::from_millis(THOUGHT_TICK_INTERVAL_MS), move || {
                if finished_ref.get() {
                    return glib::ControlFlow::Break;
                }
                let Some(lbl) = label_weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let secs = started_at.elapsed().as_secs_f32();
                lbl.set_label(&format!("Размышляет… {secs:.1}с"));
                glib::ControlFlow::Continue
            });
        }

        Self {
            container,
            header_label,
            spinner,
            thought_icon,
            disclosure_icon,
            revealer,
            body_label,
            started_at,
            finished,
            raw_text: String::new(),
            pending_text: String::new(),
        }
    }

    fn push_chunk(&mut self, chunk: &str) {
        self.pending_text.push_str(chunk);
    }

    fn step_smooth(&mut self) -> bool {
        let piece = take_smooth_prefix(&mut self.pending_text);
        if !piece.is_empty() {
            self.raw_text.push_str(&piece);
            self.body_label.set_text(&self.raw_text);
        }
        !self.pending_text.is_empty()
    }

    fn flush(&mut self) {
        if !self.pending_text.is_empty() {
            self.raw_text.push_str(&self.pending_text);
            self.pending_text.clear();
            self.body_label.set_text(&self.raw_text);
        }
    }

    fn finish(&mut self) {
        if self.finished.get() {
            return;
        }
        self.flush();
        self.finished.set(true);
        self.spinner.set_visible(false);
        self.thought_icon.set_visible(true);
        self.disclosure_icon.set_visible(true);
        self.disclosure_icon.set_icon_name(Some("pan-end-symbolic"));
        self.revealer.set_reveal_child(false);
        let secs = self.started_at.elapsed().as_secs_f32();
        self.header_label.set_label(&format!("Думал {secs:.1}с"));
    }
}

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

struct ExploreGroupWidget {
    spinner: adw::Spinner,
    group_icon: gtk::Image,
    header_label: gtk::Label,
    rows_box: gtk::Box,
    items: Vec<ExploreGroupItem>,
    on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    session_cwd: Option<PathBuf>,
}

impl ExploreGroupWidget {
    fn new(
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

    fn push_item(&mut self, info: &ToolCallInfo, replaying: bool) -> usize {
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

    fn update_item(&mut self, idx: usize, update: &ToolCallUpdateInfo, replaying: bool) {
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

    fn finalize_spinners(&mut self) {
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

fn is_web_tool(info: &ToolCallInfo) -> bool {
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
    if let Some(raw) = &info.raw_input {
        if raw.get("url").is_some()
            || raw.get("domain").is_some()
            || raw.get("query").is_some() && matches!(info.kind, Some(ToolKind::Search) | None)
        {
            if let Some(q) = raw.get("url").and_then(|v| v.as_str()) {
                if q.starts_with("http://") || q.starts_with("https://") {
                    return true;
                }
            }
            if raw.get("domain").is_some() {
                return true;
            }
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
struct StandaloneToolCard {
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
    fn new(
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

        if let Some(sub) = tool_subtitle(info.kind.as_ref(), info.raw_input.as_ref(), &info.locations)
        {
            if sub != nice_title {
                subtitle_label.set_label(&sub);
                subtitle_label.set_visible(true);
            }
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
        if let Some(file_path) = extract_tool_file_path(info, session_cwd) {
            if file_path.is_file() {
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
        }

        widget.apply_status(info.status.as_ref(), replaying);
        widget.apply_content(&info.content);
        (card, widget)
    }

    fn update(&self, update: &ToolCallUpdateInfo, replaying: bool) {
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

    fn finalize_spinner(&self) {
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

                    if was_truncated {
                        if let Some(open_cb) = self.on_open_preview.clone() {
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

fn build_inline_diff_widget(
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

fn format_diff_badge(added: usize, removed: usize) -> Option<String> {
    match (added > 0, removed > 0) {
        (true, true) => Some(format!("+{added} -{removed}")),
        (true, false) => Some(format!("+{added}")),
        (false, true) => Some(format!("-{removed}")),
        (false, false) => None,
    }
}

/// Interactive right-edge vertical timeline rail drawing compact horizontal ticks for each user
/// turn in the conversation: highlights the currently visible turn, previews prompt text on hover,
/// and jumps smoothly on click.
#[derive(Clone)]
struct TimelineRail {
    area: gtk::DrawingArea,
    anchors: Rc<RefCell<Vec<(gtk::Widget, String)>>>,
    active_idx: Rc<Cell<usize>>,
}

impl TimelineRail {
    fn new(
        scrolled: &gtk::ScrolledWindow,
        messages_box: &gtk::Box,
        sticky_to_bottom: Rc<Cell<bool>>,
        programmatic_scroll: Rc<Cell<bool>>,
    ) -> Self {
        let anchors: Rc<RefCell<Vec<(gtk::Widget, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let active_idx = Rc::new(Cell::new(0usize));
        let hover_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));

        let area = gtk::DrawingArea::builder()
            .width_request(24)
            .height_request(40)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .margin_end(8)
            .visible(false)
            .css_classes(["chat-timeline-rail"])
            .build();

        // Draw crisp rounded horizontal ticks
        let anc_draw = Rc::clone(&anchors);
        let act_draw = Rc::clone(&active_idx);
        let hov_draw = Rc::clone(&hover_idx);
        area.set_draw_func(move |_da, cr, width, height| {
            let count = anc_draw.borrow().len();
            if count < 2 {
                return;
            }
            let is_dark = adw::StyleManager::default().is_dark();
            let (fg_r, fg_g, fg_b) = if is_dark {
                (0.95, 0.95, 0.97)
            } else {
                (0.14, 0.14, 0.16)
            };
            let (acc_r, acc_g, acc_b) = if is_dark {
                (0.47, 0.68, 0.93)
            } else {
                (0.21, 0.52, 0.89)
            };

            let pad_y = 8.0;
            let usable_h = (height as f64 - pad_y * 2.0).max(1.0);
            let step = if count > 1 {
                usable_h / (count - 1) as f64
            } else {
                0.0
            };

            let active = act_draw.get();
            let hovered = hov_draw.get();
            let right_edge = width as f64 - 4.0;

            for i in 0..count {
                let cy = pad_y + step * i as f64;
                let is_active = i == active;
                let is_hover = hovered == Some(i);

                let (bar_w, bar_h) = if is_active {
                    (15.0, 3.0)
                } else if is_hover {
                    (14.0, 2.5)
                } else {
                    (8.0, 2.0)
                };

                let x = right_edge - bar_w;
                let y = cy - bar_h / 2.0;

                if is_active {
                    cr.set_source_rgba(acc_r, acc_g, acc_b, 0.95);
                } else if is_hover {
                    cr.set_source_rgba(fg_r, fg_g, fg_b, 0.72);
                } else {
                    cr.set_source_rgba(fg_r, fg_g, fg_b, 0.28);
                }

                draw_pill(cr, x, y, bar_w, bar_h);
                let _ = cr.fill();
            }
        });

        // Hover tracking + dynamic tooltip with turn prompt snippet
        let motion = gtk::EventControllerMotion::new();
        let anc_m = Rc::clone(&anchors);
        let hov_m = Rc::clone(&hover_idx);
        let area_m = area.clone();
        motion.connect_motion(move |_ctrl, _x, y| {
            let list = anc_m.borrow();
            let idx = y_to_tick_index(y, area_m.height() as f64, list.len());
            if hov_m.get() != idx {
                hov_m.set(idx);
                if let Some(i) = idx {
                    if let Some((_, snippet)) = list.get(i) {
                        area_m.set_tooltip_text(Some(snippet));
                    }
                } else {
                    area_m.set_tooltip_text(None);
                }
                area_m.queue_draw();
            }
        });
        let hov_leave = Rc::clone(&hover_idx);
        let area_leave = area.clone();
        motion.connect_leave(move |_| {
            if hov_leave.get().is_some() {
                hov_leave.set(None);
                area_leave.set_tooltip_text(None);
                area_leave.queue_draw();
            }
        });
        area.add_controller(motion);

        // Click to jump directly to the corresponding user turn
        let click = gtk::GestureClick::new();
        let anc_c = Rc::clone(&anchors);
        let act_c = Rc::clone(&active_idx);
        let area_c = area.clone();
        let sc_c = scrolled.clone();
        let msg_c = messages_box.clone();
        let sticky_c = Rc::clone(&sticky_to_bottom);
        let prog_c = Rc::clone(&programmatic_scroll);
        click.connect_released(move |_g, _n, _x, y| {
            let list = anc_c.borrow();
            let Some(idx) = y_to_tick_index(y, area_c.height() as f64, list.len()) else {
                return;
            };
            let Some((widget, _)) = list.get(idx) else {
                return;
            };
            if let Some(bounds) = widget.compute_bounds(&msg_c) {
                let target_y = (bounds.y() as f64 - 16.0).max(0.0);
                let vadj = sc_c.vadjustment();
                let max_val = (vadj.upper() - vadj.page_size()).max(0.0);
                let clamped = target_y.min(max_val);
                sticky_c.set(clamped >= max_val - 20.0);
                prog_c.set(true);
                vadj.set_value(clamped);
                prog_c.set(false);
                act_c.set(idx);
                area_c.queue_draw();
            }
        });
        area.add_controller(click);

        Self {
            area,
            anchors,
            active_idx,
        }
    }

    fn push_turn(&self, widget: gtk::Widget, prompt_text: &str) {
        let collapsed: String = prompt_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = truncate_chars(&collapsed, 72);
        let mut list = self.anchors.borrow_mut();
        list.push((widget, snippet));
        let count = list.len();
        drop(list);

        self.active_idx.set(count.saturating_sub(1));
        self.area.set_visible(count >= 2);
        let desired_h = ((count as i32) * 12 + 16).clamp(32, 260);
        self.area.set_height_request(desired_h);
        self.area.queue_draw();
    }

    fn update_last_turn_label(&self, prompt_text: &str) {
        let collapsed: String = prompt_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = truncate_chars(&collapsed, 72);
        if let Some(last) = self.anchors.borrow_mut().last_mut() {
            last.1 = snippet;
        }
    }

    fn sync_active_from_scroll(&self, vadj: &gtk::Adjustment, messages_box: &gtk::Box) {
        let list = self.anchors.borrow();
        if list.len() < 2 {
            return;
        }
        let view_top = vadj.value() + 60.0;
        let mut best_idx = 0usize;
        for (i, (w, _)) in list.iter().enumerate() {
            if let Some(bounds) = w.compute_bounds(messages_box) {
                if (bounds.y() as f64) <= view_top {
                    best_idx = i;
                } else {
                    break;
                }
            }
        }
        if self.active_idx.get() != best_idx {
            self.active_idx.set(best_idx);
            self.area.queue_draw();
        }
    }
}

fn y_to_tick_index(y: f64, height: f64, count: usize) -> Option<usize> {
    if count < 2 {
        return None;
    }
    let pad_y = 8.0;
    let usable_h = (height - pad_y * 2.0).max(1.0);
    let frac = ((y - pad_y) / usable_h).clamp(0.0, 1.0);
    let idx = (frac * (count - 1) as f64).round() as usize;
    Some(idx.min(count - 1))
}

fn draw_pill(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let r = (h / 2.0).min(w / 2.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi / 2.0, pi / 2.0);
    cr.arc(x + r, y + r, r, pi / 2.0, 3.0 * pi / 2.0);
    cr.close_path();
}

/// Corner-pinned floating dock rendered over the top-right corner of [`ChatView`] for active
/// and recent spawned subagents / `swarm` workers (`invoke_subagent`, `swarm`, `Agent`, `Task`),
/// keeping the chat stream clean while making live background workers immediately visible.
#[derive(Clone)]
struct SubagentCornerDock {
    container: gtk::Box,
    spinner: adw::Spinner,
    status_icon: gtk::Image,
    title_label: gtk::Label,
    dismiss_btn: gtk::Button,
    chevron: gtk::Image,
    revealer: gtk::Revealer,
    rows_box: gtk::Box,
    user_collapsed: Rc<Cell<bool>>,
    dismissed: Rc<Cell<bool>>,
    on_open_subagent: Rc<dyn Fn(String, String)>,
    on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
}

impl SubagentCornerDock {
    fn new(
        on_open_subagent: Rc<dyn Fn(String, String)>,
        on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    ) -> Self {
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .margin_top(10)
            .margin_end(26)
            .overflow(gtk::Overflow::Hidden)
            .visible(false)
            .css_classes(["subagent-corner-dock"])
            .build();

        let header_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["subagent-dock-header"])
            .build();

        let toggle_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();

        let spinner = adw::Spinner::new();
        spinner.set_visible(false);

        let status_icon = gtk::Image::from_icon_name("system-users-symbolic");
        status_icon.add_css_class("capsule-icon");

        let title_label = gtk::Label::builder()
            .label("Субагенты")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();

        let chevron = gtk::Image::from_icon_name("pan-down-symbolic");
        chevron.add_css_class("dim-label");

        toggle_inner.append(&spinner);
        toggle_inner.append(&status_icon);
        toggle_inner.append(&title_label);
        toggle_inner.append(&chevron);

        let toggle_btn = gtk::Button::builder()
            .child(&toggle_inner)
            .hexpand(true)
            .focus_on_click(false)
            .tooltip_text("Показать или скрыть список субагентов")
            .css_classes(["flat", "subagent-dock-toggle"])
            .build();

        let dismiss_btn = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .focus_on_click(false)
            .visible(false)
            .tooltip_text("Скрыть плашку завершённых субагентов")
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        header_bar.append(&toggle_btn);
        header_bar.append(&dismiss_btn);

        let rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .margin_top(4)
            .margin_bottom(8)
            .margin_start(8)
            .margin_end(8)
            .width_request(276)
            .build();

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(248)
            .child(&rows_box)
            .build();

        let body_wrap = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["subagent-dock-body"])
            .build();
        body_wrap.append(&scroller);

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(true)
            .child(&body_wrap)
            .build();

        let user_collapsed = Rc::new(Cell::new(false));
        let dismissed = Rc::new(Cell::new(false));

        {
            let rev = revealer.clone();
            let chev = chevron.clone();
            let uc = Rc::clone(&user_collapsed);
            toggle_btn.connect_clicked(move |_| {
                let next = !rev.reveals_child();
                rev.set_reveal_child(next);
                uc.set(!next);
                chev.set_icon_name(Some(if next {
                    "pan-down-symbolic"
                } else {
                    "pan-end-symbolic"
                }));
            });
        }

        {
            let cont = container.clone();
            let dis = Rc::clone(&dismissed);
            dismiss_btn.connect_clicked(move |_| {
                dis.set(true);
                cont.set_visible(false);
            });
        }

        container.append(&header_bar);
        container.append(&revealer);

        Self {
            container,
            spinner,
            status_icon,
            title_label,
            dismiss_btn,
            chevron,
            revealer,
            rows_box,
            user_collapsed,
            dismissed,
            on_open_subagent,
            on_preview,
        }
    }

    fn render(&self, items: &[SubagentItem], swarm_title: Option<&str>, replaying: bool) {
        while let Some(c) = self.rows_box.first_child() {
            self.rows_box.remove(&c);
        }

        if items.is_empty() {
            self.container.set_visible(false);
            return;
        }

        let active_count = if replaying {
            0
        } else {
            items.iter().filter(|s| s.status.is_active()).count()
        };
        if active_count > 0 {
            self.dismissed.set(false);
        }
        if self.dismissed.get() {
            self.container.set_visible(false);
            return;
        }

        let failed_count = items
            .iter()
            .filter(|s| matches!(s.status, SubagentStatus::Failed))
            .count();
        let any_swarm = items.iter().any(|s| s.is_swarm);
        let prefix = match swarm_title.filter(|t| !t.trim().is_empty()) {
            Some(t) => truncate_chars(t.trim(), 22),
            None if any_swarm => "Swarm".to_string(),
            None if items.len() == 1 => "Субагент".to_string(),
            None => "Субагенты".to_string(),
        };

        let summary = if active_count > 0 {
            if items.len() == 1 {
                format!("{prefix} · работает")
            } else {
                format!("{prefix} · {active_count}/{} работают", items.len())
            }
        } else if failed_count > 0 {
            format!("{prefix} · ошибок: {failed_count}")
        } else if items.len() == 1 {
            format!("{prefix} · готов")
        } else {
            format!("{prefix} · {} готовы", items.len())
        };
        self.title_label.set_label(&summary);

        self.spinner.set_visible(active_count > 0);
        self.status_icon.set_visible(active_count == 0);
        self.status_icon.remove_css_class("tool-status-ok");
        self.status_icon.remove_css_class("tool-status-fail");
        if active_count == 0 {
            if failed_count > 0 {
                self.status_icon.set_icon_name(Some("dialog-error-symbolic"));
                self.status_icon.add_css_class("tool-status-fail");
            } else {
                self.status_icon.set_icon_name(Some("system-users-symbolic"));
                self.status_icon.add_css_class("tool-status-ok");
            }
        }
        self.dismiss_btn.set_visible(active_count == 0);

        if active_count > 0 && !self.user_collapsed.get() {
            self.revealer.set_reveal_child(true);
            self.chevron.set_icon_name(Some("pan-down-symbolic"));
        } else if active_count == 0 && !self.user_collapsed.get() {
            self.revealer.set_reveal_child(false);
            self.chevron.set_icon_name(Some("pan-end-symbolic"));
        }

        for sa in items {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(7)
                .valign(gtk::Align::Center)
                .css_classes(["subagent-corner-row"])
                .build();

            let eff_status = if replaying && sa.status.is_active() {
                SubagentStatus::Completed
            } else {
                sa.status
            };

            match eff_status {
                SubagentStatus::Running => {
                    let sp = adw::Spinner::new();
                    row.append(&sp);
                }
                SubagentStatus::Waiting => {
                    let ic = gtk::Image::from_icon_name("media-playback-pause-symbolic");
                    ic.add_css_class("warning");
                    row.append(&ic);
                }
                SubagentStatus::Failed => {
                    let ic = gtk::Image::from_icon_name("dialog-error-symbolic");
                    ic.add_css_class("tool-status-fail");
                    row.append(&ic);
                }
                SubagentStatus::Killed => {
                    let ic = gtk::Image::from_icon_name("process-stop-symbolic");
                    ic.add_css_class("dim-label");
                    row.append(&ic);
                }
                SubagentStatus::Completed => {
                    let ic = gtk::Image::from_icon_name("emblem-ok-symbolic");
                    ic.add_css_class("tool-status-ok");
                    row.append(&ic);
                }
            }

            let text_col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();

            let top_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(5)
                .valign(gtk::Align::Center)
                .build();

            top_row.append(
                &gtk::Label::builder()
                    .label(truncate_chars(&sa.role, 26))
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "heading"])
                    .build(),
            );

            let badge = match (&sa.type_name, &sa.model) {
                (Some(k), Some(m)) if m != "inherit" => Some(format!("{k}·{m}")),
                (Some(k), _) => Some(k.clone()),
                (None, Some(m)) if m != "inherit" => Some(m.clone()),
                (None, _) if sa.is_swarm => Some("swarm".to_string()),
                _ => None,
            };
            if let Some(badge_txt) = badge {
                top_row.append(
                    &gtk::Label::builder()
                        .label(truncate_chars(&badge_txt, 18))
                        .css_classes(["caption", "subagent-type-pill"])
                        .build(),
                );
            }
            text_col.append(&top_row);

            let sub_text = match (&sa.output_preview, &sa.prompt_preview) {
                (Some(out), _) if !out.trim().is_empty() => truncate_chars(out.trim(), 56),
                (_, Some(pr)) if !pr.trim().is_empty() => truncate_chars(pr.trim(), 56),
                _ => match eff_status {
                    SubagentStatus::Running => "Работает в фоне…".to_string(),
                    SubagentStatus::Waiting => "Ожидает ответа…".to_string(),
                    SubagentStatus::Completed => "Готов".to_string(),
                    SubagentStatus::Failed => "Ошибка".to_string(),
                    SubagentStatus::Killed => "Остановлен".to_string(),
                },
            };
            text_col.append(
                &gtk::Label::builder()
                    .label(&sub_text)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );

            row.append(&text_col);

            if let Some(child_sid) = &sa.child_session_id {
                let open_btn = gtk::Button::builder()
                    .icon_name("go-next-symbolic")
                    .tooltip_text(format!("Открыть сессию ({child_sid})"))
                    .valign(gtk::Align::Center)
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "subagent-open-btn"])
                    .build();
                let cb = Rc::clone(&self.on_open_subagent);
                let sid_owned = child_sid.clone();
                let role_owned = sa.role.clone();
                open_btn.connect_clicked(move |_| cb(sid_owned.clone(), role_owned.clone()));
                row.append(&open_btn);
            } else if let Some(open_prev) = self.on_preview.clone() {
                if sa.prompt_preview.is_some() || sa.output_preview.is_some() {
                    let eye_btn = gtk::Button::builder()
                        .icon_name("view-reveal-symbolic")
                        .tooltip_text("Посмотреть задание и статус субагента")
                        .valign(gtk::Align::Center)
                        .focus_on_click(false)
                        .css_classes(["flat", "circular", "capsule-mini-btn"])
                        .build();
                    let sa_clone = sa.clone();
                    eye_btn.connect_clicked(move |_| {
                        let mut md = format!("### {}\n\n", sa_clone.role);
                        if let Some(t) = &sa_clone.type_name {
                            md.push_str(&format!("- **Тип:** `{t}`\n"));
                        }
                        if let Some(m) = &sa_clone.model {
                            md.push_str(&format!("- **Модель:** `{m}`\n"));
                        }
                        if let Some(p) = &sa_clone.prompt_preview {
                            md.push_str(&format!("\n#### Задание\n\n{p}\n"));
                        }
                        if let Some(o) = &sa_clone.output_preview {
                            md.push_str(&format!("\n#### Статус / Вывод\n\n{o}\n"));
                        }
                        open_prev(PreviewItem {
                            id: format!("subagent:{}", sa_clone.tool_call_id),
                            title: sa_clone.role.clone(),
                            subtitle: Some(if sa_clone.is_swarm {
                                "Swarm-воркер".into()
                            } else {
                                "Субагент".into()
                            }),
                            icon_name: "system-users-symbolic",
                            badge: sa_clone.type_name.clone(),
                            kind: PreviewObjectKind::MarkdownText { markdown: md },
                        });
                    });
                    row.append(&eye_btn);
                }
            }

            self.rows_box.append(&row);
        }

        self.container.set_visible(true);
    }
}

#[derive(Clone)]
enum SubagentToolRole {
    Spawn {
        spawned_ids: Vec<String>,
        is_swarm: bool,
    },
    SwarmStatus,
    SwarmKill,
    SwarmModel,
    SwarmTitle,
}

enum ToolHandle {
    Grouped {
        group: Rc<RefCell<ExploreGroupWidget>>,
        index: usize,
    },
    Standalone(StandaloneToolCard),
    SubagentControl(SubagentToolRole),
    TodoCheckpoint,
}

struct UserReplayBlock {
    label: gtk::Label,
    text: String,
}

struct ChatState {
    active_user_replay: Option<UserReplayBlock>,
    active_thought: Option<ThoughtBlockWidget>,
    active_assistant: Option<MarkdownView>,
    active_explore_group: Option<Rc<RefCell<ExploreGroupWidget>>>,
    thought_containers: Vec<gtk::Box>,
    last_turn_markdown: String,
    tool_handles: HashMap<String, ToolHandle>,
    subagents: Vec<SubagentItem>,
    swarm_title: Option<String>,
    preview_items: Vec<PreviewItem>,
    plan_box: Option<gtk::Box>,
    loading_row: Option<gtk::Box>,
    replaying: bool,
    pacer_running: bool,
    pending_finish: Option<(StopReason, Option<TokenUsage>)>,
}

/// Clean Antigravity App-style chat timeline:
/// - Full-width elevated user prompt cards
/// - Thinking capsules with lightbulb icon & web/code exploration capsules with smart icons
/// - Auto-collapsed 1-line Diff & Command capsules with inline expand + full Preview Pane button
/// - Corner-pinned floating Subagent & Swarm Dock (`gtk::Overlay`)
/// - Native streaming GFM Markdown + `sourceview5` code blocks
/// - Right-edge interactive Timeline Rail + smooth top/bottom fade scrims + sticky auto-scroll
#[derive(Clone)]
pub struct ChatView {
    root: gtk::Overlay,
    clamp: adw::Clamp,
    scrolled: gtk::ScrolledWindow,
    messages_box: gtk::Box,
    scroll_down_btn: gtk::Button,
    subagent_dock: SubagentCornerDock,
    timeline: TimelineRail,
    sticky_to_bottom: Rc<Cell<bool>>,
    programmatic_scroll: Rc<Cell<bool>>,
    smooth_streaming: Rc<Cell<bool>>,
    show_thinking: Rc<Cell<bool>>,
    md_callbacks: MarkdownCallbacks,
    session_id: String,
    on_objects_changed: Rc<dyn Fn()>,
    on_todos_changed: Rc<dyn Fn(Vec<TodoItem>)>,
    on_subagents_changed: Rc<dyn Fn(Vec<SubagentItem>)>,
    state: Rc<RefCell<ChatState>>,
}

impl ChatView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: String,
        md_callbacks: MarkdownCallbacks,
        max_width: i32,
        smooth_streaming: bool,
        show_thinking: bool,
        on_objects_changed: Rc<dyn Fn()>,
        on_todos_changed: Rc<dyn Fn(Vec<TodoItem>)>,
        on_subagents_changed: Rc<dyn Fn(Vec<SubagentItem>)>,
        on_open_subagent: Rc<dyn Fn(String, String)>,
    ) -> Self {
        let messages_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(20)
            .margin_bottom(42)
            .margin_start(18)
            .margin_end(26)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(max_width)
            .tightening_threshold(580)
            .child(&messages_box)
            .build();

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&clamp)
            .build();

        // Soft top & bottom fade scrims so scrolling messages dissolve smoothly instead of hard-clipping
        let top_fade = gtk::Box::builder()
            .height_request(22)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .can_target(false)
            .css_classes(["chat-fade-top"])
            .build();

        let bottom_fade = gtk::Box::builder()
            .height_request(44)
            .hexpand(true)
            .valign(gtk::Align::End)
            .can_target(false)
            .css_classes(["chat-fade-bottom"])
            .build();

        let scroll_down_btn = gtk::Button::builder()
            .icon_name("go-down-symbolic")
            .tooltip_text("Прокрутить вниз")
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(10)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["circular", "scroll-bottom-btn"])
            .build();

        let sticky_to_bottom = Rc::new(Cell::new(true));
        let programmatic_scroll = Rc::new(Cell::new(false));
        let timeline = TimelineRail::new(
            &scrolled,
            &messages_box,
            Rc::clone(&sticky_to_bottom),
            Rc::clone(&programmatic_scroll),
        );

        let subagent_dock =
            SubagentCornerDock::new(on_open_subagent, md_callbacks.on_preview.clone());

        let root = gtk::Overlay::new();
        root.set_child(Some(&scrolled));
        root.add_overlay(&top_fade);
        root.add_overlay(&bottom_fade);
        root.add_overlay(&timeline.area);
        root.add_overlay(&scroll_down_btn);
        root.add_overlay(&subagent_dock.container);

        let view = Self {
            root,
            clamp,
            scrolled,
            messages_box,
            scroll_down_btn,
            subagent_dock,
            timeline,
            sticky_to_bottom,
            programmatic_scroll,
            smooth_streaming: Rc::new(Cell::new(smooth_streaming)),
            show_thinking: Rc::new(Cell::new(show_thinking)),
            md_callbacks,
            session_id,
            on_objects_changed,
            on_todos_changed,
            on_subagents_changed,
            state: Rc::new(RefCell::new(ChatState {
                active_user_replay: None,
                active_thought: None,
                active_assistant: None,
                active_explore_group: None,
                thought_containers: Vec::new(),
                last_turn_markdown: String::new(),
                tool_handles: HashMap::new(),
                subagents: Vec::new(),
                swarm_title: None,
                preview_items: Vec::new(),
                plan_box: None,
                loading_row: None,
                replaying: false,
                pacer_running: false,
                pending_finish: None,
            })),
        };
        view.wire_scroll();
        view
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.root
    }

    pub fn preview_items(&self) -> Vec<PreviewItem> {
        self.state.borrow().preview_items.clone()
    }

    pub fn register_preview_item(&self, item: PreviewItem) {
        {
            let mut st = self.state.borrow_mut();
            if let Some(existing) = st.preview_items.iter_mut().find(|it| it.id == item.id) {
                *existing = item;
            } else {
                st.preview_items.insert(0, item);
            }
        }
        (self.on_objects_changed)();
    }

    pub fn apply_ui_prefs(&self, max_width: i32, smooth_streaming: bool, show_thinking: bool) {
        self.clamp.set_maximum_size(max_width);
        self.smooth_streaming.set(smooth_streaming);
        self.show_thinking.set(show_thinking);
        let st = self.state.borrow();
        for box_widget in &st.thought_containers {
            box_widget.set_visible(show_thinking);
        }
        if !smooth_streaming {
            drop(st);
            self.flush_now();
        }
    }

    /// Enables or disables non-animated history replay mode (used while `session/load` streams past messages).
    pub fn set_replaying(&self, replaying: bool) {
        if replaying {
            let mut st = self.state.borrow_mut();
            st.replaying = true;
            if st.loading_row.is_none() {
                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .halign(gtk::Align::Center)
                    .margin_top(16)
                    .build();
                row.append(&adw::Spinner::new());
                row.append(
                    &gtk::Label::builder()
                        .label("Загрузка истории чата…")
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
                self.messages_box.append(&row);
                st.loading_row = Some(row);
            }
        } else {
            let loading_row = {
                let mut st = self.state.borrow_mut();
                st.replaying = false;
                st.active_user_replay = None;
                st.loading_row.take()
            };
            if let Some(row) = loading_row {
                self.messages_box.remove(&row);
            }
            self.finalize_active_turn_blocks();
            self.state.borrow_mut().last_turn_markdown.clear();
            self.sticky_to_bottom.set(true);
            self.scroll_to_bottom();
        }
    }

    pub fn append_user_message_with_attachments(
        &self,
        text: &str,
        attachments: &[ComposerAttachment],
    ) {
        self.complete_pending_finish_immediately();
        self.finalize_active_turn_blocks();
        self.state.borrow_mut().last_turn_markdown.clear();

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .halign(gtk::Align::Fill)
            .css_classes(["user-prompt-card"])
            .build();

        if !attachments.is_empty() {
            let strip = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .build();
            for att in attachments {
                let chip = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk::Align::Center)
                    .css_classes(["composer-attach-chip"])
                    .build();

                if let ComposerAttachment::Image {
                    bytes,
                    name,
                    source_path,
                    ..
                } = att
                {
                    let gbytes = glib::Bytes::from(bytes);
                    if let Ok(tex) = gdk::Texture::from_bytes(&gbytes) {
                        let pic = gtk::Picture::for_paintable(&tex);
                        pic.set_size_request(44, 44);
                        pic.set_can_shrink(true);
                        pic.set_content_fit(gtk::ContentFit::Cover);
                        pic.add_css_class("composer-thumb");
                        chip.append(&pic);
                    }
                    chip.append(
                        &gtk::Label::builder()
                            .label(truncate_chars(name, 26))
                            .css_classes(["caption"])
                            .build(),
                    );
                    if let Some(p) = source_path {
                        let p_item = PreviewItem {
                            id: format!("img:{}", p.display()),
                            title: name.clone(),
                            subtitle: Some(compact_path(p)),
                            icon_name: "insert-image-symbolic",
                            badge: Some("img".into()),
                            kind: PreviewObjectKind::Image { path: p.clone() },
                        };
                        self.register_preview_item(p_item);
                    }
                } else {
                    chip.append(&gtk::Image::from_icon_name(att.icon_name()));
                    chip.append(
                        &gtk::Label::builder()
                            .label(truncate_chars(&att.chip_label(), 32))
                            .css_classes(["caption"])
                            .build(),
                    );
                    if let ComposerAttachment::File { path, .. }
                    | ComposerAttachment::Skill { path, .. } = att
                    {
                        if let Some(open_cb) = self.md_callbacks.on_preview.clone() {
                            let item = PreviewItem {
                                id: format!("file:{}", path.display()),
                                title: folder_display_name(path),
                                subtitle: Some(compact_path(path)),
                                icon_name: "text-x-generic-symbolic",
                                badge: path
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .map(|s| s.to_ascii_lowercase()),
                                kind: PreviewObjectKind::File { path: path.clone() },
                            };
                            let btn = gtk::Button::builder()
                                .child(&chip)
                                .focus_on_click(false)
                                .css_classes(["flat"])
                                .build();
                            btn.connect_clicked(move |_| open_cb(item.clone()));
                            strip.append(&btn);
                            continue;
                        }
                    }
                }
                strip.append(&chip);
            }
            let sc = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .child(&strip)
                .build();
            card.append(&sc);
        }

        if !text.trim().is_empty() {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Start)
                .build();
            let label = gtk::Label::builder()
                .label(text)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .build();
            let copy_btn = gtk::Button::builder()
                .icon_name("edit-copy-symbolic")
                .tooltip_text("Скопировать сообщение")
                .valign(gtk::Align::Start)
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let txt_owned = text.to_string();
            let toast_cb = Rc::clone(&self.md_callbacks.on_toast);
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&txt_owned);
                }
                toast_cb("Сообщение скопировано");
            });
            row.append(&label);
            row.append(&copy_btn);
            card.append(&row);
        }

        let turn_snippet = if text.trim().is_empty() {
            attachments
                .first()
                .map(ComposerAttachment::chip_label)
                .unwrap_or_else(|| "Вложение".to_string())
        } else {
            text.to_string()
        };

        self.messages_box.append(&card);
        self.timeline.push_turn(card.upcast(), &turn_snippet);
        self.sticky_to_bottom.set(true);
        self.scroll_to_bottom();
    }

    /// Appends the result of a local `!cmd` shell execution directly into the chat stream,
    /// with an «Добавить в контекст» button and full Preview Pane registration.
    pub fn append_local_shell_output<F>(&self, command: &str, output: &str, failed: bool, on_attach: F)
    where
        F: Fn(ComposerAttachment) + 'static,
    {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["step-capsule"])
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(10)
            .margin_end(8)
            .build();

        let ic = gtk::Image::from_icon_name(if failed {
            "dialog-error-symbolic"
        } else {
            "utilities-terminal-symbolic"
        });
        ic.add_css_class(if failed {
            "tool-status-fail"
        } else {
            "tool-status-ok"
        });

        let title = gtk::Label::builder()
            .label(format!("$ {command}"))
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["capsule-title", "monospace"])
            .build();

        let attach_btn = gtk::Button::builder()
            .label("В контекст")
            .tooltip_text("Прикрепить вывод команды к следующему сообщению агенту")
            .focus_on_click(false)
            .css_classes(["flat", "caption"])
            .build();
        let cmd_owned = command.to_string();
        let out_owned = output.to_string();
        attach_btn.connect_clicked(move |_| {
            on_attach(ComposerAttachment::ShellOutput {
                command: cmd_owned.clone(),
                output: out_owned.clone(),
            });
        });

        let lines = output.lines().count();
        let preview_item = PreviewItem {
            id: format!("shell:{}:{}", command, output.len()),
            title: format!("$ {}", truncate_chars(command, 42)),
            subtitle: Some(format!("{lines} строк вывода")),
            icon_name: "utilities-terminal-symbolic",
            badge: Some(format!("{lines}L")),
            kind: PreviewObjectKind::CommandOutput {
                command: command.to_string(),
                output: output.to_string(),
                failed,
            },
        };
        self.register_preview_item(preview_item.clone());

        header.append(&ic);
        header.append(&title);
        header.append(&attach_btn);

        if let Some(open_cb) = self.md_callbacks.on_preview.clone() {
            let eye = gtk::Button::builder()
                .icon_name("view-reveal-symbolic")
                .tooltip_text("Открыть полный вывод в панели предпросмотра")
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            eye.connect_clicked(move |_| open_cb(preview_item.clone()));
            header.append(&eye);
        }

        let body = gtk::Label::builder()
            .label(truncate_chars(output, 1200))
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .margin_start(10)
            .margin_end(10)
            .margin_bottom(10)
            .css_classes(["permission-preview"])
            .build();

        card.append(&header);
        card.append(&body);
        self.messages_box.append(&card);
        self.sticky_to_bottom.set(true);
        self.scroll_to_bottom();
    }

    pub fn handle_session_update(&self, update: SessionUpdate) {
        let replaying = self.state.borrow().replaying;
        match update {
            SessionUpdate::AgentThoughtChunk { content } => {
                if let Some(chunk) = content_to_display_text(&content) {
                    let mut st = self.state.borrow_mut();
                    st.active_user_replay = None;
                    st.active_explore_group = None;
                    if let Some(mut assistant) = st.active_assistant.take() {
                        assistant.finish();
                        append_md(&mut st.last_turn_markdown, assistant.raw_markdown());
                    }
                    if st.active_thought.is_none() {
                        let thought = if replaying {
                            ThoughtBlockWidget::new_replayed()
                        } else {
                            ThoughtBlockWidget::new()
                        };
                        thought.container.set_visible(self.show_thinking.get());
                        self.messages_box.append(&thought.container);
                        st.thought_containers.push(thought.container.clone());
                        st.active_thought = Some(thought);
                    }
                    let instant = replaying || !self.smooth_streaming.get();
                    if let Some(thought) = st.active_thought.as_mut() {
                        thought.push_chunk(&chunk);
                        if instant {
                            thought.flush();
                        }
                    }
                    drop(st);
                    if !instant {
                        self.ensure_pacer_running();
                    }
                }
            }
            SessionUpdate::AgentMessageChunk { content } => {
                if let Some(chunk) = content_to_display_text(&content) {
                    let mut st = self.state.borrow_mut();
                    st.active_user_replay = None;
                    st.active_explore_group = None;
                    if let Some(thought) = st.active_thought.as_mut() {
                        thought.finish();
                    }
                    if st.active_assistant.is_none() {
                        let assistant = MarkdownView::new(self.md_callbacks.clone());
                        self.messages_box.append(assistant.widget());
                        st.active_assistant = Some(assistant);
                    }
                    let instant = replaying || !self.smooth_streaming.get();
                    if let Some(assistant) = st.active_assistant.as_mut() {
                        assistant.push_chunk(&chunk);
                        if instant {
                            assistant.flush();
                        }
                    }
                    drop(st);
                    if !instant {
                        self.ensure_pacer_running();
                    }
                }
            }
            SessionUpdate::ToolCall(info) => {
                // 1. Intercept agent Todo / `update_steps` / `TodoWrite` tool calls into live Todo state
                if let Some(todos) = extract_todos_from_tool_call(&info.title, info.raw_input.as_ref()) {
                    {
                        let mut st = self.state.borrow_mut();
                        st.active_user_replay = None;
                        st.active_explore_group = None;
                        st.tool_handles
                            .insert(info.tool_call_id, ToolHandle::TodoCheckpoint);
                    }
                    self.render_todos(&todos);
                    (self.on_todos_changed)(todos);
                    return;
                }

                // 2. Intercept spawned subagents & swarm control calls (`invoke_subagent`, `swarm`, `Agent`, `Task`)
                // Instead of dropping large cards into the chat stream, pin them to `SubagentCornerDock`!
                if let Some(sub_action) =
                    parse_subagent_tool_call(&info, &self.session_id, replaying)
                {
                    let (updated_list, swarm_title, tool_role) = {
                        let mut st_guard = self.state.borrow_mut();
                        let st = &mut *st_guard;
                        st.active_user_replay = None;
                        st.active_explore_group = None;
                        let role = apply_subagent_action(
                            &mut st.subagents,
                            &mut st.swarm_title,
                            sub_action,
                            &info,
                            replaying,
                        );
                        st.tool_handles.insert(
                            info.tool_call_id.clone(),
                            ToolHandle::SubagentControl(role.clone()),
                        );
                        (st.subagents.clone(), st.swarm_title.clone(), role)
                    };
                    let _ = tool_role;
                    self.subagent_dock
                        .render(&updated_list, swarm_title.as_deref(), replaying);
                    (self.on_subagents_changed)(updated_list);
                    return;
                }

                // 2b. Also correlate `send_message` calls to known subagents/workers
                if let Some((recipient, msg_preview)) =
                    extract_subagent_message(&info.title, info.raw_input.as_ref())
                {
                    let updated = {
                        let mut st = self.state.borrow_mut();
                        let mut changed = false;
                        for sa in &mut st.subagents {
                            if sa.child_session_id.as_deref() == Some(recipient.as_str())
                                || sa.roster_name.as_deref() == Some(recipient.as_str())
                            {
                                sa.output_preview = Some(format!("→ {msg_preview}"));
                                if !matches!(sa.status, SubagentStatus::Killed) && !replaying {
                                    sa.status = SubagentStatus::Running;
                                }
                                changed = true;
                            }
                        }
                        if changed {
                            Some((st.subagents.clone(), st.swarm_title.clone()))
                        } else {
                            None
                        }
                    };
                    if let Some((list, title)) = updated {
                        self.subagent_dock
                            .render(&list, title.as_deref(), replaying);
                        (self.on_subagents_changed)(list);
                    }
                }

                let is_explore = is_groupable_explore_tool(&info);
                let mut st = self.state.borrow_mut();
                st.active_user_replay = None;
                if let Some(thought) = st.active_thought.as_mut() {
                    thought.finish();
                }
                if let Some(mut assistant) = st.active_assistant.take() {
                    assistant.finish();
                    append_md(&mut st.last_turn_markdown, assistant.raw_markdown());
                }

                if is_explore {
                    if let Some(existing_group) = st.active_explore_group.clone() {
                        let index = existing_group.borrow_mut().push_item(&info, replaying);
                        st.tool_handles.insert(
                            info.tool_call_id,
                            ToolHandle::Grouped {
                                group: existing_group,
                                index,
                            },
                        );
                    } else {
                        let (container, group) = ExploreGroupWidget::new(
                            &info,
                            replaying,
                            self.md_callbacks.on_preview.clone(),
                            self.md_callbacks.session_cwd.clone(),
                        );
                        self.messages_box.append(&container);
                        st.active_explore_group = Some(Rc::clone(&group));
                        st.tool_handles.insert(
                            info.tool_call_id,
                            ToolHandle::Grouped { group, index: 0 },
                        );
                    }
                } else {
                    st.active_explore_group = None;
                    let view_for_reg = self.clone();
                    let on_register: Rc<dyn Fn(PreviewItem)> =
                        Rc::new(move |item| view_for_reg.register_preview_item(item));
                    let on_open_preview = self.md_callbacks.on_preview.clone();
                    let session_cwd = self.md_callbacks.session_cwd.clone();
                    drop(st);

                    let (card_box, card_widget) = StandaloneToolCard::new(
                        &info,
                        replaying,
                        session_cwd.as_deref(),
                        on_register,
                        on_open_preview,
                    );
                    self.messages_box.append(&card_box);
                    self.state
                        .borrow_mut()
                        .tool_handles
                        .insert(info.tool_call_id, ToolHandle::Standalone(card_widget));
                }
            }
            SessionUpdate::ToolCallUpdate(update_info) => {
                enum Dispatch {
                    Grouped(Rc<RefCell<ExploreGroupWidget>>, usize),
                    Standalone,
                    Subagent(SubagentToolRole),
                    Todo,
                }
                let action = {
                    let st = self.state.borrow();
                    st.tool_handles.get(&update_info.tool_call_id).map(|h| match h {
                        ToolHandle::Grouped { group, index } => {
                            Dispatch::Grouped(Rc::clone(group), *index)
                        }
                        ToolHandle::Standalone(_) => Dispatch::Standalone,
                        ToolHandle::SubagentControl(role) => Dispatch::Subagent(role.clone()),
                        ToolHandle::TodoCheckpoint => Dispatch::Todo,
                    })
                };
                match action {
                    Some(Dispatch::Grouped(group, index)) => {
                        group.borrow_mut().update_item(index, &update_info, replaying);
                    }
                    Some(Dispatch::Standalone) => {
                        self.update_standalone_tool(&update_info, replaying);
                    }
                    Some(Dispatch::Subagent(role)) => {
                        let (updated_list, swarm_title) = {
                            let mut st_guard = self.state.borrow_mut();
                            let st = &mut *st_guard;
                            apply_subagent_update(
                                &mut st.subagents,
                                &mut st.swarm_title,
                                &role,
                                &update_info,
                                replaying,
                            );
                            (st.subagents.clone(), st.swarm_title.clone())
                        };
                        self.subagent_dock
                            .render(&updated_list, swarm_title.as_deref(), replaying);
                        (self.on_subagents_changed)(updated_list);
                    }
                    Some(Dispatch::Todo) => {
                        if let Some(todos) = extract_todos_from_tool_call(
                            update_info.title.as_deref().unwrap_or("update_steps"),
                            update_info.raw_input.as_ref(),
                        ) {
                            self.render_todos(&todos);
                            (self.on_todos_changed)(todos);
                        }
                    }
                    None => {}
                }
            }
            SessionUpdate::Plan { entries } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.active_user_replay = None;
                    st.active_explore_group = None;
                }
                let todos = extract_todos_from_plan(&entries);
                self.render_todos(&todos);
                (self.on_todos_changed)(todos);
            }
            SessionUpdate::UserMessageChunk { content } => {
                if let Some(text) = content_to_display_text(&content) {
                    let mut new_turn_widget: Option<(gtk::Widget, String)> = None;
                    let mut updated_turn_text: Option<String> = None;
                    {
                        let mut st = self.state.borrow_mut();
                        st.active_explore_group = None;
                        if let Some(mut thought) = st.active_thought.take() {
                            thought.finish();
                        }
                        if let Some(mut assistant) = st.active_assistant.take() {
                            assistant.finish();
                        }
                        if let Some(user_blk) = st.active_user_replay.as_mut() {
                            user_blk.text.push_str(&text);
                            user_blk.label.set_text(&user_blk.text);
                            updated_turn_text = Some(user_blk.text.clone());
                        } else {
                            let card = gtk::Box::builder()
                                .orientation(gtk::Orientation::Vertical)
                                .halign(gtk::Align::Fill)
                                .css_classes(["user-prompt-card"])
                                .build();
                            let label = gtk::Label::builder()
                                .label(&text)
                                .halign(gtk::Align::Fill)
                                .xalign(0.0)
                                .wrap(true)
                                .wrap_mode(gtk::pango::WrapMode::WordChar)
                                .selectable(true)
                                .build();
                            card.append(&label);
                            self.messages_box.append(&card);
                            new_turn_widget = Some((card.upcast(), text.clone()));
                            st.active_user_replay = Some(UserReplayBlock { label, text });
                        }
                    }
                    if let Some((w, txt)) = new_turn_widget {
                        self.timeline.push_turn(w, &txt);
                    } else if let Some(txt) = updated_turn_text {
                        self.timeline.update_last_turn_label(&txt);
                    }
                }
            }
            SessionUpdate::AvailableCommandsUpdate { .. }
            | SessionUpdate::CurrentModeUpdate { .. }
            | SessionUpdate::ConfigOptionUpdate { .. }
            | SessionUpdate::SessionInfoUpdate { .. }
            | SessionUpdate::UsageUpdate { .. }
            | SessionUpdate::Unknown { .. } => {}
        }
    }

    fn update_standalone_tool(&self, update_info: &ToolCallUpdateInfo, replaying: bool) {
        // Temporarily take the handle out so `apply_content` can safely call `register_preview_item`
        // without causing a re-entrant `RefCell` borrow on `self.state`.
        let handle = self
            .state
            .borrow_mut()
            .tool_handles
            .remove(&update_info.tool_call_id);
        if let Some(ToolHandle::Standalone(card)) = handle {
            card.update(update_info, replaying);
            self.state
                .borrow_mut()
                .tool_handles
                .insert(update_info.tool_call_id.clone(), ToolHandle::Standalone(card));
        }
    }

    pub fn append_permission_request<F>(&self, req: PermissionRequest, on_resolved: F)
    where
        F: Fn() + 'static,
    {
        self.flush_now();

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["permission-card"])
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();

        let warn_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
        warn_icon.add_css_class("warning");

        let title_text = req
            .params
            .tool_call
            .title
            .clone()
            .unwrap_or_else(|| "Требуется подтверждение действия".to_string());
        let title_lbl = gtk::Label::builder()
            .label(&title_text)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .wrap(true)
            .css_classes(["heading"])
            .build();

        header.append(&warn_icon);
        header.append(&title_lbl);
        card.append(&header);

        if let Some(preview) = permission_preview_text(&req) {
            let preview_lbl = gtk::Label::builder()
                .label(&preview)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .css_classes(["permission-preview"])
                .build();
            card.append(&preview_lbl);
        }

        let btn_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk::Align::End)
            .build();

        let status_lbl = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .css_classes(["dim-label", "caption"])
            .visible(false)
            .build();

        let req_slot = Rc::new(RefCell::new(Some(req)));
        let on_resolved = Rc::new(on_resolved);

        let options = req_slot
            .borrow()
            .as_ref()
            .map(|r| r.params.options.clone())
            .unwrap_or_default();

        for opt in options {
            let btn = gtk::Button::builder()
                .label(&opt.name)
                .focus_on_click(false)
                .build();
            match opt.kind {
                PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways => {
                    btn.add_css_class("suggested-action");
                }
                PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways => {
                    btn.add_css_class("destructive-action");
                }
                PermissionOptionKind::Other(_) => {}
            }

            let req_ref = Rc::clone(&req_slot);
            let on_res_ref = Rc::clone(&on_resolved);
            let btn_box_clone = btn_box.clone();
            let status_clone = status_lbl.clone();
            let opt_id = opt.option_id.clone();
            let opt_name = opt.name.clone();

            btn.connect_clicked(move |_| {
                if let Some(pending) = req_ref.borrow_mut().take() {
                    let _ = pending.select_option(opt_id.clone());
                    btn_box_clone.set_visible(false);
                    status_clone.set_label(&format!("Выбрано: {opt_name}"));
                    status_clone.set_visible(true);
                    on_res_ref();
                }
            });

            btn_box.append(&btn);
        }

        card.append(&btn_box);
        card.append(&status_lbl);
        self.messages_box.append(&card);
        self.scroll_to_bottom();
    }

    pub fn finish_turn(&self, stop_reason: &StopReason, usage: Option<&TokenUsage>) {
        let has_buffered = {
            let st = self.state.borrow();
            st.active_assistant
                .as_ref()
                .is_some_and(MarkdownView::has_pending)
        };

        if has_buffered && !matches!(stop_reason, StopReason::Cancelled) {
            self.state.borrow_mut().pending_finish = Some((stop_reason.clone(), usage.cloned()));
            self.ensure_pacer_running();
            return;
        }

        self.render_turn_finished(stop_reason, usage);
    }

    fn complete_pending_finish_immediately(&self) {
        let pending = self.state.borrow_mut().pending_finish.take();
        if let Some((reason, usage)) = pending {
            self.render_turn_finished(&reason, usage.as_ref());
        }
    }

    fn render_turn_finished(&self, stop_reason: &StopReason, usage: Option<&TokenUsage>) {
        self.finalize_active_turn_blocks();
        if matches!(stop_reason, StopReason::Cancelled) {
            let lbl = gtk::Label::builder()
                .label("Генерация остановлена")
                .halign(gtk::Align::Start)
                .css_classes(["dim-label", "caption"])
                .build();
            self.messages_box.append(&lbl);
        }

        let turn_md = std::mem::take(&mut self.state.borrow_mut().last_turn_markdown);
        let usage_text = usage.and_then(format_turn_usage_line);

        if !turn_md.is_empty() || usage_text.is_some() {
            let meta_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .css_classes(["turn-meta-row"])
                .build();

            if !turn_md.is_empty() {
                let copy_btn = gtk::Button::builder()
                    .icon_name("edit-copy-symbolic")
                    .tooltip_text("Скопировать ответ (Markdown)")
                    .focus_on_click(false)
                    .css_classes(["flat", "turn-copy-btn"])
                    .build();
                let toast_cb = Rc::clone(&self.md_callbacks.on_toast);
                copy_btn.connect_clicked(move |_| {
                    if let Some(display) = gdk::Display::default() {
                        display.clipboard().set_text(&turn_md);
                    }
                    toast_cb("Ответ скопирован (Markdown)");
                });
                meta_row.append(&copy_btn);
            }

            if let Some((summary, tooltip)) = usage_text {
                let lbl = gtk::Label::builder()
                    .label(&summary)
                    .tooltip_text(&tooltip)
                    .halign(gtk::Align::Start)
                    .css_classes(["dim-label", "caption"])
                    .build();
                meta_row.append(&lbl);
            }

            self.messages_box.append(&meta_row);
        }
    }

    pub fn append_error(&self, message: &str) {
        self.append_auth_error(message, &[], |_| {});
    }

    pub fn append_auth_error<F>(&self, message: &str, auth_methods: &[AuthMethod], on_auth: F)
    where
        F: Fn(String) + 'static,
    {
        self.complete_pending_finish_immediately();
        self.finalize_active_turn_blocks();
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["error-card"])
            .build();
        let top = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ic = gtk::Image::from_icon_name("dialog-error-symbolic");
        ic.add_css_class("error");
        let lbl = gtk::Label::builder()
            .label(message)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .selectable(true)
            .build();
        top.append(&ic);
        top.append(&lbl);
        card.append(&top);

        if !auth_methods.is_empty() {
            let btn_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .halign(gtk::Align::End)
                .build();
            let cb = Rc::new(on_auth);
            for m in auth_methods {
                let btn = gtk::Button::builder()
                    .label(&m.name)
                    .focus_on_click(false)
                    .css_classes(["suggested-action"])
                    .build();
                let cb_ref = Rc::clone(&cb);
                let mid = m.id.clone();
                btn.connect_clicked(move |_| cb_ref(mid.clone()));
                btn_row.append(&btn);
            }
            card.append(&btn_row);
        }

        self.messages_box.append(&card);
        self.scroll_to_bottom();
    }

    pub fn mark_disconnected(&self) {
        self.complete_pending_finish_immediately();
        self.finalize_active_turn_blocks();
        self.mark_active_subagents_stopped();
    }

    fn render_todos(&self, items: &[TodoItem]) {
        if items.is_empty() {
            return;
        }
        let mut st = self.state.borrow_mut();
        let plan_box = match &st.plan_box {
            Some(existing) => existing.clone(),
            None => {
                let b = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(4)
                    .css_classes(["step-card"])
                    .build();
                self.messages_box.append(&b);
                st.plan_box = Some(b.clone());
                b
            }
        };
        drop(st);

        while let Some(c) = plan_box.first_child() {
            plan_box.remove(&c);
        }

        let done = items.iter().filter(|i| i.status == TodoStatus::Done).count();
        let heading = gtk::Label::builder()
            .label(format!("План и задачи ({done}/{})", items.len()))
            .halign(gtk::Align::Start)
            .css_classes(["heading", "caption"])
            .build();
        plan_box.append(&heading);

        for entry in items {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .build();
            let marker = match entry.status {
                TodoStatus::Done => "✓",
                TodoStatus::InProgress => "▸",
                TodoStatus::Failed => "✕",
                TodoStatus::Skipped => "–",
                TodoStatus::Pending => "○",
            };
            let m_lbl = gtk::Label::new(Some(marker));
            let c_lbl = gtk::Label::builder()
                .label(&entry.title)
                .halign(gtk::Align::Start)
                .wrap(true)
                .css_classes(["caption"])
                .build();
            match entry.status {
                TodoStatus::Done => {
                    m_lbl.add_css_class("tool-status-ok");
                    c_lbl.add_css_class("dim-label");
                }
                TodoStatus::Failed => {
                    m_lbl.add_css_class("tool-status-fail");
                }
                TodoStatus::InProgress => {
                    m_lbl.add_css_class("todo-status-active");
                }
                TodoStatus::Skipped | TodoStatus::Pending => {
                    m_lbl.add_css_class("dim-label");
                }
            }
            row.append(&m_lbl);
            row.append(&c_lbl);
            plan_box.append(&row);
        }
    }

    fn finalize_active_turn_blocks(&self) {
        self.flush_now();
        let mut st = self.state.borrow_mut();
        st.active_user_replay = None;
        st.active_explore_group = None;
        if let Some(mut thought) = st.active_thought.take() {
            thought.finish();
        }
        if let Some(mut assistant) = st.active_assistant.take() {
            assistant.finish();
            append_md(&mut st.last_turn_markdown, assistant.raw_markdown());
        }
        let replaying = st.replaying;
        for handle in st.tool_handles.values() {
            match handle {
                ToolHandle::Standalone(card) => card.finalize_spinner(),
                ToolHandle::Grouped { group, .. } => group.borrow_mut().finalize_spinners(),
                // Only finalize background subagent spinners during history replay;
                // live background subagents / swarm workers keep running after the coordinator turn ends!
                ToolHandle::SubagentControl(_) | ToolHandle::TodoCheckpoint => {}
            }
        }
        if replaying {
            let mut changed = false;
            for sa in &mut st.subagents {
                if sa.status.is_active() {
                    sa.status = SubagentStatus::Completed;
                    changed = true;
                }
            }
            if changed {
                let list = st.subagents.clone();
                let title = st.swarm_title.clone();
                drop(st);
                self.subagent_dock.render(&list, title.as_deref(), true);
                (self.on_subagents_changed)(list);
            }
        }
    }

    /// Marks any still-active background subagents/swarm workers as stopped when the
    /// underlying ACP backend process disconnects or crashes.
    pub fn mark_active_subagents_stopped(&self) {
        let (list, title) = {
            let mut st = self.state.borrow_mut();
            let mut changed = false;
            for sa in &mut st.subagents {
                if sa.status.is_active() {
                    sa.status = SubagentStatus::Killed;
                    changed = true;
                }
            }
            if !changed {
                return;
            }
            (st.subagents.clone(), st.swarm_title.clone())
        };
        self.subagent_dock.render(&list, title.as_deref(), false);
        (self.on_subagents_changed)(list);
    }

    fn ensure_pacer_running(&self) {
        {
            let mut st = self.state.borrow_mut();
            if st.pacer_running {
                return;
            }
            st.pacer_running = true;
        }

        let this = self.clone();
        glib::timeout_add_local(Duration::from_millis(SMOOTH_STREAM_FRAME_MS), move || {
            let (more_work, pending_finish) = {
                let mut st = this.state.borrow_mut();
                let mut more = false;
                if let Some(thought) = st.active_thought.as_mut() {
                    more |= thought.step_smooth();
                }
                if let Some(assistant) = st.active_assistant.as_mut() {
                    more |= assistant.step_smooth();
                }
                if !more {
                    st.pacer_running = false;
                    (false, st.pending_finish.take())
                } else {
                    (true, None)
                }
            };

            if let Some((reason, usage)) = pending_finish {
                this.render_turn_finished(&reason, usage.as_ref());
            }

            if more_work {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    fn flush_now(&self) {
        let mut st = self.state.borrow_mut();
        if let Some(thought) = st.active_thought.as_mut() {
            thought.flush();
        }
        if let Some(assistant) = st.active_assistant.as_mut() {
            assistant.flush();
        }
    }

    fn wire_scroll(&self) {
        let vadj = self.scrolled.vadjustment();

        let sticky = Rc::clone(&self.sticky_to_bottom);
        let prog = Rc::clone(&self.programmatic_scroll);
        let btn = self.scroll_down_btn.clone();
        let timeline = self.timeline.clone();
        let msg_box = self.messages_box.clone();
        vadj.connect_value_changed(move |adj| {
            timeline.sync_active_from_scroll(adj, &msg_box);
            if prog.get() {
                return;
            }
            let overflow = adj.upper() - adj.page_size();
            if overflow <= 48.0 {
                sticky.set(true);
                btn.set_visible(false);
                return;
            }
            let dist = (overflow - adj.value()).max(0.0);
            if dist > 36.0 {
                sticky.set(false);
                btn.set_visible(true);
            } else if dist <= 16.0 {
                sticky.set(true);
                btn.set_visible(false);
            }
        });

        let sticky = Rc::clone(&self.sticky_to_bottom);
        let prog = Rc::clone(&self.programmatic_scroll);
        let btn = self.scroll_down_btn.clone();
        vadj.connect_upper_notify(move |adj| {
            let overflow = adj.upper() - adj.page_size();
            if overflow <= 48.0 {
                btn.set_visible(false);
            }
            if sticky.get() {
                let adj_clone = adj.clone();
                let prog_clone = Rc::clone(&prog);
                let sticky_clone = Rc::clone(&sticky);
                glib::idle_add_local_once(move || {
                    if !sticky_clone.get() {
                        return;
                    }
                    let target = (adj_clone.upper() - adj_clone.page_size()).max(0.0);
                    prog_clone.set(true);
                    adj_clone.set_value(target);
                    prog_clone.set(false);
                });
            }
        });

        let this = self.clone();
        self.scroll_down_btn.connect_clicked(move |_| {
            this.sticky_to_bottom.set(true);
            this.scroll_down_btn.set_visible(false);
            this.scroll_to_bottom();
        });
    }

    fn scroll_to_bottom(&self) {
        let vadj = self.scrolled.vadjustment();
        let prog = Rc::clone(&self.programmatic_scroll);
        glib::idle_add_local_once(move || {
            let target = (vadj.upper() - vadj.page_size()).max(0.0);
            prog.set(true);
            vadj.set_value(target);
            prog.set(false);
        });
    }
}

fn is_groupable_explore_tool(info: &ToolCallInfo) -> bool {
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

fn clean_file_title(raw: &str) -> String {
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

fn format_capsule_title(info: &ToolCallInfo) -> String {
    if let Some(loc) = info.locations.first() {
        let name = folder_display_name(Path::new(&loc.path));
        if !name.is_empty() {
            return name;
        }
    }
    clean_file_title(&info.title)
}

fn extract_command_text(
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

fn extract_tool_file_path(info: &ToolCallInfo, session_cwd: Option<&Path>) -> Option<PathBuf> {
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

fn tool_subtitle(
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

fn append_md(target: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if !target.is_empty() {
        target.push_str("\n\n");
    }
    target.push_str(piece);
}

fn format_turn_usage_line(u: &TokenUsage) -> Option<(String, String)> {
    let eff_in = u.effective_input_tokens();
    if eff_in == 0 && u.output_tokens == 0 && u.total_tokens == 0 {
        return None;
    }

    let mut parts = Vec::new();
    if let Some(hit) = u.cache_hit_percent() {
        parts.push(format!(
            "Кэш {hit:.0}% ({}/{})",
            format_tokens(u.cached_read_tokens),
            format_tokens(eff_in),
        ));
    } else if eff_in > 0 {
        parts.push(format!("Вход {}", format_tokens(eff_in)));
    }

    if u.output_tokens > 0 {
        parts.push(format!("Вывод {}", format_tokens(u.output_tokens)));
    }
    if u.thought_tokens > 0 {
        parts.push(format!("Мысли {}", format_tokens(u.thought_tokens)));
    }

    let tooltip = format!(
        "Попадание в кэш: {}\n  cachedReadTokens: {}\n  cachedWriteTokens: {}\n  inputTokens: {}\n  outputTokens: {}\n  thoughtTokens: {}\n  totalTokens: {}",
        u.cache_hit_percent()
            .map(|p| format!("{p:.1}%"))
            .unwrap_or_else(|| "n/a".into()),
        u.cached_read_tokens,
        u.cached_write_tokens,
        u.input_tokens,
        u.output_tokens,
        u.thought_tokens,
        u.total_tokens,
    );

    Some((parts.join(" · "), tooltip))
}

fn content_to_display_text(content: &ContentBlock) -> Option<String> {
    match content {
        ContentBlock::Text { text, .. } => Some(text.clone()),
        ContentBlock::ResourceLink { name, uri, .. } => Some(format!("[{name}]({uri})")),
        ContentBlock::Resource { resource } => resource.text.clone(),
        _ => None,
    }
}

fn permission_preview_text(req: &PermissionRequest) -> Option<String> {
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
            if let ToolCallContent::Content { content } = item {
                if let Some(t) = content.as_text() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

fn tool_kind_icon(kind: Option<&ToolKind>, title: &str) -> &'static str {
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

pub fn extract_todos_from_plan(entries: &[PlanEntry]) -> Vec<TodoItem> {
    entries
        .iter()
        .map(|e| TodoItem {
            title: e.content.clone(),
            status: match &e.status {
                PlanEntryStatus::Completed => TodoStatus::Done,
                PlanEntryStatus::InProgress => TodoStatus::InProgress,
                PlanEntryStatus::Pending => TodoStatus::Pending,
                PlanEntryStatus::Other(s) => TodoStatus::from_str_value(s),
            },
        })
        .collect()
}

pub fn extract_todos_from_tool_call(
    title: &str,
    raw_input: Option<&serde_json::Value>,
) -> Option<Vec<TodoItem>> {
    let lower = title.to_ascii_lowercase();
    let raw = raw_input?;
    let arr = raw
        .get("steps")
        .or_else(|| raw.get("todos"))
        .or_else(|| raw.get("entries"))
        .and_then(|v| v.as_array())?;

    let title_matches = lower.contains("update_steps")
        || lower.contains("todo")
        || lower.contains("checklist")
        || lower.contains("plan");
    if !title_matches && raw.get("steps").is_none() && raw.get("todos").is_none() {
        return None;
    }

    let items: Vec<TodoItem> = arr
        .iter()
        .filter_map(|v| {
            let text = v
                .get("title")
                .or_else(|| v.get("content"))
                .or_else(|| v.get("task"))
                .and_then(|s| s.as_str())?
                .trim();
            if text.is_empty() {
                return None;
            }
            let status = v
                .get("status")
                .and_then(|s| s.as_str())
                .map(TodoStatus::from_str_value)
                .unwrap_or(TodoStatus::Pending);
            Some(TodoItem {
                title: text.to_string(),
                status,
            })
        })
        .collect();

    if items.is_empty() { None } else { Some(items) }
}

enum ParsedSubagentAction {
    Spawn {
        items: Vec<SubagentItem>,
        is_swarm: bool,
    },
    SwarmStatus,
    SwarmKill {
        names: Vec<String>,
    },
    SwarmModel {
        name: Option<String>,
        model: String,
    },
    SwarmTitle {
        title: String,
    },
}

fn is_swarm_tool(title: &str, raw_input: Option<&serde_json::Value>) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    if lower == "swarm" || lower.starts_with("swarm:") || lower.starts_with("swarm ") {
        return true;
    }
    if let Some(raw) = raw_input {
        let action = raw.get("action").and_then(|v| v.as_str());
        if matches!(
            action,
            Some("add" | "status" | "kill" | "model" | "title" | "models")
        ) && (raw.get("brief").is_some()
            || raw.get("name").is_some()
            || raw.get("tasks").is_some()
            || raw.get("title").is_some()
            || lower.contains("swarm"))
        {
            return true;
        }
    }
    false
}

pub fn is_subagent_tool_call(title: &str, raw_input: Option<&serde_json::Value>) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    if lower == "invoke_subagent"
        || lower.starts_with("invoke_subagent:")
        || lower.starts_with("invoke_subagent ")
        || lower == "spawn_agent"
        || lower.starts_with("spawn_agent:")
        || lower == "subagent"
        || lower.starts_with("subagent:")
        || lower == "agent"
        || lower == "task"
        || lower.starts_with("agent:")
        || lower.starts_with("task:")
        || is_swarm_tool(title, raw_input)
    {
        return true;
    }
    if let Some(raw) = raw_input {
        if raw.get("TypeName").is_some() && raw.get("Prompt").is_some() {
            return true;
        }
        if raw.get("subagent_type").is_some() {
            return true;
        }
    }
    false
}

fn json_str_field<'a>(obj: &'a serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn parse_subagent_tool_call(
    info: &ToolCallInfo,
    parent_session_id: &str,
    replaying: bool,
) -> Option<ParsedSubagentAction> {
    if matches!(
        info.kind,
        Some(
            ToolKind::Execute
                | ToolKind::Read
                | ToolKind::Edit
                | ToolKind::Delete
                | ToolKind::Move
                | ToolKind::Search
                | ToolKind::Fetch
        )
    ) {
        return None;
    }
    if !is_subagent_tool_call(&info.title, info.raw_input.as_ref()) {
        return None;
    }

    let raw = info.raw_input.as_ref();
    let obj = raw.and_then(|v| v.as_object());
    let swarm = is_swarm_tool(&info.title, raw);

    if swarm {
        let action = obj
            .and_then(|o| o.get("action").and_then(|v| v.as_str()))
            .unwrap_or("add");
        match action {
            "status" | "models" => return Some(ParsedSubagentAction::SwarmStatus),
            "kill" => {
                let mut names = Vec::new();
                if let Some(o) = obj {
                    if let Some(n) = json_str_field(o, &["name", "worker"]) {
                        names.push(n);
                    }
                    if let Some(arr) = o.get("names").and_then(|v| v.as_array()) {
                        for v in arr {
                            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                                names.push(s.to_string());
                            }
                        }
                    }
                }
                return Some(ParsedSubagentAction::SwarmKill { names });
            }
            "model" => {
                let model = obj
                    .and_then(|o| json_str_field(o, &["model", "Model"]))
                    .unwrap_or_default();
                let name = obj.and_then(|o| json_str_field(o, &["name", "worker"]));
                return Some(ParsedSubagentAction::SwarmModel { name, model });
            }
            "title" => {
                let title = obj
                    .and_then(|o| json_str_field(o, &["title", "Title"]))
                    .unwrap_or_default();
                return Some(ParsedSubagentAction::SwarmTitle { title });
            }
            _ => {}
        }
    }

    let type_name = obj.and_then(|o| json_str_field(o, &["TypeName", "type_name", "subagent_type"]));
    let base_name = obj
        .and_then(|o| json_str_field(o, &["name", "Role", "role", "description"]))
        .or_else(|| type_name.clone())
        .unwrap_or_else(|| truncate_chars(&info.title, 48));
    let model = obj.and_then(|o| json_str_field(o, &["Model", "model"]));
    let prompt_preview = obj.and_then(|o| json_str_field(o, &["Prompt", "prompt", "brief", "task"]));
    let child_session_id =
        extract_conversation_id(info.raw_output.as_ref(), &info.content, &info.extra);
    let output_preview = collect_tool_output_text(info.raw_output.as_ref(), &info.content);

    let status = resolve_spawn_status(
        info.status.as_ref(),
        info.raw_output.as_ref(),
        &info.content,
        swarm,
        replaying,
    );

    if swarm {
        let tasks: Vec<String> = obj
            .and_then(|o| o.get("tasks").and_then(|v| v.as_array()))
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        if !tasks.is_empty() {
            let items = tasks
                .into_iter()
                .enumerate()
                .map(|(idx, task)| {
                    let worker_name = format!("{base_name}-{}", idx + 1);
                    let combined_prompt = match &prompt_preview {
                        Some(b) if !b.is_empty() => format!("{task} — {b}"),
                        _ => task,
                    };
                    SubagentItem {
                        tool_call_id: format!("{}:{}", info.tool_call_id, idx + 1),
                        child_session_id: None,
                        parent_session_id: parent_session_id.to_string(),
                        role: worker_name.clone(),
                        roster_name: Some(worker_name),
                        type_name: type_name.clone(),
                        model: model.clone(),
                        prompt_preview: Some(combined_prompt),
                        output_preview: output_preview.clone(),
                        is_swarm: true,
                        status,
                    }
                })
                .collect();
            return Some(ParsedSubagentAction::Spawn {
                items,
                is_swarm: true,
            });
        }

        let n = obj
            .and_then(|o| o.get("n").and_then(|v| v.as_u64()))
            .unwrap_or(1)
            .clamp(1, 32);
        if n > 1 {
            let items = (1..=n)
                .map(|idx| {
                    let worker_name = format!("{base_name}-{idx}");
                    SubagentItem {
                        tool_call_id: format!("{}:{idx}", info.tool_call_id),
                        child_session_id: None,
                        parent_session_id: parent_session_id.to_string(),
                        role: worker_name.clone(),
                        roster_name: Some(worker_name),
                        type_name: type_name.clone(),
                        model: model.clone(),
                        prompt_preview: prompt_preview.clone(),
                        output_preview: output_preview.clone(),
                        is_swarm: true,
                        status,
                    }
                })
                .collect();
            return Some(ParsedSubagentAction::Spawn {
                items,
                is_swarm: true,
            });
        }
    }

    let roster_name = if swarm {
        obj.and_then(|o| json_str_field(o, &["name", "worker"]))
            .or_else(|| Some(base_name.clone()))
    } else {
        obj.and_then(|o| json_str_field(o, &["name", "Role", "role"]))
    };

    Some(ParsedSubagentAction::Spawn {
        items: vec![SubagentItem {
            tool_call_id: info.tool_call_id.clone(),
            child_session_id,
            parent_session_id: parent_session_id.to_string(),
            role: base_name,
            roster_name,
            type_name,
            model,
            prompt_preview,
            output_preview,
            is_swarm: swarm,
            status,
        }],
        is_swarm: swarm,
    })
}

fn collect_tool_output_text(
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
) -> Option<String> {
    let mut parts = Vec::new();
    for item in content {
        if let ToolCallContent::Content { content } = item {
            if let Some(t) = content.as_text() {
                let tr = t.trim();
                if !tr.is_empty() {
                    parts.push(tr.to_string());
                }
            }
        }
    }
    if parts.is_empty() {
        if let Some(out) = raw_output {
            if let Some(s) = out.as_str() {
                let tr = s.trim();
                if !tr.is_empty() {
                    parts.push(tr.to_string());
                }
            } else if let Some(s) = out
                .get("message")
                .or_else(|| out.get("output"))
                .or_else(|| out.get("summary"))
                .and_then(|v| v.as_str())
            {
                let tr = s.trim();
                if !tr.is_empty() {
                    parts.push(tr.to_string());
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn is_background_launch_output(
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    is_swarm: bool,
) -> Option<SubagentStatus> {
    if let Some(out) = raw_output {
        if let Some(st_str) = out.get("status").and_then(|v| v.as_str()) {
            if let Some(parsed) = SubagentStatus::from_status_str(st_str) {
                return Some(parsed);
            }
        }
        if out.get("background").and_then(|v| v.as_bool()) == Some(true) {
            return Some(SubagentStatus::Running);
        }
    }

    let text = collect_tool_output_text(raw_output, content)?;
    let lower = text.to_ascii_lowercase();

    if lower.contains("killed") || lower.contains("terminated") {
        return Some(SubagentStatus::Killed);
    }
    if lower.contains("failed") || lower.contains("error:") {
        return Some(SubagentStatus::Failed);
    }
    if lower.contains("finished") || lower.contains("subagent completed") {
        return Some(SubagentStatus::Completed);
    }
    if lower.contains("waiting") || lower.contains("asleep") {
        return Some(SubagentStatus::Waiting);
    }
    if lower.contains("launched")
        || lower.contains("started in background")
        || lower.contains("running in background")
        || lower.contains("spawned")
        || lower.contains("added worker")
        || (lower.starts_with("started ") && !lower.contains("finished"))
    {
        return Some(SubagentStatus::Running);
    }

    if is_swarm {
        return Some(SubagentStatus::Running);
    }
    None
}

fn resolve_spawn_status(
    tool_status: Option<&ToolCallStatus>,
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    is_swarm: bool,
    replaying: bool,
) -> SubagentStatus {
    if replaying {
        return match tool_status {
            Some(ToolCallStatus::Failed) => SubagentStatus::Failed,
            _ => SubagentStatus::Completed,
        };
    }
    match tool_status {
        Some(ToolCallStatus::Failed) => SubagentStatus::Failed,
        Some(ToolCallStatus::Completed) => {
            if let Some(inferred) = is_background_launch_output(raw_output, content, is_swarm) {
                inferred
            } else if is_swarm {
                SubagentStatus::Running
            } else {
                SubagentStatus::Completed
            }
        }
        _ => SubagentStatus::Running,
    }
}

fn apply_subagent_action(
    subagents: &mut Vec<SubagentItem>,
    swarm_title: &mut Option<String>,
    action: ParsedSubagentAction,
    info: &ToolCallInfo,
    replaying: bool,
) -> SubagentToolRole {
    match action {
        ParsedSubagentAction::Spawn { items, is_swarm } => {
            let mut spawned_ids = Vec::with_capacity(items.len());
            for item in items {
                spawned_ids.push(item.tool_call_id.clone());
                if let Some(existing) = subagents
                    .iter_mut()
                    .find(|s| s.tool_call_id == item.tool_call_id)
                {
                    *existing = item;
                } else {
                    subagents.push(item);
                }
            }
            SubagentToolRole::Spawn {
                spawned_ids,
                is_swarm,
            }
        }
        ParsedSubagentAction::SwarmKill { names } => {
            for sa in subagents.iter_mut() {
                let matches = names.is_empty()
                    || sa
                        .roster_name
                        .as_ref()
                        .is_some_and(|r| names.iter().any(|n| n == r));
                if matches && sa.is_swarm {
                    sa.status = SubagentStatus::Killed;
                }
            }
            SubagentToolRole::SwarmKill
        }
        ParsedSubagentAction::SwarmModel { name, model } => {
            if !model.is_empty() {
                for sa in subagents.iter_mut() {
                    let matches = name
                        .as_ref()
                        .is_some_and(|n| sa.roster_name.as_deref() == Some(n.as_str()));
                    if matches || (name.is_none() && sa.is_swarm) {
                        sa.model = Some(model.clone());
                    }
                }
            }
            SubagentToolRole::SwarmModel
        }
        ParsedSubagentAction::SwarmTitle { title } => {
            if !title.is_empty() {
                *swarm_title = Some(title);
            }
            SubagentToolRole::SwarmTitle
        }
        ParsedSubagentAction::SwarmStatus => {
            apply_swarm_status_payload(
                subagents,
                swarm_title,
                info.raw_output.as_ref(),
                &info.content,
                replaying,
            );
            SubagentToolRole::SwarmStatus
        }
    }
}

fn apply_subagent_update(
    subagents: &mut Vec<SubagentItem>,
    swarm_title: &mut Option<String>,
    role: &SubagentToolRole,
    upd: &ToolCallUpdateInfo,
    replaying: bool,
) {
    match role {
        SubagentToolRole::Spawn {
            spawned_ids,
            is_swarm,
        } => {
            let content_slice = upd.content.as_deref().unwrap_or(&[]);
            let new_cid =
                extract_conversation_id(upd.raw_output.as_ref(), content_slice, &upd.extra);
            let new_out = collect_tool_output_text(upd.raw_output.as_ref(), content_slice);
            let resolved_status = upd.status.as_ref().map(|st| {
                resolve_spawn_status(
                    Some(st),
                    upd.raw_output.as_ref(),
                    content_slice,
                    *is_swarm,
                    replaying,
                )
            });

            for sa in subagents.iter_mut() {
                if !spawned_ids.iter().any(|id| id == &sa.tool_call_id) {
                    continue;
                }
                if let Some(st) = resolved_status {
                    sa.status = st;
                }
                if sa.child_session_id.is_none() {
                    if spawned_ids.len() == 1 {
                        sa.child_session_id = new_cid.clone();
                    } else if let (Some(roster), Some(text)) = (&sa.roster_name, &new_out) {
                        for line in text.lines() {
                            if line.contains(roster.as_str()) {
                                if let Some(cid) = find_conversation_id_in_text(line) {
                                    sa.child_session_id = Some(cid);
                                    break;
                                }
                            }
                        }
                    }
                }
                if let Some(out) = &new_out {
                    sa.output_preview = Some(out.clone());
                }
            }
        }
        SubagentToolRole::SwarmStatus => {
            let content_slice = upd.content.as_deref().unwrap_or(&[]);
            apply_swarm_status_payload(
                subagents,
                swarm_title,
                upd.raw_output.as_ref(),
                content_slice,
                replaying,
            );
        }
        SubagentToolRole::SwarmKill
        | SubagentToolRole::SwarmModel
        | SubagentToolRole::SwarmTitle => {}
    }
}

fn apply_swarm_status_payload(
    subagents: &mut Vec<SubagentItem>,
    swarm_title: &mut Option<String>,
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    replaying: bool,
) {
    if let Some(out) = raw_output {
        if let Some(t) = out.get("title").and_then(|v| v.as_str()).map(str::trim) {
            if !t.is_empty() {
                *swarm_title = Some(t.to_string());
            }
        }
        if let Some(workers) = out
            .get("workers")
            .or_else(|| out.get("members"))
            .and_then(|v| v.as_array())
        {
            for w in workers {
                let Some(name) = w.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                if let Some(sa) = subagents
                    .iter_mut()
                    .find(|s| s.roster_name.as_deref() == Some(name) || s.role == name)
                {
                    if let Some(st_str) = w.get("status").or_else(|| w.get("state")).and_then(|v| v.as_str()) {
                        if let Some(mut st) = SubagentStatus::from_status_str(st_str) {
                            if replaying && st.is_active() {
                                st = SubagentStatus::Completed;
                            }
                            sa.status = st;
                        }
                    }
                    if let Some(cid) = w
                        .get("conversationId")
                        .or_else(|| w.get("conversation_id"))
                        .and_then(|v| v.as_str())
                    {
                        sa.child_session_id = Some(cid.to_string());
                    }
                }
            }
        }
    }

    if let Some(text) = collect_tool_output_text(raw_output, content) {
        for line in text.lines() {
            let lower = line.to_ascii_lowercase();
            for sa in subagents.iter_mut() {
                let key = sa.roster_name.as_deref().unwrap_or(sa.role.as_str());
                if key.is_empty() || !line.contains(key) {
                    continue;
                }
                if let Some(cid) = find_conversation_id_in_text(line) {
                    sa.child_session_id = Some(cid);
                }
                let next = if lower.contains("killed") {
                    Some(SubagentStatus::Killed)
                } else if lower.contains("failed") || lower.contains("error") {
                    Some(SubagentStatus::Failed)
                } else if lower.contains("working") || lower.contains("running") {
                    Some(SubagentStatus::Running)
                } else if lower.contains("waiting") || lower.contains("asleep") {
                    Some(SubagentStatus::Waiting)
                } else if lower.contains("stopped")
                    || lower.contains("completed")
                    || lower.contains("done")
                {
                    Some(SubagentStatus::Completed)
                } else {
                    None
                };
                if let Some(mut st) = next {
                    if replaying && st.is_active() {
                        st = SubagentStatus::Completed;
                    }
                    sa.status = st;
                }
            }
        }
    }
}

fn extract_subagent_message(
    title: &str,
    raw_input: Option<&serde_json::Value>,
) -> Option<(String, String)> {
    let lower = title.trim().to_ascii_lowercase();
    if !lower.contains("send_message") {
        return None;
    }
    let obj = raw_input?.as_object()?;
    let recipient = json_str_field(obj, &["Recipient", "recipient", "to"])?;
    let msg = json_str_field(obj, &["Message", "message", "body"])
        .unwrap_or_else(|| "сообщение".to_string());
    Some((recipient, truncate_chars(&msg, 48)))
}

pub fn extract_conversation_id(
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    extra: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    const PTRS: &[&str] = &[
        "/conversationId",
        "/conversation_id",
        "/sessionId",
        "/session_id",
        "/childSessionId",
        "/child_session_id",
        "/subagentConversationId",
        "/subagent_conversation_id",
        "/worker/conversationId",
        "/result/conversationId",
        "/_meta/conversationId",
        "/_meta/sessionId",
        "/_meta/antigravity/conversationId",
    ];

    if let Some(out) = raw_output {
        for ptr in PTRS {
            if let Some(s) = out.pointer(ptr).and_then(|v| v.as_str()) {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
        if let Some(s) = out.as_str() {
            if let Some(id) = find_conversation_id_in_text(s) {
                return Some(id);
            }
        }
    }

    let extra_val = serde_json::Value::Object(extra.clone());
    for ptr in PTRS {
        if let Some(s) = extra_val.pointer(ptr).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }

    for item in content {
        if let ToolCallContent::Content { content } = item {
            if let Some(t) = content.as_text() {
                if let Some(id) = find_conversation_id_in_text(t) {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn find_conversation_id_in_text(text: &str) -> Option<String> {
    if let Some(pos) = text.find("conversation://") {
        let rest = &text[pos + "conversation://".len()..];
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if id.len() >= 8 {
            return Some(id);
        }
    }
    // Look for a standard UUID (8-4-4-4-12 hex)
    let bytes = text.as_bytes();
    if bytes.len() >= 36 {
        for i in 0..=bytes.len() - 36 {
            let slice = &bytes[i..i + 36];
            if slice[8] == b'-'
                && slice[13] == b'-'
                && slice[18] == b'-'
                && slice[23] == b'-'
                && slice
                    .iter()
                    .enumerate()
                    .all(|(idx, b)| matches!(idx, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
            {
                return Some(String::from_utf8_lossy(slice).into_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use agy_acp::{ContentBlock, ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo};
    use serde_json::{Map, json};

    use super::{
        ParsedSubagentAction, apply_subagent_action, apply_subagent_update,
        extract_conversation_id, extract_todos_from_tool_call, is_subagent_tool_call,
        parse_subagent_tool_call,
    };
    use crate::state::{SubagentItem, SubagentStatus, TodoStatus};

    #[test]
    fn extracts_todos_from_update_steps_tool_call() {
        let raw = json!({
            "steps": [
                { "title": "Parse git repo", "status": "done" },
                { "title": "Build UI", "status": "in_progress" },
                { "title": "Run tests", "status": "pending" }
            ]
        });
        let todos = extract_todos_from_tool_call("update_steps", Some(&raw)).unwrap();
        assert_eq!(todos.len(), 3);
        assert_eq!(todos[0].status, TodoStatus::Done);
        assert_eq!(todos[1].status, TodoStatus::InProgress);
        assert_eq!(todos[2].status, TodoStatus::Pending);
    }

    #[test]
    fn detects_subagent_calls_and_extracts_conversation_id() {
        let raw_in = json!({
            "TypeName": "research",
            "Role": "Codebase Researcher",
            "Prompt": "Find all ACP handlers"
        });
        assert!(is_subagent_tool_call("invoke_subagent", Some(&raw_in)));
        assert!(is_subagent_tool_call("Agent", None));
        assert!(is_subagent_tool_call("Task", None));

        let raw_out = json!({
            "conversationId": "62710d0a-e432-4516-90af-e22c4f2a8939"
        });
        let id = extract_conversation_id(Some(&raw_out), &[], &Map::new());
        assert_eq!(
            id.as_deref(),
            Some("62710d0a-e432-4516-90af-e22c4f2a8939")
        );

        let text_out = json!("Started subagent [research](conversation://11111111-2222-3333-4444-555555555555)");
        let id2 = extract_conversation_id(Some(&text_out), &[], &Map::new());
        assert_eq!(
            id2.as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
    }

    #[test]
    fn keeps_background_subagent_and_swarm_workers_running_until_status_or_kill() {
        let mut subagents: Vec<SubagentItem> = Vec::new();
        let mut swarm_title: Option<String> = None;

        // 1. Swarm sharded `tasks` spawn -> creates worker-1 and worker-2, both Running
        let add_info = ToolCallInfo {
            tool_call_id: "tc-swarm-add".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Content {
                content: ContentBlock::text("Added workers worker-1, worker-2"),
            }],
            locations: Vec::new(),
            raw_input: Some(json!({
                "action": "add",
                "name": "worker",
                "brief": "Audit modules",
                "tasks": ["crates/agy-acp", "crates/agy-adwaita"]
            })),
            raw_output: None,
            extra: Map::new(),
        };
        let action = parse_subagent_tool_call(&add_info, "parent-1", false).unwrap();
        assert!(matches!(action, ParsedSubagentAction::Spawn { is_swarm: true, .. }));
        apply_subagent_action(&mut subagents, &mut swarm_title, action, &add_info, false);
        assert_eq!(subagents.len(), 2);
        assert_eq!(subagents[0].roster_name.as_deref(), Some("worker-1"));
        assert_eq!(subagents[1].roster_name.as_deref(), Some("worker-2"));
        assert_eq!(subagents[0].status, SubagentStatus::Running);
        assert_eq!(subagents[1].status, SubagentStatus::Running);

        // 2. Swarm status update transitions worker-1 to Waiting and worker-2 to Completed
        let status_info = ToolCallInfo {
            tool_call_id: "tc-swarm-status".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::InProgress),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "action": "status" })),
            raw_output: None,
            extra: Map::new(),
        };
        let status_action = parse_subagent_tool_call(&status_info, "parent-1", false).unwrap();
        let role = apply_subagent_action(&mut subagents, &mut swarm_title, status_action, &status_info, false);
        let status_upd = ToolCallUpdateInfo {
            tool_call_id: "tc-swarm-status".into(),
            title: None,
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Some(vec![ToolCallContent::Content {
                content: ContentBlock::text("- worker-1: waiting\n- worker-2: completed"),
            }]),
            locations: None,
            raw_input: None,
            raw_output: None,
            extra: Map::new(),
        };
        apply_subagent_update(&mut subagents, &mut swarm_title, &role, &status_upd, false);
        assert_eq!(subagents[0].status, SubagentStatus::Waiting);
        assert_eq!(subagents[1].status, SubagentStatus::Completed);

        // 3. Swarm kill transitions worker-1 to Killed
        let kill_info = ToolCallInfo {
            tool_call_id: "tc-swarm-kill".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "action": "kill", "name": "worker-1" })),
            raw_output: None,
            extra: Map::new(),
        };
        let kill_action = parse_subagent_tool_call(&kill_info, "parent-1", false).unwrap();
        apply_subagent_action(&mut subagents, &mut swarm_title, kill_action, &kill_info, false);
        assert_eq!(subagents[0].status, SubagentStatus::Killed);

        // 4. Background invoke_subagent ack keeps Running
        let bg_info = ToolCallInfo {
            tool_call_id: "tc-bg-sub".into(),
            title: "invoke_subagent".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Content {
                content: ContentBlock::text("Started in background: conversation://aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"),
            }],
            locations: Vec::new(),
            raw_input: Some(json!({
                "TypeName": "research",
                "Role": "Background Scout",
                "Prompt": "Scan repo"
            })),
            raw_output: None,
            extra: Map::new(),
        };
        let bg_action = parse_subagent_tool_call(&bg_info, "parent-1", false).unwrap();
        apply_subagent_action(&mut subagents, &mut swarm_title, bg_action, &bg_info, false);
        assert_eq!(subagents.len(), 3);
        assert_eq!(subagents[2].status, SubagentStatus::Running);
        assert_eq!(
            subagents[2].child_session_id.as_deref(),
            Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
    }

    #[test]
    fn ignores_shell_and_search_commands_mentioning_subagent_or_swarm() {
        let rg_exec = ToolCallInfo {
            tool_call_id: "tc-rg".into(),
            title: r#"rg -n "swarm|subagent|invoke_subagent" crates/"#.into(),
            kind: Some(agy_acp::ToolKind::Execute),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "command": r#"rg -n "swarm|subagent" crates/"# })),
            raw_output: None,
            extra: Map::new(),
        };
        assert!(parse_subagent_tool_call(&rg_exec, "parent-1", false).is_none());

        let rg_none_kind = ToolCallInfo {
            kind: None,
            ..rg_exec
        };
        assert!(parse_subagent_tool_call(&rg_none_kind, "parent-1", false).is_none());
    }
}
