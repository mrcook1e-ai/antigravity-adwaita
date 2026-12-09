use std::path::PathBuf;
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{
    AgyCliSettings, AppSettings, ComposerAttachment, PreviewItem, PreviewObjectKind, compact_path,
    folder_display_name,
};
use crate::ui::chat_view::ChatView;
use crate::ui::sidebar::{ConnectionState, ProjectAction};
use crate::ui::palette::{
    PaletteAction, PaletteItem, present_command_palette, present_file_palette,
    present_shortcuts_dialog,
};
use crate::ui::preview_pane::file_tree::{
    GitStatusIndex, icon_name_for_path, resolve_workspace_roots,
};
use crate::ui::preferences::{
    PreferencesCallbacks, PreferencesPageTarget, present_preferences_dialog,
};

use super::{MainWindow, RECONNECT_BACKOFF_SECS};

impl MainWindow {
    pub(super) fn wire_actions(&self, app: &adw::Application) {
        let w = self.clone();
        self.composer
            .connect_send(move |submission| w.submit_user_prompt(submission));

        let w = self.clone();
        self.composer
            .connect_toast(move |msg| w.show_toast(&msg));

        let w = self.clone();
        self.composer
            .connect_cancel(move || w.cancel_active_session());

        let w = self.clone();
        self.composer
            .connect_config_changed(move |cfg_id, val| w.on_config_option_selected(cfg_id, val));

        let w = self.clone();
        self.composer
            .connect_mode_changed(move |mode_id| w.on_mode_selected(mode_id));

        let w = self.clone();
        self.composer
            .connect_branch_changed(move |branch| w.on_git_branch_selected(branch));

        let w = self.clone();
        self.composer
            .connect_create_branch(move |branch| w.on_git_create_branch(branch));

        let w = self.clone();
        self.composer
            .connect_select_worktree(move |path| w.add_or_select_workspace(path, false));

        let w = self.clone();
        self.composer
            .connect_create_worktree(move |branch| w.on_git_create_worktree(branch));

        let w = self.clone();
        self.composer.connect_open_git_panel(move || {
            w.preview_pane.show_git_tab();
            w.preview_toggle_btn.set_visible(true);
            w.right_split.set_show_sidebar(true);
            let cwd = w.state.borrow().cwd.clone();
            w.backend.detect_git_info(cwd);
        });

        let w = self.clone();
        self.preview_pane.connect_refresh_git(move || {
            let cwd = w.state.borrow().cwd.clone();
            w.backend.detect_git_info(cwd);
        });

        let w = self.clone();
        self.preview_pane
            .connect_open_git_change(move |rel_path, untracked| {
                let cwd = w.state.borrow().cwd.clone();
                w.backend.load_git_diff(cwd, rel_path, untracked);
            });

        let w = self.clone();
        self.preview_pane
            .connect_stage_git_change(move |rel_path, stage| {
                let cwd = w.state.borrow().cwd.clone();
                w.backend.toggle_git_stage(cwd, rel_path, stage);
            });

        let w = self.clone();
        self.preview_pane
            .connect_revert_git_change(move |rel_path, untracked| {
                w.confirm_revert_git_file(rel_path, untracked);
            });

        let w = self.clone();
        self.preview_pane.connect_attach_git_diff(move || {
            let cwd = w.state.borrow().cwd.clone();
            let label = format!("git-diff ({})", folder_display_name(&cwd));
            w.composer
                .add_attachment(ComposerAttachment::GitDiff { cwd, label });
            w.show_toast("git diff прикреплён к сообщению");
        });

        let w = self.clone();
        self.preview_pane.connect_run_terminal(move |cmd| {
            let cwd = w.state.borrow().cwd.clone();
            w.backend.run_pane_terminal_command(cwd, cmd);
        });

        let w = self.clone();
        self.preview_pane
            .connect_attach_terminal_output(move |cmd, out| {
                w.composer.add_attachment(ComposerAttachment::ShellOutput {
                    command: cmd,
                    output: out,
                });
                w.show_toast("Вывод терминала прикреплён к сообщению");
            });

        let w = self.clone();
        self.preview_pane
            .connect_open_workspace_file(move |path| {
                w.open_local_file_preview(path);
            });

        let w = self.clone();
        self.preview_pane.connect_mention_path(move |path| {
            if path.is_dir() {
                w.composer.insert_dir_mention(&path);
                w.show_toast(&format!(
                    "Папка добавлена в запрос: {}",
                    folder_display_name(&path)
                ));
            } else if path.is_file() {
                w.composer.attach_path(&path);
                w.composer.focus_input();
                w.show_toast(&format!(
                    "Файл добавлен в контекст: {}",
                    folder_display_name(&path)
                ));
            }
        });

        let w = self.clone();
        self.preview_pane
            .connect_workspace_fs_changed(move |structural| {
                let cwd = w.state.borrow().cwd.clone();
                w.backend.detect_git_info(cwd.clone());
                if structural {
                    w.backend.scan_workspace_files(cwd);
                }
            });

        let w = self.clone();
        self.preview_pane
            .connect_open_subagent(move |child_sid, role| {
                let (parent_sid, cwd) = {
                    let st = w.state.borrow();
                    (
                        st.active_session_id.clone().unwrap_or_default(),
                        st.cwd.clone(),
                    )
                };
                w.open_subagent_session(child_sid, parent_sid, role, cwd);
            });

        let w = self.clone();
        self.preview_pane.connect_layout_changed(move |layout| {
            let mut st = w.state.borrow_mut();
            let preserved_width = st.config.settings.right_pane.width_fraction_x1000;
            st.config.settings.right_pane = layout;
            st.config.settings.right_pane.width_fraction_x1000 = preserved_width;
            let _ = st.config.settings.save();
        });

        let w = self.clone();
        self.preview_pane
            .connect_resize_drag(move |delta_x, drag_end| {
                if delta_x.abs() > 0.1 {
                    let win_w = f64::from(w.window.width().max(400));
                    let cur_frac = w.right_split.sidebar_width_fraction();
                    let next_frac = (cur_frac - delta_x / win_w).clamp(0.20, 0.72);
                    w.right_split.set_sidebar_width_fraction(next_frac);
                }
                if drag_end {
                    let frac_x1000 =
                        (w.right_split.sidebar_width_fraction() * 1000.0).round() as u16;
                    let mut st = w.state.borrow_mut();
                    st.config.settings.right_pane.width_fraction_x1000 = frac_x1000.clamp(200, 720);
                    let _ = st.config.settings.save();
                }
            });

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

        // Sidebar signals
        let w = self.clone();
        self.sidebar
            .connect_select(move |sid| w.switch_to_session(&sid));

        let w = self.clone();
        self.sidebar
            .connect_close(move |sid| w.close_session_by_id(&sid));

        let w = self.clone();
        self.sidebar
            .connect_pin(move |sid| w.toggle_pin_session(&sid));

        let w = self.clone();
        self.sidebar
            .connect_rename(move |sid| w.present_rename_session_dialog(&sid));

        let w = self.clone();
        self.sidebar
            .connect_fork(move |sid| w.fork_session_by_id(&sid));

        let w = self.clone();
        self.sidebar
            .connect_dismiss_inbox(move |sid| w.dismiss_inbox_session(&sid));

        let w = self.clone();
        self.sidebar
            .connect_dismiss_all_inbox(move || w.dismiss_all_inbox());

        let w = self.clone();
        self.sidebar.connect_select_project(move |path| {
            w.add_or_select_workspace(path, true);
        });

        let w = self.clone();
        self.sidebar.connect_new_chat_in_project(move |path| {
            w.add_or_select_workspace(path, true);
        });

        let w = self.clone();
        self.sidebar
            .connect_remove_project(move |path| w.confirm_remove_workspace(path));

        let w = self.clone();
        self.sidebar
            .connect_project_action(move |path, action| w.handle_project_action(path, action));

        let w = self.clone();
        self.sidebar.connect_status_clicked(move |state| match state {
            ConnectionState::Error | ConnectionState::Disconnected => w.reconnect_backend(),
            ConnectionState::Connected => w.open_preferences(),
            ConnectionState::Connecting => {}
        });

        let w = self.clone();
        self.sidebar
            .connect_toggle_collapse(move |path, collapsed| {
                w.state.borrow_mut().workspaces.set_collapsed(&path, collapsed);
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

        let new_chat = gio::SimpleAction::new("new-chat", None);
        let w = self.clone();
        new_chat.connect_activate(move |_, _| w.show_new_chat_screen());
        self.window.add_action(&new_chat);

        let toggle_sb = gio::SimpleAction::new("toggle-sidebar", None);
        let sv = self.split_view.clone();
        toggle_sb.connect_activate(move |_, _| {
            sv.set_show_sidebar(!sv.shows_sidebar());
        });
        self.window.add_action(&toggle_sb);

        let focus_input = gio::SimpleAction::new("focus-input", None);
        let w = self.clone();
        focus_input.connect_activate(move |_, _| w.composer.focus_input());
        self.window.add_action(&focus_input);

        let prefs_act = gio::SimpleAction::new("preferences", None);
        let w = self.clone();
        prefs_act.connect_activate(move |_, _| w.open_preferences());
        self.window.add_action(&prefs_act);

        let stats_act = gio::SimpleAction::new("open-stats", None);
        let w = self.clone();
        stats_act.connect_activate(move |_, _| w.open_stats_window());
        self.window.add_action(&stats_act);

        let toggle_prev = gio::SimpleAction::new("toggle-preview", None);
        let rsv = self.right_split.clone();
        toggle_prev.connect_activate(move |_, _| {
            rsv.set_show_sidebar(!rsv.shows_sidebar());
        });
        self.window.add_action(&toggle_prev);

        let toggle_term = gio::SimpleAction::new("toggle-terminal", None);
        let w = self.clone();
        toggle_term.connect_activate(move |_, _| {
            if !w.right_split.shows_sidebar() {
                w.right_split.set_show_sidebar(true);
                w.preview_toggle_btn.set_visible(true);
                w.preview_pane.show_terminal_tab();
            } else {
                w.preview_pane.toggle_terminal_drawer();
            }
        });
        self.window.add_action(&toggle_term);

        let close_prev_tab = gio::SimpleAction::new("close-preview-tab", None);
        let w = self.clone();
        close_prev_tab.connect_activate(move |_, _| {
            if w.right_split.shows_sidebar() && w.preview_pane.can_close_active_tab() {
                w.preview_pane.close_active_tab();
            }
        });
        self.window.add_action(&close_prev_tab);

        let cmd_palette = gio::SimpleAction::new("command-palette", None);
        let w = self.clone();
        cmd_palette.connect_activate(move |_, _| w.open_command_palette());
        self.window.add_action(&cmd_palette);

        let quick_open = gio::SimpleAction::new("quick-open-file", None);
        let w = self.clone();
        quick_open.connect_activate(move |_, _| w.open_quick_file_palette());
        self.window.add_action(&quick_open);

        let open_files = gio::SimpleAction::new("open-files-panel", None);
        let w = self.clone();
        open_files.connect_activate(move |_, _| {
            w.preview_toggle_btn.set_visible(true);
            w.right_split.set_show_sidebar(true);
            w.preview_pane.focus_files_filter();
        });
        self.window.add_action(&open_files);

        let focus_search = gio::SimpleAction::new("focus-search", None);
        let w = self.clone();
        focus_search.connect_activate(move |_, _| {
            w.split_view.set_show_sidebar(true);
            w.sidebar.focus_search();
        });
        self.window.add_action(&focus_search);

        let shortcuts_act = gio::SimpleAction::new("show-shortcuts", None);
        let w = self.clone();
        shortcuts_act.connect_activate(move |_, _| present_shortcuts_dialog(&w.window));
        self.window.add_action(&shortcuts_act);

        app.set_accels_for_action("win.new-chat", &["<Primary>n"]);
        app.set_accels_for_action("win.command-palette", &["<Primary>k"]);
        app.set_accels_for_action("win.quick-open-file", &["<Primary>p"]);
        app.set_accels_for_action("win.toggle-sidebar", &["<Primary>b"]);
        app.set_accels_for_action("win.toggle-preview", &["<Primary><Shift>i"]);
        app.set_accels_for_action("win.open-files-panel", &["<Primary><Shift>e"]);
        app.set_accels_for_action("win.toggle-terminal", &["<Primary>grave"]);
        app.set_accels_for_action("win.close-preview-tab", &["<Primary>w"]);
        app.set_accels_for_action("win.focus-search", &["<Primary><Shift>f"]);
        app.set_accels_for_action("win.focus-input", &["<Primary>l"]);
        app.set_accels_for_action("win.preferences", &["<Primary>comma"]);
        app.set_accels_for_action("win.open-stats", &["<Primary><Shift>u"]);
        app.set_accels_for_action("win.show-shortcuts", &["<Primary>question", "F1"]);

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
        self.window.connect_close_request(move |_| {
            w.state.borrow_mut().shutting_down = true;
            w.cancel_reconnect_timer();
            w.persist_window_state();
            w.backend.shutdown();
            w.app.quit();
            glib::Propagation::Proceed
        });
    }

    fn open_command_palette(&self) {
        let mut items = vec![
            PaletteItem {
                title: "Новый чат".into(),
                subtitle: "Перейти на стартовый экран".into(),
                icon_name: "list-add-symbolic",
                shortcut: Some("Ctrl+N"),
                action: PaletteAction::NewChat,
            },
            PaletteItem {
                title: "Ответвить текущий чат (Fork)".into(),
                subtitle: "Создать дочернюю ветку диалога по ACP".into(),
                icon_name: "edit-copy-symbolic",
                shortcut: None,
                action: PaletteAction::ForkActive,
            },
            PaletteItem {
                title: "Переключить боковую панель".into(),
                subtitle: "Показать или скрыть список проектов и чатов".into(),
                icon_name: "sidebar-show-symbolic",
                shortcut: Some("Ctrl+B"),
                action: PaletteAction::ToggleSidebar,
            },
            PaletteItem {
                title: "Панель предпросмотра и инспектор".into(),
                subtitle: "Показать или скрыть правую панель".into(),
                icon_name: "sidebar-show-right-symbolic",
                shortcut: Some("Ctrl+Shift+I"),
                action: PaletteAction::TogglePreview,
            },
            PaletteItem {
                title: "Открыть файлы проекта".into(),
                subtitle: "Дерево директорий в правой панели".into(),
                icon_name: "agy-files-symbolic",
                shortcut: Some("Ctrl+Shift+E"),
                action: PaletteAction::OpenFilesTab,
            },
            PaletteItem {
                title: "Открыть изменения Git".into(),
                subtitle: "Показать статус репозитория и diff файлов".into(),
                icon_name: "agy-git-branch-symbolic",
                shortcut: None,
                action: PaletteAction::OpenGit,
            },
            PaletteItem {
                title: "Открыть план задач и субагентов".into(),
                subtitle: "Вкладка «Агент» в правой панели".into(),
                icon_name: "agy-subagent-symbolic",
                shortcut: None,
                action: PaletteAction::OpenAgentTab,
            },
            PaletteItem {
                title: "Открыть терминал проекта".into(),
                subtitle: "Нижняя панель терминала".into(),
                icon_name: "agy-terminal-symbolic",
                shortcut: Some("Ctrl+`"),
                action: PaletteAction::OpenTerminalTab,
            },
            PaletteItem {
                title: "Поиск по чатам".into(),
                subtitle: "Фильтрация сессий в сайдбаре".into(),
                icon_name: "system-search-symbolic",
                shortcut: Some("Ctrl+Shift+F"),
                action: PaletteAction::FocusSidebarSearch,
            },
            PaletteItem {
                title: "Лимиты аккаунта и статистика".into(),
                subtitle: "Квоты моделей, кэш и расход токенов".into(),
                icon_name: "power-profile-performance-symbolic",
                shortcut: Some("Ctrl+Shift+U"),
                action: PaletteAction::OpenStats,
            },
            PaletteItem {
                title: "Настройки".into(),
                subtitle: "Профиль ACP, прокси, песочница, тема и MCP".into(),
                icon_name: "emblem-system-symbolic",
                shortcut: Some("Ctrl+,"),
                action: PaletteAction::OpenPreferences,
            },
            PaletteItem {
                title: "Переподключить ACP".into(),
                subtitle: "Перезапустить процесс агента".into(),
                icon_name: "view-refresh-symbolic",
                shortcut: None,
                action: PaletteAction::ReconnectAcp,
            },
        ];

        {
            let st = self.state.borrow();
            for ws in &st.workspaces.workspaces {
                items.push(PaletteItem {
                    title: format!("Проект: {}", folder_display_name(&ws.path)),
                    subtitle: compact_path(&ws.path),
                    icon_name: "folder-symbolic",
                    shortcut: None,
                    action: PaletteAction::SelectProject(ws.path.clone()),
                });
            }
            for sid in &st.session_order {
                if let Some(s) = st.sessions.get(sid) {
                    items.push(PaletteItem {
                        title: s.title.clone(),
                        subtitle: format!("Чат · {}", compact_path(&s.cwd)),
                        icon_name: "chat-message-new-symbolic",
                        shortcut: None,
                        action: PaletteAction::SwitchSession(s.session_id.clone()),
                    });
                }
            }
        }

        items.extend(self.build_workspace_file_palette_items());

        let w = self.clone();
        present_command_palette(&self.window, items, move |action| {
            w.dispatch_palette_action(action);
        });
    }

    fn open_quick_file_palette(&self) {
        let items = self.build_workspace_file_palette_items();
        if items.is_empty() {
            let cwd = self.state.borrow().cwd.clone();
            self.backend.scan_workspace_files(cwd);
            self.show_toast("Индексирование файлов проекта…");
            return;
        }
        let w = self.clone();
        present_file_palette(&self.window, items, move |action| {
            w.dispatch_palette_action(action);
        });
    }

    fn build_workspace_file_palette_items(&self) -> Vec<PaletteItem> {
        let (cwd, files, git_info, additional_dirs) = {
            let st = self.state.borrow();
            (
                st.cwd.clone(),
                st.workspace_files.get(&st.cwd).cloned().unwrap_or_default(),
                st.git_info_by_cwd.get(&st.cwd).cloned(),
                st.config.settings.additional_dirs.clone(),
            )
        };
        let git_idx = GitStatusIndex::from_git_info(git_info.as_ref());
        let mut out = Vec::with_capacity(files.len());

        for rel in &files {
            let full = cwd.join(rel);
            let name = folder_display_name(&full);
            let parent = std::path::Path::new(rel)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(|p| format!("Файл · {p}"))
                .unwrap_or_else(|| format!("Файл · {}", folder_display_name(&cwd)));
            let badge = git_idx.badge_for(&full, false).map(|b| b.letter());
            out.push(PaletteItem {
                title: name,
                subtitle: parent,
                icon_name: icon_name_for_path(&full, false, false, false),
                shortcut: badge,
                action: PaletteAction::OpenFile(full),
            });
        }

        // Also include top-level / shallow files from configured `additionalDirectories`
        let roots = resolve_workspace_roots(&cwd, &additional_dirs);
        for extra in roots.into_iter().filter(|r| r.is_additional) {
            let extra_files = crate::ui::preview_pane::file_tree::read_directory_entries(
                &extra.path,
                &git_idx,
                false,
            );
            for entry in extra_files.into_iter().filter(|e| !e.is_dir) {
                out.push(PaletteItem {
                    title: entry.name,
                    subtitle: format!("Доп. папка · {}", extra.label),
                    icon_name: icon_name_for_path(&entry.path, false, false, false),
                    shortcut: entry.git_badge.map(|b| b.letter()),
                    action: PaletteAction::OpenFile(entry.path),
                });
            }
        }
        out
    }

    fn dispatch_palette_action(&self, action: PaletteAction) {
        match action {
            PaletteAction::NewChat => self.show_new_chat_screen(),
            PaletteAction::ForkActive => {
                if let Some(sid) = self.state.borrow().active_session_id.clone() {
                    self.fork_session_by_id(&sid);
                } else {
                    self.show_toast("Нет активного чата для /fork");
                }
            }
            PaletteAction::ToggleSidebar => {
                self.split_view
                    .set_show_sidebar(!self.split_view.shows_sidebar());
            }
            PaletteAction::TogglePreview => {
                self.right_split
                    .set_show_sidebar(!self.right_split.shows_sidebar());
            }
            PaletteAction::OpenFilesTab => {
                self.preview_pane.show_files_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                self.preview_pane.focus_files_filter();
            }
            PaletteAction::OpenFile(path) => {
                if path.is_file() {
                    self.open_local_file_preview(path);
                } else {
                    self.show_toast("Файл не найден на диске");
                }
            }
            PaletteAction::OpenGit => {
                self.preview_pane.show_git_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                let cwd = self.state.borrow().cwd.clone();
                self.backend.detect_git_info(cwd);
            }
            PaletteAction::OpenAgentTab => {
                self.preview_pane.show_agent_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
            }
            PaletteAction::OpenTerminalTab => {
                self.preview_pane.show_terminal_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
            }
            PaletteAction::OpenPreferences => self.open_preferences(),
            PaletteAction::OpenStats => self.open_stats_window(),
            PaletteAction::ReconnectAcp => self.reconnect_backend(),
            PaletteAction::FocusSidebarSearch => {
                self.split_view.set_show_sidebar(true);
                self.sidebar.focus_search();
            }
            PaletteAction::SwitchSession(sid) => self.switch_to_session(&sid),
            PaletteAction::SelectProject(path) => self.add_or_select_workspace(path, true),
        }
    }

    fn confirm_remove_workspace(&self, path: PathBuf) {
        let name = folder_display_name(&path);
        let dialog = adw::AlertDialog::builder()
            .heading("Убрать проект из списка?")
            .body(format!(
                "«{name}» пропадёт из боковой панели. Папка на диске и история чатов не удаляются — проект можно добавить снова."
            ))
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("remove", "Убрать");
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

    fn handle_project_action(&self, path: PathBuf, action: ProjectAction) {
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

    fn confirm_revert_git_file(&self, rel_path: String, untracked: bool) {
        let heading = if untracked {
            "Удалить неотслеживаемый файл?"
        } else {
            "Отменить изменения в файле?"
        };
        let body = if untracked {
            format!("Файл «{rel_path}» будет безвозвратно удалён с диска.")
        } else {
            format!("Все незафиксированные изменения в «{rel_path}» будут потеряны.")
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("revert", if untracked { "Удалить" } else { "Отменить" });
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
            .title("Добавить папку проекта")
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
        let (settings, summary, hidden_count, cwd) = {
            let st = self.state.borrow();
            (
                st.config.settings.clone(),
                st.connection_summary.clone(),
                st.workspaces.hidden_sessions.len(),
                st.cwd.clone(),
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
        let w_toast = self.clone();
        present_preferences_dialog(
            &self.window,
            settings,
            cli_settings,
            Some(cwd),
            hidden_count,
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
                        icon_name: "text-x-generic-symbolic",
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
                on_toast: Box::new(move |msg| w_toast.show_toast(&msg)),
            },
        );
    }

    fn apply_live_settings(&self, new_settings: AppSettings) {
        let (prev_tray, prev_poll, views) = {
            let mut st = self.state.borrow_mut();
            let prev_tray = st.config.settings.show_tray_indicator;
            let prev_poll = st.config.settings.quota_poll;
            let preserved_right_pane = st.config.settings.right_pane.clone();
            let preserved_win_w = st.config.settings.window_width;
            let preserved_win_h = st.config.settings.window_height;
            let preserved_win_max = st.config.settings.window_maximized;
            let preserved_last_sid = st.config.settings.last_active_session_id.clone();
            st.config.settings = new_settings.clone();
            st.config.settings.right_pane = preserved_right_pane;
            st.config.settings.window_width = preserved_win_w;
            st.config.settings.window_height = preserved_win_h;
            st.config.settings.window_maximized = preserved_win_max;
            st.config.settings.last_active_session_id = preserved_last_sid;
            let _ = st.config.settings.save();
            let views: Vec<ChatView> = st.chat_views.values().cloned().collect();
            (prev_tray, prev_poll, views)
        };

        let max_px = new_settings.chat_width.max_pixels();
        self.start_project_clamp.set_maximum_size(max_px);
        self.todo_strip_clamp.set_maximum_size(max_px);
        self.composer.set_max_width(max_px);
        self.composer.set_send_key(new_settings.send_key);
        self.code_line_numbers.set(new_settings.code_line_numbers);
        self.preview_pane
            .set_files_additional_dirs(&new_settings.additional_dirs);

        for view in views {
            view.apply_ui_prefs(
                max_px,
                new_settings.smooth_streaming,
                new_settings.show_thinking,
            );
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
            self.show_toast(&format!("Не удалось сохранить settings.json: {err}"));
        }
        self.apply_live_settings(new_settings);
        self.state.borrow_mut().config.use_mock = false;
        self.reconnect_backend();
        self.refresh_quota();
        self.show_toast("Настройки сохранены — переподключение ACP…");
    }

    fn restore_hidden_sessions(&self) -> usize {
        let (restored, can_list) = {
            let mut st = self.state.borrow_mut();
            let restored = st.workspaces.clear_hidden_sessions();
            (restored, st.connected && st.capabilities.supports_list())
        };
        if can_list {
            self.backend.list_sessions(None);
        }
        if restored > 0 {
            self.show_toast(&format!("Восстановлено скрытых чатов: {restored}"));
        }
        restored
    }

    pub(super) fn open_config_file(&self, path: PathBuf) {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, "{}\n");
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
        let _ = st.config.settings.save();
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
                self.banner.set_title(&format!(
                    "{base_reason} · Повтор через {delay_secs}с ({attempt}/{max_attempts})"
                ));
                self.banner.set_button_label(Some("Переподключить сейчас"));
                let w = self.clone();
                let win_weak = self.window.downgrade();
                let id = glib::timeout_add_local_once(Duration::from_secs(delay_secs), move || {
                    *w.reconnect_timer.borrow_mut() = None;
                    if win_weak.upgrade().is_none() {
                        return;
                    }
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
                self.banner
                    .set_title(&format!("{base_reason} · Автопереподключение остановлено"));
                self.banner.set_button_label(Some("Переподключить"));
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
        self.banner.set_button_label(Some("Переподключить"));
        self.backend.connect(cfg);
    }
}
