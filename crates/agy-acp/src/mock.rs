//! Deterministic in-process / stdio mock ACP server for testing and offline UI development.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex, Notify, mpsc, oneshot};

use crate::error::rpc_codes;
use crate::protocol::{
    ContentBlock, PermissionOption, PermissionOptionKind, PlanEntry, PlanEntryStatus, RequestId,
    RequestPermissionResult, SessionUpdate, ToolCallContent, ToolCallInfo, ToolCallLocation,
    ToolCallStatus, ToolCallUpdateInfo, ToolKind,
};

#[derive(Debug, Clone)]
pub struct MockServerConfig {
    /// Artificial delay between streamed chunks. Use `Duration::ZERO` in fast unit tests.
    pub chunk_delay: Duration,
}

impl Default for MockServerConfig {
    fn default() -> Self {
        Self {
            chunk_delay: Duration::from_millis(10),
        }
    }
}

#[derive(Debug, Clone)]
struct MockSession {
    cwd: String,
    mode: String,
    model: String,
    history: Vec<(String, String)>,
}

struct ServerState {
    next_session_num: AtomicU64,
    next_server_req_id: AtomicI64,
    sessions: Mutex<HashMap<String, MockSession>>,
    cancels: Mutex<HashMap<String, Arc<Notify>>>,
    pending_client_replies: Mutex<HashMap<RequestId, oneshot::Sender<Value>>>,
    outbound_tx: mpsc::UnboundedSender<String>,
    config: MockServerConfig,
}

impl ServerState {
    fn send_json(&self, value: &Value) {
        if let Ok(line) = serde_json::to_string(value) {
            let _ = self.outbound_tx.send(line);
        }
    }

    fn send_result(&self, id: &RequestId, result: Value) {
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }));
    }

    fn send_error(&self, id: &RequestId, code: i64, message: &str) {
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            }
        }));
    }

    fn send_update(&self, session_id: &str, update: SessionUpdate) {
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": update,
            }
        }));
    }

    async fn request_client(&self, method: &str, params: Value) -> Option<Value> {
        let id = RequestId::String(format!(
            "srv-{}",
            self.next_server_req_id.fetch_add(1, Ordering::Relaxed)
        ));
        let (tx, rx) = oneshot::channel();
        self.pending_client_replies
            .lock()
            .await
            .insert(id.clone(), tx);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        rx.await.ok()
    }
}

/// Runs the deterministic mock ACP server over any async NDJSON streams until EOF.
pub async fn run_mock_server<R, W>(mut reader: R, mut writer: W, config: MockServerConfig)
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<String>();

    let writer_handle = tokio::spawn(async move {
        while let Some(line) = outbound_rx.recv().await {
            if writer.write_all(line.as_bytes()).await.is_err()
                || writer.write_all(b"\n").await.is_err()
                || writer.flush().await.is_err()
            {
                break;
            }
        }
    });

    let state = Arc::new(ServerState {
        next_session_num: AtomicU64::new(1),
        next_server_req_id: AtomicI64::new(1),
        sessions: Mutex::new(HashMap::new()),
        cancels: Mutex::new(HashMap::new()),
        pending_client_replies: Mutex::new(HashMap::new()),
        outbound_tx,
        config,
    });

    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                let Some(obj) = msg.as_object() else {
                    continue;
                };

                let method = obj.get("method").and_then(Value::as_str).map(str::to_string);
                let id = obj
                    .get("id")
                    .filter(|v| !v.is_null())
                    .and_then(|v| serde_json::from_value::<RequestId>(v.clone()).ok());
                let params = obj.get("params").cloned().unwrap_or(Value::Null);

                match (method, id) {
                    // Response from client to a server-initiated request (e.g. request_permission)
                    (None, Some(req_id)) => {
                        if let Some(tx) = state.pending_client_replies.lock().await.remove(&req_id)
                        {
                            let _ = tx.send(msg);
                        }
                    }
                    // Client -> Server request
                    (Some(method), Some(req_id)) => {
                        let st = Arc::clone(&state);
                        tokio::spawn(async move {
                            handle_request(st, req_id, method, params).await;
                        });
                    }
                    // Client -> Server notification
                    (Some(method), None) => {
                        if method == "session/cancel" {
                            if let Some(sid) = params
                                .get("sessionId")
                                .or_else(|| params.get("session_id"))
                                .and_then(Value::as_str)
                            {
                                if let Some(notify) = state.cancels.lock().await.get(sid).cloned() {
                                    notify.notify_waiters();
                                }
                            }
                        }
                    }
                    (None, None) => {}
                }
            }
        }
    }

    drop(state);
    let _ = writer_handle.await;
}

