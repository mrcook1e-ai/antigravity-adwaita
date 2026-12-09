use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use agy_acp::{ProxyConfig, SessionConfigOption, SessionModesState, TokenUsage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Sandbox execution policy for `agy acp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    /// Run with `--sandbox` (recommended safe default).
    #[default]
    Enabled,
    /// Run without `--sandbox`, still asking for permissions normally.
    Disabled,
    /// Run without `--sandbox` and with `--dangerously-skip-permissions`.
    UnrestrictedAutoApprove,
}

impl SandboxMode {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Enabled => 0,
            Self::Disabled => 1,
            Self::UnrestrictedAutoApprove => 2,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Disabled,
            2 => Self::UnrestrictedAutoApprove,
            _ => Self::Enabled,
        }
    }

    pub fn uses_sandbox_flag(self) -> bool {
        matches!(self, Self::Enabled)
    }

    pub fn skips_permissions(self) -> bool {
        matches!(self, Self::UnrestrictedAutoApprove)
    }
}

/// Application color scheme preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSchemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ColorSchemePref {
    pub fn to_index(self) -> u32 {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Light,
            2 => Self::Dark,
            _ => Self::System,
        }
    }
}

/// Chat column max width preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatWidthPref {
    Compact,
    #[default]
    Standard,
    Wide,
}

impl ChatWidthPref {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Compact => 0,
            Self::Standard => 1,
            Self::Wide => 2,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            0 => Self::Compact,
            2 => Self::Wide,
            _ => Self::Standard,
        }
    }

    pub fn max_pixels(self) -> i32 {
        match self {
            Self::Compact => 680,
            Self::Standard => 760,
            Self::Wide => 920,
        }
    }
}

/// Composer send keybinding preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendKeyPref {
    #[default]
    Enter,
    CtrlEnter,
}

impl SendKeyPref {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Enter => 0,
            Self::CtrlEnter => 1,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::CtrlEnter,
            _ => Self::Enter,
        }
    }
}

/// Automatic account quota polling cadence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaPollPref {
    Min2,
    #[default]
    Min5,
    Min10,
    Min30,
    Manual,
}

impl QuotaPollPref {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Min2 => 0,
            Self::Min5 => 1,
            Self::Min10 => 2,
            Self::Min30 => 3,
            Self::Manual => 4,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            0 => Self::Min2,
            2 => Self::Min10,
            3 => Self::Min30,
            4 => Self::Manual,
            _ => Self::Min5,
        }
    }

    pub fn interval_secs(self) -> Option<u64> {
        match self {
            Self::Min2 => Some(120),
            Self::Min5 => Some(300),
            Self::Min10 => Some(600),
            Self::Min30 => Some(1800),
            Self::Manual => None,
        }
    }
}

/// Active ACP backend server profile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpProfileKind {
    #[default]
    Antigravity,
    OpenCode,
    Custom,
}

impl AcpProfileKind {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Antigravity => 0,
            Self::OpenCode => 1,
            Self::Custom => 2,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::OpenCode,
            2 => Self::Custom,
            _ => Self::Antigravity,
        }
    }
}

/// Modular sections available inside the right auxiliary workspace sidebar.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum RightModuleId {
    #[default]
    Preview,
    Files,
    Objects,
    Git,
    Agent,
    Terminal,
}

impl RightModuleId {
    pub const ALL: [Self; 6] = [
        Self::Preview,
        Self::Files,
        Self::Git,
        Self::Agent,
        Self::Objects,
        Self::Terminal,
    ];

    /// Primary workspace tabs shown in the top switcher bar (Terminal lives in its own drawer).
    pub const PRIMARY: [Self; 5] = [
        Self::Preview,
        Self::Files,
        Self::Git,
        Self::Agent,
        Self::Objects,
    ];

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Terminal)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Preview => "Просмотр",
            Self::Files => "Файлы",
            Self::Objects => "Объекты",
            Self::Git => "Git",
            Self::Agent => "Агент",
            Self::Terminal => "Терминал",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Preview => "agy-preview-symbolic",
            Self::Files => "agy-files-symbolic",
            Self::Objects => "agy-objects-symbolic",
            Self::Git => "agy-git-branch-symbolic",
            Self::Agent => "agy-subagent-symbolic",
            Self::Terminal => "agy-terminal-symbolic",
        }
    }
}

/// Top-level layout mode for the right workspace sidebar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightPaneMode {
    /// IDE workspace: single focused primary module on top + independent Terminal drawer at bottom.
    #[default]
    Workspace,
    /// Multi-panel vertical stack with collapsible cards and draggable `gtk::Paned` splitters.
    Stacked,
}

/// Persisted layout configuration for the right workspace sidebar (`PreviewPane`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RightPaneLayout {
    #[serde(default)]
    pub mode: RightPaneMode,
    #[serde(default)]
    pub active_module: RightModuleId,
    #[serde(default)]
    pub terminal_drawer_open: bool,
    /// Saved vertical `gtk::Paned` position (height of primary zone above Terminal drawer).
    #[serde(default)]
    pub terminal_drawer_position: Option<i32>,
    #[serde(default = "default_module_order")]
    pub module_order: Vec<RightModuleId>,
    #[serde(default)]
    pub hidden_modules: Vec<RightModuleId>,
    #[serde(default = "default_collapsed_modules")]
    pub collapsed_modules: Vec<RightModuleId>,
    #[serde(default = "default_width_fraction")]
    pub width_fraction_x1000: u16,
    /// Saved vertical `gtk::Paned` positions (pixels) in `Stacked` mode, keyed by the top module.
    #[serde(default)]
    pub paned_positions: BTreeMap<RightModuleId, i32>,
}

fn default_module_order() -> Vec<RightModuleId> {
    RightModuleId::ALL.to_vec()
}

fn default_collapsed_modules() -> Vec<RightModuleId> {
    vec![
        RightModuleId::Files,
        RightModuleId::Git,
        RightModuleId::Objects,
        RightModuleId::Terminal,
    ]
}

fn default_width_fraction() -> u16 {
    380
}

impl Default for RightPaneLayout {
    fn default() -> Self {
        Self {
            mode: RightPaneMode::Workspace,
            active_module: RightModuleId::Preview,
            terminal_drawer_open: false,
            terminal_drawer_position: None,
            module_order: default_module_order(),
            hidden_modules: Vec::new(),
            collapsed_modules: default_collapsed_modules(),
            width_fraction_x1000: default_width_fraction(),
            paned_positions: BTreeMap::new(),
        }
    }
}

impl RightPaneLayout {
    pub const PANED_MIN_POSITION: i32 = 80;
    pub const PANED_MAX_POSITION: i32 = 2400;
    pub const TERMINAL_MIN_HEIGHT: i32 = 140;

    pub fn is_stacked(&self) -> bool {
        self.mode == RightPaneMode::Stacked
    }

    /// Ensures `module_order` contains every module exactly once, clamps persisted geometry,
    /// and keeps at least one primary module visible.
    pub fn normalized(&self) -> Self {
        let mut order = Vec::with_capacity(RightModuleId::ALL.len());
        for m in &self.module_order {
            if !order.contains(m) {
                order.push(*m);
            }
        }
        for m in RightModuleId::ALL {
            if !order.contains(&m) {
                order.push(m);
            }
        }

        let mut hidden = self.hidden_modules.clone();
        let has_visible_primary = order
            .iter()
            .any(|m| !m.is_terminal() && !hidden.contains(m));
        if !has_visible_primary {
            hidden.retain(|m| *m != RightModuleId::Preview);
        }

        let paned_positions = self
            .paned_positions
            .iter()
            .filter_map(|(&id, &pos)| {
                (pos > 0).then_some((
                    id,
                    pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION),
                ))
            })
            .collect();

        let terminal_drawer_position = self
            .terminal_drawer_position
            .filter(|&pos| pos > 0)
            .map(|pos| pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION));

        let mut out = Self {
            mode: self.mode,
            active_module: self.active_module,
            terminal_drawer_open: self.terminal_drawer_open,
            terminal_drawer_position,
            module_order: order,
            hidden_modules: hidden,
            collapsed_modules: self.collapsed_modules.clone(),
            width_fraction_x1000: self.width_fraction_x1000.clamp(200, 720),
            paned_positions,
        };
        out.active_module = out.resolved_primary_module();
        out
    }

    /// Visible non-terminal modules in configured order.
    pub fn visible_primary_modules(&self) -> Vec<RightModuleId> {
        let vis: Vec<RightModuleId> = self
            .module_order
            .iter()
            .copied()
            .filter(|m| !m.is_terminal() && !self.hidden_modules.contains(m))
            .collect();
        if vis.is_empty() {
            vec![RightModuleId::Preview]
        } else {
            vis
        }
    }

    /// Resolves the active primary module (never `Terminal`, always visible).
    pub fn resolved_primary_module(&self) -> RightModuleId {
        let visible = self.visible_primary_modules();
        if !self.active_module.is_terminal() && visible.contains(&self.active_module) {
            self.active_module
        } else {
            visible[0]
        }
    }

    pub fn paned_position(&self, id: RightModuleId) -> Option<i32> {
        self.paned_positions
            .get(&id)
            .copied()
            .filter(|&pos| pos > 0)
            .map(|pos| pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION))
    }

    /// Updates a `Stacked`-mode splitter position in pixels; returns `true` if changed.
    pub fn set_paned_position(&mut self, id: RightModuleId, pos: i32) -> bool {
        if pos <= 0 {
            return false;
        }
        let clamped = pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION);
        match self.paned_positions.get(&id).copied() {
            Some(prev) if prev == clamped => false,
            _ => {
                self.paned_positions.insert(id, clamped);
                true
            }
        }
    }

    /// Updates the `Workspace`-mode Primary ↔ Terminal splitter position; returns `true` if changed.
    pub fn set_terminal_drawer_position(&mut self, pos: i32) -> bool {
        if pos <= 0 {
            return false;
        }
        let clamped = pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION);
        if self.terminal_drawer_position == Some(clamped) {
            return false;
        }
        self.terminal_drawer_position = Some(clamped);
        true
    }

    /// Computes the vertical split position for Primary ↔ Terminal Drawer given `total_height`.
    pub fn resolved_terminal_split(&self, total_height: i32) -> i32 {
        let min_top = Self::PANED_MIN_POSITION.max(120);
        let max_top = (total_height - Self::TERMINAL_MIN_HEIGHT).max(min_top);
        let raw = self
            .terminal_drawer_position
            .unwrap_or_else(|| ((total_height as f64) * 0.64).round() as i32);
        raw.clamp(min_top, max_top)
    }

    /// For each splitter between `entries[i]` and `entries[i+1..]` (in top-to-bottom order),
    /// returns `Some(entries[i].0)` iff the splitter separates two expanded regions (top is
    /// expanded AND at least one module below is expanded), otherwise `None`.
    pub fn active_paned_splitter_keys(
        entries: &[(RightModuleId, bool)],
    ) -> Vec<Option<RightModuleId>> {
        if entries.len() < 2 {
            return Vec::new();
        }
        let mut keys = Vec::with_capacity(entries.len() - 1);
        for i in 0..entries.len() - 1 {
            let (top_id, top_collapsed) = entries[i];
            let has_expanded_below = entries[i + 1..].iter().any(|&(_, collapsed)| !collapsed);
            if !top_collapsed && has_expanded_below {
                keys.push(Some(top_id));
            } else {
                keys.push(None);
            }
        }
        keys
    }
}

/// Persisted user settings stored in `~/.config/agy-adwaita/config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub acp_profile: AcpProfileKind,
    #[serde(default)]
    pub custom_acp_command: Option<String>,
    #[serde(default)]
    pub sandbox_mode: SandboxMode,
    #[serde(default = "default_true")]
    pub process_per_session: bool,
    #[serde(default)]
    pub disable_telemetry: bool,
    #[serde(default = "default_true")]
    pub include_default_customizations: bool,
    #[serde(default)]
    pub additional_dirs: Vec<String>,
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default = "detect_default_proxy_config")]
    pub proxy: ProxyConfig,
    #[serde(default)]
    pub color_scheme: ColorSchemePref,
    #[serde(default)]
    pub chat_width: ChatWidthPref,
    #[serde(default = "default_true")]
    pub smooth_streaming: bool,
    #[serde(default = "default_true")]
    pub show_thinking: bool,
    #[serde(default)]
    pub code_line_numbers: bool,
    #[serde(default)]
    pub send_key: SendKeyPref,
    #[serde(default = "default_true")]
    pub show_tray_indicator: bool,
    #[serde(default = "default_true")]
    pub desktop_notifications: bool,
    #[serde(default)]
    pub quota_poll: QuotaPollPref,
    #[serde(default)]
    pub wire_log_enabled: bool,
    #[serde(default)]
    pub right_pane: RightPaneLayout,
    #[serde(default)]
    pub window_width: Option<i32>,
    #[serde(default)]
    pub window_height: Option<i32>,
    #[serde(default)]
    pub window_maximized: bool,
    #[serde(default)]
    pub last_active_session_id: Option<String>,
}

