use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use agy_acp::{
    AccountInfo, AcpClient, QuotaSnapshot, SessionForkParams, SessionListParams,
    SessionLoadParams, SessionNewParams, SessionResumeParams, fetch_agy_quota,
};
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::i18n;

use super::agent_client::{LoadTracker, connect_agent, run_prompt_turn};
use super::git::{
    apply_git_hunk_async, checkout_git_branch_async, commit_git_async, create_git_branch_async,
    create_git_worktree_async, create_pull_request_async, git_stash_async, git_sync_async,
    load_branch_diff_async, load_git_commit_diff_async, load_git_diff_async, load_git_log_async,
    load_git_stashes_async, resolve_git_info, run_git,
};
use super::shell::run_local_shell_async;
use super::updater::{check_for_updates_async, download_and_install_update_async};
use super::workspace_fs::scan_workspace_files_async;
use super::{BackendCommand, BackendEvent, PersistCoordinator};

#[derive(Default)]
struct CwdCoalesceState {
    in_flight: HashSet<PathBuf>,
    dirty: HashSet<PathBuf>,
}

/// Ensures at most one background task per `cwd` is in-flight at a time for passive
/// refreshes (`DetectGitInfo`, `ScanWorkspaceFiles`), coalescing concurrent bursts into
/// at most one trailing rerun.
#[derive(Clone, Default)]
struct CwdTaskCoalescer {
    state: Arc<StdMutex<CwdCoalesceState>>,
}

impl CwdTaskCoalescer {
    fn try_acquire(&self, cwd: &Path) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return true;
        };
        if st.in_flight.contains(cwd) {
            st.dirty.insert(cwd.to_path_buf());
            return false;
        }
        st.dirty.remove(cwd);
        st.in_flight.insert(cwd.to_path_buf());
        true
    }

    fn finish_and_check_dirty(&self, cwd: &Path) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        if st.dirty.remove(cwd) {
            // Keep `in_flight` held for the trailing rerun.
            return true;
        }
        st.in_flight.remove(cwd);
        false
    }
}

