use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, warn};

use crate::error::{AcpError, Result, rpc_codes};
use crate::process::{AgentCommand, ExitStatusInfo, ProcessSupervisor};
use crate::protocol::{
    AgentCapabilities, AuthenticateParams, ContentBlock, InitializeParams, InitializeResult,
    RequestId, RequestPermissionParams, RequestPermissionResult, SessionCancelParams,
    SessionCloseParams, SessionForkParams, SessionForkResult, SessionListParams,
    SessionListResult, SessionLoadParams, SessionLoadResult, SessionNewParams, SessionNewResult,
    SessionPromptParams, SessionPromptResult, SessionResumeParams, SessionResumeResult,
    SessionSetConfigOptionParams, SessionSetConfigOptionResult, SessionSetModeParams,
    SessionUpdateNotification,
};
use crate::rpc::{
    IncomingNotification, IncomingRequest, JsonRpcTransport, RequestResponder, RpcChannels,
    TransportConfig,
};

const EVENT_CHANNEL_CAPACITY: usize = 2048;
/// Generous timeout for `session/load` and `session/resume` because replaying large sessions
/// with hundreds of turns and tool outputs can take significantly longer than standard control RPCs.
const SESSION_LOAD_TIMEOUT: Duration = Duration::from_secs(180);

/// Typed incoming `session/request_permission` request from the agent.
///
/// If dropped without calling [`select_option`](Self::select_option),
/// [`cancel`](Self::cancel), or [`respond`](Self::respond), automatically
/// replies with `PermissionOutcome::Cancelled` so the agent is never left hanging.
#[derive(Debug)]
pub struct PermissionRequest {
    pub request_id: RequestId,
    pub params: RequestPermissionParams,
    responder: Option<RequestResponder>,
}

impl PermissionRequest {
    pub fn select_option(self, option_id: impl Into<String>) -> Result<()> {
        self.respond(RequestPermissionResult::selected(option_id))
    }

    pub fn cancel(self) -> Result<()> {
        self.respond(RequestPermissionResult::cancelled())
    }

    pub fn respond(mut self, result: RequestPermissionResult) -> Result<()> {
        let Some(responder) = self.responder.take() else {
            return Ok(());
        };
        let val = serde_json::to_value(result)?;
        responder.respond_ok(val)
    }
}

impl Drop for PermissionRequest {
    fn drop(&mut self) {
        if let Some(responder) = self.responder.take() {
            if let Ok(val) = serde_json::to_value(RequestPermissionResult::cancelled()) {
                let _ = responder.respond_ok(val);
            }
        }
    }
}

/// Deterministic synchronization marker inserted into the [`AcpEvent`] stream by
/// [`AcpClient::flush_events`].
///
/// Resolving (or dropping) this barrier notifies the caller that every notification
/// received prior to the barrier has been delivered and processed in FIFO order.
#[derive(Debug)]
pub struct FlushBarrier {
    ack: Option<oneshot::Sender<()>>,
}

impl FlushBarrier {
    fn new(ack: oneshot::Sender<()>) -> Self {
        Self { ack: Some(ack) }
    }

