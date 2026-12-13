mod agent_panel;
pub(crate) mod file_tree;
mod files_panel;
mod git_panel;
mod layout;
mod modules_menu;
mod objects;
mod shell;
mod tab_bar;
mod tabs;
mod terminal;
mod viewer;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;

use crate::i18n;
use crate::state::{
    GitCommitEntry, GitHunkAction, GitRepoInfo, GitReviewComment, GitStashAction, GitStashEntry,
    GitSyncAction, PreviewItem, PreviewObjectKind, RightModuleId, RightPaneLayout, SubagentItem,
};

use self::shell::{ModulePanel, build_module_panel, build_shell_chrome, wire_resize_handle};
pub(in crate::ui::preview_pane) use self::tab_bar::TabPageSlot;
use self::tab_bar::build_preview_tabs_panel;
use self::tabs::PreviewTabState;

/// Typed events emitted by [`PreviewPane`] and its embedded [`files_panel::FilesPanel`].
#[derive(Debug, Clone, PartialEq)]
pub enum PreviewEvent {
    Close,
    Toast(String),
    OpenExternalFile(PathBuf),
    OpenUri(String),
    RefreshGit,
    OpenGitChange {
        rel_path: String,
        untracked: bool,
    },
    StageGitChange {
        rel_path: String,
        stage: bool,
    },
    RevertGitChange {
        rel_path: String,
        untracked: bool,
    },
    ApplyGitHunk {
        rel_path: String,
        patch: String,
        action: GitHunkAction,
    },
    CommitGit {
        message: String,
        amend: bool,
    },
    GenerateCommitMessage,
    GitSync(GitSyncAction),
    GitStash(GitStashAction),
    LoadGitLog,
    OpenGitCommit {
        hash: String,
        subject: String,
    },
    LoadBranchDiff {
        base_branch: String,
    },
    ReviewBranchWithAgent {
        base_branch: String,
    },
    CreatePullRequest {
        base_branch: String,
    },
    SendReviewComments {
        prompt: String,
    },
    InsertComposerText(String),
    AttachGitDiff,
    #[cfg_attr(not(feature = "preview-webkit"), allow(dead_code))]
    AttachScreenshot {
        name: String,
        png_bytes: Vec<u8>,
    },
    #[cfg_attr(not(feature = "preview-webkit"), allow(dead_code))]
    AttachWebConsoleErrors {
        url: String,
        errors: String,
    },
    OpenWebPreviewUrl(String),
    OpenPreviewItem(PreviewItem),
    OpenSubagent {
        child_session_id: String,
        role: String,
    },
    AttachTerminalOutput {
        command: String,
        output: String,
    },
    OpenWorkspaceFile(PathBuf),
    OpenWorkspaceFileAtLine {
        path: PathBuf,
        line: Option<usize>,
    },
    MentionPath(PathBuf),
    WorkspaceFsChanged {
        structural: bool,
    },
    LayoutChanged(RightPaneLayout),
    ResizeDrag {
        delta_x: f64,
        drag_end: bool,
    },
}

pub(in crate::ui::preview_pane) type PreviewEventHandler =
    Rc<RefCell<Option<Rc<dyn Fn(PreviewEvent)>>>>;

pub(in crate::ui::preview_pane) fn emit_preview_event(
    handler: &PreviewEventHandler,
    ev: PreviewEvent,
) {
    // Clone the Rc and drop the RefCell borrow before invoking so handlers remain re-entrant.
    let cb = handler.borrow().clone();
    if let Some(cb) = cb {
        cb(ev);
    }
}

