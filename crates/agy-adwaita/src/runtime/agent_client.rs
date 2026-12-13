use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use agy_acp::mock::{MockServerConfig, run_mock_server};
use agy_acp::{
    AccountInfo, AcpClient, AcpEvent, AgentCommand, AgyLaunchOptions, ContentBlock,
    InitializeParams, SessionPromptParams, SessionUpdate, SessionUpdateNotification,
    ToolCallUpdateInfo, TransportConfig, rpc_codes,
};
use tokio::io::BufReader;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tracing::debug;

use crate::i18n;
use crate::state::{AcpProfileKind, ComposerAttachment, LaunchConfig};

use super::BackendEvent;
use super::git::run_git;

const MAX_FORWARD_COALESCE_BATCH: usize = 1024;
const MAX_BACKSCAN_COALESCE: usize = 64;

#[derive(Default)]
struct LoadTrackerState {
    active_loads: HashMap<String, u64>,
    in_flight_gen: HashMap<String, u64>,
    in_flight_locks: HashMap<String, Arc<AsyncMutex<()>>>,
}

/// Tracks per-session `session/load` generations, active in-flight RPC generation, and per-session
/// serialization so rapid or out-of-order session switches drop stale updates without starving newer loads.
#[derive(Clone, Default)]
pub(super) struct LoadTracker {
    state: Arc<StdMutex<LoadTrackerState>>,
}

impl LoadTracker {
    pub(super) fn register_load(&self, session_id: &str, load_gen: u64) {
        if let Ok(mut st) = self.state.lock() {
            st.active_loads.insert(session_id.to_string(), load_gen);
        }
    }

    pub(super) fn cancel_load(&self, session_id: &str, load_gen: u64) {
        if let Ok(mut st) = self.state.lock()
            && st.active_loads.get(session_id) == Some(&load_gen)
        {
            st.active_loads.remove(session_id);
        }
    }

    pub(super) fn cancel_all(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.active_loads.clear();
        }
    }

    pub(super) fn is_current(&self, session_id: &str, load_gen: u64) -> bool {
        self.state
            .lock()
            .ok()
            .is_some_and(|st| st.active_loads.get(session_id) == Some(&load_gen))
    }

    /// Atomically verifies `load_gen` is still current and marks it in-flight after acquiring
    /// the session's async mutex. Returns `false` if already superseded/cancelled.
    pub(super) fn try_begin_in_flight(&self, session_id: &str, load_gen: u64) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        if st.active_loads.get(session_id) != Some(&load_gen) {
            return false;
        }
        st.in_flight_gen.insert(session_id.to_string(), load_gen);
        true
    }

    pub(super) fn should_drop_update(&self, session_id: &str) -> bool {
        self.state.lock().ok().is_some_and(|st| {
            st.in_flight_gen
                .get(session_id)
                .is_some_and(|g| st.active_loads.get(session_id) != Some(g))
        })
    }

    pub(super) fn session_lock(&self, session_id: &str) -> Arc<AsyncMutex<()>> {
        if let Ok(mut st) = self.state.lock() {
            return Arc::clone(
                st.in_flight_locks
                    .entry(session_id.to_string())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
            );
        }
        Arc::new(AsyncMutex::new(()))
    }

    /// Completes an in-flight (or skipped) load task for `(session_id, load_gen)`.
    /// Returns `true` iff this `load_gen` remained the latest active generation for `session_id`.
    pub(super) fn finish_load(&self, session_id: &str, load_gen: u64) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        if st.in_flight_gen.get(session_id) == Some(&load_gen) {
            st.in_flight_gen.remove(session_id);
        }
        if st.active_loads.get(session_id) == Some(&load_gen) {
            st.active_loads.remove(session_id);
            return true;
        }
        false
    }

    pub(super) fn prune_idle_lock(&self, session_id: &str, lock: &Arc<AsyncMutex<()>>) {
        if let Ok(mut st) = self.state.lock()
            && !st.active_loads.contains_key(session_id)
            && !st.in_flight_gen.contains_key(session_id)
            && Arc::strong_count(lock) <= 2
        {
            st.in_flight_locks.remove(session_id);
        }
    }
}

fn merge_tool_update_in_place(dst: &mut ToolCallUpdateInfo, src: ToolCallUpdateInfo) {
    if let Some(title) = src.title {
        dst.title = Some(title);
    }
    if let Some(kind) = src.kind {
        dst.kind = Some(kind);
    }
    if let Some(status) = src.status {
        dst.status = Some(status);
    }
    if let Some(content) = src.content {
        dst.content = Some(content);
    }
    if let Some(locations) = src.locations {
        dst.locations = Some(locations);
    }
    if let Some(raw_input) = src.raw_input {
        dst.raw_input = Some(raw_input);
    }
    if let Some(raw_output) = src.raw_output {
        dst.raw_output = Some(raw_output);
    }
    for (k, v) in src.extra {
        dst.extra.insert(k, v);
    }
}

