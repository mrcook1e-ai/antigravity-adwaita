pub(in crate::ui::preview_pane) mod dev_servers;
mod links;
mod palette;
mod pty_tab;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{GitWorktreeEntry, compact_path, folder_display_name, normalize_dir_path};

use self::dev_servers::DevServersPanel;
use self::links::compile_search_regex;
use self::pty_tab::PtyTab;
use super::PreviewEventHandler;

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct TerminalPanel {
    pub root: gtk::Box,
    drawer_title: gtk::Box,
    drawer_close_btn: gtk::Button,
    cwd_label: gtk::Label,
    pty_mode_btn: gtk::ToggleButton,
    servers_mode_btn: gtk::ToggleButton,
    servers_badge_label: gtk::Label,
    send_sel_btn: gtk::Button,
    send_tail_btn: gtk::Button,
    search_toggle_btn: gtk::ToggleButton,
    clear_btn: gtk::Button,
    mode_stack: gtk::Stack,
    content_stack: gtk::Stack,
    dev_servers: DevServersPanel,
    empty_new_btn: gtk::Button,
    empty_wt_btn: gtk::MenuButton,
    empty_wt_box: gtk::Box,
    empty_wt_popover: gtk::Popover,
    worktree_btn: gtk::MenuButton,
    worktree_box: gtk::Box,
    worktree_popover: gtk::Popover,
    search_revealer: gtk::Revealer,
    search_entry: gtk::SearchEntry,
    case_btn: gtk::ToggleButton,
    tab_view: adw::TabView,
    tabs: Rc<RefCell<Vec<PtyTab>>>,
    workspace_cwd: Rc<RefCell<PathBuf>>,
    worktrees: Rc<RefCell<Vec<GitWorktreeEntry>>>,
    initial_spawn_done: Rc<Cell<bool>>,
    suppress_search_toggle: Rc<Cell<bool>>,
    event_handler: PreviewEventHandler,
}

impl TerminalPanel {
    pub fn new(event_handler: PreviewEventHandler) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();

        let hdr = build_header_widgets();
        let search = build_search_widgets();
        let tab_bar_widgets = build_tab_bar_widgets();
        let empty = build_empty_state_widgets();

        let tabs_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();
        tabs_box.append(&tab_bar_widgets.tab_bar);
        tabs_box.append(&search.revealer);
        tabs_box.append(&tab_bar_widgets.tab_view);

