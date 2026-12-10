mod footer;
mod inbox;
mod project_section;
mod session_row;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{
    InboxEntry, SessionSummaryItem, WorkspaceEntry, match_workspace_for_cwd, normalize_dir_path,
};

use footer::FooterWidgets;
use inbox::InboxWidgets;
use project_section::{ProjectSectionWidgets, build_project_section, refresh_project_section};
use session_row::{
    SessionRowCallbacks, SessionRowWidgets, apply_listbox_row_cap, build_session_row,
    update_session_row,
};

pub(in crate::ui::sidebar) const PROJECT_VISIBLE_LIMIT: usize = 5;
const OTHER_VISIBLE_LIMIT: usize = 6;

/// ACP connection state shown in the sidebar footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Error,
    Disconnected,
}

/// Secondary project actions dispatched from the project context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectAction {
    OpenFiles,
    OpenTerminal,
    OpenExternal,
}

/// Multi-project Antigravity App-inspired navigation sidebar:
/// - Matching top `adw::HeaderBar` drag handle with flat sidebar hide button
/// - Strictly aligned 20px left-edge grid: `+ Новый чат`, `Лимиты и статистика`, `Проекты`
/// - Zero-shift hover actions: homogeneous `gtk::Stack` on chat rows + `gtk::Overlay` on projects
/// - Per-project visible cap (5 rows + «Показать ещё») so busy projects never flood the sidebar
/// - Quiet collapsible `Разговоры` section at the bottom (collapsed by default) for non-project chats
#[derive(Clone)]
pub struct Sidebar {
    root: adw::ToolbarView,
    search_entry: gtk::SearchEntry,
    pub(in crate::ui::sidebar) search_query: Rc<RefCell<String>>,
    projects_box: gtk::Box,
    other_section: gtk::Box,
    other_header_label: gtk::Label,
    other_header_chevron: gtk::Image,
    other_revealer: gtk::Revealer,
    other_list_box: gtk::ListBox,
    other_toggle_btn: gtk::Button,
    other_expanded_all: Rc<Cell<bool>>,
    footer: Rc<FooterWidgets>,
    connection_state: Rc<Cell<ConnectionState>>,
    on_status_clicked: Rc<RefCell<Option<Box<dyn Fn(ConnectionState)>>>>,
    inbox: Rc<InboxWidgets>,
    on_dismiss_inbox: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_dismiss_all_inbox: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    project_order: Rc<RefCell<Vec<PathBuf>>>,
    pub(in crate::ui::sidebar) project_sections: Rc<RefCell<HashMap<PathBuf, ProjectSectionWidgets>>>,
    pub(in crate::ui::sidebar) rows: Rc<RefCell<HashMap<String, SessionRowWidgets>>>,
    pub(in crate::ui::sidebar) row_to_session: Rc<RefCell<HashMap<gtk::ListBoxRow, String>>>,
    suppress_select: Rc<RefCell<bool>>,
    on_select_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_close_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_pin_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_rename_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_fork_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    pub(in crate::ui::sidebar) on_select_project: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    pub(in crate::ui::sidebar) on_new_chat_in_project: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    pub(in crate::ui::sidebar) on_remove_project: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    pub(in crate::ui::sidebar) on_toggle_collapse: Rc<RefCell<Option<Box<dyn Fn(PathBuf, bool)>>>>,
    pub(in crate::ui::sidebar) on_project_action: Rc<RefCell<Option<Box<dyn Fn(PathBuf, ProjectAction)>>>>,
    pub(in crate::ui::sidebar) active_popover: Rc<RefCell<Option<gtk::Popover>>>,
}

impl Sidebar {
    pub fn new<FToggle, FNew, FStats, FExt, FAddProj, FPrefs>(
        on_toggle_sidebar: FToggle,
        on_new_chat: FNew,
        on_open_stats: FStats,
        on_open_extensions: FExt,
        on_add_project: FAddProj,
        on_open_preferences: FPrefs,
    ) -> Self
    where
        FToggle: Fn() + 'static,
        FNew: Fn() + 'static,
        FStats: Fn() + 'static,
        FExt: Fn() + 'static,
        FAddProj: Fn() + 'static,
        FPrefs: Fn() + 'static,
    {
        let (sb_header, search_entry) = build_header_bar(on_toggle_sidebar, on_new_chat);
        let search_query = Rc::new(RefCell::new(String::new()));
        let inbox = Rc::new(inbox::build_inbox());

        let (section_row, projects_box) = build_projects_header(on_add_project);
        let other = build_other_section();

        // Unified horizontal margins (`start = 10`, `end = 12` to keep clear of overlay scrollbar)
        let list_container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .vexpand(true)
            .margin_start(10)
            .margin_end(12)
            .margin_bottom(10)
            .build();
        list_container.set_margin_top(4);
        list_container.append(&inbox.section);
        list_container.append(&section_row);
        list_container.append(&projects_box);
        list_container.append(&other.section);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&list_container)
            .build();

