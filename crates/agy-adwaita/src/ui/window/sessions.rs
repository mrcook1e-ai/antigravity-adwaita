use std::path::{Path, PathBuf};
use std::time::Duration;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
use crate::state::{
    AcpProfileKind, ComposerDraft, LifetimeStats, SessionStatus, SessionSummaryItem, compact_path,
    build_inbox_entries, composer_draft_key, folder_display_name, format_tokens, inbox_kind_for,
    normalize_dir_path,
};
use crate::ui::sidebar::SidebarAccountData;
use crate::ui::stats_window::StatsDashboardData;

use super::MainWindow;

/// Maximum number of inactive, idle `ChatView` widget trees retained in RAM simultaneously.
/// Older idle sessions are evicted from the `gtk::Stack` (freeing SourceViews, textures, and
/// buffers) and transparently reloaded via `session/load` if revisited.
const MAX_IDLE_CHAT_VIEWS: usize = 4;

impl MainWindow {
    pub(super) fn toggle_pin_session(&self, sid: &str) {
        let (pinned, ws_snap) = {
            let mut st = self.state.borrow_mut();
            let pinned = st.workspaces.toggle_pin_session_in_memory(sid);
            if let Some(item) = st.sessions.get_mut(sid) {
                item.pinned = pinned;
            }
            (pinned, st.workspaces.snapshot_for_persist())
        };
        if let Some((path, bytes)) = ws_snap {
            self.backend.persist_file(path, bytes);
        }
        self.rebucket_sidebar_sessions();
        self.show_toast(if pinned {
            i18n::t("shell.toast.chat_pinned")
        } else {
            i18n::t("shell.toast.chat_unpinned")
        });
    }

    pub(super) fn present_rename_session_dialog(&self, sid: &str) {
        let current_title = self
            .state
            .borrow()
            .sessions
            .get(sid)
            .map(|s| s.title.clone())
            .unwrap_or_default();

        let dialog = adw::AlertDialog::builder()
            .heading(i18n::t("shell.dialog.rename_chat.heading"))
            .body(i18n::t("shell.dialog.rename_chat.body"))
            .build();
        dialog.add_response("cancel", i18n::t("shell.dialog.cancel"));
        dialog.add_response("save", i18n::t("shell.dialog.save"));
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");

        let entry = gtk::Entry::builder()
            .text(&current_title)
            .activates_default(true)
            .margin_top(6)
            .build();
        dialog.set_extra_child(Some(&entry));

        let w = self.downgrade();
        let sid_owned = sid.to_string();
        dialog.connect_response(None, move |_, resp| {
            let Some(w) = w.upgrade() else {
                return;
            };
            if resp == "save" {
                let new_title = entry.text().trim().to_string();
                if !new_title.is_empty() {
                    let (updated, is_active, ws_snap) = {
                        let mut st = w.state.borrow_mut();
                        st.workspaces
                            .set_custom_title_in_memory(&sid_owned, new_title.clone());
                        let is_active =
                            st.active_session_id.as_deref() == Some(sid_owned.as_str());
                        let updated = st.sessions.get_mut(&sid_owned).map(|it| {
                            it.title = new_title.clone();
                            it.has_custom_title = true;
                            it.clone()
                        });
                        (updated, is_active, st.workspaces.snapshot_for_persist())
                    };
                    if let Some((path, bytes)) = ws_snap {
                        w.backend.persist_file(path, bytes);
                    }
                    if let Some(item) = updated {
                        w.sidebar.update_session(&item);
                        if is_active {
                            w.header_title_label.set_label(&item.title);
                        }
                    }
                }
            }
        });
        dialog.present(Some(&self.window));
    }

    pub(super) fn fork_session_by_id(&self, sid: &str) {
        let (can_fork, cwd) = {
            let st = self.state.borrow();
            let cwd = st
                .sessions
                .get(sid)
                .map(|s| s.cwd.clone())
                .unwrap_or_else(|| st.cwd.clone());
            (st.capabilities.supports_fork(), cwd)
        };
        if can_fork {
            self.show_toast(i18n::t("shell.toast.fork_creating"));
            self.backend.fork_session(sid.to_string(), cwd);
        } else {
            self.show_toast(i18n::t("shell.toast.fork_unsupported"));
        }
    }

