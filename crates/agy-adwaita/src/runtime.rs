use std::path::{Path, PathBuf};
use std::time::Duration;

use agy_acp::mock::{MockServerConfig, run_mock_server};
use agy_acp::{
    AccountInfo, AcpClient, AcpEvent, AgentCapabilities, AgentCommand, AgyLaunchOptions,
    AuthMethod, ContentBlock, InitializeParams, PermissionRequest, ProxyConfig, QuotaSnapshot,
    ResolvedProxy, SessionConfigOption, SessionForkParams, SessionListParams, SessionLoadParams,
    SessionModesState, SessionNewParams, SessionPromptParams, SessionResumeParams, SessionSummary,
    SessionUpdateNotification, StopReason, TokenUsage, TransportConfig, fetch_agy_quota,
    rpc_codes,
};
use serde_json::Value;
use tokio::io::BufReader;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::state::{
    AcpProfileKind, ComposerAttachment, GitFileChange, GitRepoInfo, GitWorktreeEntry, LaunchConfig,
    normalize_dir_path,
};

/// Commands dispatched from the GTK4 main thread to the background Tokio runtime.
#[derive(Debug)]
pub enum BackendCommand {
    Connect(LaunchConfig),
    DetectGitInfo {
        cwd: PathBuf,
    },
    CheckoutGitBranch {
        cwd: PathBuf,
        branch: String,
    },
    CreateGitBranch {
        cwd: PathBuf,
        branch: String,
    },
    CreateGitWorktree {
        cwd: PathBuf,
        branch: String,
    },
    LoadGitDiff {
        cwd: PathBuf,
        rel_path: String,
        untracked: bool,
    },
    ToggleGitStage {
        cwd: PathBuf,
        rel_path: String,
        stage: bool,
    },
    RevertGitFile {
        cwd: PathBuf,
        rel_path: String,
        untracked: bool,
    },
    ScanWorkspaceFiles {
        cwd: PathBuf,
    },
    RunShellCommand {
        session_id: Option<String>,
        cwd: PathBuf,
        command: String,
    },
    RunPaneTerminalCommand {
        cwd: PathBuf,
        command: String,
    },
    ForkSession {
        session_id: String,
        cwd: PathBuf,
    },
    FetchQuota {
        proxy: ProxyConfig,
        use_mock: bool,
    },
    /// Pre-warms a hidden draft session so the start screen immediately displays live
    /// ACP Model / Thinking / Mode dropdowns before the user sends a message.
    PrepareDraftSession {
        cwd: PathBuf,
        pending_config: Vec<(String, Value)>,
        pending_mode: Option<String>,
    },
    CreateSession {
        cwd: PathBuf,
        initial_prompt: Option<String>,
        initial_attachments: Vec<ComposerAttachment>,
        pending_config: Vec<(String, Value)>,
        pending_mode: Option<String>,
    },
    ListSessions {
        cwd: Option<PathBuf>,
    },
    LoadSession {
        session_id: String,
        cwd: PathBuf,
    },
    SendPrompt {
        session_id: String,
        text: String,
        attachments: Vec<ComposerAttachment>,
    },
    SetConfigOption {
        session_id: String,
        config_id: String,
        value: Value,
    },
    SetSessionMode {
        session_id: String,
        mode_id: String,
    },
    CancelSession {
        session_id: String,
    },
    CloseSession {
        session_id: String,
    },
    Authenticate {
        method_id: String,
    },
    TogglePluginCli {
        name: String,
        enabled: bool,
    },
    ToggleMcpCli {
        name: String,
        enabled: bool,
    },
    Shutdown,
}

/// Events delivered from the background Tokio runtime back to GTK4 (`glib::spawn_future_local`).
#[derive(Debug)]
pub enum BackendEvent {
    Connecting,
    Connected {
        agent_name: String,
        agent_version: String,
        capabilities: AgentCapabilities,
        auth_methods: Vec<AuthMethod>,
        account_hint: AccountInfo,
        resolved_proxy: Option<ResolvedProxy>,
        is_mock: bool,
    },
    Authenticated {
        method_id: String,
        error: Option<String>,
    },
    CustomizationCliResult {
        message: String,
        is_error: bool,
    },
    ConnectionError(String),
    GitInfoDetected {
        cwd: PathBuf,
        info: Option<GitRepoInfo>,
    },
    GitCheckoutFinished {
        branch: String,
        error: Option<String>,
    },
    GitWorktreeCreated {
        path: PathBuf,
        branch: String,
        error: Option<String>,
    },
    GitDiffLoaded {
        rel_path: String,
        full_path: PathBuf,
        diff_text: Option<String>,
        error: Option<String>,
    },
    GitFileActionFinished {
        message: String,
        is_error: bool,
    },
    WorkspaceFilesScanned {
        cwd: PathBuf,
        files: Vec<String>,
    },
    ShellCommandFinished {
        session_id: Option<String>,
        command: String,
        output: String,
        failed: bool,
    },
    PaneTerminalFinished {
        cwd: PathBuf,
        command: String,
        output: String,
        failed: bool,
    },
    DraftSessionReady {
        session_id: String,
        cwd: PathBuf,
        modes: Option<SessionModesState>,
        config_options: Vec<SessionConfigOption>,
        account_hint: AccountInfo,
    },
    QuotaLoading,
    QuotaUpdated(QuotaSnapshot),
    QuotaError(String),
    SessionCreated {
        session_id: String,
        cwd: PathBuf,
        modes: Option<SessionModesState>,
        config_options: Vec<SessionConfigOption>,
        account_hint: AccountInfo,
        initial_prompt: Option<String>,
        initial_attachments: Vec<ComposerAttachment>,
    },
    SessionsListed {
        sessions: Vec<SessionSummary>,
    },
    SessionLoaded {
        session_id: String,
        modes: Option<SessionModesState>,
        config_options: Vec<SessionConfigOption>,
        account_hint: AccountInfo,
    },
    SessionLoadError {
        session_id: String,
        message: String,
    },
    ConfigOptionsUpdated {
        session_id: String,
        config_options: Vec<SessionConfigOption>,
    },
    SessionError(String),
    PromptStarted {
        session_id: String,
    },
    SessionUpdate(SessionUpdateNotification),
    PermissionRequested(PermissionRequest),
    PromptFinished {
        session_id: String,
        stop_reason: StopReason,
        usage: Option<TokenUsage>,
    },
    PromptError {
        session_id: String,
        message: String,
        auth_required: bool,
    },
    Disconnected {
        reason: String,
        stderr_tail: String,
    },
}