        let footer = Rc::new(footer::build_footer(
            on_open_preferences,
            on_open_stats,
            on_open_extensions,
        ));

        let root = adw::ToolbarView::new();
        root.add_css_class("sidebar-pane");
        root.add_top_bar(&sb_header);
        root.set_content(Some(&scroller));
        root.add_bottom_bar(&footer.container);

        let sidebar = Self {
            root,
            search_entry: search_entry.clone(),
            search_query: Rc::clone(&search_query),
            projects_box,
            other_section: other.section,
            other_header_label: other.header_label,
            other_header_chevron: other.header_chevron,
            other_revealer: other.revealer,
            other_list_box: other.list_box,
            other_toggle_btn: other.toggle_btn.clone(),
            other_expanded_all: Rc::new(Cell::new(false)),
            footer,
            connection_state: Rc::new(Cell::new(ConnectionState::Connecting)),
            on_status_clicked: Rc::new(RefCell::new(None)),
            inbox,
            on_dismiss_inbox: Rc::new(RefCell::new(None)),
            on_dismiss_all_inbox: Rc::new(RefCell::new(None)),
            project_order: Rc::new(RefCell::new(Vec::new())),
            project_sections: Rc::new(RefCell::new(HashMap::new())),
            rows: Rc::new(RefCell::new(HashMap::new())),
            row_to_session: Rc::new(RefCell::new(HashMap::new())),
            suppress_select: Rc::new(RefCell::new(false)),
            on_select_session: Rc::new(RefCell::new(None)),
            on_close_session: Rc::new(RefCell::new(None)),
            on_pin_session: Rc::new(RefCell::new(None)),
            on_rename_session: Rc::new(RefCell::new(None)),
            on_fork_session: Rc::new(RefCell::new(None)),
            on_select_project: Rc::new(RefCell::new(None)),
            on_new_chat_in_project: Rc::new(RefCell::new(None)),
            on_remove_project: Rc::new(RefCell::new(None)),
            on_toggle_collapse: Rc::new(RefCell::new(None)),
            on_project_action: Rc::new(RefCell::new(None)),
            active_popover: Rc::new(RefCell::new(None)),
        };

        {
            let sb = sidebar.clone();
            search_entry.connect_search_changed(move |entry| {
                *search_query.borrow_mut() = entry.text().trim().to_ascii_lowercase();
                sb.refresh_all_project_sections();
                sb.refresh_other_visibility();
            });
        }

        let sb_for_toggle = sidebar.clone();
        other.toggle_btn.connect_clicked(move |_| {
            let next = !sb_for_toggle.other_expanded_all.get();
            sb_for_toggle.other_expanded_all.set(next);
            sb_for_toggle.refresh_other_visibility();
        });

