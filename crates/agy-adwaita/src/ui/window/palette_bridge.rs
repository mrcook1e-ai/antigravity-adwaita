use gtk::prelude::*;
use gtk4 as gtk;

use crate::i18n;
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
                title: i18n::t("shell.palette.action.new_chat_title").into(),
                subtitle: i18n::t("shell.palette.action.new_chat_sub").into(),
                icon_name: "agy-plus-symbolic",
                shortcut: Some("Ctrl+N"),
                action: PaletteAction::NewChat,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.fork_title").into(),
                subtitle: i18n::t("shell.palette.action.fork_sub").into(),
                icon_name: "agy-copy-symbolic",
                shortcut: None,
                action: PaletteAction::ForkActive,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.toggle_sidebar_title").into(),
                subtitle: i18n::t("shell.palette.action.toggle_sidebar_sub").into(),
                icon_name: "agy-sidebar-left-symbolic",
                shortcut: Some("Ctrl+B"),
                action: PaletteAction::ToggleSidebar,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.toggle_preview_title").into(),
                subtitle: i18n::t("shell.palette.action.toggle_preview_sub").into(),
                icon_name: "agy-sidebar-right-symbolic",
                shortcut: Some("Ctrl+Shift+I"),
                action: PaletteAction::TogglePreview,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.files_title").into(),
                subtitle: i18n::t("shell.palette.action.files_sub").into(),
                icon_name: "agy-files-symbolic",
                shortcut: Some("Ctrl+Shift+E"),
                action: PaletteAction::OpenFilesTab,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.git_title").into(),
                subtitle: i18n::t("shell.palette.action.git_sub").into(),
                icon_name: "agy-git-branch-symbolic",
                shortcut: None,
                action: PaletteAction::OpenGit,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.agent_title").into(),
                subtitle: i18n::t("shell.palette.action.agent_sub").into(),
                icon_name: "agy-subagent-symbolic",
                shortcut: None,
                action: PaletteAction::OpenAgentTab,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.terminal_title").into(),
                subtitle: i18n::t("shell.palette.action.terminal_sub").into(),
                icon_name: "agy-terminal-symbolic",
                shortcut: Some("Ctrl+`"),
                action: PaletteAction::OpenTerminalTab,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.web_title").into(),
                subtitle: i18n::t("shell.palette.action.web_sub").into(),
                icon_name: "agy-world-symbolic",
                shortcut: None,
                action: PaletteAction::OpenWebPreview,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.search_title").into(),
                subtitle: i18n::t("shell.palette.action.search_sub").into(),
                icon_name: "agy-search-symbolic",
                shortcut: Some("Ctrl+Shift+F"),
                action: PaletteAction::FocusSidebarSearch,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.stats_title").into(),
                subtitle: i18n::t("shell.palette.action.stats_sub").into(),
                icon_name: "agy-gauge-symbolic",
                shortcut: Some("Ctrl+Shift+U"),
                action: PaletteAction::OpenStats,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.prefs_title").into(),
                subtitle: i18n::t("shell.palette.action.prefs_sub").into(),
                icon_name: "agy-settings-symbolic",
                shortcut: Some("Ctrl+,"),
                action: PaletteAction::OpenPreferences,
            },
            PaletteItem {
                title: i18n::t("shell.palette.action.reconnect_title").into(),
                subtitle: i18n::t("shell.palette.action.reconnect_sub").into(),
                icon_name: "agy-refresh-symbolic",
                shortcut: None,
                action: PaletteAction::ReconnectAcp,
            },
        ];

        {
            let st = self.state.borrow();
            for ws in &st.workspaces.workspaces {
                let name = folder_display_name(&ws.path);
                items.push(PaletteItem {
                    title: i18n::tf("shell.palette.project_title", &[("name", &name)]),
                    subtitle: compact_path(&ws.path),
                    icon_name: "agy-folder-symbolic",
                    shortcut: None,
                    action: PaletteAction::SelectProject(ws.path.clone()),
                });
            }
            for sid in &st.session_order {
                if let Some(s) = st.sessions.get(sid) {
                    let path = compact_path(&s.cwd);
                    items.push(PaletteItem {
                        title: s.title.clone(),
                        subtitle: i18n::tf("shell.palette.chat_subtitle", &[("path", &path)]),
                        icon_name: "agy-message-plus-symbolic",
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
            self.show_toast(i18n::t("shell.toast.indexing_files"));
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
            let parent_path = std::path::Path::new(rel)
                .parent()
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| folder_display_name(&cwd));
            let parent = i18n::tf("shell.palette.file_subtitle", &[("path", &parent_path)]);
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
                    subtitle: i18n::tf(
                        "shell.palette.extra_dir_subtitle",
                        &[("label", &extra.label)],
                    ),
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
                    self.show_toast(i18n::t("shell.toast.no_active_chat_for_fork"));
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
                    self.show_toast(i18n::t("shell.toast.file_not_found"));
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
