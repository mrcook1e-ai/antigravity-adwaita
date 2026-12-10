//! Inline collapsible Task / Activity Card (`TaskActivityCard`) embedded directly in the chat feed.
//! Implemented by the `task-cards` track.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use agy_acp::{ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo, ToolKind};
use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use similar::{ChangeTag, TextDiff};

use crate::state::{
    PreviewItem, PreviewObjectKind, TodoItem, TodoStatus, compact_path, folder_display_name,
    truncate_chars,
};

use super::recap::{RecapData, RecapFileStat, format_elapsed_secs, plural_ru};
use super::tool_cards::{
    StandaloneToolCard, clean_file_title, extract_command_text, extract_tool_file_path,
    format_capsule_title, format_diff_badge, is_web_tool,
};

const TIMER_TICK_INTERVAL_MS: u64 = 200;

/// Coarse semantic category for an activity item inside [`TaskActivityModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActivityKind {
    Thought,
    Read,
    Search,
    Command,
    Edit,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionFileDiff {
    path: String,
    display_name: String,
    added: usize,
    removed: usize,
    preview: Option<PreviewItem>,
}

/// Single chronological action tracked inside [`TaskActivityModel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ActivityAction {
    pub id: String,
    pub kind: ActivityKind,
    pub title: String,
    pub running: bool,
    pub failed: bool,
    pub step_index: Option<usize>,
    diffs: Vec<ActionFileDiff>,
    fallback_edit: Option<ActionFileDiff>,
}

/// Per-step summary combining a [`TodoItem`] with actions attributed to that step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ActivityStepSummary {
    pub step_index: usize,
    pub title: String,
    pub status: TodoStatus,
    pub action_count: usize,
    pub failed_count: usize,
    pub active_action_label: Option<String>,
}

/// Deduplicated modified file entry with aggregated `+N -M` line counts and latest preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChangedFileEntry {
    pub path: String,
    pub display_name: String,
    pub added: usize,
    pub removed: usize,
    pub preview: Option<PreviewItem>,
}

/// Aggregate activity counters for a single turn / task card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ActivityStats {
    pub thoughts: usize,
    pub reads: usize,
    pub searches: usize,
    pub commands: usize,
    pub edits: usize,
    pub other: usize,
    pub failed: usize,
    pub total_added: usize,
    pub total_removed: usize,
}

impl ActivityStats {
    /// Total non-thought tool actions recorded in this card.
    pub(super) fn total_actions(&self) -> usize {
        self.reads + self.searches + self.commands + self.edits + self.other
    }

    /// Total items (tool actions + thought snippets) shown in the details log.
    pub(super) fn total_logged(&self) -> usize {
        self.thoughts + self.total_actions()
    }
}

/// Pure, GTK-free state & formatting model behind [`TaskActivityCard`].
#[derive(Debug, Clone)]
pub(super) struct TaskActivityModel {
    pub session_cwd: Option<PathBuf>,
    pub todos: Vec<TodoItem>,
    pub actions: Vec<ActivityAction>,
    pub changed_files: Vec<ChangedFileEntry>,
    pub stats: ActivityStats,
    pub thinking_active: bool,
    pub thinking_preview: Option<String>,
    pub finished: bool,
    pub replaying: bool,
}

impl TaskActivityModel {
    pub(super) fn new(replaying: bool, session_cwd: Option<PathBuf>) -> Self {
        Self {
            session_cwd,
            todos: Vec::new(),
            actions: Vec::new(),
            changed_files: Vec::new(),
            stats: ActivityStats::default(),
            thinking_active: false,
            thinking_preview: None,
            finished: replaying,
            replaying,
        }
    }

    pub(super) fn set_todos(&mut self, todos: &[TodoItem]) {
        self.todos = todos.to_vec();
    }

    pub(super) fn active_step_index(&self) -> Option<usize> {
        self.todos
            .iter()
            .position(|t| t.status == TodoStatus::InProgress)
    }

    pub(super) fn set_thinking_status(&mut self, active: bool, preview: Option<&str>) {
        self.thinking_active = active && !self.finished && !self.replaying;
        if let Some(p) = preview {
            let clean = first_nonempty_line(p);
            if !clean.is_empty() {
                self.thinking_preview = Some(clean);
            }
        } else if !active {
            self.thinking_preview = None;
        }
    }

    pub(super) fn record_thought(&mut self, id: String, summary: String) {
        let step_index = self.active_step_index();
        let clean = first_nonempty_line(&summary);
        let title = if clean.is_empty() {
            "Размышления".to_string()
        } else {
            truncate_chars(&clean, 64)
        };
        if let Some(existing) = self.actions.iter_mut().find(|a| a.id == id) {
            existing.title = title;
        } else {
            self.actions.push(ActivityAction {
                id,
                kind: ActivityKind::Thought,
                title,
                running: false,
                failed: false,
                step_index,
                diffs: Vec::new(),
                fallback_edit: None,
            });
        }
        self.recompute_aggregates();
    }

