use gtk4 as gtk;
use gtk::prelude::*;
use serde_json::Value;

use crate::customizations::discover_customizations;
use crate::state::{
    ComposerSubmission, MentionCandidate, MentionKind, SessionSummaryItem, SlashCommandItem,
    folder_display_name,
};
use crate::ui::preferences::PreferencesPageTarget;

use super::MainWindow;

impl MainWindow {
    pub(super) fn submit_user_prompt(&self, submission: ComposerSubmission) {
        let ComposerSubmission {
            text,
            attachments,
            is_shell_command,
        } = submission;

        let (connected, creating, active_sid, cwd, pending_cfg, pending_mode) = {
            let mut st = self.state.borrow_mut();
            let key = st.active_draft_key.clone();
            st.composer_drafts.remove(&key);
            (
                st.connected,
                st.creating_session,
                st.active_session_id.clone(),
                st.cwd.clone(),
                st.pending_config_overrides
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect::<Vec<_>>(),
                st.pending_mode_override.clone(),
            )
        };

        // 1. Direct local shell execution (`!cmd`) works even independently of ACP!
        if is_shell_command {
            if !text.trim().is_empty() {
                self.show_toast(&format!(
                    "Выполняется: $ {}",
                    crate::state::truncate_chars(&text, 36)
                ));
                self.backend.run_shell_command(active_sid, cwd, text);
            }
            return;
        }

        // 2. Client-side slash commands (`/stats`, `/config`, `/mcp`, `/skills`, `/git`, `/new`, `/fork`)
        if attachments.is_empty()
            && self.try_handle_local_slash_command(&text, active_sid.as_deref(), &cwd)
        {
            return;
        }

        if !connected {
            self.show_toast("ACP-агент не подключён");
            return;
        }
        if creating {
            return;
        }

        match active_sid {
            Some(sid) => {
                let mut row_updated = None;
                let mut title_changed = false;
                let view = {
                    let mut st = self.state.borrow_mut();
                    if let Some(item) = st.sessions.get_mut(&sid) {
                        item.touch_updated_now();
                        if !text.trim().is_empty() {
                            title_changed = item.maybe_set_title_from_prompt(&text);
                        } else if let Some(first) = attachments.first() {
                            title_changed = item.maybe_set_title_from_prompt(&first.chip_label());
                        }
                        row_updated = Some(item.clone());
                    }
                    st.chat_views.get(&sid).cloned()
                };

                if let Some(item) = row_updated {
                    self.sidebar.update_session(&item);
                    if title_changed {
                        self.header_title_label.set_label(&item.title);
                    }
                }
                if let Some(chat_view) = view {
                    chat_view.append_user_message_with_attachments(&text, &attachments);
                }
                self.backend.send_prompt(sid, text, attachments);
            }
            None => {
                let promoted_draft = {
                    let mut st = self.state.borrow_mut();
                    if st.draft_session.as_ref().is_some_and(|d| d.cwd == cwd) {
                        st.draft_session.take()
                    } else {
                        None
                    }
                };

                if let Some(draft) = promoted_draft {
                    let mut item = SessionSummaryItem::new(
                        draft.session_id.clone(),
                        draft.cwd,
                        draft.modes,
                        draft.config_options,
                    );
                    if !text.trim().is_empty() {
                        item.maybe_set_title_from_prompt(&text);
                    } else if let Some(first) = attachments.first() {
                        item.maybe_set_title_from_prompt(&first.chip_label());
                    }

                    let chat_view =
                        self.create_chat_view(draft.session_id.clone(), item.cwd.clone());
                    chat_view.append_user_message_with_attachments(&text, &attachments);

                    self.stack
                        .add_named(chat_view.widget(), Some(&draft.session_id));
                    self.sidebar.add_session(&item, true);
                    {
                        let mut st = self.state.borrow_mut();
                        st.session_order.insert(0, draft.session_id.clone());
                        st.sessions.insert(draft.session_id.clone(), item);
                        st.chat_views.insert(draft.session_id.clone(), chat_view);
                    }
                    self.switch_to_session(&draft.session_id);
                    self.backend
                        .send_prompt(draft.session_id, text, attachments);
                } else {
                    self.state.borrow_mut().creating_session = true;
                    self.composer.set_creating_session(true);
                    self.backend.create_session(
                        cwd,
                        if text.trim().is_empty() {
                            None
                        } else {
                            Some(text)
                        },
                        attachments,
                        pending_cfg,
                        pending_mode,
                    );
                }
            }
        }
    }