pub(super) async fn backend_loop(
    mut cmd_rx: mpsc::UnboundedReceiver<BackendCommand>,
    event_tx: async_channel::Sender<BackendEvent>,
    persist: PersistCoordinator,
) {
    let mut active_client: Option<AcpClient> = None;
    let active_gen = Arc::new(AtomicU64::new(0));
    let mut load_tracker = LoadTracker::default();
    let git_coalescer = CwdTaskCoalescer::default();
    let files_coalescer = CwdTaskCoalescer::default();
    let persist_shutdown = Arc::new(AtomicU64::new(0));
    let persist_worker = tokio::spawn(persist.clone().run_worker(Arc::clone(&persist_shutdown)));

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            BackendCommand::Connect(cfg) => {
                let next_gen = active_gen.fetch_add(1, Ordering::AcqRel) + 1;
                load_tracker.cancel_all();
                load_tracker = LoadTracker::default();
                if let Some(old) = active_client.take() {
                    let _ = old.shutdown().await;
                }
                let _ = event_tx.send(BackendEvent::Connecting).await;

                match connect_agent(
                    &cfg,
                    event_tx.clone(),
                    next_gen,
                    Arc::clone(&active_gen),
                    load_tracker.clone(),
                )
                .await
                {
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
                if git_coalescer.try_acquire(&cwd) {
                    let tx = event_tx.clone();
                    let coalescer = git_coalescer.clone();
                    tokio::spawn(async move {
                        loop {
                            let info = resolve_git_info(&cwd).await;
                            let _ = tx
                                .send(BackendEvent::GitInfoDetected {
                                    cwd: cwd.clone(),
                                    info,
                                })
                                .await;
                            if !coalescer.finish_and_check_dirty(&cwd) {
                                break;
                            }
                        }
                    });
                }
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
                                i18n::tf("common.git.stage_ok", &[("path", &rel_path)])
                            } else {
                                i18n::tf("common.git.unstage_ok", &[("path", &rel_path)])
                            },
                            false,
                        ),
                        Some(out) => (
                            String::from_utf8_lossy(&out.stderr).trim().to_string(),
                            true,
                        ),
                        None => (i18n::t("common.git.err.exec").to_string(), true),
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
                            Ok(()) => (
                                i18n::tf("common.git.removed_untracked", &[("path", &rel_path)]),
                                false,
                            ),
                            Err(e) => (
                                i18n::tf(
                                    "common.git.err.remove_failed",
                                    &[("path", &rel_path), ("err", &e.to_string())],
                                ),
                                true,
                            ),
                        }
                    } else {
                        match run_git(&cwd, &["checkout", "--", &rel_path], 4).await {
                            Some(out) if out.status.success() => (
                                i18n::tf("common.git.reverted_file", &[("path", &rel_path)]),
                                false,
                            ),
                            Some(out) => (
                                String::from_utf8_lossy(&out.stderr).trim().to_string(),
                                true,
                            ),
                            None => (
                                i18n::tf(
                                    "common.git.err.cmd_failed",
                                    &[("cmd", "git checkout --")],
                                ),
                                true,
                            ),
                        }
                    };
                    let _ = tx
                        .send(BackendEvent::GitFileActionFinished { message, is_error })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::ApplyGitHunk {
                cwd,
                rel_path,
                patch,
                action,
            } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let res = apply_git_hunk_async(&cwd, &rel_path, &patch, action).await;
                    let (message, is_error) = match res {
                        Ok(msg) => (msg, false),
                        Err(err) => (err, true),
                    };
                    let _ = tx
                        .send(BackendEvent::GitFileActionFinished { message, is_error })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx
                        .send(BackendEvent::GitInfoDetected {
                            cwd: cwd.clone(),
                            info,
                        })
                        .await;
                    if !is_error {
                        let full_path = cwd.join(&rel_path);
                        match load_git_diff_async(&cwd, &rel_path, false).await {
                            Ok(diff_opt) => {
                                let _ = tx
                                    .send(BackendEvent::GitDiffLoaded {
                                        rel_path,
                                        full_path,
                                        diff_text: Some(diff_opt.unwrap_or_default()),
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
                    }
                });
            }
            BackendCommand::CommitGit {
                cwd,
                message,
                amend,
            } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let res = commit_git_async(&cwd, &message, amend).await;
                    let (msg, is_error) = match res {
                        Ok(ok) => (ok, false),
                        Err(err) => (err, true),
                    };
                    let _ = tx
                        .send(BackendEvent::GitFileActionFinished {
                            message: msg,
                            is_error,
                        })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx
                        .send(BackendEvent::GitInfoDetected {
                            cwd: cwd.clone(),
                            info,
                        })
                        .await;
                    if !is_error {
                        match load_git_log_async(&cwd, 50).await {
                            Ok(commits) => {
                                let _ = tx
                                    .send(BackendEvent::GitLogLoaded {
                                        cwd,
                                        commits,
                                        error: None,
                                    })
                                    .await;
                            }
                            Err(err) => {
                                let _ = tx
                                    .send(BackendEvent::GitLogLoaded {
                                        cwd,
                                        commits: Vec::new(),
                                        error: Some(err),
                                    })
                                    .await;
                            }
                        }
                    }
                });
            }
            BackendCommand::GitSync { cwd, action } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let (message, is_error) = match git_sync_async(&cwd, action).await {
                        Ok(ok) => (ok, false),
                        Err(err) => (err, true),
                    };
                    let _ = tx
                        .send(BackendEvent::GitFileActionFinished { message, is_error })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx.send(BackendEvent::GitInfoDetected { cwd, info }).await;
                });
            }
            BackendCommand::GitStash { cwd, action } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let (message, is_error) = match git_stash_async(&cwd, action).await {
                        Ok(ok) => (ok, false),
                        Err(err) => (err, true),
                    };
                    let _ = tx
                        .send(BackendEvent::GitFileActionFinished { message, is_error })
                        .await;
                    let info = resolve_git_info(&cwd).await;
                    let _ = tx
                        .send(BackendEvent::GitInfoDetected {
                            cwd: cwd.clone(),
                            info,
                        })
                        .await;
                    let stashes = load_git_stashes_async(&cwd).await;
                    let _ = tx
                        .send(BackendEvent::GitStashesLoaded { cwd, stashes })
                        .await;
                });
            }
            BackendCommand::LoadGitLog { cwd, limit } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    match load_git_log_async(&cwd, limit).await {
                        Ok(commits) => {
                            let _ = tx
                                .send(BackendEvent::GitLogLoaded {
                                    cwd,
                                    commits,
                                    error: None,
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::GitLogLoaded {
                                    cwd,
                                    commits: Vec::new(),
                                    error: Some(err),
                                })
                                .await;
                        }
                    }
                });
            }
            BackendCommand::LoadGitCommitDiff { cwd, hash, subject } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let _ = subject;
                    let short: String = hash.chars().take(7).collect();
                    let rel_path = format!("commit:{short}");
                    let full_path = cwd.clone();
                    match load_git_commit_diff_async(&cwd, &hash).await {
                        Ok(diff_text) => {
                            let _ = tx
                                .send(BackendEvent::GitDiffLoaded {
                                    rel_path,
                                    full_path,
                                    diff_text: Some(diff_text),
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
            BackendCommand::LoadBranchDiff {
                cwd,
                base_branch,
                for_agent_review,
            } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    match load_branch_diff_async(&cwd, &base_branch).await {
                        Ok((current_branch, diff_text)) => {
                            let _ = tx
                                .send(BackendEvent::GitBranchDiffLoaded {
                                    base_branch,
                                    current_branch,
                                    diff_text,
                                    for_agent_review,
                                    error: None,
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::GitBranchDiffLoaded {
                                    base_branch,
                                    current_branch: "HEAD".to_string(),
                                    diff_text: None,
                                    for_agent_review,
                                    error: Some(err),
                                })
                                .await;
                        }
                    }
                });
            }
            BackendCommand::CreatePullRequest { cwd, base_branch } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let (url, message, is_error) =
                        create_pull_request_async(&cwd, &base_branch).await;
                    let _ = tx
                        .send(BackendEvent::GitPullRequestCreated {
                            url,
                            message,
                            is_error,
                        })
                        .await;
                });
            }
            BackendCommand::LoadGitStashes { cwd } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let stashes = load_git_stashes_async(&cwd).await;
                    let _ = tx
                        .send(BackendEvent::GitStashesLoaded { cwd, stashes })
                        .await;
                });
            }
            BackendCommand::ScanWorkspaceFiles { cwd } => {
                if files_coalescer.try_acquire(&cwd) {
                    let tx = event_tx.clone();
                    let coalescer = files_coalescer.clone();
                    tokio::spawn(async move {
                        loop {
                            let files = scan_workspace_files_async(&cwd).await;
                            let _ = tx
                                .send(BackendEvent::WorkspaceFilesScanned {
                                    cwd: cwd.clone(),
                                    files,
                                })
                                .await;
                            if !coalescer.finish_and_check_dirty(&cwd) {
                                break;
                            }
                        }
                    });
                }
            }
            BackendCommand::DiscoverCustomizations { cwd, generation } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let cwd_bg = cwd.clone();
                    let res = tokio::task::spawn_blocking(move || {
                        let inventory = crate::customizations::discover_customizations(Some(&cwd_bg));
                        let rule_files = ["AGENTS.md", "GEMINI.md", "CLAUDE.md"]
                            .into_iter()
                            .filter(|rel| cwd_bg.join(rel).is_file())
                            .map(str::to_string)
                            .collect::<Vec<_>>();
                        (inventory, rule_files)
                    })
                    .await;
                    match res {
                        Ok((inventory, rule_files)) => {
                            let _ = tx
                                .send(BackendEvent::CustomizationsDiscovered {
                                    cwd,
                                    generation,
                                    inventory,
                                    rule_files,
                                })
                                .await;
                        }
                        Err(err) => {
                            warn!(error = %err, "Background customization discovery task failed");
                        }
                    }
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
                            i18n::t("common.acp.err.not_connected").to_string(),
                        ))
                        .await;
                    continue;
                };
                let conn_gen = active_gen.load(Ordering::Acquire);
                let active_gen_ref = Arc::clone(&active_gen);
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let params = SessionForkParams {
                        session_id,
                        cwd: cwd.to_string_lossy().into_owned(),
                        mcp_servers: Vec::new(),
                    };
                    let res = client.session_fork(params).await;
                    if active_gen_ref.load(Ordering::Acquire) != conn_gen {
                        return;
                    }
                    match res {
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
                                .send(BackendEvent::SessionError(i18n::tf(
                                    "common.acp.err.fork_failed",
                                    &[("err", &err.to_string())],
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
                let conn_gen = active_gen.load(Ordering::Acquire);
                let active_gen_ref = Arc::clone(&active_gen);
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let params = SessionNewParams::new(cwd.to_string_lossy());
                    match client.session_new(params).await {
                        Ok(mut res) => {
                            if active_gen_ref.load(Ordering::Acquire) != conn_gen {
                                let _ = client.session_close(&res.session_id).await;
                                return;
                            }
                            let session_id = res.session_id.clone();
                            for (cfg_id, val) in pending_config {
                                if let Ok(updated) = client
                                    .session_set_config_option(&session_id, cfg_id, val)
                                    .await
                                    && !updated.config_options.is_empty()
                                {
                                    res.config_options = updated.config_options;
                                }
                            }
                            if let Some(mode_id) = pending_mode
                                && client.session_set_mode(&session_id, &mode_id).await.is_ok()
                                && let Some(m) = res.modes.as_mut()
                            {
                                m.current_mode_id = mode_id;
                            }
                            if active_gen_ref.load(Ordering::Acquire) != conn_gen {
                                let _ = client.session_close(&session_id).await;
                                return;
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
                            i18n::t("common.acp.err.not_connected_reconnect").to_string(),
                        ))
                        .await;
                    continue;
                };
                let conn_gen = active_gen.load(Ordering::Acquire);
                let active_gen_ref = Arc::clone(&active_gen);
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let params = SessionNewParams::new(cwd.to_string_lossy());
                    match client.session_new(params).await {
                        Ok(mut res) => {
                            if active_gen_ref.load(Ordering::Acquire) != conn_gen {
                                let _ = client.session_close(&res.session_id).await;
                                return;
                            }
                            let session_id = res.session_id.clone();

                            // Apply any model/thinking/mode overrides the user selected before sending
                            for (cfg_id, val) in pending_config {
                                if let Ok(updated) = client
                                    .session_set_config_option(&session_id, cfg_id, val)
                                    .await
                                    && !updated.config_options.is_empty()
                                {
                                    res.config_options = updated.config_options;
                                }
                            }
                            if let Some(mode_id) = pending_mode
                                && client.session_set_mode(&session_id, &mode_id).await.is_ok()
                                && let Some(m) = res.modes.as_mut()
                            {
                                m.current_mode_id = mode_id;
                            }

                            if active_gen_ref.load(Ordering::Acquire) != conn_gen {
                                let _ = client.session_close(&session_id).await;
                                return;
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
                                run_prompt_turn(
                                    client,
                                    session_id,
                                    text,
                                    initial_attachments,
                                    tx,
                                    conn_gen,
                                    active_gen_ref,
                                )
                                .await;
                            }
                        }
                        Err(err) => {
                            if active_gen_ref.load(Ordering::Acquire) == conn_gen {
                                let _ = tx
                                    .send(BackendEvent::SessionError(i18n::tf(
                                        "common.acp.err.create_session_failed",
                                        &[("err", &err.to_string())],
                                    )))
                                    .await;
                            }
                        }
                    }
                });
            }
            BackendCommand::ListSessions { cwd } => {
                let Some(client) = active_client.clone() else {
                    continue;
                };
                let conn_gen = active_gen.load(Ordering::Acquire);
                let active_gen_ref = Arc::clone(&active_gen);
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let cwd_str = cwd.map(|p| p.to_string_lossy().into_owned());
                    let mut all = Vec::new();
                    let mut cursor: Option<String> = None;
                    for _page in 0..5 {
                        if active_gen_ref.load(Ordering::Acquire) != conn_gen {
                            return;
                        }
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
                    if active_gen_ref.load(Ordering::Acquire) == conn_gen {
                        let _ = tx.send(BackendEvent::SessionsListed { sessions: all }).await;
                    }
                });
            }
            BackendCommand::CancelSessionLoad {
                session_id,
                load_gen,
            } => {
                load_tracker.cancel_load(&session_id, load_gen);
            }
            BackendCommand::LoadSession {
                session_id,
                cwd,
                load_gen,
            } => {
                let Some(client) = active_client.clone() else {
                    let _ = event_tx
                        .send(BackendEvent::SessionLoadError {
                            session_id,
                            load_gen,
                            message: i18n::t("common.acp.err.not_connected").to_string(),
                        })
                        .await;
                    continue;
                };
                let conn_gen = active_gen.load(Ordering::Acquire);
                let active_gen_ref = Arc::clone(&active_gen);
                load_tracker.register_load(&session_id, load_gen);
                let tracker = load_tracker.clone();
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let lock = tracker.session_lock(&session_id);
                    let _session_guard = lock.lock().await;

                    if active_gen_ref.load(Ordering::Acquire) != conn_gen
                        || !tracker.try_begin_in_flight(&session_id, load_gen)
                    {
                        let _ = tracker.finish_load(&session_id, load_gen);
                        drop(_session_guard);
                        tracker.prune_idle_lock(&session_id, &lock);
                        return;
                    }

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
                            i18n::t("common.acp.err.history_unsupported").to_string(),
                        ))
                    };

                    // Deterministically drain all replayed `session/update` notifications through
                    // the ACP event router and forwarder before releasing suppression or emitting `SessionLoaded`.
                    client.flush_events().await;

                    let still_current = tracker.finish_load(&session_id, load_gen);
                    if !still_current || active_gen_ref.load(Ordering::Acquire) != conn_gen {
                        if res.is_ok()
                            && active_gen_ref.load(Ordering::Acquire) == conn_gen
                            && !tracker.is_current(&session_id, load_gen)
                        {
                            let _ = client.session_close(&session_id).await;
                        }
                        drop(_session_guard);
                        tracker.prune_idle_lock(&session_id, &lock);
                        return;
                    }

                    match res {
                        Ok(loaded) => {
                            let account_hint = loaded
                                .meta
                                .as_ref()
                                .map(AccountInfo::from_json_meta)
                                .unwrap_or_default();
                            let _ = tx
                                .send(BackendEvent::SessionLoaded {
                                    session_id: session_id.clone(),
                                    load_gen,
                                    modes: loaded.modes,
                                    config_options: loaded.config_options,
                                    account_hint,
                                })
                                .await;
                        }
                        Err(err) => {
                            let _ = tx
                                .send(BackendEvent::SessionLoadError {
                                    session_id: session_id.clone(),
                                    load_gen,
                                    message: i18n::tf(
                                        "common.acp.err.load_chat_failed",
                                        &[("err", &err.to_string())],
                                    ),
                                })
                                .await;
                        }
                    }

                    drop(_session_guard);
                    tracker.prune_idle_lock(&session_id, &lock);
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
                            message: i18n::t("common.acp.err.not_connected").to_string(),
                            auth_required: false,
                        })
                        .await;
                    continue;
                };
                let conn_gen = active_gen.load(Ordering::Acquire);
                let active_gen_ref = Arc::clone(&active_gen);
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    run_prompt_turn(
                        client,
                        session_id,
                        text,
                        attachments,
                        tx,
                        conn_gen,
                        active_gen_ref,
                    )
                    .await;
                });
            }
            BackendCommand::SetConfigOption {
                session_id,
                config_id,
                value,
            } => {
                if let Some(client) = active_client.clone() {
                    let conn_gen = active_gen.load(Ordering::Acquire);
                    let active_gen_ref = Arc::clone(&active_gen);
                    let tx = event_tx.clone();
                    tokio::spawn(async move {
                        match client
                            .session_set_config_option(&session_id, config_id, value)
                            .await
                        {
                            Ok(res) if !res.config_options.is_empty() => {
                                if active_gen_ref.load(Ordering::Acquire) == conn_gen {
                                    let _ = tx
                                        .send(BackendEvent::ConfigOptionsUpdated {
                                            session_id,
                                            config_options: res.config_options,
                                        })
                                        .await;
                                }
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
                            error: Some(i18n::t("common.acp.err.not_connected").to_string()),
                        })
                        .await;
                    continue;
                };
                let conn_gen = active_gen.load(Ordering::Acquire);
                let active_gen_ref = Arc::clone(&active_gen);
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let err = client
                        .authenticate(&method_id)
                        .await
                        .err()
                        .map(|e| e.to_string());
                    if active_gen_ref.load(Ordering::Acquire) == conn_gen {
                        let _ = tx
                            .send(BackendEvent::Authenticated {
                                method_id,
                                error: err,
                            })
                            .await;
                    }
                });
            }
            BackendCommand::TogglePluginCli { name, enabled } => {
                spawn_toggle_customization_cli(
                    event_tx.clone(),
                    CustomizationCliTarget::Plugin,
                    name,
                    enabled,
                    10,
                );
            }
            BackendCommand::ToggleMcpCli { name, enabled } => {
                spawn_toggle_customization_cli(
                    event_tx.clone(),
                    CustomizationCliTarget::Mcp,
                    name,
                    enabled,
                    8,
                );
            }
            BackendCommand::CheckForUpdates { proxy, manual } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let result = check_for_updates_async(&proxy).await;
                    let _ = tx
                        .send(BackendEvent::UpdateCheckFinished { manual, result })
                        .await;
                });
            }
            BackendCommand::InstallUpdate { info, proxy } => {
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let version = info.version.clone();
                    let result = download_and_install_update_async(&info, &proxy).await;
                    let _ = tx
                        .send(BackendEvent::UpdateInstallFinished { version, result })
                        .await;
                });
            }
            BackendCommand::Shutdown => {
                active_gen.fetch_add(1, Ordering::AcqRel);
                load_tracker.cancel_all();
                persist_shutdown.store(1, Ordering::Release);
                persist.signal_shutdown();
                if let Some(client) = active_client.take() {
                    let _ = client.shutdown().await;
                }
                let _ = persist_worker.await;
                break;
            }
        }
    }

    debug!("Backend Tokio loop exited");
}