async fn handle_request(state: Arc<ServerState>, id: RequestId, method: String, params: Value) {
    match method.as_str() {
        "initialize" => {
            // Mirrors the real `agy acp` v1.5.26 payload including duplicate camelCase/snake_case keys.
            state.send_result(
                &id,
                json!({
                    "protocolVersion": 1,
                    "agentInfo": {
                        "name": "Antigravity Mock ACP Server",
                        "version": "1.5.26-mock"
                    },
                    "agentCapabilities": {
                        "loadSession": true,
                        "load_session": true,
                        "promptCapabilities": {
                            "image": true,
                            "audio": false,
                            "embeddedContext": true
                        },
                        "sessionCapabilities": {
                            "resume": {},
                            "close": {},
                            "load": {},
                            "list": {},
                            "additionalDirectories": {},
                            "fork": {}
                        },
                        "mcpCapabilities": {
                            "http": true
                        },
                        "_meta": {
                            "antigravity": {
                                "tier": true,
                                "systemPrompt": { "append": true },
                                "autoReview": true
                            }
                        }
                    },
                    "authMethods": [
                        { "id": "oauth-personal", "name": "Log in with Google" },
                        { "id": "gemini-api-key", "name": "Gemini API key" }
                    ]
                }),
            );
        }
        "authenticate" => {
            state.send_result(&id, json!({}));
        }
        "session/new" => {
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or(".")
                .to_string();
            let num = state.next_session_num.fetch_add(1, Ordering::Relaxed);
            let session_id = format!("mock-session-{num}");
            let session = MockSession {
                cwd,
                mode: "auto".to_string(),
                model: "gemini-2.5-pro".to_string(),
                history: Vec::new(),
            };
            let result = session_state_payload(&session_id, &session);
            state
                .sessions
                .lock()
                .await
                .insert(session_id.clone(), session);
            state.send_result(&id, result);
        }
        "session/list" => {
            let filter_cwd = params.get("cwd").and_then(Value::as_str);
            let sessions = state.sessions.lock().await;
            let items: Vec<Value> = sessions
                .iter()
                .filter(|(_, s)| filter_cwd.is_none_or(|c| c == s.cwd))
                .map(|(sid, s)| {
                    json!({
                        "sessionId": sid,
                        "cwd": s.cwd,
                        "title": format!("Mock chat ({sid})"),
                        "updatedAt": "2026-12-08T13:00:00Z",
                    })
                })
                .collect();
            state.send_result(&id, json!({ "sessions": items }));
        }
        "session/load" => {
            let sid = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let session_opt = state.sessions.lock().await.get(&sid).cloned();
            let Some(session) = session_opt else {
                state.send_error(&id, rpc_codes::INVALID_PARAMS, "Unknown sessionId");
                return;
            };
            for (u, a) in &session.history {
                state.send_update(
                    &sid,
                    SessionUpdate::UserMessageChunk {
                        content: ContentBlock::text(u.clone()),
                    },
                );
                state.send_update(
                    &sid,
                    SessionUpdate::AgentMessageChunk {
                        content: ContentBlock::text(a.clone()),
                    },
                );
            }
            state.send_result(&id, session_meta_payload(&session));
        }
        "session/resume" => {
            let sid = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let session_opt = state.sessions.lock().await.get(&sid).cloned();
            let Some(session) = session_opt else {
                state.send_error(&id, rpc_codes::INVALID_PARAMS, "Unknown sessionId");
                return;
            };
            state.send_result(&id, session_meta_payload(&session));
        }
        "session/fork" => {
            let sid = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut sessions = state.sessions.lock().await;
            let Some(orig) = sessions.get(&sid).cloned() else {
                state.send_error(&id, rpc_codes::INVALID_PARAMS, "Unknown sessionId");
                return;
            };
            let num = state.next_session_num.fetch_add(1, Ordering::Relaxed);
            let new_id = format!("mock-session-{num}");
            let payload = session_state_payload(&new_id, &orig);
            sessions.insert(new_id, orig);
            state.send_result(&id, payload);
        }
        "session/close" => {
            let sid = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            state.sessions.lock().await.remove(sid);
            state.send_result(&id, json!({}));
        }
        "session/set_mode" => {
            let sid = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mode_id = params
                .get("modeId")
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .to_string();
            if let Some(s) = state.sessions.lock().await.get_mut(&sid) {
                s.mode = mode_id.clone();
            }
            state.send_update(
                &sid,
                SessionUpdate::CurrentModeUpdate {
                    current_mode_id: mode_id,
                },
            );
            state.send_result(&id, json!({}));
        }
        "session/set_config_option" => {
            let sid = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let config_id = params
                .get("configId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let val = params
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("gemini-2.5-pro")
                .to_string();
            let mut sessions = state.sessions.lock().await;
            if let Some(s) = sessions.get_mut(&sid) {
                if config_id == "model" {
                    s.model = val;
                }
                let opts = config_options_json(s);
                state.send_result(&id, json!({ "configOptions": opts }));
            } else {
                state.send_error(&id, rpc_codes::INVALID_PARAMS, "Unknown sessionId");
            }
        }
        "session/prompt" => {
            handle_prompt(state, id, params).await;
        }
        _ => {
            state.send_error(
                &id,
                rpc_codes::METHOD_NOT_FOUND,
                &format!("Unknown method: {method}"),
            );
        }
    }
}

async fn handle_prompt(state: Arc<ServerState>, id: RequestId, params: Value) {
    let sid = params
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    if !state.sessions.lock().await.contains_key(&sid) {
        state.send_error(&id, rpc_codes::INVALID_PARAMS, "Unknown sessionId");
        return;
    }

    let prompt_text = params
        .get("prompt")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();

    if prompt_text.contains("auth_error") {
        state.send_error(&id, rpc_codes::AUTH_REQUIRED, "Authentication required");
        return;
    }

    let cancel = Arc::new(Notify::new());
    state
        .cancels
        .lock()
        .await
        .insert(sid.clone(), Arc::clone(&cancel));

    let stop_reason = if prompt_text.contains("slow") || prompt_text.contains("cancel") {
        run_slow_cancellable_turn(&state, &sid, &cancel).await
    } else if prompt_text.contains("permission") {
        run_permission_turn(&state, &sid, prompt_text.contains("diff")).await
    } else if prompt_text.contains("clarify") || prompt_text.contains("question") {
        run_clarification_turn(&state, &sid).await
    } else if prompt_text.contains("image") || prompt_text.contains("media") {
        run_media_turn(&state, &sid).await
    } else if prompt_text.contains("task") || prompt_text.contains("tools") {
        run_task_activity_turn(&state, &sid).await
    } else if prompt_text.contains("edit") {
        run_edit_turn(&state, &sid).await
    } else if prompt_text.contains("swarm") {
        run_swarm_turn(&state, &sid).await
    } else if prompt_text.contains("subagent") {
        run_subagent_turn(&state, &sid).await
    } else {
        run_standard_turn(&state, &sid, &prompt_text).await
    };

    let turn_index = state
        .sessions
        .lock()
        .await
        .get(&sid)
        .map(|s| s.history.len() as u64)
        .unwrap_or(0);
    let input_tokens = 10_200 + turn_index * 1_400;
    let cached_read = if turn_index == 0 {
        7_800
    } else {
        input_tokens.saturating_sub(900)
    };
    let output_tokens = 320;
    let thought_tokens = 180;
    let total_tokens = input_tokens + output_tokens + thought_tokens;

    state.send_update(
        &sid,
        SessionUpdate::UsageUpdate {
            used: input_tokens + output_tokens,
            size: 1_048_576,
            cost: None,
            raw: json!({
                "sessionUpdate": "usage_update",
                "used": input_tokens + output_tokens,
                "size": 1_048_576,
            }),
        },
    );

    state.cancels.lock().await.remove(&sid);
    state.send_result(
        &id,
        json!({
            "stopReason": stop_reason,
            "usage": {
                "inputTokens": input_tokens,
                "cachedReadTokens": cached_read,
                "cachedWriteTokens": 450,
                "outputTokens": output_tokens,
                "thoughtTokens": thought_tokens,
                "totalTokens": total_tokens,
            }
        }),
    );
}

async fn run_standard_turn(state: &ServerState, sid: &str, prompt_text: &str) -> &'static str {
    state.send_update(
        sid,
        SessionUpdate::AgentThoughtChunk {
            content: ContentBlock::text("Analyzing the request and checking project files..."),
        },
    );
    maybe_sleep(state.config.chunk_delay).await;

    state.send_update(
        sid,
        SessionUpdate::Plan {
            entries: vec![
                PlanEntry {
                    content: "Inspect Cargo.toml".into(),
                    priority: Some("high".into()),
                    status: PlanEntryStatus::InProgress,
                    extra: Default::default(),
                },
                PlanEntry {
                    content: "Summarize findings".into(),
                    priority: Some("medium".into()),
                    status: PlanEntryStatus::Pending,
                    extra: Default::default(),
                },
            ],
        },
    );

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-read-1".into(),
            title: "Read Cargo.toml".into(),
            kind: Some(ToolKind::Read),
            status: Some(ToolCallStatus::InProgress),
            content: Vec::new(),
            locations: vec![ToolCallLocation {
                path: "Cargo.toml".into(),
                line: Some(1),
            }],
            raw_input: Some(json!({ "path": "Cargo.toml" })),
            raw_output: None,
            extra: Default::default(),
        }),
    );
    maybe_sleep(state.config.chunk_delay).await;

    state.send_update(
        sid,
        SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
            tool_call_id: "tc-read-1".into(),
            title: None,
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Some(vec![ToolCallContent::Content {
                content: ContentBlock::text("[workspace]\nmembers = [\"crates/agy-acp\"]"),
            }]),
            locations: None,
            raw_input: None,
            raw_output: Some(json!({ "ok": true })),
            extra: Default::default(),
        }),
    );

    state.send_update(
        sid,
        SessionUpdate::Plan {
            entries: vec![
                PlanEntry {
                    content: "Inspect Cargo.toml".into(),
                    priority: Some("high".into()),
                    status: PlanEntryStatus::Completed,
                    extra: Default::default(),
                },
                PlanEntry {
                    content: "Summarize findings".into(),
                    priority: Some("medium".into()),
                    status: PlanEntryStatus::Completed,
                    extra: Default::default(),
                },
            ],
        },
    );

    let reply_chunks = [
        format!("Echo for `{prompt_text}`:\n\n"),
        "```rust\nfn main() {\n    println!(\"hello from agy-acp\");\n}\n```\n".to_string(),
    ];
    let mut full_reply = String::new();
    for chunk in reply_chunks {
        full_reply.push_str(&chunk);
        state.send_update(
            sid,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text(chunk),
            },
        );
        maybe_sleep(state.config.chunk_delay).await;
    }

    if let Some(s) = state.sessions.lock().await.get_mut(sid) {
        s.history.push((prompt_text.to_string(), full_reply));
    }

    "end_turn"
}

