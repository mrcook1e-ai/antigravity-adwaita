use std::path::PathBuf;

use agy_acp::{SessionConfigOption, SessionModesState, TokenUsage};
use serde::{Deserialize, Serialize};

use crate::i18n;

use super::util::{
    app_data_dir, current_unix_iso, format_relative_iso, format_tokens, normalize_dir_path,
    truncate_chars, write_json_atomic,
};

/// High-level live status of a chat session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Idle,
    Thinking,
    Streaming,
    AwaitingPermission,
    Error,
}

impl SessionStatus {
    pub fn is_busy(self) -> bool {
        matches!(
            self,
            Self::Thinking | Self::Streaming | Self::AwaitingPermission
        )
    }
}

/// Live context window and prompt cache hit statistics tracked per session.
#[derive(Debug, Clone, Default)]
pub struct SessionUsageStats {
    pub context_used: u64,
    pub context_size: u64,
    pub last_turn: Option<TokenUsage>,
    pub cumulative_input: u64,
    pub cumulative_cached_read: u64,
    pub cumulative_cached_write: u64,
    pub cumulative_output: u64,
    pub cumulative_thought: u64,
}

impl SessionUsageStats {
    pub fn record_context(&mut self, used: u64, size: u64) {
        self.context_used = used;
        if size > 0 {
            self.context_size = size;
        }
    }

    pub fn record_turn_usage(&mut self, usage: TokenUsage) {
        self.cumulative_input = self
            .cumulative_input
            .saturating_add(usage.effective_input_tokens());
        self.cumulative_cached_read = self
            .cumulative_cached_read
            .saturating_add(usage.cached_read_tokens);
        self.cumulative_cached_write = self
            .cumulative_cached_write
            .saturating_add(usage.cached_write_tokens);
        self.cumulative_output = self.cumulative_output.saturating_add(usage.output_tokens);
        self.cumulative_thought = self
            .cumulative_thought
            .saturating_add(usage.thought_tokens);
        self.last_turn = Some(usage);
    }

    /// Returns `(short_chip_label, detailed_tooltip, is_good_cache_hit)` ONLY once usage > 0.
    pub fn chip_display(&self) -> Option<(String, String, bool)> {
        let mut tooltip_lines = Vec::new();
        let mut chip_parts = Vec::new();
        let mut good_hit = false;

        if let Some(last) = &self.last_turn {
            if let Some(hit) = last.cache_hit_percent() {
                let hit_int = format!("{hit:.0}");
                let hit_dec = format!("{hit:.1}");
                let read_tok = format_tokens(last.cached_read_tokens);
                let in_tok = format_tokens(last.effective_input_tokens());
                let out_tok = format_tokens(last.output_tokens);
                let thought_tok = format_tokens(last.thought_tokens);

                chip_parts.push(i18n::tf("common.usage.cache_chip", &[("pct", &hit_int)]));
                good_hit = hit >= 50.0;
                tooltip_lines.push(i18n::tf(
                    "common.usage.last_turn_cache",
                    &[("pct", &hit_dec), ("read", &read_tok), ("in_tok", &in_tok)],
                ));
                if last.cached_write_tokens > 0 {
                    let write_tok = format_tokens(last.cached_write_tokens);
                    tooltip_lines.push(i18n::tf(
                        "common.usage.cache_write",
                        &[("tokens", &write_tok)],
                    ));
                }
                tooltip_lines.push(i18n::tf(
                    "common.usage.output_thought",
                    &[("out", &out_tok), ("thought", &thought_tok)],
                ));
            }
        }

        if self.context_size > 0 && self.context_used > 0 {
            let pct =
                (self.context_used as f64 / self.context_size as f64 * 100.0).clamp(0.0, 100.0);
            let used_tok = format_tokens(self.context_used);
            let size_tok = format_tokens(self.context_size);
            let pct_str = format!("{pct:.1}");
            chip_parts.push(format!("{used_tok}/{size_tok}"));
            tooltip_lines.push(i18n::tf(
                "common.usage.context_window",
                &[("used", &used_tok), ("size", &size_tok), ("pct", &pct_str)],
            ));
        }

        if self.cumulative_input > 0 {
            let total_hit = (self.cumulative_cached_read as f64 / self.cumulative_input as f64
                * 100.0)
                .clamp(0.0, 100.0);
            let pct_str = format!("{total_hit:.1}");
            let read_tok = format_tokens(self.cumulative_cached_read);
            let in_tok = format_tokens(self.cumulative_input);
            let out_tok = format_tokens(self.cumulative_output);
            tooltip_lines.push(i18n::tf(
                "common.usage.session_cache",
                &[
                    ("pct", &pct_str),
                    ("read", &read_tok),
                    ("in_tok", &in_tok),
                    ("out", &out_tok),
                ],
            ));
        }

        if chip_parts.is_empty() {
            None
        } else {
            Some((chip_parts.join(" · "), tooltip_lines.join("\n"), good_hit))
        }
    }
}