    pub(super) fn push_tool_call(&mut self, info: &ToolCallInfo, replaying: bool) {
        if !replaying {
            self.finished = false;
        }
        let kind = classify_tool_kind(info);
        let (running, failed) = resolve_status_flags(info.status.as_ref(), replaying);
        let title = format_action_label(info, kind);
        let diffs = extract_action_diffs(&info.tool_call_id, &info.content);
        let fallback_edit = if diffs.is_empty() && matches!(info.kind, Some(ToolKind::Edit)) {
            extract_tool_file_path(info, self.session_cwd.as_deref()).map(|p| {
                let path_str = p.to_string_lossy().into_owned();
                let display_name = folder_display_name(&p);
                let compact = compact_path(&p);
                ActionFileDiff {
                    path: path_str,
                    display_name: display_name.clone(),
                    added: 0,
                    removed: 0,
                    preview: Some(PreviewItem {
                        id: format!("tool:{}", info.tool_call_id),
                        title: display_name,
                        subtitle: Some(compact),
                        icon_name: "agy-edit-symbolic",
                        badge: None,
                        kind: PreviewObjectKind::File { path: p },
                    }),
                }
            })
        } else {
            None
        };

        let step_index = self.active_step_index();
        if let Some(existing) = self.actions.iter_mut().find(|a| a.id == info.tool_call_id) {
            existing.kind = kind;
            existing.title = title;
            existing.running = running;
            existing.failed = failed;
            if !diffs.is_empty() {
                existing.diffs = diffs;
                existing.fallback_edit = None;
            } else if fallback_edit.is_some() && existing.diffs.is_empty() {
                existing.fallback_edit = fallback_edit;
            }
        } else {
            self.actions.push(ActivityAction {
                id: info.tool_call_id.clone(),
                kind,
                title,
                running,
                failed,
                step_index,
                diffs,
                fallback_edit,
            });
        }

        self.recompute_aggregates();
    }

    pub(super) fn update_tool_call(&mut self, update: &ToolCallUpdateInfo, replaying: bool) -> bool {
        let Some(action) = self
            .actions
            .iter_mut()
            .find(|a| a.id == update.tool_call_id)
        else {
            return false;
        };

        if let Some(kind) = update.kind.as_ref() {
            action.kind = classify_tool_kind_parts(Some(kind), update.title.as_deref().unwrap_or(""));
        }

        if let Some(title) = &update.title {
            let trimmed = title.trim();
            if !trimmed.is_empty() {
                let cleaned = clean_file_title(trimmed);
                if action.kind != ActivityKind::Command || action.title.is_empty() {
                    action.title = cleaned;
                }
            }
        }

        if let Some(status) = &update.status {
            let (running, failed) = resolve_status_flags(Some(status), replaying);
            action.running = running;
            action.failed = failed;
        }

        if let Some(content) = &update.content {
            let new_diffs = extract_action_diffs(&update.tool_call_id, content);
            if !new_diffs.is_empty() {
                action.diffs = new_diffs;
                action.fallback_edit = None;
                if matches!(action.kind, ActivityKind::Other) {
                    action.kind = ActivityKind::Edit;
                }
            }
        }

        self.recompute_aggregates();
        true
    }

    pub(super) fn finish(&mut self) {
        self.finished = true;
        self.thinking_active = false;
        self.thinking_preview = None;
        for action in &mut self.actions {
            action.running = false;
        }
        self.recompute_aggregates();
    }

    pub(super) fn is_running(&self) -> bool {
        !self.finished
            && !self.replaying
            && (self.thinking_active
                || self.actions.iter().any(|a| a.running)
                || self.todos.iter().any(|t| t.status == TodoStatus::InProgress))
    }

    /// Returns a concise Russian live label for the currently active operation, if any.
    pub(super) fn current_running_label(&self) -> Option<String> {
        if let Some(running) = self.actions.iter().rev().find(|a| a.running) {
            return Some(format_running_action_label(running));
        }
        if self.thinking_active {
            return Some(match &self.thinking_preview {
                Some(preview) if !preview.is_empty() => {
                    format!("Размышляет: {}", truncate_chars(preview, 44))
                }
                _ => "Размышляет…".to_string(),
            });
        }
        if let Some(step) = self
            .todos
            .iter()
            .find(|t| t.status == TodoStatus::InProgress)
        {
            return Some(truncate_chars(&step.title, 62));
        }
        None
    }

    /// Returns the primary header title (live action when running, or summary when idle/done).
    pub(super) fn header_title(&self) -> String {
        if self.is_running() {
            self.current_running_label()
                .unwrap_or_else(|| "Выполняет задачу…".to_string())
        } else {
            self.completed_summary(None)
        }
    }

    /// Formats a Russian summary such as `"Выполнено 7 действий · 6 команд, 1 файл · 12.1с"`.
    pub(super) fn completed_summary(&self, elapsed_secs: Option<f32>) -> String {
        let actions_count = self.stats.total_actions();
        let mut breakdown_parts = Vec::new();
        if self.stats.commands > 0 {
            breakdown_parts.push(plural_ru(
                self.stats.commands,
                "команда",
                "команды",
                "команд",
            ));
        }
        let file_count = if !self.changed_files.is_empty() {
            self.changed_files.len()
        } else {
            self.stats.edits
        };
        if file_count > 0 {
            breakdown_parts.push(plural_ru(file_count, "файл", "файла", "файлов"));
        }
        if self.stats.reads > 0 {
            breakdown_parts.push(plural_ru(self.stats.reads, "чтение", "чтения", "чтений"));
        }
        if self.stats.searches > 0 {
            breakdown_parts.push(plural_ru(self.stats.searches, "поиск", "поиска", "поисков"));
        }
        if self.stats.other > 0 {
            breakdown_parts.push(plural_ru(
                self.stats.other,
                "операция",
                "операции",
                "операций",
            ));
        }

        let headline = if actions_count > 0 {
            let count_str = plural_ru(actions_count, "действие", "действия", "действий");
            format!("Выполнено {count_str}")
        } else if self.stats.thoughts > 0 {
            format!(
                "Размышления ({})",
                plural_ru(self.stats.thoughts, "фрагмент", "фрагмента", "фрагментов")
            )
        } else if !self.todos.is_empty() {
            let done = self
                .todos
                .iter()
                .filter(|t| t.status == TodoStatus::Done)
                .count();
            format!("План · {done}/{}", self.todos.len())
        } else {
            "Готово".to_string()
        };

        let mut sections = vec![headline];
        if !breakdown_parts.is_empty() {
            sections.push(breakdown_parts.join(", "));
        }
        if let Some(secs) = elapsed_secs {
            sections.push(format_elapsed_secs(secs));
        }
        sections.join(" · ")
    }