        let content_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::None)
            .vexpand(true)
            .hexpand(true)
            .build();
        content_stack.add_named(&empty.root, Some("empty"));
        content_stack.add_named(&tabs_box, Some("tabs"));
        content_stack.set_visible_child_name("empty");

        let dev_servers = DevServersPanel::new(Rc::clone(&event_handler));

        let mode_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::None)
            .vexpand(true)
            .hexpand(true)
            .build();
        mode_stack.add_named(&content_stack, Some("pty"));
        mode_stack.add_named(&dev_servers.root, Some("servers"));
        mode_stack.set_visible_child_name("pty");

        root.append(&hdr.root);
        root.append(&mode_stack);

        let panel = Self {
            root,
            drawer_title: hdr.drawer_title,
            drawer_close_btn: hdr.drawer_close_btn,
            cwd_label: hdr.cwd_label,
            pty_mode_btn: hdr.pty_mode_btn,
            servers_mode_btn: hdr.servers_mode_btn,
            servers_badge_label: hdr.servers_badge_label,
            send_sel_btn: hdr.send_sel_btn,
            send_tail_btn: hdr.send_tail_btn,
            search_toggle_btn: hdr.search_toggle_btn,
            clear_btn: hdr.clear_btn,
            mode_stack,
            content_stack,
            dev_servers,
            empty_new_btn: empty.new_btn,
            empty_wt_btn: empty.wt_btn,
            empty_wt_box: empty.wt_box,
            empty_wt_popover: empty.wt_popover,
            worktree_btn: tab_bar_widgets.worktree_btn,
            worktree_box: tab_bar_widgets.worktree_box,
            worktree_popover: tab_bar_widgets.worktree_popover,
            search_revealer: search.revealer,
            search_entry: search.entry,
            case_btn: search.case_btn,
            tab_view: tab_bar_widgets.tab_view,
            tabs: Rc::new(RefCell::new(Vec::new())),
            workspace_cwd: Rc::new(RefCell::new(PathBuf::new())),
            worktrees: Rc::new(RefCell::new(Vec::new())),
            initial_spawn_done: Rc::new(Cell::new(false)),
            suppress_search_toggle: Rc::new(Cell::new(false)),
            event_handler,
        };

        panel.wire_panel_controls(
            &tab_bar_widgets.new_tab_btn,
            &search.prev_btn,
            &search.next_btn,
            &search.close_btn,
        );
        panel
    }

    pub fn set_drawer_chrome(&self, show_drawer_chrome: bool) {
        self.drawer_title.set_visible(show_drawer_chrome);
        self.drawer_close_btn.set_visible(show_drawer_chrome);
    }

    pub fn connect_drawer_close<F: Fn() + 'static>(&self, cb: F) {
        self.drawer_close_btn.connect_clicked(move |_| cb());
    }

    pub fn set_cwd(&self, cwd: &Path) {
        let norm = normalize_dir_path(cwd);
        *self.workspace_cwd.borrow_mut() = norm.clone();
        self.dev_servers.set_cwd(&norm);
        if self.tabs.borrow().is_empty() {
            self.cwd_label.set_label(&compact_path(&norm));
            self.cwd_label
                .set_tooltip_text(Some(&norm.display().to_string()));
            if !self.initial_spawn_done.get() && self.root.is_mapped() {
                self.spawn_default_tab();
            }
        }
    }

    pub fn set_worktrees(&self, worktrees: &[GitWorktreeEntry]) {
        *self.worktrees.borrow_mut() = worktrees.to_vec();
        let show = worktrees.len() > 1;
        self.worktree_btn.set_visible(show);
        self.empty_wt_btn.set_visible(show);
        self.rebuild_worktree_popover(&self.worktree_box, &self.worktree_popover, worktrees);
        self.rebuild_worktree_popover(&self.empty_wt_box, &self.empty_wt_popover, worktrees);
    }

    pub fn focus_active(&self) {
        if self.mode_stack.visible_child_name().as_deref() == Some("servers") {
            self.dev_servers.refresh();
            return;
        }
        if !self.initial_spawn_done.get()
            && self.tabs.borrow().is_empty()
            && !self.workspace_cwd.borrow().as_os_str().is_empty()
        {
            self.spawn_default_tab();
        }
        if let Some(tab) = self.active_tab() {
            tab.focus();
        } else {
            let btn = self.empty_new_btn.clone();
            glib::idle_add_local_once(move || {
                btn.grab_focus();
            });
        }
    }

    fn spawn_default_tab(&self) {
        let cwd = self.workspace_cwd.borrow().clone();
        let branch = self.branch_for_path(&cwd);
        self.spawn_tab_in(cwd, branch);
    }

    fn branch_for_path(&self, dir: &Path) -> Option<String> {
        let norm = normalize_dir_path(dir);
        self.worktrees
            .borrow()
            .iter()
            .find(|wt| wt.path == norm)
            .and_then(|wt| wt.branch.clone())
    }

    fn spawn_tab_in(&self, dir: PathBuf, branch: Option<String>) {
        self.initial_spawn_done.set(true);

        let p_sync = self.clone();
        let on_state_changed: Rc<dyn Fn()> = Rc::new(move || p_sync.sync_active_header());

        let p_find = self.clone();
        let on_find: Rc<dyn Fn()> = Rc::new(move || p_find.open_search());

        let p_close = self.clone();
        let on_close: Rc<dyn Fn(adw::TabPage)> = Rc::new(move |page| {
            p_close.tab_view.close_page(&page);
        });

        let tab = PtyTab::new(
            &self.tab_view,
            dir,
            Rc::clone(&self.workspace_cwd),
            branch,
            Rc::clone(&self.event_handler),
            on_state_changed,
            on_find,
            on_close,
        );
        let page = tab.page.clone();
        self.tabs.borrow_mut().push(tab.clone());
        self.tab_view.set_selected_page(&page);
        self.sync_chrome_and_header();
        tab.focus();
    }

    fn active_tab(&self) -> Option<PtyTab> {
        let page = self.tab_view.selected_page()?;
        self.tabs
            .borrow()
            .iter()
            .find(|t| t.page == page)
            .cloned()
    }

    fn sync_chrome_and_header(&self) {
        let has_tabs = !self.tabs.borrow().is_empty();
        self.content_stack
            .set_visible_child_name(if has_tabs { "tabs" } else { "empty" });
        self.send_tail_btn.set_sensitive(has_tabs);
        self.search_toggle_btn.set_sensitive(has_tabs);
        self.clear_btn.set_sensitive(has_tabs);
        if !has_tabs && self.search_revealer.reveals_child() {
            self.close_search(false);
        }
        self.sync_active_header();
    }

    fn sync_active_header(&self) {
        if let Some(tab) = self.active_tab() {
            let cwd = tab.cwd.borrow().clone();
            if !cwd.as_os_str().is_empty() {
                self.cwd_label.set_label(&compact_path(&cwd));
                self.cwd_label
                    .set_tooltip_text(Some(&cwd.display().to_string()));
            }
            self.send_sel_btn.set_sensitive(tab.has_selection());
        } else {
            let ws = self.workspace_cwd.borrow().clone();
            if !ws.as_os_str().is_empty() {
                self.cwd_label.set_label(&compact_path(&ws));
                self.cwd_label
                    .set_tooltip_text(Some(&ws.display().to_string()));
            } else {
                self.cwd_label.set_label("~");
                self.cwd_label.set_tooltip_text(None);
            }
            self.send_sel_btn.set_sensitive(false);
        }
    }

    fn open_search(&self) {
        if self.tabs.borrow().is_empty() {
            return;
        }
        self.suppress_search_toggle.set(true);
        self.search_toggle_btn.set_active(true);
        self.suppress_search_toggle.set(false);
        self.search_revealer.set_reveal_child(true);
        self.apply_search_to_active(false);

        let entry = self.search_entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
            entry.select_region(0, -1);
        });
    }

    fn close_search(&self, return_focus: bool) {
        self.suppress_search_toggle.set(true);
        self.search_toggle_btn.set_active(false);
        self.suppress_search_toggle.set(false);
        self.search_revealer.set_reveal_child(false);
        for tab in self.tabs.borrow().iter() {
            tab.apply_search(None);
        }
        if return_focus {
            self.focus_active();
        }
    }

    fn apply_search_to_active(&self, jump_to_match: bool) {
        let query = self.search_entry.text().to_string();
        let regex = compile_search_regex(&query, self.case_btn.is_active());
        if let Some(tab) = self.active_tab() {
            tab.apply_search(regex.as_ref());
            if jump_to_match && regex.is_some() {
                tab.search_previous();
            }
        }
    }

    fn rebuild_worktree_popover(
        &self,
        box_el: &gtk::Box,
        popover: &gtk::Popover,
        worktrees: &[GitWorktreeEntry],
    ) {
        while let Some(c) = box_el.first_child() {
            box_el.remove(&c);
        }
        if worktrees.len() <= 1 {
            return;
        }

        let hdr = gtk::Label::builder()
            .label(i18n::t("preview.terminal.open_worktree_heading"))
            .halign(gtk::Align::Start)
            .margin_start(6)
            .margin_top(2)
            .margin_bottom(2)
            .css_classes(["dim-label", "caption", "heading"])
            .build();
        box_el.append(&hdr);

        for wt in worktrees {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name("agy-git-worktree-symbolic");
            ic.add_css_class("sidebar-nav-icon");

            let text_col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            let branch_str = wt.branch.as_deref().unwrap_or("HEAD");
            let title = if wt.is_current {
                i18n::tf("preview.terminal.current_branch", &[("branch", branch_str)])
            } else {
                branch_str.to_string()
            };
            let title_lbl = gtk::Label::builder()
                .label(&title)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "heading"])
                .build();
            let path_lbl = gtk::Label::builder()
                .label(format!(
                    "{} · {}",
                    folder_display_name(&wt.path),
                    compact_path(&wt.path)
                ))
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["caption", "dim-label", "monospace"])
                .build();
            text_col.append(&title_lbl);
            text_col.append(&path_lbl);

            row.append(&ic);
            row.append(&text_col);

            let btn = gtk::Button::builder()
                .child(&row)
                .focus_on_click(false)
                .tooltip_text(wt.path.to_string_lossy().as_ref())
                .css_classes(["flat", "preview-tab-action-row"])
                .build();

            let p = self.clone();
            let pop = popover.clone();
            let path = wt.path.clone();
            let branch = wt.branch.clone();
            btn.connect_clicked(move |_| {
                pop.popdown();
                p.spawn_tab_in(path.clone(), branch.clone());
            });
            box_el.append(&btn);
        }
    }

    fn wire_panel_controls(
        &self,
        new_tab_btn: &gtk::Button,
        prev_btn: &gtk::Button,
        next_btn: &gtk::Button,
        close_search_btn: &gtk::Button,
    ) {
        // Lazy first spawn when the terminal panel first becomes mapped
        {
            let p = self.clone();
            self.root.connect_map(move |_| {
                if !p.initial_spawn_done.get()
                    && p.tabs.borrow().is_empty()
                    && !p.workspace_cwd.borrow().as_os_str().is_empty()
                {
                    p.spawn_default_tab();
                }
            });
        }

        // Capture Ctrl+Shift+F anywhere inside TerminalPanel so it opens terminal search
        // instead of letting window-level Ctrl+Shift+F steal focus to sidebar chat search.
        {
            let ctrl = gtk::ShortcutController::new();
            ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            ctrl.set_scope(gtk::ShortcutScope::Local);
            let p = self.clone();
            let act = gtk::CallbackAction::new(move |_, _| {
                p.open_search();
                glib::Propagation::Stop
            });
            ctrl.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Primary><Shift>f"),
                Some(act),
            ));
            self.root.add_controller(ctrl);
        }

        // Mode switcher: PTY Terminal ↔ Background Dev-Servers
        {
            let p = self.clone();
            self.pty_mode_btn.connect_toggled(move |btn| {
                if btn.is_active() {
                    p.mode_stack.set_visible_child_name("pty");
                    p.send_sel_btn.set_visible(true);
                    p.send_tail_btn.set_visible(true);
                    p.search_toggle_btn.set_visible(true);
                    p.clear_btn.set_visible(true);
                    p.sync_active_header();
                }
            });
        }
        {
            let p = self.clone();
            self.servers_mode_btn.connect_toggled(move |btn| {
                if btn.is_active() {
                    p.mode_stack.set_visible_child_name("servers");
                    p.send_sel_btn.set_visible(false);
                    p.send_tail_btn.set_visible(false);
                    p.search_toggle_btn.set_visible(false);
                    p.clear_btn.set_visible(false);
                    p.dev_servers.refresh();
                }
            });
        }
        {
            let badge = self.servers_badge_label.clone();
            self.dev_servers.connect_count_changed(move |count| {
                if count > 0 {
                    badge.set_label(&count.to_string());
                    badge.set_visible(true);
                } else {
                    badge.set_visible(false);
                }
            });
        }

        // Header buttons
        {
            let p = self.clone();
            self.send_sel_btn.connect_clicked(move |_| {
                if let Some(tab) = p.active_tab() {
                    tab.send_selection_to_chat();
                }
            });
        }
        {
            let p = self.clone();
            self.send_tail_btn.connect_clicked(move |_| {
                if let Some(tab) = p.active_tab() {
                    tab.send_tail_to_chat();
                }
            });
        }
        {
            let p = self.clone();
            self.search_toggle_btn.connect_toggled(move |btn| {
                if p.suppress_search_toggle.get() {
                    return;
                }
                if btn.is_active() {
                    p.open_search();
                } else {
                    p.close_search(true);
                }
            });
        }
        {
            let p = self.clone();
            self.clear_btn.connect_clicked(move |_| {
                if let Some(tab) = p.active_tab() {
                    tab.clear_buffer();
                    tab.focus();
                }
            });
        }

        // New tab buttons (tab bar + empty state)
        {
            let p = self.clone();
            new_tab_btn.connect_clicked(move |_| p.spawn_default_tab());
        }
        {
            let p = self.clone();
            self.empty_new_btn
                .connect_clicked(move |_| p.spawn_default_tab());
        }

        // TabView signals
        {
            let p = self.clone();
            self.tab_view.connect_selected_page_notify(move |_| {
                p.sync_active_header();
                if p.search_revealer.reveals_child() {
                    p.apply_search_to_active(false);
                }
                if let Some(tab) = p.active_tab() {
                    tab.focus();
                }
            });
        }
        {
            let p = self.clone();
            self.tab_view.connect_close_page(move |tv, page| {
                let removed = {
                    let mut tabs = p.tabs.borrow_mut();
                    tabs.iter()
                        .position(|t| t.page == *page)
                        .map(|idx| tabs.remove(idx))
                };
                if let Some(tab) = removed {
                    tab.shutdown();
                }
                tv.close_page_finish(page, true);
                p.sync_chrome_and_header();
                glib::Propagation::Stop
            });
        }

        // Search bar signals
        {
            let p = self.clone();
            self.search_entry.connect_search_changed(move |_| {
                p.apply_search_to_active(true);
            });
        }
        {
            let p = self.clone();
            self.case_btn.connect_toggled(move |_| {
                p.apply_search_to_active(true);
            });
        }
        {
            let p = self.clone();
            prev_btn.connect_clicked(move |_| {
                if let Some(tab) = p.active_tab() {
                    tab.search_previous();
                }
            });
        }
        {
            let p = self.clone();
            next_btn.connect_clicked(move |_| {
                if let Some(tab) = p.active_tab() {
                    tab.search_next();
                }
            });
        }
        {
            let p = self.clone();
            close_search_btn.connect_clicked(move |_| {
                p.close_search(true);
            });
        }
        {
            let p = self.clone();
            self.search_entry.connect_stop_search(move |_| {
                p.close_search(true);
            });
        }
        {
            let p = self.clone();
            let key_ctrl = gtk::EventControllerKey::new();
            key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            key_ctrl.connect_key_pressed(move |_, key, _, mods| {
                let clean = mods & gtk::accelerator_get_default_mod_mask();
                match key {
                    gdk::Key::Escape => {
                        p.close_search(true);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter => {
                        if let Some(tab) = p.active_tab() {
                            if clean.contains(gdk::ModifierType::SHIFT_MASK) {
                                tab.search_previous();
                            } else {
                                tab.search_next();
                            }
                        }
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
            self.search_entry.add_controller(key_ctrl);
        }
    }
}

struct HeaderWidgets {
    root: gtk::Box,
    drawer_title: gtk::Box,
    drawer_close_btn: gtk::Button,
    cwd_label: gtk::Label,
    pty_mode_btn: gtk::ToggleButton,
    servers_mode_btn: gtk::ToggleButton,
    servers_badge_label: gtk::Label,
    send_sel_btn: gtk::Button,
    send_tail_btn: gtk::Button,
    search_toggle_btn: gtk::ToggleButton,
    clear_btn: gtk::Button,
}

fn build_header_widgets() -> HeaderWidgets {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar"])
        .build();

    let drawer_title = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let drawer_icon = gtk::Image::from_icon_name("agy-terminal-symbolic");
    drawer_icon.add_css_class("sidebar-nav-icon");
    let drawer_lbl = gtk::Label::builder()
        .label(i18n::t("preview.terminal.heading"))
        .css_classes(["caption", "heading"])
        .build();
    let drawer_sep = gtk::Label::builder()
        .label("·")
        .css_classes(["caption", "dim-label"])
        .build();
    drawer_title.append(&drawer_icon);
    drawer_title.append(&drawer_lbl);
    drawer_title.append(&drawer_sep);

    let cwd_label = gtk::Label::builder()
        .label("~")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["caption", "monospace", "dim-label"])
        .build();

    let send_sel_btn = gtk::Button::builder()
        .icon_name("agy-file-import-symbolic")
        .tooltip_text(i18n::t("preview.terminal.send_selection_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let send_tail_btn = gtk::Button::builder()
        .icon_name("agy-send-symbolic")
        .tooltip_text(i18n::t("preview.terminal.send_tail_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let search_toggle_btn = gtk::ToggleButton::builder()
        .icon_name("agy-search-symbolic")
        .tooltip_text(i18n::t("preview.terminal.find_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let clear_btn = gtk::Button::builder()
        .icon_name("agy-clear-all-symbolic")
        .tooltip_text(i18n::t("preview.terminal.clear_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let drawer_close_btn = gtk::Button::builder()
        .icon_name("agy-x-symbolic")
        .tooltip_text(i18n::t("preview.terminal.hide_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let mode_switch = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch"])
        .build();
    let pty_mode_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.terminal.tab_console"))
        .active(true)
        .focus_on_click(false)
        .tooltip_text(i18n::t("preview.terminal.tab_console_tip"))
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let servers_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    servers_inner.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.terminal.tab_servers"))
            .css_classes(["caption"])
            .build(),
    );
    let servers_badge_label = gtk::Label::builder()
        .label("0")
        .visible(false)
        .css_classes(["caption", "dev-server-port-pill"])
        .build();
    servers_inner.append(&servers_badge_label);
    let servers_mode_btn = gtk::ToggleButton::builder()
        .child(&servers_inner)
        .group(&pty_mode_btn)
        .focus_on_click(false)
        .tooltip_text(i18n::t("preview.terminal.tab_servers_tip"))
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    mode_switch.append(&pty_mode_btn);
    mode_switch.append(&servers_mode_btn);

    root.append(&drawer_title);
    root.append(&cwd_label);
    root.append(&mode_switch);
    root.append(&send_sel_btn);
    root.append(&send_tail_btn);
    root.append(&search_toggle_btn);
    root.append(&clear_btn);
    root.append(&drawer_close_btn);

    HeaderWidgets {
        root,
        drawer_title,
        drawer_close_btn,
        cwd_label,
        pty_mode_btn,
        servers_mode_btn,
        servers_badge_label,
        send_sel_btn,
        send_tail_btn,
        search_toggle_btn,
        clear_btn,
    }
}

struct SearchWidgets {
    revealer: gtk::Revealer,
    entry: gtk::SearchEntry,
    case_btn: gtk::ToggleButton,
    prev_btn: gtk::Button,
    next_btn: gtk::Button,
    close_btn: gtk::Button,
}

fn build_search_widgets() -> SearchWidgets {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "terminal-search-bar"])
        .build();

    let entry = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("preview.terminal.search_placeholder"))
        .hexpand(true)
        .css_classes(["files-filter-entry"])
        .build();
    let case_btn = gtk::ToggleButton::builder()
        .label("Aa")
        .tooltip_text(i18n::t("preview.search.match_case_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "caption", "capsule-mini-btn"])
        .build();
    let prev_btn = gtk::Button::builder()
        .icon_name("agy-arrow-up-symbolic")
        .tooltip_text(i18n::t("preview.search.prev_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let next_btn = gtk::Button::builder()
        .icon_name("agy-arrow-down-symbolic")
        .tooltip_text(i18n::t("preview.search.next_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let close_btn = gtk::Button::builder()
        .icon_name("agy-x-symbolic")
        .tooltip_text(i18n::t("preview.search.close_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    row.append(&entry);
    row.append(&case_btn);
    row.append(&prev_btn);
    row.append(&next_btn);
    row.append(&close_btn);

    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .reveal_child(false)
        .child(&row)
        .build();

    SearchWidgets {
        revealer,
        entry,
        case_btn,
        prev_btn,
        next_btn,
        close_btn,
    }
}

struct TabBarWidgets {
    tab_bar: adw::TabBar,
    tab_view: adw::TabView,
    new_tab_btn: gtk::Button,
    worktree_btn: gtk::MenuButton,
    worktree_box: gtk::Box,
    worktree_popover: gtk::Popover,
}

fn build_tab_bar_widgets() -> TabBarWidgets {
    let tab_view = adw::TabView::new();
    tab_view.set_vexpand(true);
    tab_view.set_hexpand(true);

    let new_tab_btn = gtk::Button::builder()
        .icon_name("agy-plus-symbolic")
        .tooltip_text(i18n::t("preview.terminal.new_tab_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let (worktree_btn, worktree_box, worktree_popover) = build_worktree_menu_button(false);

    let actions_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .margin_end(4)
        .build();
    actions_box.append(&new_tab_btn);
    actions_box.append(&worktree_btn);

    let tab_bar = adw::TabBar::builder()
        .view(&tab_view)
        .autohide(false)
        .expand_tabs(false)
        .css_classes(["inline", "preview-tab-bar", "terminal-tab-bar"])
        .build();
    tab_bar.set_end_action_widget(Some(&actions_box));

    TabBarWidgets {
        tab_bar,
        tab_view,
        new_tab_btn,
        worktree_btn,
        worktree_box,
        worktree_popover,
    }
}

struct EmptyStateWidgets {
    root: gtk::Box,
    new_btn: gtk::Button,
    wt_btn: gtk::MenuButton,
    wt_box: gtk::Box,
    wt_popover: gtk::Popover,
}

fn build_empty_state_widgets() -> EmptyStateWidgets {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .vexpand(true)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(20)
        .margin_end(20)
        .css_classes(["terminal-empty-state"])
        .build();

    let icon = gtk::Image::builder()
        .icon_name("agy-terminal-symbolic")
        .pixel_size(26)
        .css_classes(["dim-label"])
        .build();
    let title = gtk::Label::builder()
        .label(i18n::t("preview.terminal.empty_title"))
        .css_classes(["heading"])
        .build();
    let desc = gtk::Label::builder()
        .label(i18n::t("preview.terminal.empty_desc"))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label", "caption"])
        .build();

    let btn_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::Center)
        .margin_top(4)
        .build();

    let new_btn = gtk::Button::builder()
        .label(i18n::t("preview.terminal.new_btn"))
        .focus_on_click(false)
        .css_classes(["suggested-action", "pill", "caption"])
        .build();

    let (wt_btn, wt_box, wt_popover) = build_worktree_menu_button(true);
    btn_row.append(&new_btn);
    btn_row.append(&wt_btn);

    root.append(&icon);
    root.append(&title);
    root.append(&desc);
    root.append(&btn_row);

    EmptyStateWidgets {
        root,
        new_btn,
        wt_btn,
        wt_box,
        wt_popover,
    }
}

fn build_worktree_menu_button(with_label: bool) -> (gtk::MenuButton, gtk::Box, gtk::Popover) {
    let pop_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .width_request(236)
        .build();
    let popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&pop_box)
        .build();

    let btn = if with_label {
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .build();
        inner.append(&gtk::Image::from_icon_name("agy-git-worktree-symbolic"));
        inner.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.terminal.worktree_pill"))
                .css_classes(["caption"])
                .build(),
        );
        gtk::MenuButton::builder()
            .child(&inner)
            .popover(&popover)
            .tooltip_text(i18n::t("preview.terminal.worktree_tip"))
            .focus_on_click(false)
            .visible(false)
            .css_classes(["pill"])
            .build()
    } else {
        gtk::MenuButton::builder()
            .icon_name("agy-git-worktree-symbolic")
            .popover(&popover)
            .tooltip_text(i18n::t("preview.terminal.worktree_tip"))
            .focus_on_click(false)
            .visible(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build()
    };

    (btn, pop_box, popover)
}
