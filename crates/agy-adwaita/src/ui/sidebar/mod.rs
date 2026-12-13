mod footer;
mod inbox;
mod project_section;
mod session_row;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use agy_acp::{AccountInfo, AuthMethod, QuotaSnapshot};
use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{
    InboxEntry, SessionSummaryItem, WorkspaceEntry, match_workspace_for_cwd, normalize_dir_path,
};

use footer::FooterWidgets;
use inbox::InboxWidgets;
use project_section::{ProjectSectionWidgets, build_project_section, refresh_project_section};
use session_row::{
    SessionRowWidgets, apply_listbox_row_cap, build_session_row, update_session_row,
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

/// Account, auth, and quota snapshot rendered in the sidebar account footer.
#[derive(Clone, Default)]
pub struct SidebarAccountData {
    pub account: AccountInfo,
    pub auth_required: bool,
    pub auth_methods: Vec<AuthMethod>,
    pub connection_summary: String,
    pub quota: Option<QuotaSnapshot>,
}

/// Typed events emitted by [`Sidebar`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarEvent {
    ToggleSidebar,
    NewChat,
    OpenStats,
    OpenExtensions,
    AddProject,
    OpenPreferences,
    SelectSession(String),
    CloseSession(String),
    PinSession(String),
    RenameSession(String),
    ForkSession(String),
    DismissInbox(String),
    DismissAllInbox,
    SelectProject(PathBuf),
    NewChatInProject(PathBuf),
    RemoveProject(PathBuf),
    ProjectAction(PathBuf, ProjectAction),
    Authenticate(String),
    Reconnect,
    ToggleProjectCollapse(PathBuf, bool),
}

pub(in crate::ui::sidebar) type SidebarEventHandler = Rc<RefCell<Option<Rc<dyn Fn(SidebarEvent)>>>>;

/// Takes the current value out of `slot`, dropping the `RefMut` before invoking `on_take`.
/// Prevents `RefCell` `BorrowError` panics when `on_take` synchronously triggers callbacks
/// (such as GTK4 `Popover::popdown()` emitting `"closed"`) that inspect or mutate `slot`.
pub(in crate::ui::sidebar) fn take_and_run<T>(slot: &RefCell<Option<T>>, on_take: impl FnOnce(T)) {
    let prev = slot.borrow_mut().take();
    if let Some(item) = prev {
        on_take(item);
    }
}

pub(in crate::ui::sidebar) fn dismiss_popover_slot(slot: &RefCell<Option<gtk::Popover>>) {
    take_and_run(slot, |pop| {
        pop.popdown();
        if pop.parent().is_some() {
            pop.unparent();
        }
    });
}

/// Wires `anchor` destruction cleanup and `"closed"` cleanup for an active context popover,
/// disconnecting the `destroy` handler once the popover closes so repeated menu opens
/// never accumulate leaked signal handlers on `anchor`.
pub(in crate::ui::sidebar) fn wire_popover_lifecycle(
    popover: &gtk::Popover,
    anchor: &impl IsA<gtk::Widget>,
    slot: &Rc<RefCell<Option<gtk::Popover>>>,
) {
    let destroy_id: Rc<RefCell<Option<gtk::glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
    {
        let pop_weak = popover.downgrade();
        let destroy_id_c = Rc::clone(&destroy_id);
        let sig_id = anchor.connect_destroy(move |_| {
            let _ = destroy_id_c.borrow_mut().take();
            if let Some(pop) = pop_weak.upgrade()
                && pop.parent().is_some()
            {
                pop.unparent();
            }
        });
        *destroy_id.borrow_mut() = Some(sig_id);
    }

    let slot_c = Rc::clone(slot);
    let anchor_weak = anchor.upcast_ref::<gtk::Widget>().downgrade();
    let destroy_id_c = Rc::clone(&destroy_id);
    popover.connect_closed(move |pop| {
        if let Some(sig_id) = destroy_id_c.borrow_mut().take()
            && let Some(a) = anchor_weak.upgrade()
        {
            a.disconnect(sig_id);
        }
        let is_current = slot_c.borrow().as_ref() == Some(pop);
        if is_current {
            *slot_c.borrow_mut() = None;
        }
        // Defer unparent until GTK finishes dispatching the click that closed us
        let pop = pop.clone();
        gtk::glib::idle_add_local_once(move || {
            if pop.parent().is_some() {
                pop.unparent();
            }
        });
    });
}