async fn run_subagent_turn(state: &ServerState, sid: &str) -> &'static str {
    let parent_cwd = state
        .sessions
        .lock()
        .await
        .get(sid)
        .map(|s| s.cwd.clone())
        .unwrap_or_else(|| ".".to_string());
    let child_num = state.next_session_num.fetch_add(1, Ordering::Relaxed);
    let child_sid = format!("mock-subagent-{child_num}");

    state.sessions.lock().await.insert(
        child_sid.clone(),
        MockSession {
            cwd: parent_cwd,
            mode: "auto".to_string(),
            model: "gemini-2.5-flash".to_string(),
            history: vec![(
                "Проверить структуру проекта и перечислить ключевые крейты".to_string(),
                "Исследовал workspace:\n\n- `crates/agy-acp`: ACP JSON-RPC 2.0 транспорт и квоты\n- `crates/agy-adwaita`: GTK4 + Libadwaita клиент\n\nГотово к передаче в родительский чат.".to_string(),
            )],
        },
    );

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-todo-1".into(),
            title: "update_steps".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "steps": [
                    { "title": "Запустить субагента-исследователя", "status": "in_progress" },
                    { "title": "Собрать итоговый отчёт", "status": "pending" }
                ]
            })),
            raw_output: Some(json!({ "output": "OK" })),
            extra: Default::default(),
        }),
    );

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-sub-1".into(),
            title: "invoke_subagent".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::InProgress),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "TypeName": "research",
                "Role": "Codebase Researcher",
                "Model": "flash",
                "Prompt": "Проверить структуру проекта и перечислить ключевые крейты"
            })),
            raw_output: None,
            extra: Default::default(),
        }),
    );
    maybe_sleep(state.config.chunk_delay).await;

    state.send_update(
        sid,
        SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
            tool_call_id: "tc-sub-1".into(),
            title: None,
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Some(vec![ToolCallContent::Content {
                content: ContentBlock::text(format!(
                    "Subagent finished. Conversation ID: {child_sid}"
                )),
            }]),
            locations: None,
            raw_input: None,
            raw_output: Some(json!({
                "conversationId": child_sid,
                "status": "completed"
            })),
            extra: Default::default(),
        }),
    );

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-todo-2".into(),
            title: "update_steps".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "steps": [
                    { "title": "Запустить субагента-исследователя", "status": "done" },
                    { "title": "Собрать итоговый отчёт", "status": "done" }
                ]
            })),
            raw_output: Some(json!({ "output": "OK" })),
            extra: Default::default(),
        }),
    );

    let msg = format!(
        "Субагент **Codebase Researcher** завершил анализ. Вы можете открыть его сессию через кнопку **Сессия →** на карточке выше, во вкладке **Агент** справа или по ссылке [Codebase Researcher](conversation://{child_sid})."
    );
    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text(msg.clone()),
        },
    );
    if let Some(s) = state.sessions.lock().await.get_mut(sid) {
        s.history.push(("subagent".to_string(), msg));
    }
    "end_turn"
}

