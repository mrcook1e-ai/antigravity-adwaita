//! Live smoke test against `agy acp --stdio` (or a custom ACP command).
//!
//! Examples:
//! ```bash
//! # Handshake + create session + send a short prompt to real `agy acp`:
//! cargo run -p agy-acp --example smoke -- "Say hi in one sentence."
//!
//! # Same with native `agy-proxied`-compatible proxy pool (~/.antigravity_tools/gui_config.json):
//! cargo run -p agy-acp --example smoke -- --proxy-pool "Say hi in one sentence."
//!
//! # Explicit manual proxy URL:
//! cargo run -p agy-acp --example smoke -- --proxy socks5://127.0.0.1:1080 "Hello"
//!
//! # Initialize-only probe (no quota consumed):
//! cargo run -p agy-acp --example smoke -- --init-only
//!
//! # Record wire log to /tmp/agy-wire.jsonl:
//! cargo run -p agy-acp --example smoke -- --wire-log /tmp/agy-wire.jsonl "Hello"
//! ```

use std::path::PathBuf;

use agy_acp::{
    AcpClient, AcpEvent, AgyLaunchOptions, InitializeParams, ProxyConfig, SessionNewParams,
    SessionUpdate, TransportConfig,
};
use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut init_only = false;
    let mut wire_log: Option<PathBuf> = None;
    let mut log_file: Option<PathBuf> = Some(std::env::temp_dir().join("agy-acp-smoke.log"));
    let mut proxy = ProxyConfig::default();
    let mut prompt_parts: Vec<String> = Vec::new();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--init-only" => init_only = true,
            "--proxy-pool" => proxy = ProxyConfig::agy_pool(),
            "--direct" => proxy = ProxyConfig::direct(),
            "--proxy" => {
                if let Some(url) = args.next() {
                    proxy = ProxyConfig::manual(url);
                }
            }
            "--wire-log" => {
                if let Some(path) = args.next() {
                    wire_log = Some(PathBuf::from(path));
                }
            }
            "--log-file" => {
                if let Some(path) = args.next() {
                    log_file = Some(PathBuf::from(path));
                }
            }
            _ => prompt_parts.push(arg),
        }
    }

    let prompt = if prompt_parts.is_empty() {
        "Reply with exactly: ACP smoke test OK.".to_string()
    } else {
        prompt_parts.join(" ")
    };

    let cwd = std::env::current_dir()?;
    let launch = AgyLaunchOptions {
        sandbox: true,
        process_per_session: true,
        log_file,
        proxy,
        cwd: Some(cwd.clone()),
        ..Default::default()
    };

    let (cmd, resolved_proxy) = launch.build_command()?;
    if let Some(p) = &resolved_proxy {
        eprintln!(
            "Using native proxy: {} (source: {:?}, no_proxy: {})",
            p.redacted_url(),
            p.source,
            p.no_proxy
        );
    }

    let transport_cfg = TransportConfig {
        wire_log_path: wire_log,
        ..Default::default()
    };

    eprintln!("Spawning `agy acp --stdio`...");
    let (client, mut events) = AcpClient::spawn(&cmd, transport_cfg)?;

    let event_task = tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            match event {
                AcpEvent::SessionUpdate(notif) => match notif.update {
                    SessionUpdate::AgentThoughtChunk { content } => {
                        if let Some(t) = content.as_text() {
                            eprint!("[thought] {t}");
                        }
                    }
                    SessionUpdate::AgentMessageChunk { content } => {
                        if let Some(t) = content.as_text() {
                            print!("{t}");
                        }
                    }
                    SessionUpdate::ToolCall(tc) => {
                        eprintln!("\n[tool_call] {} ({:?})", tc.title, tc.kind);
                    }
                    SessionUpdate::ToolCallUpdate(tc) => {
                        eprintln!("[tool_update] {} -> {:?}", tc.tool_call_id, tc.status);
                    }
                    SessionUpdate::Plan { entries } => {
                        eprintln!("\n[plan] {} step(s)", entries.len());
                    }
                    SessionUpdate::UsageUpdate { used, size, .. } => {
                        eprintln!("\n[context] {used} / {size} tokens");
                    }
                    other => {
                        eprintln!("\n[update] {other:?}");
                    }
                },
                AcpEvent::PermissionRequest(req) => {
                    eprintln!(
                        "\n[permission] {:?} (auto-cancelling in smoke test)",
                        req.params.tool_call.title
                    );
                    let _ = req.cancel();
                }
                AcpEvent::ProcessExited { status, stderr_tail } => {
                    eprintln!("\n[process exited] {status:?}");
                    if !stderr_tail.is_empty() {
                        eprintln!("stderr:\n{stderr_tail}");
                    }
                }
                AcpEvent::TransportClosed => break,
                _ => {}
            }
        }
    });

    let init = client
        .initialize(InitializeParams::default_for_client(
            "agy-adwaita-smoke",
            env!("CARGO_PKG_VERSION"),
        ))
        .await?;

    eprintln!(
        "Connected to {:?} (protocol v{}, image={}, fork={}, list={})",
        init.agent_info(),
        init.protocol_version(),
        init.capabilities().supports_image(),
        init.capabilities().supports_fork(),
        init.capabilities().supports_list(),
    );

    if !init_only {
        let session = client
            .session_new(SessionNewParams::new(cwd.to_string_lossy()))
            .await?;
        eprintln!("Created session: {}", session.session_id);

        let result = client
            .session_prompt_text(&session.session_id, prompt)
            .await?;
        println!("\n--- stopReason: {:?} ---", result.stop_reason);
        if let Some(u) = &result.usage {
            let hit = u
                .cache_hit_percent()
                .map(|p| format!("{p:.1}%"))
                .unwrap_or_else(|| "n/a".into());
            eprintln!(
                "[usage] cache_hit={hit} (cached_read={}, cached_write={}, input={}, output={}, thought={}, total={})",
                u.cached_read_tokens,
                u.cached_write_tokens,
                u.input_tokens,
                u.output_tokens,
                u.thought_tokens,
                u.total_tokens
            );
        }

        let _ = client.session_close(&session.session_id).await;
    }

    let _ = client.shutdown().await;
    let _ = event_task.await;
    Ok(())
}