    pub(super) fn switch_composer_draft(&self, next_key: String) {
        let current_key = self.state.borrow().active_draft_key.clone();
        if current_key == next_key {
            return;
        }
        let current_draft = self.composer.snapshot_draft();
        let restored = {
            let mut st = self.state.borrow_mut();
            if !current_key.is_empty() {
                if current_draft.is_empty() {
                    st.composer_drafts.remove(&current_key);
                } else {
                    st.composer_drafts.insert(current_key, current_draft);
                }
            }
            st.active_draft_key = next_key.clone();
            st.composer_drafts.remove(&next_key).unwrap_or_default()
        };
        self.composer.restore_draft(restored);
    }

    pub(super) fn close_session_by_id(&self, sid: &str) {
        let (was_busy, was_active, was_loaded, cancelled_load_gen, view, ws_snap) = {
            let mut st = self.state.borrow_mut();
            st.session_order.retain(|id| id != sid);
            let removed = st.sessions.remove(sid);
            let ws_snap = if st.workspaces.hide_session_in_memory(sid) {
                st.workspaces.snapshot_for_persist()
            } else {
                None
            };
            st.composer_drafts
                .remove(&composer_draft_key(Some(sid), Path::new("")));
            let was_busy = removed.as_ref().is_some_and(|item| item.status.is_busy());
            let was_loaded = removed.as_ref().is_some_and(|item| item.is_loaded);
            let cancelled_load_gen = st.session_load_gens.remove(sid);
            let view = st.chat_views.remove(sid);
            st.chat_view_lru.retain(|id| id != sid);
            let was_active = st.active_session_id.as_deref() == Some(sid);
            if was_active {
                st.active_session_id = None;
                st.active_draft_key.clear();
            }
            (
                was_busy,
                was_active,
                was_loaded,
                cancelled_load_gen,
                view,
                ws_snap,
            )
        };

        if let Some((path, bytes)) = ws_snap {
            self.backend.persist_file(path, bytes);
        }
        if let Some(load_gen) = cancelled_load_gen {
            self.backend.cancel_session_load(sid.to_string(), load_gen);
        }
        if was_busy {
            self.backend.cancel_session(sid.to_string());
        }
        if was_loaded {
            self.backend.close_session(sid.to_string());
        }
        self.sidebar.remove_session(sid);
        if let Some(chat_view) = view {
            if cancelled_load_gen.is_some() {
                chat_view.abort_replay();
            }
            self.stack.remove(chat_view.widget());
        }
        if was_active {
            self.composer.restore_draft(ComposerDraft::default());
            self.show_new_chat_screen();
        }
        self.schedule_stats_and_tray_sync();
        self.sync_inbox();
    }

    pub(super) fn show_new_chat_screen(&self) {
        let (cwd, git_info, settings_snap) = {
            let mut st = self.state.borrow_mut();
            st.active_session_id = None;
            st.pending_restore_session_id = None;
            let settings_snap = if st.config.settings.last_active_session_id.take().is_some() {
                st.config.settings.snapshot_for_persist()
            } else {
                None
            };
            let cwd = st.cwd.clone();
            let git = st.git_info_by_cwd.get(&cwd).cloned();
            (cwd, git, settings_snap)
        };
        if let Some((path, bytes)) = settings_snap {
            self.backend.persist_file(path, bytes);
        }
        self.switch_composer_draft(composer_draft_key(None, &cwd));
        self.sidebar.select_session(None);
        self.set_start_layout(true);
        self.header_title_label.set_label("");
        self.usage_pill_btn.set_visible(false);
        self.sync_active_preview_pane();
        self.sync_active_agent_widgets();
        self.composer.set_streaming(false);
        self.composer.set_git_info(git_info.as_ref());
        self.preview_pane.set_git_info(git_info.as_ref());
        self.sync_active_composer_controls();
        self.prepare_draft_session_if_needed();
        self.composer.focus_input();
        if self.split_view.is_collapsed() {
            self.split_view.set_show_sidebar(false);
        }
    }

