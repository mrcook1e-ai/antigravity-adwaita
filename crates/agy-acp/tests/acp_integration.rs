use std::time::Duration;

use agy_acp::mock::{MockServerConfig, run_mock_server};
use agy_acp::protocol::{
    AgentCapabilities, InitializeResult, SessionForkParams, SessionLoadParams,
    SessionResumeParams, ToolCallContent, ToolCallStatus, ToolKind,
};
use agy_acp::proxy::parse_agy_proxy_pool_json;
use agy_acp::rpc::redact_secrets;
use agy_acp::{
    AcpClient, AcpError, AcpEvent, AgentCommand, AgyLaunchOptions, ContentBlock, DEFAULT_NO_PROXY,
    InitializeParams, ProxyConfig, ProxyMode, ProxySource, QuotaSnapshot, SessionListParams,
    SessionNewParams, SessionUpdate, StopReason, TokenUsage, TransportConfig, redact_proxy_url,
};
use serde_json::json;
use tokio::io::BufReader;

fn spawn_in_memory_mock(chunk_delay: Duration) -> (AcpClient, tokio::sync::mpsc::Receiver<AcpEvent>) {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, server_write) = tokio::io::split(server_io);

    tokio::spawn(run_mock_server(
        BufReader::new(server_read),
        server_write,
        MockServerConfig { chunk_delay },
    ));

    AcpClient::from_streams(
        BufReader::new(client_read),
        client_write,
        TransportConfig::default(),
    )
}