fn default_true() -> bool {
    true
}

impl AppSettings {
    pub const DEFAULT_WINDOW_WIDTH: i32 = 1160;
    pub const DEFAULT_WINDOW_HEIGHT: i32 = 760;

    /// Returns persisted window dimensions clamped to safe desktop bounds.
    pub fn resolved_window_size(&self) -> (i32, i32) {
        let w = self
            .window_width
            .unwrap_or(Self::DEFAULT_WINDOW_WIDTH)
            .clamp(520, 3840);
        let h = self
            .window_height
            .unwrap_or(Self::DEFAULT_WINDOW_HEIGHT)
            .clamp(480, 2160);
        (w, h)
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            acp_profile: AcpProfileKind::Antigravity,
            custom_acp_command: None,
            sandbox_mode: SandboxMode::Enabled,
            process_per_session: true,
            disable_telemetry: false,
            include_default_customizations: true,
            additional_dirs: Vec::new(),
            agent_name: None,
            proxy: detect_default_proxy_config(),
            color_scheme: ColorSchemePref::System,
            chat_width: ChatWidthPref::Standard,
            smooth_streaming: true,
            show_thinking: true,
            code_line_numbers: false,
            send_key: SendKeyPref::Enter,
            show_tray_indicator: true,
            desktop_notifications: true,
            quota_poll: QuotaPollPref::Min5,
            wire_log_enabled: false,
            right_pane: RightPaneLayout::default(),
            window_width: None,
            window_height: None,
            window_maximized: false,
            last_active_session_id: None,
        }
    }
}

pub fn default_wire_log_path() -> PathBuf {
    std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("agy-adwaita")
        .join("wire.jsonl")
}

/// Global `agy` CLI `toolPermission` setting in `~/.gemini/antigravity-cli/settings.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToolPermissionPolicy {
    #[default]
    RequestReview,
    ProceedInSandbox,
    Strict,
    AlwaysProceed,
}

impl ToolPermissionPolicy {
    pub fn to_index(self) -> u32 {
        match self {
            Self::RequestReview => 0,
            Self::ProceedInSandbox => 1,
            Self::Strict => 2,
            Self::AlwaysProceed => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::ProceedInSandbox,
            2 => Self::Strict,
            3 => Self::AlwaysProceed,
            _ => Self::RequestReview,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RequestReview => "request-review",
            Self::ProceedInSandbox => "proceed-in-sandbox",
            Self::Strict => "strict",
            Self::AlwaysProceed => "always-proceed",
        }
    }

    pub fn from_str_value(s: &str) -> Self {
        match s.trim() {
            "proceed-in-sandbox" => Self::ProceedInSandbox,
            "strict" => Self::Strict,
            "always-proceed" => Self::AlwaysProceed,
            _ => Self::RequestReview,
        }
    }
}

/// Global `agy` CLI `agentMode` setting in `~/.gemini/antigravity-cli/settings.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AgentModePolicy {
    #[default]
    Default,
    Auto,
    AcceptEdits,
    Plan,
}

impl AgentModePolicy {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::Auto => 1,
            Self::AcceptEdits => 2,
            Self::Plan => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Auto,
            2 => Self::AcceptEdits,
            3 => Self::Plan,
            _ => Self::Default,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Auto => "auto",
            Self::AcceptEdits => "accept-edits",
            Self::Plan => "plan",
        }
    }

    pub fn from_str_value(s: &str) -> Self {
        match s.trim() {
            "auto" => Self::Auto,
            "accept-edits" => Self::AcceptEdits,
            "plan" => Self::Plan,
            _ => Self::Default,
        }
    }
}

/// Default reasoning effort level (`effort` in `settings.json` / `--effort`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EffortPolicy {
    #[default]
    Default,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl EffortPolicy {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::XHigh => 4,
            Self::Max => 5,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Low,
            2 => Self::Medium,
            3 => Self::High,
            4 => Self::XHigh,
            5 => Self::Max,
            _ => Self::Default,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    pub fn from_str_value(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" => Self::XHigh,
            "max" => Self::Max,
            _ => Self::Default,
        }
    }
}

/// Model inference provider (`modelProvider` in `settings.json`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ModelProviderPolicy {
    #[default]
    Default,
    Google,
    GeminiApiKey,
    Vertex,
}