    /// Explicitly marks all preceding events as flushed to downstream consumers.
    pub fn complete(mut self) {
        if let Some(tx) = self.ack.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for FlushBarrier {
    fn drop(&mut self) {
        if let Some(tx) = self.ack.take() {
            let _ = tx.send(());
        }
    }
}

/// High-level event stream emitted by [`AcpClient`].
#[derive(Debug)]
pub enum AcpEvent {
    SessionUpdate(SessionUpdateNotification),
    PermissionRequest(PermissionRequest),
    OtherNotification(IncomingNotification),
    OtherRequest(IncomingRequest),
    FlushBarrier(FlushBarrier),
    ProcessExited {
        status: Option<ExitStatusInfo>,
        stderr_tail: String,
    },
    TransportClosed,
}

/// Cloneable high-level asynchronous client for ACP-compatible agents (`agy acp`, `opencode acp`, ...).
#[derive(Clone, Debug)]
pub struct AcpClient {
    transport: JsonRpcTransport,
    supervisor: Option<ProcessSupervisor>,
    init_result: Arc<RwLock<Option<InitializeResult>>>,
    flush_tx: mpsc::UnboundedSender<oneshot::Sender<()>>,
}

impl AcpClient {
    /// Spawns an ACP agent subprocess and returns a connected client + event receiver.
    pub fn spawn(
        cmd: &AgentCommand,
        config: TransportConfig,
    ) -> Result<(Self, mpsc::Receiver<AcpEvent>)> {
        let spawned = ProcessSupervisor::spawn(cmd)?;
        let (transport, channels) = JsonRpcTransport::spawn(spawned.stdout, spawned.stdin, config);
        let (flush_tx, flush_rx) = mpsc::unbounded_channel();
        let events = spawn_event_router(channels, Some(spawned.supervisor.clone()), flush_rx);

        let client = Self {
            transport,
            supervisor: Some(spawned.supervisor),
            init_result: Arc::new(RwLock::new(None)),
            flush_tx,
        };

        Ok((client, events))
    }

    /// Creates a client over arbitrary async NDJSON streams (ideal for `tokio::io::duplex` tests).
    pub fn from_streams<R, W>(
        reader: R,
        writer: W,
        config: TransportConfig,
    ) -> (Self, mpsc::Receiver<AcpEvent>)
    where
        R: AsyncBufRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (transport, channels) = JsonRpcTransport::spawn(reader, writer, config);
        let (flush_tx, flush_rx) = mpsc::unbounded_channel();
        let events = spawn_event_router(channels, None, flush_rx);

        let client = Self {
            transport,
            supervisor: None,
            init_result: Arc::new(RwLock::new(None)),
            flush_tx,
        };

        (client, events)
    }

    pub fn transport(&self) -> &JsonRpcTransport {
        &self.transport
    }

    pub fn supervisor(&self) -> Option<&ProcessSupervisor> {
        self.supervisor.as_ref()
    }

    pub fn is_connected(&self) -> bool {
        !self.transport.is_closed()
    }

    /// Returns cached `initialize` response after [`initialize`](Self::initialize) succeeds.
    pub fn initialize_result(&self) -> Option<InitializeResult> {
        self.init_result.read().ok().and_then(|g| g.clone())
    }

    /// Returns negotiated [`AgentCapabilities`] if `initialize` has completed.
    pub fn capabilities(&self) -> Option<AgentCapabilities> {
        self.initialize_result().map(|r| r.capabilities())
    }

    /// Returns recent stderr lines from the supervised agent process (if spawned via [`spawn`](Self::spawn)).
    pub fn stderr_lines(&self) -> Vec<String> {
        self.supervisor
            .as_ref()
            .map(|s| s.stderr().lines())
            .unwrap_or_default()
    }

    /// Performs the ACP `initialize` handshake and caches negotiated capabilities.
    pub async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        let result: InitializeResult = self.call("initialize", &params).await?;
        if let Ok(mut guard) = self.init_result.write() {
            *guard = Some(result.clone());
        }
        Ok(result)
    }

    /// Invokes ACP `authenticate` (no timeout since interactive OAuth can take time).
    pub async fn authenticate(&self, method_id: impl Into<String>) -> Result<Value> {
        let params = AuthenticateParams {
            method_id: method_id.into(),
        };
        self.transport
            .request_with_timeout("authenticate", serde_json::to_value(params)?, None)
            .await
    }

    pub async fn session_new(&self, params: SessionNewParams) -> Result<SessionNewResult> {
        self.call("session/new", &params).await
    }

    pub async fn session_list(&self, params: SessionListParams) -> Result<SessionListResult> {
        self.call("session/list", &params).await
    }

    pub async fn session_load(&self, params: SessionLoadParams) -> Result<SessionLoadResult> {
        self.call_with_timeout("session/load", &params, Some(SESSION_LOAD_TIMEOUT))
            .await
    }

    pub async fn session_resume(&self, params: SessionResumeParams) -> Result<SessionResumeResult> {
        self.call_with_timeout("session/resume", &params, Some(SESSION_LOAD_TIMEOUT))
            .await
    }

    pub async fn session_fork(&self, params: SessionForkParams) -> Result<SessionForkResult> {
        self.call("session/fork", &params).await
    }