/// Handle held by the GTK4 main window to talk to the background Tokio ACP worker.
#[derive(Clone)]
pub struct BackendController {
    cmd_tx: mpsc::UnboundedSender<BackendCommand>,
}

impl BackendController {
    pub fn start() -> (Self, async_channel::Receiver<BackendEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<BackendCommand>();
        let (event_tx, event_rx) = async_channel::unbounded::<BackendEvent>();

        std::thread::Builder::new()
            .name("agy-tokio-runtime".to_string())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .worker_threads(2)
                    .thread_name("agy-acp-worker")
                    .build()
                    .expect("failed to build Tokio runtime");

                rt.block_on(backend_loop(cmd_rx, event_tx));
            })
            .expect("failed to spawn Tokio runtime thread");

        (Self { cmd_tx }, event_rx)
    }

    pub fn send(&self, cmd: BackendCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn connect(&self, config: LaunchConfig) {
        self.send(BackendCommand::Connect(config));
    }

    pub fn detect_git_info(&self, cwd: PathBuf) {
        self.send(BackendCommand::DetectGitInfo { cwd });
    }

    pub fn checkout_git_branch(&self, cwd: PathBuf, branch: String) {
        self.send(BackendCommand::CheckoutGitBranch { cwd, branch });
    }

    pub fn create_git_branch(&self, cwd: PathBuf, branch: String) {
        self.send(BackendCommand::CreateGitBranch { cwd, branch });
    }

    pub fn create_git_worktree(&self, cwd: PathBuf, branch: String) {
        self.send(BackendCommand::CreateGitWorktree { cwd, branch });
    }

    pub fn load_git_diff(&self, cwd: PathBuf, rel_path: String, untracked: bool) {
        self.send(BackendCommand::LoadGitDiff {
            cwd,
            rel_path,
            untracked,
        });
    }

    pub fn toggle_git_stage(&self, cwd: PathBuf, rel_path: String, stage: bool) {
        self.send(BackendCommand::ToggleGitStage {
            cwd,
            rel_path,
            stage,
        });
    }

    pub fn revert_git_file(&self, cwd: PathBuf, rel_path: String, untracked: bool) {
        self.send(BackendCommand::RevertGitFile {
            cwd,
            rel_path,
            untracked,
        });
    }

    pub fn run_pane_terminal_command(&self, cwd: PathBuf, command: String) {
        self.send(BackendCommand::RunPaneTerminalCommand { cwd, command });
    }

    pub fn scan_workspace_files(&self, cwd: PathBuf) {
        self.send(BackendCommand::ScanWorkspaceFiles { cwd });
    }

    pub fn run_shell_command(&self, session_id: Option<String>, cwd: PathBuf, command: String) {
        self.send(BackendCommand::RunShellCommand {
            session_id,
            cwd,
            command,
        });
    }

    pub fn fork_session(&self, session_id: String, cwd: PathBuf) {
        self.send(BackendCommand::ForkSession { session_id, cwd });
    }

    pub fn prepare_draft_session(
        &self,
        cwd: PathBuf,
        pending_config: Vec<(String, Value)>,
        pending_mode: Option<String>,
    ) {
        self.send(BackendCommand::PrepareDraftSession {
            cwd,
            pending_config,
            pending_mode,
        });
    }

    pub fn fetch_quota(&self, proxy: ProxyConfig, use_mock: bool) {
        self.send(BackendCommand::FetchQuota { proxy, use_mock });
    }

    pub fn create_session(
        &self,
        cwd: PathBuf,
        initial_prompt: Option<String>,
        initial_attachments: Vec<ComposerAttachment>,
        pending_config: Vec<(String, Value)>,
        pending_mode: Option<String>,
    ) {
        self.send(BackendCommand::CreateSession {
            cwd,
            initial_prompt,
            initial_attachments,
            pending_config,
            pending_mode,
        });
    }

    pub fn list_sessions(&self, cwd: Option<PathBuf>) {
        self.send(BackendCommand::ListSessions { cwd });
    }

    pub fn load_session(&self, session_id: String, cwd: PathBuf) {
        self.send(BackendCommand::LoadSession { session_id, cwd });
    }

    pub fn send_prompt(
        &self,
        session_id: String,
        text: String,
        attachments: Vec<ComposerAttachment>,
    ) {
        self.send(BackendCommand::SendPrompt {
            session_id,
            text,
            attachments,
        });
    }

    pub fn set_config_option(&self, session_id: String, config_id: String, value: Value) {
        self.send(BackendCommand::SetConfigOption {
            session_id,
            config_id,
            value,
        });
    }

    pub fn set_session_mode(&self, session_id: String, mode_id: String) {
        self.send(BackendCommand::SetSessionMode {
            session_id,
            mode_id,
        });
    }

    pub fn cancel_session(&self, session_id: String) {
        self.send(BackendCommand::CancelSession { session_id });
    }

    pub fn close_session(&self, session_id: String) {
        self.send(BackendCommand::CloseSession { session_id });
    }

    pub fn authenticate(&self, method_id: String) {
        self.send(BackendCommand::Authenticate { method_id });
    }

    pub fn toggle_plugin_cli(&self, name: String, enabled: bool) {
        self.send(BackendCommand::TogglePluginCli { name, enabled });
    }

    pub fn toggle_mcp_cli(&self, name: String, enabled: bool) {
        self.send(BackendCommand::ToggleMcpCli { name, enabled });
    }

    pub fn shutdown(&self) {
        self.send(BackendCommand::Shutdown);
    }
}

