mod agent_panel;
pub(crate) mod file_tree;
mod files_panel;
mod git_panel;
mod objects;
mod tabs;
mod terminal;
mod viewer;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::{gdk, gio, glib};
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{
    GitFileChange, PreviewItem, RightModuleId, RightPaneLayout, RightPaneMode, SubagentItem,
};

use self::tabs::PreviewTabState;

#[derive(Clone)]
pub(super) struct TabPageSlot {
    pub page: adw::TabPage,
    pub container: gtk::Box,
}

#[derive(Clone)]
struct ModulePanel {
    frame: gtk::Box,
    header: gtk::Box,
    toggle_btn: gtk::Button,
    chevron: gtk::Image,
    badge_label: gtk::Label,
    up_btn: gtk::Button,
    down_btn: gtk::Button,
    focus_btn: gtk::Button,
    hide_btn: gtk::Button,
    menu_popover: gtk::Popover,
    body: gtk::Widget,
    tab_btn: gtk::ToggleButton,
    tab_title: gtk::Label,
    tab_badge: gtk::Label,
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
    modules_host: gtk::Box,
    mode_btn: gtk::Button,
    modules_menu_box: gtk::Box,
    modules: Rc<RefCell<HashMap<RightModuleId, ModulePanel>>>,
    pub(super) layout: Rc<RefCell<RightPaneLayout>>,
    pub(super) active_module: Rc<Cell<RightModuleId>>,
    suppress_layout_events: Rc<Cell<bool>>,
    paned_save_timer: Rc<RefCell<Option<glib::SourceId>>>,
    pub(super) preview_stack: gtk::Stack,
    pub(super) tab_view: adw::TabView,
    pub(super) tab_state: Rc<RefCell<PreviewTabState>>,
    pub(super) tab_pages: Rc<RefCell<HashMap<String, TabPageSlot>>>,
    context_menu_tab_id: Rc<RefCell<Option<String>>>,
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
    term_drawer_title: gtk::Box,
    term_drawer_close_btn: gtk::Button,
    pub(super) term_cwd_label: gtk::Label,
    pub(super) term_output_view: gtk::TextView,
    pub(super) term_scroller: gtk::ScrolledWindow,
    pub(super) term_entry: gtk::Entry,
    pub(super) term_spinner: adw::Spinner,
    pub(super) term_last_output: Rc<RefCell<Option<(String, String)>>>,
    pub(super) term_attach_btn: gtk::Button,
    pub(super) items: Rc<RefCell<Vec<PreviewItem>>>,
    pub(super) code_line_numbers: Rc<Cell<bool>>,
    pub(super) on_toast: Rc<dyn Fn(&str)>,
    pub(super) on_open_file: Rc<dyn Fn(PathBuf)>,
    pub(super) on_open_uri: Rc<dyn Fn(&str)>,
    on_refresh_git: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_open_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>>,
    pub(super) on_stage_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>>,
    pub(super) on_revert_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>>,
    on_attach_git_diff: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_open_subagent: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>>,
    on_run_terminal: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_attach_terminal_output: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>>,
    on_layout_changed: Rc<RefCell<Option<Box<dyn Fn(RightPaneLayout)>>>>,
    on_resize_drag: Rc<RefCell<Option<Box<dyn Fn(f64, bool)>>>>,
}

impl PreviewPane {
    pub fn new<FClose, FToast, FOpenFile, FOpenUri>(
        on_close: FClose,
        on_toast: FToast,
        on_open_file: FOpenFile,
        on_open_uri: FOpenUri,
        code_line_numbers: Rc<Cell<bool>>,
    ) -> Self
    where
        FClose: Fn() + 'static,
        FToast: Fn(&str) + 'static,
        FOpenFile: Fn(PathBuf) + 'static,
        FOpenUri: Fn(&str) + 'static,
    {
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .show_title(false)
            .css_classes(["flat", "sidebar-headerbar", "preview-pane-header"])
            .build();

        let tabs_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-switcher"])
            .build();

        let make_icon_tab = |id: RightModuleId,
                             tooltip: &str|
         -> (gtk::ToggleButton, gtk::Label, gtk::Label) {
            let inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(5)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(id.icon_name());
            let title = gtk::Label::builder()
                .label(id.title())
                .visible(false)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(12)
                .css_classes(["caption", "workspace-tab-title"])
                .build();
            let badge = gtk::Label::builder()
                .label("")
                .visible(false)
                .css_classes(["caption", "vscode-rail-badge"])
                .build();
            inner.append(&ic);
            inner.append(&title);
            inner.append(&badge);

            let btn = gtk::ToggleButton::builder()
                .child(&inner)
                .tooltip_text(tooltip)
                .focus_on_click(false)
                .css_classes(["flat", "preview-icon-tab"])
                .build();
            (btn, title, badge)
        };

        let mut primary_tabs: HashMap<RightModuleId, (gtk::ToggleButton, gtk::Label, gtk::Label)> =
            HashMap::with_capacity(RightModuleId::PRIMARY.len());
        for id in RightModuleId::PRIMARY {
            let tab = make_icon_tab(id, id.title());
            tabs_box.append(&tab.0);
            primary_tabs.insert(id, tab);
        }

        header.pack_start(&tabs_box);

        let (tab_term_btn, title_term, badge_term) =
            make_icon_tab(RightModuleId::Terminal, "Терминал (Ctrl+`)");
        tab_term_btn.add_css_class("workspace-terminal-toggle");

        let header_sep = gtk::Separator::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(2)
            .margin_end(2)
            .build();

        let mode_btn = gtk::Button::builder()
            .icon_name("view-list-symbolic")
            .tooltip_text("Многопанельный стек (сейчас: Рабочая область)")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();

        let modules_menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .width_request(232)
            .build();
        let modules_popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&modules_menu_box)
            .build();
        let modules_menu_btn = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .popover(&modules_popover)
            .tooltip_text("Настроить модули правой панели")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();

        let close_btn = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Скрыть правую панель (Ctrl+Shift+I)")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();
        close_btn.connect_clicked(move |_| on_close());

        header.pack_end(&close_btn);
        header.pack_end(&modules_menu_btn);
        header.pack_end(&mode_btn);
        header.pack_end(&header_sep);
        header.pack_end(&tab_term_btn);

