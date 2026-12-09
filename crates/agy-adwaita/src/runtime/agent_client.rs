use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use agy_acp::mock::{MockServerConfig, run_mock_server};
use agy_acp::{
    AccountInfo, AcpClient, AcpEvent, AgentCommand, AgyLaunchOptions, ContentBlock,
    InitializeParams, SessionPromptParams, TransportConfig, rpc_codes,
};
use tokio::io::BufReader;
use tracing::debug;

use crate::state::{AcpProfileKind, ComposerAttachment, LaunchConfig};

use super::BackendEvent;
use super::git::run_git;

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
                inline_prefix.push_str(&format!(
                    "Результат локальной команды `$ {command}`:\n```\n{output}\n```\n\n"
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
                    inline_prefix.push_str(&format!("[Изображение: {name}]\n"));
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
) {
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
                        return Err("Незавершённое экранирование `\\` в команде ACP".to_string());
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
                    return Err("Незавершённое экранирование `\\` в конце команды ACP".to_string());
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
        return Err("Незакрытая одинарная кавычка `'` в команде ACP".to_string());
    }
    if in_double {
        return Err("Незакрытая двойная кавычка `\"` в команде ACP".to_string());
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

    let (client, mut acp_events, resolved_proxy) = if cfg.use_mock {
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
                    .ok_or_else(|| {
                        "Укажите команду запуска для пользовательского ACP-профиля в Настройках"
                            .to_string()
                    })?;
                let parsed = parse_shell_command(raw)?;
                let mut parts = parsed.into_iter();
                let prog = parts
                    .next()
                    .filter(|p| !p.is_empty())
                    .ok_or_else(|| "Пустая команда ACP".to_string())?;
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
            format!(
                "Не удалось запустить `{}`: {e}",
                cmd.program.display()
            )
        })?;
        (client, events, resolved_proxy)
    };

    let forward_tx = event_tx.clone();
    tokio::spawn(async move {
        let mut reported_exit = false;
        while let Some(ev) = acp_events.recv().await {
            match ev {
                AcpEvent::SessionUpdate(notif) => {
                    if forward_tx
                        .send(BackendEvent::SessionUpdate(notif))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                AcpEvent::PermissionRequest(req) => {
                    if forward_tx
                        .send(BackendEvent::PermissionRequested(req))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                AcpEvent::FlushBarrier(barrier) => {
                    barrier.complete();
                }
                AcpEvent::ProcessExited {
                    status,
                    stderr_tail,
                } => {
                    reported_exit = true;
                    if active_gen.load(Ordering::Acquire) == connection_gen {
                        let reason = match status {
                            Some(st) => format!(
                                "Процесс агента завершился (code={:?}, signal={:?})",
                                st.code, st.signal
                            ),
                            None => "Процесс агента завершился".to_string(),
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
                    if !reported_exit && active_gen.load(Ordering::Acquire) == connection_gen {
                        let _ = forward_tx
                            .send(BackendEvent::Disconnected {
                                reason: "Соединение ACP закрыто".to_string(),
                                stderr_tail: String::new(),
                            })
                            .await;
                    }
                    break;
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
        }
    });

    let init = client
        .initialize(InitializeParams::default_for_client(
            "agy-adwaita",
            env!("CARGO_PKG_VERSION"),
        ))
        .await
        .map_err(|err| {
            let stderr = client.stderr_lines().join("\n");
            if stderr.is_empty() {
                format!("Ошибка initialize ACP: {err}")
            } else {
                format!("Ошибка initialize ACP: {err}\n{stderr}")
            }
        })?;

    let (agent_name, agent_version) = match init.agent_info() {
        Some(info) => (info.name.clone(), info.version.clone()),
        None => ("ACP Agent".to_string(), String::new()),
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
}
