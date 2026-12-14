use std::collections::VecDeque;
use std::time::{Duration, Instant};

use agy_acp::{SessionUpdate, SessionUpdateNotification};
use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;

use crate::i18n;
use crate::runtime::BackendEvent;
use crate::state::{
    AcpProfileKind, PreviewItem, PreviewObjectKind, SessionStatus, SessionSummaryItem,
    compact_path, decode_acp_cwd, folder_display_name, inbox_kind_for, normalize_dir_path,
};
use crate::ui::chat_view::ChatView;
use crate::ui::sidebar::ConnectionState;

use super::{DraftSession, MainWindow, QUOTA_POST_TURN_DEBOUNCE_SECS};

const MAX_EVENTS_PER_MAIN_TICK: usize = 512;
const MAX_MAIN_TICK_BUDGET_MS: u64 = 12;
const BUDGET_CHECK_STRIDE: usize = 8;

async fn yield_to_gtk_main_loop() {
    let (tx, rx) = async_channel::bounded::<()>(1);
    glib::idle_add_local_once(move || {
        let _ = tx.try_send(());
    });
    let _ = rx.recv().await;
}

fn should_accept_session_update(item: &SessionSummaryItem) -> bool {
    item.is_loaded || item.is_loading
}

fn drain_main_tick<F, E>(
    pending_first: Option<BackendEvent>,
    deferred_updates: &mut VecDeque<SessionUpdateNotification>,
    event_rx: &async_channel::Receiver<BackendEvent>,
    started: Instant,
    max_events: usize,
    budget: Duration,
    mut on_update: F,
    mut on_other: E,
) -> usize
where
    F: FnMut(SessionUpdateNotification),
    E: FnMut(BackendEvent),
{
    let mut processed = 0usize;
    let budget_exceeded = |processed: usize| {
        processed >= max_events
            || (processed > 0
                && processed % BUDGET_CHECK_STRIDE == 0
                && started.elapsed() >= budget)
    };

    if let Some(first) = pending_first {
        match first {
            BackendEvent::SessionUpdates(batch) => {
                let mut iter = batch.into_iter();
                while let Some(notif) = iter.next() {
                    on_update(notif);
                    processed += 1;
                    if budget_exceeded(processed) {
                        deferred_updates.extend(iter);
                        return processed;
                    }
                }
            }
            other => {
                on_other(other);
                processed += 1;
                if budget_exceeded(processed) {
                    return processed;
                }
            }
        }
    }

    while let Some(notif) = deferred_updates.pop_front() {
        on_update(notif);
        processed += 1;
        if budget_exceeded(processed) {
            return processed;
        }
    }

    while !budget_exceeded(processed) {
        let Ok(next) = event_rx.try_recv() else {
            break;
        };
        match next {
            BackendEvent::SessionUpdates(batch) => {
                let mut iter = batch.into_iter();
                while let Some(notif) = iter.next() {
                    on_update(notif);
                    processed += 1;
                    if budget_exceeded(processed) {
                        deferred_updates.extend(iter);
                        return processed;
                    }
                }
            }
            other => {
                on_other(other);
                processed += 1;
            }
        }
    }

    processed
}

impl MainWindow {
    pub(super) fn wire_events(&self, event_rx: async_channel::Receiver<BackendEvent>) {
        let w_weak = self.downgrade();
        glib::spawn_future_local(async move {
            let mut deferred_updates: VecDeque<SessionUpdateNotification> = VecDeque::new();

            loop {
                let pending_first = if deferred_updates.is_empty() {
                    let Ok(ev) = event_rx.recv().await else {
                        break;
                    };
                    Some(ev)
                } else {
                    None
                };

                let Some(w) = w_weak.upgrade() else {
                    break;
                };

                let started = Instant::now();
                drain_main_tick(
                    pending_first,
                    &mut deferred_updates,
                    &event_rx,
                    started,
                    MAX_EVENTS_PER_MAIN_TICK,
                    Duration::from_millis(MAX_MAIN_TICK_BUDGET_MS),
                    |notif| w.handle_session_update_notif(notif),
                    |other| w.handle_backend_event(other),
                );
                drop(w);

                // If more events are still queued, yield one GLib idle turn so GTK4 paints
                // smoothly and responds to user input/Wayland pings without freezing.
                if !deferred_updates.is_empty() || !event_rx.is_empty() {
                    yield_to_gtk_main_loop().await;
                }
            }
        });
    }