        let on_toast_rc: Rc<dyn Fn(&str)> = Rc::new(on_toast);
        let on_open_file_rc: Rc<dyn Fn(PathBuf)> = Rc::new(on_open_file);

        // Module bodies
        let preview_widgets = build_preview_tabs_panel();
        let files_panel =
            files_panel::FilesPanel::new(Rc::clone(&on_toast_rc), Rc::clone(&on_open_file_rc));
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
            let (btn, title, badge) = primary_tabs.remove(&id).unwrap();
            mod_map.insert(id, build_module_panel(id, body, btn, title, badge));
        }
        mod_map.insert(
            RightModuleId::Terminal,
            build_module_panel(
                RightModuleId::Terminal,
                term_widgets.root.clone().upcast(),
                tab_term_btn,
                title_term,
                badge_term,
            ),
        );

        let modules_host = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["workspace-host"])
            .build();

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.set_hexpand(true);
        toolbar_view.set_vexpand(true);
        toolbar_view.add_top_bar(&header);
        toolbar_view.set_content(Some(&modules_host));

        // Left-edge draggable width resize handle (VS Code style)
        let resize_handle = gtk::Box::builder()
            .width_request(5)
            .vexpand(true)
            .tooltip_text("Потяните, чтобы изменить ширину панели")
            .css_classes(["pane-resize-handle"])
            .build();
        if let Some(cursor) = gdk::Cursor::from_name("ew-resize", None) {
            resize_handle.set_cursor(Some(&cursor));
        }

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["preview-pane"])
            .build();
        root.append(&resize_handle);
        root.append(&toolbar_view);

        let on_refresh_git: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_open_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>> =
            Rc::new(RefCell::new(None));
        let on_stage_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>> =
            Rc::new(RefCell::new(None));
        let on_revert_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>> =
            Rc::new(RefCell::new(None));
        let on_attach_git_diff: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_open_subagent: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>> =
            Rc::new(RefCell::new(None));
        let on_run_terminal: Rc<RefCell<Option<Box<dyn Fn(String)>>>> =
            Rc::new(RefCell::new(None));
        let on_attach_terminal_output: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>> =
            Rc::new(RefCell::new(None));
        let on_layout_changed: Rc<RefCell<Option<Box<dyn Fn(RightPaneLayout)>>>> =
            Rc::new(RefCell::new(None));
        let on_resize_drag: Rc<RefCell<Option<Box<dyn Fn(f64, bool)>>>> =
            Rc::new(RefCell::new(None));
        let git_changes: Rc<RefCell<Vec<GitFileChange>>> = Rc::new(RefCell::new(Vec::new()));
        let agent_subagents: Rc<RefCell<Vec<SubagentItem>>> = Rc::new(RefCell::new(Vec::new()));
        let term_last_output: Rc<RefCell<Option<(String, String)>>> = Rc::new(RefCell::new(None));

        let pane = Self {
            root,
            modules_host,
            mode_btn: mode_btn.clone(),
            modules_menu_box,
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
            on_toast: Rc::clone(&on_toast_rc),
            on_open_file: on_open_file_rc,
            on_open_uri: Rc::new(on_open_uri),
            on_refresh_git: Rc::clone(&on_refresh_git),
            on_open_git_change: Rc::clone(&on_open_git_change),
            on_stage_git_change,
            on_revert_git_change,
            on_attach_git_diff: Rc::clone(&on_attach_git_diff),
            on_open_subagent: Rc::clone(&on_open_subagent),
            on_run_terminal: Rc::clone(&on_run_terminal),
            on_attach_terminal_output: Rc::clone(&on_attach_terminal_output),
            on_layout_changed,
            on_resize_drag: Rc::clone(&on_resize_drag),
        };

        wire_resize_handle(&resize_handle, &on_resize_drag);
        pane.wire_shell_controls(&mode_btn);
        pane.wire_preview_tabs(&preview_widgets);

        terminal::wire_terminal_panel(
            &term_widgets,
            &term_last_output,
            &on_run_terminal,
            &on_attach_terminal_output,
        );
        agent_panel::wire_agent_panel(
            &agent_widgets,
            &pane,
            &agent_subagents,
            &on_open_subagent,
            &on_toast_rc,
        );
        git_panel::wire_git_panel(
            &git_widgets,
            &git_changes,
            &on_refresh_git,
            &on_attach_git_diff,
            &on_open_git_change,
        );
        objects::wire_objects_panel(&objects_widgets, &pane);

        pane.sync_tab_chrome();
        pane.rebuild_layout(false);
        pane
    }

    fn wire_preview_tabs(&self, widgets: &PreviewTabsWidgets) {
        // Sync active tab selection into pure state
        {
            let p = self.clone();
            self.tab_view.connect_selected_page_notify(move |tv| {
                if let Some(page) = tv.selected_page()
                    && let Some(id) = find_tab_id_for_page(&p.tab_pages, &page)
                {
                    p.tab_state.borrow_mut().select_id(&id);
                }
            });
        }

        // Sync drag-and-drop tab reordering into pure state
        {
            let p = self.clone();
            self.tab_view.connect_page_reordered(move |_tv, page, pos| {
                if let Some(id) = find_tab_id_for_page(&p.tab_pages, page) {
                    p.tab_state.borrow_mut().reorder(&id, pos as usize);
                }
            });
        }

        // Track which tab was right-clicked for the context menu
        {
            let p = self.clone();
            self.tab_view.connect_setup_menu(move |_tv, maybe_page| {
                if let Some(page) = maybe_page
                    && let Some(id) = find_tab_id_for_page(&p.tab_pages, page)
                {
                    *p.context_menu_tab_id.borrow_mut() = Some(id);
                    let count = p.tab_state.borrow().len();
                    p.ctx_close_others_action.set_enabled(count > 1);
                }
            });
        }

        // Handle tab close requests (middle-click, tab × button, Ctrl+W, Close Others/All)
        {
            let p = self.clone();
            self.tab_view.connect_close_page(move |tv, page| {
                if let Some(id) = find_tab_id_for_page(&p.tab_pages, page) {
                    p.tab_pages.borrow_mut().remove(&id);
                    p.tab_state.borrow_mut().close_id(&id);
                }
                tv.close_page_finish(page, true);
                p.sync_tab_chrome();
                glib::Propagation::Stop
            });
        }

        // Context menu actions (on right-clicked tab)
        {
            let p = self.clone();
            widgets.ctx_close_action.connect_activate(move |_, _| {
                let target_id = p
                    .context_menu_tab_id
                    .borrow()
                    .clone()
                    .or_else(|| p.tab_state.borrow().active_id().map(str::to_string));
                if let Some(id) = target_id {
                    p.close_tab_by_id(&id);
                }
            });
        }
        {
            let p = self.clone();
            widgets.ctx_close_others_action.connect_activate(move |_, _| {
                let target_id = p
                    .context_menu_tab_id
                    .borrow()
                    .clone()
                    .or_else(|| p.tab_state.borrow().active_id().map(str::to_string));
                if let Some(id) = target_id {
                    p.close_other_tabs(&id);
                }
            });
        }
        {
            let p = self.clone();
            widgets.ctx_close_all_action.connect_activate(move |_, _| {
                p.close_all_tabs();
            });
        }

        // End-action tab menu popover buttons (acting on active tab)
        {
            let p = self.clone();
            let pop = widgets.menu_popover.clone();
            widgets.menu_close_active_btn.connect_clicked(move |_| {
                pop.popdown();
                p.close_active_tab();
            });
        }
        {
            let p = self.clone();
            let pop = widgets.menu_popover.clone();
            widgets.menu_close_others_btn.connect_clicked(move |_| {
                pop.popdown();
                let active_id = p.tab_state.borrow().active_id().map(str::to_string);
                if let Some(id) = active_id {
                    p.close_other_tabs(&id);
                }
            });
        }
        {
            let p = self.clone();
            let pop = widgets.menu_popover.clone();
            widgets.menu_close_all_btn.connect_clicked(move |_| {
                pop.popdown();
                p.close_all_tabs();
            });
        }
    }

    fn wire_shell_controls(&self, mode_btn: &gtk::Button) {
        // Wire top bar module buttons
        for id in RightModuleId::ALL {
            let p = self.clone();
            let btn = self.modules.borrow().get(&id).unwrap().tab_btn.clone();
            btn.connect_toggled(move |b| {
                if p.suppress_layout_events.get() {
                    return;
                }
                let is_active = b.is_active();
                if id.is_terminal() {
                    p.set_terminal_drawer_open(is_active);
                    return;
                }
                let is_stacked = p.layout.borrow().is_stacked();
                if is_stacked {
                    p.set_module_collapsed(id, !is_active);
                } else if is_active {
                    p.activate_module(id);
                } else {
                    // Keep the active primary tab checked in Workspace mode
                    p.suppress_layout_events.set(true);
                    b.set_active(true);
                    p.suppress_layout_events.set(false);
                }
            });
        }

        // Wire Terminal drawer close button (Workspace mode)
        {
            let p = self.clone();
            self.term_drawer_close_btn.connect_clicked(move |_| {
                p.set_terminal_drawer_open(false);
            });
        }

        // Wire per-module card header controls (Stacked mode: collapse, focus, menu up/down/hide)
        for id in RightModuleId::ALL {
            let panel = self.modules.borrow().get(&id).unwrap().clone();
            {
                let p = self.clone();
                panel.toggle_btn.connect_clicked(move |_| {
                    p.toggle_module_collapsed(id);
                });
            }
            {
                let p = self.clone();
                let pop = panel.menu_popover.clone();
                panel.up_btn.connect_clicked(move |_| {
                    pop.popdown();
                    p.move_module(id, -1);
                });
            }
            {
                let p = self.clone();
                let pop = panel.menu_popover.clone();
                panel.down_btn.connect_clicked(move |_| {
                    pop.popdown();
                    p.move_module(id, 1);
                });
            }
            {
                let p = self.clone();
                let pop = panel.menu_popover.clone();
                panel.hide_btn.connect_clicked(move |_| {
                    pop.popdown();
                    p.set_module_visible(id, false);
                });
            }
            {
                let p = self.clone();
                panel.focus_btn.connect_clicked(move |_| {
                    p.isolate_module_in_workspace(id);
                });
            }
        }

        // Wire layout mode toggle (Workspace <-> Stacked)
        {
            let p = self.clone();
            mode_btn.connect_clicked(move |_| {
                {
                    let mut lay = p.layout.borrow_mut();
                    lay.mode = match lay.mode {
                        RightPaneMode::Workspace => RightPaneMode::Stacked,
                        RightPaneMode::Stacked => RightPaneMode::Workspace,
                    };
                }
                p.rebuild_layout(true);
            });
        }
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

    fn schedule_layout_persist(&self) {
        if let Some(src) = self.paned_save_timer.borrow_mut().take() {
            src.remove();
        }
        let p = self.clone();
        let src = glib::timeout_add_local_once(Duration::from_millis(280), move || {
            *p.paned_save_timer.borrow_mut() = None;
            let lay = p.layout.borrow().normalized();
            if let Some(cb) = p.on_layout_changed.borrow().as_ref() {
                cb(lay);
            }
        });
        *self.paned_save_timer.borrow_mut() = Some(src);
    }

    fn record_paned_position(&self, id: RightModuleId, pos: i32) {
        if self.layout.borrow_mut().set_paned_position(id, pos) {
            self.schedule_layout_persist();
        }
    }

    fn record_terminal_drawer_position(&self, pos: i32) {
        if self.layout.borrow_mut().set_terminal_drawer_position(pos) {
            self.schedule_layout_persist();
        }
    }

    pub fn connect_layout_changed<F: Fn(RightPaneLayout) + 'static>(&self, cb: F) {
        *self.on_layout_changed.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_resize_drag<F: Fn(f64, bool) + 'static>(&self, cb: F) {
        *self.on_resize_drag.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_refresh_git<F: Fn() + 'static>(&self, cb: F) {
        *self.on_refresh_git.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_open_git_change<F: Fn(String, bool) + 'static>(&self, cb: F) {
        *self.on_open_git_change.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_stage_git_change<F: Fn(String, bool) + 'static>(&self, cb: F) {
        *self.on_stage_git_change.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_revert_git_change<F: Fn(String, bool) + 'static>(&self, cb: F) {
        *self.on_revert_git_change.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_attach_git_diff<F: Fn() + 'static>(&self, cb: F) {
        *self.on_attach_git_diff.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_open_subagent<F: Fn(String, String) + 'static>(&self, cb: F) {
        *self.on_open_subagent.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_run_terminal<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_run_terminal.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_attach_terminal_output<F: Fn(String, String) + 'static>(&self, cb: F) {
        *self.on_attach_terminal_output.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_open_workspace_file<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        self.files_panel.connect_open_workspace_file(cb);
    }

    pub fn connect_mention_path<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        self.files_panel.connect_mention_path(cb);
    }

    pub fn connect_workspace_fs_changed<F: Fn(bool) + 'static>(&self, cb: F) {
        self.files_panel.connect_fs_changed(cb);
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

    fn focus_terminal_input(&self) {
        let e = self.term_entry.clone();
        glib::idle_add_local_once(move || {
            e.grab_focus();
        });
    }

    fn set_terminal_drawer_open(&self, open: bool) {
        let changed = {
            let mut lay = self.layout.borrow_mut();
            if lay.is_stacked() {
                let mut c = false;
                if open {
                    if let Some(pos) = lay
                        .hidden_modules
                        .iter()
                        .position(|&m| m == RightModuleId::Terminal)
                    {
                        lay.hidden_modules.remove(pos);
                        c = true;
                    }
                    if let Some(pos) = lay
                        .collapsed_modules
                        .iter()
                        .position(|&m| m == RightModuleId::Terminal)
                    {
                        lay.collapsed_modules.remove(pos);
                        c = true;
                    }
                } else if !lay.collapsed_modules.contains(&RightModuleId::Terminal) {
                    lay.collapsed_modules.push(RightModuleId::Terminal);
                    c = true;
                }
                c
            } else if lay.terminal_drawer_open != open {
                lay.terminal_drawer_open = open;
                true
            } else {
                false
            }
        };
        self.rebuild_layout(changed);
        if open {
            self.focus_terminal_input();
        }
    }

    pub(super) fn activate_module(&self, id: RightModuleId) {
        if id.is_terminal() {
            self.set_terminal_drawer_open(true);
            return;
        }
        let mut changed = false;
        {
            let mut lay = self.layout.borrow_mut();
            if let Some(pos) = lay.hidden_modules.iter().position(|&m| m == id) {
                lay.hidden_modules.remove(pos);
                changed = true;
            }
            if lay.is_stacked() {
                if let Some(pos) = lay.collapsed_modules.iter().position(|&m| m == id) {
                    lay.collapsed_modules.remove(pos);
                    changed = true;
                }
            } else if lay.active_module != id {
                lay.active_module = id;
                changed = true;
            }
        }
        self.active_module.set(id);
        self.rebuild_layout(changed);
    }

    fn isolate_module_in_workspace(&self, id: RightModuleId) {
        {
            let mut lay = self.layout.borrow_mut();
            lay.mode = RightPaneMode::Workspace;
            lay.hidden_modules.retain(|&m| m != id);
            if id.is_terminal() {
                lay.terminal_drawer_open = true;
            } else {
                lay.active_module = id;
            }
        }
        if !id.is_terminal() {
            self.active_module.set(id);
        }
        self.rebuild_layout(true);
        if id.is_terminal() {
            self.focus_terminal_input();
        }
    }

    fn toggle_module_collapsed(&self, id: RightModuleId) {
        let now_collapsed = !self.layout.borrow().collapsed_modules.contains(&id);
        self.set_module_collapsed(id, now_collapsed);
    }

    fn set_module_collapsed(&self, id: RightModuleId, collapsed: bool) {
        let changed = {
            let mut lay = self.layout.borrow_mut();
            if collapsed {
                if !lay.collapsed_modules.contains(&id) {
                    lay.collapsed_modules.push(id);
                    true
                } else {
                    false
                }
            } else {
                let mut c = false;
                if let Some(pos) = lay.hidden_modules.iter().position(|&m| m == id) {
                    lay.hidden_modules.remove(pos);
                    c = true;
                }
                if let Some(pos) = lay.collapsed_modules.iter().position(|&m| m == id) {
                    lay.collapsed_modules.remove(pos);
                    c = true;
                }
                c
            }
        };
        if changed {
            self.rebuild_layout(true);
        }
    }

    fn set_module_visible(&self, id: RightModuleId, visible: bool) {
        {
            let mut lay = self.layout.borrow_mut();
            if visible {
                lay.hidden_modules.retain(|&m| m != id);
            } else {
                // Keep at least one primary module visible
                if !id.is_terminal() {
                    let visible_primary = lay
                        .module_order
                        .iter()
                        .filter(|m| !m.is_terminal() && !lay.hidden_modules.contains(m))
                        .count();
                    if visible_primary <= 1 {
                        (self.on_toast)("Должен остаться хотя бы один основной модуль");
                        self.rebuild_modules_menu();
                        return;
                    }
                }
                if !lay.hidden_modules.contains(&id) {
                    lay.hidden_modules.push(id);
                }
            }
        }
        self.rebuild_layout(true);
    }

    fn move_module(&self, id: RightModuleId, delta: isize) {
        let moved = {
            let mut lay = self.layout.borrow_mut();
            let visible_ids: Vec<RightModuleId> = lay
                .module_order
                .iter()
                .copied()
                .filter(|m| !lay.hidden_modules.contains(m))
                .collect();
            let Some(vis_pos) = visible_ids.iter().position(|&m| m == id) else {
                return;
            };
            let target_vis = vis_pos as isize + delta;
            if target_vis < 0 || target_vis >= visible_ids.len() as isize {
                return;
            }
            let neighbor = visible_ids[target_vis as usize];
            let p1 = lay.module_order.iter().position(|&m| m == id);
            let p2 = lay.module_order.iter().position(|&m| m == neighbor);
            if let (Some(i1), Some(i2)) = (p1, p2) {
                lay.module_order.swap(i1, i2);
                true
            } else {
                false
            }
        };
        if moved {
            self.rebuild_layout(true);
        }
    }

    fn rebuild_layout(&self, emit_change: bool) {
        let lay = self.layout.borrow().normalized();
        *self.layout.borrow_mut() = lay.clone();
        let active = lay.resolved_primary_module();
        self.active_module.set(active);

        // Update header mode icon
        if lay.is_stacked() {
            self.mode_btn.set_icon_name("view-paged-symbolic");
            self.mode_btn
                .set_tooltip_text(Some("Режим рабочей области (сейчас: Многопанельный стек)"));
        } else {
            self.mode_btn.set_icon_name("view-list-symbolic");
            self.mode_btn
                .set_tooltip_text(Some("Многопанельный стек (сейчас: Рабочая область)"));
        }

        // Terminal drawer header chrome appears only in Workspace drawer mode
        let show_drawer_chrome = !lay.is_stacked();
        self.term_drawer_title.set_visible(show_drawer_chrome);
        self.term_drawer_close_btn.set_visible(show_drawer_chrome);

        // Detach every module frame cleanly from its previous parent (`modules_host` or ephemeral `Paned`)
        {
            let mods = self.modules.borrow();
            for panel in mods.values() {
                if let Some(parent) = panel.frame.parent() {
                    if let Ok(paned) = parent.clone().downcast::<gtk::Paned>() {
                        if paned.start_child().as_ref() == Some(panel.frame.upcast_ref()) {
                            paned.set_start_child(gtk::Widget::NONE);
                        }
                        if paned.end_child().as_ref() == Some(panel.frame.upcast_ref()) {
                            paned.set_end_child(gtk::Widget::NONE);
                        }
                    } else if let Ok(bx) = parent.downcast::<gtk::Box>() {
                        bx.remove(&panel.frame);
                    }
                }
            }
        }
        while let Some(c) = self.modules_host.first_child() {
            self.modules_host.remove(&c);
        }

        let visible_ids: Vec<RightModuleId> = lay
            .module_order
            .iter()
            .copied()
            .filter(|m| !lay.hidden_modules.contains(m))
            .collect();
        let visible_primary = lay.visible_primary_modules();

        // Sync top bar switcher buttons
        self.suppress_layout_events.set(true);
        {
            let mods = self.modules.borrow();
            for id in RightModuleId::ALL {
                let Some(p) = mods.get(&id) else {
                    continue;
                };
                if lay.is_stacked() {
                    let is_vis = visible_ids.contains(&id);
                    let is_open = is_vis && !lay.collapsed_modules.contains(&id);
                    p.tab_btn.set_visible(is_vis);
                    p.tab_btn.set_active(is_open);
                    p.tab_title.set_visible(false);
                } else if id.is_terminal() {
                    p.tab_btn.set_visible(true);
                    p.tab_btn.set_active(lay.terminal_drawer_open);
                    p.tab_title.set_visible(false);
                } else {
                    let is_vis = visible_primary.contains(&id);
                    let is_cur = id == active;
                    p.tab_btn.set_visible(is_vis);
                    p.tab_btn.set_active(is_cur);
                    p.tab_title.set_visible(is_cur);
                }
            }
        }
        self.suppress_layout_events.set(false);

        if lay.is_stacked() {
            let mods = self.modules.borrow();
            let mut entries: Vec<(RightModuleId, gtk::Widget, bool)> = Vec::new();
            let vis_len = visible_ids.len();
            for (idx, id) in visible_ids.iter().enumerate() {
                let Some(panel) = mods.get(id) else {
                    continue;
                };
                let collapsed = lay.collapsed_modules.contains(id);
                panel.header.set_visible(true);
                panel.body.set_visible(!collapsed);
                panel.frame.set_vexpand(!collapsed);
                if collapsed {
                    panel.frame.add_css_class("workspace-card-collapsed");
                } else {
                    panel.frame.remove_css_class("workspace-card-collapsed");
                }
                panel.chevron.set_icon_name(Some(if collapsed {
                    "pan-end-symbolic"
                } else {
                    "pan-down-symbolic"
                }));
                panel.up_btn.set_sensitive(idx > 0);
                panel.down_btn.set_sensitive(idx + 1 < vis_len);
                panel.focus_btn.set_visible(true);
                entries.push((*id, panel.frame.clone().upcast(), collapsed));
            }
            drop(mods);

            if let Some(root_widget) = self.build_paned_stack(&lay, entries) {
                self.modules_host.append(&root_widget);
            }
        } else {
            let (primary_frame, term_frame) = {
                let mods = self.modules.borrow();
                let primary = mods.get(&active).map(|p| {
                    p.header.set_visible(false);
                    p.body.set_visible(true);
                    p.frame.set_vexpand(true);
                    p.frame.remove_css_class("workspace-card-collapsed");
                    p.frame.clone()
                });
                let term = if lay.terminal_drawer_open {
                    mods.get(&RightModuleId::Terminal).map(|p| {
                        p.header.set_visible(false);
                        p.body.set_visible(true);
                        p.frame.set_vexpand(true);
                        p.frame.remove_css_class("workspace-card-collapsed");
                        p.frame.clone()
                    })
                } else {
                    None
                };
                (primary, term)
            };

            match (primary_frame, term_frame) {
                (Some(primary), Some(term)) => {
                    let split = self.build_workspace_terminal_split(&lay, primary, term);
                    self.modules_host.append(&split);
                }
                (Some(primary), None) => {
                    self.modules_host.append(&primary);
                }
                _ => {}
            }
        }

        self.rebuild_modules_menu();

        if emit_change {
            if let Some(src) = self.paned_save_timer.borrow_mut().take() {
                src.remove();
            }
            if let Some(cb) = self.on_layout_changed.borrow().as_ref() {
                cb(lay);
            }
        }
    }

    fn rebuild_modules_menu(&self) {
        while let Some(c) = self.modules_menu_box.first_child() {
            self.modules_menu_box.remove(&c);
        }

        let lay = self.layout.borrow().normalized();

        self.modules_menu_box.append(
            &gtk::Label::builder()
                .label("Режим панели")
                .halign(gtk::Align::Start)
                .css_classes(["caption", "dim-label", "composer-ac-header"])
                .build(),
        );

        let mode_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .margin_start(6)
            .margin_end(6)
            .margin_bottom(4)
            .css_classes(["linked"])
            .build();
        let ws_btn = gtk::ToggleButton::builder()
            .label("Рабочая")
            .active(!lay.is_stacked())
            .hexpand(true)
            .focus_on_click(false)
            .css_classes(["caption"])
            .build();
        let stack_btn = gtk::ToggleButton::builder()
            .label("Стек")
            .active(lay.is_stacked())
            .group(&ws_btn)
            .hexpand(true)
            .focus_on_click(false)
            .css_classes(["caption"])
            .build();
        {
            let p = self.clone();
            ws_btn.connect_toggled(move |b| {
                if b.is_active() && p.layout.borrow().is_stacked() {
                    p.layout.borrow_mut().mode = RightPaneMode::Workspace;
                    p.rebuild_layout(true);
                }
            });
        }
        {
            let p = self.clone();
            stack_btn.connect_toggled(move |b| {
                if b.is_active() && !p.layout.borrow().is_stacked() {
                    p.layout.borrow_mut().mode = RightPaneMode::Stacked;
                    p.rebuild_layout(true);
                }
            });
        }
        mode_row.append(&ws_btn);
        mode_row.append(&stack_btn);
        self.modules_menu_box.append(&mode_row);

        self.modules_menu_box.append(
            &gtk::Separator::builder()
                .orientation(gtk::Orientation::Horizontal)
                .margin_top(2)
                .margin_bottom(2)
                .build(),
        );

        self.modules_menu_box.append(
            &gtk::Label::builder()
                .label("Видимые модули")
                .halign(gtk::Align::Start)
                .css_classes(["caption", "dim-label", "composer-ac-header"])
                .build(),
        );

        for id in &lay.module_order {
            if !lay.is_stacked() && id.is_terminal() {
                continue;
            }
            let is_visible = !lay.hidden_modules.contains(id);
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_start(6)
                .margin_end(6)
                .margin_top(2)
                .margin_bottom(2)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(id.icon_name());
            ic.add_css_class("sidebar-nav-icon");
            let lbl = gtk::Label::builder()
                .label(id.title())
                .halign(gtk::Align::Start)
                .hexpand(true)
                .css_classes(["caption"])
                .build();
            let chk = gtk::CheckButton::builder()
                .active(is_visible)
                .focus_on_click(false)
                .build();
            let p = self.clone();
            let mod_id = *id;
            chk.connect_toggled(move |c| {
                p.set_module_visible(mod_id, c.is_active());
            });
            row.append(&ic);
            row.append(&lbl);
            row.append(&chk);
            self.modules_menu_box.append(&row);
        }

        if !lay.is_stacked() {
            let term_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_start(6)
                .margin_end(6)
                .margin_top(2)
                .margin_bottom(2)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(RightModuleId::Terminal.icon_name());
            ic.add_css_class("sidebar-nav-icon");
            let lbl = gtk::Label::builder()
                .label("Нижний терминал (Ctrl+`)")
                .halign(gtk::Align::Start)
                .hexpand(true)
                .css_classes(["caption"])
                .build();
            let chk = gtk::CheckButton::builder()
                .active(lay.terminal_drawer_open)
                .focus_on_click(false)
                .build();
            let p = self.clone();
            chk.connect_toggled(move |c| {
                p.set_terminal_drawer_open(c.is_active());
            });
            term_row.append(&ic);
            term_row.append(&lbl);
            term_row.append(&chk);
            self.modules_menu_box.append(&term_row);
        }

        self.modules_menu_box.append(
            &gtk::Separator::builder()
                .orientation(gtk::Orientation::Horizontal)
                .margin_top(4)
                .margin_bottom(2)
                .build(),
        );

        let reset_btn = gtk::Button::builder()
            .label("Сбросить расположение")
            .focus_on_click(false)
            .css_classes(["flat", "caption"])
            .build();
        let p_reset = self.clone();
        reset_btn.connect_clicked(move |_| {
            *p_reset.layout.borrow_mut() = RightPaneLayout::default();
            p_reset.rebuild_layout(true);
        });
        self.modules_menu_box.append(&reset_btn);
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

fn build_module_panel(
    id: RightModuleId,
    body: gtk::Widget,
    tab_btn: gtk::ToggleButton,
    tab_title: gtk::Label,
    tab_badge: gtk::Label,
) -> ModulePanel {
    let frame = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["workspace-zone-card"])
        .build();

    let hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-card-header"])
        .build();

    let chevron = gtk::Image::from_icon_name("pan-down-symbolic");
    chevron.add_css_class("dim-label");
    let icon = gtk::Image::from_icon_name(id.icon_name());
    icon.add_css_class("sidebar-nav-icon");
    let title_lbl = gtk::Label::builder()
        .label(id.title())
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "heading"])
        .build();
    let badge_label = gtk::Label::builder()
        .label("")
        .visible(false)
        .css_classes(["caption", "vscode-section-badge"])
        .build();

    let toggle_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    toggle_inner.append(&chevron);
    toggle_inner.append(&icon);
    toggle_inner.append(&title_lbl);
    toggle_inner.append(&badge_label);

    let toggle_btn = gtk::Button::builder()
        .child(&toggle_inner)
        .hexpand(true)
        .focus_on_click(false)
        .css_classes(["flat", "vscode-section-toggle"])
        .build();

    let focus_btn = gtk::Button::builder()
        .icon_name("view-fullscreen-symbolic")
        .tooltip_text("Открыть в режиме рабочей области")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    // Compact overflow popover for reorder & hide (avoids micro-button clutter on every header)
    let menu_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();

    let make_action_row = |icon_name: &str, text: &str| -> gtk::Button {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ic = gtk::Image::from_icon_name(icon_name);
        ic.add_css_class("sidebar-nav-icon");
        let lbl = gtk::Label::builder()
            .label(text)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["caption"])
            .build();
        row.append(&ic);
        row.append(&lbl);
        gtk::Button::builder()
            .child(&row)
            .focus_on_click(false)
            .css_classes(["flat", "preview-tab-action-row"])
            .build()
    };

    let up_btn = make_action_row("go-up-symbolic", "Переместить выше");
    let down_btn = make_action_row("go-down-symbolic", "Переместить ниже");
    let hide_btn = make_action_row("window-close-symbolic", "Скрыть модуль");
    menu_box.append(&up_btn);
    menu_box.append(&down_btn);
    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_box.append(&hide_btn);

    let menu_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&menu_box)
        .build();
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .popover(&menu_popover)
        .tooltip_text("Действия с модулем")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    hdr.append(&toggle_btn);
    hdr.append(&focus_btn);
    hdr.append(&menu_btn);

    frame.append(&hdr);
    frame.append(&body);

    ModulePanel {
        frame,
        header: hdr,
        toggle_btn,
        chevron,
        badge_label,
        up_btn,
        down_btn,
        focus_btn,
        hide_btn,
        menu_popover,
        body,
        tab_btn,
        tab_title,
        tab_badge,
    }
}