impl ModelProviderPolicy {
    pub fn to_index(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::Google => 1,
            Self::GeminiApiKey => 2,
            Self::Vertex => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Google,
            2 => Self::GeminiApiKey,
            3 => Self::Vertex,
            _ => Self::Default,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Google => "google",
            Self::GeminiApiKey => "gemini",
            Self::Vertex => "vertex",
        }
    }

    pub fn from_str_value(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "google" => Self::Google,
            "gemini" => Self::GeminiApiKey,
            "vertex" => Self::Vertex,
            _ => Self::Default,
        }
    }
}

/// Safe, unknown-key-preserving editor for Antigravity CLI `~/.gemini/antigravity-cli/settings.json`.
#[derive(Debug, Clone, Default)]
pub struct AgyCliSettings {
    pub enable_terminal_sandbox: bool,
    pub tool_permission: ToolPermissionPolicy,
    pub agent_mode: AgentModePolicy,
    pub allow_non_workspace_access: bool,
    pub model: Option<String>,
    pub effort: EffortPolicy,
    pub model_provider: ModelProviderPolicy,
    pub cli_color_scheme: Option<String>,
    pub gcp_project: Option<String>,
    pub gcp_location: Option<String>,
    pub status_line_enabled: bool,
    pub status_line_command: Option<String>,
    pub title_enabled: bool,
    pub title_command: Option<String>,
    pub permissions_allow: Vec<String>,
    pub permissions_ask: Vec<String>,
    pub permissions_deny: Vec<String>,
    pub show_thinking: bool,
    pub notifications: bool,
    /// Preserved raw JSON object so unmanaged keys (`$schema`, custom hooks/fields, etc.)
    /// are never lost on save.
    raw: Map<String, Value>,
}

impl AgyCliSettings {
    pub fn settings_path() -> Option<PathBuf> {
        std::env::var("HOME")
            .ok()
            .filter(|h| !h.trim().is_empty())
            .map(|h| {
                PathBuf::from(h)
                    .join(".gemini")
                    .join("antigravity-cli")
                    .join("settings.json")
            })
    }

    pub fn load() -> Self {
        let Some(path) = Self::settings_path() else {
            return Self::defaults_with_empty_raw();
        };
        let Ok(content) = std::fs::read_to_string(&path) else {
            return Self::defaults_with_empty_raw();
        };
        Self::from_json_str(&content)
    }

    pub fn defaults_with_empty_raw() -> Self {
        Self {
            enable_terminal_sandbox: true,
            tool_permission: ToolPermissionPolicy::RequestReview,
            agent_mode: AgentModePolicy::Default,
            allow_non_workspace_access: false,
            model: None,
            effort: EffortPolicy::Default,
            model_provider: ModelProviderPolicy::Default,
            cli_color_scheme: None,
            gcp_project: None,
            gcp_location: None,
            status_line_enabled: false,
            status_line_command: None,
            title_enabled: false,
            title_command: None,
            permissions_allow: Vec::new(),
            permissions_ask: Vec::new(),
            permissions_deny: Vec::new(),
            show_thinking: false,
            notifications: false,
            raw: Map::new(),
        }
    }

    pub fn from_json_str(content: &str) -> Self {
        let raw = serde_json::from_str::<Value>(content)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();

        let opt_str = |obj: &Map<String, Value>, key: &str| -> Option<String> {
            obj.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };

        let enable_terminal_sandbox = raw
            .get("enableTerminalSandbox")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let tool_permission = raw
            .get("toolPermission")
            .and_then(Value::as_str)
            .map(ToolPermissionPolicy::from_str_value)
            .unwrap_or_default();
        let agent_mode = raw
            .get("agentMode")
            .and_then(Value::as_str)
            .map(AgentModePolicy::from_str_value)
            .unwrap_or_default();
        let allow_non_workspace_access = raw
            .get("allowNonWorkspaceAccess")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let model = opt_str(&raw, "model");
        let effort = raw
            .get("effort")
            .and_then(Value::as_str)
            .map(EffortPolicy::from_str_value)
            .unwrap_or_default();
        let model_provider = raw
            .get("modelProvider")
            .and_then(Value::as_str)
            .map(ModelProviderPolicy::from_str_value)
            .unwrap_or_default();
        let cli_color_scheme = opt_str(&raw, "colorScheme");

        let gcp = raw.get("gcp").and_then(Value::as_object);
        let gcp_project = gcp.and_then(|g| opt_str(g, "project"));
        let gcp_location = gcp.and_then(|g| opt_str(g, "location"));

        let status_line = raw.get("statusLine").and_then(Value::as_object);
        let status_line_enabled = status_line
            .and_then(|s| s.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let status_line_command = status_line.and_then(|s| opt_str(s, "command"));

        let title_obj = raw.get("title").and_then(Value::as_object);
        let title_enabled = title_obj
            .and_then(|s| s.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let title_command = title_obj.and_then(|s| opt_str(s, "command"));

        let show_thinking = raw
            .get("showThinking")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let notifications = raw
            .get("notifications")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let perms = raw.get("permissions").and_then(Value::as_object);
        let extract_list = |key: &str| -> Vec<String> {
            perms
                .and_then(|p| p.get(key))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };

        Self {
            enable_terminal_sandbox,
            tool_permission,
            agent_mode,
            allow_non_workspace_access,
            model,
            effort,
            model_provider,
            cli_color_scheme,
            gcp_project,
            gcp_location,
            status_line_enabled,
            status_line_command,
            title_enabled,
            title_command,
            permissions_allow: extract_list("allow"),
            permissions_ask: extract_list("ask"),
            permissions_deny: extract_list("deny"),
            show_thinking,
            notifications,
            raw,
        }
    }

    pub fn to_json_value(&self) -> Value {
        let mut map = self.raw.clone();

        map.insert(
            "enableTerminalSandbox".to_string(),
            Value::Bool(self.enable_terminal_sandbox),
        );
        map.insert(
            "toolPermission".to_string(),
            Value::String(self.tool_permission.as_str().to_string()),
        );
        set_or_remove_opt_str(&mut map, "agentMode", non_empty(self.agent_mode.as_str()));
        set_or_remove_opt_str(&mut map, "model", self.model.as_deref());
        set_or_remove_opt_str(&mut map, "effort", non_empty(self.effort.as_str()));
        set_or_remove_opt_str(
            &mut map,
            "modelProvider",
            non_empty(self.model_provider.as_str()),
        );
        set_or_remove_opt_str(&mut map, "colorScheme", self.cli_color_scheme.as_deref());

        if self.allow_non_workspace_access {
            map.insert("allowNonWorkspaceAccess".to_string(), Value::Bool(true));
        } else {
            map.remove("allowNonWorkspaceAccess");
        }
        if self.show_thinking {
            map.insert("showThinking".to_string(), Value::Bool(true));
        } else {
            map.remove("showThinking");
        }
        if self.notifications {
            map.insert("notifications".to_string(), Value::Bool(true));
        } else {
            map.remove("notifications");
        }

        // Nested `gcp` object
        let mut gcp_obj = map
            .get("gcp")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        set_or_remove_opt_str(&mut gcp_obj, "project", self.gcp_project.as_deref());
        set_or_remove_opt_str(&mut gcp_obj, "location", self.gcp_location.as_deref());
        if gcp_obj.is_empty() {
            map.remove("gcp");
        } else {
            map.insert("gcp".to_string(), Value::Object(gcp_obj));
        }

        // Nested `statusLine` object (preserve existing keys like `padding`/`type`)
        let had_status_line = map.contains_key("statusLine");
        if had_status_line || self.status_line_enabled || self.status_line_command.is_some() {
            let mut sl = map
                .get("statusLine")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            sl.insert("enabled".to_string(), Value::Bool(self.status_line_enabled));
            if let Some(cmd) = self
                .status_line_command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                sl.entry("type".to_string())
                    .or_insert_with(|| Value::String("command".to_string()));
                sl.insert("command".to_string(), Value::String(cmd.to_string()));
            } else {
                sl.remove("command");
            }
            if !self.status_line_enabled && sl.get("command").is_none() && !had_status_line {
                map.remove("statusLine");
            } else {
                map.insert("statusLine".to_string(), Value::Object(sl));
            }
        }

        // Nested `title` object
        let had_title = map.contains_key("title");
        if had_title || self.title_enabled || self.title_command.is_some() {
            let mut tl = map
                .get("title")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            tl.insert("enabled".to_string(), Value::Bool(self.title_enabled));
            if let Some(cmd) = self
                .title_command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                tl.entry("type".to_string())
                    .or_insert_with(|| Value::String("command".to_string()));
                tl.insert("command".to_string(), Value::String(cmd.to_string()));
            } else {
                tl.remove("command");
            }
            if !self.title_enabled && tl.get("command").is_none() && !had_title {
                map.remove("title");
            } else {
                map.insert("title".to_string(), Value::Object(tl));
            }
        }

        let mut perms_obj = map
            .get("permissions")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        set_or_remove_str_array(&mut perms_obj, "allow", &self.permissions_allow);
        set_or_remove_str_array(&mut perms_obj, "ask", &self.permissions_ask);
        set_or_remove_str_array(&mut perms_obj, "deny", &self.permissions_deny);
        if perms_obj.is_empty() {
            map.remove("permissions");
        } else {
            map.insert("permissions".to_string(), Value::Object(perms_obj));
        }

        Value::Object(map)
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::settings_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let content =
            serde_json::to_string_pretty(&self.to_json_value()).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, content)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}