    /// Computes per-step summaries attributing chronological actions to their active `TodoItem`.
    pub(super) fn step_summaries(&self) -> Vec<ActivityStepSummary> {
        let running_fallback = if self.is_running() {
            self.actions
                .iter()
                .rev()
                .find(|a| a.running)
                .map(format_running_action_label)
                .or_else(|| {
                    self.thinking_active.then(|| {
                        self.thinking_preview
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|s| format!("Размышляет: {}", truncate_chars(s, 44)))
                            .unwrap_or_else(|| "Размышляет…".to_string())
                    })
                })
        } else {
            None
        };

        self.todos
            .iter()
            .enumerate()
            .map(|(idx, todo)| {
                let mut action_count = 0usize;
                let mut failed_count = 0usize;
                let mut step_running: Option<String> = None;

                for action in &self.actions {
                    if action.step_index == Some(idx) {
                        if action.kind != ActivityKind::Thought {
                            action_count += 1;
                        }
                        if action.failed {
                            failed_count += 1;
                        }
                        if action.running {
                            step_running = Some(format_running_action_label(action));
                        }
                    }
                }

                let active_action_label = if todo.status == TodoStatus::InProgress && !self.finished {
                    step_running.or_else(|| running_fallback.clone())
                } else {
                    None
                };

                ActivityStepSummary {
                    step_index: idx,
                    title: todo.title.clone(),
                    status: todo.status,
                    action_count,
                    failed_count,
                    active_action_label,
                }
            })
            .collect()
    }

    pub(super) fn snapshot_recap(&self, elapsed_secs: Option<f32>) -> RecapData {
        let files = self
            .changed_files
            .iter()
            .map(|f| RecapFileStat {
                path: f.path.clone(),
                display_name: f.display_name.clone(),
                added: f.added,
                removed: f.removed,
                preview: f.preview.clone(),
            })
            .collect();

        let commands_ok = self
            .actions
            .iter()
            .filter(|a| a.kind == ActivityKind::Command && !a.running && !a.failed)
            .count();
        let commands_failed = self
            .actions
            .iter()
            .filter(|a| a.kind == ActivityKind::Command && a.failed)
            .count();

        let completed_steps = self
            .todos
            .iter()
            .filter(|t| t.status == TodoStatus::Done)
            .count();

        RecapData {
            files,
            commands_ok,
            commands_failed,
            total_actions: self.stats.total_actions(),
            elapsed_secs,
            completed_steps,
            total_steps: self.todos.len(),
        }
    }

    fn recompute_aggregates(&mut self) {
        let mut stats = ActivityStats::default();
        let mut file_indices: HashMap<String, usize> = HashMap::new();
        let mut files: Vec<ChangedFileEntry> = Vec::new();

        for action in &self.actions {
            match action.kind {
                ActivityKind::Thought => stats.thoughts += 1,
                ActivityKind::Read => stats.reads += 1,
                ActivityKind::Search => stats.searches += 1,
                ActivityKind::Command => stats.commands += 1,
                ActivityKind::Edit => stats.edits += 1,
                ActivityKind::Other => stats.other += 1,
            }
            if action.failed {
                stats.failed += 1;
            }

            let file_diffs: &[ActionFileDiff] = if !action.diffs.is_empty() {
                &action.diffs
            } else if let Some(fb) = action.fallback_edit.as_ref() {
                std::slice::from_ref(fb)
            } else {
                &[]
            };

            for diff in file_diffs {
                let key = normalize_path_key(&diff.path, self.session_cwd.as_deref());
                if let Some(&idx) = file_indices.get(&key) {
                    let entry = &mut files[idx];
                    entry.added += diff.added;
                    entry.removed += diff.removed;
                    if diff.preview.is_some() {
                        entry.preview = diff.preview.clone();
                    }
                } else {
                    let idx = files.len();
                    file_indices.insert(key, idx);
                    files.push(ChangedFileEntry {
                        path: diff.path.clone(),
                        display_name: diff.display_name.clone(),
                        added: diff.added,
                        removed: diff.removed,
                        preview: diff.preview.clone(),
                    });
                }
            }
        }

        stats.total_added = files.iter().map(|f| f.added).sum();
        stats.total_removed = files.iter().map(|f| f.removed).sum();

        self.stats = stats;
        self.changed_files = files;
    }
}

/// Embedded inline Task / Activity Card widget replacing noisy vertical walls of thoughts and tool calls.
pub(super) struct TaskActivityCard {
    model: TaskActivityModel,
    header_spinner: adw::Spinner,
    header_icon: gtk::Image,
    title_label: gtk::Label,
    elapsed_label: gtk::Label,
    error_badge: gtk::Label,
    details_btn: gtk::Button,
    details_label: gtk::Label,
    details_chevron: gtk::Image,
    steps_section: gtk::Box,
    steps_progress_pill: gtk::Label,
    steps_progress_bar: gtk::ProgressBar,
    steps_list_box: gtk::Box,
    files_strip_scroll: gtk::ScrolledWindow,
    files_strip_box: gtk::Box,
    details_revealer: gtk::Revealer,
    details_box: gtk::Box,
    tool_cards: HashMap<String, StandaloneToolCard>,
    last_rendered_step_header: Option<usize>,
    thought_seq: usize,
    user_pinned_open: Rc<Cell<bool>>,
    timer_active: Rc<Cell<bool>>,
    started_at: Option<Instant>,
    final_elapsed_secs: Option<f32>,
    on_register_object: Rc<dyn Fn(PreviewItem)>,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
}