/// Cumulative token & prompt-cache statistics persisted across runs in
/// `~/.local/share/agy-adwaita/stats.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LifetimeStats {
    pub turns: u64,
    pub input_tokens: u64,
    pub cached_read_tokens: u64,
    pub cached_write_tokens: u64,
    pub output_tokens: u64,
    pub thought_tokens: u64,
    pub total_tokens: u64,
}

impl LifetimeStats {
    pub fn stats_path() -> Option<PathBuf> {
        app_data_dir().map(|dir| dir.join("stats.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::stats_path() else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::stats_path() else {
            return Ok(());
        };
        write_json_atomic(&path, self)
    }

    pub(crate) fn snapshot_for_persist(&self) -> Option<(PathBuf, Vec<u8>)> {
        let path = Self::stats_path()?;
        let bytes = serde_json::to_vec_pretty(self).ok()?;
        Some((path, bytes))
    }

    pub fn record(&mut self, u: &TokenUsage) {
        self.turns = self.turns.saturating_add(1);
        let eff_in = u.effective_input_tokens();
        self.input_tokens = self.input_tokens.saturating_add(eff_in);
        self.cached_read_tokens = self
            .cached_read_tokens
            .saturating_add(u.cached_read_tokens);
        self.cached_write_tokens = self
            .cached_write_tokens
            .saturating_add(u.cached_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(u.output_tokens);
        self.thought_tokens = self.thought_tokens.saturating_add(u.thought_tokens);
        let turn_total = if u.total_tokens > 0 {
            u.total_tokens
        } else {
            eff_in
                .saturating_add(u.output_tokens)
                .saturating_add(u.thought_tokens)
        };
        self.total_tokens = self.total_tokens.saturating_add(turn_total);
    }

    pub fn cache_hit_percent(&self) -> Option<f64> {
        if self.input_tokens == 0 {
            None
        } else {
            Some((self.cached_read_tokens as f64 / self.input_tokens as f64 * 100.0).clamp(0.0, 100.0))
        }
    }

    pub fn uncached_input_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_sub(self.cached_read_tokens)
            .saturating_sub(self.cached_write_tokens)
    }
}

/// Status of a single item in the agent's live Todo / Plan checklist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
    Skipped,
    Failed,
}

impl TodoStatus {
    pub fn from_str_value(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "completed" | "done" => Self::Done,
            "in_progress" | "in-progress" | "running" => Self::InProgress,
            "skipped" => Self::Skipped,
            "failed" | "error" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

/// Unified Todo entry populated from ACP `SessionUpdate::Plan` or `update_steps` / `TodoWrite`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub title: String,
    pub status: TodoStatus,
}

/// Live lifecycle status of a spawned subagent or swarm worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStatus {
    Running,
    Waiting,
    Completed,
    Failed,
    Killed,
}

impl SubagentStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Waiting)
    }

    pub fn from_status_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "working" | "running" | "in_progress" | "started" | "active" => Some(Self::Running),
            "waiting" | "asleep" | "idle" | "queued" | "pending" => Some(Self::Waiting),
            "completed" | "done" | "finished" | "stopped" => Some(Self::Completed),
            "failed" | "error" | "crashed" => Some(Self::Failed),
            "killed" | "terminated" | "cancelled" | "canceled" => Some(Self::Killed),
            _ => None,
        }
    }
}

/// Metadata tracked for a spawned subagent (`invoke_subagent`, `swarm`, `Agent`, `Task`, etc.)
/// so the user can monitor live progress in the chat corner dock and open child sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentItem {
    pub tool_call_id: String,
    pub child_session_id: Option<String>,
    pub parent_session_id: String,
    pub role: String,
    pub roster_name: Option<String>,
    pub type_name: Option<String>,
    pub model: Option<String>,
    pub prompt_preview: Option<String>,
    pub output_preview: Option<String>,
    pub is_swarm: bool,
    pub status: SubagentStatus,
}

