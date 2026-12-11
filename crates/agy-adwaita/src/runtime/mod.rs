mod acp_bridge;
mod agent_client;
mod git;
mod shell;
mod workspace_fs;

use std::path::PathBuf;

use agy_acp::{
    AccountInfo, AgentCapabilities, AuthMethod, PermissionRequest, ProxyConfig, QuotaSnapshot,
    ResolvedProxy, SessionConfigOption, SessionModesState, SessionSummary,
    SessionUpdateNotification, StopReason, TokenUsage,
};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::customizations::CustomizationsInventory;
use crate::state::{
    ComposerAttachment, GitCommitEntry, GitHunkAction, GitRepoInfo, GitStashAction, GitStashEntry,
    GitSyncAction, LaunchConfig,
};

#[allow(unused_imports)]
pub use git::{parse_git_porcelain_status, parse_git_worktrees, resolve_git_info};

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
    ApplyGitHunk {
        cwd: PathBuf,
        rel_path: String,
        patch: String,
        action: GitHunkAction,
    },
    CommitGit {
        cwd: PathBuf,
        message: String,
        amend: bool,
    },
    GitSync {
        cwd: PathBuf,
        action: GitSyncAction,
    },
    GitStash {
        cwd: PathBuf,
        action: GitStashAction,
    },
    LoadGitLog {
        cwd: PathBuf,
        limit: usize,
    },
    LoadGitCommitDiff {
        cwd: PathBuf,
        hash: String,
        subject: String,
    },
    LoadBranchDiff {
        cwd: PathBuf,
        base_branch: String,
        for_agent_review: bool,
    },
    CreatePullRequest {
        cwd: PathBuf,
        base_branch: String,
    },
    LoadGitStashes {
        cwd: PathBuf,
    },
    ScanWorkspaceFiles {
        cwd: PathBuf,
    },
    DiscoverCustomizations {
        cwd: PathBuf,
        generation: u64,
    },
    RunShellCommand {
        session_id: Option<String>,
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
    GitLogLoaded {
        cwd: PathBuf,
        commits: Vec<GitCommitEntry>,
        error: Option<String>,
    },
    GitStashesLoaded {
        cwd: PathBuf,
        stashes: Vec<GitStashEntry>,
    },
    GitBranchDiffLoaded {
        base_branch: String,
        current_branch: String,
        diff_text: Option<String>,
        for_agent_review: bool,
        error: Option<String>,
    },
    GitPullRequestCreated {
        url: Option<String>,
        message: String,
        is_error: bool,
    },
    WorkspaceFilesScanned {
        cwd: PathBuf,
        files: Vec<String>,
    },
    CustomizationsDiscovered {
        cwd: PathBuf,
        generation: u64,
        inventory: CustomizationsInventory,
        rule_files: Vec<String>,
    },
    ShellCommandFinished {
        session_id: Option<String>,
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
        let event_tx_spawn_err = event_tx.clone();

        if let Err(err) = std::thread::Builder::new()
            .name("agy-tokio-runtime".to_string())
            .spawn(move || {
                match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .worker_threads(2)
                    .thread_name("agy-acp-worker")
                    .build()
                {
                    Ok(rt) => rt.block_on(acp_bridge::backend_loop(cmd_rx, event_tx)),
                    Err(err) => {
                        tracing::error!(error = %err, "Failed to build Tokio runtime");
                        let _ = event_tx.send_blocking(BackendEvent::ConnectionError(format!(
                            "Не удалось инициализировать фоновый runtime: {err}"
                        )));
                    }
                }
            })
        {
            tracing::error!(error = %err, "Failed to spawn Tokio runtime thread");
            let _ = event_tx_spawn_err.try_send(BackendEvent::ConnectionError(format!(
                "Не удалось запустить фоновый поток ACP: {err}"
            )));
        }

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

    pub fn apply_git_hunk(
        &self,
        cwd: PathBuf,
        rel_path: String,
        patch: String,
        action: GitHunkAction,
    ) {
        self.send(BackendCommand::ApplyGitHunk {
            cwd,
            rel_path,
            patch,
            action,
        });
    }

    pub fn commit_git(&self, cwd: PathBuf, message: String, amend: bool) {
        self.send(BackendCommand::CommitGit {
            cwd,
            message,
            amend,
        });
    }

    pub fn git_sync(&self, cwd: PathBuf, action: GitSyncAction) {
        self.send(BackendCommand::GitSync { cwd, action });
    }

    pub fn git_stash(&self, cwd: PathBuf, action: GitStashAction) {
        self.send(BackendCommand::GitStash { cwd, action });
    }

    pub fn load_git_log(&self, cwd: PathBuf, limit: usize) {
        self.send(BackendCommand::LoadGitLog { cwd, limit });
    }

    pub fn load_git_commit_diff(&self, cwd: PathBuf, hash: String, subject: String) {
        self.send(BackendCommand::LoadGitCommitDiff { cwd, hash, subject });
    }

    pub fn load_branch_diff(&self, cwd: PathBuf, base_branch: String, for_agent_review: bool) {
        self.send(BackendCommand::LoadBranchDiff {
            cwd,
            base_branch,
            for_agent_review,
        });
    }

    pub fn create_pull_request(&self, cwd: PathBuf, base_branch: String) {
        self.send(BackendCommand::CreatePullRequest { cwd, base_branch });
    }

    pub fn load_git_stashes(&self, cwd: PathBuf) {
        self.send(BackendCommand::LoadGitStashes { cwd });
    }

    pub fn scan_workspace_files(&self, cwd: PathBuf) {
        self.send(BackendCommand::ScanWorkspaceFiles { cwd });
    }

    pub fn discover_customizations(&self, cwd: PathBuf, generation: u64) {
        self.send(BackendCommand::DiscoverCustomizations { cwd, generation });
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
