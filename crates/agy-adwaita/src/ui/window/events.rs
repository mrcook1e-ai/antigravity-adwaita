use gtk::prelude::*;
use gtk4 as gtk;

use crate::state::{ComposerAttachment, folder_display_name};
use crate::ui::composer::ComposerEvent;
use crate::ui::preferences::PreferencesPageTarget;
use crate::ui::preview_pane::PreviewEvent;
use crate::ui::sidebar::SidebarEvent;

use super::MainWindow;

impl MainWindow {
    pub(super) fn wire_event_buses(&self) {
        let w = self.clone();
        self.composer
            .connect_event(move |ev| w.handle_composer_event(ev));

        let w = self.clone();
        self.preview_pane
            .connect_event(move |ev| w.handle_preview_event(ev));

        let w = self.clone();
        self.sidebar
            .connect_event(move |ev| w.handle_sidebar_event(ev));
    }

    pub(super) fn handle_composer_event(&self, ev: ComposerEvent) {
        match ev {
            ComposerEvent::Send(submission) => self.submit_user_prompt(submission),
            ComposerEvent::Toast(msg) => self.show_toast(&msg),
            ComposerEvent::Cancel => self.cancel_active_session(),
            ComposerEvent::ConfigChanged(cfg_id, val) => {
                self.on_config_option_selected(cfg_id, val);
            }
            ComposerEvent::ModeChanged(mode_id) => self.on_mode_selected(mode_id),
            ComposerEvent::BranchChanged(branch) => self.on_git_branch_selected(branch),
            ComposerEvent::CreateBranch(branch) => self.on_git_create_branch(branch),
            ComposerEvent::SelectWorktree(path) => self.add_or_select_workspace(path, false),
            ComposerEvent::CreateWorktree(branch) => self.on_git_create_worktree(branch),
            ComposerEvent::OpenGitPanel => {
                self.preview_pane.show_git_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                let cwd = self.state.borrow().cwd.clone();
                self.backend.detect_git_info(cwd.clone());
                self.backend.load_git_stashes(cwd);
            }
        }
    }

