mod cli;
mod launch;
mod layout;

use std::path::PathBuf;

use agy_acp::ProxyConfig;
use serde::{Deserialize, Serialize};

use crate::i18n;

use super::util::{app_cache_dir, app_config_dir, write_json_atomic};

pub use cli::{
    AgentModePolicy, AgyCliSettings, EffortPolicy, ModelProviderPolicy, ToolPermissionPolicy,
    format_comma_list, parse_comma_list,
};
pub use launch::{LaunchConfig, parse_cli_path_arg};
pub use layout::{RightModuleId, RightPaneLayout, RightPaneMode};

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

/// Application interface language preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePref {
    #[default]
    System,
    En,
    Ru,
    ZhCn,
}

#[allow(dead_code)]
impl LanguagePref {
    pub fn to_index(self) -> u32 {
        match self {
            Self::System => 0,
            Self::En => 1,
            Self::Ru => 2,
            Self::ZhCn => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::En,
            2 => Self::Ru,
            3 => Self::ZhCn,
            _ => Self::System,
        }
    }
}

/// Application desktop/window icon style preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppIconPref {
    #[default]
    DarkSquircle,
    LightSquircle,
    MonoSquircle,
    Bare,
}

impl AppIconPref {
    pub const ALL: [Self; 4] = [
        Self::DarkSquircle,
        Self::LightSquircle,
        Self::MonoSquircle,
        Self::Bare,
    ];

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::DarkSquircle => "io.github.agy.Desktop-dark",
            Self::LightSquircle => "io.github.agy.Desktop-light",
            Self::MonoSquircle => "io.github.agy.Desktop-mono",
            Self::Bare => "io.github.agy.Desktop-bare",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DarkSquircle => i18n::t("common.icon.dark"),
            Self::LightSquircle => i18n::t("common.icon.light"),
            Self::MonoSquircle => i18n::t("common.icon.mono"),
            Self::Bare => i18n::t("common.icon.bare"),
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::DarkSquircle => i18n::t("common.icon.dark_tooltip"),
            Self::LightSquircle => i18n::t("common.icon.light_tooltip"),
            Self::MonoSquircle => i18n::t("common.icon.mono_tooltip"),
            Self::Bare => i18n::t("common.icon.bare_tooltip"),
        }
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

#[allow(dead_code)]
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

/// Persisted user settings stored in `~/.config/agy-adwaita/config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub acp_profile: AcpProfileKind,
    #[serde(default)]
    pub custom_acp_command: Option<String>,
    #[serde(default)]
    pub sandbox_mode: SandboxMode,
    #[serde(default)]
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
    pub language: LanguagePref,
    #[serde(default)]
    pub app_icon: AppIconPref,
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
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub skipped_update_version: Option<String>,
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

    pub fn config_path() -> Option<PathBuf> {
        app_config_dir().map(|dir| dir.join("config.json"))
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

    #[allow(dead_code)]
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        write_json_atomic(&path, self)
    }

    pub(crate) fn snapshot_for_persist(&self) -> Option<(PathBuf, Vec<u8>)> {
        let path = Self::config_path()?;
        let bytes = serde_json::to_vec_pretty(self).ok()?;
        Some((path, bytes))
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            acp_profile: AcpProfileKind::Antigravity,
            custom_acp_command: None,
            sandbox_mode: SandboxMode::Enabled,
            process_per_session: false,
            disable_telemetry: false,
            include_default_customizations: true,
            additional_dirs: Vec::new(),
            agent_name: None,
            proxy: detect_default_proxy_config(),
            color_scheme: ColorSchemePref::System,
            language: LanguagePref::System,
            app_icon: AppIconPref::DarkSquircle,
            chat_width: ChatWidthPref::Standard,
            smooth_streaming: true,
            show_thinking: true,
            code_line_numbers: false,
            send_key: SendKeyPref::Enter,
            show_tray_indicator: true,
            desktop_notifications: true,
            auto_check_updates: true,
            skipped_update_version: None,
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
    app_cache_dir().join("wire.jsonl")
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

#[cfg(test)]
mod tests {
    use super::{AcpProfileKind, AppSettings, RightModuleId, RightPaneMode};

    #[test]
    fn app_settings_profile_roundtrip() {
        let settings: AppSettings = serde_json::from_str(
            r#"{"acp_profile":"open_code","custom_acp_command":"my-acp --stdio"}"#,
        )
        .unwrap();
        assert_eq!(settings.acp_profile, AcpProfileKind::OpenCode);
        assert_eq!(settings.custom_acp_command.as_deref(), Some("my-acp --stdio"));
        assert_eq!(settings.right_pane.mode, RightPaneMode::Workspace);
        assert_eq!(settings.right_pane.active_module, RightModuleId::Preview);
        assert!(!settings.right_pane.terminal_drawer_open);
        assert_eq!(settings.right_pane.module_order.len(), RightModuleId::ALL.len());
    }

    #[test]
    fn app_settings_window_geometry_clamps_and_roundtrips() {
        let mut settings = AppSettings::default();
        assert_eq!(
            settings.resolved_window_size(),
            (
                AppSettings::DEFAULT_WINDOW_WIDTH,
                AppSettings::DEFAULT_WINDOW_HEIGHT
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
        let back: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.resolved_window_size(), (1440, 900));
        assert!(back.window_maximized);
        assert_eq!(back.last_active_session_id.as_deref(), Some("sess-42"));
    }
}