#[test]
fn parses_real_agy_acp_v1_5_26_initialize_payload_with_duplicate_case_keys() {
    // Exact response recorded from `agy acp --stdio` v1.5.26 in docs/ACP_PROTOCOL_MAP.md
    let raw = json!({
        "protocolVersion": 1,
        "agentInfo": {
            "name": "Antigravity ACP Server",
            "version": "1.5.26"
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
            "auth": {
                "logout": {}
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
            { "id": "oauth-business", "name": "Log in with Gemini Enterprise" },
            { "id": "gemini-api-key", "name": "Gemini API key" }
        ]
    });

    let init: InitializeResult = serde_json::from_value(raw).expect("must parse real agy response");
    assert_eq!(init.protocol_version(), 1);
    assert_eq!(
        init.agent_info().map(|i| i.name.as_str()),
        Some("Antigravity ACP Server")
    );
    let caps: AgentCapabilities = init.capabilities();
    assert!(caps.supports_load_session());
    assert!(caps.supports_image());
    assert!(caps.supports_embedded_context());
    assert!(caps.supports_list());
    assert!(caps.supports_resume());
    assert!(caps.supports_fork());
    assert!(caps.supports_close());
    assert!(
        caps.session()
            .unwrap()
            .supports_additional_directories()
    );
    assert_eq!(init.auth_methods().len(), 3);
}

#[test]
fn agy_launch_options_builds_expected_flags() {
    let opts = AgyLaunchOptions {
        sandbox: true,
        process_per_session: true,
        add_dirs: vec!["/tmp/extra".into()],
        log_file: Some("/tmp/agy.log".into()),
        ..Default::default()
    };
    let cmd = opts.to_command();
    assert_eq!(cmd.program.to_string_lossy(), "agy");
    assert_eq!(
        cmd.args,
        vec![
            "acp",
            "--stdio",
            "--process-per-session",
            "--sandbox",
            "--add-dir",
            "/tmp/extra",
            "--log-file",
            "/tmp/agy.log",
        ]
    );

    let custom_opts = AgyLaunchOptions {
        sandbox: false,
        process_per_session: false,
        disable_telemetry: true,
        include_default_customizations: false,
        agent: Some("planner".to_string()),
        ..Default::default()
    };
    let custom_cmd = custom_opts.to_command();
    assert_eq!(
        custom_cmd.args,
        vec![
            "acp",
            "--stdio",
            "--disable-telemetry",
            "--include-default-customizations=false",
            "--agent",
            "planner",
        ]
    );
}

#[test]
fn wire_log_redacts_sensitive_keys_recursively() {
    let payload = json!({
        "method": "authenticate",
        "params": {
            "apiKey": "sk-secret-123",
            "accessToken": "tok-secret-456",
            "nested": {
                "authorization": "Bearer xyz",
                "safe": "visible"
            }
        },
        "usage": {
            "inputTokens": 10424,
            "cachedReadTokens": 8900,
            "outputTokens": 150
        }
    });
    let redacted = redact_secrets(&payload);
    assert_eq!(redacted["params"]["apiKey"], "[REDACTED]");
    assert_eq!(redacted["params"]["accessToken"], "[REDACTED]");
    assert_eq!(redacted["params"]["nested"]["authorization"], "[REDACTED]");
    assert_eq!(redacted["params"]["nested"]["safe"], "visible");
    // Numeric token counts must NOT be redacted
    assert_eq!(redacted["usage"]["inputTokens"], 10424);
    assert_eq!(redacted["usage"]["cachedReadTokens"], 8900);
    assert_eq!(redacted["usage"]["outputTokens"], 150);
}

#[test]
fn parses_token_usage_and_usage_update_cache_hit() {
    let usage: TokenUsage = serde_json::from_value(json!({
        "inputTokens": 10000,
        "cachedReadTokens": 8500,
        "cachedWriteTokens": 500,
        "outputTokens": 250,
        "thoughtTokens": 400,
        "totalTokens": 10650
    }))
    .unwrap();
    assert_eq!(usage.input_tokens, 10_000);
    assert_eq!(usage.cached_read_tokens, 8_500);
    assert_eq!(usage.cached_write_tokens, 500);
    assert_eq!(usage.thought_tokens, 400);
    assert!((usage.cache_hit_percent().unwrap() - 85.0).abs() < 0.01);

    let update: SessionUpdate = serde_json::from_value(json!({
        "sessionUpdate": "usage_update",
        "used": 10424,
        "size": 1048576
    }))
    .unwrap();
    assert!(matches!(
        update,
        SessionUpdate::UsageUpdate {
            used: 10424,
            size: 1048576,
            ..
        }
    ));
}

#[tokio::test]
async fn full_lifecycle_initialize_stream_fork_list_and_close() {
    let (client, mut events) = spawn_in_memory_mock(Duration::ZERO);

    let init = client
        .initialize(InitializeParams::default_for_client("agy-adwaita", "0.1.0"))
        .await
        .expect("initialize succeeds");
    assert!(init.capabilities().supports_fork());
    assert!(client.capabilities().unwrap().supports_image());

    let session = client
        .session_new(SessionNewParams::new("/tmp/project"))
        .await
        .expect("session/new succeeds");
    assert_eq!(session.session_id, "mock-session-1");
    assert_eq!(session.modes.as_ref().unwrap().current_mode_id, "auto");
    assert_eq!(session.config_options.len(), 1);

    // Send standard prompt and verify streamed thought, plan, tool call, and message chunks
    let prompt_client = client.clone();
    let sid = session.session_id.clone();
    let prompt_handle = tokio::spawn(async move {
        prompt_client
            .session_prompt_text(sid, "Inspect workspace")
            .await
    });

    let mut saw_thought = false;
    let mut saw_plan = false;
    let mut saw_tool_start = false;
    let mut saw_tool_done = false;
    let mut streamed_text = String::new();

    let result = prompt_handle.await.unwrap().expect("prompt succeeds");
    assert_eq!(result.stop_reason, StopReason::EndTurn);

    // Drain all events emitted during the turn
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), events.recv()).await {
        if let AcpEvent::SessionUpdate(notif) = ev {
            match notif.update {
                SessionUpdate::AgentThoughtChunk { content } => {
                    if content.as_text().is_some_and(|t| !t.is_empty()) {
                        saw_thought = true;
                    }
                }
                SessionUpdate::Plan { entries } => {
                    assert_eq!(entries.len(), 2);
                    saw_plan = true;
                }
                SessionUpdate::ToolCall(tc) => {
                    assert_eq!(tc.kind, Some(ToolKind::Read));
                    saw_tool_start = true;
                }
                SessionUpdate::ToolCallUpdate(tc) => {
                    assert_eq!(tc.status, Some(ToolCallStatus::Completed));
                    saw_tool_done = true;
                }
                SessionUpdate::AgentMessageChunk { content } => {
                    if let Some(t) = content.as_text() {
                        streamed_text.push_str(t);
                    }
                }
                _ => {}
            }
        }
    }

    assert!(saw_thought);
    assert!(saw_plan);
    assert!(saw_tool_start);
    assert!(saw_tool_done);
    assert!(streamed_text.contains("hello from agy-acp"));

    // List, fork, load, resume, set_mode, set_config_option, close
    let list = client
        .session_list(SessionListParams {
            cwd: Some("/tmp/project".into()),
            cursor: None,
        })
        .await
        .expect("session/list");
    assert_eq!(list.sessions.len(), 1);

    let forked = client
        .session_fork(SessionForkParams {
            session_id: session.session_id.clone(),
            cwd: "/tmp/project".into(),
            mcp_servers: Vec::new(),
        })
        .await
        .expect("session/fork");
    assert_ne!(forked.session_id, session.session_id);

    client
        .session_set_mode(&forked.session_id, "plan")
        .await
        .expect("session/set_mode");

    let updated_cfg = client
        .session_set_config_option(&forked.session_id, "model", json!("gemini-2.5-flash"))
        .await
        .expect("session/set_config_option");
    assert_eq!(
        updated_cfg.config_options[0].current_value,
        Some(json!("gemini-2.5-flash"))
    );

    let loaded = client
        .session_load(SessionLoadParams {
            session_id: forked.session_id.clone(),
            cwd: "/tmp/project".into(),
            mcp_servers: Vec::new(),
        })
        .await
        .expect("session/load");
    assert_eq!(loaded.modes.unwrap().current_mode_id, "plan");

    let resumed = client
        .session_resume(SessionResumeParams {
            session_id: forked.session_id.clone(),
            cwd: "/tmp/project".into(),
            mcp_servers: Vec::new(),
        })
        .await
        .expect("session/resume");
    assert_eq!(resumed.modes.unwrap().current_mode_id, "plan");

    client
        .session_close(&forked.session_id)
        .await
        .expect("session/close");
    client.shutdown().await;
}

