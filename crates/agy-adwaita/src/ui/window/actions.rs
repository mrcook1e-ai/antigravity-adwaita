use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
use crate::state::{
    AgyCliSettings, AppSettings, PreviewItem, PreviewObjectKind, compact_path, folder_display_name,
};
use crate::ui::chat_view::ChatView;
use crate::ui::palette::present_shortcuts_dialog;
use crate::ui::preferences::{
    PreferencesCallbacks, PreferencesPageTarget, present_preferences_dialog,
};
use crate::ui::sidebar::ProjectAction;

use super::{MainWindow, RECONNECT_BACKOFF_SECS};

impl MainWindow {
    pub(super) fn wire_actions(&self, app: &adw::Application) {
        self.wire_event_buses();

        let w = self.clone();
        self.back_to_parent_btn.connect_clicked(move |_| {
            let parent_id = {
                let st = w.state.borrow();
                st.active_session_id
                    .as_ref()
                    .and_then(|sid| st.sessions.get(sid))
                    .and_then(|s| s.parent_session_id.clone())
            };
            if let Some(pid) = parent_id {
                w.switch_to_session(&pid);
            }
        });

        // Start-screen project switcher popover
        let w = self.clone();
        self.start_project_btn.connect_clicked(move |_| {
            w.rebuild_start_project_popover();
            w.start_project_popover.popup();
        });

        let w = self.clone();
        self.usage_pill_btn
            .connect_clicked(move |_| w.open_stats_window());

        let w = self.clone();
        self.banner.connect_button_clicked(move |_| {
            w.reconnect_backend();
        });

        self.register_window_actions(app);

        let key_ctrl = gtk::EventControllerKey::new();
        let w = self.clone();
        key_ctrl.connect_key_pressed(move |_ctrl, key, _keycode, _mods| {
            if key == gdk::Key::Escape && w.composer.is_streaming() {
                w.cancel_active_session();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(key_ctrl);

        let w = self.clone();
        let close_prompt_open = Rc::new(Cell::new(false));
        self.window.connect_close_request(move |_| {
            if !w.state.borrow().shutting_down && w.preview_pane.has_dirty_tabs() {
                if !close_prompt_open.get() {
                    close_prompt_open.set(true);
                    w.confirm_close_window_with_dirty_tabs(Rc::clone(&close_prompt_open));
                }
                return glib::Propagation::Stop;
            }
            w.finalize_window_shutdown();
            glib::Propagation::Proceed
        });
    }

    pub(super) fn finalize_window_shutdown(&self) {
        self.state.borrow_mut().shutting_down = true;
        self.cancel_all_timers();
        self.persist_window_state();
        self.backend.shutdown();
        self.app.quit();
    }

    fn confirm_close_window_with_dirty_tabs(&self, prompt_open: Rc<Cell<bool>>) {
        let count = self.preview_pane.dirty_tab_ids().len();
        let dialog = adw::AlertDialog::builder()
            .heading(i18n::t("shell.dialog.unsaved_close.heading"))
            .body(i18n::tn("shell.dialog.unsaved_close.body", count))
            .build();
        dialog.add_response("cancel", i18n::t("shell.dialog.cancel"));
        dialog.add_response("discard", i18n::t("shell.dialog.discard"));
        dialog.add_response("save", i18n::t("shell.dialog.save_all"));
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");

        let w = self.clone();
        dialog.connect_response(None, move |_, resp| {
            prompt_open.set(false);
            match resp {
                "save" => {
                    if w.preview_pane.save_all_dirty_tabs() {
                        w.finalize_window_shutdown();
                    }
                }
                "discard" => {
                    w.finalize_window_shutdown();
                }
                _ => {}
            }
        });
        dialog.present(Some(&self.window));
    }

    fn register_window_actions(&self, app: &adw::Application) {
        let add_simple = |name: &str, cb: Box<dyn Fn(&Self)>| {
            let act = gio::SimpleAction::new(name, None);
            let w = self.clone();
            act.connect_activate(move |_, _| cb(&w));
            self.window.add_action(&act);
        };

        add_simple("new-chat", Box::new(|w| w.show_new_chat_screen()));
        add_simple(
            "toggle-sidebar",
            Box::new(|w| w.split_view.set_show_sidebar(!w.split_view.shows_sidebar())),
        );
        add_simple("focus-input", Box::new(|w| w.composer.focus_input()));
        add_simple("preferences", Box::new(|w| w.open_preferences()));
        add_simple("open-stats", Box::new(|w| w.open_stats_window()));
        add_simple(
            "toggle-preview",
            Box::new(|w| {
                w.right_split
                    .set_show_sidebar(!w.right_split.shows_sidebar());
            }),
        );
        add_simple(
            "toggle-terminal",
            Box::new(|w| {
                if !w.right_split.shows_sidebar() {
                    w.right_split.set_show_sidebar(true);
                    w.preview_toggle_btn.set_visible(true);
                    w.preview_pane.show_terminal_tab();
                } else {
                    w.preview_pane.toggle_terminal_drawer();
                }
            }),
        );
        add_simple(
            "close-preview-tab",
            Box::new(|w| {
                if w.right_split.shows_sidebar() && w.preview_pane.can_close_active_tab() {
                    w.preview_pane.close_active_tab();
                }
            }),
        );
        add_simple(
            "save-preview-tab",
            Box::new(|w| {
                if w.right_split.shows_sidebar() && w.preview_pane.can_save_active_tab() {
                    w.preview_pane.save_active_tab();
                }
            }),
        );
        add_simple(
            "find-in-preview",
            Box::new(|w| {
                if w.right_split.shows_sidebar() && w.preview_pane.can_search_active_tab() {
                    w.preview_pane.focus_active_search();
                }
            }),
        );
        add_simple("command-palette", Box::new(|w| w.open_command_palette()));
        add_simple("quick-open-file", Box::new(|w| w.open_quick_file_palette()));
        add_simple(
            "open-files-panel",
            Box::new(|w| {
                w.preview_toggle_btn.set_visible(true);
                w.right_split.set_show_sidebar(true);
                w.preview_pane.focus_files_filter();
            }),
        );
        add_simple(
            "focus-search",
            Box::new(|w| {
                w.split_view.set_show_sidebar(true);
                w.sidebar.focus_search();
            }),
        );
        add_simple(
            "show-shortcuts",
            Box::new(|w| present_shortcuts_dialog(&w.window)),
        );

        app.set_accels_for_action("win.new-chat", &["<Primary>n"]);
        app.set_accels_for_action("win.command-palette", &["<Primary>k"]);
        app.set_accels_for_action("win.quick-open-file", &["<Primary>p"]);
        app.set_accels_for_action("win.toggle-sidebar", &["<Primary>b"]);
        app.set_accels_for_action("win.toggle-preview", &["<Primary><Shift>i"]);
        app.set_accels_for_action("win.open-files-panel", &["<Primary><Shift>e"]);
        app.set_accels_for_action("win.toggle-terminal", &["<Primary>grave"]);
        app.set_accels_for_action("win.close-preview-tab", &["<Primary>w"]);
        app.set_accels_for_action("win.save-preview-tab", &["<Primary>s"]);
        app.set_accels_for_action("win.find-in-preview", &["<Primary>f"]);
        app.set_accels_for_action("win.focus-search", &["<Primary><Shift>f"]);
        app.set_accels_for_action("win.focus-input", &["<Primary>l"]);
        app.set_accels_for_action("win.preferences", &["<Primary>comma"]);
        app.set_accels_for_action("win.open-stats", &["<Primary><Shift>u"]);
        app.set_accels_for_action("win.show-shortcuts", &["<Primary>question", "F1"]);
    }

    pub(super) fn confirm_remove_workspace(&self, path: PathBuf) {
        let name = folder_display_name(&path);
        let dialog = adw::AlertDialog::builder()
            .heading(i18n::t("shell.dialog.remove_project.heading"))
            .body(i18n::tf(
                "shell.dialog.remove_project.body",
                &[("name", &name)],
            ))
            .build();
        dialog.add_response("cancel", i18n::t("shell.dialog.cancel"));
        dialog.add_response("remove", i18n::t("shell.dialog.remove"));
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let w = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp == "remove" {
                w.remove_workspace(path.clone());
            }
        });
        dialog.present(Some(&self.window));
    }

    pub(super) fn handle_project_action(&self, path: PathBuf, action: ProjectAction) {
        match action {
            ProjectAction::OpenExternal => {
                let file = gio::File::for_path(&path);
                gtk::FileLauncher::new(Some(&file)).launch(
                    Some(&self.window),
                    gio::Cancellable::NONE,
                    |_| {},
                );
            }
            ProjectAction::OpenFiles | ProjectAction::OpenTerminal => {
                // Make the project active (without leaving the current chat screen) so the
                // right workspace panel points at it, then reveal the requested module.
                self.add_or_select_workspace(path, false);
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                if action == ProjectAction::OpenFiles {
                    self.preview_pane.focus_files_filter();
                } else {
                    self.preview_pane.show_terminal_tab();
                }
            }
        }
    }

    pub(super) fn confirm_revert_git_file(&self, rel_path: String, untracked: bool) {
        let heading = if untracked {
            i18n::t("shell.dialog.revert_untracked.heading")
        } else {
            i18n::t("shell.dialog.revert_file.heading")
        };
        let body = if untracked {
            i18n::tf("shell.dialog.revert_untracked.body", &[("path", &rel_path)])
        } else {
            i18n::tf("shell.dialog.revert_file.body", &[("path", &rel_path)])
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .build();
        dialog.add_response("cancel", i18n::t("shell.dialog.cancel"));
        dialog.add_response(
            "revert",
            if untracked {
                i18n::t("shell.dialog.delete")
            } else {
                i18n::t("shell.dialog.revert")
            },
        );
        dialog.set_response_appearance("revert", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let w = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp == "revert" {
                let cwd = w.state.borrow().cwd.clone();
                w.backend
                    .revert_git_file(cwd, rel_path.clone(), untracked);
            }
        });
        dialog.present(Some(&self.window));
    }

    pub(super) fn open_folder_dialog(&self) {
        let dialog = gtk::FileDialog::builder()
            .title(i18n::t("shell.sidebar.add_project_tooltip"))
            .modal(true)
            .build();

        let current_dir = self.state.borrow().cwd.clone();
        let initial_file = gio::File::for_path(&current_dir);
        dialog.set_initial_folder(Some(&initial_file));

        let w = self.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |res| {
            if let Ok(file) = res
                && let Some(path) = file.path()
            {
                w.add_or_select_workspace(path, true);
            }
        });
    }

