use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::state::util::write_json_atomic;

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

        set_or_remove_flag(&mut map, "allowNonWorkspaceAccess", self.allow_non_workspace_access);
        set_or_remove_flag(&mut map, "showThinking", self.show_thinking);
        set_or_remove_flag(&mut map, "notifications", self.notifications);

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

        // Nested `statusLine` and `title` objects (preserve existing keys like `padding`/`type`)
        update_command_hook_obj(
            &mut map,
            "statusLine",
            self.status_line_enabled,
            self.status_line_command.as_deref(),
        );
        update_command_hook_obj(
            &mut map,
            "title",
            self.title_enabled,
            self.title_command.as_deref(),
        );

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
        write_json_atomic(&path, &self.to_json_value())
    }
}

fn non_empty(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t) }
}

fn set_or_remove_flag(map: &mut Map<String, Value>, key: &str, value: bool) {
    if value {
        map.insert(key.to_string(), Value::Bool(true));
    } else {
        map.remove(key);
    }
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

fn update_command_hook_obj(
    map: &mut Map<String, Value>,
    key: &str,
    enabled: bool,
    command: Option<&str>,
) {
    let had_key = map.contains_key(key);
    if had_key || enabled || command.is_some() {
        let mut obj = map
            .get(key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        obj.insert("enabled".to_string(), Value::Bool(enabled));
        if let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) {
            obj.entry("type".to_string())
                .or_insert_with(|| Value::String("command".to_string()));
            obj.insert("command".to_string(), Value::String(cmd.to_string()));
        } else {
            obj.remove("command");
        }
        if !enabled && obj.get("command").is_none() && !had_key {
            map.remove(key);
        } else {
            map.insert(key.to_string(), Value::Object(obj));
        }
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

#[cfg(test)]
mod tests {
    use super::{
        AgentModePolicy, AgyCliSettings, EffortPolicy, ModelProviderPolicy, ToolPermissionPolicy,
    };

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
        assert_eq!(parsed.effort, EffortPolicy::High);
        assert_eq!(parsed.model_provider, ModelProviderPolicy::Google);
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
}