#[derive(Clone, Copy)]
enum CustomizationCliTarget {
    Plugin,
    Mcp,
}

impl CustomizationCliTarget {
    fn subcmd(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::Mcp => "mcp",
        }
    }

    fn success_message(self, name: &str, enabled: bool) -> String {
        let key = match (self, enabled) {
            (Self::Plugin, true) => "common.acp.plugin_enabled",
            (Self::Plugin, false) => "common.acp.plugin_disabled",
            (Self::Mcp, true) => "common.acp.mcp_enabled",
            (Self::Mcp, false) => "common.acp.mcp_disabled",
        };
        i18n::tf(key, &[("name", name)])
    }
}

fn spawn_toggle_customization_cli(
    tx: async_channel::Sender<BackendEvent>,
    target: CustomizationCliTarget,
    name: String,
    enabled: bool,
    timeout_secs: u64,
) {
    tokio::spawn(async move {
        let subcmd = target.subcmd();
        let action = if enabled { "enable" } else { "disable" };
        let cmd = format!("agy {subcmd} {action} {name}");
        let res = tokio::time::timeout(
            Duration::from_secs(timeout_secs),
            tokio::process::Command::new("agy")
                .args([subcmd, action, &name])
                .output(),
        )
        .await;
        let (message, is_error) = match res {
            Ok(Ok(out)) if out.status.success() => (target.success_message(&name, enabled), false),
            Ok(Ok(out)) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let detail = match (err.is_empty(), stdout.is_empty()) {
                    (false, _) => err,
                    (true, false) => stdout,
                    (true, true) => match out.status.code() {
                        Some(code) => {
                            i18n::tf("common.acp.err.exit_code", &[("code", &code.to_string())])
                        }
                        None => i18n::t("common.acp.err.terminated_by_signal").to_string(),
                    },
                };
                (
                    i18n::tf(
                        "common.acp.err.cli_failed",
                        &[("cmd", &cmd), ("detail", &detail)],
                    ),
                    true,
                )
            }
            Ok(Err(err)) => (
                i18n::tf(
                    "common.acp.err.cli_spawn",
                    &[("cmd", &cmd), ("err", &err.to_string())],
                ),
                true,
            ),
            Err(_) => (i18n::tf("common.acp.err.cli_timeout", &[("cmd", &cmd)]), true),
        };
        let _ = tx
            .send(BackendEvent::CustomizationCliResult { message, is_error })
            .await;
    });
}