async fn run_swarm_turn(state: &ServerState, sid: &str) -> &'static str {
    let parent_cwd = state
        .sessions
        .lock()
        .await
        .get(sid)
        .map(|s| s.cwd.clone())
        .unwrap_or_else(|| ".".to_string());
    let c1 = format!(
        "mock-swarm-{}",
        state.next_session_num.fetch_add(1, Ordering::Relaxed)
    );
    let c2 = format!(
        "mock-swarm-{}",
        state.next_session_num.fetch_add(1, Ordering::Relaxed)
    );
    {
        let mut guard = state.sessions.lock().await;
        guard.insert(
            c1.clone(),
            MockSession {
                cwd: parent_cwd.clone(),
                mode: "auto".to_string(),
                model: "gemini-2.5-flash".to_string(),
                history: vec![(
                    "Audit crates/agy-acp".to_string(),
                    "ACP transport & protocol verified.".to_string(),
                )],
            },
        );
        guard.insert(
            c2.clone(),
            MockSession {
                cwd: parent_cwd,
                mode: "auto".to_string(),
                model: "gemini-2.5-flash".to_string(),
                history: vec![(
                    "Audit crates/agy-adwaita".to_string(),
                    "GTK4 UI verified.".to_string(),
                )],
            },
        );
    }

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-swarm-title".into(),
            title: "swarm".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "action": "title", "title": "Workspace Audit" })),
            raw_output: None,
            extra: Default::default(),
        }),
    );

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-swarm-add".into(),
            title: "swarm".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Content {
                content: ContentBlock::text("Added workers auditor-1, auditor-2"),
            }],
            locations: Vec::new(),
            raw_input: Some(json!({
                "action": "add",
                "name": "auditor",
                "model": "flash",
                "brief": "Check crate health",
                "tasks": ["crates/agy-acp", "crates/agy-adwaita"]
            })),
            raw_output: Some(json!({ "status": "running" })),
            extra: Default::default(),
        }),
    );
    maybe_sleep(state.config.chunk_delay).await;

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-swarm-status".into(),
            title: "swarm".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Content {
                content: ContentBlock::text(format!(
                    "- auditor-1: working ({c1})\n- auditor-2: waiting ({c2})"
                )),
            }],
            locations: Vec::new(),
            raw_input: Some(json!({ "action": "status" })),
            raw_output: None,
            extra: Default::default(),
        }),
    );

    let msg = "Запущен swarm **Workspace Audit**: оба воркера закреплены в правом верхнем углу чата.";
    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text(msg),
        },
    );
    if let Some(s) = state.sessions.lock().await.get_mut(sid) {
        s.history.push(("swarm".to_string(), msg.to_string()));
    }
    "end_turn"
}

