use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use tokio::fs::OpenOptions;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufWriter};
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::{debug, trace, warn};

use crate::error::{AcpError, Result, rpc_codes};
use crate::protocol::{JsonRpcErrorObject, RequestId};

const INCOMING_CHANNEL_CAPACITY: usize = 2048;
const WIRE_LOG_CHANNEL_CAPACITY: usize = 2048;
const WIRE_LOG_FLUSH_BATCH: usize = 64;
const READER_LINE_SHRINK_THRESHOLD: usize = 256 * 1024;
const READER_LINE_SHRINK_TARGET: usize = 64 * 1024;

/// Configuration for [`JsonRpcTransport`].
#[derive(Debug, Clone)]
pub struct TransportConfig {
    /// Default timeout for standard control RPCs (e.g. `initialize`, `session/new`).
    /// Long-running calls like `session/prompt` can explicitly pass `None`.
    pub default_request_timeout: Option<Duration>,
    /// Optional path to write raw NDJSON wire frames (`wire.jsonl`) with secret redaction.
    pub wire_log_path: Option<PathBuf>,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            default_request_timeout: Some(Duration::from_secs(30)),
            wire_log_path: None,
        }
    }
}

/// Incoming JSON-RPC 2.0 notification (`Agent -> Client`).
#[derive(Debug, Clone)]
pub struct IncomingNotification {
    pub method: String,
    pub params: Value,
}

/// Incoming JSON-RPC 2.0 request (`Agent -> Client`) with RAII responder.
#[derive(Debug)]
pub struct IncomingRequest {
    pub id: RequestId,
    pub method: String,
    pub params: Value,
    responder: RequestResponder,
}

impl IncomingRequest {
    /// Split into `(id, method, params, responder)` so the responder can be moved independently.
    pub fn into_parts(self) -> (RequestId, String, Value, RequestResponder) {
        (self.id, self.method, self.params, self.responder)
    }

    pub fn respond_ok(self, result: Value) -> Result<()> {
        self.responder.respond_ok(result)
    }

    pub fn respond_err(self, code: i64, message: impl Into<String>, data: Option<Value>) -> Result<()> {
        self.responder.respond_err(code, message, data)
    }
}

/// Sends a single JSON-RPC response back to the remote peer.
///
/// If dropped without calling [`respond_ok`](Self::respond_ok) or
/// [`respond_err`](Self::respond_err), automatically sends an internal error
/// response (`-32603`) so the remote agent never deadlocks waiting for a reply.
#[derive(Debug)]
pub struct RequestResponder {
    id: RequestId,
    outbound_tx: mpsc::UnboundedSender<OutboundFrame>,
    wire_logger: Option<Arc<WireLogger>>,
    sent: bool,
}

impl RequestResponder {
    pub fn request_id(&self) -> &RequestId {
        &self.id
    }

    pub fn respond_ok(mut self, result: Value) -> Result<()> {
        self.sent = true;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": self.id,
            "result": result,
        });
        send_payload_blocking_free(&self.outbound_tx, &self.wire_logger, payload)
    }

    pub fn respond_err(
        mut self,
        code: i64,
        message: impl Into<String>,
        data: Option<Value>,
    ) -> Result<()> {
        self.sent = true;
        let mut err_obj = Map::new();
        err_obj.insert("code".into(), Value::from(code));
        err_obj.insert("message".into(), Value::String(message.into()));
        if let Some(d) = data {
            err_obj.insert("data".into(), d);
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "id": self.id,
            "error": Value::Object(err_obj),
        });
        send_payload_blocking_free(&self.outbound_tx, &self.wire_logger, payload)
    }
}

impl Drop for RequestResponder {
    fn drop(&mut self) {
        if !self.sent {
            let payload = json!({
                "jsonrpc": "2.0",
                "id": self.id,
                "error": {
                    "code": rpc_codes::INTERNAL_ERROR,
                    "message": "Client dropped incoming request without responding"
                }
            });
            let _ = send_payload_blocking_free(&self.outbound_tx, &self.wire_logger, payload);
        }
    }
}

#[derive(Debug)]
enum OutboundFrame {
    Line(String),
    Shutdown,
}

fn send_payload_blocking_free(
    tx: &mpsc::UnboundedSender<OutboundFrame>,
    wire_logger: &Option<Arc<WireLogger>>,
    payload: Value,
) -> Result<()> {
    let line = serde_json::to_string(&payload)?;
    if let Some(logger) = wire_logger {
        logger.log_owned("out", payload);
    }
    tx.send(OutboundFrame::Line(line))
        .map_err(|_| AcpError::TransportClosed)
}