        inbox::wire_inbox(
            &sidebar.inbox,
            &sidebar.on_select_session,
            &sidebar.on_dismiss_all_inbox,
        );
        footer::wire_footer(
            &sidebar.footer,
            &sidebar.connection_state,
            &sidebar.on_status_clicked,
        );
        sidebar.wire_listbox_selection(&sidebar.other_list_box);
        sidebar
    }

    pub fn connect_dismiss_inbox<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_dismiss_inbox.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_dismiss_all_inbox<F: Fn() + 'static>(&self, cb: F) {
        *self.on_dismiss_all_inbox.borrow_mut() = Some(Box::new(cb));
    }

    /// Rebuilds the "Входящие" attention list (hidden entirely when nothing needs attention).
    pub fn set_inbox(&self, entries: Vec<InboxEntry>) {
        inbox::set_inbox(&self.inbox, entries, &self.on_dismiss_inbox);
    }

    pub fn widget(&self) -> &adw::ToolbarView {
        &self.root
    }

    pub fn connect_select<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_select_session.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_close<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_close_session.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_pin<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_pin_session.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_rename<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_rename_session.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_fork<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_fork_session.borrow_mut() = Some(Box::new(cb));
    }

    pub fn focus_search(&self) {
        self.search_entry.grab_focus();
    }

    pub fn connect_select_project<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        *self.on_select_project.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_new_chat_in_project<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        *self.on_new_chat_in_project.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_remove_project<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        *self.on_remove_project.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_toggle_collapse<F: Fn(PathBuf, bool) + 'static>(&self, cb: F) {
        *self.on_toggle_collapse.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_project_action<F: Fn(PathBuf, ProjectAction) + 'static>(&self, cb: F) {
        *self.on_project_action.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_status_clicked<F: Fn(ConnectionState) + 'static>(&self, cb: F) {
        *self.on_status_clicked.borrow_mut() = Some(Box::new(cb));
    }

    /// Updates the footer ACP connection indicator (colored dot + short label + tooltip details).
    pub fn set_connection_state(&self, state: ConnectionState, tooltip: Option<&str>) {
        footer::set_connection_state(&self.footer, &self.connection_state, state, tooltip);
    }

    pub fn set_project_git_branch(
        &self,
        project_path: &Path,
        branch: Option<&str>,
        dirty_count: usize,
    ) {
        let norm = normalize_dir_path(project_path);
        if let Some(sec) = self.project_sections.borrow().get(&norm) {
            if let Some(br) = branch.filter(|b| !b.is_empty()) {
                let text = if dirty_count > 0 {
                    format!("{br} ●{dirty_count}")
                } else {
                    br.to_string()
                };
                sec.branch_label.set_label(&text);
                sec.has_branch.set(true);
            } else {
                sec.branch_label.set_label("");
                sec.has_branch.set(false);
            }
            refresh_project_section(
                sec,
                &self.search_query.borrow(),
                &self.row_to_session.borrow(),
                &self.rows.borrow(),
            );
        }
    }

    /// Ensures every workspace in `entries` has a project section in the sidebar, removes
    /// sections no longer present, and highlights `active_cwd`.
    pub fn sync_projects(&self, entries: &[WorkspaceEntry], active_cwd: &Path) {
        let active_norm = normalize_dir_path(active_cwd);
        let desired_paths: Vec<PathBuf> = entries
            .iter()
            .map(|e| normalize_dir_path(&e.path))
            .collect();

        let to_remove: Vec<PathBuf> = self
            .project_order
            .borrow()
            .iter()
            .filter(|p| !desired_paths.contains(*p))
            .cloned()
            .collect();

        for path in to_remove {
            if let Some(sec) = self.project_sections.borrow_mut().remove(&path) {
                self.projects_box.remove(&sec.container);
            }
            self.project_order.borrow_mut().retain(|p| p != &path);
        }

        for entry in entries {
            let norm = normalize_dir_path(&entry.path);
            if !self.project_sections.borrow().contains_key(&norm) {
                let sec = build_project_section(self, &norm, entry.collapsed);
                self.projects_box.append(&sec.container);
                self.project_sections.borrow_mut().insert(norm.clone(), sec);
                self.project_order.borrow_mut().push(norm);
            }
        }

        let can_remove = self.project_order.borrow().len() > 1;
        for (path, sec) in self.project_sections.borrow().iter() {
            if *path == active_norm {
                sec.project_btn.add_css_class("sidebar-project-active");
            } else {
                sec.project_btn.remove_css_class("sidebar-project-active");
            }
            sec.can_remove.set(can_remove);
            refresh_project_section(
                sec,
                &self.search_query.borrow(),
                &self.row_to_session.borrow(),
                &self.rows.borrow(),
            );
        }
    }

    /// Re-buckets existing session rows after projects are added or removed.
    pub fn rebucket_sessions(&self, sessions: &[SessionSummaryItem], active_session: Option<&str>) {
        *self.suppress_select.borrow_mut() = true;
        for w in self.rows.borrow().values() {
            w.parent_list.remove(&w.row);
        }
        self.rows.borrow_mut().clear();
        self.row_to_session.borrow_mut().clear();
        *self.suppress_select.borrow_mut() = false;

        let mut sorted: Vec<&SessionSummaryItem> = sessions.iter().collect();
        sorted.sort_by_key(|s| !s.pinned);

        for item in sorted {
            self.add_session(item, false);
        }
        self.refresh_all_project_sections();
        self.refresh_other_visibility();
        self.select_session(active_session);
    }

    pub fn add_session(&self, item: &SessionSummaryItem, prepend: bool) {
        if self.rows.borrow().contains_key(&item.session_id) {
            self.update_session(item);
            return;
        }

        let matched_project = {
            let order = self.project_order.borrow();
            match_workspace_for_cwd(&item.cwd, order.iter())
        };
        let (target_list, parent_project) = match &matched_project {
            Some(proj_path) => self
                .project_sections
                .borrow()
                .get(proj_path)
                .map(|sec| (sec.list_box.clone(), Some(proj_path.clone())))
                .unwrap_or_else(|| (self.other_list_box.clone(), None)),
            None => (self.other_list_box.clone(), None),
        };

        let widgets = build_session_row(
            item,
            target_list,
            parent_project.clone(),
            prepend,
            SessionRowCallbacks {
                on_close: &self.on_close_session,
                on_pin: &self.on_pin_session,
                on_rename: &self.on_rename_session,
                on_fork: &self.on_fork_session,
            },
        );

        self.row_to_session
            .borrow_mut()
            .insert(widgets.row.clone(), item.session_id.clone());
        self.rows
            .borrow_mut()
            .insert(item.session_id.clone(), widgets);

        if let Some(proj_path) = parent_project {
            if let Some(sec) = self.project_sections.borrow().get(&proj_path) {
                refresh_project_section(
                    sec,
                    &self.search_query.borrow(),
                    &self.row_to_session.borrow(),
                    &self.rows.borrow(),
                );
            }
        }
        self.refresh_other_visibility();
    }

    pub fn update_session(&self, item: &SessionSummaryItem) {
        if let Some(w) = self.rows.borrow().get(&item.session_id) {
            update_session_row(w, item);
        }
    }

    pub fn select_session(&self, session_id: Option<&str>) {
        *self.suppress_select.borrow_mut() = true;
        for sec in self.project_sections.borrow().values() {
            sec.list_box.unselect_all();
        }
        self.other_list_box.unselect_all();

        let mut selected_in_other = false;
        let mut selected_project: Option<PathBuf> = None;

        if let Some(sid) = session_id {
            if let Some(w) = self.rows.borrow().get(sid) {
                w.row.set_visible(true);
                w.parent_list.select_row(Some(&w.row));
                selected_project = w.parent_project.clone();
                if w.parent_project.is_none() {
                    selected_in_other = true;
                }
            }
        }
        *self.suppress_select.borrow_mut() = false;

        if selected_in_other && !self.other_revealer.reveals_child() {
            self.other_revealer.set_reveal_child(true);
            self.other_header_chevron
                .set_icon_name(Some("pan-down-symbolic"));
        }
        if let Some(proj) = selected_project {
            if let Some(sec) = self.project_sections.borrow().get(&proj) {
                refresh_project_section(
                    sec,
                    &self.search_query.borrow(),
                    &self.row_to_session.borrow(),
                    &self.rows.borrow(),
                );
            }
        }
        self.refresh_other_visibility();
    }

    pub fn remove_session(&self, session_id: &str) {
        *self.suppress_select.borrow_mut() = true;
        if let Some(w) = self.rows.borrow_mut().remove(session_id) {
            self.row_to_session.borrow_mut().remove(&w.row);
            w.parent_list.remove(&w.row);
        }
        *self.suppress_select.borrow_mut() = false;
        self.refresh_all_project_sections();
        self.refresh_other_visibility();
    }

    pub(in crate::ui::sidebar) fn wire_listbox_selection(&self, lb: &gtk::ListBox) {
        let map_ref = Rc::clone(&self.row_to_session);
        let sup_ref = Rc::clone(&self.suppress_select);
        let cb_ref = Rc::clone(&self.on_select_session);
        let sections_ref = Rc::clone(&self.project_sections);
        let other_ref = self.other_list_box.clone();

        lb.connect_row_selected(move |current_lb, maybe_row| {
            if *sup_ref.borrow() {
                return;
            }
            if let Some(row) = maybe_row {
                *sup_ref.borrow_mut() = true;
                for sec in sections_ref.borrow().values() {
                    if sec.list_box != *current_lb {
                        sec.list_box.unselect_all();
                    }
                }
                if other_ref != *current_lb {
                    other_ref.unselect_all();
                }
                *sup_ref.borrow_mut() = false;

                if let Some(sid) = map_ref.borrow().get(row).cloned() {
                    if let Some(cb) = cb_ref.borrow().as_ref() {
                        cb(sid);
                    }
                }
            }
        });
    }

    fn refresh_all_project_sections(&self) {
        let q = self.search_query.borrow();
        let r2s = self.row_to_session.borrow();
        let rows = self.rows.borrow();
        for sec in self.project_sections.borrow().values() {
            refresh_project_section(sec, &q, &r2s, &rows);
        }
    }

    fn refresh_other_visibility(&self) {
        let q = self.search_query.borrow();
        let r2s = self.row_to_session.borrow();
        let rows = self.rows.borrow();
        let total = apply_listbox_row_cap(
            &self.other_list_box,
            &self.other_toggle_btn,
            OTHER_VISIBLE_LIMIT,
            self.other_expanded_all.get(),
            &q,
            &r2s,
            &rows,
        );
        self.other_section.set_visible(total > 0);
        if total > 0 {
            self.other_header_label
                .set_label(&format!("Разговоры ({total})"));
            if !q.is_empty() {
                self.other_revealer.set_reveal_child(true);
                self.other_header_chevron
                    .set_icon_name(Some("pan-down-symbolic"));
            }
        }
    }
}

