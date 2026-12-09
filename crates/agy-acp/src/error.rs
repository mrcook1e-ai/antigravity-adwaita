use serde_json::Value;
use thiserror::Error;

/// Standard and ACP-specific JSON-RPC 2.0 error codes.
pub mod rpc_codes {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
    pub const AUTH_REQUIRED: i64 = -32000;
}

/// Errors produced by the `agy-acp` client, transport, or process supervisor.
#[derive(Debug, Error)]
pub enum AcpError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization/deserialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("JSON-RPC error {code}: {message}")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },

    #[error("ACP transport is closed")]
    TransportClosed,

    #[error("ACP request '{method}' timed out after {timeout_ms}ms")]
    Timeout { method: String, timeout_ms: u64 },

    #[error("ACP agent process exited unexpectedly (code: {code:?})")]
    ProcessExited { code: Option<i32>, stderr: String },

    #[error("ACP protocol error: {0}")]
    Protocol(String),

    #[error("ACP proxy configuration error: {0}")]
    Proxy(String),
}

impl AcpError {
    /// Returns true if the remote server signalled that authentication is required.
    pub fn is_auth_required(&self) -> bool {
        matches!(self, Self::Rpc { code, .. } if *code == rpc_codes::AUTH_REQUIRED)
    }
}

pub type Result<T> = std::result::Result<T, AcpError>;