fn wire_resize_handle(
    resize_handle: &gtk::Box,
    on_resize_drag: &Rc<RefCell<Option<Box<dyn Fn(f64, bool)>>>>,
) {
    let drag = gtk::GestureDrag::new();
    let cb_slot = Rc::clone(on_resize_drag);
    let prev_root_x = Rc::new(Cell::new(None::<f64>));
    let handle_start = resize_handle.clone();
    let prev_start = Rc::clone(&prev_root_x);
    drag.connect_drag_begin(move |_, sx, sy| {
        let x = handle_start.root().and_then(|root| {
            let pt = gtk::graphene::Point::new(sx as f32, sy as f32);
            handle_start
                .compute_point(&root, &pt)
                .map(|p| f64::from(p.x()))
        });
        prev_start.set(x);
    });
    let cb_upd = Rc::clone(&cb_slot);
    let handle_upd = resize_handle.clone();
    let prev_upd = Rc::clone(&prev_root_x);
    drag.connect_drag_update(move |g, dx, dy| {
        let Some(root) = handle_upd.root() else {
            return;
        };
        let (sx, sy) = g.start_point().unwrap_or((0.0, 0.0));
        let pt = gtk::graphene::Point::new((sx + dx) as f32, (sy + dy) as f32);
        let Some(cur_x) = handle_upd.compute_point(&root, &pt).map(|p| f64::from(p.x())) else {
            return;
        };
        if let Some(prev_x) = prev_upd.get() {
            let delta = cur_x - prev_x;
            if delta.abs() > 0.5 {
                prev_upd.set(Some(cur_x));
                if let Some(cb) = cb_upd.borrow().as_ref() {
                    cb(delta, false);
                }
            }
        } else {
            prev_upd.set(Some(cur_x));
        }
    });
    let prev_end = Rc::clone(&prev_root_x);
    drag.connect_drag_end(move |_, _, _| {
        prev_end.set(None);
        if let Some(cb) = cb_slot.borrow().as_ref() {
            cb(0.0, true);
        }
    });
    resize_handle.add_controller(drag);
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

pub(super) fn build_empty_placeholder(icon_name: &str, title: &str, description: &str) -> gtk::Box {
    build_empty_placeholder_parts(icon_name, title, description).0
}

impl PreviewPane {
    fn build_workspace_terminal_split(
        &self,
        lay: &RightPaneLayout,
        primary: gtk::Box,
        term: gtk::Box,
    ) -> gtk::Paned {
        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Vertical)
            .wide_handle(true)
            .start_child(&primary)
            .end_child(&term)
            .resize_start_child(true)
            .resize_end_child(true)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["workspace-paned"])
            .build();

        if let Some(saved) = lay.terminal_drawer_position {
            paned.set_position(saved);
        }

        let settled = Rc::new(Cell::new(false));
        {
            let p_map = self.clone();
            let settled_map = Rc::clone(&settled);
            paned.connect_map(move |w| {
                settled_map.set(false);
                if let Some(saved) = p_map.layout.borrow().terminal_drawer_position {
                    w.set_position(saved);
                }
                let weak_alloc = w.downgrade();
                let p_alloc = p_map.clone();
                glib::idle_add_local_once(move || {
                    if let Some(w_alive) = weak_alloc.upgrade()
                        && w_alive.is_mapped()
                    {
                        let h = w_alive.height();
                        if h >= 200 {
                            let target = p_alloc.layout.borrow().resolved_terminal_split(h);
                            w_alive.set_position(target);
                        }
                    }
                });
                let weak = w.downgrade();
                let settled_tick = Rc::clone(&settled_map);
                glib::timeout_add_local_once(Duration::from_millis(160), move || {
                    if let Some(w_alive) = weak.upgrade()
                        && w_alive.is_mapped()
                    {
                        settled_tick.set(true);
                    }
                });
            });
        }
        {
            let settled_unmap = Rc::clone(&settled);
            paned.connect_unmap(move |_| {
                settled_unmap.set(false);
            });
        }
        {
            let p_pos = self.clone();
            let settled_pos = Rc::clone(&settled);
            paned.connect_position_notify(move |w| {
                if !settled_pos.get()
                    || p_pos.suppress_layout_events.get()
                    || !w.is_mapped()
                    || w.height() < 160
                {
                    return;
                }
                let pos = w.position();
                if pos >= RightPaneLayout::PANED_MIN_POSITION {
                    p_pos.record_terminal_drawer_position(pos);
                }
            });
        }

        paned
    }

    fn build_paned_stack(
        &self,
        lay: &RightPaneLayout,
        entries: Vec<(RightModuleId, gtk::Widget, bool)>,
    ) -> Option<gtk::Widget> {
        if entries.is_empty() {
            return None;
        }
        let meta: Vec<(RightModuleId, bool)> = entries
            .iter()
            .map(|(id, _, collapsed)| (*id, *collapsed))
            .collect();
        let active_keys = RightPaneLayout::active_paned_splitter_keys(&meta);

        let mut iter = entries.into_iter().rev();
        let (_last_id, mut acc_widget, mut acc_collapsed) = iter.next()?;
        for (idx_from_bottom, (_top_id, top_widget, top_collapsed)) in iter.enumerate() {
            let splitter_idx = active_keys.len() - 1 - idx_from_bottom;
            let both_collapsed = top_collapsed && acc_collapsed;
            let paned = gtk::Paned::builder()
                .orientation(gtk::Orientation::Vertical)
                .wide_handle(true)
                .start_child(&top_widget)
                .end_child(&acc_widget)
                .resize_start_child(!top_collapsed)
                .resize_end_child(!acc_collapsed)
                .shrink_start_child(false)
                .shrink_end_child(false)
                .vexpand(!both_collapsed)
                .css_classes(["workspace-paned"])
                .build();

            if let Some(key_id) = active_keys[splitter_idx] {
                if let Some(saved_pos) = lay.paned_position(key_id) {
                    paned.set_position(saved_pos);
                }

                let settled = Rc::new(Cell::new(false));
                {
                    let p_map = self.clone();
                    let settled_map = Rc::clone(&settled);
                    paned.connect_map(move |w| {
                        settled_map.set(false);
                        if let Some(saved) = p_map.layout.borrow().paned_position(key_id) {
                            w.set_position(saved);
                        }
                        let weak = w.downgrade();
                        let settled_tick = Rc::clone(&settled_map);
                        glib::timeout_add_local_once(Duration::from_millis(160), move || {
                            if let Some(w_alive) = weak.upgrade()
                                && w_alive.is_mapped()
                            {
                                settled_tick.set(true);
                            }
                        });
                    });
                }
                {
                    let settled_unmap = Rc::clone(&settled);
                    paned.connect_unmap(move |_| {
                        settled_unmap.set(false);
                    });
                }
                {
                    let p_pos = self.clone();
                    let settled_pos = Rc::clone(&settled);
                    paned.connect_position_notify(move |w| {
                        if !settled_pos.get()
                            || p_pos.suppress_layout_events.get()
                            || !w.is_mapped()
                            || w.height() < 120
                        {
                            return;
                        }
                        let pos = w.position();
                        if pos >= 40 {
                            p_pos.record_paned_position(key_id, pos);
                        }
                    });
                }
            }

            acc_widget = paned.upcast();
            acc_collapsed = both_collapsed;
        }
        Some(acc_widget)
    }
}