    fn try_handle_local_slash_command(
        &self,
        raw: &str,
        active_sid: Option<&str>,
        cwd: &std::path::Path,
    ) -> bool {
        let cmd = raw.trim().split_whitespace().next().unwrap_or("");
        match cmd {
            "/stats" | "/usage" => {
                self.open_stats_window();
                true
            }
            "/config" | "/settings" => {
                self.open_preferences_page(PreferencesPageTarget::Agent);
                true
            }
            "/mcp" | "/skills" | "/plugins" => {
                self.open_preferences_page(PreferencesPageTarget::Extensions);
                true
            }
            "/files" | "/explorer" => {
                self.preview_pane.show_files_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                self.preview_pane.focus_files_filter();
                true
            }
            "/git" => {
                self.preview_pane.show_git_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                self.backend.detect_git_info(cwd.to_path_buf());
                true
            }
            "/todo" | "/agent" | "/subagents" => {
                self.preview_pane.show_agent_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                true
            }
            "/term" | "/terminal" => {
                self.preview_pane.show_terminal_tab();
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                true
            }
            "/preview" | "/web" => {
                let target = raw
                    .trim()
                    .split_once(char::is_whitespace)
                    .map(|(_, rest)| rest.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("http://localhost:3000");
                self.preview_pane.open_web_preview_url(target);
                self.preview_toggle_btn.set_visible(true);
                self.right_split.set_show_sidebar(true);
                true
            }
            "/new" | "/clear" => {
                self.show_new_chat_screen();
                true
            }
            "/fork" => {
                if let Some(sid) = active_sid {
                    let can_fork = self.state.borrow().capabilities.supports_fork();
                    if can_fork {
                        self.show_toast("Создание ветки чата (fork)…");
                        self.backend.fork_session(sid.to_string(), cwd.to_path_buf());
                    } else {
                        self.show_toast("Агент не поддерживает session/fork");
                    }
                } else {
                    self.show_toast("Откройте активный чат, чтобы сделать /fork");
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn sync_composer_context_lists(&self) {
        let (cwd, has_git, files, acp_commands) = {
            let st = self.state.borrow();
            (
                st.cwd.clone(),
                st.git_info_by_cwd.contains_key(&st.cwd),
                st.workspace_files.get(&st.cwd).cloned().unwrap_or_default(),
                st.available_commands.clone(),
            )
        };

        let inv = discover_customizations(Some(&cwd));

        // 1. Build `@` mention candidates: Git diff, Rules, Enabled Skills, Workspace Files
        let mut mentions = Vec::new();
        if has_git {
            mentions.push(MentionCandidate {
                kind: MentionKind::GitDiff,
                label: "git-diff".to_string(),
                subtitle: "Прикрепить текущие изменения git diff".to_string(),
                icon_name: "document-edit-symbolic",
                path: None,
            });
        }
        for rule_rel in ["AGENTS.md", "GEMINI.md", "CLAUDE.md"] {
            let p = cwd.join(rule_rel);
            if p.is_file() {
                mentions.push(MentionCandidate {
                    kind: MentionKind::Rule,
                    label: rule_rel.to_string(),
                    subtitle: "Правила проекта".to_string(),
                    icon_name: "document-open-symbolic",
                    path: Some(p),
                });
            }
        }
        for skill in &inv.skills {
            if skill.enabled {
                mentions.push(MentionCandidate {
                    kind: MentionKind::Skill,
                    label: skill.name.clone(),
                    subtitle: format!("Навык · {}", skill.description),
                    icon_name: "application-x-addon-symbolic",
                    path: Some(skill.skill_md_path.clone()),
                });
            }
        }
        for rel in files {
            let full = cwd.join(&rel);
            mentions.push(MentionCandidate {
                kind: MentionKind::File,
                label: rel,
                subtitle: folder_display_name(&cwd),
                icon_name: "text-x-generic-symbolic",
                path: Some(full),
            });
        }
        self.composer.set_mention_candidates(mentions);

        // 2. Build `/` slash commands: ACP available_commands + enabled skills + local GUI commands
        let mut cmds: Vec<SlashCommandItem> = Vec::new();
        let mut seen = std::collections::HashSet::<String>::new();

        for c in acp_commands {
            let clean = c.name.trim_start_matches('/').to_string();
            if !clean.is_empty() && seen.insert(clean.clone()) {
                cmds.push(SlashCommandItem {
                    name: clean,
                    description: c.description,
                    is_local: false,
                });
            }
        }
        for skill in &inv.skills {
            if skill.enabled && !skill.disable_slash_command && seen.insert(skill.name.clone()) {
                cmds.push(SlashCommandItem {
                    name: skill.name.clone(),
                    description: skill.description.clone(),
                    is_local: false,
                });
            }
        }
        let local_cmds = [
            ("new", "Начать новый чат"),
            ("fork", "Ответвить текущий чат (session/fork)"),
            ("files", "Открыть дерево файлов проекта"),
            ("git", "Открыть вкладку изменений Git"),
            ("term", "Открыть встроенный терминал проекта"),
            ("preview", "Открыть Web Preview (например /preview localhost:5173)"),
            ("todo", "Открыть план задач (Todo) и субагентов"),
            ("mcp", "Управление MCP-серверами"),
            ("skills", "Управление навыками (Skills)"),
            ("config", "Открыть настройки CLI и приложения"),
            ("stats", "Открыть лимиты аккаунта и статистику"),
            ("clear", "Вернуться на стартовый экран нового чата"),
        ];
        for (name, desc) in local_cmds {
            if seen.insert(name.to_string()) {
                cmds.push(SlashCommandItem {
                    name: name.to_string(),
                    description: desc.to_string(),
                    is_local: true,
                });
            }
        }
        self.composer.set_slash_commands(cmds);
    }

    pub(super) fn on_config_option_selected(&self, config_id: String, value: Value) {
        let target_sid = {
            let mut st = self.state.borrow_mut();
            st.pending_config_overrides
                .insert(config_id.clone(), value.clone());
            for opt in &mut st.default_config_options {
                if opt.id == config_id {
                    opt.current_value = Some(value.clone());
                }
            }
            if let Some(active) = st.active_session_id.clone() {
                Some(active)
            } else {
                st.draft_session.as_ref().map(|d| d.session_id.clone())
            }
        };
        if let Some(sid) = target_sid {
            self.backend.set_config_option(sid, config_id, value);
        }
    }

    pub(super) fn on_mode_selected(&self, mode_id: String) {
        let target_sid = {
            let mut st = self.state.borrow_mut();
            st.pending_mode_override = Some(mode_id.clone());
            if let Some(m) = st.default_modes.as_mut() {
                m.current_mode_id = mode_id.clone();
            }
            if let Some(active) = st.active_session_id.clone() {
                Some(active)
            } else {
                st.draft_session.as_ref().map(|d| d.session_id.clone())
            }
        };
        if let Some(sid) = target_sid {
            self.backend.set_session_mode(sid, mode_id);
        }
    }

    pub(super) fn on_git_branch_selected(&self, branch: String) {
        let cwd = self.state.borrow().cwd.clone();
        self.backend.checkout_git_branch(cwd, branch);
    }

    pub(super) fn on_git_create_branch(&self, branch: String) {
        let cwd = self.state.borrow().cwd.clone();
        self.backend.create_git_branch(cwd, branch);
    }

    pub(super) fn on_git_create_worktree(&self, branch: String) {
        let cwd = self.state.borrow().cwd.clone();
        self.backend.create_git_worktree(cwd, branch);
    }

    pub(super) fn prepare_draft_session_if_needed(&self) {
        let maybe_req = {
            let mut st = self.state.borrow_mut();
            if !st.connected
                || st.preparing_draft
                || st.draft_session.as_ref().is_some_and(|d| d.cwd == st.cwd)
            {
                None
            } else {
                st.preparing_draft = true;
                let pending_cfg = st
                    .pending_config_overrides
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect::<Vec<_>>();
                Some((st.cwd.clone(), pending_cfg, st.pending_mode_override.clone()))
            }
        };
        if let Some((cwd, pending_cfg, pending_mode)) = maybe_req {
            self.backend
                .prepare_draft_session(cwd, pending_cfg, pending_mode);
        }
    }

    pub(super) fn cancel_active_session(&self) {
        let sid = self.state.borrow().active_session_id.clone();
        if let Some(sid) = sid {
            self.backend.cancel_session(sid);
        }
    }
}