pub(crate) fn coalesce_session_update(
    batch: &mut Vec<SessionUpdateNotification>,
    notif: SessionUpdateNotification,
) {
    let sid = &notif.session_id;
    match notif.update {
        SessionUpdate::AgentMessageChunk {
            content:
                ContentBlock::Text {
                    text,
                    annotations: None,
                    meta: None,
                },
        } => {
            if let Some(last) = batch.last_mut()
                && last.session_id == *sid
                && let SessionUpdate::AgentMessageChunk {
                    content:
                        ContentBlock::Text {
                            text: prev,
                            annotations: None,
                            meta: None,
                        },
                } = &mut last.update
            {
                prev.push_str(&text);
                return;
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text(text),
                },
            });
        }
        SessionUpdate::AgentThoughtChunk {
            content:
                ContentBlock::Text {
                    text,
                    annotations: None,
                    meta: None,
                },
        } => {
            if let Some(last) = batch.last_mut()
                && last.session_id == *sid
                && let SessionUpdate::AgentThoughtChunk {
                    content:
                        ContentBlock::Text {
                            text: prev,
                            annotations: None,
                            meta: None,
                        },
                } = &mut last.update
            {
                prev.push_str(&text);
                return;
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::AgentThoughtChunk {
                    content: ContentBlock::text(text),
                },
            });
        }
        SessionUpdate::UserMessageChunk {
            content:
                ContentBlock::Text {
                    text,
                    annotations: None,
                    meta: None,
                },
        } => {
            if let Some(last) = batch.last_mut()
                && last.session_id == *sid
                && let SessionUpdate::UserMessageChunk {
                    content:
                        ContentBlock::Text {
                            text: prev,
                            annotations: None,
                            meta: None,
                        },
                } = &mut last.update
            {
                prev.push_str(&text);
                return;
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::UserMessageChunk {
                    content: ContentBlock::text(text),
                },
            });
        }
        SessionUpdate::Plan { entries } => {
            if let Some(last) = batch.last_mut()
                && last.session_id == *sid
                && let SessionUpdate::Plan { entries: prev } = &mut last.update
            {
                *prev = entries;
                return;
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::Plan { entries },
            });
        }
        SessionUpdate::UsageUpdate {
            used,
            size,
            cost,
            raw,
        } => {
            for item in batch.iter_mut().rev().take(MAX_BACKSCAN_COALESCE) {
                if item.session_id == *sid
                    && let SessionUpdate::UsageUpdate {
                        used: u,
                        size: s,
                        cost: c,
                        raw: r,
                    } = &mut item.update
                {
                    *u = used;
                    *s = size;
                    *c = cost;
                    *r = raw;
                    return;
                }
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::UsageUpdate {
                    used,
                    size,
                    cost,
                    raw,
                },
            });
        }
        SessionUpdate::AvailableCommandsUpdate { available_commands } => {
            for item in batch.iter_mut().rev().take(MAX_BACKSCAN_COALESCE) {
                if item.session_id == *sid
                    && let SessionUpdate::AvailableCommandsUpdate {
                        available_commands: prev,
                    } = &mut item.update
                {
                    *prev = available_commands;
                    return;
                }
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::AvailableCommandsUpdate { available_commands },
            });
        }
        SessionUpdate::CurrentModeUpdate { current_mode_id } => {
            for item in batch.iter_mut().rev().take(MAX_BACKSCAN_COALESCE) {
                if item.session_id == *sid
                    && let SessionUpdate::CurrentModeUpdate {
                        current_mode_id: prev,
                    } = &mut item.update
                {
                    *prev = current_mode_id;
                    return;
                }
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::CurrentModeUpdate { current_mode_id },
            });
        }
        SessionUpdate::ConfigOptionUpdate { config_options } => {
            for item in batch.iter_mut().rev().take(MAX_BACKSCAN_COALESCE) {
                if item.session_id == *sid
                    && let SessionUpdate::ConfigOptionUpdate {
                        config_options: prev,
                    } = &mut item.update
                {
                    *prev = config_options;
                    return;
                }
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::ConfigOptionUpdate { config_options },
            });
        }
        SessionUpdate::ToolCallUpdate(upd) => {
            for item in batch.iter_mut().rev().take(MAX_BACKSCAN_COALESCE) {
                if item.session_id != *sid {
                    continue;
                }
                if matches!(item.update, SessionUpdate::UserMessageChunk { .. }) {
                    break;
                }
                if let SessionUpdate::ToolCallUpdate(prev) = &mut item.update
                    && prev.tool_call_id == upd.tool_call_id
                {
                    merge_tool_update_in_place(prev, upd);
                    return;
                }
            }
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: SessionUpdate::ToolCallUpdate(upd),
            });
        }
        other => {
            batch.push(SessionUpdateNotification {
                session_id: notif.session_id,
                update: other,
            });
        }
    }
}