struct PreviewTabsWidgets {
    stack: gtk::Stack,
    tab_view: adw::TabView,
    menu_popover: gtk::Popover,
    menu_close_active_btn: gtk::Button,
    menu_close_others_btn: gtk::Button,
    menu_close_all_btn: gtk::Button,
    ctx_close_action: gio::SimpleAction,
    ctx_close_others_action: gio::SimpleAction,
    ctx_close_all_action: gio::SimpleAction,
}

fn build_preview_tabs_panel() -> PreviewTabsWidgets {
    let empty = build_empty_placeholder(
        "agy-preview-symbolic",
        "Предпросмотр объекта",
        "Нажмите на капсулу diff, блок кода, изображение или ссылку на файл в чате, чтобы открыть во вкладке.",
    );

    let tab_view = adw::TabView::new();
    tab_view.set_vexpand(true);
    tab_view.set_hexpand(true);

    // Right-click context menu on tabs
    let ctx_menu = gio::Menu::new();
    ctx_menu.append(Some("Закрыть вкладку"), Some("preview-tab.ctx-close"));
    ctx_menu.append(Some("Закрыть другие"), Some("preview-tab.ctx-close-others"));
    ctx_menu.append(Some("Закрыть все"), Some("preview-tab.ctx-close-all"));
    tab_view.set_menu_model(Some(&ctx_menu));

    let ctx_group = gio::SimpleActionGroup::new();
    let ctx_close_action = gio::SimpleAction::new("ctx-close", None);
    let ctx_close_others_action = gio::SimpleAction::new("ctx-close-others", None);
    let ctx_close_all_action = gio::SimpleAction::new("ctx-close-all", None);
    ctx_close_others_action.set_enabled(false);
    ctx_group.add_action(&ctx_close_action);
    ctx_group.add_action(&ctx_close_others_action);
    ctx_group.add_action(&ctx_close_all_action);

    // End-action popover menu on the TabBar
    let menu_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();

    let make_menu_btn = |icon: &str, label: &str| -> gtk::Button {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ic = gtk::Image::from_icon_name(icon);
        ic.add_css_class("sidebar-nav-icon");
        let lbl = gtk::Label::builder()
            .label(label)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["caption"])
            .build();
        row.append(&ic);
        row.append(&lbl);
        gtk::Button::builder()
            .child(&row)
            .focus_on_click(false)
            .css_classes(["flat", "preview-tab-action-row"])
            .build()
    };

    let menu_close_active_btn = make_menu_btn("window-close-symbolic", "Закрыть вкладку (Ctrl+W)");
    let menu_close_others_btn = make_menu_btn("edit-clear-symbolic", "Закрыть другие");
    let menu_close_all_btn = make_menu_btn("edit-clear-all-symbolic", "Закрыть все");
    menu_close_others_btn.set_sensitive(false);

    menu_box.append(&menu_close_active_btn);
    menu_box.append(&menu_close_others_btn);
    menu_box.append(&menu_close_all_btn);

    let menu_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&menu_box)
        .build();

    let menu_btn = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .popover(&menu_popover)
        .tooltip_text("Действия со вкладками")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "preview-tab-menu-btn"])
        .build();

    let tab_bar = adw::TabBar::builder()
        .view(&tab_view)
        .autohide(false)
        .expand_tabs(false)
        .css_classes(["inline", "preview-tab-bar"])
        .build();
    tab_bar.set_end_action_widget(Some(&menu_btn));

    let tabs_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();
    tabs_box.insert_action_group("preview-tab", Some(&ctx_group));
    tabs_box.append(&tab_bar);
    tabs_box.append(&tab_view);

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::None)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&tabs_box, Some("tabs"));
    stack.set_visible_child_name("empty");

    PreviewTabsWidgets {
        stack,
        tab_view,
        menu_popover,
        menu_close_active_btn,
        menu_close_others_btn,
        menu_close_all_btn,
        ctx_close_action,
        ctx_close_others_action,
        ctx_close_all_action,
    }
}

fn find_tab_id_for_page(
    tab_pages: &Rc<RefCell<HashMap<String, TabPageSlot>>>,
    target: &adw::TabPage,
) -> Option<String> {
    tab_pages
        .borrow()
        .iter()
        .find_map(|(id, slot)| (slot.page == *target).then(|| id.clone()))
}