fn build_header_bar<FToggle, FNew>(
    on_toggle_sidebar: FToggle,
    on_new_chat: FNew,
) -> (adw::HeaderBar, gtk::SearchEntry)
where
    FToggle: Fn() + 'static,
    FNew: Fn() + 'static,
{
    // Matching top HeaderBar drag region + clean flat sidebar toggle
    let sb_header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .show_title(false)
        .css_classes(["flat", "sidebar-headerbar"])
        .build();

    let hide_sb_btn = gtk::Button::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text("Скрыть боковую панель (Ctrl+B)")
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    hide_sb_btn.connect_clicked(move |_| on_toggle_sidebar());
    sb_header.pack_start(&hide_sb_btn);

    // Compact header: [hide sidebar] [search …] [new chat]
    let new_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Новый чат (Ctrl+N)")
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    new_btn.connect_clicked(move |_| on_new_chat());
    sb_header.pack_end(&new_btn);

    // Compact search entry for filtering sessions across projects
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text("Поиск по чатам")
        .tooltip_text("Поиск по чатам (Ctrl+Shift+F)")
        .hexpand(true)
        .valign(gtk::Align::Center)
        .css_classes(["sidebar-search-entry"])
        .build();
    sb_header.set_title_widget(Some(&search_entry));

    (sb_header, search_entry)
}