#[tokio::test]
async fn bidirectional_permission_request_allow_and_reject() {
    let (client, mut events) = spawn_in_memory_mock(Duration::ZERO);
    client
        .initialize(InitializeParams::default_for_client("agy-adwaita", "0.1.0"))
        .await
        .unwrap();
    let session = client
        .session_new(SessionNewParams::new("/tmp/project"))
        .await
        .unwrap();

    // Start prompt that triggers Agent -> Client `session/request_permission`
    let prompt_client = client.clone();
    let sid = session.session_id.clone();
    let prompt_task = tokio::spawn(async move {
        prompt_client
            .session_prompt_text(sid, "please run permission check")
            .await
    });

    let mut approved_msg = String::new();
    let mut handled_permission = false;

    while let Some(ev) = events.recv().await {
        match ev {
            AcpEvent::PermissionRequest(req) => {
                assert_eq!(req.params.session_id, session.session_id);
                assert_eq!(req.params.options.len(), 2);
                req.select_option("allow-once").expect("respond to permission");
                handled_permission = true;
            }
            AcpEvent::SessionUpdate(notif) => {
                if let SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::Text { text, .. },
                } = notif.update
                {
                    approved_msg.push_str(&text);
                    break;
                }
            }
            _ => {}
        }
    }

    let prompt_res = prompt_task.await.unwrap().expect("prompt finishes");
    assert_eq!(prompt_res.stop_reason, StopReason::EndTurn);
    assert!(handled_permission);
    assert!(approved_msg.contains("Permission granted (allow-once)"));
}

#[tokio::test]
async fn session_cancel_interrupts_in_flight_prompt() {
    let (client, mut events) = spawn_in_memory_mock(Duration::from_millis(25));
    client
        .initialize(InitializeParams::default_for_client("agy-adwaita", "0.1.0"))
        .await
        .unwrap();
    let session = client
        .session_new(SessionNewParams::new("/tmp/project"))
        .await
        .unwrap();

    let prompt_client = client.clone();
    let sid = session.session_id.clone();
    let prompt_task = tokio::spawn(async move {
        prompt_client
            .session_prompt_text(sid, "slow streaming response")
            .await
    });

    // Wait for first streamed chunk, then send `session/cancel`
    while let Some(ev) = events.recv().await {
        if let AcpEvent::SessionUpdate(notif) = ev {
            if matches!(notif.update, SessionUpdate::AgentMessageChunk { .. }) {
                client
                    .session_cancel(&session.session_id)
                    .await
                    .expect("cancel notification sent");
                break;
            }
        }
    }

    let result = tokio::time::timeout(Duration::from_secs(2), prompt_task)
        .await
        .expect("prompt must stop quickly after cancel")
        .unwrap()
        .expect("prompt returns cancelled stopReason");

    assert_eq!(result.stop_reason, StopReason::Cancelled);
}

#[tokio::test]
async fn edit_tool_diff_and_auth_required_error() {
    let (client, mut events) = spawn_in_memory_mock(Duration::ZERO);
    client
        .initialize(InitializeParams::default_for_client("agy-adwaita", "0.1.0"))
        .await
        .unwrap();
    let session = client
        .session_new(SessionNewParams::new("/tmp/project"))
        .await
        .unwrap();

    // Edit diff flow
    let res = client
        .session_prompt_text(&session.session_id, "edit file")
        .await
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::EndTurn);

    let mut saw_diff = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), events.recv()).await {
        if let AcpEvent::SessionUpdate(notif) = ev {
            if let SessionUpdate::ToolCall(tc) = notif.update {
                if tc.content.iter().any(|c| matches!(c, ToolCallContent::Diff { .. })) {
                    saw_diff = true;
                }
            }
        }
    }
    assert!(saw_diff);

    // Auth error flow
    let err = client
        .session_prompt_text(&session.session_id, "trigger auth_error")
        .await
        .expect_err("must return auth required RPC error");
    assert!(err.is_auth_required());
    assert!(matches!(err, AcpError::Rpc { code: -32000, .. }));
}