pub(in crate::ui::sidebar) fn emit_sidebar_event(
    handler: &SidebarEventHandler,
    ev: SidebarEvent,
) {
    // Clone the Rc and drop the RefCell borrow before invoking so handlers remain re-entrant.
    let cb = handler.borrow().clone();
    if let Some(cb) = cb {
        cb(ev);
    }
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
    search_toggle_btn: gtk::ToggleButton,
    search_revealer: gtk::Revealer,
    search_entry: gtk::SearchEntry,
    search_empty_label: gtk::Label,
    pub(in crate::ui::sidebar) search_query: Rc<RefCell<String>>,
    projects_header_row: gtk::Box,
    projects_box: gtk::Box,
    other_section: gtk::Box,
    other_header_label: gtk::Label,
    other_header_chevron: gtk::Image,
    other_revealer: gtk::Revealer,
    other_user_expanded: Rc<Cell<bool>>,
    other_list_box: gtk::ListBox,
    other_toggle_btn: gtk::Button,
    other_expanded_all: Rc<Cell<bool>>,
    footer: Rc<FooterWidgets>,
    connection_state: Rc<Cell<ConnectionState>>,
    inbox: Rc<InboxWidgets>,
    project_order: Rc<RefCell<Vec<PathBuf>>>,
    pub(in crate::ui::sidebar) project_sections: Rc<RefCell<HashMap<PathBuf, ProjectSectionWidgets>>>,
    pub(in crate::ui::sidebar) rows: Rc<RefCell<HashMap<String, SessionRowWidgets>>>,
    pub(in crate::ui::sidebar) row_to_session: Rc<RefCell<HashMap<gtk::ListBoxRow, String>>>,
    suppress_select: Rc<RefCell<bool>>,
    pub(in crate::ui::sidebar) event_handler: SidebarEventHandler,
    pub(in crate::ui::sidebar) active_popover: Rc<RefCell<Option<gtk::Popover>>>,
}

impl Sidebar {
    pub fn new() -> Self {
        let event_handler: SidebarEventHandler = Rc::new(RefCell::new(None));
        let (sb_header, search_toggle_btn, search_revealer, search_entry) =
            build_header_and_search(&event_handler);
        let search_query = Rc::new(RefCell::new(String::new()));
        let inbox = Rc::new(inbox::build_inbox());

        let (section_row, projects_box) = build_projects_header(&event_handler);
        let other = build_other_section();
        let search_empty_label = gtk::Label::builder()
            .label(i18n::t("shell.sidebar.search_empty"))
            .halign(gtk::Align::Center)
            .margin_top(24)
            .margin_bottom(12)
            .visible(false)
            .css_classes(["dim-label", "caption"])
            .build();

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
        list_container.append(&search_empty_label);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&list_container)
            .build();

        let footer = Rc::new(footer::build_footer());

        let top_bar_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .build();
        top_bar_box.append(&sb_header);
        top_bar_box.append(&search_revealer);

        let root = adw::ToolbarView::new();
        root.add_css_class("sidebar-pane");
        root.add_top_bar(&top_bar_box);
        root.set_content(Some(&scroller));
        root.add_bottom_bar(&footer.container);

        let sidebar = Self {
            root,
            search_toggle_btn: search_toggle_btn.clone(),
            search_revealer: search_revealer.clone(),
            search_entry: search_entry.clone(),
            search_empty_label,
            search_query: Rc::clone(&search_query),
            projects_header_row: section_row,
            projects_box,
            other_section: other.section,
            other_header_label: other.header_label,
            other_header_chevron: other.header_chevron,
            other_revealer: other.revealer,
            other_user_expanded: other.user_expanded,
            other_list_box: other.list_box,
            other_toggle_btn: other.toggle_btn.clone(),
            other_expanded_all: Rc::new(Cell::new(false)),
            footer,
            connection_state: Rc::new(Cell::new(ConnectionState::Connecting)),
            inbox,
            project_order: Rc::new(RefCell::new(Vec::new())),
            project_sections: Rc::new(RefCell::new(HashMap::new())),
            rows: Rc::new(RefCell::new(HashMap::new())),
            row_to_session: Rc::new(RefCell::new(HashMap::new())),
            suppress_select: Rc::new(RefCell::new(false)),
            event_handler,
            active_popover: Rc::new(RefCell::new(None)),
        };