async fn backend_loop(
    mut cmd_rx: mpsc::UnboundedReceiver<BackendCommand>,
    event_tx: async_channel::Sender<BackendEvent>,
) {
    let mut active_client: Option<AcpClient> = None;

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            BackendCommand::Connect(cfg) => {
                if let Some(old) = active_client.take() {
                    let _ = old.shutdown().await;
                }
                let _ = event_tx.send(BackendEvent::Connecting).await;

                match connect_agent(&cfg, event_tx.clone()).await {
                    Ok((client, init_ev)) => {
                        active_client = Some(client);
                        let _ = event_tx.send(init_ev).await;
                    }
                    Err(err_msg) => {
                        let _ = event_tx.send(BackendEvent::ConnectionError(err_msg)).await;
                    }
                }
            }
            BackendCommand::DetectGitInfo { cwd } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::CheckoutGitBranch { cwd, branch } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let err = checkout_git_branch_async(&cwd, &branch).await.err();
                    let _ = tx
                        .send(BackendEvent::GitCheckoutFinished {
                            branch,
                            error: err,
                        })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::CreateGitBranch { cwd, branch } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let err = create_git_branch_async(&cwd, &branch).await.err();
                    let _ = tx
                        .send(BackendEvent::GitCheckoutFinished {
                            branch,
                            error: err,
                        })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::CreateGitWorktree { cwd, branch } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    match create_git_worktree_async(&cwd, &branch).await {
                        Ok(wt_path) => {
                            let _ = tx
                                .send(BackendEvent::GitWorktreeCreated {
                                    path: wt_path,
                                    branch,
                                    error: None,
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::GitWorktreeCreated {
                                    path: cwd.clone(),
                                    branch,
                                    error: Some(err),
                                })
                                .await;
                        }
                    }
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::LoadGitDiff {
                cwd,
                rel_path,
                untracked,
            } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let full_path = cwd.join(&rel_path);
                    match load_git_diff_async(&cwd, &rel_path, untracked).await {
                        Ok(diff_text) => {
                            let _ = tx
                                .send(BackendEvent::GitDiffLoaded {
                                    rel_path,
                                    full_path,
                                    diff_text,
                                    error: None,
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::GitDiffLoaded {
                                    rel_path,
                                    full_path,
                                    diff_text: None,
                                    error: Some(err),
                                })
                                .await;
                        }
                    }
                });
            }
            BackendCommand::ToggleGitStage {
                cwd,
                rel_path,
                stage,
            } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let args = if stage {
                        vec!["add", "--", rel_path.as_str()]
                    } else {
                        vec!["reset", "HEAD", "--", rel_path.as_str()]
                    };
                    let res = run_git(&cwd, &args, 4).await;
                    let (message, is_error) = match res {
                        Some(out) if out.status.success() => (
                            if stage {
                                format!("Файл добавлен в индекс (stage): {rel_path}")
                            } else {
                                format!("Файл убран из индекса (unstage): {rel_path}")
                            },
                            false,
                        ),
                        Some(out) => (
                            String::from_utf8_lossy(&out.stderr).trim().to_string(),
                            true,
                        ),
                        None => ("Ошибка выполнения git".into(), true),
                    };
                    let _ = tx
                        .send(BackendEvent::GitFileActionFinished { message, is_error })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::RevertGitFile {
                cwd,
                rel_path,
                untracked,
            } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let (message, is_error) = if untracked {
                        let target = cwd.join(&rel_path);
                        let rm = if target.is_dir() {
                            tokio::fs::remove_dir_all(&target).await
                        } else {
                            tokio::fs::remove_file(&target).await
                        };
                        match rm {
                            Ok(()) => (format!("Удалён неотслеживаемый файл: {rel_path}"), false),
                            Err(e) => (format!("Не удалось удалить {rel_path}: {e}"), true),
                        }
                    } else {
                        match run_git(&cwd, &["checkout", "--", &rel_path], 4).await {
                            Some(out) if out.status.success() => {
                                (format!("Изменения отменены: {rel_path}"), false)
                            }
                            Some(out) => (
                                String::from_utf8_lossy(&out.stderr).trim().to_string(),
                                true,
                            ),
                            None => ("Ошибка git checkout --".into(), true),
                        }
                    };
                    let _ = tx
                        .send(BackendEvent::GitFileActionFinished { message, is_error })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::RunPaneTerminalCommand { cwd, command } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let (output, failed) = run_local_shell_async(&cwd, &command).await;
                    let _ = tx
                        .send(BackendEvent::PaneTerminalFinished {
                            cwd: cwd.clone(),
                            command,
                            output,
                            failed,
                        })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::ScanWorkspaceFiles { cwd } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let files = scan_workspace_files_async(&cwd).await;
                    let _ = tx
                        .send(BackendEvent::WorkspaceFilesScanned { cwd, files })
                        .await;
                });
            }
            BackendCommand::RunShellCommand {
                session_id,
                cwd,
                command,
            } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let (output, failed) = run_local_shell_async(&cwd, &command).await;
                    let _ = tx
                        .send(BackendEvent::ShellCommandFinished {
                            session_id,
                            command,
                            output,
                            failed,
                        })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::ForkSession { session_id, cwd } => {
                let Some(client) = active_client.clone() else {
                    let _ = event_tx
                        .send(BackendEvent::SessionError(
                            "ACP-агент не подключён".into(),
                        ))
                        .await;
                    continue;
                };
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let params = SessionForkParams {
                        session_id,
                        cwd: cwd.to_string_lossy().into_owned(),
                        mcp_servers: Vec::new(),
                    };
                    match client.session_fork(params).await {
                        Ok(res) => {
                            let account_hint = res
                                .meta
                                .as_ref()
                                .map(AccountInfo::from_json_meta)
                                .unwrap_or_default();
                            let _ = tx
                                .send(BackendEvent::SessionCreated {
                                    session_id: res.session_id,
                                    cwd,
                                    modes: res.modes,
                                    config_options: res.config_options,
                                    account_hint,
                                    initial_prompt: None,
                                    initial_attachments: Vec::new(),
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::SessionError(format!(
                                    "Не удалось ответвить чат (fork): {err}"
                                )))
                                .await;
                        }
                    }
                });
            }
            BackendCommand::PrepareDraftSession {
                cwd,
                pending_config,
                pending_mode,
            } => {
                let Some(client) = active_client.clone() else {
                    continue;
                };
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let params = SessionNewParams::new(cwd.to_string_lossy());
                    match client.session_new(params).await {
                        Ok(mut res) => {
                            let session_id = res.session_id.clone();
                            for (cfg_id, val) in pending_config {
                                if let Ok(updated) = client
                                    .session_set_config_option(&session_id, cfg_id, val)
                                    .await
                                {
                                    if !updated.config_options.is_empty() {
                                        res.config_options = updated.config_options;
                                    }
                                }
                            }
                            if let Some(mode_id) = pending_mode {
                                if client.session_set_mode(&session_id, &mode_id).await.is_ok() {
                                    if let Some(m) = res.modes.as_mut() {
                                        m.current_mode_id = mode_id;
                                    }
                                }
                            }
                            let account_hint = res
                                .meta
                                .as_ref()
                                .map(AccountInfo::from_json_meta)
                                .unwrap_or_default();

                            let _ = tx
                                .send(BackendEvent::DraftSessionReady {
                                    session_id,
                                    cwd,
                                    modes: res.modes,
                                    config_options: res.config_options,
                                    account_hint,
                                })
                                .await;
                        }
                        Err(err) => {
                            debug!(error = %err, "Draft session pre-warm failed");
                        }
                    }
                });
            }
            BackendCommand::FetchQuota { proxy, use_mock } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(BackendEvent::QuotaLoading).await;
                    if use_mock {
                        let _ = tx
                            .send(BackendEvent::QuotaUpdated(QuotaSnapshot::mock_sample()))
                            .await;
                        return;
                    }
                    match fetch_agy_quota(Path::new("agy"), &proxy).await {
                        Ok(snapshot) => {
                            let _ = tx.send(BackendEvent::QuotaUpdated(snapshot)).await;
                        }
                        Err(err) => {
                            let _ = tx.send(BackendEvent::QuotaError(err.to_string())).await;
                        }
                    }
                });
            }
            BackendCommand::CreateSession {
                cwd,
                initial_prompt,
                initial_attachments,
                pending_config,
                pending_mode,
            } => {
                let Some(client) = active_client.clone() else {
                    let _ = event_tx
                        .send(BackendEvent::SessionError(
                            "ACP-агент не подключён. Нажмите «Переподключить».".into(),
                        ))
                        .await;
                    continue;
                };
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let params = SessionNewParams::new(cwd.to_string_lossy());
                    match client.session_new(params).await {
                        Ok(mut res) => {
                            let session_id = res.session_id.clone();

                            // Apply any model/thinking/mode overrides the user selected before sending
                            for (cfg_id, val) in pending_config {
                                if let Ok(updated) = client
                                    .session_set_config_option(&session_id, cfg_id, val)
                                    .await
                                {
                                    if !updated.config_options.is_empty() {
                                        res.config_options = updated.config_options;
                                    }
                                }
                            }
                            if let Some(mode_id) = pending_mode {
                                if client.session_set_mode(&session_id, &mode_id).await.is_ok() {
                                    if let Some(m) = res.modes.as_mut() {
                                        m.current_mode_id = mode_id;
                                    }
                                }
                            }

                            let account_hint = res
                                .meta
                                .as_ref()
                                .map(AccountInfo::from_json_meta)
                                .unwrap_or_default();

                            let _ = tx
                                .send(BackendEvent::SessionCreated {
                                    session_id: session_id.clone(),
                                    cwd,
                                    modes: res.modes,
                                    config_options: res.config_options,
                                    account_hint,
                                    initial_prompt: initial_prompt.clone(),
                                    initial_attachments: initial_attachments.clone(),
                                })
                                .await;

                            if initial_prompt.is_some() || !initial_attachments.is_empty() {
                                let text = initial_prompt.unwrap_or_default();
                                run_prompt_turn(client, session_id, text, initial_attachments, tx)
                                    .await;
                            }
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::SessionError(format!(
                                    "Не удалось создать сессию: {err}"
                                )))
                                .await;
                        }
                    }
                });
            }
            BackendCommand::ListSessions { cwd } => {
                let Some(client) = active_client.clone() else {
                    continue;
                };
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let cwd_str = cwd.map(|p| p.to_string_lossy().into_owned());
                    let mut all = Vec::new();
                    let mut cursor: Option<String> = None;
                    for _page in 0..5 {
                        match client
                            .session_list(SessionListParams {
                                cwd: cwd_str.clone(),
                                cursor: cursor.clone(),
                            })
                            .await
                        {
                            Ok(res) => {
                                all.extend(res.sessions);
                                cursor = res.next_cursor;
                                if cursor.is_none() || all.len() >= 150 {
                                    break;
                                }
                            }
                            Err(err) => {
                                debug!(error = %err, "session/list failed");
                                break;
                            }
                        }
                    }
                    let _ = tx.send(BackendEvent::SessionsListed { sessions: all }).await;
                });
            }
            BackendCommand::LoadSession { session_id, cwd } => {
                let Some(client) = active_client.clone() else {
                    let _ = event_tx
                        .send(BackendEvent::SessionLoadError {
                            session_id,
                            message: "ACP-агент не подключён".into(),
                        })
                        .await;
                    continue;
                };
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let cwd_str = cwd.to_string_lossy().into_owned();
                    let caps = client.capabilities().unwrap_or_default();

                    let res = if caps.supports_load_session() {
                        match client
                            .session_load(SessionLoadParams {
                                session_id: session_id.clone(),
                                cwd: cwd_str.clone(),
                                mcp_servers: Vec::new(),
                            })
                            .await
                        {
                            Ok(ok) => Ok(ok),
                            Err(load_err) if caps.supports_resume() => client
                                .session_resume(SessionResumeParams {
                                    session_id: session_id.clone(),
                                    cwd: cwd_str,
                                    mcp_servers: Vec::new(),
                                })
                                .await
                                .map_err(|_| load_err),
                            Err(e) => Err(e),
                        }
                    } else if caps.supports_resume() {
                        client
                            .session_resume(SessionResumeParams {
                                session_id: session_id.clone(),
                                cwd: cwd_str,
                                mcp_servers: Vec::new(),
                            })
                            .await
                    } else {
                        Err(agy_acp::AcpError::Protocol(
                            "Агент не поддерживает загрузку истории сессий".into(),
                        ))
                    };

                    // Let the ACP event forwarder flush replayed history updates before SessionLoaded.
                    tokio::time::sleep(Duration::from_millis(30)).await;

                    match res {
                        Ok(loaded) => {
                            let account_hint = loaded
                                .meta
                                .as_ref()
                                .map(AccountInfo::from_json_meta)
                                .unwrap_or_default();
                            let _ = tx
                                .send(BackendEvent::SessionLoaded {
                                    session_id,
                                    modes: loaded.modes,
                                    config_options: loaded.config_options,
                                    account_hint,
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::SessionLoadError {
                                    session_id,
                                    message: format!("Не удалось загрузить чат: {err}"),
                                })
                                .await;
                        }
                    }
                });
            }
            BackendCommand::SendPrompt {
                session_id,
                text,
                attachments,
            } => {
                let Some(client) = active_client.clone() else {
                    let _ = event_tx
                        .send(BackendEvent::PromptError {
                            session_id,
                            message: "ACP-агент не подключён".into(),
                            auth_required: false,
                        })
                        .await;
                    continue;
                };
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    run_prompt_turn(client, session_id, text, attachments, tx).await;
                });
            }
            BackendCommand::SetConfigOption {
                session_id,
                config_id,
                value,
            } => {
                if let Some(client) = active_client.clone() {
                    let tx = event_tx.clone();
                    tokio::spawn(async move {
                        match client
                            .session_set_config_option(&session_id, config_id, value)
                            .await
                        {
                            Ok(res) if !res.config_options.is_empty() => {
                                let _ = tx
                                    .send(BackendEvent::ConfigOptionsUpdated {
                                        session_id,
                                        config_options: res.config_options,
                                    })
                                    .await;
                            }
                            Ok(_) => {}
                            Err(err) => {
                                warn!(error = %err, "Failed to update ACP config option");
                            }
                        }
                    });
                }
            }
            BackendCommand::SetSessionMode {
                session_id,
                mode_id,
            } => {
                if let Some(client) = active_client.clone() {
                    tokio::spawn(async move {
                        if let Err(err) = client.session_set_mode(&session_id, mode_id).await {
                            warn!(error = %err, "Failed to update ACP session mode");
                        }
                    });
                }
            }
            BackendCommand::CancelSession { session_id } => {
                if let Some(client) = active_client.clone() {
                    tokio::spawn(async move {
                        if let Err(err) = client.session_cancel(&session_id).await {
                            warn!(error = %err, "Failed to send session/cancel");
                        }
                    });
                }
            }
            BackendCommand::CloseSession { session_id } => {
                if let Some(client) = active_client.clone() {
                    tokio::spawn(async move {
                        let _ = client.session_close(&session_id).await;
                    });
                }
            }
            BackendCommand::Authenticate { method_id } => {
                let Some(client) = active_client.clone() else {
                    let _ = event_tx
                        .send(BackendEvent::Authenticated {
                            method_id,
                            error: Some("ACP-агент не подключён".into()),
                        })
                        .await;
                    continue;
                };
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let err = client
                        .authenticate(&method_id)
                        .await
                        .err()
                        .map(|e| e.to_string());
                    let _ = tx
                        .send(BackendEvent::Authenticated {
                            method_id,
                            error: err,
                        })
                        .await;
                });
            }
            BackendCommand::TogglePluginCli { name, enabled } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let action = if enabled { "enable" } else { "disable" };
                    let res = tokio::time::timeout(
                        Duration::from_secs(10),
                        tokio::process::Command::new("agy")
                            .args(["plugin", action, &name])
                            .output(),
                    )
                    .await;
                    let (message, is_error) = match res {
                        Ok(Ok(out)) if out.status.success() => (
                            format!(
                                "Плагин «{name}» {} (переподключите ACP для применения)",
                                if enabled { "включён" } else { "отключён" }
                            ),
                            false,
                        ),
                        Ok(Ok(out)) => {
                            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                            let detail = if err.is_empty() { stdout } else { err };
                            (format!("Ошибка agy plugin {action} {name}: {detail}"), true)
                        }
                        _ => (format!("Не удалось выполнить agy plugin {action} {name}"), true),
                    };
                    let _ = tx
                        .send(BackendEvent::CustomizationCliResult { message, is_error })
                        .await;
                });
            }
            BackendCommand::ToggleMcpCli { name, enabled } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let action = if enabled { "enable" } else { "disable" };
                    let _ = tokio::time::timeout(
                        Duration::from_secs(8),
                        tokio::process::Command::new("agy")
                            .args(["mcp", action, &name])
                            .output(),
                    )
                    .await;
                    let _ = tx
                        .send(BackendEvent::CustomizationCliResult {
                            message: format!(
                                "MCP «{name}» {} (применится в новой сессии / при переподключении)",
                                if enabled { "включён" } else { "отключён" }
                            ),
                            is_error: false,
                        })
                        .await;
                });
            }
            BackendCommand::Shutdown => {
                if let Some(client) = active_client.take() {
                    let _ = client.shutdown().await;
                }
                break;
            }
        }
    }

    debug!("Backend Tokio loop exited");
}