/// Right-hand Modular IDE Workspace Sidebar:
/// - **Workspace mode (default)**: clean primary module switcher (`Просмотр`, `Файлы`, `Git`,
///   `Агент`, `Объекты`) showing one focused full-height card on top + an independent toggleable
///   **Терминал** bottom drawer (`Ctrl+\``) separated by a persistent `gtk::Paned` splitter.
/// - **Stacked mode (optional)**: collapsible vertical cards with draggable `gtk::Paned` splitters.
/// - Draggable left-edge resize handle for adjusting sidebar width smoothly.
#[derive(Clone)]
pub struct PreviewPane {
    root: gtk::Box,
    pub(super) modules_host: gtk::Box,
    pub(super) mode_btn: gtk::Button,
    pub(super) modules_menu_box: gtk::Box,
    modules: Rc<RefCell<HashMap<RightModuleId, ModulePanel>>>,
    pub(super) layout: Rc<RefCell<RightPaneLayout>>,
    pub(super) active_module: Rc<Cell<RightModuleId>>,
    pub(super) suppress_layout_events: Rc<Cell<bool>>,
    pub(super) paned_save_timer: Rc<RefCell<Option<glib::SourceId>>>,
    pub(super) preview_stack: gtk::Stack,
    pub(super) tab_view: adw::TabView,
    pub(super) tab_state: Rc<RefCell<PreviewTabState>>,
    tab_pages: Rc<RefCell<HashMap<String, TabPageSlot>>>,
    pub(super) context_menu_tab_id: Rc<RefCell<Option<String>>>,
    pub(super) tab_menu_close_others_btn: gtk::Button,
    pub(super) ctx_close_others_action: gio::SimpleAction,
    files_panel: files_panel::FilesPanel,
    pub(super) objects_list: gtk::ListBox,
    pub(super) objects_scroll: gtk::ScrolledWindow,
    pub(super) objects_empty: gtk::Box,
    pub(in crate::ui::preview_pane) git_panel: git_panel::GitPanel,
    pub(in crate::ui::preview_pane) review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    pub(in crate::ui::preview_pane) artifact_versions:
        Rc<RefCell<viewer::versions::ArtifactVersionHistory>>,
    pub(in crate::ui::preview_pane) workspace_cwd: Rc<RefCell<PathBuf>>,
    pub(super) agent_empty: gtk::Box,
    pub(super) agent_todo_section: gtk::Box,
    pub(super) agent_todo_hdr: gtk::Label,
    pub(super) agent_todo_box: gtk::Box,
    pub(super) agent_subagents_section: gtk::Box,
    pub(super) agent_subagents_hdr: gtk::Label,
    pub(super) agent_subagents_list: gtk::ListBox,
    pub(super) agent_subagents: Rc<RefCell<Vec<SubagentItem>>>,
    pub(in crate::ui::preview_pane) agent_dispatch:
        Rc<RefCell<Option<agent_panel::AgentPanelCallbacks>>>,
    pub(in crate::ui::preview_pane) terminal_panel: terminal::TerminalPanel,
    pub(super) items: Rc<RefCell<Vec<PreviewItem>>>,
    pub(super) code_line_numbers: Rc<Cell<bool>>,
    pub(in crate::ui::preview_pane) event_handler: PreviewEventHandler,
}