#[derive(Debug)]
struct WireLogEntry {
    ts_ms: u64,
    dir: &'static str,
    payload: Value,
}

/// Optional async NDJSON wire logger with bounded channel, buffered I/O, and secret key redaction.
#[derive(Debug)]
struct WireLogger {
    tx: mpsc::Sender<WireLogEntry>,
}

impl WireLogger {
    fn spawn(path: PathBuf) -> Self {
        let (tx, mut rx) = mpsc::channel::<WireLogEntry>(WIRE_LOG_CHANNEL_CAPACITY);
        tokio::spawn(async move {
            if let Some(parent) = path.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .await;
            let Ok(file) = file else {
                warn!(path = %path.display(), "Failed to open ACP wire log file");
                return;
            };
            let mut writer = BufWriter::with_capacity(32 * 1024, file);
            let mut buf = Vec::<u8>::with_capacity(1024);

            while let Some(first) = rx.recv().await {
                if !write_wire_entry(&mut writer, &mut buf, first).await {
                    break;
                }
                let mut written = 1usize;
                while written < WIRE_LOG_FLUSH_BATCH {
                    match rx.try_recv() {
                        Ok(next) => {
                            if !write_wire_entry(&mut writer, &mut buf, next).await {
                                let _ = writer.flush().await;
                                return;
                            }
                            written += 1;
                        }
                        Err(_) => break,
                    }
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
            let _ = writer.flush().await;
        });
        Self { tx }
    }

    fn log_owned(&self, dir: &'static str, payload: Value) {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let _ = self.tx.try_send(WireLogEntry { ts_ms, dir, payload });
    }

    fn log_cloned(&self, dir: &'static str, payload: &Value) {
        self.log_owned(dir, payload.clone());
    }
}

async fn write_wire_entry<W: AsyncWrite + Unpin>(
    writer: &mut BufWriter<W>,
    buf: &mut Vec<u8>,
    mut entry: WireLogEntry,
) -> bool {
    redact_secrets_in_place(&mut entry.payload);
    buf.clear();
    if serde_json::to_writer(
        &mut *buf,
        &json!({
            "ts_ms": entry.ts_ms,
            "dir": entry.dir,
            "payload": entry.payload,
        }),
    )
    .is_ok()
    {
        buf.push(b'\n');
        return writer.write_all(buf).await.is_ok();
    }
    true
}

fn redact_secrets_in_place(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_secret_key(k) && v.is_string() {
                    *v = Value::String("[REDACTED]".into());
                } else {
                    redact_secrets_in_place(v);
                }
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                redact_secrets_in_place(v);
            }
        }
        _ => {}
    }
}

/// Recursively masks string values under sensitive key names before writing wire logs.
/// Numeric counters such as `inputTokens` / `cachedReadTokens` are preserved.
pub fn redact_secrets(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if is_secret_key(k) && v.is_string() {
                    out.insert(k.clone(), Value::String("[REDACTED]".into()));
                } else {
                    out.insert(k.clone(), redact_secrets(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(redact_secrets).collect()),
        other => other.clone(),
    }
}

fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if lower.ends_with("tokens") || lower.contains("token_count") || lower.contains("tokencount") {
        return false;
    }
    lower.contains("token")
        || lower.contains("apikey")
        || lower.contains("api_key")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("authorization")
        || lower.contains("credential")
        || lower.contains("cookie")
}

/// Incoming event channels returned when constructing a [`JsonRpcTransport`].
pub struct RpcChannels {
    pub requests: mpsc::Receiver<IncomingRequest>,
    pub notifications: mpsc::Receiver<IncomingNotification>,
}

type PendingMap = Arc<Mutex<HashMap<RequestId, oneshot::Sender<Result<Value>>>>>;

/// Cloneable handle to a bidirectional NDJSON JSON-RPC 2.0 transport.
#[derive(Clone, Debug)]
pub struct JsonRpcTransport {
    next_id: Arc<AtomicI64>,
    closed: Arc<AtomicBool>,
    pending: PendingMap,
    outbound_tx: mpsc::UnboundedSender<OutboundFrame>,
    default_timeout: Option<Duration>,
    wire_logger: Option<Arc<WireLogger>>,
}