async fn build_prompt_blocks(
    text: String,
    attachments: Vec<ComposerAttachment>,
    supports_embedded: bool,
    supports_image: bool,
) -> Vec<ContentBlock> {
    let mut blocks = Vec::new();
    let mut inline_prefix = String::new();

    for att in attachments {
        match att {
            ComposerAttachment::File {
                path,
                display_label,
            } => {
                if let Ok(bytes) = tokio::fs::read(&path).await {
                    let is_binary = bytes.iter().take(2048).any(|&b| b == 0);
                    if !is_binary && bytes.len() <= 256 * 1024 {
                        let content = String::from_utf8_lossy(&bytes).into_owned();
                        if supports_embedded {
                            let uri = format!("file://{}", path.display());
                            blocks.push(ContentBlock::embedded_text_resource(
                                uri,
                                content,
                                Some("text/plain".to_string()),
                            ));
                        } else {
                            inline_prefix.push_str(&format!(
                                "File `{display_label}`:\n```\n{content}\n```\n\n"
                            ));
                        }
                    } else {
                        inline_prefix.push_str(&format!("[Attached file: {}]\n", path.display()));
                    }
                }
            }
            ComposerAttachment::Skill { name, path } => {
                if let Ok(content) = tokio::fs::read_to_string(&path).await {
                    if supports_embedded {
                        let uri = format!("file://{}", path.display());
                        blocks.push(ContentBlock::embedded_text_resource(
                            uri,
                            content,
                            Some("text/markdown".to_string()),
                        ));
                    } else {
                        inline_prefix.push_str(&format!("Skill `{name}`:\n{content}\n\n"));
                    }
                }
            }
            ComposerAttachment::GitDiff { cwd, .. } => {
                let diff = run_git(&cwd, &["diff", "HEAD"], 4)
                    .await
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    .unwrap_or_default();
                let status = run_git(&cwd, &["status", "--short"], 3)
                    .await
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    .unwrap_or_default();
                let body = if !diff.trim().is_empty() {
                    format!("git status:\n{status}\ngit diff:\n{diff}")
                } else {
                    format!("git status:\n{status}")
                };
                if supports_embedded {
                    blocks.push(ContentBlock::embedded_text_resource(
                        format!("git-diff://{}", cwd.display()),
                        body,
                        Some("text/x-diff".to_string()),
                    ));
                } else {
                    inline_prefix.push_str(&format!("```diff\n{body}\n```\n\n"));
                }
            }
            ComposerAttachment::ShellOutput { command, output } => {
                inline_prefix.push_str(&i18n::tf(
                    "common.acp.prompt.shell_output",
                    &[("cmd", &command), ("output", &output)],
                ));
            }
            ComposerAttachment::Image {
                name,
                mime_type,
                bytes,
                ..
            } => {
                if supports_image && !bytes.is_empty() {
                    blocks.push(ContentBlock::image(encode_base64(&bytes), mime_type));
                } else {
                    inline_prefix.push_str(&i18n::tf(
                        "common.acp.prompt.image_placeholder",
                        &[("name", &name)],
                    ));
                    inline_prefix.push('\n');
                }
            }
        }
    }

    let final_text = if inline_prefix.is_empty() {
        text
    } else if text.trim().is_empty() {
        inline_prefix.trim().to_string()
    } else {
        format!("{inline_prefix}{text}")
    };

    if !final_text.trim().is_empty() || blocks.is_empty() {
        blocks.push(ContentBlock::text(final_text));
    }

    blocks
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(super) async fn run_prompt_turn(
    client: AcpClient,
    session_id: String,
    text: String,
    attachments: Vec<ComposerAttachment>,
    tx: async_channel::Sender<BackendEvent>,
    connection_gen: u64,
    active_gen: Arc<AtomicU64>,
) {
    if active_gen.load(Ordering::Acquire) != connection_gen {
        return;
    }
    let _ = tx
        .send(BackendEvent::PromptStarted {
            session_id: session_id.clone(),
        })
        .await;

    let caps = client.capabilities().unwrap_or_default();
    let prompt = build_prompt_blocks(
        text,
        attachments,
        caps.supports_embedded_context(),
        caps.supports_image(),
    )
    .await;

    let res = client
        .session_prompt(SessionPromptParams {
            session_id: session_id.clone(),
            prompt,
            meta: None,
        })
        .await;

    if active_gen.load(Ordering::Acquire) != connection_gen {
        return;
    }

    match res {
        Ok(res) => {
            let _ = tx
                .send(BackendEvent::PromptFinished {
                    session_id,
                    stop_reason: res.stop_reason,
                    usage: res.usage,
                })
                .await;
        }
        Err(err) => {
            let auth_required = err.is_auth_required();
            let _ = tx
                .send(BackendEvent::PromptError {
                    session_id,
                    message: err.to_string(),
                    auth_required,
                })
                .await;
        }
    }
}

/// Shell-like command tokenizer supporting single quotes, double quotes, and backslash escapes.
///
/// Used for custom ACP launch commands so paths with spaces and quoted flag arguments work cleanly.
pub fn parse_shell_command(raw: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut token_started = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }

        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => match chars.peek().copied() {
                    Some(next @ ('"' | '\\' | '$' | '`')) => {
                        chars.next();
                        current.push(next);
                    }
                    Some(_) => current.push('\\'),
                    None => {
                        return Err(i18n::t("common.acp.err.dangling_escape").to_string());
                    }
                },
                _ => current.push(ch),
            }
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                token_started = true;
            }
            '"' => {
                in_double = true;
                token_started = true;
            }
            '\\' => match chars.next() {
                Some(escaped) => {
                    current.push(escaped);
                    token_started = true;
                }
                None => {
                    return Err(i18n::t("common.acp.err.trailing_escape").to_string());
                }
            },
            c if c.is_whitespace() => {
                if token_started {
                    args.push(std::mem::take(&mut current));
                    token_started = false;
                }
            }
            other => {
                current.push(other);
                token_started = true;
            }
        }
    }

    if in_single {
        return Err(i18n::t("common.acp.err.unclosed_single_quote").to_string());
    }
    if in_double {
        return Err(i18n::t("common.acp.err.unclosed_double_quote").to_string());
    }
    if token_started {
        args.push(current);
    }

    Ok(args)
}