async fn run_git(cwd: &Path, args: &[&str], timeout_secs: u64) -> Option<std::process::Output> {
    tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .env("LC_ALL", "C")
            .args(args)
            .output(),
    )
    .await
    .ok()?
    .ok()
}

pub async fn resolve_git_info(cwd: &Path) -> Option<GitRepoInfo> {
    let top_out = run_git(cwd, &["rev-parse", "--show-toplevel"], 2).await?;
    if !top_out.status.success() {
        return None;
    }
    let repo_root_raw = String::from_utf8_lossy(&top_out.stdout).trim().to_string();
    if repo_root_raw.is_empty() {
        return None;
    }
    let repo_root = normalize_dir_path(Path::new(&repo_root_raw));

    // Resolve branch name robustly, supporting BOTH committed repos and brand-new unborn repos
    // (`git init` with zero commits where `rev-parse --abbrev-ref HEAD` fails).
    let mut is_unborn = false;
    let mut is_detached = false;
    let current_branch = if let Some(sym) =
        run_git(&repo_root, &["symbolic-ref", "--short", "HEAD"], 2)
            .await
            .filter(|o| o.status.success())
    {
        let name = String::from_utf8_lossy(&sym.stdout).trim().to_string();
        let has_head = run_git(&repo_root, &["rev-parse", "--verify", "HEAD"], 2)
            .await
            .is_some_and(|o| o.status.success());
        is_unborn = !has_head;
        if name.is_empty() {
            "HEAD".to_string()
        } else {
            name
        }
    } else if let Some(sha) = run_git(&repo_root, &["rev-parse", "--short", "HEAD"], 2)
        .await
        .filter(|o| o.status.success())
    {
        is_detached = true;
        String::from_utf8_lossy(&sha.stdout).trim().to_string()
    } else {
        return None;
    };

    let mut branches = run_git(
        &repo_root,
        &["branch", "--format=%(refname:short)"],
        2,
    )
    .await
    .filter(|o| o.status.success())
    .map(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();

    if !current_branch.is_empty() && !branches.iter().any(|b| b == &current_branch) {
        branches.insert(0, current_branch.clone());
    }

    let changes = run_git(&repo_root, &["status", "--porcelain=v1", "-u"], 3)
        .await
        .filter(|o| o.status.success())
        .map(|o| parse_git_porcelain_status(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();

    let worktrees = run_git(&repo_root, &["worktree", "list", "--porcelain"], 2)
        .await
        .filter(|o| o.status.success())
        .map(|o| parse_git_worktrees(&String::from_utf8_lossy(&o.stdout), &repo_root))
        .unwrap_or_default();

    let (ahead, behind) = if !is_unborn && !is_detached {
        run_git(
            &repo_root,
            &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
            2,
        )
        .await
        .filter(|o| o.status.success())
        .and_then(|o| {
            let txt = String::from_utf8_lossy(&o.stdout);
            let mut parts = txt.split_whitespace();
            let behind = parts.next()?.parse::<usize>().ok()?;
            let ahead = parts.next()?.parse::<usize>().ok()?;
            Some((ahead, behind))
        })
        .unwrap_or((0, 0))
    } else {
        (0, 0)
    };

    Some(GitRepoInfo {
        repo_root,
        current_branch,
        is_unborn,
        is_detached,
        branches,
        worktrees,
        changes,
        ahead,
        behind,
    })
}

pub fn parse_git_porcelain_status(raw: &str) -> Vec<GitFileChange> {
    let mut out = Vec::new();
    for line in raw.lines().take(250) {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let raw_path = line[3..].trim();
        if raw_path.is_empty() {
            continue;
        }
        // Handle renames (`old -> new`) and C-quoted paths
        let path_part = raw_path
            .rsplit(" -> ")
            .next()
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();

        let untracked = x == '?' && y == '?';
        let staged = !untracked && x != ' ';
        let status = if untracked {
            "??".to_string()
        } else {
            let mut s = String::new();
            if x != ' ' {
                s.push(x);
            }
            if y != ' ' && y != x {
                s.push(y);
            }
            if s.is_empty() { "M".to_string() } else { s }
        };

        out.push(GitFileChange {
            path: path_part,
            status,
            staged,
            untracked,
        });
    }
    out
}

pub fn parse_git_worktrees(raw: &str, current_root: &Path) -> Vec<GitWorktreeEntry> {
    let mut entries = Vec::new();
    let mut cur_path: Option<PathBuf> = None;
    let mut cur_branch: Option<String> = None;

    let flush = |entries: &mut Vec<GitWorktreeEntry>,
                 p: &mut Option<PathBuf>,
                 b: &mut Option<String>| {
        if let Some(path) = p.take() {
            let norm = normalize_dir_path(&path);
            let is_current = norm == current_root;
            entries.push(GitWorktreeEntry {
                path: norm,
                branch: b.take(),
                is_current,
            });
        } else {
            b.take();
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut entries, &mut cur_path, &mut cur_branch);
        } else if let Some(rest) = trimmed.strip_prefix("worktree ") {
            flush(&mut entries, &mut cur_path, &mut cur_branch);
            cur_path = Some(PathBuf::from(rest.trim()));
        } else if let Some(rest) = trimmed.strip_prefix("branch ") {
            let short = rest
                .trim()
                .strip_prefix("refs/heads/")
                .unwrap_or(rest.trim());
            cur_branch = Some(short.to_string());
        } else if trimmed == "detached" && cur_branch.is_none() {
            cur_branch = Some("detached".to_string());
        }
    }
    flush(&mut entries, &mut cur_path, &mut cur_branch);
    entries
}

async fn checkout_git_branch_async(cwd: &Path, branch: &str) -> Result<(), String> {
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["checkout", branch])
            .output(),
    )
    .await
    .map_err(|_| "Таймаут git checkout".to_string())?
    .map_err(|e| format!("Не удалось запустить git: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git checkout {branch} завершился с ошибкой")
        } else {
            stderr
        })
    }
}