    pub(super) fn open_preferences(&self) {
        self.open_preferences_page(PreferencesPageTarget::Agent);
    }

    pub(super) fn open_preferences_page(&self, initial_page: PreferencesPageTarget) {
        let (settings, summary, hidden_count, cwd, available_update_ver) = {
            let st = self.state.borrow();
            (
                st.config.settings.clone(),
                st.connection_summary.clone(),
                st.workspaces.hidden_sessions.len(),
                st.cwd.clone(),
                st.available_update.as_ref().map(|u| u.version.clone()),
            )
        };
        let cli_settings = AgyCliSettings::load();

        let w_apply = self.clone();
        let w_live = self.clone();
        let w_restore = self.clone();
        let w_open = self.clone();
        let w_prev = self.clone();
        let w_mcp = self.clone();
        let w_plug = self.clone();
        let w_cust = self.clone();
        let w_toast = self.clone();
        let w_chk_upd = self.clone();
        let w_open_upd = self.clone();
        present_preferences_dialog(
            &self.window,
            settings,
            cli_settings,
            Some(cwd),
            hidden_count,
            available_update_ver,
            &summary,
            initial_page,
            PreferencesCallbacks {
                on_apply_connection: Box::new(move |new_settings, new_cli| {
                    w_apply.apply_connection_settings(new_settings, new_cli);
                }),
                on_live_settings_changed: Box::new(move |new_settings| {
                    w_live.apply_live_settings(new_settings);
                }),
                on_restore_hidden_sessions: Box::new(move || w_restore.restore_hidden_sessions()),
                on_open_file: Box::new(move |path| w_open.open_config_file(path)),
                on_preview_file: Box::new(move |path| {
                    let item = PreviewItem {
                        id: format!("file:{}", path.display()),
                        title: folder_display_name(&path),
                        subtitle: Some(compact_path(&path)),
                        icon_name: "agy-file-text-symbolic",
                        badge: path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|s| s.to_ascii_lowercase()),
                        kind: PreviewObjectKind::File { path },
                    };
                    w_prev.open_preview_item(item);
                }),
                on_toggle_mcp_cli: Box::new(move |name, enabled| {
                    w_mcp.backend.toggle_mcp_cli(name, enabled);
                }),
                on_toggle_plugin_cli: Box::new(move |name, enabled| {
                    w_plug.backend.toggle_plugin_cli(name, enabled);
                }),
                on_customizations_changed: Box::new(move || {
                    let w_ctx = w_cust.downgrade();
                    glib::idle_add_local_once(move || {
                        if let Some(w) = w_ctx.upgrade() {
                            w.refresh_composer_context_lists();
                        }
                    });
                }),
                on_check_updates: Box::new(move || w_chk_upd.check_for_updates(true)),
                on_open_update_dialog: Box::new(move || w_open_upd.open_update_dialog()),
                on_toast: Box::new(move |msg| w_toast.show_toast(&msg)),
            },
        );
    }

    fn apply_live_settings(&self, new_settings: AppSettings) {
        let (
            prev_tray,
            prev_poll,
            dirs_changed,
            chat_prefs_changed,
            views,
            save_res,
        ) = {
            let mut st = self.state.borrow_mut();
            let prev_tray = st.config.settings.show_tray_indicator;
            let prev_poll = st.config.settings.quota_poll;
            let dirs_changed =
                st.config.settings.additional_dirs != new_settings.additional_dirs;
            let chat_prefs_changed = st.config.settings.chat_width != new_settings.chat_width
                || st.config.settings.smooth_streaming != new_settings.smooth_streaming
                || st.config.settings.show_thinking != new_settings.show_thinking;
            let preserved_right_pane = st.config.settings.right_pane.clone();
            let preserved_win_w = st.config.settings.window_width;
            let preserved_win_h = st.config.settings.window_height;
            let preserved_win_max = st.config.settings.window_maximized;
            let preserved_last_sid = st.config.settings.last_active_session_id.clone();
            let preserved_skipped_upd = st.config.settings.skipped_update_version.clone();
            st.config.settings = new_settings.clone();
            st.config.settings.right_pane = preserved_right_pane;
            st.config.settings.window_width = preserved_win_w;
            st.config.settings.window_height = preserved_win_h;
            st.config.settings.window_maximized = preserved_win_max;
            st.config.settings.last_active_session_id = preserved_last_sid;
            st.config.settings.skipped_update_version = preserved_skipped_upd;
            let settings_snap = st.config.settings.snapshot_for_persist();
            let views: Vec<ChatView> = if chat_prefs_changed {
                st.chat_views.values().cloned().collect()
            } else {
                Vec::new()
            };
            (
                prev_tray,
                prev_poll,
                dirs_changed,
                chat_prefs_changed,
                views,
                settings_snap,
            )
        };
        if let Some((path, bytes)) = save_res {
            self.backend.persist_file(path, bytes);
        }

        self.composer.set_send_key(new_settings.send_key);
        self.code_line_numbers.set(new_settings.code_line_numbers);

        if dirs_changed {
            self.preview_pane
                .set_files_additional_dirs(&new_settings.additional_dirs);
        }

        if chat_prefs_changed {
            let max_px = new_settings.chat_width.max_pixels();
            self.start_project_clamp.set_maximum_size(max_px);
            self.todo_strip_clamp.set_maximum_size(max_px);
            self.composer.set_max_width(max_px);
            for view in views {
                view.apply_ui_prefs(
                    max_px,
                    new_settings.smooth_streaming,
                    new_settings.show_thinking,
                );
            }
        }

        if new_settings.show_tray_indicator != prev_tray {
            if new_settings.show_tray_indicator {
                self.start_tray_indicator();
                self.sync_stats_and_tray();
            } else {
                self.stop_tray_indicator();
            }
        }
        if new_settings.quota_poll != prev_poll {
            self.reschedule_quota_timer(new_settings.quota_poll.interval_secs());
        }
    }

    fn apply_connection_settings(&self, new_settings: AppSettings, new_cli: AgyCliSettings) {
        if let Err(err) = new_cli.save() {
            tracing::warn!(%err, "failed to save agy settings.json");
            self.show_toast(&i18n::tf(
                "shell.toast.save_cli_settings_err",
                &[("err", &err.to_string())],
            ));
        }
        self.apply_live_settings(new_settings);
        self.state.borrow_mut().config.use_mock = false;
        self.reconnect_backend();
        self.refresh_quota();
        self.show_toast(i18n::t("shell.toast.settings_saved_reconnecting"));
    }

    fn restore_hidden_sessions(&self) -> usize {
        let (restored, can_list, ws_snap) = {
            let mut st = self.state.borrow_mut();
            let restored = st.workspaces.clear_hidden_sessions_in_memory();
            let snap = if restored > 0 {
                st.workspaces.snapshot_for_persist()
            } else {
                None
            };
            (restored, st.connected && st.capabilities.supports_list(), snap)
        };
        if let Some((path, bytes)) = ws_snap {
            self.backend.persist_file(path, bytes);
        }
        if can_list {
            self.backend.list_sessions(None);
        }
        if restored > 0 {
            self.show_toast(&i18n::tn("shell.toast.restored_hidden_chats", restored));
        }
        restored
    }

    pub(super) fn open_config_file(&self, path: PathBuf) {
        if !path.exists() {
            if let Some(parent) = path.parent()
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                tracing::warn!(path = %parent.display(), %err, "failed to create config parent dir");
            }
            if let Err(err) = std::fs::write(&path, "{}\n") {
                tracing::warn!(path = %path.display(), %err, "failed to create default config file");
                self.show_toast(&i18n::tf(
                    "shell.toast.create_config_err",
                    &[("err", &err.to_string())],
                ));
                return;
            }
        }
        let file = gio::File::for_path(&path);
        gtk::FileLauncher::new(Some(&file)).launch(
            Some(&self.window),
            gio::Cancellable::NONE,
            |_| {},
        );
    }

    pub(super) fn persist_window_state(&self) {
        let maximized = self.window.is_maximized();
        let (width, height) = (self.window.width(), self.window.height());
        let right_layout = self.preview_pane.current_layout();
        let (settings_snap, workspaces_snap, stats_snap) = {
            let mut st = self.state.borrow_mut();
            st.config.settings.window_maximized = maximized;
            if !maximized && width >= 380 && height >= 380 {
                st.config.settings.window_width = Some(width);
                st.config.settings.window_height = Some(height);
            }
            let preserved_width = st.config.settings.right_pane.width_fraction_x1000;
            st.config.settings.right_pane = right_layout;
            st.config.settings.right_pane.width_fraction_x1000 = preserved_width;
            st.config.settings.last_active_session_id = st.active_session_id.clone();
            (
                st.config.settings.snapshot_for_persist(),
                st.workspaces.snapshot_for_persist(),
                st.lifetime_stats.snapshot_for_persist(),
            )
        };
        if let Some((path, bytes)) = settings_snap
            && let Err(err) = self.backend.persist_file_sync(&path, &bytes)
        {
            tracing::warn!(%err, "failed to persist window state");
        }
        if let Some((path, bytes)) = workspaces_snap
            && let Err(err) = self.backend.persist_file_sync(&path, &bytes)
        {
            tracing::warn!(%err, "failed to persist workspaces on shutdown");
        }
        if let Some((path, bytes)) = stats_snap
            && let Err(err) = self.backend.persist_file_sync(&path, &bytes)
        {
            tracing::warn!(%err, "failed to persist stats on shutdown");
        }
    }

    pub(super) fn cancel_reconnect_timer(&self) {
        if let Some(source_id) = self.reconnect_timer.borrow_mut().take() {
            source_id.remove();
        }
    }

    pub(super) fn schedule_auto_reconnect(&self, base_reason: &str) {
        let next_attempt = {
            let mut st = self.state.borrow_mut();
            if st.shutting_down || st.config.use_mock {
                return;
            }
            let idx = st.reconnect_attempts as usize;
            if idx < RECONNECT_BACKOFF_SECS.len() {
                st.reconnect_attempts += 1;
                Some((
                    RECONNECT_BACKOFF_SECS[idx],
                    st.reconnect_attempts,
                    RECONNECT_BACKOFF_SECS.len(),
                ))
            } else {
                None
            }
        };

        self.cancel_reconnect_timer();

        match next_attempt {
            Some((delay_secs, attempt, max_attempts)) => {
                self.banner.set_title(&i18n::tf(
                    "shell.banner.reconnecting",
                    &[
                        ("reason", base_reason),
                        ("secs", &delay_secs.to_string()),
                        ("attempt", &attempt.to_string()),
                        ("max", &max_attempts.to_string()),
                    ],
                ));
                self.banner
                    .set_button_label(Some(i18n::t("shell.banner.reconnect_now")));
                let w_weak = self.downgrade();
                let win_weak = self.window.downgrade();
                let id = glib::timeout_add_local_once(Duration::from_secs(delay_secs), move || {
                    let (Some(_win), Some(w)) = (win_weak.upgrade(), w_weak.upgrade()) else {
                        return;
                    };
                    *w.reconnect_timer.borrow_mut() = None;
                    let cfg = {
                        let st = w.state.borrow();
                        if st.shutting_down || st.connected {
                            return;
                        }
                        st.config.clone()
                    };
                    w.backend.connect(cfg);
                });
                *self.reconnect_timer.borrow_mut() = Some(id);
            }
            None => {
                self.banner.set_title(&i18n::tf(
                    "shell.banner.reconnect_stopped",
                    &[("reason", base_reason)],
                ));
                self.banner
                    .set_button_label(Some(i18n::t("shell.banner.reconnect")));
            }
        }
    }

    pub(super) fn reconnect_backend(&self) {
        self.cancel_reconnect_timer();
        let cfg = {
            let mut st = self.state.borrow_mut();
            st.reconnect_attempts = 0;
            st.config.clone()
        };
        self.banner
            .set_button_label(Some(i18n::t("shell.banner.reconnect")));
        self.backend.connect(cfg);
    }
}