fn build_projects_header<FAddProj>(on_add_project: FAddProj) -> (gtk::Box, gtk::Box)
where
    FAddProj: Fn() + 'static,
{
    // "Проекты" section header + Add project button
    let section_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .margin_top(4)
        .margin_bottom(2)
        .valign(gtk::Align::Center)
        .build();

    let section_lbl = gtk::Label::builder()
        .label("Проекты")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["sidebar-section-label"])
        .build();

    let add_proj_btn = gtk::Button::builder()
        .icon_name("folder-new-symbolic")
        .tooltip_text("Добавить папку проекта")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "sidebar-header-icon-btn"])
        .build();
    add_proj_btn.connect_clicked(move |_| on_add_project());

    section_row.append(&section_lbl);
    section_row.append(&add_proj_btn);

    let projects_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .build();

    (section_row, projects_box)
}

struct OtherSectionWidgets {
    section: gtk::Box,
    header_label: gtk::Label,
    header_chevron: gtk::Image,
    revealer: gtk::Revealer,
    list_box: gtk::ListBox,
    toggle_btn: gtk::Button,
}

fn build_other_section() -> OtherSectionWidgets {
    // Quiet collapsible "Разговоры" section (collapsed by default so projects stay front and center)
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(12)
        .visible(false)
        .build();

    let hdr_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let header_label = gtk::Label::builder()
        .label("Разговоры")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .build();
    let header_chevron = gtk::Image::from_icon_name("pan-end-symbolic");
    header_chevron.add_css_class("sidebar-chevron");
    hdr_inner.append(&header_chevron);
    hdr_inner.append(&header_label);

    let header_btn = gtk::Button::builder()
        .child(&hdr_inner)
        .tooltip_text("Чаты вне закреплённых проектов (нажмите, чтобы раскрыть)")
        .focus_on_click(false)
        .css_classes(["flat", "sidebar-section-toggle"])
        .build();

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .build();

    let list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "sidebar-other-list"])
        .build();
    let toggle_btn = gtk::Button::builder()
        .label("Показать ещё")
        .halign(gtk::Align::Start)
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "caption", "sidebar-more-btn"])
        .build();
    body.append(&list_box);
    body.append(&toggle_btn);

    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(120)
        .reveal_child(false)
        .child(&body)
        .build();

    let rev_other = revealer.clone();
    let chev_other = header_chevron.clone();
    header_btn.connect_clicked(move |_| {
        let next = !rev_other.reveals_child();
        rev_other.set_reveal_child(next);
        chev_other.set_icon_name(Some(if next {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        }));
    });

    section.append(&header_btn);
    section.append(&revealer);

    OtherSectionWidgets {
        section,
        header_label,
        header_chevron,
        revealer,
        list_box,
        toggle_btn,
    }
}