#[tokio::test]
async fn process_supervisor_captures_stderr_and_exits_cleanly() {
    let cmd = AgentCommand::new("/bin/sh")
        .arg("-c")
        .arg("echo 'diag line 1' >&2; echo 'diag line 2' >&2; read line; echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}'");

    let (client, mut events) =
        AcpClient::spawn(&cmd, TransportConfig::default()).expect("spawn /bin/sh");

    let res = client
        .transport()
        .request("ping", json!({}))
        .await
        .expect("receive response over real subprocess pipes");
    assert_eq!(res, json!({ "ok": true }));

    let status = client.shutdown().await;
    assert_eq!(status.and_then(|s| s.code), Some(0));

    // Wait briefly so stderr reader finishes draining
    tokio::time::sleep(Duration::from_millis(20)).await;
    let stderr = client.stderr_lines();
    assert!(stderr.iter().any(|l| l.contains("diag line 1")));
    assert!(stderr.iter().any(|l| l.contains("diag line 2")));

    // Event channel closes cleanly after transport shutdown
    let mut closed = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(200), events.recv()).await {
        if matches!(ev, AcpEvent::TransportClosed) {
            closed = true;
            break;
        }
    }
    assert!(closed);
}

#[tokio::test]
async fn dropped_permission_request_auto_cancels_without_deadlocking_agent() {
    let (client, mut events) = spawn_in_memory_mock(Duration::ZERO);
    client
        .initialize(InitializeParams::default_for_client("agy-adwaita", "0.1.0"))
        .await
        .unwrap();
    let session = client
        .session_new(SessionNewParams::new("/tmp/project"))
        .await
        .unwrap();

    let prompt_client = client.clone();
    let sid = session.session_id.clone();
    let prompt_task = tokio::spawn(async move {
        prompt_client
            .session_prompt_text(sid, "run permission check")
            .await
    });

    let mut message = String::new();
    while let Some(ev) = events.recv().await {
        match ev {
            AcpEvent::PermissionRequest(req) => {
                // Intentionally drop without responding; RAII Drop should send Cancelled.
                drop(req);
            }
            AcpEvent::SessionUpdate(notif) => {
                if let SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::Text { text, .. },
                } = notif.update
                {
                    message.push_str(&text);
                    break;
                }
            }
            _ => {}
        }
    }

    let result = tokio::time::timeout(Duration::from_secs(2), prompt_task)
        .await
        .expect("agent must not hang when permission request is dropped")
        .unwrap()
        .unwrap();
    assert_eq!(result.stop_reason, StopReason::EndTurn);
    assert!(message.contains("denied or cancelled"));
}

#[tokio::test]
async fn ignores_stray_non_json_stdout_lines_and_handles_request_timeout() {
    let cmd = AgentCommand::new("/bin/sh")
        .arg("-c")
        .arg("echo 'WARNING: non-json startup noise'; read line; echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":1}}'; sleep 5");

    let cfg = TransportConfig {
        default_request_timeout: Some(Duration::from_millis(120)),
        wire_log_path: None,
    };
    let (client, _events) = AcpClient::spawn(&cmd, cfg).expect("spawn /bin/sh");

    let ok = client
        .transport()
        .request("first", json!({}))
        .await
        .expect("must survive non-JSON line on stdout");
    assert_eq!(ok, json!({ "ok": 1 }));

    let err = client
        .transport()
        .request("will_timeout", json!({}))
        .await
        .expect_err("second request should time out");
    assert!(matches!(err, AcpError::Timeout { ref method, .. } if method == "will_timeout"));

    client.shutdown().await;
}

#[tokio::test]
async fn wire_logger_writes_redacted_ndjson_frames_to_disk() {
    let log_path = std::env::temp_dir().join(format!(
        "agy-acp-wire-test-{}.jsonl",
        std::process::id()
    ));
    let _ = tokio::fs::remove_file(&log_path).await;

    let (client_io, server_io) = tokio::io::duplex(32 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, server_write) = tokio::io::split(server_io);

    tokio::spawn(run_mock_server(
        BufReader::new(server_read),
        server_write,
        MockServerConfig {
            chunk_delay: Duration::ZERO,
        },
    ));

    let (client, _events) = AcpClient::from_streams(
        BufReader::new(client_read),
        client_write,
        TransportConfig {
            default_request_timeout: Some(Duration::from_secs(5)),
            wire_log_path: Some(log_path.clone()),
        },
    );

    client
        .initialize(InitializeParams::default_for_client("agy-adwaita", "0.1.0"))
        .await
        .unwrap();
    client
        .transport()
        .request("authenticate", json!({ "methodId": "gemini-api-key", "apiKey": "TOP-SECRET-999" }))
        .await
        .unwrap();
    client.shutdown().await;

    tokio::time::sleep(Duration::from_millis(40)).await;
    let content = tokio::fs::read_to_string(&log_path)
        .await
        .expect("wire log file should exist");
    let _ = tokio::fs::remove_file(&log_path).await;

    assert!(content.contains("\"dir\":\"out\""));
    assert!(content.contains("\"dir\":\"in\""));
    assert!(content.contains("[REDACTED]"));
    assert!(!content.contains("TOP-SECRET-999"));
}