async fn create_git_branch_async(cwd: &Path, branch: &str) -> Result<(), String> {
    let clean = branch.trim();
    if clean.is_empty() {
        return Err("Имя ветки не может быть пустым".into());
    }
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["checkout", "-b", clean])
            .output(),
    )
    .await
    .map_err(|_| "Таймаут git checkout -b".to_string())?
    .map_err(|e| format!("Не удалось запустить git: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("Не удалось создать ветку {clean}")
        } else {
            stderr
        })
    }
}

async fn create_git_worktree_async(cwd: &Path, branch: &str) -> Result<PathBuf, String> {
    let clean = branch.trim();
    if clean.is_empty() {
        return Err("Имя ветки для worktree не может быть пустым".into());
    }
    let Some(info) = resolve_git_info(cwd).await else {
        return Err("Папка не является Git-репозиторием".into());
    };
    if info.is_unborn {
        return Err("Для создания Git worktree нужен хотя бы один коммит".into());
    }
    let safe_suffix: String = clean
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let base_name = info
        .repo_root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let parent = info
        .repo_root
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"));
    let target_dir = parent.join(format!("{base_name}-{safe_suffix}"));

    let branch_exists = info.branches.iter().any(|b| b == clean);
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C").arg(&info.repo_root).args(["worktree", "add"]);
    if !branch_exists {
        cmd.arg("-b").arg(clean).arg(&target_dir);
    } else {
        cmd.arg(&target_dir).arg(clean);
    }

    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "Таймаут git worktree add".to_string())?
        .map_err(|e| format!("Не удалось запустить git: {e}"))?;

    if out.status.success() {
        Ok(normalize_dir_path(&target_dir))
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "git worktree add завершился с ошибкой".into()
        } else {
            stderr
        })
    }
}

