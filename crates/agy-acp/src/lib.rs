//! Asynchronous Rust client for the Agent Client Protocol (ACP) over stdio NDJSON.
//!
//! Designed primarily for Google Antigravity (`agy acp --stdio`) while remaining
//! compatible with other ACP-compliant agents such as `opencode acp`.

pub mod client;
pub mod error;
pub mod mock;
pub mod process;
pub mod protocol;
pub mod proxy;
pub mod quota;
pub mod rpc;

pub use client::{AcpClient, AcpEvent, FlushBarrier, PermissionRequest};
pub use error::{AcpError, Result, rpc_codes};
pub use process::{AgentCommand, AgyLaunchOptions, ExitStatusInfo, ProcessSupervisor};
pub use protocol::{
    ACP_PROTOCOL_VERSION, AgentCapabilities, AuthMethod, AvailableCommand, ContentBlock,
    InitializeParams, InitializeResult, PermissionOption, PermissionOptionKind, PermissionOutcome,
    PlanEntry, PlanEntryStatus, RequestId, RequestPermissionParams, RequestPermissionResult,
    SessionConfigOption, SessionConfigSelectOption, SessionForkParams, SessionForkResult,
    SessionListParams, SessionListResult, SessionLoadParams, SessionLoadResult, SessionMode,
    SessionModesState, SessionNewParams, SessionNewResult, SessionPromptParams,
    SessionPromptResult, SessionResumeParams, SessionResumeResult, SessionSetConfigOptionParams,
    SessionSetConfigOptionResult, SessionSummary, SessionUpdate, SessionUpdateNotification,
    StopReason, TokenUsage, ToolCallContent, ToolCallInfo, ToolCallLocation, ToolCallStatus,
    ToolCallUpdateInfo, ToolKind,
};
pub use proxy::{
    DEFAULT_NO_PROXY, PoolProxyEntry, ProxyConfig, ProxyMode, ProxySource, ResolvedProxy,
    load_agy_proxy_pool, redact_proxy_url,
};
pub use quota::{AccountInfo, QuotaBucket, QuotaGroup, QuotaSnapshot, fetch_agy_quota};
pub use rpc::{JsonRpcTransport, TransportConfig};
