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

use crate::state::{GitFileChange, PreviewItem, RightModuleId, RightPaneLayout, SubagentItem};

use self::shell::{ModulePanel, build_module_panel, build_shell_chrome, wire_resize_handle};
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
    AttachGitDiff,
    OpenSubagent {
        child_session_id: String,
        role: String,
    },
    RunTerminal(String),
    AttachTerminalOutput {
        command: String,
        output: String,
    },
    OpenWorkspaceFile(PathBuf),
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

#[derive(Clone)]
pub(super) struct TabPageSlot {
    pub page: adw::TabPage,
    pub container: gtk::Box,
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
    pub(super) tab_pages: Rc<RefCell<HashMap<String, TabPageSlot>>>,
    pub(super) context_menu_tab_id: Rc<RefCell<Option<String>>>,
    pub(super) tab_menu_close_others_btn: gtk::Button,
    pub(super) ctx_close_others_action: gio::SimpleAction,
    files_panel: files_panel::FilesPanel,
    pub(super) objects_list: gtk::ListBox,
    pub(super) objects_scroll: gtk::ScrolledWindow,
    pub(super) objects_empty: gtk::Box,
    pub(super) git_branch_label: gtk::Label,
    pub(super) git_list: gtk::ListBox,
    pub(super) git_scroll: gtk::ScrolledWindow,
    pub(super) git_empty: gtk::Box,
    pub(super) git_empty_title: gtk::Label,
    pub(super) git_empty_desc: gtk::Label,
    pub(super) git_attach_btn: gtk::Button,
    pub(super) git_changes: Rc<RefCell<Vec<GitFileChange>>>,
    pub(super) agent_empty: gtk::Box,
    pub(super) agent_todo_section: gtk::Box,
    pub(super) agent_todo_hdr: gtk::Label,
    pub(super) agent_todo_box: gtk::Box,
    pub(super) agent_subagents_section: gtk::Box,
    pub(super) agent_subagents_hdr: gtk::Label,
    pub(super) agent_subagents_list: gtk::ListBox,
    pub(super) agent_subagents: Rc<RefCell<Vec<SubagentItem>>>,
    pub(super) term_drawer_title: gtk::Box,
    pub(super) term_drawer_close_btn: gtk::Button,
    pub(super) term_cwd_label: gtk::Label,
    pub(super) term_output_view: gtk::TextView,
    pub(super) term_scroller: gtk::ScrolledWindow,
    pub(super) term_entry: gtk::Entry,
    pub(super) term_spinner: adw::Spinner,
    pub(super) term_last_output: Rc<RefCell<Option<(String, String)>>>,
    pub(super) term_attach_btn: gtk::Button,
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
        let git_widgets = git_panel::build_git_panel();
        let agent_widgets = agent_panel::build_agent_panel();
        let term_widgets = terminal::build_terminal_panel();

        // Build framed module cards around each of the 6 module bodies
        let mut mod_map = HashMap::new();
        let primary_bodies: [(RightModuleId, gtk::Widget); 5] = [
            (RightModuleId::Preview, preview_widgets.stack.clone().upcast()),
            (RightModuleId::Files, files_panel.root.clone().upcast()),
            (RightModuleId::Objects, objects_widgets.root.clone().upcast()),
            (RightModuleId::Git, git_widgets.root.clone().upcast()),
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
                term_widgets.root.clone().upcast(),
                shell_widgets.tab_term_btn,
                shell_widgets.title_term,
                shell_widgets.badge_term,
            ),
        );

        let git_changes: Rc<RefCell<Vec<GitFileChange>>> = Rc::new(RefCell::new(Vec::new()));
        let agent_subagents: Rc<RefCell<Vec<SubagentItem>>> = Rc::new(RefCell::new(Vec::new()));
        let term_last_output: Rc<RefCell<Option<(String, String)>>> = Rc::new(RefCell::new(None));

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
            git_branch_label: git_widgets.branch_label.clone(),
            git_list: git_widgets.list.clone(),
            git_scroll: git_widgets.scroll.clone(),
            git_empty: git_widgets.empty.clone(),
            git_empty_title: git_widgets.empty_title.clone(),
            git_empty_desc: git_widgets.empty_desc.clone(),
            git_attach_btn: git_widgets.attach_btn.clone(),
            git_changes: Rc::clone(&git_changes),
            agent_empty: agent_widgets.empty.clone(),
            agent_todo_section: agent_widgets.todo_section.clone(),
            agent_todo_hdr: agent_widgets.todo_hdr.clone(),
            agent_todo_box: agent_widgets.todo_box.clone(),
            agent_subagents_section: agent_widgets.subagents_section.clone(),
            agent_subagents_hdr: agent_widgets.subagents_hdr.clone(),
            agent_subagents_list: agent_widgets.subagents_list.clone(),
            agent_subagents: Rc::clone(&agent_subagents),
            term_drawer_title: term_widgets.drawer_title.clone(),
            term_drawer_close_btn: term_widgets.drawer_close_btn.clone(),
            term_cwd_label: term_widgets.cwd_label.clone(),
            term_output_view: term_widgets.output_view.clone(),
            term_scroller: term_widgets.scroller.clone(),
            term_entry: term_widgets.entry.clone(),
            term_spinner: term_widgets.spinner.clone(),
            term_last_output: Rc::clone(&term_last_output),
            term_attach_btn: term_widgets.attach_btn.clone(),
            items: Rc::new(RefCell::new(Vec::new())),
            code_line_numbers,
            event_handler: Rc::clone(&event_handler),
        };

        wire_resize_handle(&shell_widgets.resize_handle, &event_handler);
        pane.wire_shell_controls(&mode_btn);
        pane.wire_preview_tabs(&preview_widgets);

        terminal::wire_terminal_panel(&term_widgets, &term_last_output, &event_handler);
        agent_panel::wire_agent_panel(&agent_widgets, &pane, &agent_subagents, &event_handler);
        git_panel::wire_git_panel(&git_widgets, &git_changes, &event_handler);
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
        self.set_terminal_cwd(cwd);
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