fn non_empty(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t) }
}

fn set_or_remove_opt_str(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => {
            map.insert(key.to_string(), Value::String(v.to_string()));
        }
        None => {
            map.remove(key);
        }
    }
}

fn set_or_remove_str_array(map: &mut Map<String, Value>, key: &str, items: &[String]) {
    let cleaned: Vec<Value> = items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| Value::String(s.to_string()))
        .collect();
    if cleaned.is_empty() {
        map.remove(key);
    } else {
        map.insert(key.to_string(), Value::Array(cleaned));
    }
}

pub fn parse_comma_list(raw: &str) -> Vec<String> {
    raw.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn format_comma_list(items: &[String]) -> String {
    items.join(", ")
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        let base = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".config"))
            })?;
        Some(base.join("agy-adwaita").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let content = serde_json::to_string_pretty(self)
            .map_err(std::io::Error::other)?;
        std::fs::write(&tmp, content)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}

/// Single saved workspace/project folder shown in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    pub path: PathBuf,
    #[serde(default)]
    pub collapsed: bool,
}

/// Persistent multi-project store saved atomically to `~/.config/agy-adwaita/workspaces.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceStore {
    #[serde(default)]
    pub active_workspace: Option<PathBuf>,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceEntry>,
    #[serde(default)]
    pub hidden_sessions: Vec<String>,
    #[serde(default)]
    pub pinned_sessions: Vec<String>,
    #[serde(default)]
    pub custom_titles: HashMap<String, String>,
    #[serde(skip)]
    storage_path: Option<PathBuf>,
}

impl WorkspaceStore {
    pub fn store_path() -> Option<PathBuf> {
        let base = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".config"))
            })?;
        Some(base.join("agy-adwaita").join("workspaces.json"))
    }

    pub fn load(initial_cwd: &Path, explicit_cwd: bool) -> Self {
        let storage_path = Self::store_path();
        let mut store = storage_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default();
        store.storage_path = storage_path;

        // Normalize and deduplicate existing entries while keeping only existing dirs
        let mut seen = Vec::<PathBuf>::new();
        store.workspaces.retain(|entry| {
            let norm = normalize_dir_path(&entry.path);
            if !norm.is_dir() || seen.iter().any(|p| p == &norm) {
                return false;
            }
            seen.push(norm);
            true
        });
        for entry in &mut store.workspaces {
            entry.path = normalize_dir_path(&entry.path);
        }

        let norm_initial = normalize_dir_path(initial_cwd);
        let is_home_dir = std::env::var("HOME")
            .ok()
            .map(|h| normalize_dir_path(&PathBuf::from(h)) == norm_initial)
            .unwrap_or(false);
        let should_register_initial = norm_initial.is_dir()
            && !store.workspaces.iter().any(|w| w.path == norm_initial)
            && (explicit_cwd || store.workspaces.is_empty() || !is_home_dir);
        if should_register_initial {
            store.workspaces.push(WorkspaceEntry {
                path: norm_initial.clone(),
                collapsed: false,
            });
        }

        if explicit_cwd && norm_initial.is_dir() {
            store.active_workspace = Some(norm_initial);
        } else {
            let valid_active = store
                .active_workspace
                .as_deref()
                .map(normalize_dir_path)
                .filter(|p| store.workspaces.iter().any(|w| w.path == *p));
            store.active_workspace = valid_active.or_else(|| {
                if store.workspaces.iter().any(|w| w.path == norm_initial) {
                    Some(norm_initial)
                } else {
                    store.workspaces.first().map(|w| w.path.clone())
                }
            });
        }

        let _ = store.save();
        store
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let content = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, content)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn active_path(&self, fallback: &Path) -> PathBuf {
        self.active_workspace
            .clone()
            .or_else(|| self.workspaces.first().map(|w| w.path.clone()))
            .unwrap_or_else(|| normalize_dir_path(fallback))
    }

    /// Adds `path` if not already present, selects it as active, and persists to disk.
    /// Returns `(normalized_path, was_newly_added)`.
    pub fn add_or_select(&mut self, path: PathBuf) -> (PathBuf, bool) {
        let norm = normalize_dir_path(&path);
        let added = if !self.workspaces.iter().any(|w| w.path == norm) {
            self.workspaces.push(WorkspaceEntry {
                path: norm.clone(),
                collapsed: false,
            });
            true
        } else {
            false
        };
        self.active_workspace = Some(norm.clone());
        let _ = self.save();
        (norm, added)
    }

    /// Removes `path` from the saved list (keeping at least one if another exists).
    pub fn remove(&mut self, path: &Path) -> Option<PathBuf> {
        let norm = normalize_dir_path(path);
        self.workspaces.retain(|w| w.path != norm);
        if self.active_workspace.as_deref() == Some(norm.as_path()) {
            self.active_workspace = self.workspaces.first().map(|w| w.path.clone());
        }
        let _ = self.save();
        self.active_workspace.clone()
    }

    pub fn set_collapsed(&mut self, path: &Path, collapsed: bool) {
        let norm = normalize_dir_path(path);
        if let Some(entry) = self.workspaces.iter_mut().find(|w| w.path == norm) {
            entry.collapsed = collapsed;
            let _ = self.save();
        }
    }

    pub fn contains(&self, path: &Path) -> bool {
        let norm = normalize_dir_path(path);
        self.workspaces.iter().any(|w| w.path == norm)
    }

    pub fn is_session_hidden(&self, session_id: &str) -> bool {
        self.hidden_sessions.iter().any(|id| id == session_id)
    }

    pub fn hide_session(&mut self, session_id: &str) {
        if !self.is_session_hidden(session_id) {
            self.hidden_sessions.push(session_id.to_string());
            if self.hidden_sessions.len() > 256 {
                let overflow = self.hidden_sessions.len() - 256;
                self.hidden_sessions.drain(0..overflow);
            }
            let _ = self.save();
        }
    }

    pub fn clear_hidden_sessions(&mut self) -> usize {
        let count = self.hidden_sessions.len();
        self.hidden_sessions.clear();
        let _ = self.save();
        count
    }

    pub fn is_session_pinned(&self, session_id: &str) -> bool {
        self.pinned_sessions.iter().any(|id| id == session_id)
    }

    pub fn toggle_pin_session(&mut self, session_id: &str) -> bool {
        let pinned = if let Some(pos) = self.pinned_sessions.iter().position(|id| id == session_id) {
            self.pinned_sessions.remove(pos);
            false
        } else {
            self.pinned_sessions.push(session_id.to_string());
            true
        };
        let _ = self.save();
        pinned
    }

    pub fn custom_title(&self, session_id: &str) -> Option<&str> {
        self.custom_titles.get(session_id).map(String::as_str)
    }

    pub fn set_custom_title(&mut self, session_id: &str, title: String) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            self.custom_titles.remove(session_id);
        } else {
            self.custom_titles
                .insert(session_id.to_string(), trimmed.to_string());
        }
        let _ = self.save();
    }
}

pub fn normalize_dir_path(path: &Path) -> PathBuf {
    let expanded = if let Some(raw) = path.to_str() {
        if raw == "~" || raw.starts_with("~/") {
            if let Ok(home) = std::env::var("HOME") {
                let tail = raw.strip_prefix("~/").unwrap_or("");
                if tail.is_empty() {
                    PathBuf::from(home)
                } else {
                    PathBuf::from(home).join(tail)
                }
            } else {
                path.to_path_buf()
            }
        } else {
            path.to_path_buf()
        }
    } else {
        path.to_path_buf()
    };
    std::fs::canonicalize(&expanded).unwrap_or(expanded)
}

/// Finds the best matching workspace for `session_cwd` (exact match first, then deepest parent dir).
/// Never treats `$HOME` itself as a wildcard prefix for unrelated subdirectories.
pub fn match_workspace_for_cwd<'a>(
    session_cwd: &Path,
    workspaces: impl IntoIterator<Item = &'a PathBuf>,
) -> Option<PathBuf> {
    let norm = normalize_dir_path(session_cwd);
    let home_dir = std::env::var("HOME")
        .ok()
        .map(|h| normalize_dir_path(&PathBuf::from(h)));
    let mut best: Option<PathBuf> = None;
    let mut best_len = 0usize;
    for ws in workspaces {
        if norm == *ws {
            return Some(ws.clone());
        }
        if home_dir.as_deref() == Some(ws.as_path()) {
            continue;
        }
        if norm.starts_with(ws) {
            let len = ws.as_os_str().len();
            if len > best_len {
                best_len = len;
                best = Some(ws.clone());
            }
        }
    }
    best
}