async fn load_git_diff_async(
    cwd: &Path,
    rel_path: &str,
    untracked: bool,
) -> Result<Option<String>, String> {
    if untracked {
        return Ok(None);
    }
    // Try diff against HEAD first; fall back to `--cached` / plain diff for unborn repos.
    if let Some(out) = run_git(cwd, &["diff", "HEAD", "--", rel_path], 4).await {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout).into_owned();
            if !txt.trim().is_empty() {
                return Ok(Some(txt));
            }
        }
    }
    if let Some(out) = run_git(cwd, &["diff", "--cached", "--", rel_path], 4).await {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout).into_owned();
            if !txt.trim().is_empty() {
                return Ok(Some(txt));
            }
        }
    }
    if let Some(out) = run_git(cwd, &["diff", "--", rel_path], 4).await {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout).into_owned();
            if !txt.trim().is_empty() {
                return Ok(Some(txt));
            }
        }
    }
    Ok(None)
}

async fn scan_workspace_files_async(cwd: &Path) -> Vec<String> {
    if let Some(out) = run_git(
        cwd,
        &["ls-files", "--cached", "--others", "--exclude-standard"],
        3,
    )
    .await
    .filter(|o| o.status.success())
    {
        let files: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(2500)
            .map(str::to_string)
            .collect();
        if !files.is_empty() {
            return files;
        }
    }

    // Fallback recursive directory scan for non-Git folders
    let root = cwd.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut results = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if results.len() >= 1500 {
                break;
            }
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if matches!(
                    name_str.as_ref(),
                    ".git" | "target" | "node_modules" | ".venv" | "__pycache__" | ".next" | "dist"
                ) {
                    continue;
                }
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file() {
                    if let Ok(rel) = p.strip_prefix(&root) {
                        results.push(rel.to_string_lossy().into_owned());
                    }
                }
            }
        }
        results.sort();
        results
    })
    .await
    .unwrap_or_default()
}

