//! Inline collapsible Task / Activity Card (`TaskActivityCard`) embedded directly in the chat feed.
//! Implemented by the `task-cards` track.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use agy_acp::{ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo, ToolKind};
use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{
    PreviewItem, PreviewObjectKind, TodoItem, TodoStatus, compact_path, folder_display_name,
    truncate_chars,
};

use super::recap::{RecapData, RecapFileStat, format_elapsed_secs, format_elapsed_secs_for};
use super::tool_cards::{
    MAX_STORED_DIFF_BYTES, StandaloneToolCard, cap_utf8_bytes, clean_file_title,
    collapse_single_line, compact_tool_call_info, count_diff_lines_fast, extract_command_text,
    extract_preview_item_from_tool_call, extract_tool_file_path, format_capsule_title,
    format_diff_badge, is_web_tool, merge_tool_call_update,
};

const TIMER_TICK_INTERVAL_MS: u64 = 200;
const UI_REFRESH_COALESCE_MS: u64 = 60;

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
    action_indices: HashMap<String, usize>,
    pub changed_files: Vec<ChangedFileEntry>,
    file_indices: HashMap<String, usize>,
    file_ref_counts: Vec<usize>,
    file_last_action_idx: Vec<usize>,
    pub stats: ActivityStats,
    running_count: usize,
    commands_ok: usize,
    commands_failed: usize,
    step_action_counts: Vec<(usize, usize)>,
    pub files_version: u64,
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
            action_indices: HashMap::new(),
            changed_files: Vec::new(),
            file_indices: HashMap::new(),
            file_ref_counts: Vec::new(),
            file_last_action_idx: Vec::new(),
            stats: ActivityStats::default(),
            running_count: 0,
            commands_ok: 0,
            commands_failed: 0,
            step_action_counts: Vec::new(),
            files_version: 0,
            thinking_active: false,
            thinking_preview: None,
            finished: replaying,
            replaying,
        }
    }

    pub(super) fn set_todos(&mut self, todos: &[TodoItem]) -> bool {
        if self.todos == todos {
            return false;
        }
        self.todos = todos.to_vec();
        self.step_action_counts.clear();
        self.step_action_counts.resize(self.todos.len(), (0, 0));
        for action in &self.actions {
            if action.kind != ActivityKind::Thought
                && let Some(step_idx) = action.step_index
                && let Some(counts) = self.step_action_counts.get_mut(step_idx)
            {
                counts.0 += 1;
                if action.failed {
                    counts.1 += 1;
                }
            }
        }
        true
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
            i18n::t("chat.thought.title").to_string()
        } else {
            truncate_chars(&clean, 64)
        };
        if let Some(&idx) = self.action_indices.get(&id) {
            self.actions[idx].title = title;
        } else {
            let idx = self.actions.len();
            self.action_indices.insert(id.clone(), idx);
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
            self.apply_action_delta(idx, true);
        }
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
        if let Some(&idx) = self.action_indices.get(&info.tool_call_id) {
            self.apply_action_delta(idx, false);
            {
                let existing = &mut self.actions[idx];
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
            }
            self.apply_action_delta(idx, true);
            self.compact_zero_ref_files();
        } else {
            let idx = self.actions.len();
            self.action_indices.insert(info.tool_call_id.clone(), idx);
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
            self.apply_action_delta(idx, true);
        }
    }

    pub(super) fn update_tool_call(&mut self, update: &ToolCallUpdateInfo, replaying: bool) -> bool {
        let Some(&idx) = self.action_indices.get(&update.tool_call_id) else {
            return false;
        };

        self.apply_action_delta(idx, false);
        {
            let action = &mut self.actions[idx];
            if let Some(kind) = update.kind.as_ref() {
                action.kind =
                    classify_tool_kind_parts(Some(kind), update.title.as_deref().unwrap_or(""));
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
        }
        self.apply_action_delta(idx, true);
        self.compact_zero_ref_files();
        true
    }

    pub(super) fn finish(&mut self) {
        self.finished = true;
        self.thinking_active = false;
        self.thinking_preview = None;
        if self.running_count > 0 {
            for action in &mut self.actions {
                if action.running {
                    action.running = false;
                    if action.kind == ActivityKind::Command && !action.failed {
                        self.commands_ok += 1;
                    }
                }
            }
            self.running_count = 0;
        }
    }

    pub(super) fn is_running(&self) -> bool {
        !self.finished
            && !self.replaying
            && (self.thinking_active
                || self.running_count > 0
                || self.todos.iter().any(|t| t.status == TodoStatus::InProgress))
    }

    /// Returns a concise localized live label for the currently active operation, if any.
    pub(super) fn current_running_label(&self) -> Option<String> {
        self.current_running_label_for(i18n::current_lang())
    }

    pub(super) fn current_running_label_for(&self, lang: i18n::Lang) -> Option<String> {
        if self.running_count > 0
            && let Some(running) = self.actions.iter().rev().find(|a| a.running)
        {
            return Some(format_running_action_label_for(lang, running));
        }
        if self.thinking_active {
            return Some(match &self.thinking_preview {
                Some(preview) if !preview.is_empty() => i18n::tf_for(
                    lang,
                    "chat.task.thinking_preview",
                    &[("preview", &truncate_chars(preview, 44))],
                ),
                _ => i18n::t_for(lang, "chat.thought.active").to_string(),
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

    fn completed_headline_for(&self, lang: i18n::Lang) -> String {
        let actions_count = self.stats.total_actions();
        if actions_count > 0 {
            i18n::tn_for(lang, "chat.task.actions_done", actions_count)
        } else if self.stats.thoughts > 0 {
            i18n::tn_for(lang, "chat.task.reasoning_fragments", self.stats.thoughts)
        } else if !self.todos.is_empty() {
            let done = self
                .todos
                .iter()
                .filter(|t| t.status == TodoStatus::Done)
                .count();
            i18n::tf_for(
                lang,
                "chat.task.plan_progress",
                &[
                    ("done", &done.to_string()),
                    ("total", &self.todos.len().to_string()),
                ],
            )
        } else {
            i18n::t_for(lang, "chat.task.done").to_string()
        }
    }

    /// Returns a concise, never-truncated headline for the card header (live action when running,
    /// or crisp action total when idle/done; breakdown metrics render separately underneath).
    pub(super) fn headline_title(&self) -> String {
        self.headline_title_for(i18n::current_lang())
    }

    pub(super) fn headline_title_for(&self, lang: i18n::Lang) -> String {
        if self.is_running() {
            return self
                .current_running_label_for(lang)
                .unwrap_or_else(|| i18n::t_for(lang, "chat.task.running").to_string());
        }
        self.completed_headline_for(lang)
    }

    /// Returns icon + label metric pairs for the quiet sub-header strip.
    pub(super) fn breakdown_metrics(&self) -> Vec<(&'static str, String)> {
        self.breakdown_metrics_for(i18n::current_lang())
    }

    pub(super) fn breakdown_metrics_for(&self, lang: i18n::Lang) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if self.stats.commands > 0 {
            out.push((
                "agy-terminal-symbolic",
                i18n::tn_for(lang, "chat.recap.commands", self.stats.commands),
            ));
        }
        let file_count = if !self.changed_files.is_empty() {
            self.changed_files.len()
        } else {
            self.stats.edits
        };
        if file_count > 0 {
            out.push((
                "agy-edit-symbolic",
                i18n::tn_for(lang, "chat.recap.files", file_count),
            ));
        }
        if self.stats.reads > 0 {
            out.push((
                "agy-eye-symbolic",
                i18n::tn_for(lang, "chat.task.reads", self.stats.reads),
            ));
        }
        if self.stats.searches > 0 {
            out.push((
                "agy-search-symbolic",
                i18n::tn_for(lang, "chat.task.searches", self.stats.searches),
            ));
        }
        if self.stats.other > 0 {
            out.push((
                "agy-tool-symbolic",
                i18n::tn_for(lang, "chat.task.other_ops", self.stats.other),
            ));
        }
        out
    }

    /// Returns the primary header title (live action when running, or summary when idle/done).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn header_title(&self) -> String {
        self.header_title_for(i18n::current_lang())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn header_title_for(&self, lang: i18n::Lang) -> String {
        if self.is_running() {
            self.current_running_label_for(lang)
                .unwrap_or_else(|| i18n::t_for(lang, "chat.task.running").to_string())
        } else {
            self.completed_summary_for(lang, None)
        }
    }

    /// Formats a localized summary such as `"Completed 7 actions · 6 commands, 1 file · 12.1s"`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn completed_summary(&self, elapsed_secs: Option<f32>) -> String {
        self.completed_summary_for(i18n::current_lang(), elapsed_secs)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn completed_summary_for(
        &self,
        lang: i18n::Lang,
        elapsed_secs: Option<f32>,
    ) -> String {
        let breakdown_parts: Vec<String> = self
            .breakdown_metrics_for(lang)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        let headline = self.completed_headline_for(lang);

        let mut sections = vec![headline];
        if !breakdown_parts.is_empty() {
            sections.push(breakdown_parts.join(i18n::t_for(lang, "chat.list_separator")));
        }
        if let Some(secs) = elapsed_secs {
            sections.push(format_elapsed_secs_for(lang, secs));
        }
        sections.join(" · ")
    }

    /// Computes per-step summaries attributing chronological actions to their active `TodoItem`.
    pub(super) fn step_summaries(&self) -> Vec<ActivityStepSummary> {
        let running_fallback = if self.is_running() {
            self.current_running_label()
        } else {
            None
        };

        self.todos
            .iter()
            .enumerate()
            .map(|(idx, todo)| {
                let (action_count, failed_count) =
                    self.step_action_counts.get(idx).copied().unwrap_or((0, 0));

                let active_action_label = if todo.status == TodoStatus::InProgress && !self.finished {
                    let step_running = if self.running_count > 0 {
                        self.actions
                            .iter()
                            .rev()
                            .find(|a| a.running && a.step_index == Some(idx))
                            .map(format_running_action_label)
                    } else {
                        None
                    };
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

        let completed_steps = self
            .todos
            .iter()
            .filter(|t| t.status == TodoStatus::Done)
            .count();

        RecapData {
            files,
            commands_ok: self.commands_ok,
            commands_failed: self.commands_failed,
            total_actions: self.stats.total_actions(),
            elapsed_secs,
            completed_steps,
            total_steps: self.todos.len(),
        }
    }

    fn apply_action_delta(&mut self, action_idx: usize, add: bool) {
        let action = &self.actions[action_idx];
        let kind = action.kind;
        let running = action.running;
        let failed = action.failed;
        let step_index = action.step_index;

        if add {
            match kind {
                ActivityKind::Thought => self.stats.thoughts += 1,
                ActivityKind::Read => self.stats.reads += 1,
                ActivityKind::Search => self.stats.searches += 1,
                ActivityKind::Command => self.stats.commands += 1,
                ActivityKind::Edit => self.stats.edits += 1,
                ActivityKind::Other => self.stats.other += 1,
            }
            if failed {
                self.stats.failed += 1;
            }
            if running {
                self.running_count += 1;
            }
            if kind == ActivityKind::Command {
                if failed {
                    self.commands_failed += 1;
                } else if !running {
                    self.commands_ok += 1;
                }
            }
            if kind != ActivityKind::Thought
                && let Some(step_idx) = step_index
                && let Some(counts) = self.step_action_counts.get_mut(step_idx)
            {
                counts.0 += 1;
                if failed {
                    counts.1 += 1;
                }
            }
        } else {
            match kind {
                ActivityKind::Thought => self.stats.thoughts = self.stats.thoughts.saturating_sub(1),
                ActivityKind::Read => self.stats.reads = self.stats.reads.saturating_sub(1),
                ActivityKind::Search => self.stats.searches = self.stats.searches.saturating_sub(1),
                ActivityKind::Command => self.stats.commands = self.stats.commands.saturating_sub(1),
                ActivityKind::Edit => self.stats.edits = self.stats.edits.saturating_sub(1),
                ActivityKind::Other => self.stats.other = self.stats.other.saturating_sub(1),
            }
            if failed {
                self.stats.failed = self.stats.failed.saturating_sub(1);
            }
            if running {
                self.running_count = self.running_count.saturating_sub(1);
            }
            if kind == ActivityKind::Command {
                if failed {
                    self.commands_failed = self.commands_failed.saturating_sub(1);
                } else if !running {
                    self.commands_ok = self.commands_ok.saturating_sub(1);
                }
            }
            if kind != ActivityKind::Thought
                && let Some(step_idx) = step_index
                && let Some(counts) = self.step_action_counts.get_mut(step_idx)
            {
                counts.0 = counts.0.saturating_sub(1);
                if failed {
                    counts.1 = counts.1.saturating_sub(1);
                }
            }
        }

        let diffs_len = if !action.diffs.is_empty() {
            action.diffs.len()
        } else if action.fallback_edit.is_some() {
            1
        } else {
            0
        };
        if diffs_len == 0 {
            return;
        }
        self.files_version = self.files_version.wrapping_add(1);

        for i in 0..diffs_len {
            let (path, display_name, added, removed, preview) = {
                let act = &self.actions[action_idx];
                let diff = if !act.diffs.is_empty() {
                    &act.diffs[i]
                } else {
                    act.fallback_edit.as_ref().expect("fallback_edit checked")
                };
                (
                    &diff.path,
                    &diff.display_name,
                    diff.added,
                    diff.removed,
                    &diff.preview,
                )
            };
            let key = normalize_path_key(path, self.session_cwd.as_deref());
            if add {
                if let Some(&idx) = self.file_indices.get(&key) {
                    let entry = &mut self.changed_files[idx];
                    entry.added += added;
                    entry.removed += removed;
                    self.stats.total_added += added;
                    self.stats.total_removed += removed;
                    self.file_ref_counts[idx] += 1;
                    if preview.is_some()
                        && (entry.preview.is_none() || action_idx >= self.file_last_action_idx[idx])
                    {
                        entry.preview = preview.clone();
                        self.file_last_action_idx[idx] = action_idx;
                    }
                } else {
                    let idx = self.changed_files.len();
                    self.file_indices.insert(key, idx);
                    self.file_ref_counts.push(1);
                    self.file_last_action_idx.push(action_idx);
                    self.changed_files.push(ChangedFileEntry {
                        path: path.clone(),
                        display_name: display_name.clone(),
                        added,
                        removed,
                        preview: preview.clone(),
                    });
                    self.stats.total_added += added;
                    self.stats.total_removed += removed;
                }
            } else if let Some(&idx) = self.file_indices.get(&key) {
                let entry = &mut self.changed_files[idx];
                entry.added = entry.added.saturating_sub(added);
                entry.removed = entry.removed.saturating_sub(removed);
                self.stats.total_added = self.stats.total_added.saturating_sub(added);
                self.stats.total_removed = self.stats.total_removed.saturating_sub(removed);
                self.file_ref_counts[idx] = self.file_ref_counts[idx].saturating_sub(1);
            }
        }
    }

    fn compact_zero_ref_files(&mut self) {
        if !self.file_ref_counts.iter().any(|&c| c == 0) {
            return;
        }
        let mut new_files = Vec::with_capacity(self.changed_files.len());
        let mut new_refs = Vec::with_capacity(self.file_ref_counts.len());
        let mut new_last = Vec::with_capacity(self.file_last_action_idx.len());
        self.file_indices.clear();

        let files = std::mem::take(&mut self.changed_files);
        let refs = std::mem::take(&mut self.file_ref_counts);
        let lasts = std::mem::take(&mut self.file_last_action_idx);
        for ((entry, r), last_idx) in files.into_iter().zip(refs).zip(lasts) {
            if r > 0 {
                let idx = new_files.len();
                let key = normalize_path_key(&entry.path, self.session_cwd.as_deref());
                self.file_indices.insert(key, idx);
                new_files.push(entry);
                new_refs.push(r);
                new_last.push(last_idx);
            }
        }
        self.changed_files = new_files;
        self.file_ref_counts = new_refs;
        self.file_last_action_idx = new_last;
    }
}

struct StepRowWidgets {
    count_box: gtk::Box,
    count_lbl: gtk::Label,
    last_count: usize,
    cap_lbl: Option<gtk::Label>,
}

enum DeferredDetailItem {
    StepHeader(String),
    Thought(gtk::Box),
    ToolCall {
        info: ToolCallInfo,
        replaying: bool,
        finalized: bool,
    },
}

/// Embedded inline Task / Activity Card widget replacing noisy vertical walls of thoughts and tool calls.
///
/// The expandable «Подробности» drawer is lazily materialized: tool capsules, diffs, and terminal
/// viewers are only built into GTK widgets when the user expands the drawer.
pub(super) struct TaskActivityCard {
    model: TaskActivityModel,
    header_badge: gtk::Box,
    header_spinner: adw::Spinner,
    header_icon: gtk::Image,
    title_label: gtk::Label,
    metrics_box: gtk::FlowBox,
    last_metrics_key: RefCell<String>,
    elapsed_label: gtk::Label,
    error_badge: gtk::Label,
    details_btn: gtk::glib::WeakRef<gtk::Button>,
    details_label: gtk::Label,
    details_chevron: gtk::Image,
    steps_section: gtk::Box,
    steps_progress_pill: gtk::Label,
    steps_progress_bar: gtk::ProgressBar,
    steps_list_box: gtk::Box,
    steps_row_widgets: Vec<StepRowWidgets>,
    last_rendered_todos: Vec<TodoItem>,
    last_rendered_card_finished: bool,
    last_rendered_step_progress: Option<(usize, usize)>,
    active_step_caption_label: Option<gtk::Label>,
    files_strip_scroll: gtk::ScrolledWindow,
    files_strip_box: gtk::Box,
    last_rendered_files_version: u64,
    details_revealer: gtk::Revealer,
    details_box: gtk::Box,
    details_materialized: bool,
    deferred_details: Vec<DeferredDetailItem>,
    deferred_tool_indices: HashMap<String, usize>,
    tool_cards: HashMap<String, StandaloneToolCard>,
    last_rendered_step_header: Option<usize>,
    thought_seq: usize,
    user_pinned_open: Rc<Cell<bool>>,
    timer_active: Rc<Cell<bool>>,
    timer_source: Rc<RefCell<Option<glib::SourceId>>>,
    refresh_source: Rc<RefCell<Option<glib::SourceId>>>,
    self_weak: Weak<RefCell<Self>>,
    dirty_header: bool,
    dirty_steps: bool,
    dirty_files: bool,
    last_refresh_at: Option<Instant>,
    started_at: Option<Instant>,
    final_elapsed_secs: Option<f32>,
    on_register_object: Rc<dyn Fn(PreviewItem)>,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
}

impl Drop for TaskActivityCard {
    fn drop(&mut self) {
        self.timer_active.set(false);
        if let Some(sid) = self.timer_source.borrow_mut().take() {
            sid.remove();
        }
        if let Some(sid) = self.refresh_source.borrow_mut().take() {
            sid.remove();
        }
    }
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
            .spacing(0)
            .css_classes(["task-activity-card"])
            .build();

        // 1. Calm 2-tier Header bar
        let header_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .valign(gtk::Align::Center)
            .css_classes(["task-activity-header"])
            .build();

        let header_badge = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(false)
            .vexpand(false)
            .width_request(26)
            .height_request(26)
            .css_classes(["task-status-badge"])
            .build();

        let header_spinner = adw::Spinner::new();
        header_spinner.set_margin_top(5);
        header_spinner.set_margin_bottom(5);
        header_spinner.set_margin_start(5);
        header_spinner.set_margin_end(5);
        header_spinner.set_halign(gtk::Align::Center);
        header_spinner.set_valign(gtk::Align::Center);
        header_spinner.set_hexpand(true);
        header_spinner.set_vexpand(true);
        header_spinner.set_visible(!replaying);

        let header_icon = gtk::Image::from_icon_name("agy-circle-check-symbolic");
        header_icon.set_pixel_size(14);
        header_icon.set_halign(gtk::Align::Center);
        header_icon.set_valign(gtk::Align::Center);
        header_icon.set_hexpand(true);
        header_icon.set_vexpand(true);
        header_icon.add_css_class("tool-status-ok");
        header_icon.set_visible(replaying);

        header_badge.append(&header_spinner);
        header_badge.append(&header_icon);

        let header_text_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();

        let title_label = gtk::Label::builder()
            .label(if replaying {
                i18n::t("chat.task.done")
            } else {
                i18n::t("chat.task.running")
            })
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["task-activity-title"])
            .build();

        let metrics_box = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .halign(gtk::Align::Start)
            .column_spacing(10)
            .row_spacing(2)
            .min_children_per_line(1)
            .max_children_per_line(6)
            .visible(false)
            .css_classes(["task-activity-metrics"])
            .build();

        header_text_col.append(&title_label);
        header_text_col.append(&metrics_box);

        let error_badge = gtk::Label::builder()
            .visible(false)
            .css_classes(["task-activity-error-badge", "caption"])
            .build();

        let elapsed_label = gtk::Label::builder()
            .label("")
            .visible(false)
            .css_classes(["task-activity-meta", "caption", "dim-label"])
            .build();

        let details_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();
        let details_label = gtk::Label::builder()
            .label(i18n::t("chat.task.details"))
            .css_classes(["caption"])
            .build();
        let details_chevron = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
        details_chevron.set_pixel_size(13);
        details_chevron.add_css_class("dim-label");
        details_inner.append(&details_label);
        details_inner.append(&details_chevron);

        let details_btn = gtk::Button::builder()
            .child(&details_inner)
            .focus_on_click(false)
            .visible(false)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "quiet-disclosure-btn", "task-activity-details-toggle"])
            .build();

        header_row.append(&header_badge);
        header_row.append(&header_text_col);
        header_row.append(&error_badge);
        header_row.append(&elapsed_label);
        header_row.append(&details_btn);
        root.append(&header_row);

        // 2. Integrated Task Plan section (clean hairline divider — no heavy nested box)
        let steps_section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .visible(false)
            .css_classes(["task-activity-steps"])
            .build();

        let steps_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let steps_ic = gtk::Image::from_icon_name("agy-checklist-symbolic");
        steps_ic.set_pixel_size(13);
        steps_ic.add_css_class("dim-label");
        let steps_title = gtk::Label::builder()
            .label(i18n::t("chat.task.execution_plan"))
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption", "dim-label", "task-section-kicker"])
            .build();
        let steps_progress_pill = gtk::Label::builder()
            .label("0/0")
            .css_classes(["task-steps-counter", "caption", "numeric"])
            .build();
        steps_hdr.append(&steps_ic);
        steps_hdr.append(&steps_title);
        steps_hdr.append(&steps_progress_pill);

        let steps_progress_bar = gtk::ProgressBar::builder()
            .fraction(0.0)
            .css_classes(["task-activity-progress"])
            .build();

        let steps_list_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .build();

        steps_section.append(&steps_hdr);
        steps_section.append(&steps_progress_bar);
        steps_section.append(&steps_list_box);
        root.append(&steps_section);

        // 3. Clean Modified Files Footer Strip
        let files_strip_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["task-activity-files-strip"])
            .build();
        let files_strip_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .propagate_natural_height(true)
            .visible(false)
            .css_classes(["task-activity-files-footer"])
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
        let timer_active = Rc::new(Cell::new(false));
        let timer_source = Rc::new(RefCell::new(None));
        let refresh_source = Rc::new(RefCell::new(None));
        let started_at = (!replaying).then(Instant::now);

        let card = Rc::new(RefCell::new(Self {
            model: TaskActivityModel::new(replaying, session_cwd),
            header_badge,
            header_spinner,
            header_icon,
            title_label,
            metrics_box,
            last_metrics_key: RefCell::new(String::new()),
            elapsed_label,
            error_badge,
            details_btn: details_btn.downgrade(),
            details_label,
            details_chevron,
            steps_section,
            steps_progress_pill,
            steps_progress_bar,
            steps_list_box,
            steps_row_widgets: Vec::new(),
            last_rendered_todos: Vec::new(),
            last_rendered_card_finished: replaying,
            last_rendered_step_progress: None,
            active_step_caption_label: None,
            files_strip_scroll,
            files_strip_box,
            last_rendered_files_version: 0,
            details_revealer,
            details_box,
            details_materialized: false,
            deferred_details: Vec::new(),
            deferred_tool_indices: HashMap::new(),
            tool_cards: HashMap::new(),
            last_rendered_step_header: None,
            thought_seq: 0,
            user_pinned_open,
            timer_active: Rc::clone(&timer_active),
            timer_source: Rc::clone(&timer_source),
            refresh_source: Rc::clone(&refresh_source),
            self_weak: Weak::new(),
            dirty_header: false,
            dirty_steps: false,
            dirty_files: false,
            last_refresh_at: None,
            started_at,
            final_elapsed_secs: None,
            on_register_object,
            on_open_preview,
        }));
        card.borrow_mut().self_weak = Rc::downgrade(&card);

        {
            let timer_active_d = timer_active;
            let timer_src_d = timer_source;
            let refresh_src_d = refresh_source;
            root.connect_destroy(move |_| {
                timer_active_d.set(false);
                if let Some(sid) = timer_src_d.borrow_mut().take() {
                    sid.remove();
                }
                if let Some(sid) = refresh_src_d.borrow_mut().take() {
                    sid.remove();
                }
            });
        }

        {
            // Keep `TaskActivityCard` alive for the lifetime of its own `details_btn`
            // (so Plan/Todo-only cards without `tool_handles` entries stay expandable);
            // `TaskActivityCard` holds only a `WeakRef` back to `details_btn` (zero cycle).
            let card_ref = Rc::clone(&card);
            details_btn.connect_clicked(move |_| {
                card_ref.borrow_mut().toggle_details();
            });
        }

        if !replaying {
            card.borrow_mut().ensure_timer_running();
        }
        card.borrow().refresh_header();
        (root, card)
    }

    fn toggle_details(&mut self) {
        let next = !self.details_revealer.reveals_child();
        if next && !self.details_materialized {
            self.materialize_details();
        }
        self.details_revealer.set_reveal_child(next);
        self.user_pinned_open.set(next);
        self.details_chevron.set_icon_name(Some(if next {
            "agy-chevron-down-symbolic"
        } else {
            "agy-chevron-right-symbolic"
        }));
    }

    fn materialize_details(&mut self) {
        if self.details_materialized {
            return;
        }
        self.details_materialized = true;
        self.deferred_tool_indices.clear();
        let items = std::mem::take(&mut self.deferred_details);
        for item in items {
            match item {
                DeferredDetailItem::StepHeader(label) => {
                    self.append_step_header_widget(&label);
                }
                DeferredDetailItem::Thought(widget) => {
                    self.details_box.append(&widget);
                }
                DeferredDetailItem::ToolCall {
                    info,
                    replaying,
                    finalized,
                } => {
                    let (card_box, card_widget) = StandaloneToolCard::new(
                        &info,
                        replaying || finalized || self.model.finished,
                        false,
                        self.model.session_cwd.as_deref(),
                        Rc::clone(&self.on_register_object),
                        self.on_open_preview.clone(),
                    );
                    if finalized || self.model.finished {
                        card_widget.finalize_spinner();
                    }
                    self.details_box.append(&card_box);
                    self.tool_cards.insert(info.tool_call_id, card_widget);
                }
            }
        }
    }

    pub(super) fn set_todos(&mut self, todos: &[TodoItem]) {
        if !self.model.set_todos(todos) {
            return;
        }
        if !self.model.replaying {
            self.schedule_refresh(true, true, false);
        }
    }

    pub(super) fn push_tool_call(&mut self, info: &ToolCallInfo, replaying: bool) {
        if !replaying && self.model.finished {
            self.model.finished = false;
            self.ensure_timer_running();
        }
        self.model.push_tool_call(info, replaying);
        self.maybe_append_step_group_header();

        if self.details_materialized {
            let (card_box, card_widget) = StandaloneToolCard::new(
                info,
                replaying,
                true,
                self.model.session_cwd.as_deref(),
                Rc::clone(&self.on_register_object),
                self.on_open_preview.clone(),
            );
            self.details_box.append(&card_box);
            self.tool_cards.insert(info.tool_call_id.clone(), card_widget);
        } else {
            if let Some(preview_item) = extract_preview_item_from_tool_call(info) {
                (self.on_register_object)(preview_item);
            }
            let compact = compact_tool_call_info(info);
            if let Some(&idx) = self.deferred_tool_indices.get(&info.tool_call_id)
                && let Some(DeferredDetailItem::ToolCall {
                    info: slot,
                    replaying: slot_rep,
                    finalized,
                }) = self.deferred_details.get_mut(idx)
            {
                *slot = compact;
                *slot_rep = replaying;
                *finalized = false;
            } else {
                let idx = self.deferred_details.len();
                self.deferred_details.push(DeferredDetailItem::ToolCall {
                    info: compact,
                    replaying,
                    finalized: false,
                });
                self.deferred_tool_indices
                    .insert(info.tool_call_id.clone(), idx);
            }
        }

        if !replaying {
            self.schedule_refresh(true, true, true);
        }
    }

    pub(super) fn update_tool_call(&mut self, update: &ToolCallUpdateInfo, replaying: bool) -> bool {
        if !self.model.update_tool_call(update, replaying) {
            return false;
        }
        if self.details_materialized {
            if let Some(card) = self.tool_cards.get(&update.tool_call_id) {
                card.update(update, replaying);
                if self.model.finished {
                    card.finalize_spinner();
                }
            }
        } else if let Some(idx) = self
            .deferred_tool_indices
            .get(&update.tool_call_id)
            .copied()
            && let Some(DeferredDetailItem::ToolCall { info, .. }) =
                self.deferred_details.get_mut(idx)
        {
            merge_tool_call_update(info, update);
            if let Some(preview_item) = extract_preview_item_from_tool_call(info) {
                (self.on_register_object)(preview_item);
            }
        }
        if !replaying || self.model.finished {
            self.schedule_refresh(true, true, true);
        }
        true
    }

    pub(super) fn set_thinking_status(&mut self, active: bool, preview: Option<&str>) {
        let prev_active = self.model.thinking_active;
        let prev_preview = self.model.thinking_preview.clone();
        self.model.set_thinking_status(active, preview);
        if self.model.thinking_active == prev_active && self.model.thinking_preview == prev_preview {
            return;
        }
        // Update live step caption in-place instead of rebuilding `steps_list_box` at 60 FPS!
        let mut need_steps = false;
        if let Some(cap_lbl) = &self.active_step_caption_label {
            let next_caption = self
                .model
                .current_running_label()
                .unwrap_or_default();
            if next_caption.is_empty() {
                cap_lbl.set_visible(false);
            } else {
                if cap_lbl.label().as_str() != next_caption.as_str() {
                    cap_lbl.set_label(&next_caption);
                }
                cap_lbl.set_visible(true);
            }
        } else if !self.model.todos.is_empty() && prev_active != self.model.thinking_active {
            need_steps = true;
        }
        self.schedule_refresh(true, need_steps, false);
    }

    pub(super) fn attach_thought_widget(&mut self, widget: &gtk::Box) {
        if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
            parent.remove(widget);
        }
        self.thought_seq += 1;
        let id = format!("thought:{}", self.thought_seq);
        self.model
            .record_thought(id, i18n::t("chat.thought.title").to_string());
        self.maybe_append_step_group_header();
        widget.set_visible(true);
        if self.details_materialized {
            self.details_box.append(widget);
        } else {
            self.deferred_details
                .push(DeferredDetailItem::Thought(widget.clone()));
        }
        if !self.model.replaying {
            self.schedule_refresh(true, false, false);
        }
    }

    pub(super) fn finish(&mut self) {
        self.timer_active.set(false);
        if let Some(sid) = self.timer_source.borrow_mut().take() {
            sid.remove();
        }
        if let Some(sid) = self.refresh_source.borrow_mut().take() {
            sid.remove();
        }
        if let Some(start) = self.started_at {
            let secs = start.elapsed().as_secs_f32();
            self.final_elapsed_secs = (secs >= 0.1).then_some(secs);
        }
        self.model.finish();
        for card in self.tool_cards.values() {
            card.finalize_spinner();
        }
        for item in &mut self.deferred_details {
            if let DeferredDetailItem::ToolCall { finalized, .. } = item {
                *finalized = true;
            }
        }
        if !self.user_pinned_open.get() {
            self.details_revealer.set_reveal_child(false);
            self.details_chevron.set_icon_name(Some("agy-chevron-right-symbolic"));
        }
        self.dirty_files = true;
        self.dirty_steps = true;
        self.dirty_header = true;
        self.flush_dirty_ui();
    }

    fn flush_dirty_ui(&mut self) {
        let do_files = std::mem::take(&mut self.dirty_files);
        let do_steps = std::mem::take(&mut self.dirty_steps);
        let do_header = std::mem::take(&mut self.dirty_header);
        if do_files {
            self.refresh_files_strip();
        }
        if do_steps {
            self.refresh_steps_ui();
        }
        if do_header {
            self.refresh_header();
        }
        if do_files || do_steps || do_header {
            self.last_refresh_at = Some(Instant::now());
        }
    }

    fn schedule_refresh(&mut self, header: bool, steps: bool, files: bool) {
        self.dirty_header |= header;
        self.dirty_steps |= steps;
        self.dirty_files |= files;

        let flush_now = self
            .last_refresh_at
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(UI_REFRESH_COALESCE_MS));
        if flush_now {
            if let Some(sid) = self.refresh_source.borrow_mut().take() {
                sid.remove();
            }
            self.flush_dirty_ui();
            return;
        }

        if self.refresh_source.borrow().is_some() {
            return;
        }
        let weak = self.self_weak.clone();
        let refresh_src_cb = Rc::clone(&self.refresh_source);
        let sid = glib::timeout_add_local_once(
            Duration::from_millis(UI_REFRESH_COALESCE_MS),
            move || {
                *refresh_src_cb.borrow_mut() = None;
                if let Some(card) = weak.upgrade()
                    && let Ok(mut card_ref) = card.try_borrow_mut()
                {
                    card_ref.flush_dirty_ui();
                }
            },
        );
        *self.refresh_source.borrow_mut() = Some(sid);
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

        let active_flag = Rc::clone(&self.timer_active);
        let timer_src = Rc::clone(&self.timer_source);
        let label_weak = self.elapsed_label.downgrade();
        let sid = glib::timeout_add_local(
            Duration::from_millis(TIMER_TICK_INTERVAL_MS),
            move || {
                if !active_flag.get() {
                    *timer_src.borrow_mut() = None;
                    return glib::ControlFlow::Break;
                }
                let Some(lbl) = label_weak.upgrade() else {
                    active_flag.set(false);
                    *timer_src.borrow_mut() = None;
                    return glib::ControlFlow::Break;
                };
                if !lbl.is_mapped() {
                    return glib::ControlFlow::Continue;
                }
                let secs = start.elapsed().as_secs_f32();
                if secs >= 0.1 {
                    lbl.set_label(&format_elapsed_secs(secs));
                    lbl.set_visible(true);
                }
                glib::ControlFlow::Continue
            },
        );
        *self.timer_source.borrow_mut() = Some(sid);
    }

    fn append_step_header_widget(&self, text: &str) {
        let hdr = gtk::Label::builder()
            .label(text)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["task-activity-step-group-hdr", "caption", "dim-label", "heading"])
            .build();
        self.details_box.append(&hdr);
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

        let text = i18n::tf(
            "chat.task.step_header",
            &[
                ("idx", &(step_idx + 1).to_string()),
                ("total", &self.model.todos.len().to_string()),
                ("title", &truncate_chars(&todo.title, 72)),
            ],
        );
        if self.details_materialized {
            self.append_step_header_widget(&text);
        } else {
            self.deferred_details
                .push(DeferredDetailItem::StepHeader(text));
        }
    }

    fn refresh_header(&self) {
        let running = self.model.is_running();
        self.header_spinner.set_visible(running);
        self.header_icon.set_visible(!running);
        self.header_icon.remove_css_class("tool-status-ok");
        self.header_icon.remove_css_class("tool-status-fail");
        self.header_badge.remove_css_class("task-status-badge-ok");
        self.header_badge.remove_css_class("task-status-badge-fail");
        self.header_badge.remove_css_class("task-status-badge-active");

        if running {
            self.header_badge.add_css_class("task-status-badge-active");
        } else if self.model.stats.failed > 0 {
            self.header_icon
                .set_icon_name(Some("agy-alert-triangle-symbolic"));
            self.header_icon.add_css_class("tool-status-fail");
            self.header_badge.add_css_class("task-status-badge-fail");
        } else {
            self.header_icon.set_icon_name(Some("agy-circle-check-symbolic"));
            self.header_icon.add_css_class("tool-status-ok");
            self.header_badge.add_css_class("task-status-badge-ok");
        }

        let next_title = self.model.headline_title();
        if self.title_label.label().as_str() != next_title.as_str() {
            self.title_label.set_label(&next_title);
        }

        let metrics = self.model.breakdown_metrics();
        let metrics_key = if running || metrics.is_empty() {
            String::new()
        } else {
            metrics
                .iter()
                .map(|(ic, txt)| format!("{ic}:{txt}"))
                .collect::<Vec<_>>()
                .join("|")
        };
        if *self.last_metrics_key.borrow() != metrics_key {
            *self.last_metrics_key.borrow_mut() = metrics_key.clone();
            while let Some(c) = self.metrics_box.first_child() {
                self.metrics_box.remove(&c);
            }
            if metrics_key.is_empty() {
                self.metrics_box.set_visible(false);
            } else {
                for (icon_name, label) in metrics {
                    let item = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(4)
                        .valign(gtk::Align::Center)
                        .css_classes(["task-metric-item"])
                        .build();
                    let ic = gtk::Image::from_icon_name(icon_name);
                    ic.set_pixel_size(11);
                    ic.add_css_class("dim-label");
                    item.append(&ic);
                    item.append(
                        &gtk::Label::builder()
                            .label(&label)
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                    let child = gtk::FlowBoxChild::builder()
                        .child(&item)
                        .halign(gtk::Align::Start)
                        .focusable(false)
                        .build();
                    self.metrics_box.append(&child);
                }
                self.metrics_box.set_visible(true);
            }
        }

        if let Some(secs) = self.final_elapsed_secs {
            self.elapsed_label.set_label(&format_elapsed_secs(secs));
            self.elapsed_label.set_visible(true);
        } else if !running {
            self.elapsed_label.set_visible(false);
        }

        if self.model.stats.failed > 0 {
            self.error_badge
                .set_label(&i18n::tn("chat.task.errors", self.model.stats.failed));
            self.error_badge.set_visible(true);
        } else {
            self.error_badge.set_visible(false);
        }

        let logged = self.model.stats.total_logged();
        if let Some(btn) = self.details_btn.upgrade() {
            btn.set_visible(logged > 0);
        }
        if logged > 0 {
            let next_details = i18n::tf("chat.task.details_count", &[("n", &logged.to_string())]);
            if self.details_label.label().as_str() != next_details.as_str() {
                self.details_label.set_label(&next_details);
            }
        }
    }

    fn refresh_steps_ui(&mut self) {
        let total = self.model.todos.len();
        if total == 0 {
            if !self.steps_row_widgets.is_empty() {
                while let Some(child) = self.steps_list_box.first_child() {
                    self.steps_list_box.remove(&child);
                }
                self.steps_row_widgets.clear();
            }
            self.last_rendered_todos.clear();
            self.last_rendered_step_progress = None;
            self.active_step_caption_label = None;
            self.steps_section.set_visible(false);
            return;
        }

        let done = self
            .model
            .todos
            .iter()
            .filter(|t| t.status == TodoStatus::Done)
            .count();
        if self.last_rendered_step_progress != Some((done, total)) {
            self.last_rendered_step_progress = Some((done, total));
            self.steps_progress_pill.set_label(&format!("{done}/{total}"));
            self.steps_progress_bar
                .set_fraction((done as f64 / total as f64).clamp(0.0, 1.0));
            if done == total {
                self.steps_progress_bar.add_css_class("progress-complete");
                self.steps_progress_pill.add_css_class("tool-status-ok");
            } else {
                self.steps_progress_bar.remove_css_class("progress-complete");
                self.steps_progress_pill.remove_css_class("tool-status-ok");
            }
        }

        let card_finished = self.model.finished || self.model.replaying;
        let summaries = self.model.step_summaries();
        if self.last_rendered_todos == self.model.todos
            && self.last_rendered_card_finished == card_finished
            && self.steps_row_widgets.len() == summaries.len()
        {
            for (row_w, step) in self.steps_row_widgets.iter_mut().zip(summaries.iter()) {
                if row_w.last_count != step.action_count {
                    row_w.last_count = step.action_count;
                    if step.action_count > 0 {
                        row_w.count_lbl.set_label(&step.action_count.to_string());
                        row_w.count_box.set_tooltip_text(Some(&i18n::tn(
                            "chat.task.step_actions_tooltip",
                            step.action_count,
                        )));
                        row_w.count_box.set_visible(true);
                    } else {
                        row_w.count_box.set_visible(false);
                    }
                }
                if let Some(cap_lbl) = &row_w.cap_lbl {
                    let cap_text = step.active_action_label.as_deref().unwrap_or("");
                    if cap_text.is_empty() {
                        cap_lbl.set_visible(false);
                    } else {
                        if cap_lbl.label().as_str() != cap_text {
                            cap_lbl.set_label(cap_text);
                        }
                        cap_lbl.set_visible(true);
                    }
                }
            }
            self.steps_section.set_visible(true);
            return;
        }

        while let Some(child) = self.steps_list_box.first_child() {
            self.steps_list_box.remove(&child);
        }
        self.steps_row_widgets.clear();
        self.active_step_caption_label = None;
        self.last_rendered_todos = self.model.todos.clone();
        self.last_rendered_card_finished = card_finished;

        for step in summaries {
            let row_wrap = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .css_classes(["task-activity-step-row"])
                .build();

            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();

            let is_live_step = step.status == TodoStatus::InProgress && !card_finished;
            if is_live_step {
                let sp = adw::Spinner::new();
                sp.set_size_request(14, 14);
                row.append(&sp);
            } else {
                match step.status {
                    TodoStatus::Done => {
                        let ic = gtk::Image::from_icon_name("agy-circle-check-symbolic");
                        ic.set_pixel_size(14);
                        ic.add_css_class("tool-status-ok");
                        row.append(&ic);
                    }
                    TodoStatus::Failed => {
                        let ic = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
                        ic.set_pixel_size(14);
                        ic.add_css_class("tool-status-fail");
                        row.append(&ic);
                    }
                    TodoStatus::Skipped => {
                        let ic = gtk::Image::from_icon_name("agy-minus-symbolic");
                        ic.set_pixel_size(13);
                        ic.add_css_class("dim-label");
                        row.append(&ic);
                    }
                    TodoStatus::InProgress | TodoStatus::Pending => {
                        let dot = gtk::Box::builder()
                            .halign(gtk::Align::Center)
                            .valign(gtk::Align::Center)
                            .css_classes(["task-step-dot-pending"])
                            .build();
                        row.append(&dot);
                    }
                }
            }

            let title_lbl = gtk::Label::builder()
                .label(&step.title)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .hexpand(true)
                .width_chars(0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .css_classes(["caption"])
                .build();
            match step.status {
                TodoStatus::Done | TodoStatus::Skipped => title_lbl.add_css_class("task-step-done"),
                TodoStatus::InProgress if !card_finished => title_lbl.add_css_class("heading"),
                TodoStatus::InProgress => title_lbl.add_css_class("dim-label"),
                TodoStatus::Failed | TodoStatus::Pending => {}
            }
            row.append(&title_lbl);

            let count_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(3)
                .valign(gtk::Align::Center)
                .visible(step.action_count > 0)
                .css_classes(["task-step-count"])
                .build();
            if step.action_count > 0 {
                count_box.set_tooltip_text(Some(&i18n::tn(
                    "chat.task.step_actions_tooltip",
                    step.action_count,
                )));
            }
            let bolt = gtk::Image::from_icon_name("agy-bolt-symbolic");
            bolt.set_pixel_size(10);
            let count_lbl = gtk::Label::builder()
                .label(step.action_count.to_string())
                .css_classes(["caption", "numeric"])
                .build();
            count_box.append(&bolt);
            count_box.append(&count_lbl);
            row.append(&count_box);

            row_wrap.append(&row);

            let cap_lbl = if is_live_step {
                let cap_text = step.active_action_label.as_deref().unwrap_or("");
                let lbl = gtk::Label::builder()
                    .label(cap_text)
                    .visible(!cap_text.is_empty())
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["task-activity-step-caption", "caption", "dim-label"])
                    .build();
                row_wrap.append(&lbl);
                self.active_step_caption_label = Some(lbl.clone());
                Some(lbl)
            } else {
                None
            };

            self.steps_row_widgets.push(StepRowWidgets {
                count_box,
                count_lbl,
                last_count: step.action_count,
                cap_lbl,
            });
            self.steps_list_box.append(&row_wrap);
        }

        self.steps_section.set_visible(true);
    }

    fn refresh_files_strip(&mut self) {
        if self.last_rendered_files_version == self.model.files_version
            && self.files_strip_scroll.is_visible() == !self.model.changed_files.is_empty()
        {
            return;
        }
        self.last_rendered_files_version = self.model.files_version;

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

            let icon = gtk::Image::from_icon_name("agy-file-code-symbolic");
            icon.set_pixel_size(13);
            icon.add_css_class("dim-label");
            chip_inner.append(&icon);

            let name_lbl = gtk::Label::builder()
                .label(&file.display_name)
                .css_classes(["caption", "task-file-name"])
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
                let trimmed = file.path.trim();
                (!trimmed.is_empty() && !trimmed.ends_with('/')).then(|| {
                    let p = PathBuf::from(trimmed);
                    PreviewItem {
                        id: format!("file:{}", file.path),
                        title: file.display_name.clone(),
                        subtitle: Some(compact_path(&p)),
                        icon_name: "agy-file-text-symbolic",
                        badge: None,
                        kind: PreviewObjectKind::File { path: p },
                    }
                })
            });

            if let (Some(item), Some(open_cb)) = (preview_target, self.on_open_preview.clone()) {
                let btn = gtk::Button::builder()
                    .child(&chip_inner)
                    .focus_on_click(false)
                    .tooltip_text(i18n::tf("chat.task.open_diff_tooltip", &[("path", &file.path)]))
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
        let compact = collapse_single_line(&cmd, 96);
        if !compact.is_empty() {
            return compact;
        }
    }
    format_capsule_title(info)
}