impl JsonRpcTransport {
    /// Spawns background reader and writer tasks over any async NDJSON streams.
    pub fn spawn<R, W>(reader: R, writer: W, config: TransportConfig) -> (Self, RpcChannels)
    where
        R: AsyncBufRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (outbound_tx, outbound_rx) = mpsc::unbounded_channel::<OutboundFrame>();
        let (req_tx, req_rx) = mpsc::channel::<IncomingRequest>(INCOMING_CHANNEL_CAPACITY);
        let (notif_tx, notif_rx) = mpsc::channel::<IncomingNotification>(INCOMING_CHANNEL_CAPACITY);

        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let wire_logger = config.wire_log_path.map(|p| Arc::new(WireLogger::spawn(p)));

        tokio::spawn(writer_task(
            writer,
            outbound_rx,
            Arc::clone(&closed),
            Arc::clone(&pending),
        ));

        tokio::spawn(reader_task(
            reader,
            Arc::clone(&pending),
            Arc::clone(&closed),
            outbound_tx.clone(),
            req_tx,
            notif_tx,
            wire_logger.clone(),
        ));

        let transport = Self {
            next_id: Arc::new(AtomicI64::new(1)),
            closed,
            pending,
            outbound_tx,
            default_timeout: config.default_request_timeout,
            wire_logger,
        };

        let channels = RpcChannels {
            requests: req_rx,
            notifications: notif_rx,
        };

        (transport, channels)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.outbound_tx.is_closed()
    }

    /// Sends a JSON-RPC request using the transport's default timeout.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        self.request_with_timeout(method, params, self.default_timeout)
            .await
    }

    /// Sends a JSON-RPC request with an explicit timeout (`None` = wait indefinitely).
    pub async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value> {
        if self.is_closed() {
            return Err(AcpError::TransportClosed);
        }

        let id = RequestId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let line = serde_json::to_string(&payload)?;

        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock().await;
            if self.is_closed() {
                return Err(AcpError::TransportClosed);
            }
            guard.insert(id.clone(), tx);
        }

        if let Some(logger) = &self.wire_logger {
            logger.log_owned("out", payload);
        }

        if self.outbound_tx.send(OutboundFrame::Line(line)).is_err() {
            self.pending.lock().await.remove(&id);
            return Err(AcpError::TransportClosed);
        }

        let result = match timeout {
            Some(dur) => match tokio::time::timeout(dur, rx).await {
                Ok(Ok(res)) => res,
                Ok(Err(_)) => Err(AcpError::TransportClosed),
                Err(_) => {
                    self.pending.lock().await.remove(&id);
                    Err(AcpError::Timeout {
                        method: method.to_string(),
                        timeout_ms: dur.as_millis() as u64,
                    })
                }
            },
            None => match rx.await {
                Ok(res) => res,
                Err(_) => Err(AcpError::TransportClosed),
            },
        };

        result
    }

    /// Sends a JSON-RPC 2.0 notification (no response expected).
    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        if self.is_closed() {
            return Err(AcpError::TransportClosed);
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let line = serde_json::to_string(&payload)?;
        if let Some(logger) = &self.wire_logger {
            logger.log_owned("out", payload);
        }
        self.outbound_tx
            .send(OutboundFrame::Line(line))
            .map_err(|_| AcpError::TransportClosed)
    }

    /// Signals the writer task to flush and close the outbound stream (stdin EOF).
    pub async fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.outbound_tx.send(OutboundFrame::Shutdown);
    }
}

async fn writer_task<W>(
    mut writer: W,
    mut rx: mpsc::UnboundedReceiver<OutboundFrame>,
    closed: Arc<AtomicBool>,
    pending: PendingMap,
) where
    W: AsyncWrite + Unpin + Send + 'static,
{
    while let Some(frame) = rx.recv().await {
        match frame {
            OutboundFrame::Line(line) => {
                trace!(bytes = line.len(), "ACP -> wire");
                if writer.write_all(line.as_bytes()).await.is_err()
                    || writer.write_all(b"\n").await.is_err()
                    || writer.flush().await.is_err()
                {
                    debug!("ACP writer stream closed");
                    break;
                }
            }
            OutboundFrame::Shutdown => {
                let _ = writer.flush().await;
                let _ = writer.shutdown().await;
                break;
            }
        }
    }

    closed.store(true, Ordering::Release);
    fail_all_pending(&pending).await;
}