impl PreviewPane {
    pub fn new(code_line_numbers: Rc<Cell<bool>>) -> Self {
        let event_handler: PreviewEventHandler = Rc::new(RefCell::new(None));
        let mut shell_widgets = build_shell_chrome(&event_handler);

        // Module bodies
        let preview_widgets = build_preview_tabs_panel();
        let files_panel = files_panel::FilesPanel::new(Rc::clone(&event_handler));
        let objects_widgets = objects::build_objects_panel();
        let review_comments: Rc<RefCell<Vec<GitReviewComment>>> =
            Rc::new(RefCell::new(Vec::new()));
        let git_panel = git_panel::GitPanel::new(
            Rc::clone(&event_handler),
            Rc::clone(&review_comments),
        );
        let agent_widgets = agent_panel::build_agent_panel();
        let terminal_panel = terminal::TerminalPanel::new(Rc::clone(&event_handler));

        // Build framed module cards around each of the 6 module bodies
        let mut mod_map = HashMap::new();
        let primary_bodies: [(RightModuleId, gtk::Widget); 5] = [
            (RightModuleId::Preview, preview_widgets.stack.clone().upcast()),
            (RightModuleId::Files, files_panel.root.clone().upcast()),
            (RightModuleId::Objects, objects_widgets.root.clone().upcast()),
            (RightModuleId::Git, git_panel.root.clone().upcast()),
            (RightModuleId::Agent, agent_widgets.scroll.clone().upcast()),
        ];
        for (id, body) in primary_bodies {
            if let Some((btn, title, badge)) = shell_widgets.primary_tabs.remove(&id) {
                mod_map.insert(id, build_module_panel(id, body, btn, title, badge));
            }
        }
        mod_map.insert(
            RightModuleId::Terminal,
            build_module_panel(
                RightModuleId::Terminal,
                terminal_panel.root.clone().upcast(),
                shell_widgets.tab_term_btn,
                shell_widgets.title_term,
                shell_widgets.badge_term,
            ),
        );

        let agent_subagents: Rc<RefCell<Vec<SubagentItem>>> = Rc::new(RefCell::new(Vec::new()));

        let mode_btn = shell_widgets.mode_btn.clone();
        let pane = Self {
            root: shell_widgets.root,
            modules_host: shell_widgets.modules_host,
            mode_btn: shell_widgets.mode_btn,
            modules_menu_box: shell_widgets.modules_menu_box,
            modules: Rc::new(RefCell::new(mod_map)),
            layout: Rc::new(RefCell::new(RightPaneLayout::default())),
            active_module: Rc::new(Cell::new(RightModuleId::Preview)),
            suppress_layout_events: Rc::new(Cell::new(false)),
            paned_save_timer: Rc::new(RefCell::new(None)),
            preview_stack: preview_widgets.stack.clone(),
            tab_view: preview_widgets.tab_view.clone(),
            tab_state: Rc::new(RefCell::new(PreviewTabState::new())),
            tab_pages: Rc::new(RefCell::new(HashMap::new())),
            context_menu_tab_id: Rc::new(RefCell::new(None)),
            tab_menu_close_others_btn: preview_widgets.menu_close_others_btn.clone(),
            ctx_close_others_action: preview_widgets.ctx_close_others_action.clone(),
            files_panel,
            objects_list: objects_widgets.list.clone(),
            objects_scroll: objects_widgets.scroll.clone(),
            objects_empty: objects_widgets.empty.clone(),
            git_panel,
            review_comments,
            artifact_versions: Rc::new(RefCell::new(
                viewer::versions::ArtifactVersionHistory::new(),
            )),
            workspace_cwd: Rc::new(RefCell::new(PathBuf::new())),
            agent_empty: agent_widgets.empty.clone(),
            agent_todo_section: agent_widgets.todo_section.clone(),
            agent_todo_hdr: agent_widgets.todo_hdr.clone(),
            agent_todo_box: agent_widgets.todo_box.clone(),
            agent_subagents_section: agent_widgets.subagents_section.clone(),
            agent_subagents_hdr: agent_widgets.subagents_hdr.clone(),
            agent_subagents_list: agent_widgets.subagents_list.clone(),
            agent_subagents: Rc::clone(&agent_subagents),
            agent_dispatch: Rc::new(RefCell::new(None)),
            terminal_panel,
            items: Rc::new(RefCell::new(Vec::new())),
            code_line_numbers,
            event_handler: Rc::clone(&event_handler),
        };

        wire_resize_handle(&shell_widgets.resize_handle, &event_handler);
        pane.wire_shell_controls(&mode_btn);
        pane.wire_preview_tabs(&preview_widgets);

        {
            let pane_show = pane.clone();
            let pane_badge = pane.clone();
            *pane.agent_dispatch.borrow_mut() = Some(agent_panel::AgentPanelCallbacks {
                show_item: Rc::new(move |item| pane_show.show_item(item)),
                set_badge: Rc::new(move |count| {
                    pane_badge.set_module_badge(RightModuleId::Agent, count);
                }),
            });
            let dispatch_destroy = Rc::clone(&pane.agent_dispatch);
            pane.root.connect_destroy(move |_| {
                *dispatch_destroy.borrow_mut() = None;
            });
        }

        agent_panel::wire_agent_panel(&agent_widgets, &pane, &agent_subagents, &event_handler);
        objects::wire_objects_panel(&objects_widgets, &pane);

        pane.sync_tab_chrome();
        pane.rebuild_layout(false);
        pane
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_layout(&self, layout: RightPaneLayout) {
        let norm = layout.normalized();
        self.active_module.set(norm.active_module);
        *self.layout.borrow_mut() = norm;
        self.rebuild_layout(false);
    }

    pub fn current_layout(&self) -> RightPaneLayout {
        self.layout.borrow().normalized()
    }

    pub fn connect_event<F: Fn(PreviewEvent) + 'static>(&self, cb: F) {
        *self.event_handler.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) fn emit(&self, ev: PreviewEvent) {
        emit_preview_event(&self.event_handler, ev);
    }

    pub fn set_workspace(&self, cwd: &Path, additional_dirs: &[String]) {
        *self.workspace_cwd.borrow_mut() = cwd.to_path_buf();
        self.terminal_panel.set_cwd(cwd);
        self.files_panel.set_workspace(cwd, additional_dirs);
    }

    pub fn set_files_additional_dirs(&self, additional_dirs: &[String]) {
        self.files_panel.set_additional_dirs(additional_dirs);
    }

    pub fn set_workspace_files(&self, files: &[String]) {
        self.files_panel.set_workspace_files(files);
    }

    pub fn show_files_tab(&self) {
        self.activate_module(RightModuleId::Files);
    }

    pub fn focus_files_filter(&self) {
        self.activate_module(RightModuleId::Files);
        self.files_panel.focus_filter();
    }

    pub fn show_git_tab(&self) {
        self.activate_module(RightModuleId::Git);
    }

    pub fn set_git_info(&self, info: Option<&GitRepoInfo>) {
        self.files_panel.set_git_info(info);
        self.terminal_panel
            .set_worktrees(info.map(|r| r.worktrees.as_slice()).unwrap_or(&[]));
        let badge = self.git_panel.set_git_info(info);
        self.set_module_badge(RightModuleId::Git, badge);
    }