async fn run_permission_turn(state: &ServerState, sid: &str, with_diff: bool) -> &'static str {
    let tool_call = if with_diff {
        ToolCallUpdateInfo {
            tool_call_id: "tc-perm-diff-1".into(),
            title: Some("Edit src/config.rs".into()),
            kind: Some(ToolKind::Edit),
            status: Some(ToolCallStatus::Pending),
            content: Some(vec![ToolCallContent::Diff {
                path: "src/config.rs".into(),
                old_text: Some("pub const SANDBOX: bool = false;\n".into()),
                new_text: "pub const SANDBOX: bool = true;\n".into(),
            }]),
            locations: Some(vec![ToolCallLocation {
                path: "src/config.rs".into(),
                line: Some(1),
            }]),
            raw_input: Some(json!({ "Path": "src/config.rs" })),
            raw_output: None,
            extra: Default::default(),
        }
    } else {
        ToolCallUpdateInfo {
            tool_call_id: "tc-exec-1".into(),
            title: Some("Run cargo test".into()),
            kind: Some(ToolKind::Execute),
            status: Some(ToolCallStatus::Pending),
            content: Some(vec![ToolCallContent::Content {
                content: ContentBlock::text("cargo test --workspace"),
            }]),
            locations: None,
            raw_input: Some(json!({ "command": "cargo test --workspace" })),
            raw_output: None,
            extra: Default::default(),
        }
    };

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: tool_call.tool_call_id.clone(),
            title: tool_call
                .title
                .clone()
                .unwrap_or_else(|| "Run cargo test".into()),
            kind: tool_call.kind.clone(),
            status: Some(ToolCallStatus::Pending),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: tool_call.raw_input.clone(),
            raw_output: None,
            extra: Default::default(),
        }),
    );

    let options = vec![
        PermissionOption {
            option_id: "allow-once".into(),
            name: "Allow once".into(),
            kind: PermissionOptionKind::AllowOnce,
            extra: Default::default(),
        },
        PermissionOption {
            option_id: "reject-once".into(),
            name: "Reject".into(),
            kind: PermissionOptionKind::RejectOnce,
            extra: Default::default(),
        },
    ];

    let reply = state
        .request_client(
            "session/request_permission",
            json!({
                "sessionId": sid,
                "toolCall": tool_call,
                "options": options,
            }),
        )
        .await;

    let decision_text = match reply
        .and_then(|v| v.get("result").cloned())
        .and_then(|r| serde_json::from_value::<RequestPermissionResult>(r).ok())
    {
        Some(RequestPermissionResult {
            outcome: crate::protocol::PermissionOutcome::Selected { option_id },
        }) if option_id.starts_with("allow") => {
            state.send_update(
                sid,
                SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                    tool_call_id: tool_call.tool_call_id.clone(),
                    title: None,
                    kind: None,
                    status: Some(ToolCallStatus::Completed),
                    content: Some(vec![ToolCallContent::Content {
                        content: ContentBlock::text("test result: ok. 12 passed; 0 failed"),
                    }]),
                    locations: None,
                    raw_input: None,
                    raw_output: None,
                    extra: Default::default(),
                }),
            );
            format!("Permission granted ({option_id}). Command succeeded.")
        }
        other => {
            state.send_update(
                sid,
                SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                    tool_call_id: tool_call.tool_call_id.clone(),
                    title: None,
                    kind: None,
                    status: Some(ToolCallStatus::Failed),
                    content: None,
                    locations: None,
                    raw_input: None,
                    raw_output: None,
                    extra: Default::default(),
                }),
            );
            format!("Permission denied or cancelled ({other:?}).")
        }
    };

    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text(decision_text),
        },
    );

    "end_turn"
}