        {
            let rev = search_revealer.clone();
            let entry = search_entry.clone();
            search_toggle_btn.connect_toggled(move |btn| {
                let active = btn.is_active();
                rev.set_reveal_child(active);
                if active {
                    entry.grab_focus();
                    entry.select_region(0, -1);
                } else if !entry.text().is_empty() {
                    entry.set_text("");
                }
            });
        }
        {
            let toggle_btn = search_toggle_btn.clone();
            search_entry.connect_stop_search(move |entry| {
                if !entry.text().is_empty() {
                    entry.set_text("");
                }
                toggle_btn.set_active(false);
            });
        }
        {
            let sb = sidebar.clone();
            let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
            let timer_changed = Rc::clone(&timer);
            let sq = Rc::clone(&search_query);
            search_entry.connect_search_changed(move |entry| {
                if let Some(id) = timer_changed.borrow_mut().take() {
                    id.remove();
                }
                let next_q = entry.text().trim().to_ascii_lowercase();
                if *sq.borrow() == next_q {
                    return;
                }
                if next_q.is_empty() {
                    *sq.borrow_mut() = next_q;
                    sb.refresh_all_visibility();
                    return;
                }
                let sb_timer = sb.clone();
                let sq_timer = Rc::clone(&sq);
                let t_clear = Rc::downgrade(&timer_changed);
                let id = glib::timeout_add_local_once(Duration::from_millis(90), move || {
                    if let Some(t) = t_clear.upgrade() {
                        t.borrow_mut().take();
                    }
                    *sq_timer.borrow_mut() = next_q;
                    sb_timer.refresh_all_visibility();
                });
                *timer_changed.borrow_mut() = Some(id);
            });
            search_entry.connect_destroy(move |_| {
                if let Some(id) = timer.borrow_mut().take() {
                    id.remove();
                }
            });
        }

        let sb_for_toggle = sidebar.clone();
        other.toggle_btn.connect_clicked(move |_| {
            let next = !sb_for_toggle.other_expanded_all.get();
            sb_for_toggle.other_expanded_all.set(next);
            sb_for_toggle.refresh_other_visibility();
        });