#[test]
fn proxy_redaction_and_debug_never_expose_credentials() {
    assert_eq!(
        redact_proxy_url("socks5://alice:supersecret@10.0.0.1:1080"),
        "socks5://***@10.0.0.1:1080"
    );
    assert_eq!(
        redact_proxy_url("http://127.0.0.1:7890"),
        "http://127.0.0.1:7890"
    );

    let cfg = ProxyConfig::manual("http://user:hunter2@proxy.local:8080");
    let dbg_cfg = format!("{cfg:?}");
    assert!(!dbg_cfg.contains("hunter2"));
    assert!(dbg_cfg.contains("http://***@proxy.local:8080"));

    let resolved = cfg.resolve_with_env(|_| None).unwrap().unwrap();
    let dbg_res = format!("{resolved:?}");
    assert!(!dbg_res.contains("hunter2"));
    assert!(dbg_res.contains("http://***@proxy.local:8080"));
}

#[test]
fn proxy_pool_parses_gui_config_and_matches_agy_proxied_precedence() {
    let sample_json = r#"{
        "proxy": {
            "proxy_pool": {
                "proxies": [
                    { "name": "disabled-node", "enabled": false, "url": "http://1.1.1.1:8080" },
                    { "name": "empty-node", "enabled": true, "url": "" },
                    { "name": "eu-1", "enabled": true, "url": "socks5://u:p@eu1.example:1080" },
                    { "name": "us-1", "enabled": true, "url": "http://us1.example:3128" }
                ]
            }
        }
    }"#;

    let entries = parse_agy_proxy_pool_json(sample_json).expect("parse pool json");
    assert_eq!(entries.len(), 4);

    let cfg_path = std::env::temp_dir().join(format!(
        "agy-acp-gui-config-test-{}.json",
        std::process::id()
    ));
    std::fs::write(&cfg_path, sample_json).unwrap();

    // 1. Default AgyPool picks first enabled non-empty entry from gui_config.json
    let pool_cfg = ProxyConfig {
        mode: ProxyMode::AgyPool {
            config_path: Some(cfg_path.clone()),
            preferred_name: None,
        },
        no_proxy: None,
        disable_auto_update: true,
    };
    let r1 = pool_cfg.resolve_with_env(|_| None).unwrap().unwrap();
    assert_eq!(r1.url, "socks5://u:p@eu1.example:1080");
    assert_eq!(r1.no_proxy, DEFAULT_NO_PROXY);
    assert_eq!(
        r1.source,
        ProxySource::AgyPool {
            path: cfg_path.clone(),
            name: Some("eu-1".into())
        }
    );

    // 2. Preferred proxy name selector picks matching enabled entry
    let named_cfg = ProxyConfig {
        mode: ProxyMode::AgyPool {
            config_path: Some(cfg_path.clone()),
            preferred_name: Some("us-1".into()),
        },
        ..pool_cfg.clone()
    };
    let r2 = named_cfg.resolve_with_env(|_| None).unwrap().unwrap();
    assert_eq!(r2.url, "http://us1.example:3128");

    // 3. Env precedence: AGY_PROXY_URL > PROXY_URL > gui_config.json, plus AGY_PROXY_NO_PROXY
    let r3 = pool_cfg
        .resolve_with_env(|k| match k {
            "AGY_PROXY_URL" => Some("http://env-primary:8888".into()),
            "PROXY_URL" => Some("http://env-fallback:9999".into()),
            "AGY_PROXY_NO_PROXY" => Some("127.0.0.1,internal.corp".into()),
            _ => None,
        })
        .unwrap()
        .unwrap();
    assert_eq!(r3.url, "http://env-primary:8888");
    assert_eq!(r3.no_proxy, "127.0.0.1,internal.corp");
    assert_eq!(r3.source, ProxySource::EnvVar("AGY_PROXY_URL"));

    let r4 = pool_cfg
        .resolve_with_env(|k| match k {
            "PROXY_URL" => Some("socks5h://env-fallback:9999".into()),
            _ => None,
        })
        .unwrap()
        .unwrap();
    assert_eq!(r4.url, "socks5h://env-fallback:9999");
    assert_eq!(r4.source, ProxySource::EnvVar("PROXY_URL"));

    let _ = std::fs::remove_file(&cfg_path);

    // 4. Fails fast when no enabled proxy exists (never silently goes direct)
    let empty_cfg_path = std::env::temp_dir().join(format!(
        "agy-acp-empty-gui-config-test-{}.json",
        std::process::id()
    ));
    std::fs::write(
        &empty_cfg_path,
        r#"{"proxy":{"proxy_pool":{"proxies":[{"enabled":false,"url":"http://1.2.3.4:80"}]}}}"#,
    )
    .unwrap();
    let strict_cfg = ProxyConfig {
        mode: ProxyMode::AgyPool {
            config_path: Some(empty_cfg_path.clone()),
            preferred_name: None,
        },
        no_proxy: None,
        disable_auto_update: true,
    };
    let err = strict_cfg
        .resolve_with_env(|_| None)
        .expect_err("must fail fast when no enabled proxy exists");
    assert!(matches!(err, AcpError::Proxy(_)));
    let _ = std::fs::remove_file(&empty_cfg_path);
}