async fn run_edit_turn(state: &ServerState, sid: &str) -> &'static str {
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-edit-1".into(),
            title: "Edit src/main.rs".into(),
            kind: Some(ToolKind::Edit),
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Diff {
                path: "src/main.rs".into(),
                old_text: Some("println!(\"old\");".into()),
                new_text: "println!(\"new\");".into(),
            }],
            locations: vec![ToolCallLocation {
                path: "src/main.rs".into(),
                line: Some(2),
            }],
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        }),
    );
    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text("Updated `src/main.rs`."),
        },
    );
    "end_turn"
}

async fn run_task_activity_turn(state: &ServerState, sid: &str) -> &'static str {
    state.send_update(
        sid,
        SessionUpdate::AgentThoughtChunk {
            content: ContentBlock::text(
                "### План проверки\n1. Проверю конфигурацию `agy-proxied`\n2. Обновлю конфиг и запущу тесты",
            ),
        },
    );
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-task-steps-1".into(),
            title: "update_steps".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "steps": [
                    { "title": "Проверить окружение и прокси", "status": "in_progress" },
                    { "title": "Обновить файлы конфигурации", "status": "pending" },
                    { "title": "Прогнать проверку", "status": "pending" }
                ]
            })),
            raw_output: Some(json!({ "output": "OK" })),
            extra: Default::default(),
        }),
    );
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-task-read-1".into(),
            title: "Read src/config.rs".into(),
            kind: Some(ToolKind::Read),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: vec![ToolCallLocation {
                path: "src/config.rs".into(),
                line: Some(1),
            }],
            raw_input: Some(json!({ "Path": "src/config.rs" })),
            raw_output: None,
            extra: Default::default(),
        }),
    );
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-task-term-1".into(),
            title: "isled --doctor".into(),
            kind: Some(ToolKind::Execute),
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Terminal {
                terminal_id: "term-doctor-1".into(),
            }],
            locations: Vec::new(),
            raw_input: Some(json!({ "command": "isled --doctor" })),
            raw_output: Some(json!({
                "stdout": "isled 1.8.2\nService: running\nAntigravity: signed in",
                "exitCode": 0
            })),
            extra: Default::default(),
        }),
    );
    maybe_sleep(state.config.chunk_delay).await;

    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-task-steps-2".into(),
            title: "update_steps".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "steps": [
                    { "title": "Проверить окружение и прокси", "status": "done" },
                    { "title": "Обновить файлы конфигурации", "status": "in_progress" },
                    { "title": "Прогнать проверку", "status": "pending" }
                ]
            })),
            raw_output: Some(json!({ "output": "OK" })),
            extra: Default::default(),
        }),
    );
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-task-edit-1".into(),
            title: "Edit src/config.rs".into(),
            kind: Some(ToolKind::Edit),
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Diff {
                path: "src/config.rs".into(),
                old_text: Some("pub const BIN: &str = \"agy\";\n".into()),
                new_text: "pub const BIN: &str = \"agy-proxied\";\n".into(),
            }],
            locations: vec![ToolCallLocation {
                path: "src/config.rs".into(),
                line: Some(1),
            }],
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        }),
    );
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-task-edit-2".into(),
            title: "Edit src/proxy.rs".into(),
            kind: Some(ToolKind::Edit),
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Diff {
                path: "src/proxy.rs".into(),
                old_text: Some("let retry = 1;\n".into()),
                new_text: "let retry = 3;\nlet backoff = true;\n".into(),
            }],
            locations: vec![ToolCallLocation {
                path: "src/proxy.rs".into(),
                line: Some(4),
            }],
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        }),
    );
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-task-steps-3".into(),
            title: "update_steps".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "steps": [
                    { "title": "Проверить окружение и прокси", "status": "done" },
                    { "title": "Обновить файлы конфигурации", "status": "done" },
                    { "title": "Прогнать проверку", "status": "done" }
                ]
            })),
            raw_output: Some(json!({ "output": "OK" })),
            extra: Default::default(),
        }),
    );

    let msg = "Все 3 шага выполнены: прокси проверен, обновлены `src/config.rs` и `src/proxy.rs`.";
    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text(msg),
        },
    );
    if let Some(s) = state.sessions.lock().await.get_mut(sid) {
        s.history.push(("task".to_string(), msg.to_string()));
    }
    "end_turn"
}

