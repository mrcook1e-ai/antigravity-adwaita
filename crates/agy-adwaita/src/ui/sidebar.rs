use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{
    InboxEntry, SessionStatus, SessionSummaryItem, WorkspaceEntry, compact_path, folder_display_name,
    match_workspace_for_cwd, normalize_dir_path,
};

const PROJECT_VISIBLE_LIMIT: usize = 5;
const OTHER_VISIBLE_LIMIT: usize = 6;

struct SessionRowWidgets {
    row: gtk::ListBoxRow,
    parent_list: gtk::ListBox,
    parent_project: Option<PathBuf>,
    title_label: gtk::Label,
    title_lower: Rc<RefCell<String>>,
    pin_icon: gtk::Image,
    pinned: Rc<Cell<bool>>,
    spinner: adw::Spinner,
    dot_label: gtk::Label,
    time_label: gtk::Label,
    trailing_stack: gtk::Stack,
    close_btn: gtk::Button,
    ctx_pin_label: gtk::Label,
    ctx_close_label: gtk::Label,
    hovered: Rc<Cell<bool>>,
    status: Rc<Cell<SessionStatus>>,
    unread_done: Rc<Cell<bool>>,
    has_time: Rc<Cell<bool>>,
}

struct ProjectSectionWidgets {
    container: gtk::Box,
    project_btn: gtk::Button,
    folder_icon: gtk::Image,
    chevron_btn: gtk::Button,
    branch_label: gtk::Label,
    count_label: gtk::Label,
    actions_box: gtk::Box,
    list_box: gtk::ListBox,
    more_btn: gtk::Button,
    empty_btn: gtk::Button,
    expanded_all: Rc<Cell<bool>>,
    revealer: gtk::Revealer,
    hovered: Rc<Cell<bool>>,
    can_remove: Rc<Cell<bool>>,
    has_branch: Rc<Cell<bool>>,
}

/// ACP connection state shown in the sidebar footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Error,
    Disconnected,
}