/// Startup configuration merged from persisted [`AppSettings`] + CLI flag overrides.
#[derive(Debug, Clone)]
pub struct LaunchConfig {
    pub use_mock: bool,
    pub settings: AppSettings,
    pub initial_cwd: PathBuf,
    pub explicit_cwd: bool,
    pub open_file_on_start: Option<PathBuf>,
    pub wire_log_path: Option<PathBuf>,
}

/// Converts a CLI or `.desktop %F` argument (plain path, `~/...`, or `file://...` URI) into a [`PathBuf`].
pub fn parse_cli_path_arg(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
        return PathBuf::from(percent_decode_uri_path(path_part));
    }
    if trimmed == "~" || trimmed.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") {
            let tail = trimmed.strip_prefix("~/").unwrap_or("");
            return if tail.is_empty() {
                PathBuf::from(home)
            } else {
                PathBuf::from(home).join(tail)
            };
        }
    }
    PathBuf::from(trimmed)
}

fn percent_decode_uri_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl LaunchConfig {
    pub fn from_args<I: IntoIterator<Item = String>>(args: I) -> Self {
        Self::from_args_with_settings(args, AppSettings::load())
    }

    pub(crate) fn from_args_with_settings<I: IntoIterator<Item = String>>(
        args: I,
        mut settings: AppSettings,
    ) -> Self {
        let mut use_mock = false;
        let mut initial_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut explicit_cwd = false;
        let mut open_file_on_start: Option<PathBuf> = None;
        let mut wire_log_path: Option<PathBuf> = None;
        let mut positional_only = false;

        let mut iter = args.into_iter().skip(1);
        while let Some(arg) = iter.next() {
            if !positional_only {
                match arg.as_str() {
                    "--" => {
                        positional_only = true;
                        continue;
                    }
                    "--mock" => {
                        use_mock = true;
                        continue;
                    }
                    "--no-sandbox" => {
                        settings.sandbox_mode = SandboxMode::Disabled;
                        continue;
                    }
                    "--sandbox" => {
                        settings.sandbox_mode = SandboxMode::Enabled;
                        continue;
                    }
                    "--proxy-pool" => {
                        settings.proxy = ProxyConfig::agy_pool();
                        continue;
                    }
                    "--direct" => {
                        settings.proxy = ProxyConfig::direct();
                        continue;
                    }
                    "--system-proxy" => {
                        settings.proxy = ProxyConfig::default();
                        continue;
                    }
                    "--proxy" => {
                        if let Some(url) = iter.next() {
                            settings.proxy = ProxyConfig::manual(url);
                        }
                        continue;
                    }
                    "--cwd" => {
                        if let Some(path) = iter.next() {
                            initial_cwd = parse_cli_path_arg(&path);
                            explicit_cwd = true;
                        }
                        continue;
                    }
                    "--wire-log" => {
                        if let Some(path) = iter.next() {
                            wire_log_path = Some(parse_cli_path_arg(&path));
                        }
                        continue;
                    }
                    s if s.starts_with('-') => continue,
                    _ => {}
                }
            }

            // Positional argument from CLI or `.desktop` `Exec=agy-adwaita %F`
            let candidate = parse_cli_path_arg(&arg);
            if candidate.is_dir() {
                if !explicit_cwd {
                    initial_cwd = candidate;
                    explicit_cwd = true;
                }
            } else if candidate.is_file() {
                let canonical = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                if !explicit_cwd {
                    if let Some(parent) = canonical.parent() {
                        initial_cwd = parent.to_path_buf();
                        explicit_cwd = true;
                    }
                }
                if open_file_on_start.is_none() {
                    open_file_on_start = Some(canonical);
                }
            }
        }

        Self {
            use_mock,
            settings,
            initial_cwd: normalize_dir_path(&initial_cwd),
            explicit_cwd,
            open_file_on_start,
            wire_log_path,
        }
    }
}

/// Automatically uses `AgyPool` (matching `agy-proxied`) when `AGY_PROXY_URL`, `PROXY_URL`,
/// or `~/.antigravity_tools/gui_config.json` exists on disk.
pub fn detect_default_proxy_config() -> ProxyConfig {
    let has_env = std::env::var("AGY_PROXY_URL")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
        || std::env::var("PROXY_URL")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());

    let has_gui_config = std::env::var("AGY_CONFIG")
        .ok()
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".antigravity_tools/gui_config.json"))
        })
        .is_some_and(|p| p.is_file());

    if has_env || has_gui_config {
        ProxyConfig::agy_pool()
    } else {
        ProxyConfig::default()
    }
}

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

/// Kind of attention item shown in the sidebar Inbox (ordered by priority).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InboxKind {
    AwaitingPermission,
    Error,
    Done,
}

impl InboxKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::AwaitingPermission => "Ждёт подтверждения",
            Self::Error => "Ошибка",
            Self::Done => "Готово",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::AwaitingPermission => "dialog-question-symbolic",
            Self::Error => "dialog-error-symbolic",
            Self::Done => "object-select-symbolic",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::AwaitingPermission => "inbox-kind-approval",
            Self::Error => "inbox-kind-error",
            Self::Done => "inbox-kind-done",
        }
    }

    /// Approvals cannot be dismissed — they resolve only when the user answers the card.
    pub fn is_dismissable(self) -> bool {
        !matches!(self, Self::AwaitingPermission)
    }
}

/// A single row of the sidebar Inbox (Mission Control attention list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxEntry {
    pub session_id: String,
    pub title: String,
    pub project_label: String,
    pub kind: InboxKind,
    pub time_label: Option<String>,
}

/// Returns the Inbox kind for a session, or `None` if it needs no attention.
/// The currently open session never appears in the Inbox (the user already sees it).
pub fn inbox_kind_for(item: &SessionSummaryItem, is_active: bool) -> Option<InboxKind> {
    if is_active {
        return None;
    }
    match item.status {
        SessionStatus::AwaitingPermission => Some(InboxKind::AwaitingPermission),
        _ if item.unread_error => Some(InboxKind::Error),
        _ if item.unread_done => Some(InboxKind::Done),
        _ => None,
    }
}

/// Builds Inbox entries sorted by priority (approvals → errors → done), then by recency order.
pub fn build_inbox_entries(
    sessions: &HashMap<String, SessionSummaryItem>,
    order: &[String],
    active_session_id: Option<&str>,
) -> Vec<InboxEntry> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut ordered: Vec<&SessionSummaryItem> = Vec::with_capacity(sessions.len());
    for sid in order {
        if let Some(item) = sessions.get(sid)
            && seen.insert(sid.as_str())
        {
            ordered.push(item);
        }
    }
    let mut rest: Vec<&SessionSummaryItem> = sessions
        .values()
        .filter(|it| !seen.contains(it.session_id.as_str()))
        .collect();
    rest.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    ordered.extend(rest);

    let mut entries: Vec<InboxEntry> = ordered
        .into_iter()
        .filter_map(|item| {
            let is_active = active_session_id == Some(item.session_id.as_str());
            let kind = inbox_kind_for(item, is_active)?;
            Some(InboxEntry {
                session_id: item.session_id.clone(),
                title: item.title.clone(),
                project_label: folder_display_name(&item.cwd),
                kind,
                time_label: item.relative_time_label(),
            })
        })
        .collect();
    entries.sort_by_key(|e| e.kind);
    entries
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
                chip_parts.push(format!("Кэш {hit:.0}%"));
                good_hit = hit >= 50.0;
                tooltip_lines.push(format!(
                    "Последний ход: кэш {hit:.1}% (read {} / in {})",
                    format_tokens(last.cached_read_tokens),
                    format_tokens(last.effective_input_tokens()),
                ));
                if last.cached_write_tokens > 0 {
                    tooltip_lines.push(format!(
                        "  Запись в кэш: {}",
                        format_tokens(last.cached_write_tokens)
                    ));
                }
                tooltip_lines.push(format!(
                    "  Вывод: {} · Мысли: {}",
                    format_tokens(last.output_tokens),
                    format_tokens(last.thought_tokens),
                ));
            }
        }

        if self.context_size > 0 && self.context_used > 0 {
            let pct =
                (self.context_used as f64 / self.context_size as f64 * 100.0).clamp(0.0, 100.0);
            chip_parts.push(format!(
                "{}/{}",
                format_tokens(self.context_used),
                format_tokens(self.context_size),
            ));
            tooltip_lines.push(format!(
                "Контекстное окно: {} / {} ({pct:.1}%)",
                format_tokens(self.context_used),
                format_tokens(self.context_size),
            ));
        }

        if self.cumulative_input > 0 {
            let total_hit = (self.cumulative_cached_read as f64 / self.cumulative_input as f64
                * 100.0)
                .clamp(0.0, 100.0);
            tooltip_lines.push(format!(
                "За сессию: кэш {total_hit:.1}% (read {} / in {}, out {})",
                format_tokens(self.cumulative_cached_read),
                format_tokens(self.cumulative_input),
                format_tokens(self.cumulative_output),
            ));
        }

        if chip_parts.is_empty() {
            None
        } else {
            Some((chip_parts.join(" · "), tooltip_lines.join("\n"), good_hit))
        }
    }
}