    fn handle_backend_event(&self, event: BackendEvent) {
        match event {
            BackendEvent::Connecting => {
                {
                    let mut st = self.state.borrow_mut();
                    st.connected = false;
                    st.creating_session = false;
                    st.preparing_draft = false;
                    st.draft_session = None;
                    st.connection_summary = i18n::t("shell.window.connecting").to_string();
                }
                self.composer.set_creating_session(false);
                self.composer.set_connected(false);
                self.banner.set_revealed(false);
                self.sidebar.set_connection_state(ConnectionState::Connecting, None);
                self.sync_stats_and_tray();
            }
            BackendEvent::Connected {
                agent_name,
                agent_version,
                capabilities,
                auth_methods,
                account_hint,
                resolved_proxy,
                is_mock,
            } => {
                let short_ver = if is_mock {
                    "Mock".to_string()
                } else if agent_version.is_empty() {
                    "ACP".to_string()
                } else {
                    format!("v{agent_version}")
                };

                let proxy_info = if is_mock {
                    i18n::t("shell.window.mock_server").to_string()
                } else if let Some(proxy) = &resolved_proxy {
                    i18n::tf("shell.acp.proxy_prefix", &[("url", &proxy.redacted_url())])
                } else {
                    i18n::t("shell.acp.no_proxy").to_string()
                };

                let summary = format!("{agent_name} {short_ver} · {proxy_info}");
                let tooltip = i18n::tf(
                    "shell.acp.capabilities_tooltip",
                    &[
                        ("summary", &summary),
                        ("image", &capabilities.supports_image().to_string()),
                        (
                            "context",
                            &capabilities.supports_embedded_context().to_string(),
                        ),
                        ("fork", &capabilities.supports_fork().to_string()),
                        ("list", &capabilities.supports_list().to_string()),
                    ],
                );
                let supports_list = capabilities.supports_list();

                let supports_image = capabilities.supports_image();
                self.cancel_reconnect_timer();
                let reload_active = {
                    let mut st = self.state.borrow_mut();
                    st.connected = true;
                    st.reconnect_attempts = 0;
                    st.auth_required = false;
                    st.auth_methods = auth_methods;
                    st.account.merge_from(&account_hint);
                    st.capabilities = capabilities;
                    st.connection_summary = summary;

                    let can_reload =
                        st.capabilities.supports_load_session() || st.capabilities.supports_resume();
                    if can_reload {
                        st.active_session_id.as_ref().and_then(|sid| {
                            st.sessions
                                .get(sid)
                                .filter(|item| !item.is_loaded && !item.is_loading)
                                .map(|_| sid.clone())
                        })
                    } else {
                        None
                    }
                };
                self.composer.set_supports_image(supports_image);
                self.composer.set_connected(true);
                self.banner
                    .set_button_label(Some(i18n::t("shell.banner.reconnect")));
                self.banner.set_revealed(false);
                self.sidebar.set_connection_state(
                    ConnectionState::Connected,
                    Some(&format!("{short_ver}\n{tooltip}")),
                );
                self.prepare_draft_session_if_needed();
                self.sync_stats_and_tray();

                if let Some(sid) = reload_active {
                    self.switch_to_session(&sid);
                }

                // Load saved session history from ACP so past chats under every project appear!
                if supports_list {
                    self.backend.list_sessions(None);
                }
            }
            BackendEvent::Authenticated { method_id, error } => {
                if let Some(err) = error {
                    self.show_toast(&i18n::tf(
                        "shell.toast.auth_error",
                        &[("method", &method_id), ("err", &err)],
                    ));
                } else {
                    {
                        let mut st = self.state.borrow_mut();
                        st.auth_required = false;
                        st.account.auth_method = Some(method_id.clone());
                    }
                    self.show_toast(&i18n::tf("shell.toast.auth_ok", &[("method", &method_id)]));
                    self.refresh_quota();
                    self.prepare_draft_session_if_needed();
                    self.sync_stats_and_tray();
                }
            }
            BackendEvent::CustomizationCliResult { message, is_error } => {
                if is_error {
                    self.show_toast(&format!("⚠ {message}"));
                } else {
                    self.show_toast(&message);
                }
            }
            BackendEvent::ConnectionError(msg) => {
                {
                    let mut st = self.state.borrow_mut();
                    st.connected = false;
                    st.creating_session = false;
                    st.preparing_draft = false;
                    st.draft_session = None;
                    st.connection_summary = i18n::tf("shell.window.err_prefix", &[("err", &msg)]);
                }
                self.composer.set_creating_session(false);
                self.composer.set_connected(false);
                let err_title = i18n::tf("shell.window.conn_err", &[("err", &msg)]);
                self.banner.set_title(&err_title);
                self.banner.set_revealed(true);
                self.sidebar
                    .set_connection_state(ConnectionState::Error, Some(&msg));
                self.sync_stats_and_tray();
                self.schedule_auto_reconnect(&err_title);
            }
            BackendEvent::GitInfoDetected { cwd, info } => {
                let norm = normalize_dir_path(&cwd);
                let is_current_cwd = {
                    let mut st = self.state.borrow_mut();
                    if let Some(repo) = &info {
                        st.git_info_by_cwd.insert(norm.clone(), repo.clone());
                    } else {
                        st.git_info_by_cwd.remove(&norm);
                    }
                    st.cwd == norm
                };
                self.sidebar.set_project_git_branch(
                    &norm,
                    info.as_ref().map(|r| r.current_branch.as_str()),
                    info.as_ref().map(|r| r.dirty_count()).unwrap_or(0),
                );
                if is_current_cwd {
                    self.composer.set_git_info(info.as_ref());
                    self.preview_pane.set_git_info(info.as_ref());
                    if info.is_some() {
                        self.preview_toggle_btn.set_visible(true);
                    }
                    self.sync_composer_context_lists();
                }
            }
            BackendEvent::GitCheckoutFinished { branch, error } => {
                if let Some(err) = error {
                    self.show_toast(&i18n::tf("shell.toast.branch_switch_err", &[("err", &err)]));
                } else {
                    self.show_toast(&i18n::tf("shell.toast.branch_switched", &[("branch", &branch)]));
                }
            }
            BackendEvent::GitWorktreeCreated {
                path,
                branch,
                error,
            } => {
                if let Some(err) = error {
                    self.show_toast(&i18n::tf("shell.toast.worktree_err", &[("err", &err)]));
                } else {
                    self.show_toast(&i18n::tf("shell.toast.worktree_created", &[("branch", &branch)]));
                    self.add_or_select_workspace(path, true);
                }
            }
            BackendEvent::GitDiffLoaded {
                rel_path,
                full_path,
                diff_text,
                error,
            } => {
                if let Some(err) = error {
                    self.show_toast(&i18n::tf("shell.toast.git_diff_err", &[("err", &err)]));
                } else if let Some(diff) = diff_text {
                    let is_commit = rel_path.starts_with("commit:");
                    let item = PreviewItem {
                        id: format!("gitdiff:{rel_path}"),
                        title: if is_commit {
                            rel_path.clone()
                        } else {
                            folder_display_name(std::path::Path::new(&rel_path))
                        },
                        subtitle: Some(if is_commit {
                            format!("git show · {rel_path}")
                        } else {
                            format!("git diff · {rel_path}")
                        }),
                        icon_name: if is_commit {
                            "agy-git-branch-symbolic"
                        } else {
                            "agy-edit-symbolic"
                        },
                        badge: Some(if is_commit { "commit" } else { "diff" }.to_string()),
                        kind: PreviewObjectKind::RawDiff {
                            path: full_path,
                            rel_path: (!is_commit).then_some(rel_path),
                            diff_text: diff,
                            allow_hunk_ops: !is_commit,
                        },
                    };
                    self.open_preview_item(item);
                } else if full_path.is_file() {
                    let ext = full_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase());
                    let item = PreviewItem {
                        id: format!("file:{}", full_path.display()),
                        title: folder_display_name(&full_path),
                        subtitle: Some(compact_path(&full_path)),
                        icon_name: "agy-file-text-symbolic",
                        badge: ext,
                        kind: PreviewObjectKind::File { path: full_path },
                    };
                    self.open_preview_item(item);
                } else {
                    self.show_toast(&i18n::tf(
                        "shell.toast.git_diff_unavailable",
                        &[("path", &rel_path)],
                    ));
                }
            }
            BackendEvent::GitFileActionFinished { message, is_error } => {
                if is_error {
                    self.show_toast(&format!("⚠ {message}"));
                } else {
                    self.show_toast(&message);
                }
            }
            BackendEvent::GitLogLoaded {
                cwd,
                commits,
                error,
            } => {
                if let Some(err) = error {
                    self.show_toast(&format!("⚠ git log: {err}"));
                } else if normalize_dir_path(&cwd) == self.state.borrow().cwd {
                    self.preview_pane.set_git_log(&commits);
                }
            }
            BackendEvent::GitStashesLoaded { cwd, stashes } => {
                if normalize_dir_path(&cwd) == self.state.borrow().cwd {
                    self.preview_pane.set_git_stashes(&stashes);
                }
            }
            BackendEvent::GitBranchDiffLoaded {
                base_branch,
                current_branch,
                diff_text,
                for_agent_review,
                error,
            } => {
                if let Some(err) = error {
                    self.show_toast(&i18n::tf("shell.toast.branch_diff_err", &[("err", &err)]));
                } else if let Some(diff) = diff_text {
                    if for_agent_review {
                        self.composer
                            .add_attachment(crate::state::ComposerAttachment::ShellOutput {
                                command: format!("git diff {base_branch}...{current_branch}"),
                                output: diff,
                            });
                        self.composer
                            .insert_prompt_text(i18n::t("shell.prompt.review_branch"), true);
                        self.show_toast(&i18n::tf(
                            "shell.toast.branch_diff_attached",
                            &[("current", &current_branch), ("base", &base_branch)],
                        ));
                    } else {
                        let cwd = self.state.borrow().cwd.clone();
                        let item = PreviewItem {
                            id: format!("branchdiff:{base_branch}...{current_branch}"),
                            title: format!("{current_branch} ↔ {base_branch}"),
                            subtitle: Some(format!("git diff {base_branch}...{current_branch}")),
                            icon_name: "agy-git-diff-symbolic",
                            badge: Some("branch".to_string()),
                            kind: PreviewObjectKind::RawDiff {
                                path: cwd,
                                rel_path: None,
                                diff_text: diff,
                                allow_hunk_ops: false,
                            },
                        };
                        self.open_preview_item(item);
                    }
                } else {
                    self.show_toast(&i18n::tf(
                        "shell.toast.branch_diff_empty",
                        &[("current", &current_branch), ("base", &base_branch)],
                    ));
                }
            }
            BackendEvent::GitPullRequestCreated {
                url,
                message,
                is_error,
            } => {
                if is_error {
                    self.show_toast(&format!("⚠ {message}"));
                } else if let Some(pr_url) = url {
                    self.show_toast(&i18n::tf("shell.toast.pr_created", &[("url", &pr_url)]));
                } else {
                    self.show_toast(&message);
                }
            }
            BackendEvent::WorkspaceFilesScanned { cwd, files } => {
                let norm = normalize_dir_path(&cwd);
                let is_curr = {
                    let mut st = self.state.borrow_mut();
                    st.workspace_files.insert(norm.clone(), files.clone());
                    st.cwd == norm
                };
                if is_curr {
                    self.preview_pane.set_workspace_files(&files);
                    self.sync_composer_context_lists();
                }
            }
            BackendEvent::CustomizationsDiscovered {
                cwd,
                generation,
                inventory,
                rule_files,
            } => {
                self.on_customizations_discovered(cwd, generation, inventory, rule_files);
            }
            BackendEvent::ShellCommandFinished {
                session_id,
                command,
                output,
                failed,
                ..
            } => {
                let view = {
                    let st = self.state.borrow();
                    session_id
                        .as_deref()
                        .and_then(|sid| st.chat_views.get(sid).cloned())
                        .or_else(|| {
                            st.active_session_id
                                .as_deref()
                                .and_then(|sid| st.chat_views.get(sid).cloned())
                        })
                };
                if let Some(chat_view) = view {
                    let comp = self.composer.clone();
                    let w_weak = self.downgrade();
                    chat_view.append_local_shell_output(&command, &output, failed, move |att| {
                        comp.add_attachment(att);
                        if let Some(w) = w_weak.upgrade() {
                            w.show_toast(i18n::t("shell.toast.shell_output_attached"));
                        }
                    });
                } else {
                    let item = PreviewItem {
                        id: format!("shell:{}:{}", command, output.len()),
                        title: format!("$ {}", crate::state::truncate_chars(&command, 42)),
                        subtitle: Some(i18n::tn(
                            "shell.preview.output_lines",
                            output.lines().count(),
                        )),
                        icon_name: "agy-terminal-symbolic",
                        badge: Some(if failed { "err".into() } else { "ok".into() }),
                        kind: PreviewObjectKind::CommandOutput {
                            command,
                            output,
                            failed,
                        },
                    };
                    self.open_preview_item(item);
                }
            }
            BackendEvent::DraftSessionReady {
                session_id,
                cwd,
                modes,
                config_options,
                account_hint,
            } => {
                let (stale_to_close, should_sync_controls) = {
                    let mut st = self.state.borrow_mut();
                    st.preparing_draft = false;
                    st.account.merge_from(&account_hint);
                    if st.cwd != cwd {
                        (Some(session_id), false)
                    } else {
                        let old_draft = st.draft_session.take().map(|d| d.session_id);
                        if modes.is_some() {
                            st.default_modes = modes.clone();
                        }
                        if !config_options.is_empty() {
                            st.default_config_options = config_options.clone();
                        }
                        st.draft_session = Some(DraftSession {
                            session_id,
                            cwd,
                            modes,
                            config_options,
                        });
                        (old_draft, st.active_session_id.is_none())
                    }
                };
                if let Some(stale) = stale_to_close {
                    self.backend.close_session(stale);
                }
                if should_sync_controls {
                    self.sync_active_composer_controls();
                }
                self.sync_stats_and_tray();
            }
            BackendEvent::QuotaLoading => {
                self.state.borrow_mut().quota_loading = true;
                self.schedule_stats_and_tray_sync();
            }
            BackendEvent::QuotaUpdated(snapshot) => {
                let applicable = {
                    let mut st = self.state.borrow_mut();
                    let ok = st.config.use_mock
                        || st.config.settings.acp_profile == AcpProfileKind::Antigravity;
                    if ok {
                        st.quota_loading = false;
                        st.quota_error = None;
                        st.account.merge_from(&snapshot.account);
                        st.quota = Some(snapshot);
                        st.last_quota_fetch = Some(Instant::now());
                    }
                    ok
                };
                if applicable {
                    self.sync_stats_and_tray();
                }
            }
            BackendEvent::QuotaError(err) => {
                let applicable = {
                    let mut st = self.state.borrow_mut();
                    let ok = st.config.use_mock
                        || st.config.settings.acp_profile == AcpProfileKind::Antigravity;
                    if ok {
                        st.quota_loading = false;
                        st.quota_error = Some(err);
                    }
                    ok
                };
                if applicable {
                    self.sync_stats_and_tray();
                }
            }
            BackendEvent::SessionsListed { sessions } => {
                let mut any_pinned = false;
                let mut added_items = Vec::new();
                {
                    let mut st = self.state.borrow_mut();
                    let draft_id = st.draft_session.as_ref().map(|d| d.session_id.clone());
                    for summary in sessions {
                        if draft_id.as_deref() == Some(summary.session_id.as_str()) {
                            continue;
                        }
                        if st.workspaces.is_session_hidden(&summary.session_id) {
                            continue;
                        }
                        if st.sessions.contains_key(&summary.session_id) {
                            continue;
                        }
                        let cwd = summary
                            .cwd
                            .as_deref()
                            .map(decode_acp_cwd)
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or_else(|| st.cwd.clone());
                        let mut item = SessionSummaryItem::from_history(
                            summary.session_id.clone(),
                            cwd,
                            summary.title,
                            summary.updated_at,
                        );
                        item.pinned = st.workspaces.is_session_pinned(&item.session_id);
                        if item.pinned {
                            any_pinned = true;
                        }
                        if let Some(custom) = st.workspaces.custom_title(&item.session_id) {
                            item.title = custom.to_string();
                            item.has_custom_title = true;
                        }
                        st.session_order.push(summary.session_id.clone());
                        st.sessions.insert(summary.session_id, item.clone());
                        added_items.push(item);
                    }
                }
                if any_pinned {
                    self.rebucket_sidebar_sessions();
                } else {
                    self.sidebar.add_sessions_batch(&added_items);
                }

                let restore_sid = {
                    let mut st = self.state.borrow_mut();
                    if st.active_session_id.is_none() {
                        if let Some(target) = st.pending_restore_session_id.clone() {
                            if st.sessions.contains_key(&target) {
                                st.pending_restore_session_id = None;
                                Some(target)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        st.pending_restore_session_id = None;
                        None
                    }
                };
                if let Some(sid) = restore_sid {
                    self.switch_to_session(&sid);
                }
            }
            BackendEvent::SessionLoaded {
                session_id,
                load_gen,
                modes,
                config_options,
                account_hint,
            } => {
                let (is_active, view, updated_item) = {
                    let mut st = self.state.borrow_mut();
                    if st.session_load_gens.get(&session_id).copied() != Some(load_gen) {
                        return;
                    }
                    st.session_load_gens.remove(&session_id);
                    st.account.merge_from(&account_hint);
                    let updated = if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.is_loaded = true;
                        item.is_loading = false;
                        if modes.is_some() {
                            item.modes = modes.clone();
                        }
                        if !config_options.is_empty() {
                            item.config_options = config_options.clone();
                        }
                        Some(item.clone())
                    } else {
                        None
                    };
                    (
                        st.active_session_id.as_deref() == Some(session_id.as_str()),
                        st.chat_views.get(&session_id).cloned(),
                        updated,
                    )
                };
                if let Some(item) = updated_item {
                    self.sidebar.update_session(&item);
                }
                if let Some(chat_view) = view {
                    chat_view.set_replaying(false);
                }
                if is_active {
                    self.sync_active_composer_controls();
                    self.sync_active_usage_pill();
                    self.sync_active_agent_widgets();
                    let w_ctx = self.downgrade();
                    glib::idle_add_local_once(move || {
                        if let Some(w) = w_ctx.upgrade() {
                            w.sync_composer_context_lists();
                        }
                    });
                }
                self.schedule_stats_and_tray_sync();
            }
            BackendEvent::SessionLoadError {
                session_id,
                load_gen,
                message,
            } => {
                let view = {
                    let mut st = self.state.borrow_mut();
                    if st.session_load_gens.get(&session_id).copied() != Some(load_gen) {
                        return;
                    }
                    st.session_load_gens.remove(&session_id);
                    if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.is_loading = false;
                        item.is_loaded = false;
                    }
                    st.chat_views.get(&session_id).cloned()
                };
                if let Some(chat_view) = view {
                    chat_view.abort_replay();
                    chat_view.append_error(&message);
                }
                self.show_toast(&message);
            }
            BackendEvent::SessionCreated {
                session_id,
                cwd,
                modes,
                config_options,
                account_hint,
                initial_prompt,
                initial_attachments,
            } => {
                let mut item = SessionSummaryItem::new(
                    session_id.clone(),
                    cwd,
                    modes.clone(),
                    config_options.clone(),
                );
                if let Some(prompt) = &initial_prompt {
                    item.maybe_set_title_from_prompt(prompt);
                }

                let chat_view = self.create_chat_view(session_id.clone(), item.cwd.clone());
                if initial_prompt.is_some() || !initial_attachments.is_empty() {
                    chat_view.append_user_message_with_attachments(
                        initial_prompt.as_deref().unwrap_or(""),
                        &initial_attachments,
                    );
                }

                self.stack.add_named(chat_view.widget(), Some(&session_id));
                self.sidebar.add_session(&item, true);

                {
                    let mut st = self.state.borrow_mut();
                    st.creating_session = false;
                    st.account.merge_from(&account_hint);
                    if modes.is_some() {
                        st.default_modes = modes;
                    }
                    if !config_options.is_empty() {
                        st.default_config_options = config_options;
                    }
                    st.session_order.insert(0, session_id.clone());
                    st.sessions.insert(session_id.clone(), item);
                    st.chat_views.insert(session_id.clone(), chat_view);
                    st.chat_view_lru.retain(|id| id != &session_id);
                    st.chat_view_lru.push_back(session_id.clone());
                }
                self.composer.set_creating_session(false);
                self.switch_to_session(&session_id);
                self.evict_excess_idle_chat_views();
                self.sync_stats_and_tray();
            }
            BackendEvent::ConfigOptionsUpdated {
                session_id,
                config_options,
            } => {
                let should_sync = {
                    let mut st = self.state.borrow_mut();
                    if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.config_options = config_options.clone();
                    }
                    if let Some(draft) = st.draft_session.as_mut()
                        && draft.session_id == session_id
                    {
                        draft.config_options = config_options.clone();
                    }
                    st.default_config_options = config_options;
                    st.active_session_id.as_deref() == Some(session_id.as_str())
                        || (st.active_session_id.is_none()
                            && st
                                .draft_session
                                .as_ref()
                                .is_some_and(|d| d.session_id == session_id))
                };
                if should_sync {
                    self.sync_active_composer_controls();
                }
            }
            BackendEvent::SessionError(msg) => {
                self.state.borrow_mut().creating_session = false;
                self.composer.set_creating_session(false);
                self.show_toast(&msg);
            }
            BackendEvent::PromptStarted { session_id } => {
                self.set_session_status(&session_id, SessionStatus::Thinking, false);
                self.sync_active_composer_streaming();
                if self.state.borrow().active_session_id.as_deref() == Some(session_id.as_str()) {
                    self.sync_active_agent_widgets();
                }
            }
            BackendEvent::SessionUpdates(batch) => {
                for notif in batch {
                    self.handle_session_update_notif(notif);
                }
            }
            BackendEvent::PermissionRequested(req) => {
                let sid = req.params.session_id.clone();
                self.set_session_status(&sid, SessionStatus::AwaitingPermission, false);

                let view = self.state.borrow().chat_views.get(&sid).cloned();
                if let Some(chat_view) = view {
                    let w_weak = self.downgrade();
                    let sid_done = sid.clone();
                    chat_view.append_permission_request(req, move || {
                        if let Some(w) = w_weak.upgrade() {
                            w.set_session_status(&sid_done, SessionStatus::Streaming, false);
                        }
                    });
                } else {
                    let _ = req.cancel();
                }

                if self.state.borrow().active_session_id.as_deref() != Some(&sid) {
                    self.show_toast(i18n::t("shell.toast.bg_permission_waiting"));
                }
                let title = self
                    .state
                    .borrow()
                    .sessions
                    .get(&sid)
                    .map(|s| s.title.clone())
                    .unwrap_or_else(|| "Agy Desktop".to_string());
                self.maybe_send_desktop_notification(
                    "agy-permission",
                    i18n::t("shell.notif.perm_title"),
                    &i18n::tf("shell.notif.perm_body", &[("title", &title)]),
                );
            }
            BackendEvent::PromptFinished {
                session_id,
                stop_reason,
                usage,
            } => {
                let (is_active, cwd, should_refresh_quota, stats_snap) = {
                    let mut st = self.state.borrow_mut();
                    let cwd = st.sessions.get(&session_id).map(|s| s.cwd.clone());
                    if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.touch_updated_now();
                        if let Some(u) = &usage {
                            item.usage.record_turn_usage(u.clone());
                        }
                    }
                    let stats_snap = if let Some(u) = &usage {
                        st.run_stats.record(u);
                        st.lifetime_stats.record(u);
                        st.lifetime_stats.snapshot_for_persist()
                    } else {
                        None
                    };
                    let supports_quota = st.config.use_mock
                        || st.config.settings.acp_profile == AcpProfileKind::Antigravity;
                    let should_refresh = supports_quota
                        && st
                            .last_quota_fetch
                            .map(|t| {
                                t.elapsed() >= Duration::from_secs(QUOTA_POST_TURN_DEBOUNCE_SECS)
                            })
                            .unwrap_or(true);
                    (
                        st.active_session_id.as_deref() == Some(&session_id),
                        cwd,
                        should_refresh,
                        stats_snap,
                    )
                };
                if let Some((path, bytes)) = stats_snap {
                    self.backend.persist_file(path, bytes);
                }
                self.set_session_status(&session_id, SessionStatus::Idle, !is_active);