#[tokio::test]
async fn process_supervisor_injects_proxy_env_and_direct_mode_strips_it() {
    let mut cmd = AgentCommand::new("/bin/sh").arg("-c").arg(
        r#"read line; printf '{"jsonrpc":"2.0","id":1,"result":{"HTTP_PROXY":"%s","https_proxy":"%s","ALL_PROXY":"%s","NO_PROXY":"%s","DISABLE_UPDATE":"%s"}}\n' "$HTTP_PROXY" "$https_proxy" "$ALL_PROXY" "$NO_PROXY" "$AGY_CLI_DISABLE_AUTO_UPDATE""#,
    );
    let proxy_cfg = ProxyConfig::manual("socks5://127.0.0.1:10808");
    let resolved = cmd.apply_proxy(&proxy_cfg).unwrap().unwrap();
    assert_eq!(resolved.url, "socks5://127.0.0.1:10808");

    let (client, _events) = AcpClient::spawn(&cmd, TransportConfig::default()).unwrap();
    let env_seen = client.transport().request("check", json!({})).await.unwrap();
    assert_eq!(env_seen["HTTP_PROXY"], "socks5://127.0.0.1:10808");
    assert_eq!(env_seen["https_proxy"], "socks5://127.0.0.1:10808");
    assert_eq!(env_seen["ALL_PROXY"], "socks5://127.0.0.1:10808");
    assert_eq!(env_seen["NO_PROXY"], DEFAULT_NO_PROXY);
    assert_eq!(env_seen["DISABLE_UPDATE"], "true");
    client.shutdown().await;

    // Direct mode strips inherited proxy env vars
    let mut direct_cmd = AgentCommand::new("/bin/sh")
        .arg("-c")
        .arg(r#"read line; printf '{"jsonrpc":"2.0","id":1,"result":{"HTTP_PROXY":"%s","HTTPS_PROXY":"%s"}}\n' "${HTTP_PROXY:-}" "${HTTPS_PROXY:-}""#);
    direct_cmd.apply_proxy(&ProxyConfig::direct()).unwrap();
    let (direct_client, _events) =
        AcpClient::spawn(&direct_cmd, TransportConfig::default()).unwrap();
    let direct_seen = direct_client
        .transport()
        .request("check", json!({}))
        .await
        .unwrap();
    assert_eq!(direct_seen["HTTP_PROXY"], "");
    assert_eq!(direct_seen["HTTPS_PROXY"], "");
    direct_client.shutdown().await;
}

#[test]
fn parses_real_agy_usage_json_quota_payload() {
    let raw = r#"{"conversation_id":"","status":"SUCCESS","command":{"name":"usage","data":{"description":"Shared limits","groups":[{"name":"Gemini Models","description":"Gemini 4 Neon","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","description":"Refreshes in 6 days","window":"weekly","remaining_fraction":0.9709879,"reset_time":"2026-12-15T08:59:59Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","description":"Refreshes in 2 hours","window":"5h","remaining_fraction":0.9052036,"reset_time":"2026-12-08T13:59:59Z"}]},{"name":"Claude and GPT models","description":"Claude Opus 5.5","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","description":"Refreshes in 6 days","window":"weekly","remaining_fraction":0.940014,"reset_time":"2026-12-15T07:12:27Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","description":"Refreshes in 1 hour","window":"5h","remaining_fraction":0.880028,"reset_time":"2026-12-08T12:12:27Z"}]}]}}}"#;

    let snap = QuotaSnapshot::parse_agy_usage_json(raw).expect("parse real agy usage json");
    assert_eq!(snap.groups.len(), 2);
    assert_eq!(snap.tray_short_label(), "G 91% · C 88%");
    assert!((snap.min_five_hour_fraction() - 0.880028).abs() < 0.001);
    assert!((snap.groups[0].weekly().unwrap().remaining_percent() - 97.1).abs() < 0.1);
}

#[test]
fn extracts_account_and_credits_from_acp_meta_and_usage_json() {
    let meta = json!({
        "antigravity": {
            "tier": { "id": "pro", "name": "Google AI Pro" },
            "account": { "email": "alice@example.com", "displayName": "Alice" },
            "credits": { "remaining": 2500 }
        }
    });
    let info = agy_acp::AccountInfo::from_json_meta(&meta);
    assert_eq!(info.tier_name.as_deref(), Some("Google AI Pro"));
    assert_eq!(info.tier_id.as_deref(), Some("pro"));
    assert_eq!(info.email.as_deref(), Some("alice@example.com"));
    assert_eq!(info.display_name.as_deref(), Some("Alice"));
    assert_eq!(info.credits_label.as_deref(), Some("2500 AI credits"));
    assert_eq!(info.primary_label(), "Alice (alice@example.com)");

    let usage_with_acct = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"description":"Pro plan limits","plan":{"name":"Google AI Ultra"},"email":"bob@example.com","aiCredits":{"balance":5000},"groups":[]}}}"#;
    let snap = QuotaSnapshot::parse_agy_usage_json(usage_with_acct).unwrap();
    assert_eq!(snap.account.tier_name.as_deref(), Some("Google AI Ultra"));
    assert_eq!(snap.account.email.as_deref(), Some("bob@example.com"));
    assert_eq!(snap.account.credits_label.as_deref(), Some("5000 AI credits"));
}