    pub async fn session_close(&self, session_id: impl Into<String>) -> Result<()> {
        let params = SessionCloseParams {
            session_id: session_id.into(),
        };
        let _: Value = self.call("session/close", &params).await?;
        Ok(())
    }

    /// Sends a prompt turn to an active session. Runs without a fixed RPC timeout
    /// because agent turns may run tools or wait for user permission approvals.
    pub async fn session_prompt(&self, params: SessionPromptParams) -> Result<SessionPromptResult> {
        let raw = self
            .transport
            .request_with_timeout("session/prompt", serde_json::to_value(params)?, None)
            .await?;
        Ok(serde_json::from_value(raw)?)
    }

    /// Convenience helper to send a single plain-text prompt turn.
    pub async fn session_prompt_text(
        &self,
        session_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<SessionPromptResult> {
        self.session_prompt(SessionPromptParams {
            session_id: session_id.into(),
            prompt: vec![ContentBlock::text(text)],
            meta: None,
        })
        .await
    }

    /// Sends the `session/cancel` notification to interrupt an in-flight prompt turn.
    pub async fn session_cancel(&self, session_id: impl Into<String>) -> Result<()> {
        let params = SessionCancelParams {
            session_id: session_id.into(),
        };
        self.transport
            .notify("session/cancel", serde_json::to_value(params)?)
            .await
    }

    pub async fn session_set_mode(
        &self,
        session_id: impl Into<String>,
        mode_id: impl Into<String>,
    ) -> Result<()> {
        let params = SessionSetModeParams {
            session_id: session_id.into(),
            mode_id: mode_id.into(),
        };
        let _: Value = self.call("session/set_mode", &params).await?;
        Ok(())
    }

    pub async fn session_set_config_option(
        &self,
        session_id: impl Into<String>,
        config_id: impl Into<String>,
        value: Value,
    ) -> Result<SessionSetConfigOptionResult> {
        let params = SessionSetConfigOptionParams {
            session_id: session_id.into(),
            config_id: config_id.into(),
            value,
        };
        self.call("session/set_config_option", &params).await
    }

    /// Waits until all ACP notifications/requests received prior to this call have been routed
    /// through the event stream and acknowledged by the event consumer.
    ///
    /// Used after `session/load` or `session/resume` so replayed `session/update` notifications
    /// are guaranteed to be delivered strictly before the UI marks history replay finished.
    pub async fn flush_events(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self.flush_tx.send(ack_tx).is_ok() {
            let _ = ack_rx.await;
        }
    }

    /// Gracefully closes stdin and stops the supervised subprocess (if any).
    pub async fn shutdown(&self) -> Option<ExitStatusInfo> {
        self.transport.shutdown().await;
        if let Some(sup) = &self.supervisor {
            sup.shutdown(Duration::from_secs(3)).await
        } else {
            None
        }
    }

    async fn call<P: Serialize, R: DeserializeOwned>(&self, method: &str, params: &P) -> Result<R> {
        let raw = self
            .transport
            .request(method, serde_json::to_value(params)?)
            .await?;
        match serde_json::from_value(raw) {
            Ok(parsed) => Ok(parsed),
            Err(err) => Err(AcpError::Json(err)),
        }
    }

    async fn call_with_timeout<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
        timeout: Option<Duration>,
    ) -> Result<R> {
        let raw = self
            .transport
            .request_with_timeout(method, serde_json::to_value(params)?, timeout)
            .await?;
        match serde_json::from_value(raw) {
            Ok(parsed) => Ok(parsed),
            Err(err) => Err(AcpError::Json(err)),
        }
    }
}