async fn run_clarification_turn(state: &ServerState, sid: &str) -> &'static str {
    state.send_update(
        sid,
        SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "tc-clarify-1".into(),
            title: "ask_question".into(),
            kind: Some(ToolKind::Other("other".into())),
            status: Some(ToolCallStatus::InProgress),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "questions": [
                    {
                        "question": "Какой режим песочницы использовать?",
                        "options": ["Включить Sandbox (рекомендуется)", "Отключить Sandbox"],
                        "is_multi_select": false
                    },
                    {
                        "question": "Какие форматы экспортировать?",
                        "options": ["Markdown", "JSON", "HTML"],
                        "is_multi_select": true
                    }
                ]
            })),
            raw_output: None,
            extra: Default::default(),
        }),
    );
    let msg = "Выберите подходящие параметры в карточке выше.";
    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text(msg),
        },
    );
    "end_turn"
}

async fn run_media_turn(state: &ServerState, sid: &str) -> &'static str {
    // Valid 1x1 blue PNG encoded in base64
    const SAMPLE_PNG_B64: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPj/HwADBwIAMCbHYQAAAABJRU5ErkJggg==";
    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::image(SAMPLE_PNG_B64, "image/png"),
        },
    );
    let msg = "Сгенерировано превью изображения (нажмите, чтобы открыть в панели предпросмотра).";
    state.send_update(
        sid,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::text(msg),
        },
    );
    "end_turn"
}