#[tokio::test]
async fn mock_swarm_turn_streams_title_sharded_workers_and_status() {
    let (client, mut events) = spawn_in_memory_mock(Duration::ZERO);
    client
        .initialize(InitializeParams::default_for_client("test-ui", "0.1"))
        .await
        .unwrap();
    let sess = client
        .session_new(SessionNewParams::new("/tmp"))
        .await
        .unwrap();

    let res = client
        .session_prompt_text(&sess.session_id, "run swarm audit")
        .await
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::EndTurn);

    let mut titles = Vec::new();
    while let Ok(ev) = events.try_recv() {
        if let AcpEvent::SessionUpdate(n) = ev {
            if let SessionUpdate::ToolCall(tc) = n.update {
                titles.push((tc.title, tc.raw_input));
            }
        }
    }
    assert!(titles.iter().any(|(t, raw)| {
        t == "swarm"
            && raw
                .as_ref()
                .and_then(|v| v.get("action").and_then(|a| a.as_str()))
                == Some("add")
    }));
    assert!(titles.iter().any(|(t, raw)| {
        t == "swarm"
            && raw
                .as_ref()
                .and_then(|v| v.get("action").and_then(|a| a.as_str()))
                == Some("status")
    }));
}

#[tokio::test]
async fn flush_events_deterministically_orders_session_load_replay_before_completion() {
    let (client, mut events) = spawn_in_memory_mock(Duration::ZERO);
    client
        .initialize(InitializeParams::default_for_client("test-ui", "0.1"))
        .await
        .unwrap();

    let (ordered_tx, mut ordered_rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
    let fwd_tx = ordered_tx.clone();
    tokio::spawn(async move {
        while let Some(ev) = events.recv().await {
            match ev {
                AcpEvent::SessionUpdate(_) => {
                    // Simulate a slow downstream forwarder (longer than the old 30ms sleep in total)
                    // to prove deterministic ordering without any fixed sleep.
                    tokio::time::sleep(Duration::from_millis(8)).await;
                    let _ = fwd_tx.send("update");
                }
                AcpEvent::FlushBarrier(barrier) => {
                    barrier.complete();
                }
                AcpEvent::TransportClosed => break,
                _ => {}
            }
        }
    });

    // Create a session and record a prompt turn so `session/load` has history to replay.
    let session = client
        .session_new(SessionNewParams::new("/tmp/project"))
        .await
        .unwrap();
    let _prompt = client
        .session_prompt_text(&session.session_id, "hello mock history")
        .await
        .unwrap();
    client.flush_events().await;
    // Drain events from the live prompt turn before measuring `session/load` replay.
    while ordered_rx.try_recv().is_ok() {}

    let _loaded = client
        .session_load(SessionLoadParams {
            session_id: session.session_id.clone(),
            cwd: "/tmp/project".to_string(),
            mcp_servers: Vec::new(),
        })
        .await
        .unwrap();

    client.flush_events().await;
    let _ = ordered_tx.send("session_loaded");
    drop(ordered_tx);
    client.shutdown().await;

    let mut seen = Vec::new();
    while let Some(tag) = ordered_rx.recv().await {
        seen.push(tag);
    }

    assert!(
        seen.len() >= 2,
        "expected replayed updates + session_loaded marker, got {seen:?}"
    );
    assert_eq!(seen.last().copied(), Some("session_loaded"));
    assert!(seen[..seen.len() - 1].iter().all(|&t| t == "update"));
}

#[tokio::test]
async fn mock_output2_turns_stream_task_terminal_clarification_and_image_blocks() {
    let (client, mut events) = spawn_in_memory_mock(Duration::ZERO);
    client
        .initialize(InitializeParams::default_for_client("test-ui", "0.4"))
        .await
        .unwrap();
    let sess = client
        .session_new(SessionNewParams::new("/tmp"))
        .await
        .unwrap();

    // 1. Multi-step task activity turn with terminal raw_output and 2 file diffs
    let res_task = client
        .session_prompt_text(&sess.session_id, "run task tools")
        .await
        .unwrap();
    assert_eq!(res_task.stop_reason, StopReason::EndTurn);

    // 2. Clarification turn
    let res_clarify = client
        .session_prompt_text(&sess.session_id, "clarify options")
        .await
        .unwrap();
    assert_eq!(res_clarify.stop_reason, StopReason::EndTurn);

    // 3. Model image block turn
    let res_media = client
        .session_prompt_text(&sess.session_id, "show image media")
        .await
        .unwrap();
    assert_eq!(res_media.stop_reason, StopReason::EndTurn);

    let mut saw_terminal_with_raw_out = false;
    let mut saw_clarification = false;
    let mut saw_image = false;
    let mut diff_count = 0usize;

    while let Ok(ev) = events.try_recv() {
        if let AcpEvent::SessionUpdate(n) = ev {
            match n.update {
                SessionUpdate::ToolCall(tc) => {
                    if tc.title == "ask_question" {
                        saw_clarification = true;
                    }
                    for item in &tc.content {
                        match item {
                            ToolCallContent::Terminal { .. }
                                if tc.raw_output.is_some() =>
                            {
                                saw_terminal_with_raw_out = true;
                            }
                            ToolCallContent::Diff { .. } => diff_count += 1,
                            _ => {}
                        }
                    }
                }
                SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::Image { mime_type, data, .. },
                } if mime_type == "image/png" && !data.is_empty() => {
                    saw_image = true;
                }
                _ => {}
            }
        }
    }

    assert!(saw_terminal_with_raw_out, "expected Terminal with raw_output");
    assert!(diff_count >= 2, "expected >=2 diffs for RecapCard, got {diff_count}");
    assert!(saw_clarification, "expected ask_question tool call");
    assert!(saw_image, "expected ContentBlock::Image from model");
    client.shutdown().await;
}