pub(super) async fn connect_agent(
    cfg: &LaunchConfig,
    event_tx: async_channel::Sender<BackendEvent>,
    connection_gen: u64,
    active_gen: Arc<AtomicU64>,
    load_tracker: LoadTracker,
) -> Result<(AcpClient, BackendEvent), String> {
    let wire_log_path = cfg.wire_log_path.clone().or_else(|| {
        if cfg.settings.wire_log_enabled {
            Some(crate::state::default_wire_log_path())
        } else {
            None
        }
    });
    let transport_cfg = TransportConfig {
        default_request_timeout: Some(Duration::from_secs(30)),
        wire_log_path,
    };

    let (client, acp_events, resolved_proxy) = if cfg.use_mock {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (client_read, client_write) = tokio::io::split(client_io);
        let (server_read, server_write) = tokio::io::split(server_io);

        tokio::spawn(run_mock_server(
            BufReader::new(server_read),
            server_write,
            MockServerConfig {
                chunk_delay: Duration::from_millis(25),
            },
        ));

        let (client, events) =
            AcpClient::from_streams(BufReader::new(client_read), client_write, transport_cfg);
        (client, events, None)
    } else {
        let (cmd, resolved_proxy) = match cfg.settings.acp_profile {
            AcpProfileKind::Antigravity => {
                let log_file = default_acp_log_file();
                let add_dirs: Vec<PathBuf> = cfg
                    .settings
                    .additional_dirs
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .collect();
                let launch = AgyLaunchOptions {
                    sandbox: cfg.settings.sandbox_mode.uses_sandbox_flag(),
                    dangerously_skip_permissions: cfg.settings.sandbox_mode.skips_permissions(),
                    process_per_session: cfg.settings.process_per_session,
                    disable_telemetry: cfg.settings.disable_telemetry,
                    include_default_customizations: cfg.settings.include_default_customizations,
                    agent: cfg.settings.agent_name.clone(),
                    add_dirs,
                    log_file,
                    cwd: Some(cfg.initial_cwd.clone()),
                    proxy: cfg.settings.proxy.clone(),
                    ..Default::default()
                };
                launch.build_command().map_err(|e| e.to_string())?
            }
            AcpProfileKind::OpenCode => {
                let mut cmd = AgentCommand::new("opencode")
                    .arg("acp")
                    .cwd(cfg.initial_cwd.clone());
                let resolved = cmd
                    .apply_proxy(&cfg.settings.proxy)
                    .map_err(|e| e.to_string())?;
                (cmd, resolved)
            }
            AcpProfileKind::Custom => {
                let raw = cfg
                    .settings
                    .custom_acp_command
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| i18n::t("common.acp.err.custom_cmd_missing").to_string())?;
                let parsed = parse_shell_command(raw)?;
                let mut parts = parsed.into_iter();
                let prog = parts
                    .next()
                    .filter(|p| !p.is_empty())
                    .ok_or_else(|| i18n::t("common.acp.err.empty_cmd").to_string())?;
                let mut cmd = AgentCommand::new(prog)
                    .args(parts)
                    .cwd(cfg.initial_cwd.clone());
                let resolved = cmd
                    .apply_proxy(&cfg.settings.proxy)
                    .map_err(|e| e.to_string())?;
                (cmd, resolved)
            }
        };

        let (client, events) = AcpClient::spawn(&cmd, transport_cfg).map_err(|e| {
            let prog = cmd.program.display().to_string();
            i18n::tf(
                "common.acp.err.spawn_failed",
                &[("prog", &prog), ("err", &e.to_string())],
            )
        })?;
        (client, events, resolved_proxy)
    };

    let forward_tx = event_tx.clone();
    let gen_for_fwd = Arc::clone(&active_gen);
    let tracker_for_fwd = load_tracker;
    tokio::spawn(async move {
        run_event_forwarder(
            acp_events,
            forward_tx,
            connection_gen,
            gen_for_fwd,
            tracker_for_fwd,
        )
        .await;
    });

    let init = client
        .initialize(InitializeParams::default_for_client(
            "agy-adwaita",
            env!("CARGO_PKG_VERSION"),
        ))
        .await
        .map_err(|err| {
            let msg = i18n::tf(
                "common.acp.err.init_failed",
                &[("err", &err.to_string())],
            );
            let stderr = client.stderr_lines().join("\n");
            if stderr.is_empty() {
                msg
            } else {
                format!("{msg}\n{stderr}")
            }
        })?;

    let (agent_name, agent_version) = match init.agent_info() {
        Some(info) => (info.name.clone(), info.version.clone()),
        None => (
            i18n::t("common.acp.default_agent_name").to_string(),
            String::new(),
        ),
    };

    let caps = init.capabilities();
    let mut account_hint = caps
        .meta
        .as_ref()
        .map(AccountInfo::from_json_meta)
        .unwrap_or_default();
    if let Some(extra_meta) = init.extra.get("_meta") {
        account_hint.merge_from(&AccountInfo::from_json_meta(extra_meta));
    }
    let auth_methods = init.auth_methods().to_vec();

    let connected_ev = BackendEvent::Connected {
        agent_name,
        agent_version,
        capabilities: caps,
        auth_methods,
        account_hint,
        resolved_proxy,
        is_mock: cfg.use_mock,
    };

    Ok((client, connected_ev))
}

