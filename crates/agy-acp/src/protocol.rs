use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

/// ACP protocol version currently negotiated with `agy acp`.
pub const ACP_PROTOCOL_VERSION: u32 = 1;

/// JSON-RPC 2.0 request/response identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::String(s) => write!(f, "{s}"),
        }
    }
}

/// JSON-RPC 2.0 error payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcErrorObject {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

// ============================================================================
// Initialize & Capabilities
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImplementationInfo {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsCapabilities {
    #[serde(rename = "readTextFile", default)]
    pub read_text_file: bool,
    #[serde(rename = "writeTextFile", default)]
    pub write_text_file: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<FsCapabilities>,
    #[serde(default)]
    pub terminal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitializeParams {
    #[serde(rename = "protocolVersion")]
    pub protocol_version: u32,
    #[serde(rename = "clientCapabilities", default)]
    pub client_capabilities: ClientCapabilities,
    #[serde(rename = "clientInfo", skip_serializing_if = "Option::is_none")]
    pub client_info: Option<ImplementationInfo>,
}

impl InitializeParams {
    pub fn default_for_client(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            protocol_version: ACP_PROTOCOL_VERSION,
            client_capabilities: ClientCapabilities::default(),
            client_info: Some(ImplementationInfo {
                name: name.into(),
                version: version.into(),
                title: None,
            }),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PromptCapabilities {
    #[serde(default)]
    pub image: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(rename = "embeddedContext", default)]
    pub embedded_context: Option<bool>,
    #[serde(rename = "embedded_context", default, skip_serializing)]
    embedded_context_snake: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl PromptCapabilities {
    pub fn supports_embedded_context(&self) -> bool {
        self.embedded_context
            .or(self.embedded_context_snake)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<Value>,
    #[serde(
        rename = "additionalDirectories",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub additional_directories: Option<Value>,
    #[serde(rename = "additional_directories", default, skip_serializing)]
    additional_directories_snake: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SessionCapabilities {
    pub fn supports_list(&self) -> bool {
        self.list.is_some()
    }

    pub fn supports_load(&self) -> bool {
        self.load.is_some()
    }

    pub fn supports_resume(&self) -> bool {
        self.resume.is_some()
    }

    pub fn supports_fork(&self) -> bool {
        self.fork.is_some()
    }

    pub fn supports_close(&self) -> bool {
        self.close.is_some()
    }

    pub fn supports_additional_directories(&self) -> bool {
        self.additional_directories.is_some() || self.additional_directories_snake.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct McpCapabilities {
    #[serde(default)]
    pub http: bool,
    #[serde(default)]
    pub sse: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Capabilities reported by the ACP agent during `initialize`.
///
/// Note: `agy acp` v1.5.26 emits duplicate camelCase and snake_case keys in the
/// same object (e.g. both `loadSession` and `load_session`). Keeping distinct
/// fallback fields avoids serde's `duplicate field` error while supporting both
/// dialects seamlessly.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentCapabilities {
    #[serde(rename = "loadSession", default, skip_serializing_if = "Option::is_none")]
    pub load_session: Option<bool>,
    #[serde(rename = "load_session", default, skip_serializing)]
    load_session_snake: Option<bool>,

    #[serde(
        rename = "promptCapabilities",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub prompt_capabilities: Option<PromptCapabilities>,
    #[serde(rename = "prompt_capabilities", default, skip_serializing)]
    prompt_capabilities_snake: Option<PromptCapabilities>,

    #[serde(
        rename = "sessionCapabilities",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub session_capabilities: Option<SessionCapabilities>,
    #[serde(rename = "session_capabilities", default, skip_serializing)]
    session_capabilities_snake: Option<SessionCapabilities>,

    #[serde(
        rename = "mcpCapabilities",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub mcp_capabilities: Option<McpCapabilities>,
    #[serde(rename = "mcp_capabilities", default, skip_serializing)]
    mcp_capabilities_snake: Option<McpCapabilities>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Value>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl AgentCapabilities {
    pub fn supports_load_session(&self) -> bool {
        self.load_session
            .or(self.load_session_snake)
            .unwrap_or(false)
            || self.session().is_some_and(SessionCapabilities::supports_load)
    }

    pub fn prompt(&self) -> Option<&PromptCapabilities> {
        self.prompt_capabilities
            .as_ref()
            .or(self.prompt_capabilities_snake.as_ref())
    }

    pub fn session(&self) -> Option<&SessionCapabilities> {
        self.session_capabilities
            .as_ref()
            .or(self.session_capabilities_snake.as_ref())
    }

    pub fn mcp(&self) -> Option<&McpCapabilities> {
        self.mcp_capabilities
            .as_ref()
            .or(self.mcp_capabilities_snake.as_ref())
    }

    pub fn supports_image(&self) -> bool {
        self.prompt().is_some_and(|p| p.image)
    }

    pub fn supports_embedded_context(&self) -> bool {
        self.prompt()
            .is_some_and(PromptCapabilities::supports_embedded_context)
    }

    pub fn supports_fork(&self) -> bool {
        self.session().is_some_and(SessionCapabilities::supports_fork)
    }

    pub fn supports_list(&self) -> bool {
        self.session().is_some_and(SessionCapabilities::supports_list)
    }

    pub fn supports_resume(&self) -> bool {
        self.session()
            .is_some_and(SessionCapabilities::supports_resume)
    }

    pub fn supports_close(&self) -> bool {
        self.session().is_some_and(SessionCapabilities::supports_close)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeResult {
    #[serde(rename = "protocolVersion", default)]
    pub protocol_version: Option<u32>,
    #[serde(rename = "protocol_version", default, skip_serializing)]
    protocol_version_snake: Option<u32>,

    #[serde(rename = "agentInfo", default, skip_serializing_if = "Option::is_none")]
    pub agent_info: Option<ImplementationInfo>,
    #[serde(rename = "agent_info", default, skip_serializing)]
    agent_info_snake: Option<ImplementationInfo>,

    #[serde(rename = "agentCapabilities", default)]
    pub agent_capabilities: Option<AgentCapabilities>,
    #[serde(rename = "agent_capabilities", default, skip_serializing)]
    agent_capabilities_snake: Option<AgentCapabilities>,

    #[serde(rename = "authMethods", default)]
    pub auth_methods: Option<Vec<AuthMethod>>,
    #[serde(rename = "auth_methods", default, skip_serializing)]
    auth_methods_snake: Option<Vec<AuthMethod>>,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl InitializeResult {
    pub fn protocol_version(&self) -> u32 {
        self.protocol_version
            .or(self.protocol_version_snake)
            .unwrap_or(ACP_PROTOCOL_VERSION)
    }

    pub fn agent_info(&self) -> Option<&ImplementationInfo> {
        self.agent_info.as_ref().or(self.agent_info_snake.as_ref())
    }

    pub fn capabilities(&self) -> AgentCapabilities {
        self.agent_capabilities
            .clone()
            .or_else(|| self.agent_capabilities_snake.clone())
            .unwrap_or_default()
    }

    pub fn auth_methods(&self) -> &[AuthMethod] {
        self.auth_methods
            .as_deref()
            .or(self.auth_methods_snake.as_deref())
            .unwrap_or(&[])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticateParams {
    #[serde(rename = "methodId")]
    pub method_id: String,
}

// ============================================================================
// Sessions, Modes & Config Options
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMode {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionModesState {
    #[serde(rename = "currentModeId", alias = "current_mode_id")]
    pub current_mode_id: String,
    #[serde(rename = "availableModes", alias = "available_modes", default)]
    pub available_modes: Vec<SessionMode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionConfigSelectOption {
    pub value: Value,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub option_type: Option<String>,
    #[serde(
        rename = "currentValue",
        alias = "current_value",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub current_value: Option<Value>,
    #[serde(default)]
    pub options: Vec<SessionConfigSelectOption>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionNewParams {
    pub cwd: String,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Vec<Value>,
    #[serde(
        rename = "additionalDirectories",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub additional_directories: Option<Vec<String>>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

impl SessionNewParams {
    pub fn new(cwd: impl Into<String>) -> Self {
        Self {
            cwd: cwd.into(),
            mcp_servers: Vec::new(),
            additional_directories: None,
            meta: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionNewResult {
    #[serde(rename = "sessionId", alias = "session_id")]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<SessionModesState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Value>,
    #[serde(rename = "configOptions", alias = "config_options", default)]
    pub config_options: Vec<SessionConfigOption>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    #[serde(rename = "sessionId", alias = "session_id")]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(
        rename = "updatedAt",
        alias = "updated_at",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub updated_at: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionListResult {
    #[serde(default)]
    pub sessions: Vec<SessionSummary>,
    #[serde(
        rename = "nextCursor",
        alias = "next_cursor",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionLoadParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub cwd: String,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Vec<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionLoadResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<SessionModesState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Value>,
    #[serde(rename = "configOptions", alias = "config_options", default)]
    pub config_options: Vec<SessionConfigOption>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionResumeParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub cwd: String,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Vec<Value>,
}

pub type SessionResumeResult = SessionLoadResult;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionForkParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub cwd: String,
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: Vec<Value>,
}

pub type SessionForkResult = SessionNewResult;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCloseParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCancelParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSetModeParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "modeId")]
    pub mode_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSetConfigOptionParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "configId")]
    pub config_id: String,
    pub value: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionSetConfigOptionResult {
    #[serde(rename = "configOptions", alias = "config_options", default)]
    pub config_options: Vec<SessionConfigOption>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// ============================================================================
// Content Blocks & Prompting
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbeddedResource {
    pub uri: String,
    #[serde(
        rename = "mimeType",
        alias = "mime_type",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Forward-compatible ACP content block (text, image, audio, embedded resource, resource link).
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    Text {
        text: String,
        annotations: Option<Value>,
        meta: Option<Value>,
    },
    Image {
        data: String,
        mime_type: String,
        uri: Option<String>,
    },
    Audio {
        data: String,
        mime_type: String,
    },
    ResourceLink {
        uri: String,
        name: String,
        title: Option<String>,
        mime_type: Option<String>,
        description: Option<String>,
        size: Option<u64>,
    },
    Resource {
        resource: EmbeddedResource,
    },
    Other(Value),
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            annotations: None,
            meta: None,
        }
    }

    pub fn image(data_base64: impl Into<String>, mime_type: impl Into<String>) -> Self {
        Self::Image {
            data: data_base64.into(),
            mime_type: mime_type.into(),
            uri: None,
        }
    }

    pub fn embedded_text_resource(
        uri: impl Into<String>,
        text: impl Into<String>,
        mime_type: Option<String>,
    ) -> Self {
        Self::Resource {
            resource: EmbeddedResource {
                uri: uri.into(),
                mime_type,
                text: Some(text.into()),
                blob: None,
                extra: Map::new(),
            },
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }
}

impl Serialize for ContentBlock {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = match self {
            Self::Text {
                text,
                annotations,
                meta,
            } => {
                let mut m = Map::new();
                m.insert("type".into(), Value::String("text".into()));
                m.insert("text".into(), Value::String(text.clone()));
                if let Some(a) = annotations {
                    m.insert("annotations".into(), a.clone());
                }
                if let Some(meta) = meta {
                    m.insert("_meta".into(), meta.clone());
                }
                Value::Object(m)
            }
            Self::Image {
                data,
                mime_type,
                uri,
            } => {
                let mut m = Map::new();
                m.insert("type".into(), Value::String("image".into()));
                m.insert("data".into(), Value::String(data.clone()));
                m.insert("mimeType".into(), Value::String(mime_type.clone()));
                if let Some(uri) = uri {
                    m.insert("uri".into(), Value::String(uri.clone()));
                }
                Value::Object(m)
            }
            Self::Audio { data, mime_type } => {
                let mut m = Map::new();
                m.insert("type".into(), Value::String("audio".into()));
                m.insert("data".into(), Value::String(data.clone()));
                m.insert("mimeType".into(), Value::String(mime_type.clone()));
                Value::Object(m)
            }
            Self::ResourceLink {
                uri,
                name,
                title,
                mime_type,
                description,
                size,
            } => {
                let mut m = Map::new();
                m.insert("type".into(), Value::String("resource_link".into()));
                m.insert("uri".into(), Value::String(uri.clone()));
                m.insert("name".into(), Value::String(name.clone()));
                if let Some(v) = title {
                    m.insert("title".into(), Value::String(v.clone()));
                }
                if let Some(v) = mime_type {
                    m.insert("mimeType".into(), Value::String(v.clone()));
                }
                if let Some(v) = description {
                    m.insert("description".into(), Value::String(v.clone()));
                }
                if let Some(v) = size {
                    m.insert("size".into(), Value::from(*v));
                }
                Value::Object(m)
            }
            Self::Resource { resource } => {
                let mut m = Map::new();
                m.insert("type".into(), Value::String("resource".into()));
                m.insert(
                    "resource".into(),
                    serde_json::to_value(resource).map_err(serde::ser::Error::custom)?,
                );
                Value::Object(m)
            }
            Self::Other(v) => v.clone(),
        };
        value.serialize(serializer)
    }
}

fn take_json_str(map: &mut Map<String, Value>, key: &str) -> Option<String> {
    if matches!(map.get(key), Some(Value::String(_)))
        && let Some(Value::String(s)) = map.remove(key)
    {
        return Some(s);
    }
    None
}

impl<'de> Deserialize<'de> for ContentBlock {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        let Some(kind_str) = value.get("type").and_then(Value::as_str) else {
            return Ok(Self::Other(value));
        };
        let kind = kind_str.to_string();

        match kind.as_str() {
            "text" => {
                let Some(map) = value.as_object_mut() else {
                    return Ok(Self::Other(value));
                };
                let text = take_json_str(map, "text").unwrap_or_default();
                let annotations = map.remove("annotations");
                let meta = map.remove("_meta");
                Ok(Self::Text {
                    text,
                    annotations,
                    meta,
                })
            }
            "image" => {
                let Some(map) = value.as_object_mut() else {
                    return Ok(Self::Other(value));
                };
                let data = take_json_str(map, "data").unwrap_or_default();
                let mime_type = take_json_str(map, "mimeType")
                    .or_else(|| take_json_str(map, "mime_type"))
                    .unwrap_or_else(|| "application/octet-stream".to_string());
                let uri = take_json_str(map, "uri");
                Ok(Self::Image {
                    data,
                    mime_type,
                    uri,
                })
            }
            "audio" => {
                let Some(map) = value.as_object_mut() else {
                    return Ok(Self::Other(value));
                };
                let data = take_json_str(map, "data").unwrap_or_default();
                let mime_type = take_json_str(map, "mimeType")
                    .or_else(|| take_json_str(map, "mime_type"))
                    .unwrap_or_else(|| "application/octet-stream".to_string());
                Ok(Self::Audio { data, mime_type })
            }
            "resource_link" => {
                let Some(map) = value.as_object_mut() else {
                    return Ok(Self::Other(value));
                };
                let uri = take_json_str(map, "uri").unwrap_or_default();
                let name = take_json_str(map, "name").unwrap_or_default();
                let title = take_json_str(map, "title");
                let mime_type = take_json_str(map, "mimeType")
                    .or_else(|| take_json_str(map, "mime_type"));
                let description = take_json_str(map, "description");
                let size = map.get("size").and_then(Value::as_u64);
                Ok(Self::ResourceLink {
                    uri,
                    name,
                    title,
                    mime_type,
                    description,
                    size,
                })
            }
            "resource" => {
                if let Some(res) = value.get("resource")
                    && res.is_object()
                    && let Some(res_owned) = value.as_object_mut().and_then(|m| m.remove("resource"))
                {
                    if let Ok(resource) = serde_json::from_value::<EmbeddedResource>(res_owned) {
                        return Ok(Self::Resource { resource });
                    }
                    return Ok(Self::Other(value));
                }
                Ok(Self::Other(value))
            }
            _ => Ok(Self::Other(value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionPromptParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub prompt: Vec<ContentBlock>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    Other(String),
}

impl Serialize for StopReason {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let s = match self {
            Self::EndTurn => "end_turn",
            Self::MaxTokens => "max_tokens",
            Self::MaxTurnRequests => "max_turn_requests",
            Self::Refusal => "refusal",
            Self::Cancelled => "cancelled",
            Self::Other(other) => other.as_str(),
        };
        serializer.serialize_str(s)
    }
}

impl<'de> Deserialize<'de> for StopReason {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(match s.as_str() {
            "end_turn" => Self::EndTurn,
            "max_tokens" => Self::MaxTokens,
            "max_turn_requests" => Self::MaxTurnRequests,
            "refusal" => Self::Refusal,
            "cancelled" => Self::Cancelled,
            _ => Self::Other(s),
        })
    }
}

/// Token consumption and prompt cache telemetry returned by `session/prompt`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    #[serde(rename = "inputTokens", alias = "input_tokens", default)]
    pub input_tokens: u64,
    #[serde(rename = "outputTokens", alias = "output_tokens", default)]
    pub output_tokens: u64,
    #[serde(rename = "cachedReadTokens", alias = "cached_read_tokens", default)]
    pub cached_read_tokens: u64,
    #[serde(rename = "cachedWriteTokens", alias = "cached_write_tokens", default)]
    pub cached_write_tokens: u64,
    #[serde(rename = "thoughtTokens", alias = "thought_tokens", default)]
    pub thought_tokens: u64,
    #[serde(rename = "totalTokens", alias = "total_tokens", default)]
    pub total_tokens: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl TokenUsage {
    /// Total prompt tokens denominator handling both inclusive (`inputTokens` includes cached reads,
    /// as in Gemini/ACP) and exclusive (`cachedReadTokens` separate from `inputTokens`) backends.
    pub fn effective_input_tokens(&self) -> u64 {
        if self.cached_read_tokens > self.input_tokens {
            self.input_tokens
                .saturating_add(self.cached_read_tokens)
                .saturating_add(self.cached_write_tokens)
        } else {
            self.input_tokens
        }
    }

    /// Prompt cache hit ratio as a percentage in `0.0..=100.0`, or `None` when no input tokens were reported.
    pub fn cache_hit_percent(&self) -> Option<f64> {
        let denom = self.effective_input_tokens();
        if denom == 0 {
            None
        } else {
            Some((self.cached_read_tokens as f64 / denom as f64 * 100.0).clamp(0.0, 100.0))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionPromptResult {
    #[serde(rename = "stopReason", alias = "stop_reason")]
    pub stop_reason: StopReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// ============================================================================
// Streaming Session Updates (`session/update`)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other(String),
}

impl Serialize for ToolKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let s = match self {
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Delete => "delete",
            Self::Move => "move",
            Self::Search => "search",
            Self::Execute => "execute",
            Self::Think => "think",
            Self::Fetch => "fetch",
            Self::SwitchMode => "switch_mode",
            Self::Other(o) => o.as_str(),
        };
        serializer.serialize_str(s)
    }
}

impl<'de> Deserialize<'de> for ToolKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(match s.as_str() {
            "read" => Self::Read,
            "edit" => Self::Edit,
            "delete" => Self::Delete,
            "move" => Self::Move,
            "search" => Self::Search,
            "execute" => Self::Execute,
            "think" => Self::Think,
            "fetch" => Self::Fetch,
            "switch_mode" => Self::SwitchMode,
            _ => Self::Other(s),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCallStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Other(String),
}

impl Serialize for ToolCallStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let s = match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Other(o) => o.as_str(),
        };
        serializer.serialize_str(s)
    }
}

impl<'de> Deserialize<'de> for ToolCallStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(match s.as_str() {
            "pending" => Self::Pending,
            "in_progress" => Self::InProgress,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            _ => Self::Other(s),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallLocation {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolCallContent {
    Content {
        content: ContentBlock,
    },
    Diff {
        path: String,
        old_text: Option<String>,
        new_text: String,
    },
    Terminal {
        terminal_id: String,
    },
    Other(Value),
}

impl Serialize for ToolCallContent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = match self {
            Self::Content { content } => serde_json::json!({
                "type": "content",
                "content": content,
            }),
            Self::Diff {
                path,
                old_text,
                new_text,
            } => {
                let mut m = Map::new();
                m.insert("type".into(), Value::String("diff".into()));
                m.insert("path".into(), Value::String(path.clone()));
                if let Some(old) = old_text {
                    m.insert("oldText".into(), Value::String(old.clone()));
                }
                m.insert("newText".into(), Value::String(new_text.clone()));
                Value::Object(m)
            }
            Self::Terminal { terminal_id } => serde_json::json!({
                "type": "terminal",
                "terminalId": terminal_id,
            }),
            Self::Other(v) => v.clone(),
        };
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ToolCallContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        let Some(kind_str) = value.get("type").and_then(Value::as_str) else {
            return Ok(Self::Other(value));
        };
        let kind = kind_str.to_string();
        match kind.as_str() {
            "content" => {
                if let Some(c) = value.get("content")
                    && c.is_object()
                    && let Some(c_owned) = value.as_object_mut().and_then(|m| m.remove("content"))
                {
                    if let Ok(content) = serde_json::from_value::<ContentBlock>(c_owned) {
                        return Ok(Self::Content { content });
                    }
                    return Ok(Self::Other(value));
                }
                Ok(Self::Other(value))
            }
            "diff" => {
                let Some(map) = value.as_object_mut() else {
                    return Ok(Self::Other(value));
                };
                let path = take_json_str(map, "path").unwrap_or_default();
                let old_text =
                    take_json_str(map, "oldText").or_else(|| take_json_str(map, "old_text"));
                let new_text = take_json_str(map, "newText")
                    .or_else(|| take_json_str(map, "new_text"))
                    .unwrap_or_default();
                Ok(Self::Diff {
                    path,
                    old_text,
                    new_text,
                })
            }
            "terminal" => {
                let Some(map) = value.as_object_mut() else {
                    return Ok(Self::Other(value));
                };
                let terminal_id = take_json_str(map, "terminalId")
                    .or_else(|| take_json_str(map, "terminal_id"))
                    .unwrap_or_default();
                Ok(Self::Terminal { terminal_id })
            }
            _ => Ok(Self::Other(value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallInfo {
    #[serde(rename = "toolCallId", alias = "tool_call_id")]
    pub tool_call_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    #[serde(default)]
    pub content: Vec<ToolCallContent>,
    #[serde(default)]
    pub locations: Vec<ToolCallLocation>,
    #[serde(
        rename = "rawInput",
        alias = "raw_input",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub raw_input: Option<Value>,
    #[serde(
        rename = "rawOutput",
        alias = "raw_output",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub raw_output: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallUpdateInfo {
    #[serde(rename = "toolCallId", alias = "tool_call_id")]
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<ToolCallContent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<ToolCallLocation>>,
    #[serde(
        rename = "rawInput",
        alias = "raw_input",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub raw_input: Option<Value>,
    #[serde(
        rename = "rawOutput",
        alias = "raw_output",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub raw_output: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanEntryStatus {
    Pending,
    InProgress,
    Completed,
    Other(String),
}

impl Serialize for PlanEntryStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let s = match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Other(o) => o.as_str(),
        };
        serializer.serialize_str(s)
    }
}

impl<'de> Deserialize<'de> for PlanEntryStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(match s.as_str() {
            "pending" => Self::Pending,
            "in_progress" => Self::InProgress,
            "completed" => Self::Completed,
            _ => Self::Other(s),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    pub status: PlanEntryStatus,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AvailableCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Forward-compatible `session/update` payload.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionUpdate {
    UserMessageChunk {
        content: ContentBlock,
    },
    AgentMessageChunk {
        content: ContentBlock,
    },
    AgentThoughtChunk {
        content: ContentBlock,
    },
    ToolCall(ToolCallInfo),
    ToolCallUpdate(ToolCallUpdateInfo),
    Plan {
        entries: Vec<PlanEntry>,
    },
    AvailableCommandsUpdate {
        available_commands: Vec<AvailableCommand>,
    },
    CurrentModeUpdate {
        current_mode_id: String,
    },
    ConfigOptionUpdate {
        config_options: Vec<SessionConfigOption>,
    },
    SessionInfoUpdate {
        title: Option<String>,
        updated_at: Option<String>,
        raw: Value,
    },
    UsageUpdate {
        used: u64,
        size: u64,
        cost: Option<Value>,
        raw: Value,
    },
    Unknown {
        kind: String,
        raw: Value,
    },
}

impl Serialize for SessionUpdate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = match self {
            Self::UserMessageChunk { content } => serde_json::json!({
                "sessionUpdate": "user_message_chunk",
                "content": content,
            }),
            Self::AgentMessageChunk { content } => serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "content": content,
            }),
            Self::AgentThoughtChunk { content } => serde_json::json!({
                "sessionUpdate": "agent_thought_chunk",
                "content": content,
            }),
            Self::ToolCall(info) => {
                let mut v = serde_json::to_value(info).map_err(serde::ser::Error::custom)?;
                if let Some(obj) = v.as_object_mut() {
                    obj.insert(
                        "sessionUpdate".into(),
                        Value::String("tool_call".into()),
                    );
                }
                v
            }
            Self::ToolCallUpdate(info) => {
                let mut v = serde_json::to_value(info).map_err(serde::ser::Error::custom)?;
                if let Some(obj) = v.as_object_mut() {
                    obj.insert(
                        "sessionUpdate".into(),
                        Value::String("tool_call_update".into()),
                    );
                }
                v
            }
            Self::Plan { entries } => serde_json::json!({
                "sessionUpdate": "plan",
                "entries": entries,
            }),
            Self::AvailableCommandsUpdate { available_commands } => serde_json::json!({
                "sessionUpdate": "available_commands_update",
                "availableCommands": available_commands,
            }),
            Self::CurrentModeUpdate { current_mode_id } => serde_json::json!({
                "sessionUpdate": "current_mode_update",
                "currentModeId": current_mode_id,
            }),
            Self::ConfigOptionUpdate { config_options } => serde_json::json!({
                "sessionUpdate": "config_option_update",
                "configOptions": config_options,
            }),
            Self::SessionInfoUpdate {
                title, updated_at, ..
            } => {
                let mut m = Map::new();
                m.insert(
                    "sessionUpdate".into(),
                    Value::String("session_info_update".into()),
                );
                if let Some(t) = title {
                    m.insert("title".into(), Value::String(t.clone()));
                }
                if let Some(u) = updated_at {
                    m.insert("updatedAt".into(), Value::String(u.clone()));
                }
                Value::Object(m)
            }
            Self::UsageUpdate {
                used, size, cost, ..
            } => {
                let mut m = Map::new();
                m.insert(
                    "sessionUpdate".into(),
                    Value::String("usage_update".into()),
                );
                m.insert("used".into(), Value::from(*used));
                m.insert("size".into(), Value::from(*size));
                if let Some(c) = cost {
                    m.insert("cost".into(), c.clone());
                }
                Value::Object(m)
            }
            Self::Unknown { raw, .. } => raw.clone(),
        };
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SessionUpdate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        let kind = value
            .get("sessionUpdate")
            .or_else(|| value.get("session_update"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();

        match kind.as_str() {
            "user_message_chunk" => {
                let content = value
                    .as_object_mut()
                    .and_then(|m| m.remove("content"))
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(serde::de::Error::custom)?
                    .unwrap_or_else(|| ContentBlock::Other(Value::Null));
                Ok(Self::UserMessageChunk { content })
            }
            "agent_message_chunk" => {
                let content = value
                    .as_object_mut()
                    .and_then(|m| m.remove("content"))
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(serde::de::Error::custom)?
                    .unwrap_or_else(|| ContentBlock::Other(Value::Null));
                Ok(Self::AgentMessageChunk { content })
            }
            "agent_thought_chunk" => {
                let content = value
                    .as_object_mut()
                    .and_then(|m| m.remove("content"))
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(serde::de::Error::custom)?
                    .unwrap_or_else(|| ContentBlock::Other(Value::Null));
                Ok(Self::AgentThoughtChunk { content })
            }
            "tool_call" => {
                let info = serde_json::from_value::<ToolCallInfo>(value)
                    .map_err(serde::de::Error::custom)?;
                Ok(Self::ToolCall(info))
            }
            "tool_call_update" => {
                let info = serde_json::from_value::<ToolCallUpdateInfo>(value)
                    .map_err(serde::de::Error::custom)?;
                Ok(Self::ToolCallUpdate(info))
            }
            "plan" => {
                let entries = value
                    .as_object_mut()
                    .and_then(|m| m.remove("entries"))
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(serde::de::Error::custom)?
                    .unwrap_or_default();
                Ok(Self::Plan { entries })
            }
            "available_commands_update" => {
                let cmds_val = value.as_object_mut().and_then(|m| {
                    m.remove("availableCommands")
                        .or_else(|| m.remove("available_commands"))
                });
                let available_commands = cmds_val
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(serde::de::Error::custom)?
                    .unwrap_or_default();
                Ok(Self::AvailableCommandsUpdate { available_commands })
            }
            "current_mode_update" => {
                let current_mode_id = value
                    .as_object_mut()
                    .and_then(|m| {
                        take_json_str(m, "currentModeId")
                            .or_else(|| take_json_str(m, "current_mode_id"))
                    })
                    .unwrap_or_default();
                Ok(Self::CurrentModeUpdate { current_mode_id })
            }
            "config_option_update" => {
                let opts_val = value.as_object_mut().and_then(|m| {
                    m.remove("configOptions")
                        .or_else(|| m.remove("config_options"))
                });
                let config_options = opts_val
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(serde::de::Error::custom)?
                    .unwrap_or_default();
                Ok(Self::ConfigOptionUpdate { config_options })
            }
            "session_info_update" => {
                let title = value
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let updated_at = value
                    .get("updatedAt")
                    .or_else(|| value.get("updated_at"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok(Self::SessionInfoUpdate {
                    title,
                    updated_at,
                    raw: value,
                })
            }
            "usage_update" => {
                let used = value.get("used").and_then(Value::as_u64).unwrap_or(0);
                let size = value.get("size").and_then(Value::as_u64).unwrap_or(0);
                let cost = value.get("cost").cloned();
                Ok(Self::UsageUpdate {
                    used,
                    size,
                    cost,
                    raw: value,
                })
            }
            _ => Ok(Self::Unknown { kind, raw: value }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionUpdateNotification {
    #[serde(rename = "sessionId", alias = "session_id")]
    pub session_id: String,
    pub update: SessionUpdate,
}

// ============================================================================
// Incoming Requests: `session/request_permission`
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    Other(String),
}

impl Serialize for PermissionOptionKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let s = match self {
            Self::AllowOnce => "allow_once",
            Self::AllowAlways => "allow_always",
            Self::RejectOnce => "reject_once",
            Self::RejectAlways => "reject_always",
            Self::Other(o) => o.as_str(),
        };
        serializer.serialize_str(s)
    }
}

impl<'de> Deserialize<'de> for PermissionOptionKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(match s.as_str() {
            "allow_once" => Self::AllowOnce,
            "allow_always" => Self::AllowAlways,
            "reject_once" => Self::RejectOnce,
            "reject_always" => Self::RejectAlways,
            _ => Self::Other(s),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionOption {
    #[serde(rename = "optionId", alias = "option_id")]
    pub option_id: String,
    pub name: String,
    pub kind: PermissionOptionKind,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestPermissionParams {
    #[serde(rename = "sessionId", alias = "session_id")]
    pub session_id: String,
    #[serde(rename = "toolCall", alias = "tool_call")]
    pub tool_call: ToolCallUpdateInfo,
    #[serde(default)]
    pub options: Vec<PermissionOption>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PermissionOutcome {
    Cancelled,
    Selected {
        #[serde(rename = "optionId", alias = "option_id")]
        option_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestPermissionResult {
    pub outcome: PermissionOutcome,
}

impl RequestPermissionResult {
    pub fn selected(option_id: impl Into<String>) -> Self {
        Self {
            outcome: PermissionOutcome::Selected {
                option_id: option_id.into(),
            },
        }
    }

    pub fn cancelled() -> Self {
        Self {
            outcome: PermissionOutcome::Cancelled,
        }
    }
}