/// Formats token counts compactly (`850` -> `"850"`, `10424` -> `"10.4k"`, `1048576` -> `"1.0M"`).
pub fn format_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 10_000 {
        format!("{:.1}k", count as f64 / 1_000.0)
    } else if count >= 1_000 {
        format!("{:.2}k", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Formats integer token counts with thin space thousands separators (`142850` -> `"142 850"`).
pub fn format_number_spaced(count: u64) -> String {
    let s = count.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push('\u{2009}');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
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
        let base = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".local/share"))
            })?;
        Some(base.join("agy-adwaita").join("stats.json"))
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

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::stats_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let content = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, content)?;
        std::fs::rename(tmp, path)?;
        Ok(())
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
            title: "Новый чат".to_string(),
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
            title: clean_title.unwrap_or_else(|| "Предыдущий чат".to_string()),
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

/// Attachment added to the composer via `@` mention, `+` menu, `Ctrl+V`, Drag-and-Drop, or `!` output.
#[derive(Debug, Clone)]
pub enum ComposerAttachment {
    File {
        path: PathBuf,
        display_label: String,
    },
    Skill {
        name: String,
        path: PathBuf,
    },
    GitDiff {
        cwd: PathBuf,
        label: String,
    },
    ShellOutput {
        command: String,
        output: String,
    },
    Image {
        name: String,
        mime_type: String,
        bytes: Vec<u8>,
        source_path: Option<PathBuf>,
    },
}

impl ComposerAttachment {
    pub fn chip_label(&self) -> String {
        match self {
            Self::File { display_label, .. } => display_label.clone(),
            Self::Skill { name, .. } => format!("skill:{name}"),
            Self::GitDiff { label, .. } => label.clone(),
            Self::ShellOutput { command, .. } => format!("$ {}", truncate_chars(command, 28)),
            Self::Image { name, .. } => name.clone(),
        }
    }

    pub fn icon_name(&self) -> &'static str {
        match self {
            Self::File { .. } => "text-x-generic-symbolic",
            Self::Skill { .. } => "agy-mcp-symbolic",
            Self::GitDiff { .. } => "agy-git-diff-symbolic",
            Self::ShellOutput { .. } => "agy-terminal-symbolic",
            Self::Image { .. } => "insert-image-symbolic",
        }
    }
}

/// Complete user submission emitted by [`crate::ui::composer::Composer`].
#[derive(Debug, Clone)]
pub struct ComposerSubmission {
    pub text: String,
    pub attachments: Vec<ComposerAttachment>,
    pub is_shell_command: bool,
}

/// Unsent composer state preserved independently per chat session or project start screen.
#[derive(Debug, Clone, Default)]
pub struct ComposerDraft {
    pub text: String,
    pub attachments: Vec<ComposerAttachment>,
    pub shell_mode: bool,
}

impl ComposerDraft {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.attachments.is_empty() && !self.shell_mode
    }
}

/// Builds a stable draft isolation key for either an active session or a project's start screen.
pub fn composer_draft_key(active_session_id: Option<&str>, cwd: &Path) -> String {
    match active_session_id {
        Some(sid) => format!("session:{sid}"),
        None => format!("start:{}", cwd.display()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionKind {
    File,
    Rule,
    Skill,
    GitDiff,
}

/// Single candidate item shown inside the `@` fuzzy mention popover.
#[derive(Debug, Clone)]
pub struct MentionCandidate {
    pub kind: MentionKind,
    pub label: String,
    pub subtitle: String,
    pub icon_name: &'static str,
    pub path: Option<PathBuf>,
}

/// Single command entry shown inside the `/` slash-command popover.
#[derive(Debug, Clone)]
pub struct SlashCommandItem {
    pub name: String,
    pub description: String,
    pub is_local: bool,
}

/// Single file change entry parsed from `git status --porcelain=v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub untracked: bool,
}

/// Worktree entry parsed from `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub is_current: bool,
}

/// Full repository metadata detected asynchronously for a workspace directory.
/// Works reliably even on brand-new `git init` repositories with zero commits (unborn HEAD).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepoInfo {
    pub repo_root: PathBuf,
    pub current_branch: String,
    pub is_unborn: bool,
    pub is_detached: bool,
    pub branches: Vec<String>,
    pub worktrees: Vec<GitWorktreeEntry>,
    pub changes: Vec<GitFileChange>,
    pub ignored_paths: Vec<String>,
    pub ahead: usize,
    pub behind: usize,
}

impl GitRepoInfo {
    pub fn dirty_count(&self) -> usize {
        self.changes.len()
    }

    pub fn is_secondary_worktree(&self) -> bool {
        self.worktrees.len() > 1
            && self
                .worktrees
                .first()
                .is_some_and(|main_wt| main_wt.path != self.repo_root)
    }
}

/// Typed inspectable object opened in the right-hand Preview Pane or listed under «Объекты».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewObjectKind {
    Diff {
        path: String,
        old_text: String,
        new_text: String,
        added: usize,
        removed: usize,
    },
    RawDiff {
        path: PathBuf,
        diff_text: String,
    },
    Code {
        lang: String,
        code: String,
    },
    CommandOutput {
        command: String,
        output: String,
        failed: bool,
    },
    File {
        path: PathBuf,
    },
    Image {
        path: PathBuf,
    },
    MarkdownText {
        markdown: String,
    },
}

/// Entry registered in a session's object list and displayed inside `PreviewPane`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon_name: &'static str,
    pub badge: Option<String>,
    pub kind: PreviewObjectKind,
}

/// Short human-friendly folder display name (e.g. `agy-adwaita`).
pub fn folder_display_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Formats path with `~` prefix when inside `$HOME`.
pub fn compact_path(path: &Path) -> String {
    if let Ok(home) = std::env::var("HOME") {
        if let Ok(stripped) = path.strip_prefix(&home) {
            if stripped.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", stripped.display());
        }
    }
    path.display().to_string()
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn current_unix_iso() -> String {
    format!("unix:{}", current_unix_secs())
}

/// Parses an ISO-8601 / RFC-3339 timestamp (or internal `unix:<secs>`) into Unix seconds.
pub fn parse_iso_to_unix(input: &str) -> Option<i64> {
    let s = input.trim();
    if let Some(raw_secs) = s.strip_prefix("unix:") {
        return raw_secs.parse::<i64>().ok();
    }
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }

    // Parse optional fractional seconds and timezone offset (`Z` or `+HH:MM` / `-HH:MM`)
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        rest = &after_dot[digits..];
    }
    let tz_offset_secs: i64 = if rest.is_empty() || rest.eq_ignore_ascii_case("z") {
        0
    } else if (rest.starts_with('+') || rest.starts_with('-')) && rest.len() >= 6 {
        let sign: i64 = if rest.starts_with('+') { 1 } else { -1 };
        let tz_h: i64 = rest.get(1..3)?.parse().ok()?;
        let tz_m: i64 = rest.get(4..6)?.parse().ok()?;
        sign * (tz_h * 3600 + tz_m * 60)
    } else {
        0
    };

    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec - tz_offset_secs)
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Formats an ISO-8601 timestamp into a compact relative label (`сейчас`, `5м`, `2ч`, `3д`, `2н`).
pub fn format_relative_iso(ts: &str) -> Option<String> {
    let then = parse_iso_to_unix(ts)?;
    Some(format_relative_delta(current_unix_secs().saturating_sub(then)))
}