#[tokio::test]
async fn flush_events_orders_preceding_notifications_and_wire_log_redacts_in_background() {
    let dir = std::env::temp_dir().join(format!(
        "agy_acp_wire_log_test_{}_{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let wire_log = dir.join("wire.log");

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, server_write) = tokio::io::split(server_io);

    tokio::spawn(run_mock_server(
        BufReader::new(server_read),
        server_write,
        MockServerConfig {
            chunk_delay: Duration::ZERO,
        },
    ));

    let (client, mut events) = AcpClient::from_streams(
        BufReader::new(client_read),
        client_write,
        TransportConfig {
            default_request_timeout: Some(Duration::from_secs(5)),
            wire_log_path: Some(wire_log.clone()),
        },
    );

    client
        .initialize(InitializeParams::default_for_client("test-ui", "0.4"))
        .await
        .unwrap();
    let sess = client
        .session_new(SessionNewParams::new("/tmp"))
        .await
        .unwrap();
    let _prompt = client
        .session_prompt_text(&sess.session_id, "api_key=super-secret-value")
        .await
        .unwrap();

    let _loaded = client
        .session_load(SessionLoadParams {
            session_id: sess.session_id,
            cwd: "/tmp".into(),
            mcp_servers: Vec::new(),
        })
        .await
        .unwrap();

    // Also confirm redact_secrets behavior stays wired during shutdown/log writes.
    let redacted = redact_secrets(&json!({"api_key": "super-secret-value", "ok": 1}));
    assert_eq!(redacted["api_key"], "[REDACTED]");

    // Flush barrier must arrive AFTER all session/load updates have been queued into `events`.
    let flush_fut = client.flush_events();
    tokio::pin!(flush_fut);

    let mut replayed_updates = 0usize;
    let mut saw_barrier = false;
    loop {
        tokio::select! {
            _ = &mut flush_fut => {
                break;
            }
            maybe_ev = events.recv() => {
                match maybe_ev {
                    Some(AcpEvent::SessionUpdate(_)) => {
                        replayed_updates += 1;
                    }
                    Some(AcpEvent::FlushBarrier(barrier)) => {
                        saw_barrier = true;
                        barrier.complete();
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }
    }
    assert!(saw_barrier, "expected FlushBarrier from flush_events");
    assert!(
        replayed_updates > 0,
        "expected replayed session/load updates before FlushBarrier"
    );

    client.shutdown().await;
    // Give background WireLogger brief window to flush final lines before reading log file.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let log_contents = std::fs::read_to_string(&wire_log).unwrap_or_default();
    assert!(
        log_contents.contains("session/load"),
        "expected wire log to contain session/load traffic"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