impl ConnectionState {
    fn label(self) -> &'static str {
        match self {
            Self::Connecting => "Подключение…",
            Self::Connected => "ACP",
            Self::Error => "Ошибка ACP",
            Self::Disconnected => "Отключено",
        }
    }

    fn css_class(self) -> Option<&'static str> {
        match self {
            Self::Connecting => None,
            Self::Connected => Some("acp-status-ok"),
            Self::Error => Some("acp-status-error"),
            Self::Disconnected => Some("acp-status-off"),
        }
    }

    fn click_hint(self) -> Option<&'static str> {
        match self {
            Self::Connecting => None,
            Self::Connected => Some("Нажмите, чтобы открыть настройки агента"),
            Self::Error | Self::Disconnected => Some("Нажмите, чтобы переподключиться"),
        }
    }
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
    search_query: Rc<RefCell<String>>,
    projects_box: gtk::Box,
    other_section: gtk::Box,
    other_header_label: gtk::Label,
    other_header_chevron: gtk::Image,
    other_revealer: gtk::Revealer,
    other_list_box: gtk::ListBox,
    other_toggle_btn: gtk::Button,
    other_expanded_all: Rc<Cell<bool>>,
    footer_spinner: adw::Spinner,
    footer_dot: gtk::Label,
    footer_status: gtk::Label,
    footer_status_btn: gtk::Button,
    connection_state: Rc<Cell<ConnectionState>>,
    on_status_clicked: Rc<RefCell<Option<Box<dyn Fn(ConnectionState)>>>>,
    inbox_section: gtk::Box,
    inbox_count_label: gtk::Label,
    inbox_list: gtk::ListBox,
    inbox_clear_btn: gtk::Button,
    inbox_entries: Rc<RefCell<Vec<InboxEntry>>>,
    on_dismiss_inbox: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_dismiss_all_inbox: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    project_order: Rc<RefCell<Vec<PathBuf>>>,
    project_sections: Rc<RefCell<HashMap<PathBuf, ProjectSectionWidgets>>>,
    rows: Rc<RefCell<HashMap<String, SessionRowWidgets>>>,
    row_to_session: Rc<RefCell<HashMap<gtk::ListBoxRow, String>>>,
    suppress_select: Rc<RefCell<bool>>,
    on_select_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_close_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_pin_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_rename_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_fork_session: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_select_project: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    on_new_chat_in_project: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    on_remove_project: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    on_toggle_collapse: Rc<RefCell<Option<Box<dyn Fn(PathBuf, bool)>>>>,
    on_project_action: Rc<RefCell<Option<Box<dyn Fn(PathBuf, ProjectAction)>>>>,
    active_popover: Rc<RefCell<Option<gtk::Popover>>>,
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

        // "Входящие" (Inbox / Mission Control): background sessions needing attention
        let inbox_section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_bottom(6)
            .visible(false)
            .css_classes(["sidebar-inbox"])
            .build();

        let inbox_hdr_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();

        let inbox_hdr_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let inbox_icon = gtk::Image::from_icon_name("agy-inbox-symbolic");
        inbox_icon.add_css_class("sidebar-nav-icon");
        let inbox_lbl = gtk::Label::builder()
            .label("Входящие")
            .halign(gtk::Align::Start)
            .build();
        let inbox_count_label = gtk::Label::builder()
            .label("0")
            .valign(gtk::Align::Center)
            .css_classes(["caption", "sidebar-inbox-badge"])
            .build();
        let inbox_spacer = gtk::Box::builder().hexpand(true).build();
        let inbox_chevron = gtk::Image::from_icon_name("pan-down-symbolic");
        inbox_chevron.add_css_class("dim-label");
        inbox_hdr_inner.append(&inbox_icon);
        inbox_hdr_inner.append(&inbox_lbl);
        inbox_hdr_inner.append(&inbox_count_label);
        inbox_hdr_inner.append(&inbox_spacer);
        inbox_hdr_inner.append(&inbox_chevron);

        let inbox_hdr_btn = gtk::Button::builder()
            .child(&inbox_hdr_inner)
            .hexpand(true)
            .tooltip_text("Чаты, которые ждут подтверждения, завершили работу или упали с ошибкой")
            .focus_on_click(false)
            .css_classes(["flat", "sidebar-nav-btn"])
            .build();

        let inbox_clear_btn = gtk::Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .tooltip_text("Отметить всё прочитанным")
            .focus_on_click(false)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular", "sidebar-header-icon-btn"])
            .build();

        inbox_hdr_row.append(&inbox_hdr_btn);
        inbox_hdr_row.append(&inbox_clear_btn);

        let inbox_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["navigation-sidebar", "sidebar-inbox-list"])
            .build();
        let inbox_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(120)
            .reveal_child(true)
            .child(&inbox_list)
            .build();

        {
            let rev = inbox_revealer.clone();
            let chev = inbox_chevron.clone();
            inbox_hdr_btn.connect_clicked(move |_| {
                let next = !rev.reveals_child();
                rev.set_reveal_child(next);
                chev.set_icon_name(Some(if next {
                    "pan-down-symbolic"
                } else {
                    "pan-end-symbolic"
                }));
            });
        }

        inbox_section.append(&inbox_hdr_row);
        inbox_section.append(&inbox_revealer);

        // Compact search entry for filtering sessions across projects
        let search_entry = gtk::SearchEntry::builder()
            .placeholder_text("Поиск по чатам")
            .tooltip_text("Поиск по чатам (Ctrl+Shift+F)")
            .hexpand(true)
            .valign(gtk::Align::Center)
            .css_classes(["sidebar-search-entry"])
            .build();
        sb_header.set_title_widget(Some(&search_entry));
        let search_query = Rc::new(RefCell::new(String::new()));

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

        // Quiet collapsible "Разговоры" section (collapsed by default so projects stay front and center)
        let other_section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(12)
            .visible(false)
            .build();

        let other_hdr_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let other_header_label = gtk::Label::builder()
            .label("Разговоры")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .build();
        let other_header_chevron = gtk::Image::from_icon_name("pan-end-symbolic");
        other_header_chevron.add_css_class("sidebar-chevron");
        other_hdr_inner.append(&other_header_chevron);
        other_hdr_inner.append(&other_header_label);

        let other_header_btn = gtk::Button::builder()
            .child(&other_hdr_inner)
            .tooltip_text("Чаты вне закреплённых проектов (нажмите, чтобы раскрыть)")
            .focus_on_click(false)
            .css_classes(["flat", "sidebar-section-toggle"])
            .build();

        let other_body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .build();

        let other_list_box = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar", "sidebar-other-list"])
            .build();
        let other_toggle_btn = gtk::Button::builder()
            .label("Показать ещё")
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["flat", "caption", "sidebar-more-btn"])
            .build();
        other_body.append(&other_list_box);
        other_body.append(&other_toggle_btn);

        let other_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(120)
            .reveal_child(false)
            .child(&other_body)
            .build();

        let rev_other = other_revealer.clone();
        let chev_other = other_header_chevron.clone();
        other_header_btn.connect_clicked(move |_| {
            let next = !rev_other.reveals_child();
            rev_other.set_reveal_child(next);
            chev_other.set_icon_name(Some(if next {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
        });

        other_section.append(&other_header_btn);
        other_section.append(&other_revealer);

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
        list_container.append(&inbox_section);
        list_container.append(&section_row);
        list_container.append(&projects_box);
        list_container.append(&other_section);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&list_container)
            .build();

        // Footer: icon shortcuts (Settings · Limits · MCP) + clickable ACP connection status
        let footer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .css_classes(["sidebar-footer"])
            .build();

        let make_footer_icon = |icon: &str, tooltip: &str| -> gtk::Button {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .focus_on_click(false)
                .css_classes(["flat", "sidebar-footer-icon-btn"])
                .build()
        };
        let settings_btn = make_footer_icon("emblem-system-symbolic", "Настройки (Ctrl+,)");
        settings_btn.connect_clicked(move |_| on_open_preferences());
        let stats_btn = make_footer_icon(
            "power-profile-performance-symbolic",
            "Лимиты аккаунта и статистика (Ctrl+Shift+U)",
        );
        stats_btn.connect_clicked(move |_| on_open_stats());
        let ext_btn = make_footer_icon("agy-mcp-symbolic", "MCP-серверы, навыки и плагины");
        ext_btn.connect_clicked(move |_| on_open_extensions());

        let footer_spacer = gtk::Box::builder().hexpand(true).build();

        let status_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let footer_spinner = adw::Spinner::new();
        let footer_dot = gtk::Label::builder()
            .label("●")
            .visible(false)
            .css_classes(["caption", "acp-status-dot"])
            .build();
        let footer_status = gtk::Label::builder()
            .label("ACP…")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(14)
            .css_classes(["dim-label", "caption"])
            .build();
        status_inner.append(&footer_spinner);
        status_inner.append(&footer_dot);
        status_inner.append(&footer_status);
        let footer_status_btn = gtk::Button::builder()
            .child(&status_inner)
            .focus_on_click(false)
            .css_classes(["flat", "sidebar-status-btn"])
            .build();

        footer.append(&settings_btn);
        footer.append(&stats_btn);
        footer.append(&ext_btn);
        footer.append(&footer_spacer);
        footer.append(&footer_status_btn);

        let root = adw::ToolbarView::new();
        root.add_css_class("sidebar-pane");
        root.add_top_bar(&sb_header);
        root.set_content(Some(&scroller));
        root.add_bottom_bar(&footer);

        let other_expanded_all = Rc::new(Cell::new(false));

        let sidebar = Self {
            root,
            search_entry: search_entry.clone(),
            search_query: Rc::clone(&search_query),
            projects_box,
            other_section,
            other_header_label,
            other_header_chevron,
            other_revealer,
            other_list_box,
            other_toggle_btn: other_toggle_btn.clone(),
            other_expanded_all,
            footer_spinner,
            footer_dot,
            footer_status,
            footer_status_btn: footer_status_btn.clone(),
            connection_state: Rc::new(Cell::new(ConnectionState::Connecting)),
            on_status_clicked: Rc::new(RefCell::new(None)),
            inbox_section,
            inbox_count_label,
            inbox_list: inbox_list.clone(),
            inbox_clear_btn: inbox_clear_btn.clone(),
            inbox_entries: Rc::new(RefCell::new(Vec::new())),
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
            let q_ref = Rc::clone(&search_query);
            search_entry.connect_search_changed(move |entry| {
                *q_ref.borrow_mut() = entry.text().trim().to_ascii_lowercase();
                sb.refresh_all_project_sections();
                sb.refresh_other_visibility();
            });
        }

        let sb_for_toggle = sidebar.clone();
        other_toggle_btn.connect_clicked(move |_| {
            let next = !sb_for_toggle.other_expanded_all.get();
            sb_for_toggle.other_expanded_all.set(next);
            sb_for_toggle.refresh_other_visibility();
        });

        {
            let sb = sidebar.clone();
            inbox_list.connect_row_activated(move |_, row| {
                let idx = row.index();
                if idx < 0 {
                    return;
                }
                let sid = sb
                    .inbox_entries
                    .borrow()
                    .get(idx as usize)
                    .map(|e| e.session_id.clone());
                if let Some(sid) = sid
                    && let Some(cb) = sb.on_select_session.borrow().as_ref()
                {
                    cb(sid);
                }
            });
        }
        {
            let sb = sidebar.clone();
            inbox_clear_btn.connect_clicked(move |_| {
                if let Some(cb) = sb.on_dismiss_all_inbox.borrow().as_ref() {
                    cb();
                }
            });
        }

        {
            let sb = sidebar.clone();
            footer_status_btn.connect_clicked(move |_| {
                if let Some(cb) = sb.on_status_clicked.borrow().as_ref() {
                    cb(sb.connection_state.get());
                }
            });
        }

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
        if *self.inbox_entries.borrow() == entries {
            return;
        }
        while let Some(c) = self.inbox_list.first_child() {
            self.inbox_list.remove(&c);
        }

        let count = entries.len();
        self.inbox_section.set_visible(count > 0);
        self.inbox_count_label.set_label(&count.to_string());
        let has_approval = entries
            .iter()
            .any(|e| !e.kind.is_dismissable());
        if has_approval {
            self.inbox_count_label.add_css_class("sidebar-inbox-badge-urgent");
        } else {
            self.inbox_count_label
                .remove_css_class("sidebar-inbox-badge-urgent");
        }
        self.inbox_clear_btn
            .set_visible(entries.iter().any(|e| e.kind.is_dismissable()));

        for entry in &entries {
            let row_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .margin_top(3)
                .margin_bottom(3)
                .margin_start(2)
                .margin_end(2)
                .build();

            let ic = gtk::Image::from_icon_name(entry.kind.icon_name());
            ic.add_css_class(entry.kind.css_class());

            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            col.append(
                &gtk::Label::builder()
                    .label(&entry.title)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "heading"])
                    .build(),
            );
            let mut sub = format!("{} · {}", entry.kind.label(), entry.project_label);
            if let Some(t) = &entry.time_label {
                sub.push_str(" · ");
                sub.push_str(t);
            }
            col.append(
                &gtk::Label::builder()
                    .label(&sub)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "dim-label", entry.kind.css_class()])
                    .build(),
            );

            row_box.append(&ic);
            row_box.append(&col);

            if entry.kind.is_dismissable() {
                let dismiss_btn = gtk::Button::builder()
                    .icon_name("window-close-symbolic")
                    .tooltip_text("Убрать из входящих")
                    .focus_on_click(false)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat", "circular", "sidebar-inbox-dismiss"])
                    .build();
                let sid = entry.session_id.clone();
                let cb_ref = Rc::clone(&self.on_dismiss_inbox);
                dismiss_btn.connect_clicked(move |_| {
                    if let Some(cb) = cb_ref.borrow().as_ref() {
                        cb(sid.clone());
                    }
                });
                row_box.append(&dismiss_btn);
            }

            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(true)
                .tooltip_text(format!("Открыть чат «{}»", entry.title))
                .build();
            self.inbox_list.append(&row);
        }

        *self.inbox_entries.borrow_mut() = entries;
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
        self.connection_state.set(state);
        let busy = state == ConnectionState::Connecting;
        self.footer_spinner.set_visible(busy);
        self.footer_dot.set_visible(!busy);
        for cls in ["acp-status-ok", "acp-status-error", "acp-status-off"] {
            self.footer_dot.remove_css_class(cls);
        }
        if let Some(cls) = state.css_class() {
            self.footer_dot.add_css_class(cls);
        }
        self.footer_status.set_label(state.label());
        let hint = state.click_hint();
        let full_tip = match (tooltip, hint) {
            (Some(t), Some(h)) => Some(format!("{t}\n\n{h}")),
            (Some(t), None) => Some(t.to_string()),
            (None, Some(h)) => Some(h.to_string()),
            (None, None) => None,
        };
        self.footer_status_btn.set_tooltip_text(full_tip.as_deref());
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
                let sec = self.build_project_section(&norm, entry.collapsed);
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

        let row_class = if parent_project.is_some() {
            "sidebar-session-row"
        } else {
            "sidebar-other-row"
        };

        let hbox = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes([row_class])
            .build();

        let pin_icon = gtk::Image::builder()
            .icon_name("view-pin-symbolic")
            .pixel_size(12)
            .visible(item.pinned)
            .css_classes(["dim-label"])
            .build();

        let title_label = gtk::Label::builder()
            .label(&item.title)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let title_lower = Rc::new(RefCell::new(item.title.to_ascii_lowercase()));
        let pinned_cell = Rc::new(Cell::new(item.pinned));

        // Fixed-geometry homogeneous trailing Stack so hovering NEVER changes row width or height!
        let info_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .build();

        let spinner = adw::Spinner::new();
        spinner.set_visible(false);

        let dot_label = gtk::Label::builder()
            .label("●")
            .visible(false)
            .build();

        let rel_time = item.relative_time_label();
        let has_time = Rc::new(Cell::new(rel_time.is_some()));
        let time_label = gtk::Label::builder()
            .label(rel_time.as_deref().unwrap_or(""))
            .valign(gtk::Align::Center)
            .css_classes(["dim-label", "caption", "sidebar-time-label"])
            .visible(rel_time.is_some())
            .build();

        info_box.append(&spinner);
        info_box.append(&dot_label);
        info_box.append(&time_label);

        let close_tooltip = if item.is_loaded {
            "Закрыть чат"
        } else {
            "Скрыть из списка"
        };
        let close_btn = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(close_tooltip)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .css_classes(["flat", "circular", "sidebar-row-action-btn"])
            .build();
        let sid_for_close = item.session_id.clone();
        let on_close_ref = Rc::clone(&self.on_close_session);
        close_btn.connect_clicked(move |_| {
            if let Some(cb) = on_close_ref.borrow().as_ref() {
                cb(sid_for_close.clone());
            }
        });

        let trailing_stack = gtk::Stack::builder()
            .hhomogeneous(true)
            .vhomogeneous(true)
            .transition_type(gtk::StackTransitionType::None)
            .valign(gtk::Align::Center)
            .build();
        trailing_stack.add_named(&info_box, Some("info"));
        trailing_stack.add_named(&close_btn, Some("close"));
        trailing_stack.set_visible_child_name("info");

        hbox.append(&pin_icon);
        hbox.append(&title_label);
        hbox.append(&trailing_stack);

        let row = gtk::ListBoxRow::builder()
            .child(&hbox)
            .tooltip_text(compact_path(&item.cwd))
            .build();

        // Right-click context popover (Pin / Rename / Fork / Close)
        let ctx_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .width_request(186)
            .build();
        let ctx_popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&ctx_box)
            .build();
        ctx_popover.set_parent(&row);

        let mk_ctx_btn = |icon: &str, label: &str| -> (gtk::Button, gtk::Label) {
            let b_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(icon);
            ic.add_css_class("sidebar-nav-icon");
            b_row.append(&ic);
            let lbl = gtk::Label::builder()
                .label(label)
                .halign(gtk::Align::Start)
                .css_classes(["caption"])
                .build();
            b_row.append(&lbl);
            let btn = gtk::Button::builder()
                .child(&b_row)
                .focus_on_click(false)
                .css_classes(["flat"])
                .build();
            (btn, lbl)
        };

        let (pin_btn, ctx_pin_label) = mk_ctx_btn(
            "view-pin-symbolic",
            if item.pinned { "Открепить" } else { "Закрепить" },
        );
        let (rename_btn, _) = mk_ctx_btn("document-edit-symbolic", "Переименовать…");
        let (fork_btn, _) = mk_ctx_btn("edit-copy-symbolic", "Ответвить чат (Fork)");
        let (ctx_close_btn, ctx_close_label) = mk_ctx_btn("window-close-symbolic", close_tooltip);
        ctx_box.append(&pin_btn);
        ctx_box.append(&rename_btn);
        ctx_box.append(&fork_btn);
        ctx_box.append(&ctx_close_btn);

        {
            let sid = item.session_id.clone();
            let cb_ref = Rc::clone(&self.on_pin_session);
            let pop = ctx_popover.clone();
            pin_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(cb) = cb_ref.borrow().as_ref() {
                    cb(sid.clone());
                }
            });
        }
        {
            let sid = item.session_id.clone();
            let cb_ref = Rc::clone(&self.on_rename_session);
            let pop = ctx_popover.clone();
            rename_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(cb) = cb_ref.borrow().as_ref() {
                    cb(sid.clone());
                }
            });
        }
        {
            let sid = item.session_id.clone();
            let cb_ref = Rc::clone(&self.on_fork_session);
            let pop = ctx_popover.clone();
            fork_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(cb) = cb_ref.borrow().as_ref() {
                    cb(sid.clone());
                }
            });
        }
        {
            let sid = item.session_id.clone();
            let cb_ref = Rc::clone(&self.on_close_session);
            let pop = ctx_popover.clone();
            ctx_close_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(cb) = cb_ref.borrow().as_ref() {
                    cb(sid.clone());
                }
            });
        }

        let rclick = gtk::GestureClick::builder().button(3).build();
        let pop_r = ctx_popover.clone();
        rclick.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            pop_r.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            pop_r.popup();
        });
        row.add_controller(rclick);

        let hovered = Rc::new(Cell::new(false));
        let status_cell = Rc::new(Cell::new(item.status));
        let unread_cell = Rc::new(Cell::new(item.unread_done));

        // Zero-shift hover swap between "info" (time/status) and "close" (×) inside homogeneous Stack
        let motion = gtk::EventControllerMotion::new();
        let hov_ref = Rc::clone(&hovered);
        let st_ref = Rc::clone(&status_cell);
        let unr_ref = Rc::clone(&unread_cell);
        let has_time_ref = Rc::clone(&has_time);
        let spin_ref = spinner.clone();
        let dot_ref = dot_label.clone();
        let time_ref = time_label.clone();
        let stack_ref = trailing_stack.clone();
        motion.connect_contains_pointer_notify(move |ctrl| {
            hov_ref.set(ctrl.contains_pointer());
            sync_row_trailing(
                &spin_ref,
                &dot_ref,
                &time_ref,
                &stack_ref,
                st_ref.get(),
                unr_ref.get(),
                has_time_ref.get(),
                hov_ref.get(),
            );
        });
        row.add_controller(motion);

        if prepend {
            target_list.prepend(&row);
        } else {
            target_list.append(&row);
        }

        let widgets = SessionRowWidgets {
            row: row.clone(),
            parent_list: target_list,
            parent_project: parent_project.clone(),
            title_label,
            title_lower,
            pin_icon,
            pinned: pinned_cell,
            spinner,
            dot_label,
            time_label,
            trailing_stack,
            close_btn,
            ctx_pin_label,
            ctx_close_label,
            hovered,
            status: status_cell,
            unread_done: unread_cell,
            has_time,
        };
        apply_row_state(&widgets, item);

        self.row_to_session
            .borrow_mut()
            .insert(row, item.session_id.clone());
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
            w.title_label.set_label(&item.title);
            *w.title_lower.borrow_mut() = item.title.to_ascii_lowercase();
            w.pinned.set(item.pinned);
            w.pin_icon.set_visible(item.pinned);
            let close_text = if item.is_loaded {
                "Закрыть чат"
            } else {
                "Скрыть из списка"
            };
            w.close_btn.set_tooltip_text(Some(close_text));
            w.ctx_close_label.set_label(close_text);
            w.ctx_pin_label
                .set_label(if item.pinned { "Открепить" } else { "Закрепить" });
            apply_row_state(w, item);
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

    fn build_project_section(&self, path: &Path, collapsed: bool) -> ProjectSectionWidgets {
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .build();

        // Header: [chevron] [folder · name · branch/count]  + hover pill overlay [+ ⋯]
        let header_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(0)
            .valign(gtk::Align::Center)
            .build();

        let chevron_btn = gtk::Button::builder()
            .icon_name(if collapsed {
                "pan-end-symbolic"
            } else {
                "pan-down-symbolic"
            })
            .focus_on_click(false)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "sidebar-chevron-btn"])
            .build();

        let folder_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        let folder_icon = gtk::Image::from_icon_name(if collapsed {
            "folder-symbolic"
        } else {
            "folder-open-symbolic"
        });
        folder_icon.add_css_class("sidebar-nav-icon");
        folder_icon.add_css_class("sidebar-project-icon");
        let folder_lbl = gtk::Label::builder()
            .label(folder_display_name(path))
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["sidebar-project-name"])
            .build();
        let branch_label = gtk::Label::builder()
            .valign(gtk::Align::Center)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(11)
            .visible(false)
            .css_classes(["dim-label", "caption", "sidebar-git-badge"])
            .build();
        let count_label = gtk::Label::builder()
            .valign(gtk::Align::Center)
            .visible(false)
            .css_classes(["dim-label", "caption", "sidebar-count-badge"])
            .build();

        folder_inner.append(&folder_icon);
        folder_inner.append(&folder_lbl);
        folder_inner.append(&branch_label);
        folder_inner.append(&count_label);

        let project_btn = gtk::Button::builder()
            .child(&folder_inner)
            .hexpand(true)
            .focus_on_click(false)
            .tooltip_text(compact_path(path))
            .css_classes(["flat", "sidebar-project-btn"])
            .build();

        header_row.append(&chevron_btn);
        header_row.append(&project_btn);

        // Floating hover-only actions pill: only safe actions (destructive ones live in the menu)
        let actions_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(1)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .margin_end(4)
            .visible(false)
            .css_classes(["sidebar-hover-pill"])
            .build();

        let new_in_proj_btn = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(format!("Новый чат в {}", folder_display_name(path)))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "sidebar-row-action-btn"])
            .build();

        let menu_btn = gtk::Button::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Действия с проектом")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "sidebar-row-action-btn"])
            .build();

        actions_box.append(&new_in_proj_btn);
        actions_box.append(&menu_btn);

        let header_overlay = gtk::Overlay::new();
        header_overlay.set_child(Some(&header_row));
        header_overlay.add_overlay(&actions_box);

        let body_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .build();

        let list_box = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar", "sidebar-project-list"])
            .build();
        self.wire_listbox_selection(&list_box);

        let more_btn = gtk::Button::builder()
            .label("Показать ещё")
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["flat", "caption", "sidebar-more-btn", "sidebar-project-more-btn"])
            .build();

        // Quiet empty state so a project without chats never looks broken
        let empty_btn = gtk::Button::builder()
            .label("Нет чатов · начать новый")
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["flat", "caption", "sidebar-more-btn", "sidebar-project-more-btn"])
            .build();

        body_box.append(&list_box);
        body_box.append(&more_btn);
        body_box.append(&empty_btn);

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(120)
            .reveal_child(!collapsed)
            .child(&body_box)
            .build();

        let hovered = Rc::new(Cell::new(false));
        let can_remove = Rc::new(Cell::new(false));
        let has_branch = Rc::new(Cell::new(false));
        let expanded_all = Rc::new(Cell::new(false));

        let sec = ProjectSectionWidgets {
            container: container.clone(),
            project_btn: project_btn.clone(),
            folder_icon: folder_icon.clone(),
            chevron_btn: chevron_btn.clone(),
            branch_label,
            count_label,
            actions_box: actions_box.clone(),
            list_box: list_box.clone(),
            more_btn: more_btn.clone(),
            empty_btn: empty_btn.clone(),
            expanded_all: Rc::clone(&expanded_all),
            revealer: revealer.clone(),
            hovered: Rc::clone(&hovered),
            can_remove: Rc::clone(&can_remove),
            has_branch,
        };

        // Expand/collapse extra chats for this project
        {
            let lb = list_box.clone();
            let exp = Rc::clone(&expanded_all);
            let q = Rc::clone(&self.search_query);
            let r2s = Rc::clone(&self.row_to_session);
            let rows = Rc::clone(&self.rows);
            more_btn.connect_clicked(move |btn| {
                let next = !exp.get();
                exp.set(next);
                apply_listbox_row_cap(
                    &lb,
                    btn,
                    PROJECT_VISIBLE_LIMIT,
                    next,
                    &q.borrow(),
                    &r2s.borrow(),
                    &rows.borrow(),
                );
            });
        }

        // Hover controller on the overlay (zero layout impact!)
        {
            let motion = gtk::EventControllerMotion::new();
            let sb = self.clone();
            let key = path.to_path_buf();
            motion.connect_contains_pointer_notify(move |ctrl| {
                if let Some(sec) = sb.project_sections.borrow().get(&key) {
                    sec.hovered.set(ctrl.contains_pointer());
                    sync_project_header_controls(sec, !sb.search_query.borrow().is_empty());
                }
            });
            header_overlay.add_controller(motion);
        }

        // Persistent chevron toggles collapse
        {
            let sb = self.clone();
            let key = path.to_path_buf();
            chevron_btn.connect_clicked(move |_| sb.toggle_project_collapsed(&key));
        }

        {
            let path_for_sel = path.to_path_buf();
            let sel_cb = Rc::clone(&self.on_select_project);
            project_btn.connect_clicked(move |_| {
                if let Some(cb) = sel_cb.borrow().as_ref() {
                    cb(path_for_sel.clone());
                }
            });
        }

        for btn in [&new_in_proj_btn, &empty_btn] {
            let path_for_new = path.to_path_buf();
            let new_cb = Rc::clone(&self.on_new_chat_in_project);
            btn.connect_clicked(move |_| {
                if let Some(cb) = new_cb.borrow().as_ref() {
                    cb(path_for_new.clone());
                }
            });
        }

        // "⋯" button and right-click both open the project context menu
        {
            // Anchor to the always-mapped header row: the hover pill hides as soon as the
            // pointer moves into the popover, which would otherwise unmap its parent.
            let sb = self.clone();
            let key = path.to_path_buf();
            let anchor = header_overlay.clone();
            menu_btn.connect_clicked(move |btn| {
                let center = gtk::graphene::Point::new(btn.width() as f32 / 2.0, btn.height() as f32);
                let (x, y) = btn
                    .compute_point(&anchor, &center)
                    .map(|p| (f64::from(p.x()), f64::from(p.y())))
                    .unwrap_or((anchor.width() as f64 - 16.0, anchor.height() as f64));
                sb.show_project_menu(&anchor, x, y, &key);
            });
        }
        {
            let rclick = gtk::GestureClick::builder().button(3).build();
            let sb = self.clone();
            let key = path.to_path_buf();
            let anchor = header_overlay.clone();
            rclick.connect_pressed(move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                sb.show_project_menu(&anchor, x, y, &key);
            });
            header_overlay.add_controller(rclick);
        }

        container.append(&header_overlay);
        container.append(&revealer);

        sec
    }

    fn toggle_project_collapsed(&self, path: &Path) {
        let now_collapsed = {
            let sections = self.project_sections.borrow();
            let Some(sec) = sections.get(path) else {
                return;
            };
            let now_revealed = !sec.revealer.reveals_child();
            sec.revealer.set_reveal_child(now_revealed);
            sync_project_header_controls(sec, !self.search_query.borrow().is_empty());
            !now_revealed
        };
        if let Some(cb) = self.on_toggle_collapse.borrow().as_ref() {
            cb(path.to_path_buf(), now_collapsed);
        }
    }

    fn show_project_menu(&self, anchor: &impl IsA<gtk::Widget>, x: f64, y: f64, path: &Path) {
        if let Some(prev) = self.active_popover.borrow_mut().take() {
            prev.popdown();
        }
        let (is_collapsed, can_remove) = {
            let sections = self.project_sections.borrow();
            let Some(sec) = sections.get(path) else {
                return;
            };
            (!sec.revealer.reveals_child(), sec.can_remove.get())
        };

        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();

        let popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&menu_box)
            .build();
        popover.set_parent(anchor);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

        let add_item = |icon: &str, label: &str, destructive: bool| -> gtk::Button {
            let btn = make_menu_row(icon, label, destructive);
            menu_box.append(&btn);
            btn
        };

        let new_btn = add_item("list-add-symbolic", "Новый чат в проекте", false);
        {
            let cb = Rc::clone(&self.on_new_chat_in_project);
            let p = path.to_path_buf();
            let pop = popover.clone();
            new_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(cb) = cb.borrow().as_ref() {
                    cb(p.clone());
                }
            });
        }

        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        for (icon, label, action) in [
            ("agy-files-symbolic", "Открыть в «Файлах»", ProjectAction::OpenFiles),
            ("agy-terminal-symbolic", "Открыть терминал здесь", ProjectAction::OpenTerminal),
            ("document-open-symbolic", "Открыть в файловом менеджере", ProjectAction::OpenExternal),
        ] {
            let btn = add_item(icon, label, false);
            let cb = Rc::clone(&self.on_project_action);
            let p = path.to_path_buf();
            let pop = popover.clone();
            btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(cb) = cb.borrow().as_ref() {
                    cb(p.clone(), action);
                }
            });
        }

        let copy_btn = add_item("edit-copy-symbolic", "Копировать путь", false);
        {
            let p = path.to_path_buf();
            let pop = popover.clone();
            copy_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(display) = gtk::gdk::Display::default() {
                    display.clipboard().set_text(&p.display().to_string());
                }
            });
        }

        let collapse_btn = add_item(
            if is_collapsed {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            },
            if is_collapsed {
                "Развернуть чаты"
            } else {
                "Свернуть чаты"
            },
            false,
        );
        {
            let sb = self.clone();
            let p = path.to_path_buf();
            let pop = popover.clone();
            collapse_btn.connect_clicked(move |_| {
                pop.popdown();
                sb.toggle_project_collapsed(&p);
            });
        }

        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let remove_btn = add_item("list-remove-symbolic", "Убрать из списка…", true);
        remove_btn.set_sensitive(can_remove);
        if !can_remove {
            remove_btn.set_tooltip_text(Some("Нельзя убрать единственный проект"));
        }
        {
            let cb = Rc::clone(&self.on_remove_project);
            let p = path.to_path_buf();
            let pop = popover.clone();
            remove_btn.connect_clicked(move |_| {
                pop.popdown();
                if let Some(cb) = cb.borrow().as_ref() {
                    cb(p.clone());
                }
            });
        }

        let slot = Rc::clone(&self.active_popover);
        popover.connect_closed(move |pop| {
            let is_current = slot.borrow().as_ref() == Some(pop);
            if is_current {
                *slot.borrow_mut() = None;
            }
            // Defer unparent until GTK finishes dispatching the click that closed us
            let pop = pop.clone();
            gtk::glib::idle_add_local_once(move || pop.unparent());
        });
        *self.active_popover.borrow_mut() = Some(popover.clone());
        popover.popup();
    }

    fn wire_listbox_selection(&self, lb: &gtk::ListBox) {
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

fn count_listbox_children(lb: &gtk::ListBox) -> usize {
    let mut n = 0usize;
    let mut child = lb.first_child();
    while let Some(w) = child {
        n += 1;
        child = w.next_sibling();
    }
    n
}

fn apply_listbox_row_cap(
    lb: &gtk::ListBox,
    toggle_btn: &gtk::Button,
    limit: usize,
    expanded_all: bool,
    query: &str,
    row_to_session: &HashMap<gtk::ListBoxRow, String>,
    rows: &HashMap<String, SessionRowWidgets>,
) -> usize {
    let selected_row = lb.selected_row();
    let filtering = !query.is_empty();
    let mut total_matched = 0usize;
    let mut hidden_count = 0usize;
    let mut child = lb.first_child();
    while let Some(widget) = child {
        let next = widget.next_sibling();
        let matches_query = if !filtering {
            true
        } else if let Ok(lb_row) = widget.clone().downcast::<gtk::ListBoxRow>() {
            row_to_session
                .get(&lb_row)
                .and_then(|sid| rows.get(sid))
                .is_some_and(|w| w.title_lower.borrow().contains(query))
        } else {
            true
        };

        if !matches_query {
            widget.set_visible(false);
            child = next;
            continue;
        }

        let is_selected = selected_row
            .as_ref()
            .is_some_and(|sel| sel.upcast_ref::<gtk::Widget>() == &widget);
        let show = filtering || expanded_all || total_matched < limit || is_selected;
        widget.set_visible(show);
        if !show {
            hidden_count += 1;
        }
        total_matched += 1;
        child = next;
    }

    if !filtering && total_matched > limit {
        toggle_btn.set_visible(true);
        if expanded_all {
            toggle_btn.set_label("Свернуть");
        } else {
            toggle_btn.set_label(&format!("Показать ещё ({hidden_count})"));
        }
    } else {
        toggle_btn.set_visible(false);
    }
    total_matched
}

fn refresh_project_section(
    sec: &ProjectSectionWidgets,
    query: &str,
    row_to_session: &HashMap<gtk::ListBoxRow, String>,
    rows: &HashMap<String, SessionRowWidgets>,
) {
    let matched = apply_listbox_row_cap(
        &sec.list_box,
        &sec.more_btn,
        PROJECT_VISIBLE_LIMIT,
        sec.expanded_all.get(),
        query,
        row_to_session,
        rows,
    );
    if !query.is_empty() && matched > 0 && !sec.revealer.reveals_child() {
        sec.revealer.set_reveal_child(true);
    }
    sec.container.set_visible(query.is_empty() || matched > 0);
    sync_project_header_controls(sec, !query.is_empty());
}

fn sync_project_header_controls(sec: &ProjectSectionWidgets, filtering: bool) {
    let session_count = count_listbox_children(&sec.list_box);
    let has_sessions = session_count > 0;
    let is_collapsed = !sec.revealer.reveals_child();
    let hovered = sec.hovered.get();

    sec.chevron_btn.set_icon_name(if is_collapsed {
        "pan-end-symbolic"
    } else {
        "pan-down-symbolic"
    });
    sec.folder_icon.set_icon_name(Some(if is_collapsed {
        "folder-symbolic"
    } else {
        "folder-open-symbolic"
    }));
    sec.actions_box.set_visible(hovered);
    sec.branch_label
        .set_visible(sec.has_branch.get() && !hovered);
    sec.empty_btn.set_visible(!has_sessions && !filtering);

    if has_sessions && is_collapsed && !hovered {
        sec.count_label.set_label(&format!("{session_count}"));
        sec.count_label.set_visible(true);
    } else {
        sec.count_label.set_visible(false);
    }
}

fn make_menu_row(icon_name: &str, label: &str, destructive: bool) -> gtk::Button {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    let ic = gtk::Image::from_icon_name(icon_name);
    ic.add_css_class("sidebar-nav-icon");
    let lbl = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption"])
        .build();
    if destructive {
        ic.add_css_class("error");
        lbl.add_css_class("error");
    }
    row.append(&ic);
    row.append(&lbl);
    gtk::Button::builder()
        .child(&row)
        .focus_on_click(false)
        .css_classes(["flat", "preview-tab-action-row"])
        .build()
}

fn apply_row_state(w: &SessionRowWidgets, item: &SessionSummaryItem) {
    w.status.set(item.status);
    w.unread_done.set(item.unread_done);
    let rel = item.relative_time_label();
    w.has_time.set(rel.is_some());
    if let Some(txt) = rel {
        w.time_label.set_label(&txt);
    }
    sync_row_trailing(
        &w.spinner,
        &w.dot_label,
        &w.time_label,
        &w.trailing_stack,
        item.status,
        item.unread_done,
        w.has_time.get(),
        w.hovered.get(),
    );
}

#[allow(clippy::too_many_arguments)]
fn sync_row_trailing(
    spinner: &adw::Spinner,
    dot_label: &gtk::Label,
    time_label: &gtk::Label,
    trailing_stack: &gtk::Stack,
    status: SessionStatus,
    unread_done: bool,
    has_time: bool,
    hovered: bool,
) {
    match status {
        SessionStatus::Thinking | SessionStatus::Streaming => {
            spinner.set_visible(true);
            dot_label.set_visible(false);
            time_label.set_visible(false);
        }
        SessionStatus::AwaitingPermission => {
            spinner.set_visible(false);
            dot_label.set_visible(true);
            dot_label.remove_css_class("session-dot-unread");
            dot_label.add_css_class("session-dot-warn");
            dot_label.set_tooltip_text(Some("Ждёт подтверждения"));
            time_label.set_visible(false);
        }
        SessionStatus::Error => {
            spinner.set_visible(false);
            dot_label.set_visible(true);
            dot_label.remove_css_class("session-dot-unread");
            dot_label.add_css_class("session-dot-warn");
            dot_label.set_tooltip_text(Some("Ошибка сессии"));
            time_label.set_visible(false);
        }
        SessionStatus::Idle => {
            spinner.set_visible(false);
            if unread_done {
                dot_label.set_visible(true);
                dot_label.remove_css_class("session-dot-warn");
                dot_label.add_css_class("session-dot-unread");
                dot_label.set_tooltip_text(Some("Ответ готов"));
                time_label.set_visible(false);
            } else {
                dot_label.set_visible(false);
                time_label.set_visible(has_time);
            }
        }
    }

    trailing_stack.set_visible_child_name(if hovered { "close" } else { "info" });
}