async fn run_local_shell_async(cwd: &Path, command: &str) -> (String, bool) {
    let res = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .current_dir(cwd)
            .output(),
    )
    .await;

    match res {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut combined = String::new();
            if !stdout.trim().is_empty() {
                combined.push_str(stdout.trim_end());
            }
            if !stderr.trim().is_empty() {
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(stderr.trim_end());
            }
            if combined.is_empty() {
                combined = if out.status.success() {
                    "(выполнено без вывода)".to_string()
                } else {
                    format!("Команда завершилась с кодом {:?}", out.status.code())
                };
            }
            (combined, !out.status.success())
        }
        Ok(Err(err)) => (format!("Не удалось запустить команду: {err}"), true),
        Err(_) => ("Таймаут выполнения команды (30 сек)".to_string(), true),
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

async fn run_prompt_turn(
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

async fn connect_agent(
    cfg: &LaunchConfig,
    event_tx: async_channel::Sender<BackendEvent>,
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
                        "Укажите команду запуска для пользовательского ACP-профиля в Настройках".to_string()
                    })?;
                let mut parts = raw.split_whitespace();
                let prog = parts.next().ok_or_else(|| "Пустая команда ACP".to_string())?;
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
                AcpEvent::ProcessExited {
                    status,
                    stderr_tail,
                } => {
                    reported_exit = true;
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
                AcpEvent::TransportClosed => {
                    if !reported_exit {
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
    use std::path::PathBuf;

    use super::{parse_git_porcelain_status, parse_git_worktrees, resolve_git_info};

    #[test]
    fn parses_git_porcelain_changes() {
        let raw = " M crates/agy-adwaita/src/main.rs\nA  README.md\nR  old.rs -> new.rs\n?? docs/new.md\n";
        let changes = parse_git_porcelain_status(raw);
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0].path, "crates/agy-adwaita/src/main.rs");
        assert_eq!(changes[0].status, "M");
        assert!(!changes[0].staged);
        assert!(!changes[0].untracked);

        assert_eq!(changes[1].path, "README.md");
        assert!(changes[1].staged);

        assert_eq!(changes[2].path, "new.rs");
        assert_eq!(changes[2].status, "R");

        assert_eq!(changes[3].path, "docs/new.md");
        assert!(changes[3].untracked);
        assert_eq!(changes[3].status, "??");
    }

    #[test]
    fn parses_git_worktree_list() {
        let raw = "worktree /tmp/repo\nHEAD abcdef\nbranch refs/heads/main\n\nworktree /tmp/repo-feat\nHEAD 123456\nbranch refs/heads/feat\n";
        let list = parse_git_worktrees(raw, &PathBuf::from("/tmp/repo"));
        assert_eq!(list.len(), 2);
        assert!(list[0].is_current);
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert!(!list[1].is_current);
        assert_eq!(list[1].branch.as_deref(), Some("feat"));
    }

    #[tokio::test]
    async fn resolves_unborn_git_repository_with_zero_commits() {
        let dir = std::env::temp_dir().join(format!(
            "agy-adwaita-git-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let status = std::process::Command::new("git")
            .arg("init")
            .arg("-b")
            .arg("main")
            .arg(&dir)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::write(dir.join("hello.txt"), "hello\n").unwrap();

        let info = resolve_git_info(&dir).await.expect("must detect unborn git repo");
        assert_eq!(info.current_branch, "main");
        assert!(info.is_unborn);
        assert_eq!(info.changes.len(), 1);
        assert_eq!(info.changes[0].path, "hello.txt");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