    pub(super) fn handle_preview_event(&self, ev: PreviewEvent) {
        match ev {
            PreviewEvent::Close => {
                self.right_split.set_show_sidebar(false);
            }
            PreviewEvent::Toast(msg) => self.show_toast(&msg),
            PreviewEvent::OpenExternalFile(path) => self.open_config_file(path),
            PreviewEvent::OpenUri(uri) => self.handle_uri_activation(&uri, None),
            PreviewEvent::RefreshGit => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.detect_git_info(cwd.clone());
                self.backend.load_git_stashes(cwd);
            }
            PreviewEvent::OpenGitChange {
                rel_path,
                untracked,
            } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.load_git_diff(cwd, rel_path, untracked);
            }
            PreviewEvent::StageGitChange { rel_path, stage } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.toggle_git_stage(cwd, rel_path, stage);
            }
            PreviewEvent::RevertGitChange {
                rel_path,
                untracked,
            } => {
                self.confirm_revert_git_file(rel_path, untracked);
            }
            PreviewEvent::ApplyGitHunk {
                rel_path,
                patch,
                action,
            } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.apply_git_hunk(cwd, rel_path, patch, action);
            }
            PreviewEvent::CommitGit { message, amend } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.commit_git(cwd, message, amend);
            }
            PreviewEvent::GenerateCommitMessage => {
                let cwd = self.state.borrow().cwd.clone();
                let label = format!("git-diff ({})", folder_display_name(&cwd));
                self.composer
                    .add_attachment(ComposerAttachment::GitDiff { cwd, label });
                self.composer.insert_prompt_text(
                    "Напиши лаконичный commit message в стиле Conventional Commits для этих изменений.",
                    true,
                );
                self.show_toast("git diff прикреплён для генерации commit message");
            }
            PreviewEvent::GitSync(action) => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.git_sync(cwd, action);
            }
            PreviewEvent::GitStash(action) => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.git_stash(cwd, action);
            }
            PreviewEvent::LoadGitLog => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.load_git_log(cwd.clone(), 50);
                self.backend.load_git_stashes(cwd);
            }
            PreviewEvent::OpenGitCommit { hash, subject } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.load_git_commit_diff(cwd, hash, subject);
            }
            PreviewEvent::LoadBranchDiff { base_branch } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.load_branch_diff(cwd, base_branch, false);
            }
            PreviewEvent::ReviewBranchWithAgent { base_branch } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.load_branch_diff(cwd, base_branch, true);
            }
            PreviewEvent::CreatePullRequest { base_branch } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.create_pull_request(cwd, base_branch);
            }
            PreviewEvent::SendReviewComments { prompt } => {
                self.composer.insert_prompt_text(&prompt, false);
                self.show_toast("Комментарии ревью добавлены в запрос");
            }
            PreviewEvent::InsertComposerText(text) => {
                self.composer.insert_prompt_text(&text, false);
                self.composer.focus_input();
            }
            PreviewEvent::AttachScreenshot { name, png_bytes } => {
                self.composer.add_attachment(ComposerAttachment::Image {
                    name,
                    mime_type: "image/png".to_string(),
                    bytes: png_bytes,
                    source_path: None,
                });
                self.composer.focus_input();
                self.show_toast("Скриншот превью прикреплён к сообщению");
            }
            PreviewEvent::AttachWebConsoleErrors { url, errors } => {
                self.composer.add_attachment(ComposerAttachment::ShellOutput {
                    command: format!("Web Console ({url})"),
                    output: errors,
                });
                self.composer.insert_prompt_text(
                    "Помоги разобрать и исправить ошибки из консоли браузера.",
                    true,
                );
                self.show_toast("Ошибки консоли прикреплены к сообщению");
            }
            PreviewEvent::OpenWebPreviewUrl(url) => {
                self.preview_pane.open_web_preview_url(&url);
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
            }
            PreviewEvent::OpenPreviewItem(item) => {
                self.open_preview_item(item);
            }
            PreviewEvent::AttachGitDiff => {
                let cwd = self.state.borrow().cwd.clone();
                let label = format!("git-diff ({})", folder_display_name(&cwd));
                self.composer
                    .add_attachment(ComposerAttachment::GitDiff { cwd, label });
                self.show_toast("git diff прикреплён к сообщению");
            }
            PreviewEvent::OpenSubagent {
                child_session_id,
                role,
            } => {
                let (parent_sid, cwd) = {
                    let st = self.state.borrow();
                    (
                        st.active_session_id.clone().unwrap_or_default(),
                        st.cwd.clone(),
                    )
                };
                self.open_subagent_session(child_session_id, parent_sid, role, cwd);
            }
            PreviewEvent::AttachTerminalOutput { command, output } => {
                self.composer
                    .add_attachment(ComposerAttachment::ShellOutput { command, output });
                self.show_toast("Вывод терминала прикреплён к сообщению");
            }
            PreviewEvent::OpenWorkspaceFile(path) => self.open_local_file_preview(path),
            PreviewEvent::OpenWorkspaceFileAtLine { path, line } => {
                self.open_local_file_preview_at_line(path, line);
            }
            PreviewEvent::MentionPath(path) => {
                if path.is_dir() {
                    self.composer.insert_dir_mention(&path);
                    self.show_toast(&format!(
                        "Папка добавлена в запрос: {}",
                        folder_display_name(&path)
                    ));
                } else if path.is_file() {
                    self.composer.attach_path(&path);
                    self.composer.focus_input();
                    self.show_toast(&format!(
                        "Файл добавлен в контекст: {}",
                        folder_display_name(&path)
                    ));
                }
            }
            PreviewEvent::WorkspaceFsChanged { structural } => {
                let cwd = self.state.borrow().cwd.clone();
                self.backend.detect_git_info(cwd.clone());
                if structural {
                    self.backend.scan_workspace_files(cwd);
                }
            }
            PreviewEvent::LayoutChanged(layout) => {
                let snap = {
                    let mut st = self.state.borrow_mut();
                    let preserved_width = st.config.settings.right_pane.width_fraction_x1000;
                    st.config.settings.right_pane = layout;
                    st.config.settings.right_pane.width_fraction_x1000 = preserved_width;
                    st.config.settings.snapshot_for_persist()
                };
                if let Some((path, bytes)) = snap {
                    self.backend.persist_file(path, bytes);
                }
            }
            PreviewEvent::ResizeDrag { delta_x, drag_end } => {
                if delta_x.abs() > 0.1 {
                    let win_w = f64::from(self.window.width().max(400));
                    let cur_frac = self.right_split.sidebar_width_fraction();
                    let next_frac = (cur_frac - delta_x / win_w).clamp(0.20, 0.72);
                    self.right_split.set_sidebar_width_fraction(next_frac);
                }
                if drag_end {
                    let frac_x1000 =
                        (self.right_split.sidebar_width_fraction() * 1000.0).round() as u16;
                    let snap = {
                        let mut st = self.state.borrow_mut();
                        st.config.settings.right_pane.width_fraction_x1000 =
                            frac_x1000.clamp(200, 720);
                        st.config.settings.snapshot_for_persist()
                    };
                    if let Some((path, bytes)) = snap {
                        self.backend.persist_file(path, bytes);
                    }
                }
            }
        }
    }

    pub(super) fn handle_sidebar_event(&self, ev: SidebarEvent) {
        match ev {
            SidebarEvent::ToggleSidebar => {
                self.split_view
                    .set_show_sidebar(!self.split_view.shows_sidebar());
            }
            SidebarEvent::NewChat => self.show_new_chat_screen(),
            SidebarEvent::OpenStats => self.open_stats_window(),
            SidebarEvent::OpenExtensions => {
                self.open_preferences_page(PreferencesPageTarget::Extensions);
            }
            SidebarEvent::AddProject => self.open_folder_dialog(),
            SidebarEvent::OpenPreferences => self.open_preferences(),
            SidebarEvent::SelectSession(sid) => self.switch_to_session(&sid),
            SidebarEvent::CloseSession(sid) => self.close_session_by_id(&sid),
            SidebarEvent::PinSession(sid) => self.toggle_pin_session(&sid),
            SidebarEvent::RenameSession(sid) => self.present_rename_session_dialog(&sid),
            SidebarEvent::ForkSession(sid) => self.fork_session_by_id(&sid),
            SidebarEvent::DismissInbox(sid) => self.dismiss_inbox_session(&sid),
            SidebarEvent::DismissAllInbox => self.dismiss_all_inbox(),
            SidebarEvent::SelectProject(path) | SidebarEvent::NewChatInProject(path) => {
                self.add_or_select_workspace(path, true);
            }
            SidebarEvent::RemoveProject(path) => self.confirm_remove_workspace(path),
            SidebarEvent::ProjectAction(path, action) => self.handle_project_action(path, action),
            SidebarEvent::Authenticate(method_id) => {
                self.show_toast("Запуск авторизации ACP…");
                self.backend.authenticate(method_id);
            }
            SidebarEvent::Reconnect => self.reconnect_backend(),
            SidebarEvent::ToggleProjectCollapse(path, collapsed) => {
                let snap = {
                    let mut st = self.state.borrow_mut();
                    if st.workspaces.set_collapsed_in_memory(&path, collapsed) {
                        st.workspaces.snapshot_for_persist()
                    } else {
                        None
                    }
                };
                if let Some((p, bytes)) = snap {
                    self.backend.persist_file(p, bytes);
                }
            }
        }
    }
}