pub(super) async fn run_event_forwarder(
    mut acp_events: mpsc::Receiver<AcpEvent>,
    forward_tx: async_channel::Sender<BackendEvent>,
    connection_gen: u64,
    active_gen: Arc<AtomicU64>,
    load_tracker: LoadTracker,
) {
    let mut reported_exit = false;
    let mut batch: Vec<SessionUpdateNotification> = Vec::new();

    let flush_batch = |batch: &mut Vec<SessionUpdateNotification>,
                       tx: &async_channel::Sender<BackendEvent>| {
        let items = std::mem::take(batch);
        let tx = tx.clone();
        async move {
            if items.is_empty() {
                return true;
            }
            tx.send(BackendEvent::SessionUpdates(items)).await.is_ok()
        }
    };

    'outer: while let Some(first) = acp_events.recv().await {
        let mut current = Some(first);
        let mut raw_seen = 0usize;

        while let Some(ev) = current.take() {
            raw_seen += 1;
            match ev {
                AcpEvent::SessionUpdate(notif) => {
                    if !load_tracker.should_drop_update(&notif.session_id) {
                        coalesce_session_update(&mut batch, notif);
                    }
                }
                AcpEvent::PermissionRequest(req) => {
                    if !flush_batch(&mut batch, &forward_tx).await {
                        break 'outer;
                    }
                    if forward_tx
                        .send(BackendEvent::PermissionRequested(req))
                        .await
                        .is_err()
                    {
                        break 'outer;
                    }
                    break;
                }
                AcpEvent::FlushBarrier(barrier) => {
                    if !flush_batch(&mut batch, &forward_tx).await {
                        barrier.complete();
                        break 'outer;
                    }
                    barrier.complete();
                    break;
                }
                AcpEvent::ProcessExited {
                    status,
                    stderr_tail,
                } => {
                    if !flush_batch(&mut batch, &forward_tx).await {
                        break 'outer;
                    }
                    reported_exit = true;
                    if active_gen.load(Ordering::Acquire) == connection_gen {
                        let reason = match status {
                            Some(st) => match (st.code, st.signal) {
                                (Some(code), Some(sig)) => i18n::tf(
                                    "common.acp.err.process_exited_code_signal",
                                    &[("code", &code.to_string()), ("signal", &sig.to_string())],
                                ),
                                (Some(code), None) => i18n::tf(
                                    "common.acp.err.process_exited_code",
                                    &[("code", &code.to_string())],
                                ),
                                (None, Some(sig)) => i18n::tf(
                                    "common.acp.err.process_exited_signal",
                                    &[("signal", &sig.to_string())],
                                ),
                                (None, None) => i18n::t("common.acp.err.process_exited").to_string(),
                            },
                            None => i18n::t("common.acp.err.process_exited").to_string(),
                        };
                        let _ = forward_tx
                            .send(BackendEvent::Disconnected {
                                reason,
                                stderr_tail,
                            })
                            .await;
                    }
                }
                AcpEvent::TransportClosed => {
                    let _ = flush_batch(&mut batch, &forward_tx).await;
                    if !reported_exit && active_gen.load(Ordering::Acquire) == connection_gen {
                        let _ = forward_tx
                            .send(BackendEvent::Disconnected {
                                reason: i18n::t("common.acp.err.transport_closed").to_string(),
                                stderr_tail: String::new(),
                            })
                            .await;
                    }
                    break 'outer;
                }
                AcpEvent::OtherNotification(_) => {}
                AcpEvent::OtherRequest(req) => {
                    let method = req.method.clone();
                    debug!(method = %method, "Returning METHOD_NOT_FOUND for unsupported ACP request");
                    let _ = req.respond_err(
                        rpc_codes::METHOD_NOT_FOUND,
                        format!("Method not implemented by agy-adwaita client: {method}"),
                        None,
                    );
                }
            }

            if raw_seen >= MAX_FORWARD_COALESCE_BATCH {
                break;
            }
            if let Ok(next) = acp_events.try_recv() {
                current = Some(next);
            }
        }

        if !flush_batch(&mut batch, &forward_tx).await {
            break;
        }
    }
}

