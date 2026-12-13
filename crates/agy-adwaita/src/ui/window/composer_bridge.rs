use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agy_acp::AvailableCommand;
use gtk4 as gtk;
use gtk::prelude::*;
use serde_json::Value;

use crate::customizations::CustomizationsInventory;
use crate::i18n;
use crate::state::{
    ComposerDraft, ComposerSubmission, MentionCandidate, MentionKind, SessionSummaryItem,
    SlashCommandItem, folder_display_name, normalize_dir_path,
};
use crate::ui::preferences::PreferencesPageTarget;

use super::MainWindow;

const CUSTOMIZATION_RESCAN_COOLDOWN: Duration = Duration::from_secs(2);

thread_local! {
    static COMPOSER_CTX_GEN: RefCell<HashMap<PathBuf, u64>> = RefCell::new(HashMap::new());
    static CUSTOMIZATIONS_CACHE: RefCell<HashMap<PathBuf, (CustomizationsInventory, Vec<String>)>> =
        RefCell::new(HashMap::new());
    static LAST_CUSTOMIZATION_SCAN: RefCell<HashMap<PathBuf, Instant>> =
        RefCell::new(HashMap::new());
}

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
                self.show_toast(&i18n::tf(
                    "shell.toast.running_shell",
                    &[("cmd", &crate::state::truncate_chars(&text, 36))],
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
            self.show_toast(i18n::t("shell.toast.acp_not_connected"));
            return;
        }
        if creating {
            return;
        }

        match active_sid {
            Some(sid) => {
                let (is_loaded, is_loading, can_reload) = {
                    let st = self.state.borrow();
                    let (loaded, loading) = st
                        .sessions
                        .get(&sid)
                        .map(|item| (item.is_loaded, item.is_loading))
                        .unwrap_or((false, false));
                    (
                        loaded,
                        loading,
                        st.capabilities.supports_load_session() || st.capabilities.supports_resume(),
                    )
                };
                if is_loading {
                    self.composer.restore_draft(ComposerDraft {
                        text,
                        attachments,
                        shell_mode: false,
                    });
                    self.show_toast(i18n::t("shell.toast.session_loading"));
                    return;
                }
                if !is_loaded {
                    self.composer.restore_draft(ComposerDraft {
                        text,
                        attachments,
                        shell_mode: false,
                    });
                    if can_reload {
                        self.show_toast(i18n::t("shell.toast.session_reloading"));
                        self.switch_to_session(&sid);
                    } else {
                        self.show_toast(i18n::t("shell.toast.session_unresumable"));
                    }
                    return;
                }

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
                        st.chat_view_lru.retain(|id| id != &draft.session_id);
                        st.chat_view_lru.push_back(draft.session_id.clone());
                    }
                    self.switch_to_session(&draft.session_id);
                    self.evict_excess_idle_chat_views();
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
                        self.show_toast(i18n::t("shell.toast.fork_creating"));
                        self.backend.fork_session(sid.to_string(), cwd.to_path_buf());
                    } else {
                        self.show_toast(i18n::t("shell.toast.fork_unsupported"));
                    }
                } else {
                    self.show_toast(i18n::t("shell.toast.fork_no_active"));
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn sync_composer_context_lists(&self) {
        self.sync_composer_context_lists_inner(false);
    }

    pub(super) fn refresh_composer_context_lists(&self) {
        self.sync_composer_context_lists_inner(true);
    }

    fn sync_composer_context_lists_inner(&self, force_rescan: bool) {
        let (cwd, has_git, files, acp_commands) = {
            let st = self.state.borrow();
            (
                st.cwd.clone(),
                st.git_info_by_cwd.contains_key(&st.cwd),
                st.workspace_files.get(&st.cwd).cloned().unwrap_or_default(),
                st.available_commands.clone(),
            )
        };
        let norm_cwd = normalize_dir_path(&cwd);

        let cached = CUSTOMIZATIONS_CACHE.with(|cache| cache.borrow().get(&norm_cwd).cloned());
        let has_cache = cached.is_some();
        let (cached_inv, cached_rules) = cached.unwrap_or_default();
        self.apply_composer_context_lists(
            &norm_cwd,
            has_git,
            &files,
            &acp_commands,
            &cached_inv,
            &cached_rules,
        );

        let recently_scanned = LAST_CUSTOMIZATION_SCAN.with(|scans| {
            scans
                .borrow()
                .get(&norm_cwd)
                .is_some_and(|ts| ts.elapsed() < CUSTOMIZATION_RESCAN_COOLDOWN)
        });
        if !force_rescan && has_cache && recently_scanned {
            return;
        }
        LAST_CUSTOMIZATION_SCAN.with(|scans| {
            let mut map = scans.borrow_mut();
            if map.len() >= 32 && !map.contains_key(&norm_cwd) {
                map.clear();
            }
            map.insert(norm_cwd.clone(), Instant::now());
        });

        let generation = COMPOSER_CTX_GEN.with(|gens| {
            let mut map = gens.borrow_mut();
            let entry = map.entry(norm_cwd.clone()).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        });
        self.backend.discover_customizations(norm_cwd, generation);
    }

    pub(super) fn on_customizations_discovered(
        &self,
        cwd: PathBuf,
        generation: u64,
        inventory: CustomizationsInventory,
        rule_files: Vec<String>,
    ) {
        let norm_cwd = normalize_dir_path(&cwd);
        let is_latest = COMPOSER_CTX_GEN.with(|gens| {
            gens.borrow()
                .get(&norm_cwd)
                .is_some_and(|&latest| latest == generation)
        });
        if !is_latest {
            return;
        }

        CUSTOMIZATIONS_CACHE.with(|cache| {
            let mut map = cache.borrow_mut();
            if map.len() >= 32 && !map.contains_key(&norm_cwd) {
                map.clear();
            }
            map.insert(norm_cwd.clone(), (inventory.clone(), rule_files.clone()));
        });

        let (is_curr, has_git, files, acp_commands) = {
            let st = self.state.borrow();
            (
                st.cwd == norm_cwd,
                st.git_info_by_cwd.contains_key(&norm_cwd),
                st.workspace_files
                    .get(&norm_cwd)
                    .cloned()
                    .unwrap_or_default(),
                st.available_commands.clone(),
            )
        };
        if is_curr {
            self.apply_composer_context_lists(
                &norm_cwd,
                has_git,
                &files,
                &acp_commands,
                &inventory,
                &rule_files,
            );
        }
    }

    fn apply_composer_context_lists(
        &self,
        cwd: &Path,
        has_git: bool,
        files: &[String],
        acp_commands: &[AvailableCommand],
        inv: &CustomizationsInventory,
        rule_files: &[String],
    ) {
        // 1. Build `@` mention candidates: Git diff, Rules, Enabled Skills, Workspace Files
        let mut mentions = Vec::new();
        if has_git {
            mentions.push(MentionCandidate {
                kind: MentionKind::GitDiff,
                label: "git-diff".to_string(),
                subtitle: i18n::t("shell.composer.mention_git_diff_sub").to_string(),
                icon_name: "agy-edit-symbolic",
                path: None,
            });
        }
        for rule_rel in rule_files {
            mentions.push(MentionCandidate {
                kind: MentionKind::Rule,
                label: rule_rel.clone(),
                subtitle: i18n::t("shell.composer.mention_rules_sub").to_string(),
                icon_name: "agy-book-symbolic",
                path: Some(cwd.join(rule_rel)),
            });
        }
        for skill in &inv.skills {
            if skill.enabled {
                mentions.push(MentionCandidate {
                    kind: MentionKind::Skill,
                    label: skill.name.clone(),
                    subtitle: i18n::tf(
                        "shell.composer.mention_skill_sub",
                        &[("desc", &skill.description)],
                    ),
                    icon_name: "agy-puzzle-symbolic",
                    path: Some(skill.skill_md_path.clone()),
                });
            }
        }
        for rel in files {
            let full = cwd.join(rel);
            mentions.push(MentionCandidate {
                kind: MentionKind::File,
                label: rel.clone(),
                subtitle: folder_display_name(cwd),
                icon_name: "agy-file-text-symbolic",
                path: Some(full),
            });
        }
        self.composer.set_mention_candidates(mentions);

        // 2. Build `/` slash commands: ACP available_commands + enabled skills + local GUI commands
        let mut cmds: Vec<SlashCommandItem> = Vec::new();
        let mut seen = HashSet::<String>::new();

        for c in acp_commands {
            let clean = c.name.trim_start_matches('/').to_string();
            if !clean.is_empty() && seen.insert(clean.clone()) {
                cmds.push(SlashCommandItem {
                    name: clean,
                    description: c.description.clone(),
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
            ("new", i18n::t("shell.slash.new")),
            ("fork", i18n::t("shell.slash.fork")),
            ("files", i18n::t("shell.slash.files")),
            ("git", i18n::t("shell.slash.git")),
            ("term", i18n::t("shell.slash.term")),
            ("preview", i18n::t("shell.slash.preview")),
            ("todo", i18n::t("shell.slash.todo")),
            ("mcp", i18n::t("shell.slash.mcp")),
            ("skills", i18n::t("shell.slash.skills")),
            ("config", i18n::t("shell.slash.config")),
            ("stats", i18n::t("shell.slash.stats")),
            ("clear", i18n::t("shell.slash.clear")),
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