async fn run_slow_cancellable_turn(
    state: &ServerState,
    sid: &str,
    cancel: &Arc<Notify>,
) -> &'static str {
    for step in 0..40 {
        state.send_update(
            sid,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text(format!("chunk-{step} ")),
            },
        );
        let step_delay = state.config.chunk_delay.max(Duration::from_millis(25));
        tokio::select! {
            _ = cancel.notified() => {
                return "cancelled";
            }
            _ = tokio::time::sleep(step_delay) => {}
        }
    }
    "end_turn"
}

async fn maybe_sleep(dur: Duration) {
    if !dur.is_zero() {
        tokio::time::sleep(dur).await;
    }
}

fn config_options_json(session: &MockSession) -> Value {
    json!([
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": session.model,
            "options": [
                { "value": "gemini-2.5-pro", "name": "Gemini 2.5 Pro" },
                { "value": "gemini-2.5-flash", "name": "Gemini 2.5 Flash" }
            ]
        }
    ])
}

fn session_meta_payload(session: &MockSession) -> Value {
    json!({
        "modes": {
            "currentModeId": session.mode,
            "availableModes": [
                { "id": "auto", "name": "Auto", "description": "Standard coding mode" },
                { "id": "plan", "name": "Plan", "description": "Plan before editing" },
                { "id": "accept_edits", "name": "Accept Edits", "description": "Auto-accept file edits" }
            ]
        },
        "configOptions": config_options_json(session),
    })
}

fn session_state_payload(session_id: &str, session: &MockSession) -> Value {
    let mut base = session_meta_payload(session);
    if let Some(obj) = base.as_object_mut() {
        obj.insert("sessionId".into(), Value::String(session_id.to_string()));
    }
    base
}