                let view = self.state.borrow().chat_views.get(&session_id).cloned();
                if let Some(chat_view) = view {
                    chat_view.finish_turn(&stop_reason, usage.as_ref());
                }
                self.sync_active_composer_streaming();
                if is_active {
                    self.sync_active_usage_pill();
                    self.sync_active_agent_widgets();
                }
                self.flush_stats_and_tray_now();
                if should_refresh_quota {
                    self.refresh_quota();
                }
                if let Some(dir) = cwd {
                    self.backend.detect_git_info(dir);
                }
                if !matches!(stop_reason, agy_acp::StopReason::Cancelled) {
                    let title = self
                        .state
                        .borrow()
                        .sessions
                        .get(&session_id)
                        .map(|s| s.title.clone())
                        .unwrap_or_else(|| i18n::t("shell.window.chat_fallback").to_string());
                    self.maybe_send_desktop_notification(
                        "agy-done",
                        i18n::t("shell.notif.done_title"),
                        &i18n::tf("shell.notif.done_body", &[("title", &title)]),
                    );
                }
            }
            BackendEvent::PromptError {
                session_id,
                message,
                auth_required,
            } => {
                self.set_session_status(&session_id, SessionStatus::Error, false);
                let (view, auth_methods) = {
                    let mut st = self.state.borrow_mut();
                    if auth_required {
                        st.auth_required = true;
                    }
                    (
                        st.chat_views.get(&session_id).cloned(),
                        if auth_required {
                            st.auth_methods.clone()
                        } else {
                            Vec::new()
                        },
                    )
                };
                if auth_required {
                    self.sync_stats_and_tray();
                }
                let display = if auth_required {
                    i18n::tf("shell.window.auth_err_prompt", &[("err", &message)])
                } else {
                    i18n::tf("shell.window.agent_err", &[("err", &message)])
                };
                if let Some(chat_view) = view {
                    if auth_required && !auth_methods.is_empty() {
                        let w_auth = self.downgrade();
                        chat_view.append_auth_error(&display, &auth_methods, move |method_id| {
                            if let Some(w) = w_auth.upgrade() {
                                w.show_toast(i18n::t("shell.toast.starting_acp_auth"));
                                w.backend.authenticate(method_id);
                            }
                        });
                    } else {
                        chat_view.append_error(&display);
                    }
                }
                self.sync_active_composer_streaming();
            }
            BackendEvent::Disconnected {
                reason,
                stderr_tail,
            } => {
                let (reset_items, views) = {
                    let mut st = self.state.borrow_mut();
                    st.connected = false;
                    st.creating_session = false;
                    st.preparing_draft = false;
                    st.draft_session = None;
                    st.session_load_gens.clear();
                    st.connection_summary =
                        i18n::tf("shell.window.disconnected", &[("reason", &reason)]);
                    let mut updated = Vec::new();
                    for item in st.sessions.values_mut() {
                        let was_busy = item.status.is_busy();
                        let was_loading = item.is_loading;
                        let was_loaded = item.is_loaded;
                        item.is_loaded = false;
                        item.is_loading = false;
                        if was_busy {
                            item.status = SessionStatus::Idle;
                        }
                        if was_busy || was_loading || was_loaded {
                            updated.push(item.clone());
                        }
                    }
                    let views: Vec<ChatView> = st.chat_views.values().cloned().collect();
                    (updated, views)
                };
                for item in &reset_items {
                    self.sidebar.update_session(item);
                }
                self.sync_inbox();
                for view in views {
                    view.mark_disconnected();
                }
                self.composer.set_creating_session(false);
                self.composer.set_connected(false);
                self.composer.set_streaming(false);
                self.banner.set_title(&reason);
                self.banner.set_revealed(true);
                let tip = if stderr_tail.is_empty() {
                    reason.clone()
                } else {
                    format!("{reason}\n\n{stderr_tail}")
                };
                self.sidebar
                    .set_connection_state(ConnectionState::Disconnected, Some(&tip));
                self.flush_stats_and_tray_now();
                self.schedule_auto_reconnect(&reason);
            }
            BackendEvent::UpdateCheckFinished { manual, result } => {
                self.handle_update_check_finished(manual, result);
            }
            BackendEvent::UpdateInstallFinished { version, result } => {
                self.handle_update_install_finished(version, result);
            }
        }
    }

    fn handle_session_update_notif(&self, notif: SessionUpdateNotification) {
        let sid = notif.session_id;
        let (should_accept, is_replaying) = {
            let st = self.state.borrow();
            match st.sessions.get(&sid) {
                Some(s) => (should_accept_session_update(s), s.is_loading),
                None => (false, false),
            }
        };
        if !should_accept {
            return;
        }

        match &notif.update {
            SessionUpdate::SessionInfoUpdate {
                title: Some(ai_title),
                ..
            } => {
                let trimmed = ai_title.trim();
                if !trimmed.is_empty() {
                    let (updated_item, is_active, in_inbox) = {
                        let mut st = self.state.borrow_mut();
                        let is_active = st.active_session_id.as_deref() == Some(sid.as_str());
                        let item = st.sessions.get_mut(&sid).and_then(|it| {
                            if it.title == trimmed && it.has_custom_title {
                                return None;
                            }
                            it.title = trimmed.to_string();
                            it.has_custom_title = true;
                            Some((it.clone(), inbox_kind_for(it, is_active).is_some()))
                        });
                        match item {
                            Some((it, in_inbox)) => (Some(it), is_active, in_inbox),
                            None => (None, is_active, false),
                        }
                    };
                    if let Some(item) = updated_item {
                        self.sidebar.update_session(&item);
                        if is_active {
                            self.header_title_label.set_label(&item.title);
                        }
                        if in_inbox {
                            self.sync_inbox();
                        }
                    }
                }
            }
            SessionUpdate::UsageUpdate { used, size, .. } => {
                let is_active = {
                    let mut st = self.state.borrow_mut();
                    if let Some(item) = st.sessions.get_mut(&sid) {
                        item.usage.record_context(*used, *size);
                    }
                    st.active_session_id.as_deref() == Some(sid.as_str())
                };
                if !is_replaying {
                    if is_active {
                        self.sync_active_usage_pill();
                    }
                    self.schedule_stats_and_tray_sync();
                }
            }
            SessionUpdate::CurrentModeUpdate { current_mode_id } => {
                let should_sync = {
                    let mut st = self.state.borrow_mut();
                    let mut changed = false;
                    if let Some(item) = st.sessions.get_mut(&sid)
                        && let Some(m) = item.modes.as_mut()
                        && m.current_mode_id != *current_mode_id
                    {
                        m.current_mode_id = current_mode_id.clone();
                        changed = true;
                    }
                    changed && !is_replaying && st.active_session_id.as_deref() == Some(sid.as_str())
                };
                if should_sync {
                    self.sync_active_composer_controls();
                }
            }
            SessionUpdate::ConfigOptionUpdate { config_options } => {
                let should_sync = {
                    let mut st = self.state.borrow_mut();
                    let mut changed = false;
                    if let Some(item) = st.sessions.get_mut(&sid)
                        && item.config_options != *config_options
                    {
                        item.config_options = config_options.clone();
                        changed = true;
                    }
                    changed && !is_replaying && st.active_session_id.as_deref() == Some(sid.as_str())
                };
                if should_sync {
                    self.sync_active_composer_controls();
                }
            }
            SessionUpdate::AvailableCommandsUpdate { available_commands } => {
                let changed = {
                    let mut st = self.state.borrow_mut();
                    if st.available_commands != *available_commands {
                        st.available_commands = available_commands.clone();
                        true
                    } else {
                        false
                    }
                };
                if changed && !is_replaying {
                    self.sync_composer_context_lists();
                }
            }
            _ => {}
        }

        if !is_replaying {
            let next_status = match &notif.update {
                SessionUpdate::AgentThoughtChunk { .. } => Some(SessionStatus::Thinking),
                SessionUpdate::AgentMessageChunk { .. }
                | SessionUpdate::ToolCall(_)
                | SessionUpdate::ToolCallUpdate(_) => Some(SessionStatus::Streaming),
                _ => None,
            };
            if let Some(status) = next_status {
                self.set_session_status(&sid, status, false);
            }
        }

        let view = self.state.borrow().chat_views.get(&sid).cloned();
        if let Some(chat_view) = view {
            chat_view.handle_session_update(notif.update);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    use agy_acp::{ContentBlock, SessionUpdate, SessionUpdateNotification};

    use super::{MAX_EVENTS_PER_MAIN_TICK, drain_main_tick};
    use crate::runtime::BackendEvent;

    #[test]
    fn drains_1000_item_session_update_batch_across_two_ticks_without_starvation() {
        let (_tx, rx) = async_channel::bounded::<BackendEvent>(8);
        let mut deferred = VecDeque::new();
        let batch: Vec<SessionUpdateNotification> = (0..1000usize)
            .map(|i| SessionUpdateNotification {
                session_id: "s1".to_string(),
                update: SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text(format!("chunk-{i}")),
                },
            })
            .collect();

        let mut seen = Vec::new();
        let tick1 = drain_main_tick(
            Some(BackendEvent::SessionUpdates(batch)),
            &mut deferred,
            &rx,
            Instant::now(),
            MAX_EVENTS_PER_MAIN_TICK,
            Duration::from_secs(10),
            |n| seen.push(n),
            |_| {},
        );
        assert_eq!(tick1, MAX_EVENTS_PER_MAIN_TICK);
        assert_eq!(deferred.len(), 1000 - MAX_EVENTS_PER_MAIN_TICK);

        let tick2 = drain_main_tick(
            None,
            &mut deferred,
            &rx,
            Instant::now(),
            MAX_EVENTS_PER_MAIN_TICK,
            Duration::from_secs(10),
            |n| seen.push(n),
            |_| {},
        );
        assert_eq!(tick2, 1000 - MAX_EVENTS_PER_MAIN_TICK);
        assert!(deferred.is_empty());
        assert_eq!(seen.len(), 1000);
    }

    #[test]
    fn unloaded_non_loading_session_rejects_stale_buffered_updates() {
        use std::path::PathBuf;

        use super::should_accept_session_update;
        use crate::state::SessionSummaryItem;

        let mut cancelled = SessionSummaryItem::from_history(
            "cancelled".into(),
            PathBuf::from("/tmp"),
            None,
            None,
        );
        // Freshly cancelled or evicted session has !is_loaded && !is_loading.
        assert!(!should_accept_session_update(&cancelled));

        cancelled.is_loading = true;
        assert!(should_accept_session_update(&cancelled));

        cancelled.is_loading = false;
        cancelled.is_loaded = true;
        assert!(should_accept_session_update(&cancelled));
    }
}