/// Metadata tracked per open or historical session in the sidebar and window controller.
#[derive(Debug, Clone)]
pub struct SessionSummaryItem {
    pub session_id: String,
    pub cwd: PathBuf,
    pub title: String,
    pub has_custom_title: bool,
    pub updated_at: Option<String>,
    pub status: SessionStatus,
    pub unread_done: bool,
    /// `true` when a background turn failed and the user has not opened the session since.
    pub unread_error: bool,
    pub pinned: bool,
    /// `true` once the session is active/loaded in ACP (false for lazy items from `session/list`).
    pub is_loaded: bool,
    /// `true` while `session/load` is replaying historical chunks.
    pub is_loading: bool,
    /// Parent session ID when this session was opened as a spawned subagent conversation.
    pub parent_session_id: Option<String>,
    pub subagent_role: Option<String>,
    pub usage: SessionUsageStats,
    pub modes: Option<SessionModesState>,
    pub config_options: Vec<SessionConfigOption>,
    pub todos: Vec<TodoItem>,
    pub subagents: Vec<SubagentItem>,
    pub swarm_title: Option<String>,
}

impl SessionSummaryItem {
    pub fn new(
        session_id: String,
        cwd: PathBuf,
        modes: Option<SessionModesState>,
        config_options: Vec<SessionConfigOption>,
    ) -> Self {
        Self {
            session_id,
            cwd: normalize_dir_path(&cwd),
            title: i18n::t("common.session.new_chat").to_string(),
            has_custom_title: false,
            updated_at: Some(current_unix_iso()),
            status: SessionStatus::Idle,
            unread_done: false,
            unread_error: false,
            pinned: false,
            is_loaded: true,
            is_loading: false,
            parent_session_id: None,
            subagent_role: None,
            usage: SessionUsageStats::default(),
            modes,
            config_options,
            todos: Vec::new(),
            subagents: Vec::new(),
            swarm_title: None,
        }
    }

    pub fn from_history(
        session_id: String,
        cwd: PathBuf,
        title: Option<String>,
        updated_at: Option<String>,
    ) -> Self {
        let clean_title = title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let has_custom_title = clean_title.is_some();
        Self {
            session_id,
            cwd: normalize_dir_path(&cwd),
            title: clean_title.unwrap_or_else(|| i18n::t("common.session.previous_chat").to_string()),
            has_custom_title,
            updated_at,
            status: SessionStatus::Idle,
            unread_done: false,
            unread_error: false,
            pinned: false,
            is_loaded: false,
            is_loading: false,
            parent_session_id: None,
            subagent_role: None,
            usage: SessionUsageStats::default(),
            modes: None,
            config_options: Vec::new(),
            todos: Vec::new(),
            subagents: Vec::new(),
            swarm_title: None,
        }
    }

    pub fn from_subagent(
        session_id: String,
        parent_session_id: String,
        role: String,
        cwd: PathBuf,
    ) -> Self {
        Self {
            session_id,
            cwd: normalize_dir_path(&cwd),
            title: format!("↳ {role}"),
            has_custom_title: true,
            updated_at: Some(current_unix_iso()),
            status: SessionStatus::Idle,
            unread_done: false,
            unread_error: false,
            pinned: false,
            is_loaded: false,
            is_loading: false,
            parent_session_id: Some(parent_session_id),
            subagent_role: Some(role),
            usage: SessionUsageStats::default(),
            modes: None,
            config_options: Vec::new(),
            todos: Vec::new(),
            subagents: Vec::new(),
            swarm_title: None,
        }
    }

    pub fn touch_updated_now(&mut self) {
        self.updated_at = Some(current_unix_iso());
    }

    pub fn relative_time_label(&self) -> Option<String> {
        let ts = self.updated_at.as_deref()?;
        format_relative_iso(ts)
    }

    pub fn maybe_set_title_from_prompt(&mut self, prompt: &str) -> bool {
        if self.has_custom_title {
            return false;
        }
        let collapsed: String = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            return false;
        }
        self.title = truncate_chars(&collapsed, 44);
        self.has_custom_title = true;
        true
    }
}