impl TaskActivityCard {
    pub(super) fn new(
        replaying: bool,
        session_cwd: Option<PathBuf>,
        on_register_object: Rc<dyn Fn(PreviewItem)>,
        on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    ) -> (gtk::Box, Rc<RefCell<Self>>) {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["task-activity-card"])
            .build();

        // 1. Header bar
        let header_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .css_classes(["task-activity-header"])
            .build();

        let header_spinner = adw::Spinner::new();
        header_spinner.set_visible(!replaying);

        let header_icon = gtk::Image::from_icon_name("agy-circle-check-symbolic");
        header_icon.add_css_class("tool-status-ok");
        header_icon.set_visible(replaying);

        let title_label = gtk::Label::builder()
            .label(if replaying { "Готово" } else { "Выполняет задачу…" })
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["task-activity-title"])
            .build();

        let error_badge = gtk::Label::builder()
            .visible(false)
            .css_classes(["task-activity-error-badge", "caption"])
            .build();

        let elapsed_label = gtk::Label::builder()
            .label("0.0с")
            .visible(!replaying)
            .css_classes(["task-activity-meta", "caption", "dim-label"])
            .build();

        let details_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();
        let details_label = gtk::Label::builder()
            .label("Подробности")
            .css_classes(["caption"])
            .build();
        let details_chevron = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
        details_chevron.add_css_class("dim-label");
        details_inner.append(&details_label);
        details_inner.append(&details_chevron);

        let details_btn = gtk::Button::builder()
            .child(&details_inner)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["flat", "quiet-disclosure-btn", "task-activity-details-toggle"])
            .build();

        header_row.append(&header_spinner);
        header_row.append(&header_icon);
        header_row.append(&title_label);
        header_row.append(&error_badge);
        header_row.append(&elapsed_label);
        header_row.append(&details_btn);
        root.append(&header_row);

        // 2. Embedded Task Checklist section
        let steps_section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .visible(false)
            .css_classes(["task-activity-steps"])
            .build();

        let steps_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let steps_title = gtk::Label::builder()
            .label("План выполнения")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["heading", "caption"])
            .build();
        let steps_progress_pill = gtk::Label::builder()
            .label("0/0")
            .css_classes(["task-activity-meta", "caption"])
            .build();
        steps_hdr.append(&steps_title);
        steps_hdr.append(&steps_progress_pill);

        let steps_progress_bar = gtk::ProgressBar::builder()
            .fraction(0.0)
            .css_classes(["task-activity-progress"])
            .build();

        let steps_list_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();

        steps_section.append(&steps_hdr);
        steps_section.append(&steps_progress_bar);
        steps_section.append(&steps_list_box);
        root.append(&steps_section);

        // 3. Changed Files Strip (ALWAYS visible outside collapsed details drawer when >=1 file edited)
        let files_strip_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["task-activity-files-strip"])
            .build();
        let files_strip_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .visible(false)
            .child(&files_strip_box)
            .build();
        root.append(&files_strip_scroll);

        // 4. Expandable «Подробности» drawer
        let details_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["task-activity-details"])
            .build();
        let details_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(150)
            .reveal_child(false)
            .child(&details_box)
            .build();
        root.append(&details_revealer);

        let user_pinned_open = Rc::new(Cell::new(false));
        {
            let rev = details_revealer.clone();
            let chev = details_chevron.clone();
            let pinned = Rc::clone(&user_pinned_open);
            details_btn.connect_clicked(move |_| {
                let next = !rev.reveals_child();
                rev.set_reveal_child(next);
                pinned.set(next);
                chev.set_icon_name(Some(if next {
                    "agy-chevron-down-symbolic"
                } else {
                    "agy-chevron-right-symbolic"
                }));
            });
        }

        let timer_active = Rc::new(Cell::new(false));
        let started_at = (!replaying).then(Instant::now);

        let card = Rc::new(RefCell::new(Self {
            model: TaskActivityModel::new(replaying, session_cwd),
            header_spinner,
            header_icon,
            title_label,
            elapsed_label,
            error_badge,
            details_btn,
            details_label,
            details_chevron,
            steps_section,
            steps_progress_pill,
            steps_progress_bar,
            steps_list_box,
            files_strip_scroll,
            files_strip_box,
            details_revealer,
            details_box,
            tool_cards: HashMap::new(),
            last_rendered_step_header: None,
            thought_seq: 0,
            user_pinned_open,
            timer_active,
            started_at,
            final_elapsed_secs: None,
            on_register_object,
            on_open_preview,
        }));

        if !replaying {
            card.borrow_mut().ensure_timer_running();
        }
        card.borrow().refresh_header();
        (root, card)
    }

    pub(super) fn set_todos(&mut self, todos: &[TodoItem]) {
        self.model.set_todos(todos);
        self.refresh_steps_ui();
        self.refresh_header();
    }

    pub(super) fn push_tool_call(&mut self, info: &ToolCallInfo, replaying: bool) {
        if !replaying && self.model.finished {
            self.model.finished = false;
            self.ensure_timer_running();
        }
        self.model.push_tool_call(info, replaying);
        self.maybe_append_step_group_header();

        let (card_box, card_widget) = StandaloneToolCard::new(
            info,
            replaying,
            self.model.session_cwd.as_deref(),
            Rc::clone(&self.on_register_object),
            self.on_open_preview.clone(),
        );
        self.details_box.append(&card_box);
        self.tool_cards.insert(info.tool_call_id.clone(), card_widget);

        self.refresh_files_strip();
        self.refresh_steps_ui();
        self.refresh_header();
    }

    pub(super) fn update_tool_call(&mut self, update: &ToolCallUpdateInfo, replaying: bool) -> bool {
        if !self.model.update_tool_call(update, replaying) {
            return false;
        }
        if let Some(card) = self.tool_cards.get(&update.tool_call_id) {
            card.update(update, replaying);
        }
        self.refresh_files_strip();
        self.refresh_steps_ui();
        self.refresh_header();
        true
    }

    pub(super) fn set_thinking_status(&mut self, active: bool, preview: Option<&str>) {
        self.model.set_thinking_status(active, preview);
        self.refresh_steps_ui();
        self.refresh_header();
    }

    pub(super) fn attach_thought_widget(&mut self, widget: &gtk::Box) {
        if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
            parent.remove(widget);
        }
        self.thought_seq += 1;
        let id = format!("thought:{}", self.thought_seq);
        self.model.record_thought(id, "Размышления".to_string());
        self.maybe_append_step_group_header();
        widget.set_visible(true);
        self.details_box.append(widget);
        self.refresh_header();
    }

    pub(super) fn finish(&mut self) {
        self.timer_active.set(false);
        if let Some(start) = self.started_at {
            self.final_elapsed_secs = Some(start.elapsed().as_secs_f32());
        }
        self.model.finish();
        for card in self.tool_cards.values() {
            card.finalize_spinner();
        }
        if !self.user_pinned_open.get() {
            self.details_revealer.set_reveal_child(false);
            self.details_chevron.set_icon_name(Some("agy-chevron-right-symbolic"));
        }
        self.refresh_steps_ui();
        self.refresh_header();
    }

    pub(super) fn snapshot_recap(&self) -> RecapData {
        let elapsed = self
            .final_elapsed_secs
            .or_else(|| self.started_at.map(|s| s.elapsed().as_secs_f32()));
        self.model.snapshot_recap(elapsed)
    }

    fn ensure_timer_running(&mut self) {
        if self.model.replaying || self.timer_active.get() {
            return;
        }
        let start = *self.started_at.get_or_insert_with(Instant::now);
        self.timer_active.set(true);
        self.elapsed_label.set_visible(true);

        let active_flag = Rc::clone(&self.timer_active);
        let label_weak = self.elapsed_label.downgrade();
        glib::timeout_add_local(Duration::from_millis(TIMER_TICK_INTERVAL_MS), move || {
            if !active_flag.get() {
                return glib::ControlFlow::Break;
            }
            let Some(lbl) = label_weak.upgrade() else {
                active_flag.set(false);
                return glib::ControlFlow::Break;
            };
            lbl.set_label(&format_elapsed_secs(start.elapsed().as_secs_f32()));
            glib::ControlFlow::Continue
        });
    }

    fn maybe_append_step_group_header(&mut self) {
        let Some(step_idx) = self.model.active_step_index() else {
            return;
        };
        if self.last_rendered_step_header == Some(step_idx) {
            return;
        }
        let Some(todo) = self.model.todos.get(step_idx) else {
            return;
        };
        self.last_rendered_step_header = Some(step_idx);

        let hdr = gtk::Label::builder()
            .label(format!(
                "Шаг {}/{} · {}",
                step_idx + 1,
                self.model.todos.len(),
                truncate_chars(&todo.title, 72)
            ))
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["task-activity-step-group-hdr", "caption", "dim-label", "heading"])
            .build();
        self.details_box.append(&hdr);
    }

    fn refresh_header(&self) {
        let running = self.model.is_running();
        self.header_spinner.set_visible(running);
        self.header_icon.set_visible(!running);
        self.header_icon.remove_css_class("tool-status-ok");
        self.header_icon.remove_css_class("tool-status-fail");

        if !running {
            if self.model.stats.failed > 0 {
                self.header_icon
                    .set_icon_name(Some("agy-alert-triangle-symbolic"));
                self.header_icon.add_css_class("tool-status-fail");
            } else {
                self.header_icon.set_icon_name(Some("agy-circle-check-symbolic"));
                self.header_icon.add_css_class("tool-status-ok");
            }
        }

        self.title_label.set_label(&self.model.header_title());

        if let Some(secs) = self.final_elapsed_secs {
            self.elapsed_label.set_label(&format_elapsed_secs(secs));
            self.elapsed_label.set_visible(true);
        }

        if self.model.stats.failed > 0 {
            self.error_badge.set_label(&plural_ru(
                self.model.stats.failed,
                "ошибка",
                "ошибки",
                "ошибок",
            ));
            self.error_badge.set_visible(true);
        } else {
            self.error_badge.set_visible(false);
        }

        let logged = self.model.stats.total_logged();
        self.details_btn.set_visible(logged > 0);
        if logged > 0 {
            self.details_label
                .set_label(&format!("Подробности ({logged})"));
        }
    }

    fn refresh_steps_ui(&self) {
        while let Some(child) = self.steps_list_box.first_child() {
            self.steps_list_box.remove(&child);
        }

        let total = self.model.todos.len();
        if total == 0 {
            self.steps_section.set_visible(false);
            return;
        }

        let done = self
            .model
            .todos
            .iter()
            .filter(|t| t.status == TodoStatus::Done)
            .count();
        self.steps_progress_pill.set_label(&format!("{done}/{total}"));
        self.steps_progress_bar
            .set_fraction((done as f64 / total as f64).clamp(0.0, 1.0));

        for step in self.model.step_summaries() {
            let row_wrap = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .css_classes(["task-activity-step-row"])
                .build();

            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .build();

            let is_live_step =
                step.status == TodoStatus::InProgress && !self.model.finished && !self.model.replaying;
            if is_live_step {
                let sp = adw::Spinner::new();
                row.append(&sp);
            } else {
                let marker = match step.status {
                    TodoStatus::Done => "✓",
                    TodoStatus::InProgress => "●",
                    TodoStatus::Failed => "✕",
                    TodoStatus::Skipped => "–",
                    TodoStatus::Pending => "○",
                };
                let m_lbl = gtk::Label::new(Some(marker));
                match step.status {
                    TodoStatus::Done => m_lbl.add_css_class("tool-status-ok"),
                    TodoStatus::Failed => m_lbl.add_css_class("tool-status-fail"),
                    TodoStatus::InProgress => m_lbl.add_css_class("todo-status-active"),
                    TodoStatus::Pending | TodoStatus::Skipped => m_lbl.add_css_class("dim-label"),
                }
                row.append(&m_lbl);
            }

            let title_lbl = gtk::Label::builder()
                .label(&step.title)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .css_classes(["caption"])
                .build();
            match step.status {
                TodoStatus::Done | TodoStatus::Skipped => title_lbl.add_css_class("dim-label"),
                TodoStatus::InProgress => title_lbl.add_css_class("heading"),
                TodoStatus::Failed | TodoStatus::Pending => {}
            }
            row.append(&title_lbl);

            if step.action_count > 0 {
                let count_lbl = gtk::Label::builder()
                    .label(step.action_count.to_string())
                    .css_classes(["task-activity-meta", "caption", "dim-label"])
                    .build();
                row.append(&count_lbl);
            }

            row_wrap.append(&row);

            if let Some(active_caption) = step.active_action_label {
                let cap_lbl = gtk::Label::builder()
                    .label(&active_caption)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["task-activity-step-caption", "caption", "dim-label"])
                    .build();
                row_wrap.append(&cap_lbl);
            }

            self.steps_list_box.append(&row_wrap);
        }

        self.steps_section.set_visible(true);
    }

    fn refresh_files_strip(&self) {
        while let Some(child) = self.files_strip_box.first_child() {
            self.files_strip_box.remove(&child);
        }

        if self.model.changed_files.is_empty() {
            self.files_strip_scroll.set_visible(false);
            return;
        }

        for file in &self.model.changed_files {
            let chip_inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(5)
                .valign(gtk::Align::Center)
                .build();

            let icon = gtk::Image::from_icon_name("agy-edit-symbolic");
            icon.add_css_class("capsule-icon");
            chip_inner.append(&icon);

            let name_lbl = gtk::Label::builder()
                .label(&file.display_name)
                .css_classes(["caption"])
                .build();
            chip_inner.append(&name_lbl);

            if file.added > 0 {
                chip_inner.append(
                    &gtk::Label::builder()
                        .label(format!("+{}", file.added))
                        .css_classes(["diff-stat-add"])
                        .build(),
                );
            }
            if file.removed > 0 {
                chip_inner.append(
                    &gtk::Label::builder()
                        .label(format!("-{}", file.removed))
                        .css_classes(["diff-stat-del"])
                        .build(),
                );
            }

            let preview_target = file.preview.clone().or_else(|| {
                let p = PathBuf::from(&file.path);
                p.is_file().then(|| PreviewItem {
                    id: format!("file:{}", file.path),
                    title: file.display_name.clone(),
                    subtitle: Some(compact_path(&p)),
                    icon_name: "agy-file-text-symbolic",
                    badge: None,
                    kind: PreviewObjectKind::File { path: p },
                })
            });

            if let (Some(item), Some(open_cb)) = (preview_target, self.on_open_preview.clone()) {
                let btn = gtk::Button::builder()
                    .child(&chip_inner)
                    .focus_on_click(false)
                    .tooltip_text(format!("Открыть diff: {}", file.path))
                    .css_classes(["flat", "task-file-chip"])
                    .build();
                btn.connect_clicked(move |_| open_cb(item.clone()));
                self.files_strip_box.append(&btn);
            } else {
                chip_inner.add_css_class("task-file-chip");
                self.files_strip_box.append(&chip_inner);
            }
        }

        self.files_strip_scroll.set_visible(true);
    }
}