        inbox::wire_inbox(&sidebar.inbox, &sidebar.event_handler);
        footer::wire_footer(
            &sidebar.footer,
            &sidebar.connection_state,
            &sidebar.event_handler,
        );
        sidebar.wire_listbox_selection(&sidebar.other_list_box);
        sidebar
    }

    pub fn connect_event<F: Fn(SidebarEvent) + 'static>(&self, cb: F) {
        *self.event_handler.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) fn emit(&self, ev: SidebarEvent) {
        emit_sidebar_event(&self.event_handler, ev);
    }

    /// Rebuilds the "Входящие" attention list (hidden entirely when nothing needs attention).
    pub fn set_inbox(&self, entries: Vec<InboxEntry>) {
        inbox::set_inbox(&self.inbox, entries, &self.event_handler);
    }

    pub fn widget(&self) -> &adw::ToolbarView {
        &self.root
    }

    pub fn focus_search(&self) {
        if !self.search_toggle_btn.is_active() {
            self.search_toggle_btn.set_active(true);
        } else {
            self.search_revealer.set_reveal_child(true);
            self.search_entry.grab_focus();
            self.search_entry.select_region(0, -1);
        }
    }

    /// Updates the footer ACP connection indicator (colored dot + short label + tooltip details).
    pub fn set_connection_state(&self, state: ConnectionState, tooltip: Option<&str>) {
        footer::set_connection_state(&self.footer, &self.connection_state, state, tooltip);
    }

    /// Updates the footer account tile, popover metadata, and compact 5h quota indicator.
    pub fn set_account_data(&self, data: SidebarAccountData) {
        footer::set_account_data(&self.footer, &self.connection_state, data);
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

        if !to_remove.is_empty() {
            self.dismiss_active_popover();
        }
        for path in to_remove {
            let removed = self.project_sections.borrow_mut().remove(&path);
            if let Some(sec) = removed {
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

    fn dismiss_active_popover(&self) {
        dismiss_popover_slot(&self.active_popover);
    }

    /// Re-buckets existing session rows after projects are added or removed.
    pub fn rebucket_sessions(&self, sessions: &[SessionSummaryItem], active_session: Option<&str>) {
        self.dismiss_active_popover();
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
            self.insert_session_row_inner(item, false);
        }
        self.refresh_all_visibility();
        self.select_session(active_session);
    }

    /// Inserts multiple historical sessions in one batch and refreshes sidebar visibility once.
    pub fn add_sessions_batch(&self, items: &[SessionSummaryItem]) {
        if items.is_empty() {
            return;
        }
        for item in items {
            self.insert_session_row_inner(item, false);
        }
        self.refresh_all_visibility();
    }

    fn insert_session_row_inner(&self, item: &SessionSummaryItem, prepend: bool) -> Option<PathBuf> {
        if self.rows.borrow().contains_key(&item.session_id) {
            self.update_session(item);
            return None;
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
            &self.event_handler,
            &self.active_popover,
        );

        self.row_to_session
            .borrow_mut()
            .insert(widgets.row.clone(), item.session_id.clone());
        self.rows
            .borrow_mut()
            .insert(item.session_id.clone(), widgets);
        parent_project
    }

    pub fn add_session(&self, item: &SessionSummaryItem, prepend: bool) {
        let parent_project = self.insert_session_row_inner(item, prepend);
        let filtering = !self.search_query.borrow().is_empty();
        if filtering {
            self.refresh_all_visibility();
            return;
        }
        if let Some(proj) = parent_project {
            if let Some(sec) = self.project_sections.borrow().get(&proj) {
                refresh_project_section(
                    sec,
                    "",
                    &self.row_to_session.borrow(),
                    &self.rows.borrow(),
                );
            }
        } else {
            self.refresh_other_visibility();
        }
        if !self.projects_header_row.is_visible() {
            self.projects_header_row.set_visible(true);
        }
        if self.search_empty_label.is_visible() {
            self.search_empty_label.set_visible(false);
        }
    }

    pub fn update_session(&self, item: &SessionSummaryItem) {
        if let Some(w) = self.rows.borrow().get(&item.session_id) {
            update_session_row(w, item);
        }
    }

    pub fn select_session(&self, session_id: Option<&str>) {
        let had_other_selection = self.other_list_box.selected_row().is_some();
        *self.suppress_select.borrow_mut() = true;
        for sec in self.project_sections.borrow().values() {
            if sec.list_box.selected_row().is_some() {
                sec.list_box.unselect_all();
            }
        }
        if had_other_selection {
            self.other_list_box.unselect_all();
        }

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
            self.other_user_expanded.set(true);
            self.other_revealer.set_reveal_child(true);
            self.other_header_chevron
                .set_icon_name(Some("agy-chevron-down-symbolic"));
        }
        if let Some(proj) = selected_project {
            if let Some(sec) = self.project_sections.borrow().get(&proj) {
                if !sec.revealer.reveals_child() {
                    sec.user_collapsed.set(false);
                    sec.revealer.set_reveal_child(true);
                }
                refresh_project_section(
                    sec,
                    &self.search_query.borrow(),
                    &self.row_to_session.borrow(),
                    &self.rows.borrow(),
                );
            }
        }
        if selected_in_other || had_other_selection {
            self.refresh_other_visibility();
        }
    }

    pub fn remove_session(&self, session_id: &str) {
        self.dismiss_active_popover();
        *self.suppress_select.borrow_mut() = true;
        let removed = self.rows.borrow_mut().remove(session_id);
        if let Some(w) = removed {
            self.row_to_session.borrow_mut().remove(&w.row);
            w.parent_list.remove(&w.row);
        }
        *self.suppress_select.borrow_mut() = false;
        self.refresh_all_visibility();
    }

    pub(in crate::ui::sidebar) fn wire_listbox_selection(&self, lb: &gtk::ListBox) {
        let map_ref = Rc::clone(&self.row_to_session);
        let sup_ref = Rc::clone(&self.suppress_select);
        let eh = Rc::clone(&self.event_handler);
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

                let sid = map_ref.borrow().get(row).cloned();
                if let Some(sid) = sid {
                    emit_sidebar_event(&eh, SidebarEvent::SelectSession(sid));
                }
            }
        });
    }

    fn refresh_all_visibility(&self) {
        let project_matches = self.refresh_all_project_sections();
        let other_matches = self.refresh_other_visibility();
        let filtering = !self.search_query.borrow().is_empty();
        self.projects_header_row
            .set_visible(!filtering || project_matches > 0);
        self.search_empty_label
            .set_visible(filtering && project_matches == 0 && other_matches == 0);
    }

    fn refresh_all_project_sections(&self) -> usize {
        let q = self.search_query.borrow();
        let r2s = self.row_to_session.borrow();
        let rows = self.rows.borrow();
        let mut total = 0usize;
        for sec in self.project_sections.borrow().values() {
            total += refresh_project_section(sec, &q, &r2s, &rows);
        }
        total
    }

    fn refresh_other_visibility(&self) -> usize {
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
                .set_label(&i18n::tf(
                    "shell.sidebar.conversations_count",
                    &[("count", &total.to_string())],
                ));
            let should_reveal = if !q.is_empty() {
                true
            } else {
                self.other_user_expanded.get()
            };
            self.other_revealer.set_reveal_child(should_reveal);
            self.other_header_chevron.set_icon_name(Some(if should_reveal {
                "agy-chevron-down-symbolic"
            } else {
                "agy-chevron-right-symbolic"
            }));
        }
        total
    }
}