fn default_acp_log_file() -> Option<PathBuf> {
    let base = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".cache"))
        })?;
    let dir = base.join("agy-adwaita");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir.join("agy-acp.log"))
}

#[cfg(test)]
mod tests {
    use super::parse_shell_command;

    #[test]
    fn parses_shell_command_with_quotes_spaces_and_escapes() {
        assert_eq!(
            parse_shell_command(r#""/opt/My Agent/bin/acp" --flag 'hello world' --msg="a \"b\" c""#)
                .unwrap(),
            vec![
                "/opt/My Agent/bin/acp",
                "--flag",
                "hello world",
                "--msg=a \"b\" c",
            ]
        );
        assert_eq!(
            parse_shell_command(r"my\ agent --path=/tmp/a\ b --empty ''").unwrap(),
            vec!["my agent", "--path=/tmp/a b", "--empty", ""]
        );
        assert_eq!(
            parse_shell_command("  opencode   acp  ").unwrap(),
            vec!["opencode", "acp"]
        );
    }

    #[test]
    fn rejects_unclosed_quotes_and_trailing_backslash() {
        assert!(parse_shell_command("agent 'unclosed").is_err());
        assert!(parse_shell_command(r#"agent "unclosed"#).is_err());
        assert!(parse_shell_command(r"agent --arg\").is_err());
    }

    #[test]
    fn coalesces_high_volume_streaming_and_preserves_turn_boundaries() {
        use agy_acp::{
            AcpEvent, ContentBlock, PlanEntry, PlanEntryStatus, SessionUpdate,
            SessionUpdateNotification, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo, ToolKind,
        };
        use serde_json::Map;

        let mut batch = Vec::new();
        for i in 0..10_000usize {
            let sid = "sess-huge".to_string();
            let update = match i % 200 {
                198 => SessionUpdate::UsageUpdate {
                    used: i as u64,
                    size: 200_000,
                    cost: None,
                    raw: serde_json::json!({ "turn": i }),
                },
                199 => SessionUpdate::Plan {
                    entries: vec![PlanEntry {
                        content: format!("step {i}"),
                        priority: None,
                        status: PlanEntryStatus::InProgress,
                        extra: Map::new(),
                    }],
                },
                _ => SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text("x"),
                },
            };
            super::coalesce_session_update(&mut batch, SessionUpdateNotification { session_id: sid, update });
        }

        // Burst of 10,000 updates collapses to <= 200 entries with bounded backscan deduplication.
        assert!(
            batch.len() <= 200,
            "expected massive compaction, got {} entries",
            batch.len()
        );

        // Cross a turn boundary and merge consecutive ToolCallUpdates on one id.
        super::coalesce_session_update(
            &mut batch,
            SessionUpdateNotification {
                session_id: "sess-huge".into(),
                update: SessionUpdate::UserMessageChunk {
                    content: ContentBlock::text("next turn"),
                },
            },
        );
        super::coalesce_session_update(
            &mut batch,
            SessionUpdateNotification {
                session_id: "sess-huge".into(),
                update: SessionUpdate::ToolCall(ToolCallInfo {
                    tool_call_id: "tc-1".into(),
                    title: "Read".into(),
                    kind: Some(ToolKind::Read),
                    status: Some(ToolCallStatus::InProgress),
                    content: Vec::new(),
                    locations: Vec::new(),
                    raw_input: None,
                    raw_output: None,
                    extra: Map::new(),
                }),
            },
        );
        super::coalesce_session_update(
            &mut batch,
            SessionUpdateNotification {
                session_id: "sess-huge".into(),
                update: SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                    tool_call_id: "tc-1".into(),
                    title: Some("Read Cargo.toml".into()),
                    kind: None,
                    status: Some(ToolCallStatus::InProgress),
                    content: None,
                    locations: None,
                    raw_input: None,
                    raw_output: None,
                    extra: Map::new(),
                }),
            },
        );
        super::coalesce_session_update(
            &mut batch,
            SessionUpdateNotification {
                session_id: "sess-huge".into(),
                update: SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                    tool_call_id: "tc-1".into(),
                    title: None,
                    kind: None,
                    status: Some(ToolCallStatus::Completed),
                    content: None,
                    locations: None,
                    raw_input: None,
                    raw_output: Some(serde_json::json!({ "ok": true })),
                    extra: Map::new(),
                }),
            },
        );
        super::coalesce_session_update(
            &mut batch,
            SessionUpdateNotification {
                session_id: "sess-huge".into(),
                update: SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text("after tool"),
                },
            },
        );