fn classify_tool_kind(info: &ToolCallInfo) -> ActivityKind {
    if is_web_tool(info) {
        return ActivityKind::Search;
    }
    if info
        .content
        .iter()
        .any(|c| matches!(c, ToolCallContent::Diff { .. }))
    {
        return ActivityKind::Edit;
    }
    classify_tool_kind_parts(info.kind.as_ref(), &info.title)
}

fn classify_tool_kind_parts(kind: Option<&ToolKind>, title: &str) -> ActivityKind {
    match kind {
        Some(ToolKind::Think) => ActivityKind::Thought,
        Some(ToolKind::Read) => ActivityKind::Read,
        Some(ToolKind::Search | ToolKind::Fetch) => ActivityKind::Search,
        Some(ToolKind::Execute) => ActivityKind::Command,
        Some(ToolKind::Edit | ToolKind::Delete | ToolKind::Move) => ActivityKind::Edit,
        _ => {
            let lower = title.to_ascii_lowercase();
            if lower.contains("search_web") || lower.contains("google") || lower.contains("fetch") {
                ActivityKind::Search
            } else {
                ActivityKind::Other
            }
        }
    }
}

fn resolve_status_flags(status: Option<&ToolCallStatus>, replaying: bool) -> (bool, bool) {
    match status {
        Some(ToolCallStatus::Completed) => (false, false),
        Some(ToolCallStatus::Failed) => (false, true),
        _ if replaying => (false, false),
        _ => (true, false),
    }
}