fn format_running_action_label(action: &ActivityAction) -> String {
    format_running_action_label_for(i18n::current_lang(), action)
}

fn format_running_action_label_for(lang: i18n::Lang, action: &ActivityAction) -> String {
    let short = truncate_chars(&action.title, 48);
    let key = match action.kind {
        ActivityKind::Thought => "chat.task.action.thinking",
        ActivityKind::Read => "chat.task.action.reading",
        ActivityKind::Search => "chat.task.action.searching",
        ActivityKind::Command | ActivityKind::Other => "chat.task.action.running",
        ActivityKind::Edit => "chat.task.action.editing",
    };
    i18n::tf_for(lang, key, &[("target", &short)])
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
            let (added, removed) = count_diff_lines_fast(old_s, new_text);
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
                    old_text: cap_utf8_bytes(old_s, MAX_STORED_DIFF_BYTES),
                    new_text: cap_utf8_bytes(new_text, MAX_STORED_DIFF_BYTES),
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
    fn formats_localized_action_and_breakdown_summaries() {
        let mut m1 = TaskActivityModel::new(false, None);
        m1.push_tool_call(
            &make_command_call("c1", "cargo check", ToolCallStatus::Completed),
            false,
        );
        m1.finish();
        assert_eq!(m1.completed_summary(None), "Completed 1 action · 1 command");
        assert_eq!(
            m1.completed_summary_for(i18n::Lang::Ru, None),
            "Выполнено 1 действие · 1 команда"
        );
        assert_eq!(
            m1.completed_summary_for(i18n::Lang::ZhCn, None),
            "已完成 1 次操作 · 1 条命令"
        );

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
        assert_eq!(m2.completed_summary(None), "Completed 2 actions · 2 commands");
        assert_eq!(
            m2.completed_summary_for(i18n::Lang::Ru, None),
            "Выполнено 2 действия · 2 команды"
        );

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
            "Completed 7 actions · 6 commands, 1 file · 12.1s"
        );
        assert_eq!(
            m7.completed_summary_for(i18n::Lang::Ru, Some(12.1)),
            "Выполнено 7 действий · 6 команд, 1 файл · 12.1с"
        );
        assert_eq!(
            m7.completed_summary_for(i18n::Lang::ZhCn, Some(12.1)),
            "已完成 7 次操作 · 6 条命令、1 个文件 · 12.1 秒"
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
        assert_eq!(model.header_title(), "Running: cargo test");
        assert_eq!(
            model.header_title_for(i18n::Lang::Ru),
            "Выполняет: cargo test"
        );
        assert_eq!(
            model.header_title_for(i18n::Lang::ZhCn),
            "正在执行：cargo test"
        );

        let steps = model.step_summaries();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].action_count, 1); // thoughts excluded from step tool count
        assert_eq!(steps[0].active_action_label, None);
        assert_eq!(steps[1].action_count, 2);
        assert_eq!(
            steps[1].active_action_label.as_deref(),
            Some("Running: cargo test")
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
            "Thinking: Анализирую структуру проекта"
        );
        assert_eq!(
            live.header_title_for(i18n::Lang::Ru),
            "Думает: Анализирую структуру проекта"
        );
        assert_eq!(
            live.header_title_for(i18n::Lang::ZhCn),
            "思考中：Анализирую структуру проекта"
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
            "Completed 2 actions · 1 read, 1 search"
        );
        assert_eq!(
            live.completed_summary_for(i18n::Lang::Ru, None),
            "Выполнено 2 действия · 1 чтение, 1 поиск"
        );
        assert_eq!(
            live.completed_summary_for(i18n::Lang::ZhCn, None),
            "已完成 2 次操作 · 1 次读取、1 次搜索"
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

    #[test]
    fn handles_500_actions_and_50_files_incrementally() {
        let mut model = TaskActivityModel::new(false, None);
        model.set_todos(&[
            TodoItem {
                title: "Step 1".into(),
                status: TodoStatus::InProgress,
            },
            TodoItem {
                title: "Step 2".into(),
                status: TodoStatus::Pending,
            },
        ]);

        let initial_files_version = model.files_version;
        for i in 0..500 {
            let tc_id = format!("tc-{i}");
            let file_idx = i % 50;
            let tc = ToolCallInfo {
                tool_call_id: tc_id.clone(),
                title: format!("Edit src/mod_{file_idx}.rs"),
                kind: Some(ToolKind::Edit),
                status: Some(ToolCallStatus::Pending),
                content: vec![ToolCallContent::Diff {
                    path: format!("src/mod_{file_idx}.rs"),
                    old_text: Some("let x = 1;".to_string()),
                    new_text: "let x = 2;\nlet y = 3;".to_string(),
                }],
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                extra: Default::default(),
            };
            model.push_tool_call(&tc, false);

            let upd = ToolCallUpdateInfo {
                tool_call_id: tc_id,
                title: None,
                kind: None,
                status: Some(ToolCallStatus::Completed),
                content: None,
                locations: None,
                raw_input: None,
                raw_output: None,
                extra: Default::default(),
            };
            assert!(model.update_tool_call(&upd, false));
        }

        assert_eq!(model.stats.total_actions(), 500);
        assert_eq!(model.stats.edits, 500);
        assert_eq!(model.changed_files.len(), 50);
        assert!(model.files_version > initial_files_version);
        assert_eq!(model.running_count, 0);
        assert!(model.is_running());

        let summaries = model.step_summaries();
        assert_eq!(summaries[0].action_count, 500);

        model.finish();
        assert!(!model.is_running());
        let recap = model.snapshot_recap(Some(12.5));
        assert_eq!(recap.files.len(), 50);
    }

    #[test]
    fn preserves_out_of_order_diff_preview_when_later_action_lacked_preview() {
        let mut model = TaskActivityModel::new(false, None);
        model.push_tool_call(
            &ToolCallInfo {
                tool_call_id: "m0".into(),
                title: "Edit target.rs".into(),
                kind: None,
                status: Some(ToolCallStatus::InProgress),
                content: Vec::new(),
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                extra: Default::default(),
            },
            false,
        );
        model.push_tool_call(
            &ToolCallInfo {
                tool_call_id: "m1".into(),
                title: "Edit target.rs".into(),
                kind: None,
                status: Some(ToolCallStatus::InProgress),
                content: Vec::new(),
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                extra: Default::default(),
            },
            false,
        );

        // Simulate `file_last_action_idx = 1` with `preview: None`, then an earlier action (idx 0)
        // arriving later with `preview: Some(...)`.
        model.actions[0].diffs = vec![ActionFileDiff {
            path: "src/order.rs".into(),
            display_name: "order.rs".into(),
            added: 1,
            removed: 0,
            preview: Some(PreviewItem {
                id: "diff:m0".into(),
                title: "order.rs".into(),
                subtitle: None,
                icon_name: "agy-edit-symbolic",
                badge: None,
                kind: PreviewObjectKind::File {
                    path: PathBuf::from("src/order.rs"),
                },
            }),
        }];
        model.file_indices.insert("src/order.rs".into(), 0);
        model.file_ref_counts.push(1);
        model.file_last_action_idx.push(1);
        model.changed_files.push(ChangedFileEntry {
            path: "src/order.rs".into(),
            display_name: "order.rs".into(),
            added: 0,
            removed: 0,
            preview: None,
        });

        model.apply_action_delta(0, true);
        assert_eq!(model.changed_files[0].added, 1);
        assert!(model.changed_files[0].preview.is_some());
    }
}