        let text_chunks: usize = batch
            .iter()
            .filter_map(|n| match &n.update {
                SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::Text { text, .. },
                } => Some(text.len()),
                _ => None,
            })
            .sum();
        assert_eq!(text_chunks, 9900 + "after tool".len());

        // UsageUpdate bursts stay strongly bounded/deduplicated inside the coalescing window.
        let usage_count = batch
            .iter()
            .filter(|n| matches!(n.update, SessionUpdate::UsageUpdate { .. }))
            .count();
        assert!(
            usage_count <= 2,
            "expected UsageUpdate backscan coalescing, got {usage_count}"
        );

        let tool_update_count = batch
            .iter()
            .filter(|n| matches!(n.update, SessionUpdate::ToolCallUpdate(_)))
            .count();
        assert_eq!(tool_update_count, 1);
        assert!(batch.iter().any(|n| matches!(
            &n.update,
            SessionUpdate::ToolCallUpdate(info)
                if info.title.as_deref() == Some("Read Cargo.toml")
                    && info.status == Some(ToolCallStatus::Completed)
                    && info.raw_output.is_some()
        )));
        let _ = std::any::type_name::<AcpEvent>();
    }

    #[test]
    fn load_tracker_cancellation_and_event_forwarder_filtering() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicU64;

        use agy_acp::{AcpEvent, ContentBlock, SessionUpdate, SessionUpdateNotification};
        use tokio::sync::mpsc;

        let tracker = super::LoadTracker::default();
        tracker.register_load("s1", 1);
        assert!(tracker.try_begin_in_flight("s1", 1));
        assert!(tracker.is_current("s1", 1));
        assert!(!tracker.should_drop_update("s1"));

        // Superseding in-flight load 1 with load 2 drops stale updates from load 1 immediately.
        tracker.register_load("s1", 2);
        assert!(!tracker.is_current("s1", 1));
        assert!(tracker.is_current("s1", 2));
        assert!(tracker.should_drop_update("s1"));

        // Once load 1 finishes (while holding session lock), suppression clears before load 2 begins RPC.
        assert!(!tracker.finish_load("s1", 1));
        assert!(!tracker.should_drop_update("s1"));
        assert!(tracker.try_begin_in_flight("s1", 2));
        assert!(!tracker.should_drop_update("s1"));
        assert!(tracker.finish_load("s1", 2));

        // Out-of-order 3-load race: gen 2 superseded by gen 3 BEFORE gen 2 acquires session lock;
        // gen 3 wins lock first and must NOT have its updates dropped while gen 2 is still pending.
        tracker.register_load("s-ooo", 1);
        assert!(tracker.try_begin_in_flight("s-ooo", 1));
        tracker.register_load("s-ooo", 2);
        tracker.register_load("s-ooo", 3);
        assert!(tracker.should_drop_update("s-ooo")); // gen 1 in-flight still dropped
        assert!(!tracker.finish_load("s-ooo", 1));
        assert!(!tracker.should_drop_update("s-ooo"));
        // Gen 3 wins lock BEFORE queued gen 2 runs:
        assert!(tracker.try_begin_in_flight("s-ooo", 3));
        assert!(!tracker.should_drop_update("s-ooo"));
        assert!(tracker.finish_load("s-ooo", 3));
        // Queued gen 2 finally runs: try_begin_in_flight fails cleanly and touches nothing.
        assert!(!tracker.try_begin_in_flight("s-ooo", 2));
        assert!(!tracker.should_drop_update("s-ooo"));
        assert!(!tracker.finish_load("s-ooo", 2));

        // Direct cancellation while in-flight drops updates until finish_load clears in_flight_gen.
        tracker.register_load("s-drop", 7);
        assert!(tracker.try_begin_in_flight("s-drop", 7));
        tracker.cancel_load("s-drop", 7);
        assert!(tracker.should_drop_update("s-drop"));
        assert!(!tracker.finish_load("s-drop", 7));
        assert!(!tracker.should_drop_update("s-drop"));

        // Event forwarder drops in-flight cancelled updates and coalesces active ones into SessionUpdates.
        tracker.register_load("s-cancelled", 10);
        assert!(tracker.try_begin_in_flight("s-cancelled", 10));
        tracker.cancel_load("s-cancelled", 10);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (acp_tx, acp_rx) = mpsc::channel(32);
            let (fwd_tx, fwd_rx) = async_channel::bounded(16);
            let active_gen = Arc::new(AtomicU64::new(1));

            let fwd = tokio::spawn(super::run_event_forwarder(
                acp_rx,
                fwd_tx,
                1,
                active_gen,
                tracker.clone(),
            ));

            for part in ["hel", "lo "] {
                acp_tx
                    .send(AcpEvent::SessionUpdate(SessionUpdateNotification {
                        session_id: "s-cancelled".into(),
                        update: SessionUpdate::AgentMessageChunk {
                            content: ContentBlock::text("stale"),
                        },
                    }))
                    .await
                    .unwrap();
                acp_tx
                    .send(AcpEvent::SessionUpdate(SessionUpdateNotification {
                        session_id: "s-live".into(),
                        update: SessionUpdate::AgentMessageChunk {
                            content: ContentBlock::text(part),
                        },
                    }))
                    .await
                    .unwrap();
            }
            acp_tx
                .send(AcpEvent::SessionUpdate(SessionUpdateNotification {
                    session_id: "s-live".into(),
                    update: SessionUpdate::AgentMessageChunk {
                        content: ContentBlock::text("world"),
                    },
                }))
                .await
                .unwrap();
            acp_tx.send(AcpEvent::TransportClosed).await.unwrap();
            drop(acp_tx);

            let mut received_texts = Vec::new();
            let mut saw_disconnected = false;
            while let Ok(ev) = fwd_rx.recv().await {
                match ev {
                    crate::runtime::BackendEvent::SessionUpdates(items) => {
                        for item in items {
                            assert_ne!(item.session_id, "s-cancelled");
                            if let SessionUpdate::AgentMessageChunk {
                                content: ContentBlock::Text { text, .. },
                            } = item.update
                            {
                                received_texts.push(text);
                            }
                        }
                    }
                    crate::runtime::BackendEvent::Disconnected { .. } => {
                        saw_disconnected = true;
                    }
                    _ => {}
                }
            }
            fwd.await.unwrap();
            assert_eq!(received_texts.concat(), "hello world");
            assert!(saw_disconnected);
        });
    }
}
