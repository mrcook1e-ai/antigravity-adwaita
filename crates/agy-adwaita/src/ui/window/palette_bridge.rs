use gtk::prelude::*;
use gtk4 as gtk;

use crate::state::{compact_path, folder_display_name};
use crate::ui::palette::{
    PaletteAction, PaletteItem, present_command_palette, present_file_palette,
};
use crate::ui::preview_pane::file_tree::{
    GitStatusIndex, icon_name_for_path, read_directory_entries, resolve_workspace_roots,
};

use super::MainWindow;

impl MainWindow {
    pub(super) fn open_command_palette(&self) {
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
                subtitle: "Нижняя панель терминала и фоновые dev-серверы".into(),
                icon_name: "agy-terminal-symbolic",
                shortcut: Some("Ctrl+`"),
                action: PaletteAction::OpenTerminalTab,
            },
            PaletteItem {
                title: "Открыть Web Preview (localhost)".into(),
                subtitle: "Изолированный браузерный просмотр с консолью и скриншотами".into(),
                icon_name: "web-browser-symbolic",
                shortcut: None,
                action: PaletteAction::OpenWebPreview,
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

    pub(super) fn open_quick_file_palette(&self) {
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

    pub(super) fn build_workspace_file_palette_items(&self) -> Vec<PaletteItem> {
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
            let extra_files = read_directory_entries(&extra.path, &git_idx, false);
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

    pub(super) fn dispatch_palette_action(&self, action: PaletteAction) {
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
                self.backend.detect_git_info(cwd.clone());
                self.backend.load_git_stashes(cwd);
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
            PaletteAction::OpenWebPreview => {
                self.preview_pane.open_web_preview_url("http://localhost:3000");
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
}