fn format_action_label(info: &ToolCallInfo, kind: ActivityKind) -> String {
    if kind == ActivityKind::Command
        && let Some(cmd) = extract_command_text(info.kind.as_ref(), info.raw_input.as_ref())
    {
        let trimmed = cmd.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format_capsule_title(info)
}

fn format_running_action_label(action: &ActivityAction) -> String {
    let short = truncate_chars(&action.title, 48);
    match action.kind {
        ActivityKind::Thought => format!("Размышляет: {short}"),
        ActivityKind::Read => format!("Читает: {short}"),
        ActivityKind::Search => format!("Ищет: {short}"),
        ActivityKind::Command => format!("Выполняет: {short}"),
        ActivityKind::Edit => format!("Редактирует: {short}"),
        ActivityKind::Other => format!("Выполняет: {short}"),
    }
}

fn extract_action_diffs(tool_call_id: &str, items: &[ToolCallContent]) -> Vec<ActionFileDiff> {
    let mut diffs = Vec::new();
    for item in items {
        if let ToolCallContent::Diff {
            path,
            old_text,
            new_text,
        } = item
        {
            let old_s = old_text.as_deref().unwrap_or("");
            let (added, removed) = count_diff_lines(old_s, new_text);
            let p = PathBuf::from(path);
            let display_name = folder_display_name(&p);
            let compact = compact_path(&p);
            let preview = PreviewItem {
                id: format!("diff:{tool_call_id}:{path}"),
                title: display_name.clone(),
                subtitle: Some(compact),
                icon_name: "agy-edit-symbolic",
                badge: format_diff_badge(added, removed),
                kind: PreviewObjectKind::Diff {
                    path: path.clone(),
                    old_text: old_s.to_string(),
                    new_text: new_text.clone(),
                    added,
                    removed,
                },
            };
            diffs.push(ActionFileDiff {
                path: path.clone(),
                display_name,
                added,
                removed,
                preview: Some(preview),
            });
        }
    }
    diffs
}

fn count_diff_lines(old_text: &str, new_text: &str) -> (usize, usize) {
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

fn normalize_path_key(raw: &str, session_cwd: Option<&Path>) -> String {
    let trimmed = raw.trim();
    let p = Path::new(trimmed);
    if p.is_absolute() {
        trimmed.to_string()
    } else if let Some(cwd) = session_cwd {
        cwd.join(p).to_string_lossy().into_owned()
    } else {
        trimmed.to_string()
    }
}

fn first_nonempty_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod tests {
    use agy_acp::ToolCallLocation;

    use super::*;

    fn make_tool_call(
        id: &str,
        title: &str,
        kind: Option<ToolKind>,
        status: Option<ToolCallStatus>,
    ) -> ToolCallInfo {
        ToolCallInfo {
            tool_call_id: id.to_string(),
            title: title.to_string(),
            kind,
            status,
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        }
    }

    fn make_command_call(id: &str, cmd: &str, status: ToolCallStatus) -> ToolCallInfo {
        let mut info = make_tool_call(id, cmd, Some(ToolKind::Execute), Some(status));
        info.raw_input = Some(serde_json::json!({ "command": cmd }));
        info
    }

    fn make_diff_call(
        id: &str,
        path: &str,
        old_text: &str,
        new_text: &str,
        status: ToolCallStatus,
    ) -> ToolCallInfo {
        let mut info = make_tool_call(id, path, Some(ToolKind::Edit), Some(status));
        info.locations = vec![ToolCallLocation {
            path: path.to_string(),
            line: None,
        }];
        info.content = vec![ToolCallContent::Diff {
            path: path.to_string(),
            old_text: Some(old_text.to_string()),
            new_text: new_text.to_string(),
        }];
        info
    }

    #[test]
    fn formats_russian_action_and_breakdown_summaries() {
        let mut m1 = TaskActivityModel::new(false, None);
        m1.push_tool_call(
            &make_command_call("c1", "cargo check", ToolCallStatus::Completed),
            false,
        );
        m1.finish();
        assert_eq!(m1.completed_summary(None), "Выполнено 1 действие · 1 команда");

        let mut m2 = TaskActivityModel::new(false, None);
        m2.push_tool_call(
            &make_command_call("c1", "cargo check", ToolCallStatus::Completed),
            false,
        );
        m2.push_tool_call(
            &make_command_call("c2", "cargo test", ToolCallStatus::Completed),
            false,
        );
        m2.finish();
        assert_eq!(m2.completed_summary(None), "Выполнено 2 действия · 2 команды");

        let mut m7 = TaskActivityModel::new(false, None);
        for i in 1..=6 {
            m7.push_tool_call(
                &make_command_call(&format!("c{i}"), "echo ok", ToolCallStatus::Completed),
                false,
            );
        }
        m7.push_tool_call(
            &make_diff_call("e1", "src/main.rs", "a\n", "a\nb\n", ToolCallStatus::Completed),
            false,
        );
        m7.finish();
        assert_eq!(
            m7.completed_summary(Some(12.1)),
            "Выполнено 7 действий · 6 команд, 1 файл · 12.1с"
        );
    }

    #[test]
    fn deduplicates_changed_files_and_aggregates_diff_stats_without_double_counting_updates() {
        let cwd = PathBuf::from("/workspace/repo");
        let mut model = TaskActivityModel::new(false, Some(cwd));

        // First edit to src/lib.rs: +2 -1
        let tc1 = make_tool_call("e1", "edit", Some(ToolKind::Edit), Some(ToolCallStatus::InProgress));
        model.push_tool_call(&tc1, false);
        assert!(model.changed_files.is_empty());

        // ToolCallUpdate arrives with the Diff for e1 (+2 -1)
        let upd1 = ToolCallUpdateInfo {
            tool_call_id: "e1".to_string(),
            title: None,
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Some(vec![ToolCallContent::Diff {
                path: "src/lib.rs".to_string(),
                old_text: Some("line1\nline2\n".to_string()),
                new_text: "line1\nchanged\nextra\n".to_string(),
            }]),
            locations: None,
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        };
        assert!(model.update_tool_call(&upd1, false));
        // Re-sending the same update for e1 must not double count
        assert!(model.update_tool_call(&upd1, false));

        // Second edit to the same file via absolute path: +1 -0
        let tc2 = make_diff_call(
            "e2",
            "/workspace/repo/src/lib.rs",
            "x\n",
            "x\ny\n",
            ToolCallStatus::Completed,
        );
        model.push_tool_call(&tc2, false);

        // Edit to a different file: +0 -1
        let tc3 = make_diff_call(
            "e3",
            "src/other.rs",
            "old\nkeep\n",
            "keep\n",
            ToolCallStatus::Completed,
        );
        model.push_tool_call(&tc3, false);

        // Unowned update returns false
        let unknown = ToolCallUpdateInfo {
            tool_call_id: "missing".to_string(),
            title: None,
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: None,
            locations: None,
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        };
        assert!(!model.update_tool_call(&unknown, false));

        assert_eq!(model.changed_files.len(), 2);
        assert_eq!(model.changed_files[0].display_name, "lib.rs");
        assert_eq!(model.changed_files[0].added, 3);
        assert_eq!(model.changed_files[0].removed, 1);
        assert!(matches!(
            model.changed_files[0].preview.as_ref().map(|p| &p.id),
            Some(id) if id == "diff:e2:/workspace/repo/src/lib.rs"
        ));

        assert_eq!(model.changed_files[1].display_name, "other.rs");
        assert_eq!(model.changed_files[1].added, 0);
        assert_eq!(model.changed_files[1].removed, 1);

        assert_eq!(model.stats.edits, 3);
        assert_eq!(model.stats.total_added, 3);
        assert_eq!(model.stats.total_removed, 2);

        // Verify unused helper binding doesn't stay unused
        let _ = tc1.tool_call_id;
    }

    #[test]
    fn attributes_actions_to_active_todo_steps_and_builds_recap() {
        let mut model = TaskActivityModel::new(false, None);
        model.set_todos(&[
            TodoItem {
                title: "Прочитать конфиг".to_string(),
                status: TodoStatus::InProgress,
            },
            TodoItem {
                title: "Обновить код и прогнать тесты".to_string(),
                status: TodoStatus::Pending,
            },
        ]);

        model.push_tool_call(
            &make_tool_call(
                "r1",
                "Cargo.toml",
                Some(ToolKind::Read),
                Some(ToolCallStatus::Completed),
            ),
            false,
        );
        model.record_thought("t1".into(), "Проверяю зависимости".into());

        // Advance to step 2
        model.set_todos(&[
            TodoItem {
                title: "Прочитать конфиг".to_string(),
                status: TodoStatus::Done,
            },
            TodoItem {
                title: "Обновить код и прогнать тесты".to_string(),
                status: TodoStatus::InProgress,
            },
        ]);

        model.push_tool_call(
            &make_diff_call("e1", "src/app.rs", "a\n", "a\nb\n", ToolCallStatus::Completed),
            false,
        );
        model.push_tool_call(
            &make_command_call("cmd1", "cargo test", ToolCallStatus::InProgress),
            false,
        );

        assert!(model.is_running());
        assert_eq!(model.header_title(), "Выполняет: cargo test");

        let steps = model.step_summaries();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].action_count, 1); // thoughts excluded from step tool count
        assert_eq!(steps[0].active_action_label, None);
        assert_eq!(steps[1].action_count, 2);
        assert_eq!(
            steps[1].active_action_label.as_deref(),
            Some("Выполняет: cargo test")
        );

        // Fail the command and finish
        model.update_tool_call(
            &ToolCallUpdateInfo {
                tool_call_id: "cmd1".to_string(),
                title: None,
                kind: None,
                status: Some(ToolCallStatus::Failed),
                content: None,
                locations: None,
                raw_input: None,
                raw_output: None,
                extra: Default::default(),
            },
            false,
        );
        model.set_todos(&[
            TodoItem {
                title: "Прочитать конфиг".to_string(),
                status: TodoStatus::Done,
            },
            TodoItem {
                title: "Обновить код и прогнать тесты".to_string(),
                status: TodoStatus::Failed,
            },
        ]);
        model.finish();

        assert!(!model.is_running());
        assert_eq!(model.stats.failed, 1);
        assert_eq!(model.step_summaries()[1].failed_count, 1);

        let recap = model.snapshot_recap(Some(4.5));
        assert!(recap.should_display()); // 1 file + 3 total actions
        assert_eq!(recap.files.len(), 1);
        assert_eq!(recap.commands_ok, 0);
        assert_eq!(recap.commands_failed, 1);
        assert_eq!(recap.total_actions, 3);
        assert_eq!(recap.completed_steps, 1);
        assert_eq!(recap.total_steps, 2);
        assert_eq!(recap.elapsed_secs, Some(4.5));
    }

    #[test]
    fn tracks_thinking_status_replaying_and_read_search_categories() {
        let mut live = TaskActivityModel::new(false, None);
        live.set_thinking_status(true, Some("\n  Анализирую структуру проекта  \n"));
        assert!(live.is_running());
        assert_eq!(
            live.header_title(),
            "Размышляет: Анализирую структуру проекта"
        );

        live.set_thinking_status(false, None);
        live.push_tool_call(
            &make_tool_call("r1", "mod.rs", Some(ToolKind::Read), Some(ToolCallStatus::Completed)),
            false,
        );
        live.push_tool_call(
            &make_tool_call(
                "s1",
                "search_web rust gtk4",
                Some(ToolKind::Search),
                Some(ToolCallStatus::Completed),
            ),
            false,
        );
        live.finish();

        assert_eq!(live.stats.reads, 1);
        assert_eq!(live.stats.searches, 1);
        assert_eq!(
            live.completed_summary(None),
            "Выполнено 2 действия · 1 чтение, 1 поиск"
        );

        // Replaying mode must never report live running spinners even for pending statuses
        let mut replayed = TaskActivityModel::new(true, None);
        replayed.push_tool_call(
            &make_tool_call("r2", "lib.rs", Some(ToolKind::Read), None),
            true,
        );
        replayed.set_thinking_status(true, Some("Should stay idle"));
        assert!(!replayed.is_running());
        assert_eq!(replayed.stats.reads, 1);
    }
}