    pub fn set_session_edited_paths(&self, paths: &[String]) {
        self.git_panel.set_session_edited_paths(paths);
    }

    pub fn set_git_log(&self, commits: &[GitCommitEntry]) {
        self.git_panel.set_git_log(commits);
    }

    pub fn set_git_stashes(&self, stashes: &[GitStashEntry]) {
        self.git_panel.set_git_stashes(stashes);
    }

    pub fn sync_review_comments(&self) {
        self.git_panel.sync_review_comments();
    }

    pub fn open_web_preview_url(&self, url: &str) {
        let normalized = viewer::web_preview::normalize_preview_url(url)
            .unwrap_or_else(|| "http://localhost:3000".to_string());
        let title = normalized
            .strip_prefix("http://")
            .or_else(|| normalized.strip_prefix("https://"))
            .unwrap_or(&normalized)
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| i18n::t("preview.web.default_title"))
            .to_string();
        let item = PreviewItem {
            id: format!("web:{normalized}"),
            title,
            subtitle: Some(normalized.clone()),
            icon_name: "agy-world-symbolic",
            badge: Some("web".to_string()),
            kind: PreviewObjectKind::WebPreview {
                url: Some(normalized),
                html_path: None,
            },
        };
        self.show_item(item);
    }

    pub fn show_agent_tab(&self) {
        self.activate_module(RightModuleId::Agent);
    }

    pub fn show_terminal_tab(&self) {
        self.set_terminal_drawer_open(true);
    }

    /// Toggles the bottom Terminal drawer (or Terminal panel in Stacked mode).
    /// Returns `true` if the terminal is now open.
    pub fn toggle_terminal_drawer(&self) -> bool {
        let open_now = {
            let lay = self.layout.borrow();
            if lay.is_stacked() {
                let is_open = !lay.hidden_modules.contains(&RightModuleId::Terminal)
                    && !lay.collapsed_modules.contains(&RightModuleId::Terminal);
                !is_open
            } else {
                !lay.terminal_drawer_open
            }
        };
        self.set_terminal_drawer_open(open_now);
        open_now
    }

    pub(super) fn set_module_badge(&self, id: RightModuleId, count: Option<usize>) {
        if let Some(panel) = self.modules.borrow().get(&id) {
            match count.filter(|&c| c > 0) {
                Some(n) => {
                    let s = n.to_string();
                    panel.badge_label.set_label(&s);
                    panel.badge_label.set_visible(true);
                    panel.tab_badge.set_label(&s);
                    panel.tab_badge.set_visible(true);
                }
                None => {
                    panel.badge_label.set_visible(false);
                    panel.tab_badge.set_visible(false);
                }
            }
        }
    }
}

pub(super) fn build_empty_placeholder_parts(
    icon_name: &str,
    title: &str,
    description: &str,
) -> (gtk::Box, gtk::Label, gtk::Label) {
    let box_el = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .vexpand(true)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(22)
        .margin_end(22)
        .build();
    let ic = gtk::Image::builder()
        .icon_name(icon_name)
        .pixel_size(26)
        .css_classes(["dim-label"])
        .build();
    let t = gtk::Label::builder()
        .label(title)
        .css_classes(["heading"])
        .build();
    let d = gtk::Label::builder()
        .label(description)
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label", "caption"])
        .build();
    box_el.append(&ic);
    box_el.append(&t);
    box_el.append(&d);
    (box_el, t, d)
}

pub(super) fn build_empty_placeholder(
    icon_name: &str,
    title: &str,
    description: &str,
) -> gtk::Box {
    build_empty_placeholder_parts(icon_name, title, description).0
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{PreviewEvent, PreviewEventHandler, emit_preview_event};

    #[test]
    fn preview_emit_is_reentrant_when_replacing_handler_and_reemitting() {
        let handler: PreviewEventHandler = Rc::new(RefCell::new(None));
        let seen: Rc<RefCell<Vec<PreviewEvent>>> = Rc::new(RefCell::new(Vec::new()));

        let h_inner = Rc::clone(&handler);
        let seen_inner = Rc::clone(&seen);
        *handler.borrow_mut() = Some(Rc::new(move |ev| {
            seen_inner.borrow_mut().push(ev.clone());
            if matches!(ev, PreviewEvent::RefreshGit) {
                let seen_nested = Rc::clone(&seen_inner);
                *h_inner.borrow_mut() = Some(Rc::new(move |nested| {
                    seen_nested.borrow_mut().push(nested);
                }));
                emit_preview_event(&h_inner, PreviewEvent::Close);
            }
        }));

        emit_preview_event(&handler, PreviewEvent::RefreshGit);

        assert_eq!(
            *seen.borrow(),
            vec![PreviewEvent::RefreshGit, PreviewEvent::Close]
        );
    }
}