fn spawn_event_router(
    mut channels: RpcChannels,
    supervisor: Option<ProcessSupervisor>,
    mut flush_rx: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
) -> mpsc::Receiver<AcpEvent> {
    let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);

    tokio::spawn(async move {
        let mut exit_rx = supervisor.as_ref().map(ProcessSupervisor::subscribe_exit);
        let mut notifs_open = true;
        let mut reqs_open = true;
        let mut flush_open = true;
        let mut exit_reported = false;

        while notifs_open || reqs_open {
            tokio::select! {
                biased;
                maybe_notif = channels.notifications.recv(), if notifs_open => {
                    match maybe_notif {
                        Some(notif) => {
                            let ev = route_notification(notif);
                            if event_tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        None => notifs_open = false,
                    }
                }
                maybe_req = channels.requests.recv(), if reqs_open => {
                    match maybe_req {
                        Some(req) => {
                            if let Some(ev) = route_request(req) {
                                if event_tx.send(ev).await.is_err() {
                                    return;
                                }
                            }
                        }
                        None => reqs_open = false,
                    }
                }
                maybe_flush = flush_rx.recv(), if flush_open => {
                    match maybe_flush {
                        Some(ack_tx) => {
                            while notifs_open {
                                match channels.notifications.try_recv() {
                                    Ok(notif) => {
                                        let ev = route_notification(notif);
                                        if event_tx.send(ev).await.is_err() {
                                            return;
                                        }
                                    }
                                    Err(mpsc::error::TryRecvError::Empty) => break,
                                    Err(mpsc::error::TryRecvError::Disconnected) => {
                                        notifs_open = false;
                                    }
                                }
                            }
                            while reqs_open {
                                match channels.requests.try_recv() {
                                    Ok(req) => {
                                        if let Some(ev) = route_request(req) {
                                            if event_tx.send(ev).await.is_err() {
                                                return;
                                            }
                                        }
                                    }
                                    Err(mpsc::error::TryRecvError::Empty) => break,
                                    Err(mpsc::error::TryRecvError::Disconnected) => {
                                        reqs_open = false;
                                    }
                                }
                            }
                            if event_tx
                                .send(AcpEvent::FlushBarrier(FlushBarrier::new(ack_tx)))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        None => flush_open = false,
                    }
                }
                changed = async {
                    match &mut exit_rx {
                        Some(rx) => rx.changed().await,
                        None => std::future::pending().await,
                    }
                }, if !exit_reported && exit_rx.is_some() => {
                    exit_reported = true;
                    if changed.is_ok() {
                        let status = exit_rx.as_ref().and_then(|rx| rx.borrow().clone());
                        let stderr_tail = supervisor
                            .as_ref()
                            .map(|s| s.stderr().joined())
                            .unwrap_or_default();
                        let _ = event_tx.send(AcpEvent::ProcessExited { status, stderr_tail }).await;
                    }
                }
            }
        }

        // If the transport closed because the process exited, emit ProcessExited before TransportClosed if available.
        if !exit_reported {
            if let Some(sup) = &supervisor {
                if let Some(status) = sup.exit_status() {
                    let _ = event_tx
                        .send(AcpEvent::ProcessExited {
                            status: Some(status),
                            stderr_tail: sup.stderr().joined(),
                        })
                        .await;
                }
            }
        }

        debug!("ACP event router closing");
        let _ = event_tx.send(AcpEvent::TransportClosed).await;
    });

    event_rx
}

fn route_notification(notif: IncomingNotification) -> AcpEvent {
    if notif.method == "session/update" {
        match serde_json::from_value::<SessionUpdateNotification>(notif.params) {
            Ok(update) => return AcpEvent::SessionUpdate(update),
            Err(err) => {
                warn!(error = %err, "Failed to parse session/update notification; dropping malformed payload");
                return AcpEvent::OtherNotification(IncomingNotification {
                    method: notif.method,
                    params: Value::Null,
                });
            }
        }
    }
    AcpEvent::OtherNotification(notif)
}

fn route_request(req: IncomingRequest) -> Option<AcpEvent> {
    if req.method == "session/request_permission" {
        let (request_id, _method, params_val, responder) = req.into_parts();
        match serde_json::from_value::<RequestPermissionParams>(params_val) {
            Ok(params) => {
                return Some(AcpEvent::PermissionRequest(PermissionRequest {
                    request_id,
                    params,
                    responder: Some(responder),
                }));
            }
            Err(err) => {
                warn!(error = %err, "Invalid session/request_permission params");
                let _ = responder.respond_err(
                    rpc_codes::INVALID_PARAMS,
                    format!("Invalid session/request_permission params: {err}"),
                    None,
                );
                return None;
            }
        }
    }
    Some(AcpEvent::OtherRequest(req))
}