fn build_header_and_search(
    event_handler: &SidebarEventHandler,
) -> (adw::HeaderBar, gtk::ToggleButton, gtk::Revealer, gtk::SearchEntry) {
    // Matching top HeaderBar drag region + clean flat sidebar toggle
    let sb_header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .show_title(false)
        .css_classes(["flat", "sidebar-headerbar"])
        .build();

    let hide_sb_btn = gtk::Button::builder()
        .icon_name("agy-sidebar-left-symbolic")
        .tooltip_text(i18n::t("shell.sidebar.hide_sidebar_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    let eh_toggle = Rc::clone(event_handler);
    hide_sb_btn.connect_clicked(move |_| emit_sidebar_event(&eh_toggle, SidebarEvent::ToggleSidebar));
    sb_header.pack_start(&hide_sb_btn);

    let new_btn = gtk::Button::builder()
        .icon_name("agy-plus-symbolic")
        .tooltip_text(i18n::t("shell.sidebar.new_chat_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    let eh_new = Rc::clone(event_handler);
    new_btn.connect_clicked(move |_| emit_sidebar_event(&eh_new, SidebarEvent::NewChat));
    sb_header.pack_end(&new_btn);

    let search_toggle_btn = gtk::ToggleButton::builder()
        .icon_name("agy-search-symbolic")
        .tooltip_text(i18n::t("shell.sidebar.search_toggle_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    sb_header.pack_end(&search_toggle_btn);

    // Collapsible full-width search bar tucked directly beneath the sidebar header
    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("shell.sidebar.search_placeholder"))
        .tooltip_text(i18n::t("shell.sidebar.search_tooltip"))
        .hexpand(true)
        .width_chars(0)
        .margin_start(10)
        .margin_end(10)
        .margin_bottom(6)
        .css_classes(["sidebar-search-entry"])
        .build();

    let search_revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(130)
        .reveal_child(false)
        .child(&search_entry)
        .build();

    (sb_header, search_toggle_btn, search_revealer, search_entry)
}

fn build_projects_header(event_handler: &SidebarEventHandler) -> (gtk::Box, gtk::Box) {
    // "Проекты" section header + Add project button
    let section_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .margin_top(4)
        .margin_bottom(2)
        .valign(gtk::Align::Center)
        .build();

    let section_lbl = gtk::Label::builder()
        .label(i18n::t("shell.sidebar.projects"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["sidebar-section-label"])
        .build();

    let add_proj_btn = gtk::Button::builder()
        .icon_name("agy-folder-plus-symbolic")
        .tooltip_text(i18n::t("shell.sidebar.add_project_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "sidebar-header-icon-btn"])
        .build();
    let eh_add = Rc::clone(event_handler);
    add_proj_btn.connect_clicked(move |_| emit_sidebar_event(&eh_add, SidebarEvent::AddProject));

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
    user_expanded: Rc<Cell<bool>>,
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
        .label(i18n::t("shell.sidebar.conversations"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .width_chars(0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let header_chevron = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
    header_chevron.add_css_class("sidebar-chevron");
    hdr_inner.append(&header_chevron);
    hdr_inner.append(&header_label);

    let header_btn = gtk::Button::builder()
        .child(&hdr_inner)
        .tooltip_text(i18n::t("shell.sidebar.conversations_tooltip"))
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
        .label(i18n::t("shell.sidebar.show_more"))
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

    let user_expanded = Rc::new(Cell::new(false));
    let rev_other = revealer.clone();
    let chev_other = header_chevron.clone();
    let exp_ref = Rc::clone(&user_expanded);
    header_btn.connect_clicked(move |_| {
        let next = !rev_other.reveals_child();
        exp_ref.set(next);
        rev_other.set_reveal_child(next);
        chev_other.set_icon_name(Some(if next {
            "agy-chevron-down-symbolic"
        } else {
            "agy-chevron-right-symbolic"
        }));
    });

    section.append(&header_btn);
    section.append(&revealer);

    OtherSectionWidgets {
        section,
        header_label,
        header_chevron,
        revealer,
        user_expanded,
        list_box,
        toggle_btn,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{SidebarEvent, SidebarEventHandler, emit_sidebar_event, take_and_run};

    #[test]
    fn reentrant_slot_access_during_popover_replacement_does_not_panic() {
        let slot: Rc<RefCell<Option<&'static str>>> = Rc::new(RefCell::new(Some("first")));
        let saw_none_inside_closed = Rc::new(RefCell::new(false));

        let slot_for_closed = Rc::clone(&slot);
        let saw_flag = Rc::clone(&saw_none_inside_closed);
        take_and_run(&slot, move |prev| {
            assert_eq!(prev, "first");
            // Simulate GTK4 synchronously emitting `"closed"` inside `prev.popdown()`,
            // which borrows `slot` and checks whether `prev` is still active.
            let is_current = slot_for_closed.borrow().as_deref() == Some(prev);
            if is_current {
                *slot_for_closed.borrow_mut() = None;
            }
            *saw_flag.borrow_mut() = !is_current && slot_for_closed.borrow().is_none();
        });

        assert!(*saw_none_inside_closed.borrow());
        *slot.borrow_mut() = Some("second");
        assert_eq!(*slot.borrow(), Some("second"));
    }

    #[test]
    fn sidebar_emit_is_reentrant_when_reconnecting_and_reemitting() {
        let handler: SidebarEventHandler = Rc::new(RefCell::new(None));
        let log: Rc<RefCell<Vec<SidebarEvent>>> = Rc::new(RefCell::new(Vec::new()));

        let h_inner = Rc::clone(&handler);
        let log_inner = Rc::clone(&log);
        *handler.borrow_mut() = Some(Rc::new(move |ev| {
            log_inner.borrow_mut().push(ev.clone());
            if ev == SidebarEvent::NewChat {
                let log_nested = Rc::clone(&log_inner);
                *h_inner.borrow_mut() = Some(Rc::new(move |nested| {
                    log_nested.borrow_mut().push(nested);
                }));
                emit_sidebar_event(&h_inner, SidebarEvent::ToggleSidebar);
            }
        }));

        emit_sidebar_event(&handler, SidebarEvent::NewChat);

        assert_eq!(
            *log.borrow(),
            vec![SidebarEvent::NewChat, SidebarEvent::ToggleSidebar]
        );
    }
}