    pub(super) fn switch_to_session(&self, session_id: &str) {
        let exists = self.state.borrow().sessions.contains_key(session_id);
        if !exists {
            return;
        }
        self.switch_composer_draft(composer_draft_key(Some(session_id), Path::new("")));

        let (
            item_opt,
            load_gen_to_start,
            aborted_loads,
            stale_view_to_remove,
            needs_view,
            settings_snap,
            inbox_changed,
        ) = {
            let mut st = self.state.borrow_mut();
            let prev_active_sid = st.active_session_id.clone();
            let prev_active_in_inbox = prev_active_sid
                .as_deref()
                .and_then(|pid| st.sessions.get(pid))
                .is_some_and(|p| matches!(p.status, SessionStatus::AwaitingPermission));

            st.active_session_id = Some(session_id.to_string());
            st.pending_restore_session_id = None;
            let settings_snap =
                if st.config.settings.last_active_session_id.as_deref() != Some(session_id) {
                    st.config.settings.last_active_session_id = Some(session_id.to_string());
                    st.config.settings.snapshot_for_persist()
                } else {
                    None
                };

            // Cancel any *other* session still mid-load so rapid clicks don't stack stale replays.
            let stale_loading_ids: Vec<(String, u64)> = st
                .session_load_gens
                .iter()
                .filter(|(id, _)| id.as_str() != session_id)
                .map(|(id, &g)| (id.clone(), g))
                .collect();
            let mut aborted_loads = Vec::with_capacity(stale_loading_ids.len());
            for (other_sid, old_gen) in stale_loading_ids {
                st.session_load_gens.remove(&other_sid);
                let updated_other = st.sessions.get_mut(&other_sid).map(|it| {
                    it.is_loading = false;
                    it.is_loaded = false;
                    it.clone()
                });
                let partial_view = st.chat_views.remove(&other_sid);
                st.chat_view_lru.retain(|id| id != &other_sid);
                aborted_loads.push((other_sid, old_gen, partial_view, updated_other));
            }

            let mut need_load = false;
            let mut target_had_attention = false;
            let item = if let Some(item) = st.sessions.get_mut(session_id) {
                target_had_attention = item.unread_done
                    || item.unread_error
                    || matches!(item.status, SessionStatus::AwaitingPermission);
                item.unread_done = false;
                item.unread_error = false;
                if !item.is_loaded && !item.is_loading {
                    item.is_loading = true;
                    need_load = true;
                }
                Some(item.clone())
            } else {
                None
            };

            let load_gen_to_start = if need_load {
                let g = st.next_load_gen;
                st.next_load_gen = st.next_load_gen.wrapping_add(1).max(1);
                st.session_load_gens.insert(session_id.to_string(), g);
                Some(g)
            } else {
                None
            };

            // If a previous load failed (stale ChatView exists while `need_load` is true),
            // discard the stale view so retrying starts clean instead of duplicating messages.
            let stale_view = if need_load {
                st.chat_views.remove(session_id)
            } else {
                None
            };
            let needs_view = !st.chat_views.contains_key(session_id);
            st.chat_view_lru.retain(|id| id != session_id);
            st.chat_view_lru.push_back(session_id.to_string());
            let inbox_changed =
                prev_active_sid.as_deref() != Some(session_id) && (prev_active_in_inbox || target_had_attention);

            (
                item,
                load_gen_to_start,
                aborted_loads,
                stale_view,
                needs_view,
                settings_snap,
                inbox_changed,
            )
        };

        if let Some((path, bytes)) = settings_snap {
            self.backend.persist_file(path, bytes);
        }
        for (other_sid, old_gen, partial_view, updated_other) in aborted_loads {
            self.backend.cancel_session_load(other_sid, old_gen);
            if let Some(view) = partial_view {
                view.abort_replay();
                self.stack.remove(view.widget());
            }
            if let Some(item) = updated_other {
                self.sidebar.update_session(&item);
            }
        }
        if let Some(stale) = stale_view_to_remove {
            stale.abort_replay();
            self.stack.remove(stale.widget());
        }

        let Some(item) = item_opt else {
            return;
        };

        if needs_view {
            let chat_view = self.create_chat_view(item.session_id.clone(), item.cwd.clone());
            if load_gen_to_start.is_some() {
                chat_view.set_replaying(true);
            }
            self.stack
                .add_named(chat_view.widget(), Some(&item.session_id));
            self.state
                .borrow_mut()
                .chat_views
                .insert(item.session_id.clone(), chat_view);
            self.evict_excess_idle_chat_views();
        }

        if let Some(load_gen) = load_gen_to_start {
            self.backend
                .load_session(item.session_id.clone(), item.cwd.clone(), load_gen);
        }

        // Sync active workspace indicator if this session belongs to a saved project
        // (release `state` borrow BEFORE calling GTK widget updates or backend I/O!)
        let (git_info, workspace_changed, additional_dirs, cached_files, ws_snap) = {
            let mut st = self.state.borrow_mut();
            let mut workspace_changed = false;
            let mut additional_dirs = Vec::new();
            let mut cached_files = Vec::new();
            let mut ws_snap = None;
            if st.workspaces.contains(&item.cwd) && st.cwd != item.cwd {
                workspace_changed = true;
                st.cwd = item.cwd.clone();
                st.workspaces.active_workspace = Some(item.cwd.clone());
                ws_snap = st.workspaces.snapshot_for_persist();
                additional_dirs = st.config.settings.additional_dirs.clone();
                cached_files = st
                    .workspace_files
                    .get(&item.cwd)
                    .cloned()
                    .unwrap_or_default();
            }
            (
                st.git_info_by_cwd.get(&st.cwd).cloned(),
                workspace_changed,
                additional_dirs,
                cached_files,
                ws_snap,
            )
        };
        if let Some((path, bytes)) = ws_snap {
            self.backend.persist_file(path, bytes);
        }
        if workspace_changed {
            self.backend.detect_git_info(item.cwd.clone());
            self.backend.scan_workspace_files(item.cwd.clone());
            self.composer.set_cwd(item.cwd.clone());
            self.preview_pane.set_workspace(&item.cwd, &additional_dirs);
            self.preview_pane.set_workspace_files(&cached_files);
            self.sync_projects_ui();
            let w_ctx = self.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(w) = w_ctx.upgrade() {
                    w.sync_composer_context_lists();
                }
            });
        }

        self.sidebar.select_session(Some(&item.session_id));
        self.sidebar.update_session(&item);
        self.set_start_layout(false);
        self.stack.set_visible_child_name(&item.session_id);
        self.header_title_label.set_label(&item.title);
        self.composer.set_streaming(item.status.is_busy());
        if workspace_changed {
            self.composer.set_git_info(git_info.as_ref());
            self.preview_pane.set_git_info(git_info.as_ref());
        }
        self.sync_active_composer_controls();
        self.sync_active_usage_pill();
        self.sync_active_preview_pane();
        self.sync_active_agent_widgets();
        self.schedule_stats_and_tray_sync();
        if inbox_changed {
            self.sync_inbox();
        }
        let composer_for_focus = self.composer.clone();
        glib::idle_add_local_once(move || composer_for_focus.focus_input());
        if self.split_view.is_collapsed() {
            self.split_view.set_show_sidebar(false);
        }
    }

    pub(super) fn evict_excess_idle_chat_views(&self) {
        let evicted = {
            let mut st = self.state.borrow_mut();
            let active = st.active_session_id.clone();
            let mut evict_ids = Vec::new();
            let mut idle_views: Vec<String> = Vec::new();

            for sid in &st.chat_view_lru {
                if active.as_deref() == Some(sid.as_str()) {
                    continue;
                }
                if !st.chat_views.contains_key(sid) {
                    continue;
                }
                let can_evict = st.sessions.get(sid).is_some_and(|item| {
                    !item.is_loading
                        && !item.status.is_busy()
                        && !matches!(item.status, SessionStatus::AwaitingPermission)
                });
                if can_evict {
                    idle_views.push(sid.clone());
                }
            }

            if idle_views.len() > MAX_IDLE_CHAT_VIEWS {
                let to_drop = idle_views.len() - MAX_IDLE_CHAT_VIEWS;
                for sid in idle_views.into_iter().take(to_drop) {
                    if let Some(view) = st.chat_views.remove(&sid) {
                        let (was_loaded, updated_item) = if let Some(item) = st.sessions.get_mut(&sid)
                        {
                            let loaded = item.is_loaded;
                            item.is_loaded = false;
                            (loaded, loaded.then(|| item.clone()))
                        } else {
                            (false, None)
                        };
                        evict_ids.push((sid, view, was_loaded, updated_item));
                    }
                }
                for (sid, _, _, _) in &evict_ids {
                    st.chat_view_lru.retain(|id| id != sid);
                }
            }
            evict_ids
        };

        for (sid, view, was_loaded, updated_item) in evicted {
            self.stack.remove(view.widget());
            if was_loaded {
                self.backend.close_session(sid);
            }
            if let Some(item) = updated_item {
                self.sidebar.update_session(&item);
            }
        }
    }

    fn set_start_layout(&self, on_start: bool) {
        self.top_spacer.set_visible(on_start);
        self.bottom_spacer.set_visible(on_start);
        self.start_project_clamp.set_visible(on_start);
        self.stack.set_visible(!on_start);
        self.composer.set_on_start_screen(on_start);
    }

    pub(super) fn set_session_status(
        &self,
        session_id: &str,
        status: SessionStatus,
        mark_unread: bool,
    ) {
        let (updated, inbox_changed) = {
            let mut st = self.state.borrow_mut();
            let is_active = st.active_session_id.as_deref() == Some(session_id);
            if let Some(item) = st.sessions.get_mut(session_id) {
                let prev_inbox = inbox_kind_for(item, is_active);
                let next_unread_done = if mark_unread {
                    true
                } else if status.is_busy() || (status == SessionStatus::Error && !is_active) {
                    false
                } else {
                    item.unread_done
                };
                let next_unread_error = if status.is_busy() {
                    false
                } else if status == SessionStatus::Error && !is_active {
                    true
                } else {
                    item.unread_error
                };
                if item.status == status
                    && item.unread_done == next_unread_done
                    && item.unread_error == next_unread_error
                {
                    return;
                }
                item.status = status;
                item.unread_done = next_unread_done;
                item.unread_error = next_unread_error;
                let next_inbox = inbox_kind_for(item, is_active);
                (Some(item.clone()), prev_inbox != next_inbox)
            } else {
                (None, false)
            }
        };
        if let Some(item) = updated {
            self.sidebar.update_session(&item);
        }
        if inbox_changed {
            self.sync_inbox();
        }
    }

    /// Recomputes the sidebar "Входящие" (Inbox) attention list from current session state.
    pub(super) fn sync_inbox(&self) {
        let entries = {
            let st = self.state.borrow();
            build_inbox_entries(
                &st.sessions,
                &st.session_order,
                st.active_session_id.as_deref(),
            )
        };
        self.sidebar.set_inbox(entries);
    }

    /// Clears Inbox attention markers (`Готово` / `Ошибка`) for one session without opening it.
    pub(super) fn dismiss_inbox_session(&self, session_id: &str) {
        let updated = {
            let mut st = self.state.borrow_mut();
            st.sessions.get_mut(session_id).map(|item| {
                item.unread_done = false;
                item.unread_error = false;
                item.clone()
            })
        };
        if let Some(item) = updated {
            self.sidebar.update_session(&item);
        }
        self.sync_inbox();
    }

    /// Clears all dismissable Inbox markers; pending approvals stay until answered.
    pub(super) fn dismiss_all_inbox(&self) {
        let updated: Vec<SessionSummaryItem> = {
            let mut st = self.state.borrow_mut();
            st.sessions
                .values_mut()
                .filter(|it| it.unread_done || it.unread_error)
                .map(|it| {
                    it.unread_done = false;
                    it.unread_error = false;
                    it.clone()
                })
                .collect()
        };
        for item in &updated {
            self.sidebar.update_session(item);
        }
        self.sync_inbox();
    }

    pub(super) fn sync_active_composer_streaming(&self) {
        let busy = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
                .is_some_and(|item| item.status.is_busy())
        };
        self.composer.set_streaming(busy);
    }

    pub(super) fn sync_active_composer_controls(&self) {
        let (modes, config_options) = {
            let st = self.state.borrow();
            if let Some(item) = st
                .active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
            {
                let modes = item.modes.clone().or_else(|| st.default_modes.clone());
                let config_options = if !item.config_options.is_empty() {
                    item.config_options.clone()
                } else {
                    st.default_config_options.clone()
                };
                (modes, config_options)
            } else {
                (st.default_modes.clone(), st.default_config_options.clone())
            }
        };
        self.composer
            .set_session_controls(modes.as_ref(), &config_options);
    }

    pub(super) fn sync_active_usage_pill(&self) {
        let display = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
                .and_then(|item| item.usage.chip_display())
        };
        match display {
            Some((text, tip, good)) => {
                self.usage_pill_label.set_label(&text);
                self.usage_pill_btn.set_tooltip_text(Some(&i18n::tf(
                    "shell.usage_pill.tooltip",
                    &[("tip", &tip)],
                )));
                if good {
                    self.usage_pill_btn.add_css_class("usage-pill-good");
                } else {
                    self.usage_pill_btn.remove_css_class("usage-pill-good");
                }
                self.usage_pill_btn.set_visible(true);
            }
            None => {
                self.usage_pill_btn.set_visible(false);
            }
        }
    }

    pub(super) fn sync_projects_ui(&self) {
        let (entries, active_cwd) = {
            let st = self.state.borrow();
            (st.workspaces.workspaces.clone(), st.cwd.clone())
        };
        self.sidebar.sync_projects(&entries, &active_cwd);
        self.start_project_label
            .set_label(&folder_display_name(&active_cwd));
        self.start_project_btn
            .set_tooltip_text(Some(&compact_path(&active_cwd)));
    }

    pub(super) fn rebucket_sidebar_sessions(&self) {
        let (ordered, active_sid) = {
            let st = self.state.borrow();
            let ordered: Vec<SessionSummaryItem> = st
                .session_order
                .iter()
                .filter_map(|id| st.sessions.get(id).cloned())
                .collect();
            (ordered, st.active_session_id.clone())
        };
        self.sidebar
            .rebucket_sessions(&ordered, active_sid.as_deref());
    }

    pub(super) fn rebuild_start_project_popover(&self) {
        while let Some(child) = self.start_project_list.first_child() {
            self.start_project_list.remove(&child);
        }

        let (entries, active_cwd) = {
            let st = self.state.borrow();
            (st.workspaces.workspaces.clone(), st.cwd.clone())
        };

        for entry in entries {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name("agy-folder-symbolic");
            ic.add_css_class("dim-label");

            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            let name_lbl = gtk::Label::builder()
                .label(folder_display_name(&entry.path))
                .halign(gtk::Align::Start)
                .build();
            let path_lbl = gtk::Label::builder()
                .label(compact_path(&entry.path))
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(32)
                .css_classes(["dim-label", "caption"])
                .build();
            col.append(&name_lbl);
            col.append(&path_lbl);

            row.append(&ic);
            row.append(&col);

            if entry.path == active_cwd {
                let check = gtk::Image::from_icon_name("agy-check-symbolic");
                row.append(&check);
            }

            let btn = gtk::Button::builder()
                .child(&row)
                .css_classes(["flat"])
                .build();

            let w = self.clone();
            let p = entry.path.clone();
            let pop = self.start_project_popover.clone();
            btn.connect_clicked(move |_| {
                pop.popdown();
                w.add_or_select_workspace(p.clone(), true);
            });
            self.start_project_list.append(&btn);
        }

        let sep = gtk::Separator::builder()
            .orientation(gtk::Orientation::Horizontal)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        self.start_project_list.append(&sep);

        let add_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        add_row.append(&gtk::Image::from_icon_name("agy-folder-plus-symbolic"));
        add_row.append(
            &gtk::Label::builder()
                .label(i18n::t("shell.sidebar.add_project_ellipsis"))
                .halign(gtk::Align::Start)
                .build(),
        );
        let add_btn = gtk::Button::builder()
            .child(&add_row)
            .css_classes(["flat"])
            .build();
        let w = self.clone();
        let pop = self.start_project_popover.clone();
        add_btn.connect_clicked(move |_| {
            pop.popdown();
            w.open_folder_dialog();
        });
        self.start_project_list.append(&add_btn);
    }

    pub(super) fn sync_stats_and_tray(&self) {
        let (sidebar_account, dashboard, cache_line, account_line) = {
            let st = self.state.borrow();
            let active_context = st
                .active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
                .map(|s| (s.usage.context_used, s.usage.context_size))
                .filter(|(_, size)| *size > 0);

            let sessions: Vec<SessionSummaryItem> = st
                .session_order
                .iter()
                .filter_map(|id| st.sessions.get(id).cloned())
                .filter(|s| s.is_loaded)
                .collect();

            let cache_line = if st.lifetime_stats.total_tokens > 0 {
                let total_str = format_tokens(st.lifetime_stats.total_tokens);
                let line = match st.lifetime_stats.cache_hit_percent() {
                    Some(p) => i18n::tf(
                        "shell.tray.cache_and_tokens",
                        &[("pct", &format!("{p:.0}")), ("tokens", &total_str)],
                    ),
                    None => i18n::tf("shell.tray.tokens_only", &[("tokens", &total_str)]),
                };
                Some(line)
            } else {
                None
            };

            let account_line = {
                if st.account.display_name.is_none() && st.account.email.is_none() {
                    if let Some(tier) = &st.account.tier_name {
                        Some(i18n::tf("common.account.tier_label", &[("tier", tier)]))
                    } else {
                        Some(st.account.primary_label())
                    }
                } else {
                    let label = st.account.primary_label();
                    match &st.account.tier_name {
                        Some(tier) if !label.contains(tier.as_str()) => {
                            Some(format!("{label} · {tier}"))
                        }
                        _ => Some(label),
                    }
                }
            };

            let sidebar_account = SidebarAccountData {
                account: st.account.clone(),
                auth_required: st.auth_required,
                auth_methods: st.auth_methods.clone(),
                connection_summary: st.connection_summary.clone(),
                quota: st.quota.clone(),
            };
            let data = StatsDashboardData {
                account: st.account.clone(),
                quota: st.quota.clone(),
                quota_loading: st.quota_loading,
                quota_error: st.quota_error.clone(),
                run_stats: st.run_stats.clone(),
                lifetime_stats: st.lifetime_stats.clone(),
                active_context,
                sessions,
            };
            (sidebar_account, data, cache_line, account_line)
        };

        self.sidebar.set_account_data(sidebar_account);
        self.stats_window.update(dashboard.clone());

        if let Some(tray) = self.tray.borrow().as_ref() {
            tray.update(
                dashboard.quota.as_ref(),
                cache_line.as_deref(),
                account_line.as_deref(),
            );
        }
    }

    pub(super) fn open_stats_window(&self) {
        self.flush_stats_and_tray_now();
        self.stats_window.present();
        let needs_fetch = self
            .state
            .borrow()
            .last_quota_fetch
            .map(|t| t.elapsed() >= Duration::from_secs(30))
            .unwrap_or(true);
        if needs_fetch && !self.state.borrow().quota_loading {
            self.refresh_quota();
        }
    }

    pub(super) fn refresh_quota(&self) {
        let (proxy, use_mock, supports_agy_quota) = {
            let st = self.state.borrow();
            let supports = st.config.use_mock
                || st.config.settings.acp_profile == AcpProfileKind::Antigravity;
            (st.config.settings.proxy.clone(), st.config.use_mock, supports)
        };
        if !supports_agy_quota {
            {
                let mut st = self.state.borrow_mut();
                st.quota = None;
                st.quota_loading = false;
                st.quota_error = Some(i18n::t("shell.window.quotas_antigravity_only").to_string());
            }
            self.sync_stats_and_tray();
            return;
        }
        self.backend.fetch_quota(proxy, use_mock);
    }

    pub(super) fn reset_lifetime_stats(&self) {
        let stats_snap = {
            let mut st = self.state.borrow_mut();
            st.lifetime_stats = LifetimeStats::default();
            st.run_stats = LifetimeStats::default();
            st.lifetime_stats.snapshot_for_persist()
        };
        if let Some((path, bytes)) = stats_snap {
            self.backend.persist_file(path, bytes);
        }
        self.flush_stats_and_tray_now();
        self.show_toast(i18n::t("shell.toast.stats_reset"));
    }

    pub(super) fn add_or_select_workspace(&self, path: PathBuf, open_start_screen: bool) {
        let (norm_cwd, was_added, cwd_changed, old_draft, supports_list, ws_snap) = {
            let mut st = self.state.borrow_mut();
            let (norm, added) = st.workspaces.add_or_select_in_memory(path);
            let changed = st.cwd != norm;
            st.cwd = norm.clone();
            st.config.initial_cwd = norm.clone();
            let old_draft = if changed {
                st.draft_session.take().map(|d| d.session_id)
            } else {
                None
            };
            (
                norm,
                added,
                changed,
                old_draft,
                st.capabilities.supports_list(),
                st.workspaces.snapshot_for_persist(),
            )
        };
        if let Some((path, bytes)) = ws_snap {
            self.backend.persist_file(path, bytes);
        }

        if let Some(stale) = old_draft {
            self.backend.close_session(stale);
        }

        self.sync_projects_ui();
        if was_added {
            self.rebucket_sidebar_sessions();
            if supports_list {
                self.backend.list_sessions(Some(norm_cwd.clone()));
            }
        }

        if open_start_screen {
            self.show_new_chat_screen();
        } else if cwd_changed && self.state.borrow().active_session_id.is_none() {
            self.switch_composer_draft(composer_draft_key(None, &norm_cwd));
        }

        if cwd_changed {
            let (cached_git, cached_files, additional_dirs) = {
                let st = self.state.borrow();
                (
                    st.git_info_by_cwd.get(&norm_cwd).cloned(),
                    st.workspace_files
                        .get(&norm_cwd)
                        .cloned()
                        .unwrap_or_default(),
                    st.config.settings.additional_dirs.clone(),
                )
            };
            self.composer.set_cwd(norm_cwd.clone());
            self.preview_pane.set_workspace(&norm_cwd, &additional_dirs);
            self.preview_pane.set_workspace_files(&cached_files);
            self.composer.set_git_info(cached_git.as_ref());
            self.preview_pane.set_git_info(cached_git.as_ref());
            self.backend.detect_git_info(norm_cwd.clone());
            self.backend.scan_workspace_files(norm_cwd.clone());
            self.sync_composer_context_lists();
            self.prepare_draft_session_if_needed();
        }

        if was_added {
            let name = folder_display_name(&norm_cwd);
            self.show_toast(&i18n::tf("shell.toast.project_added", &[("name", &name)]));
        }
    }

    pub(super) fn remove_workspace(&self, path: PathBuf) {
        let norm = normalize_dir_path(&path);
        let (new_active, old_draft, ws_snap) = {
            let mut st = self.state.borrow_mut();
            if st.workspaces.workspaces.len() <= 1 {
                return;
            }
            let next = st.workspaces.remove_in_memory(&norm);
            st.composer_drafts.remove(&composer_draft_key(None, &norm));
            let mut old_draft = None;
            if st.cwd == norm
                && let Some(next_path) = &next
            {
                st.cwd = next_path.clone();
                st.config.initial_cwd = next_path.clone();
                old_draft = st.draft_session.take().map(|d| d.session_id);
            }
            (next, old_draft, st.workspaces.snapshot_for_persist())
        };
        if let Some((path, bytes)) = ws_snap {
            self.backend.persist_file(path, bytes);
        }

        if let Some(stale) = old_draft {
            self.backend.close_session(stale);
        }

        self.sync_projects_ui();
        self.rebucket_sidebar_sessions();

        if let Some(next_cwd) = new_active {
            if self.state.borrow().active_session_id.is_none() {
                self.switch_composer_draft(composer_draft_key(None, &next_cwd));
            }
            let (cached_git, cached_files, additional_dirs) = {
                let st = self.state.borrow();
                (
                    st.git_info_by_cwd.get(&next_cwd).cloned(),
                    st.workspace_files
                        .get(&next_cwd)
                        .cloned()
                        .unwrap_or_default(),
                    st.config.settings.additional_dirs.clone(),
                )
            };
            self.composer.set_cwd(next_cwd.clone());
            self.preview_pane.set_workspace(&next_cwd, &additional_dirs);
            self.preview_pane.set_workspace_files(&cached_files);
            self.composer.set_git_info(cached_git.as_ref());
            self.preview_pane.set_git_info(cached_git.as_ref());
            self.backend.detect_git_info(next_cwd.clone());
            self.backend.scan_workspace_files(next_cwd);
            self.sync_composer_context_lists();
            self.prepare_draft_session_if_needed();
        }
        let name = folder_display_name(&norm);
        self.show_toast(&i18n::tf("shell.toast.project_removed", &[("name", &name)]));
    }
}