async fn reader_task<R>(
    mut reader: R,
    pending: PendingMap,
    closed: Arc<AtomicBool>,
    outbound_tx: mpsc::UnboundedSender<OutboundFrame>,
    req_tx: mpsc::Sender<IncomingRequest>,
    notif_tx: mpsc::Sender<IncomingNotification>,
    wire_logger: Option<Arc<WireLogger>>,
) where
    R: AsyncBufRead + Unpin + Send + 'static,
{
    let mut line = String::new();
    loop {
        line.clear();
        if line.capacity() > READER_LINE_SHRINK_THRESHOLD {
            line.shrink_to(READER_LINE_SHRINK_TARGET);
        }
        match reader.read_line(&mut line).await {
            Ok(0) => {
                debug!("ACP reader reached EOF");
                break;
            }
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed: Value = match serde_json::from_str(trimmed) {
                    Ok(v) => v,
                    Err(err) => {
                        warn!(error = %err, line = trimmed, "Ignoring non-JSON line on ACP stdout");
                        continue;
                    }
                };
                if let Some(logger) = &wire_logger {
                    logger.log_cloned("in", &parsed);
                }
                dispatch_incoming(parsed, &pending, &outbound_tx, &req_tx, &notif_tx, &wire_logger)
                    .await;
            }
            Err(err) => {
                debug!(error = %err, "ACP reader I/O error");
                break;
            }
        }
    }

    closed.store(true, Ordering::Release);
    fail_all_pending(&pending).await;
}

async fn dispatch_incoming(
    mut msg: Value,
    pending: &PendingMap,
    outbound_tx: &mpsc::UnboundedSender<OutboundFrame>,
    req_tx: &mpsc::Sender<IncomingRequest>,
    notif_tx: &mpsc::Sender<IncomingNotification>,
    wire_logger: &Option<Arc<WireLogger>>,
) {
    let Some(obj) = msg.as_object_mut() else {
        warn!("Ignoring non-object JSON-RPC frame");
        return;
    };

    let method = if matches!(obj.get("method"), Some(Value::String(_))) {
        match obj.remove("method") {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    } else {
        None
    };
    let id = obj.get("id").filter(|v| !v.is_null()).and_then(|v| match v {
        Value::Number(n) => n.as_i64().map(RequestId::Number),
        Value::String(s) => Some(RequestId::String(s.clone())),
        _ => None,
    });

    match (method, id) {
        // Response to a Client -> Agent request
        (None, Some(req_id)) => {
            let sender = pending.lock().await.remove(&req_id);
            let Some(tx) = sender else {
                warn!(id = %req_id, "Received JSON-RPC response for unknown or timed-out request");
                return;
            };
            if let Some(err_val) = obj.remove("error") {
                match serde_json::from_value::<JsonRpcErrorObject>(err_val) {
                    Ok(rpc_err) => {
                        let _ = tx.send(Err(AcpError::Rpc {
                            code: rpc_err.code,
                            message: rpc_err.message,
                            data: rpc_err.data,
                        }));
                    }
                    Err(e) => {
                        let _ = tx.send(Err(AcpError::Protocol(format!(
                            "Malformed JSON-RPC error object: {e}"
                        ))));
                    }
                }
            } else {
                let result = obj.remove("result").unwrap_or(Value::Null);
                let _ = tx.send(Ok(result));
            }
        }
        // Incoming Agent -> Client request
        (Some(method), Some(req_id)) => {
            let params = obj.remove("params").unwrap_or(Value::Null);
            let responder = RequestResponder {
                id: req_id.clone(),
                outbound_tx: outbound_tx.clone(),
                wire_logger: wire_logger.clone(),
                sent: false,
            };
            let req = IncomingRequest {
                id: req_id,
                method: method.clone(),
                params,
                responder,
            };
            if let Err(send_err) = req_tx.send(req).await {
                let dropped = send_err.0;
                let _ = dropped.respond_err(
                    rpc_codes::METHOD_NOT_FOUND,
                    format!("Client has no handler registered for '{method}'"),
                    None,
                );
            }
        }
        // Incoming Agent -> Client notification
        (Some(method), None) => {
            let params = obj.remove("params").unwrap_or(Value::Null);
            if notif_tx
                .send(IncomingNotification { method, params })
                .await
                .is_err()
            {
                trace!("Notification receiver dropped");
            }
        }
        (None, None) => {
            warn!("Ignoring JSON-RPC frame with neither 'method' nor 'id'");
        }
    }
}

async fn fail_all_pending(pending: &PendingMap) {
    let mut guard = pending.lock().await;
    for (_, tx) in guard.drain() {
        let _ = tx.send(Err(AcpError::TransportClosed));
    }
}