pub fn format_relative_delta(delta_secs: i64) -> String {
    let secs = delta_secs.max(0);
    if secs < 90 {
        "сейчас".to_string()
    } else if secs < 3_600 {
        format!("{}м", secs / 60)
    } else if secs < 86_400 {
        format!("{}ч", secs / 3_600)
    } else if secs < 86_400 * 14 {
        format!("{}д", secs / 86_400)
    } else if secs < 86_400 * 60 {
        format!("{}н", secs / (86_400 * 7))
    } else {
        format!("{}мес", secs / (86_400 * 30))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        AgentModePolicy, AgyCliSettings, ToolPermissionPolicy, WorkspaceEntry, WorkspaceStore,
        format_relative_delta, match_workspace_for_cwd, parse_iso_to_unix,
    };

    #[test]
    fn workspace_store_preserves_old_projects_and_deduplicates() {
        let mut store = WorkspaceStore {
            active_workspace: Some(PathBuf::from("/tmp/proj-a")),
            workspaces: vec![WorkspaceEntry {
                path: PathBuf::from("/tmp/proj-a"),
                collapsed: false,
            }],
            hidden_sessions: Vec::new(),
            pinned_sessions: Vec::new(),
            custom_titles: Default::default(),
            storage_path: None,
        };

        // Adding proj-b preserves proj-a in history
        let (_, added_b) = store.add_or_select(PathBuf::from("/tmp/proj-b"));
        assert!(added_b);
        assert_eq!(store.workspaces.len(), 2);
        assert_eq!(store.active_workspace, Some(PathBuf::from("/tmp/proj-b")));

        // Selecting proj-a again does not duplicate it
        let (_, added_a_again) = store.add_or_select(PathBuf::from("/tmp/proj-a"));
        assert!(!added_a_again);
        assert_eq!(store.workspaces.len(), 2);
        assert_eq!(store.active_workspace, Some(PathBuf::from("/tmp/proj-a")));

        // Removing active proj-a switches cleanly to proj-b
        let next = store.remove(PathBuf::from("/tmp/proj-a").as_path());
        assert_eq!(next, Some(PathBuf::from("/tmp/proj-b")));
        assert_eq!(store.workspaces.len(), 1);
    }

    #[test]
    fn parses_rfc3339_and_formats_relative_time() {
        assert_eq!(parse_iso_to_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso_to_unix("2026-12-08T14:00:00+03:00"),
            parse_iso_to_unix("2026-12-08T11:00:00.500Z")
        );
        assert_eq!(format_relative_delta(20), "сейчас");
        assert_eq!(format_relative_delta(300), "5м");
        assert_eq!(format_relative_delta(7_200), "2ч");
        assert_eq!(format_relative_delta(86_400 * 3), "3д");
    }

    #[test]
    fn matches_deepest_workspace_prefix() {
        let ws = vec![PathBuf::from("/work"), PathBuf::from("/work/agy-adwaita")];
        assert_eq!(
            match_workspace_for_cwd(&PathBuf::from("/work/agy-adwaita/crates/agy-acp"), &ws),
            Some(PathBuf::from("/work/agy-adwaita"))
        );
        assert_eq!(
            match_workspace_for_cwd(&PathBuf::from("/other/repo"), &ws),
            None
        );
    }

    #[test]
    fn agy_cli_settings_preserves_unknown_keys_on_round_trip() {
        let input = r#"{
            "$schema": "https://antigravity.google/schemas/v1/settings.json",
            "enableTerminalSandbox": true,
            "toolPermission": "proceed-in-sandbox",
            "agentMode": "accept-edits",
            "model": "gemini-4-neon",
            "effort": "high",
            "modelProvider": "google",
            "colorScheme": "tokyo night",
            "gcp": { "project": "my-gcp", "location": "us-central1" },
            "statusLine": { "type": "command", "enabled": true, "command": "~/.gemini/status.sh" },
            "permissions": {
                "allow": ["command(git)", "unsandboxed(gcloud)"],
                "deny": ["command(rm -rf /)"]
            }
        }"#;

        let mut parsed = AgyCliSettings::from_json_str(input);
        assert!(parsed.enable_terminal_sandbox);
        assert_eq!(parsed.tool_permission, ToolPermissionPolicy::ProceedInSandbox);
        assert_eq!(parsed.agent_mode, AgentModePolicy::AcceptEdits);
        assert_eq!(parsed.model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(parsed.effort, super::EffortPolicy::High);
        assert_eq!(parsed.model_provider, super::ModelProviderPolicy::Google);
        assert_eq!(parsed.cli_color_scheme.as_deref(), Some("tokyo night"));
        assert_eq!(parsed.gcp_project.as_deref(), Some("my-gcp"));
        assert!(parsed.status_line_enabled);
        assert_eq!(parsed.permissions_allow.len(), 2);
        assert_eq!(parsed.permissions_deny, vec!["command(rm -rf /)"]);

        parsed.allow_non_workspace_access = true;
        parsed.permissions_ask = vec!["command(curl)".to_string()];

        let out = parsed.to_json_value();
        assert_eq!(
            out.get("$schema").and_then(|v| v.as_str()),
            Some("https://antigravity.google/schemas/v1/settings.json")
        );
        assert_eq!(
            out.pointer("/statusLine/command").and_then(|v| v.as_str()),
            Some("~/.gemini/status.sh")
        );
        assert_eq!(
            out.pointer("/gcp/location").and_then(|v| v.as_str()),
            Some("us-central1")
        );
        assert_eq!(
            out.get("allowNonWorkspaceAccess").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            out.pointer("/permissions/ask/0").and_then(|v| v.as_str()),
            Some("command(curl)")
        );
    }

    #[test]
    fn workspace_store_pin_and_custom_title_and_profile_roundtrip() {
        let mut store = WorkspaceStore::default();
        assert!(!store.is_session_pinned("s1"));
        assert!(store.toggle_pin_session("s1"));
        assert!(store.is_session_pinned("s1"));
        assert!(!store.toggle_pin_session("s1"));
        assert!(!store.is_session_pinned("s1"));

        store.set_custom_title("s1", "  Мой важный чат  ".to_string());
        assert_eq!(store.custom_title("s1"), Some("Мой важный чат"));
        store.set_custom_title("s1", "   ".to_string());
        assert_eq!(store.custom_title("s1"), None);

        let settings: super::AppSettings =
            serde_json::from_str(r#"{"acp_profile":"open_code","custom_acp_command":"my-acp --stdio"}"#).unwrap();
        assert_eq!(settings.acp_profile, super::AcpProfileKind::OpenCode);
        assert_eq!(settings.custom_acp_command.as_deref(), Some("my-acp --stdio"));
        assert_eq!(settings.right_pane.mode, super::RightPaneMode::Workspace);
        assert_eq!(settings.right_pane.active_module, super::RightModuleId::Preview);
        assert!(!settings.right_pane.terminal_drawer_open);
        assert_eq!(settings.right_pane.module_order.len(), super::RightModuleId::ALL.len());
    }

    #[test]
    fn inbox_prioritizes_approvals_errors_then_done_and_skips_active() {
        use super::{InboxKind, SessionStatus, SessionSummaryItem, build_inbox_entries};
        use std::collections::HashMap;
        use std::path::PathBuf;

        let mk = |id: &str| {
            let mut it = SessionSummaryItem::new(id.into(), PathBuf::from("/tmp/proj"), None, Vec::new());
            it.title = format!("chat {id}");
            it
        };
        let mut done = mk("done");
        done.unread_done = true;
        let mut err = mk("err");
        err.status = SessionStatus::Error;
        err.unread_error = true;
        let mut seen_err = mk("seen_err");
        seen_err.status = SessionStatus::Error; // already viewed -> not in inbox
        let mut perm = mk("perm");
        perm.status = SessionStatus::AwaitingPermission;
        let mut active_perm = mk("active");
        active_perm.status = SessionStatus::AwaitingPermission;
        let mut busy = mk("busy");
        busy.status = SessionStatus::Streaming;

        let mut map = HashMap::new();
        for it in [done, err, seen_err, perm, active_perm, busy] {
            map.insert(it.session_id.clone(), it);
        }
        let order: Vec<String> = ["done", "err", "seen_err", "perm", "active", "busy"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let entries = build_inbox_entries(&map, &order, Some("active"));
        let ids: Vec<&str> = entries.iter().map(|e| e.session_id.as_str()).collect();
        assert_eq!(ids, vec!["perm", "err", "done"]);
        assert_eq!(entries[0].kind, InboxKind::AwaitingPermission);
        assert!(!entries[0].kind.is_dismissable());
        assert_eq!(entries[1].kind, InboxKind::Error);
        assert_eq!(entries[2].kind, InboxKind::Done);
        assert_eq!(entries[2].project_label, "proj");

        // Nothing needs attention once the user opens everything
        let empty = build_inbox_entries(&HashMap::new(), &[], None);
        assert!(empty.is_empty());
    }

    #[test]
    fn right_pane_layout_normalizes_and_deserializes() {
        use std::collections::BTreeMap;
        use super::{RightModuleId, RightPaneLayout, RightPaneMode};

        let mut raw_paned = BTreeMap::new();
        raw_paned.insert(RightModuleId::Preview, 340);
        raw_paned.insert(RightModuleId::Git, 20);
        raw_paned.insert(RightModuleId::Agent, 9999);
        raw_paned.insert(RightModuleId::Terminal, -5);

        let raw = RightPaneLayout {
            mode: RightPaneMode::Stacked,
            active_module: RightModuleId::Terminal,
            terminal_drawer_open: true,
            terminal_drawer_position: Some(12),
            module_order: vec![RightModuleId::Git, RightModuleId::Git, RightModuleId::Terminal],
            hidden_modules: vec![RightModuleId::Objects],
            collapsed_modules: vec![RightModuleId::Terminal],
            width_fraction_x1000: 999,
            paned_positions: raw_paned,
        };
        let norm = raw.normalized();
        // Deduplicated and filled with remaining modules; Terminal cannot be active primary
        assert_eq!(norm.mode, RightPaneMode::Stacked);
        assert_eq!(norm.active_module, RightModuleId::Git);
        assert!(norm.terminal_drawer_open);
        assert_eq!(
            norm.terminal_drawer_position,
            Some(RightPaneLayout::PANED_MIN_POSITION)
        );
        assert_eq!(norm.module_order.len(), RightModuleId::ALL.len());
        assert!(norm.module_order.contains(&RightModuleId::Files));
        assert_eq!(norm.module_order[0], RightModuleId::Git);
        assert_eq!(norm.module_order[1], RightModuleId::Terminal);
        assert_eq!(norm.hidden_modules, vec![RightModuleId::Objects]);
        assert_eq!(norm.collapsed_modules, vec![RightModuleId::Terminal]);
        assert_eq!(norm.width_fraction_x1000, 720);
        assert_eq!(norm.paned_position(RightModuleId::Preview), Some(340));
        assert_eq!(
            norm.paned_position(RightModuleId::Git),
            Some(RightPaneLayout::PANED_MIN_POSITION)
        );
        assert_eq!(
            norm.paned_position(RightModuleId::Agent),
            Some(RightPaneLayout::PANED_MAX_POSITION)
        );
        assert_eq!(norm.paned_position(RightModuleId::Terminal), None);

        // Hiding every primary module restores Preview automatically
        let all_hidden = RightPaneLayout {
            hidden_modules: RightModuleId::PRIMARY.to_vec(),
            ..Default::default()
        }
        .normalized();
        assert_eq!(all_hidden.visible_primary_modules(), vec![RightModuleId::Preview]);
        assert_eq!(all_hidden.active_module, RightModuleId::Preview);

        // Legacy v0.1 JSON with `"stacked_mode":true` upgrades smoothly to clean Workspace mode
        let legacy: RightPaneLayout =
            serde_json::from_str(r#"{"stacked_mode":true,"width_fraction_x1000":420}"#).unwrap();
        assert_eq!(legacy.mode, RightPaneMode::Workspace);
        assert!(!legacy.terminal_drawer_open);
        assert!(legacy.paned_positions.is_empty());
        assert_eq!(legacy.width_fraction_x1000, 420);

        // Default and saved terminal drawer splits respect container bounds
        assert_eq!(legacy.resolved_terminal_split(800), 512);
        let mut updated = legacy.normalized();
        assert!(updated.set_terminal_drawer_position(460));
        assert!(!updated.set_terminal_drawer_position(460));
        assert!(!updated.set_terminal_drawer_position(0));
        assert_eq!(updated.resolved_terminal_split(800), 460);
        assert_eq!(updated.resolved_terminal_split(400), 260); // 400 - TERMINAL_MIN_HEIGHT(140)

        // Round-trip preserves persisted paned & terminal drawer positions
        assert!(updated.set_paned_position(RightModuleId::Preview, 310));
        assert!(!updated.set_paned_position(RightModuleId::Preview, 310));
        assert!(!updated.set_paned_position(RightModuleId::Git, 0));
        let json = serde_json::to_string(&updated).unwrap();
        let back: RightPaneLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(back.paned_position(RightModuleId::Preview), Some(310));
        assert_eq!(back.terminal_drawer_position, Some(460));
    }

    #[test]
    fn right_pane_active_paned_splitter_keys_skip_collapsed_boundaries() {
        use super::{RightModuleId, RightPaneLayout};

        // Preview (open), Git (collapsed), Agent (open), Objects (collapsed), Terminal (collapsed)
        let entries = [
            (RightModuleId::Preview, false),
            (RightModuleId::Git, true),
            (RightModuleId::Agent, false),
            (RightModuleId::Objects, true),
            (RightModuleId::Terminal, true),
        ];
        let keys = RightPaneLayout::active_paned_splitter_keys(&entries);
        assert_eq!(
            keys,
            vec![
                Some(RightModuleId::Preview), // Preview open + Agent open below
                None,                         // Git itself is collapsed
                None,                         // Agent open, but Objects & Terminal below are collapsed
                None,                         // Objects collapsed
            ]
        );
    }

    #[test]
    fn app_settings_window_geometry_clamps_and_roundtrips() {
        let mut settings = super::AppSettings::default();
        assert_eq!(
            settings.resolved_window_size(),
            (
                super::AppSettings::DEFAULT_WINDOW_WIDTH,
                super::AppSettings::DEFAULT_WINDOW_HEIGHT
            )
        );
        settings.window_width = Some(200);
        settings.window_height = Some(9999);
        assert_eq!(settings.resolved_window_size(), (520, 2160));

        settings.window_width = Some(1440);
        settings.window_height = Some(900);
        settings.window_maximized = true;
        settings.last_active_session_id = Some("sess-42".to_string());
        let json = serde_json::to_string(&settings).unwrap();
        let back: super::AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.resolved_window_size(), (1440, 900));
        assert!(back.window_maximized);
        assert_eq!(back.last_active_session_id.as_deref(), Some("sess-42"));
    }

    #[test]
    fn composer_draft_isolation_keys_and_emptiness() {
        use super::{ComposerAttachment, ComposerDraft, composer_draft_key};

        let mut draft = ComposerDraft::default();
        assert!(draft.is_empty());
        draft.shell_mode = true;
        assert!(!draft.is_empty());
        draft.shell_mode = false;
        draft.attachments.push(ComposerAttachment::ShellOutput {
            command: "ls".into(),
            output: "Cargo.toml".into(),
        });
        assert!(!draft.is_empty());

        let k_start_a = composer_draft_key(None, PathBuf::from("/proj/a").as_path());
        let k_start_b = composer_draft_key(None, PathBuf::from("/proj/b").as_path());
        let k_sess = composer_draft_key(Some("s1"), PathBuf::from("/proj/a").as_path());
        assert_ne!(k_start_a, k_start_b);
        assert_ne!(k_start_a, k_sess);
    }

    #[test]
    fn launch_config_handles_desktop_positional_dir_and_file_args() {
        use super::{AppSettings, LaunchConfig, parse_cli_path_arg};

        assert_eq!(
            parse_cli_path_arg("file:///tmp/my%20folder/test%20file.rs"),
            PathBuf::from("/tmp/my folder/test file.rs")
        );

        let unique = std::env::temp_dir().join(format!(
            "agy-launch-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&unique);
        let sample_file = unique.join("hello.rs");
        std::fs::write(&sample_file, "fn main() {}\n").unwrap();

        let canon_dir = std::fs::canonicalize(&unique).unwrap();
        let canon_file = std::fs::canonicalize(&sample_file).unwrap();

        // Positional directory argument (`.desktop %F`)
        let cfg_dir = LaunchConfig::from_args_with_settings(
            vec!["agy-adwaita".into(), unique.to_string_lossy().into_owned()],
            AppSettings::default(),
        );
        assert!(cfg_dir.explicit_cwd);
        assert_eq!(cfg_dir.initial_cwd, canon_dir);
        assert!(cfg_dir.open_file_on_start.is_none());

        // Positional `file://` argument sets parent dir as cwd and schedules Preview Pane open
        let cfg_file = LaunchConfig::from_args_with_settings(
            vec![
                "agy-adwaita".into(),
                format!("file://{}", sample_file.display()),
            ],
            AppSettings::default(),
        );
        assert!(cfg_file.explicit_cwd);
        assert_eq!(cfg_file.initial_cwd, canon_dir);
        assert_eq!(cfg_file.open_file_on_start.as_deref(), Some(canon_file.as_path()));

        // Explicit `--cwd` takes precedence over file's parent directory while still opening file
        let other_dir = std::env::temp_dir();
        let cfg_both = LaunchConfig::from_args_with_settings(
            vec![
                "agy-adwaita".into(),
                "--cwd".into(),
                other_dir.to_string_lossy().into_owned(),
                sample_file.to_string_lossy().into_owned(),
            ],
            AppSettings::default(),
        );
        assert!(cfg_both.explicit_cwd);
        assert_eq!(
            cfg_both.initial_cwd,
            std::fs::canonicalize(&other_dir).unwrap_or(other_dir)
        );
        assert_eq!(
            cfg_both.open_file_on_start.as_deref(),
            Some(canon_file.as_path())
        );

        let _ = std::fs::remove_dir_all(&unique);
    }
}
