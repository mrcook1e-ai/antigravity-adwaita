mod acp_events;
mod actions;
mod composer_bridge;
mod sessions;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use agy_acp::{
    AccountInfo, AgentCapabilities, AuthMethod, AvailableCommand, QuotaSnapshot,
    SessionConfigOption, SessionModesState,
};
use gtk4 as gtk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::Value;

use crate::runtime::BackendController;
use crate::state::{
    ComposerDraft, GitRepoInfo, LaunchConfig, LifetimeStats, PreviewItem, PreviewObjectKind,
    SessionSummaryItem, SubagentItem, TodoItem, TodoStatus, WorkspaceStore, compact_path,
    composer_draft_key, folder_display_name, truncate_chars,
};
use crate::tray::{TrayAction, TrayIndicator};
use crate::ui::chat_view::ChatView;
use crate::ui::composer::Composer;
use crate::ui::markdown::MarkdownCallbacks;
use crate::ui::preferences::{PreferencesPageTarget, apply_color_scheme};
use crate::ui::preview_pane::PreviewPane;
use crate::ui::sidebar::Sidebar;
use crate::ui::stats_window::StatsWindow;

const QUOTA_POST_TURN_DEBOUNCE_SECS: u64 = 60;
const RECONNECT_BACKOFF_SECS: &[u64] = &[1, 2, 4, 8, 15];

struct DraftSession {
    session_id: String,
    cwd: PathBuf,
    modes: Option<SessionModesState>,
    config_options: Vec<SessionConfigOption>,
}

struct WindowState {
    config: LaunchConfig,
    workspaces: WorkspaceStore,
    cwd: PathBuf,
    git_info_by_cwd: HashMap<PathBuf, GitRepoInfo>,
    workspace_files: HashMap<PathBuf, Vec<String>>,
    available_commands: Vec<AvailableCommand>,
    connected: bool,
    reconnect_attempts: u32,
    shutting_down: bool,
    auth_required: bool,
    auth_methods: Vec<AuthMethod>,
    capabilities: AgentCapabilities,
    creating_session: bool,
    preparing_draft: bool,
    draft_session: Option<DraftSession>,
    connection_summary: String,
    account: AccountInfo,
    quota: Option<QuotaSnapshot>,
    quota_loading: bool,
    quota_error: Option<String>,
    last_quota_fetch: Option<Instant>,
    run_stats: LifetimeStats,
    lifetime_stats: LifetimeStats,
    active_session_id: Option<String>,
    pending_restore_session_id: Option<String>,
    composer_drafts: HashMap<String, ComposerDraft>,
    active_draft_key: String,
    default_modes: Option<SessionModesState>,
    default_config_options: Vec<SessionConfigOption>,
    pending_config_overrides: HashMap<String, Value>,
    pending_mode_override: Option<String>,
    session_order: Vec<String>,
    sessions: HashMap<String, SessionSummaryItem>,
    chat_views: HashMap<String, ChatView>,
}

/// Pure flat Antigravity App-inspired main window:
/// - Persistent multi-project `Sidebar` with grouped sessions + `session/list` & `session/load`
/// - Centered single `Composer` with start-screen project popover, pre-warmed Model/Thinking/Mode, and Git branch picker
/// - Clickable cache/context pill shown only during active usage
/// - Native `adw::PreferencesDialog` (`Ctrl+,`), standalone `StatsWindow` (`Ctrl+Shift+U`), and GNOME Shell Tray.
#[derive(Clone)]
pub struct MainWindow {
    app: adw::Application,
    window: adw::ApplicationWindow,
    split_view: adw::OverlaySplitView,
    right_split: adw::OverlaySplitView,
    toast_overlay: adw::ToastOverlay,
    banner: adw::Banner,
    back_to_parent_btn: gtk::Button,
    back_to_parent_label: gtk::Label,
    header_title_label: gtk::Label,
    usage_pill_btn: gtk::Button,
    usage_pill_label: gtk::Label,
    preview_toggle_btn: gtk::Button,
    top_spacer: gtk::Box,
    bottom_spacer: gtk::Box,
    start_project_clamp: adw::Clamp,
    start_project_btn: gtk::Button,
    start_project_label: gtk::Label,
    start_project_popover: gtk::Popover,
    start_project_list: gtk::Box,
    todo_strip_clamp: adw::Clamp,
    todo_strip_label: gtk::Label,
    todo_strip_chevron: gtk::Image,
    todo_strip_revealer: gtk::Revealer,
    todo_strip_list: gtk::Box,
    stack: gtk::Stack,
    sidebar: Sidebar,
    preview_pane: PreviewPane,
    composer: Composer,
    stats_window: StatsWindow,
    tray: Rc<RefCell<Option<TrayIndicator>>>,
    quota_timer: Rc<RefCell<Option<glib::SourceId>>>,
    reconnect_timer: Rc<RefCell<Option<glib::SourceId>>>,
    code_line_numbers: Rc<Cell<bool>>,
    backend: BackendController,
    state: Rc<RefCell<WindowState>>,
}

impl MainWindow {
    pub fn build(app: &adw::Application, mut config: LaunchConfig) -> Self {
        apply_color_scheme(config.settings.color_scheme);

        let workspaces = WorkspaceStore::load(&config.initial_cwd, config.explicit_cwd);
        let active_cwd = workspaces.active_path(&config.initial_cwd);
        config.initial_cwd = active_cwd.clone();

        let (init_win_w, init_win_h) = config.settings.resolved_window_size();
        let init_win_max = config.settings.window_maximized;
        let open_file_on_start = config.open_file_on_start.clone();
        let pending_restore_session_id =
            if !config.explicit_cwd && open_file_on_start.is_none() {
                config.settings.last_active_session_id.clone()
            } else {
                None
            };
        let initial_draft_key = composer_draft_key(None, &active_cwd);

        let (backend, event_rx) = BackendController::start();

        let state = Rc::new(RefCell::new(WindowState {
            cwd: active_cwd.clone(),
            workspaces,
            git_info_by_cwd: HashMap::new(),
            workspace_files: HashMap::new(),
            available_commands: Vec::new(),
            config: config.clone(),
            connected: false,
            reconnect_attempts: 0,
            shutting_down: false,
            auth_required: false,
            auth_methods: Vec::new(),
            capabilities: AgentCapabilities::default(),
            creating_session: false,
            preparing_draft: false,
            draft_session: None,
            connection_summary: "Подключение к ACP…".to_string(),
            account: AccountInfo::default(),
            quota: None,
            quota_loading: false,
            quota_error: None,
            last_quota_fetch: None,
            run_stats: LifetimeStats::default(),
            lifetime_stats: LifetimeStats::load(),
            active_session_id: None,
            pending_restore_session_id,
            composer_drafts: HashMap::new(),
            active_draft_key: initial_draft_key,
            default_modes: None,
            default_config_options: Vec::new(),
            pending_config_overrides: HashMap::new(),
            pending_mode_override: None,
            session_order: Vec::new(),
            sessions: HashMap::new(),
            chat_views: HashMap::new(),
        }));

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Agy Desktop")
            .default_width(init_win_w)
            .default_height(init_win_h)
            .width_request(380)
            .height_request(480)
            .build();
        if init_win_max {
            window.maximize();
        }

        let header = adw::HeaderBar::builder()
            .css_classes(["clean-headerbar"])
            .build();

        let show_sidebar_btn = gtk::Button::builder()
            .icon_name("sidebar-show-symbolic")
            .tooltip_text("Показать боковую панель (Ctrl+B)")
            .focus_on_click(false)
            .css_classes(["flat"])
            .build();
        header.pack_start(&show_sidebar_btn);

        let back_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();
        back_inner.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
        let back_to_parent_label = gtk::Label::builder()
            .label("Родительский чат")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(22)
            .css_classes(["caption"])
            .build();
        back_inner.append(&back_to_parent_label);
        let back_to_parent_btn = gtk::Button::builder()
            .child(&back_inner)
            .tooltip_text("Вернуться в родительскую сессию")
            .focus_on_click(false)
            .visible(false)
            .css_classes(["flat", "parent-back-btn"])
            .build();
        header.pack_start(&back_to_parent_btn);

        let header_title_label = gtk::Label::builder()
            .label("")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        header.set_title_widget(Some(&header_title_label));

        let preview_toggle_btn = gtk::Button::builder()
            .icon_name("sidebar-show-right-symbolic")
            .tooltip_text("Панель предпросмотра и объектов (Ctrl+Shift+I)")
            .focus_on_click(false)
            .css_classes(["flat"])
            .visible(false)
            .build();
        header.pack_end(&preview_toggle_btn);

        let usage_pill_label = gtk::Label::new(None);
        let usage_pill_btn = gtk::Button::builder()
            .child(&usage_pill_label)
            .focus_on_click(false)
            .css_classes(["flat", "usage-pill"])
            .visible(false)
            .build();
        header.pack_end(&usage_pill_btn);

        let banner = adw::Banner::builder()
            .revealed(false)
            .button_label("Переподключить")
            .build();

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .vexpand(true)
            .hexpand(true)
            .visible(false)
            .build();

        let composer = Composer::new();

        // Deferred callbacks for sidebar, start-screen switcher, and stats window
        let on_toggle_sb_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_add_project_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_new_chat_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_open_stats_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_open_ext_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_prefs_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_refresh_quota_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> =
            Rc::new(RefCell::new(None));
        let on_reset_stats_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_auth_slot: Rc<RefCell<Option<Box<dyn Fn(String)>>>> = Rc::new(RefCell::new(None));

        let toggle_ref1 = Rc::clone(&on_toggle_sb_slot);
        let add_ref1 = Rc::clone(&on_add_project_slot);
        let new_ref1 = Rc::clone(&on_new_chat_slot);
        let stats_ref1 = Rc::clone(&on_open_stats_slot);
        let ext_ref1 = Rc::clone(&on_open_ext_slot);
        let prefs_ref1 = Rc::clone(&on_prefs_slot);
        let sidebar = Sidebar::new(
            move || {
                if let Some(cb) = toggle_ref1.borrow().as_ref() {
                    cb();
                }
            },
            move || {
                if let Some(cb) = new_ref1.borrow().as_ref() {
                    cb();
                }
            },
            move || {
                if let Some(cb) = stats_ref1.borrow().as_ref() {
                    cb();
                }
            },
            move || {
                if let Some(cb) = ext_ref1.borrow().as_ref() {
                    cb();
                }
            },
            move || {
                if let Some(cb) = add_ref1.borrow().as_ref() {
                    cb();
                }
            },
            move || {
                if let Some(cb) = prefs_ref1.borrow().as_ref() {
                    cb();
                }
            },
        );

        let refresh_ref = Rc::clone(&on_refresh_quota_slot);
        let reset_ref = Rc::clone(&on_reset_stats_slot);
        let auth_ref = Rc::clone(&on_auth_slot);
        let prefs_ref2 = Rc::clone(&on_prefs_slot);
        let stats_window = StatsWindow::new(
            app,
            move || {
                if let Some(cb) = refresh_ref.borrow().as_ref() {
                    cb();
                }
            },
            move || {
                if let Some(cb) = reset_ref.borrow().as_ref() {
                    cb();
                }
            },
            move |method_id| {
                if let Some(cb) = auth_ref.borrow().as_ref() {
                    cb(method_id);
                }
            },
            move || {
                if let Some(cb) = prefs_ref2.borrow().as_ref() {
                    cb();
                }
            },
        );

        // Start-screen clickable project selector (`📁 agy-adwaita ▾`) with saved-projects popover
        let proj_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let proj_icon = gtk::Image::from_icon_name("folder-symbolic");
        proj_icon.add_css_class("dim-label");
        let start_project_label = gtk::Label::new(Some(&folder_display_name(&active_cwd)));
        let proj_down = gtk::Image::from_icon_name("pan-down-symbolic");
        proj_down.add_css_class("dim-label");
        proj_inner.append(&proj_icon);
        proj_inner.append(&start_project_label);
        proj_inner.append(&proj_down);

        let start_project_btn = gtk::Button::builder()
            .child(&proj_inner)
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .tooltip_text(compact_path(&active_cwd))
            .css_classes(["flat", "start-project-btn"])
            .build();

        let start_project_list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();

        let start_project_popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .child(&start_project_list)
            .build();
        start_project_popover.set_parent(&start_project_btn);

        let start_project_clamp = adw::Clamp::builder()
            .maximum_size(740)
            .tightening_threshold(580)
            .margin_start(18)
            .margin_end(18)
            .margin_bottom(2)
            .child(&start_project_btn)
            .build();

        let top_spacer = gtk::Box::builder().vexpand(true).build();
        // Slight extra bottom weight lifts the start-screen composer to the true optical center
        let bottom_spacer = gtk::Box::builder().vexpand(true).margin_bottom(72).build();

        // Sticky collapsible Todo checklist strip shown above the composer whenever the active agent has a plan
        let todo_strip_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["todo-strip-card"])
            .build();

        let todo_hdr_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(7)
            .valign(gtk::Align::Center)
            .build();
        let todo_icon = gtk::Image::from_icon_name("checkbox-checked-symbolic");
        todo_icon.add_css_class("dim-label");
        let todo_strip_label = gtk::Label::builder()
            .label("")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption"])
            .build();
        let todo_strip_chevron = gtk::Image::from_icon_name("pan-end-symbolic");
        todo_strip_chevron.add_css_class("dim-label");
        todo_hdr_row.append(&todo_icon);
        todo_hdr_row.append(&todo_strip_label);
        todo_hdr_row.append(&todo_strip_chevron);

        let todo_strip_btn = gtk::Button::builder()
            .child(&todo_hdr_row)
            .focus_on_click(false)
            .css_classes(["flat", "todo-strip-btn"])
            .build();

        let todo_strip_list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(2)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();

        let todo_strip_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(false)
            .child(&todo_strip_list)
            .build();

        {
            let rev = todo_strip_revealer.clone();
            let chev = todo_strip_chevron.clone();
            todo_strip_btn.connect_clicked(move |_| {
                let next = !rev.reveals_child();
                rev.set_reveal_child(next);
                chev.set_icon_name(Some(if next {
                    "pan-down-symbolic"
                } else {
                    "pan-end-symbolic"
                }));
            });
        }

        todo_strip_card.append(&todo_strip_btn);
        todo_strip_card.append(&todo_strip_revealer);

        let todo_strip_clamp = adw::Clamp::builder()
            .maximum_size(740)
            .tightening_threshold(580)
            .margin_start(18)
            .margin_end(18)
            .margin_bottom(4)
            .visible(false)
            .child(&todo_strip_card)
            .build();

        let main_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["main-canvas"])
            .build();
        main_col.append(&banner);
        main_col.append(&top_spacer);
        main_col.append(&start_project_clamp);
        main_col.append(&stack);
        main_col.append(&todo_strip_clamp);
        main_col.append(composer.widget());
        main_col.append(&bottom_spacer);

        let content_toolbar = adw::ToolbarView::new();
        content_toolbar.add_css_class("main-canvas");
        content_toolbar.add_top_bar(&header);
        content_toolbar.set_content(Some(&main_col));

        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&content_toolbar));

        let initial_code_lines = config.settings.code_line_numbers;
        let code_line_numbers = Rc::new(Cell::new(initial_code_lines));

        let on_close_preview_slot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_preview_toast_slot: Rc<RefCell<Option<Box<dyn Fn(&str)>>>> =
            Rc::new(RefCell::new(None));
        let on_preview_open_file_slot: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>> =
            Rc::new(RefCell::new(None));
        let on_preview_open_uri_slot: Rc<RefCell<Option<Box<dyn Fn(&str)>>>> =
            Rc::new(RefCell::new(None));

        let close_prev_ref = Rc::clone(&on_close_preview_slot);
        let toast_prev_ref = Rc::clone(&on_preview_toast_slot);
        let open_file_prev_ref = Rc::clone(&on_preview_open_file_slot);
        let open_uri_prev_ref = Rc::clone(&on_preview_open_uri_slot);
        let preview_pane = PreviewPane::new(
            move || {
                if let Some(cb) = close_prev_ref.borrow().as_ref() {
                    cb();
                }
            },
            move |msg| {
                if let Some(cb) = toast_prev_ref.borrow().as_ref() {
                    cb(msg);
                }
            },
            move |path| {
                if let Some(cb) = open_file_prev_ref.borrow().as_ref() {
                    cb(path);
                }
            },
            move |uri| {
                if let Some(cb) = open_uri_prev_ref.borrow().as_ref() {
                    cb(uri);
                }
            },
            Rc::clone(&code_line_numbers),
        );

        let initial_right_frac =
            (f64::from(config.settings.right_pane.width_fraction_x1000) / 1000.0).clamp(0.20, 0.72);
        preview_pane.set_layout(config.settings.right_pane.clone());

        let right_split = adw::OverlaySplitView::builder()
            .sidebar_position(gtk::PackType::End)
            .sidebar(preview_pane.widget())
            .content(&toast_overlay)
            .min_sidebar_width(280.0)
            .max_sidebar_width(880.0)
            .sidebar_width_fraction(initial_right_frac)
            .show_sidebar(false)
            .enable_show_gesture(true)
            .enable_hide_gesture(true)
            .build();

        let split_view = adw::OverlaySplitView::builder()
            .sidebar(sidebar.widget())
            .content(&right_split)
            .min_sidebar_width(245.0)
            .max_sidebar_width(295.0)
            .sidebar_width_fraction(0.23)
            .show_sidebar(true)
            .enable_show_gesture(true)
            .enable_hide_gesture(true)
            .build();

        split_view
            .bind_property("show-sidebar", &show_sidebar_btn, "visible")
            .invert_boolean()
            .sync_create()
            .build();

        let sv_for_show = split_view.clone();
        show_sidebar_btn.connect_clicked(move |_| {
            sv_for_show.set_show_sidebar(true);
        });

        let sv_for_hide = split_view.clone();
        *on_toggle_sb_slot.borrow_mut() = Some(Box::new(move || {
            sv_for_hide.set_show_sidebar(!sv_for_hide.shows_sidebar());
        }));

        let rsv_for_close = right_split.clone();
        *on_close_preview_slot.borrow_mut() = Some(Box::new(move || {
            rsv_for_close.set_show_sidebar(false);
        }));

        let rsv_for_btn = right_split.clone();
        preview_toggle_btn.connect_clicked(move |_| {
            rsv_for_btn.set_show_sidebar(!rsv_for_btn.shows_sidebar());
        });

        // Breakpoint 1 (<=1180sp): collapse right Preview Pane into an overlay
        let bp_right_cond = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            1180.0,
            adw::LengthUnit::Sp,
        );
        let bp_right = adw::Breakpoint::new(bp_right_cond);
        bp_right.add_setter(&right_split, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(bp_right);

        // Breakpoint 2 (<=850sp): collapse both sidebars into overlays
        let bp_cond = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            850.0,
            adw::LengthUnit::Sp,
        );
        let breakpoint = adw::Breakpoint::new(bp_cond);
        breakpoint.add_setter(&right_split, "collapsed", Some(&true.to_value()));
        breakpoint.add_setter(&split_view, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(breakpoint);

        window.set_content(Some(&split_view));

        let initial_width = config.settings.chat_width.max_pixels();
        let initial_send_key = config.settings.send_key;
        let initial_show_tray = config.settings.show_tray_indicator;
        let initial_poll_secs = config.settings.quota_poll.interval_secs();

        start_project_clamp.set_maximum_size(initial_width);
        todo_strip_clamp.set_maximum_size(initial_width);
        composer.set_max_width(initial_width);
        composer.set_send_key(initial_send_key);

        let this = Self {
            app: app.clone(),
            window,
            split_view,
            right_split,
            toast_overlay,
            banner,
            back_to_parent_btn,
            back_to_parent_label,
            header_title_label,
            usage_pill_btn,
            usage_pill_label,
            preview_toggle_btn,
            top_spacer,
            bottom_spacer,
            start_project_clamp,
            start_project_btn,
            start_project_label,
            start_project_popover,
            start_project_list,
            todo_strip_clamp,
            todo_strip_label,
            todo_strip_chevron,
            todo_strip_revealer,
            todo_strip_list,
            stack,
            sidebar,
            preview_pane,
            composer,
            stats_window,
            tray: Rc::new(RefCell::new(None)),
            quota_timer: Rc::new(RefCell::new(None)),
            reconnect_timer: Rc::new(RefCell::new(None)),
            code_line_numbers,
            backend,
            state,
        };

        {
            let w = this.clone();
            *on_preview_toast_slot.borrow_mut() = Some(Box::new(move |msg| w.show_toast(msg)));
        }
        {
            let w = this.clone();
            *on_preview_open_file_slot.borrow_mut() =
                Some(Box::new(move |path| w.open_config_file(path)));
        }
        {
            let w = this.clone();
            *on_preview_open_uri_slot.borrow_mut() =
                Some(Box::new(move |uri| w.handle_uri_activation(uri, None)));
        }

        {
            let w = this.clone();
            *on_add_project_slot.borrow_mut() = Some(Box::new(move || w.open_folder_dialog()));
        }
        {
            let w = this.clone();
            *on_new_chat_slot.borrow_mut() = Some(Box::new(move || w.show_new_chat_screen()));
        }
        {
            let w = this.clone();
            *on_open_stats_slot.borrow_mut() = Some(Box::new(move || w.open_stats_window()));
        }
        {
            let w = this.clone();
            *on_open_ext_slot.borrow_mut() = Some(Box::new(move || {
                w.open_preferences_page(PreferencesPageTarget::Extensions)
            }));
        }
        {
            let w = this.clone();
            *on_prefs_slot.borrow_mut() = Some(Box::new(move || w.open_preferences()));
        }
        {
            let w = this.clone();
            *on_refresh_quota_slot.borrow_mut() = Some(Box::new(move || w.refresh_quota()));
        }
        {
            let w = this.clone();
            *on_reset_stats_slot.borrow_mut() = Some(Box::new(move || w.reset_lifetime_stats()));
        }
        {
            let w = this.clone();
            *on_auth_slot.borrow_mut() = Some(Box::new(move |method_id| {
                w.show_toast("Запуск авторизации ACP…");
                w.backend.authenticate(method_id);
            }));
        }

        // Withdraw desktop notifications automatically when window regains focus
        let app_for_focus = app.clone();
        this.window.connect_is_active_notify(move |win| {
            if win.is_active() {
                app_for_focus.withdraw_notification("agy-permission");
                app_for_focus.withdraw_notification("agy-done");
            }
        });

        // Initial sidebar projects sync
        this.sync_projects_ui();

        this.wire_actions(app);
        this.wire_events(event_rx);
        if initial_show_tray {
            this.start_tray_indicator();
        }
        this.reschedule_quota_timer(initial_poll_secs);

        let (initial_cfg, all_ws_paths) = {
            let st = this.state.borrow();
            let mut paths: Vec<PathBuf> = st
                .workspaces
                .workspaces
                .iter()
                .map(|w| w.path.clone())
                .collect();
            if !paths.contains(&st.cwd) {
                paths.push(st.cwd.clone());
            }
            (st.config.clone(), paths)
        };
        this.backend.connect(initial_cfg);
        for ws_path in all_ws_paths {
            this.backend.detect_git_info(ws_path);
        }
        let active_ws = this.state.borrow().cwd.clone();
        this.composer.set_cwd(active_ws.clone());
        this.preview_pane.set_terminal_cwd(&active_ws);
        this.backend.scan_workspace_files(active_ws);
        this.sync_composer_context_lists();
        this.refresh_quota();
        this.sync_stats_and_tray();

        if let Some(start_file) = open_file_on_start
            && start_file.is_file()
        {
            this.open_local_file_preview(start_file);
        }

        this
    }

    pub fn present(&self) {
        self.window.present();
        self.composer.focus_input();
    }

    fn start_tray_indicator(&self) {
        if self.tray.borrow().is_some() {
            return;
        }
        let w = self.clone();
        let tray = TrayIndicator::start(move |action| match action {
            TrayAction::OpenStats => w.open_stats_window(),
            TrayAction::RefreshQuota => w.refresh_quota(),
            TrayAction::OpenMain => w.present(),
            TrayAction::Quit => {
                w.state.borrow_mut().shutting_down = true;
                w.cancel_reconnect_timer();
                w.persist_window_state();
                w.backend.shutdown();
                w.app.quit();
            }
        });
        *self.tray.borrow_mut() = tray;
    }

    fn stop_tray_indicator(&self) {
        *self.tray.borrow_mut() = None;
    }

    fn reschedule_quota_timer(&self, interval_secs: Option<u64>) {
        if let Some(old_id) = self.quota_timer.borrow_mut().take() {
            old_id.remove();
        }
        let Some(secs) = interval_secs else {
            return;
        };
        let w = self.clone();
        let win_weak = self.window.downgrade();
        let id = glib::timeout_add_local(Duration::from_secs(secs), move || {
            if win_weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            w.refresh_quota();
            glib::ControlFlow::Continue
        });
        *self.quota_timer.borrow_mut() = Some(id);
    }

    fn create_chat_view(&self, session_id: String, session_cwd: PathBuf) -> ChatView {
        let (max_width, smooth, show_thinking) = {
            let st = self.state.borrow();
            (
                st.config.settings.chat_width.max_pixels(),
                st.config.settings.smooth_streaming,
                st.config.settings.show_thinking,
            )
        };
        let w_obj = self.clone();
        let on_objects_changed: Rc<dyn Fn()> = Rc::new(move || w_obj.sync_active_preview_pane());

        let w_todo = self.clone();
        let sid_todo = session_id.clone();
        let on_todos_changed: Rc<dyn Fn(Vec<TodoItem>)> = Rc::new(move |todos| {
            let is_active = {
                let mut st = w_todo.state.borrow_mut();
                if let Some(item) = st.sessions.get_mut(&sid_todo) {
                    item.todos = todos;
                }
                st.active_session_id.as_deref() == Some(sid_todo.as_str())
            };
            if is_active {
                w_todo.sync_active_agent_widgets();
            }
        });

        let w_sub = self.clone();
        let sid_sub = session_id.clone();
        let on_subagents_changed: Rc<dyn Fn(Vec<SubagentItem>)> = Rc::new(move |subagents| {
            let is_active = {
                let mut st = w_sub.state.borrow_mut();
                if let Some(item) = st.sessions.get_mut(&sid_sub) {
                    item.subagents = subagents;
                }
                st.active_session_id.as_deref() == Some(sid_sub.as_str())
            };
            if is_active {
                w_sub.sync_active_agent_widgets();
            }
        });

        let w_open = self.clone();
        let parent_sid = session_id.clone();
        let cwd_for_sub = session_cwd.clone();
        let on_open_subagent: Rc<dyn Fn(String, String)> = Rc::new(move |child_sid, role| {
            w_open.open_subagent_session(child_sid, parent_sid.clone(), role, cwd_for_sub.clone());
        });

        ChatView::new(
            session_id,
            self.markdown_callbacks(session_cwd),
            max_width,
            smooth,
            show_thinking,
            on_objects_changed,
            on_todos_changed,
            on_subagents_changed,
            on_open_subagent,
        )
    }

    fn open_subagent_session(
        &self,
        child_session_id: String,
        parent_session_id: String,
        role: String,
        cwd: PathBuf,
    ) {
        let clean_id = child_session_id.trim().to_string();
        if clean_id.is_empty() {
            self.show_toast("Некорректный ID сессии субагента");
            return;
        }
        let added_item = {
            let mut st = self.state.borrow_mut();
            if let Some(existing) = st.sessions.get_mut(&clean_id) {
                if existing.parent_session_id.is_none() && !parent_session_id.is_empty() {
                    existing.parent_session_id = Some(parent_session_id.clone());
                }
                None
            } else {
                let item = SessionSummaryItem::from_subagent(
                    clean_id.clone(),
                    parent_session_id,
                    role,
                    cwd,
                );
                st.session_order.insert(0, clean_id.clone());
                st.sessions.insert(clean_id.clone(), item.clone());
                Some(item)
            }
        };
        if let Some(item) = added_item {
            self.sidebar.add_session(&item, true);
        }
        self.switch_to_session(&clean_id);
    }

    fn sync_active_agent_widgets(&self) {
        let (todos, subagents, parent_info, subagent_role) = {
            let st = self.state.borrow();
            let active = st
                .active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid));
            match active {
                Some(item) => {
                    let parent = item.parent_session_id.as_ref().map(|pid| {
                        let title = st
                            .sessions
                            .get(pid)
                            .map(|p| p.title.clone())
                            .unwrap_or_else(|| "Родительский чат".to_string());
                        (pid.clone(), title)
                    });
                    (
                        item.todos.clone(),
                        item.subagents.clone(),
                        parent,
                        item.subagent_role.clone(),
                    )
                }
                None => (Vec::new(), Vec::new(), None, None),
            }
        };

        // Header parent breadcrumb button & subagent role tooltip
        if let Some((_pid, parent_title)) = parent_info {
            self.back_to_parent_label
                .set_label(&truncate_chars(&parent_title, 22));
            self.back_to_parent_btn.set_tooltip_text(Some(&format!(
                "Вернуться в родительский чат «{parent_title}»"
            )));
            self.back_to_parent_btn.set_visible(true);
        } else {
            self.back_to_parent_btn.set_visible(false);
        }
        if let Some(role) = subagent_role {
            self.header_title_label
                .set_tooltip_text(Some(&format!("Сессия субагента · {role}")));
        } else {
            self.header_title_label.set_tooltip_text(None);
        }

        // Right Preview Pane Agent tab
        self.preview_pane.set_agent_state(&todos, &subagents);
        if !todos.is_empty() || !subagents.is_empty() {
            self.preview_toggle_btn.set_visible(true);
        }

        // Sticky collapsible Todo strip above composer
        while let Some(c) = self.todo_strip_list.first_child() {
            self.todo_strip_list.remove(&c);
        }
        if todos.is_empty() {
            self.todo_strip_clamp.set_visible(false);
            self.todo_strip_revealer.set_reveal_child(false);
            self.todo_strip_chevron
                .set_icon_name(Some("pan-end-symbolic"));
            return;
        }

        let total = todos.len();
        let done = todos
            .iter()
            .filter(|t| matches!(t.status, TodoStatus::Done))
            .count();
        let summary = if let Some(curr) = todos
            .iter()
            .find(|t| matches!(t.status, TodoStatus::InProgress))
        {
            format!("Задачи: {done}/{total} · {}", truncate_chars(&curr.title, 64))
        } else if done == total {
            format!("Все задачи выполнены ({done}/{total})")
        } else if let Some(next) = todos
            .iter()
            .find(|t| matches!(t.status, TodoStatus::Pending))
        {
            format!("Задачи: {done}/{total} · {}", truncate_chars(&next.title, 64))
        } else {
            format!("Задачи: {done}/{total}")
        };
        self.todo_strip_label.set_label(&summary);

        for item in &todos {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(7)
                .valign(gtk::Align::Start)
                .build();
            let (marker, css) = match item.status {
                TodoStatus::Done => ("✓", "tool-status-ok"),
                TodoStatus::InProgress => ("●", "todo-status-active"),
                TodoStatus::Failed => ("✕", "tool-status-fail"),
                TodoStatus::Skipped => ("–", "dim-label"),
                TodoStatus::Pending => ("○", "dim-label"),
            };
            row.append(
                &gtk::Label::builder()
                    .label(marker)
                    .css_classes(["caption", css])
                    .build(),
            );
            row.append(
                &gtk::Label::builder()
                    .label(&item.title)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .hexpand(true)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .css_classes(match item.status {
                        TodoStatus::Done | TodoStatus::Skipped => vec!["caption", "dim-label"],
                        TodoStatus::InProgress => vec!["caption", "heading"],
                        _ => vec!["caption"],
                    })
                    .build(),
            );
            self.todo_strip_list.append(&row);
        }

        self.todo_strip_clamp.set_visible(true);
    }

    fn open_local_file_preview(&self, path: PathBuf) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        let is_img = ext.as_deref().is_some_and(|e| {
            matches!(e, "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp")
        });
        self.open_preview_item(PreviewItem {
            id: format!("file:{}", path.display()),
            title: folder_display_name(&path),
            subtitle: Some(compact_path(&path)),
            icon_name: if is_img {
                "image-x-generic-symbolic"
            } else {
                "text-x-generic-symbolic"
            },
            badge: ext,
            kind: if is_img {
                PreviewObjectKind::Image { path }
            } else {
                PreviewObjectKind::File { path }
            },
        });
    }

    fn open_preview_item(&self, item: PreviewItem) {
        let active_view = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.chat_views.get(sid).cloned())
        };
        if let Some(view) = active_view {
            view.register_preview_item(item.clone());
        }
        self.preview_pane.show_item(item);
        self.preview_toggle_btn.set_visible(true);
        self.right_split.set_show_sidebar(true);
    }

    fn sync_active_preview_pane(&self) {
        let active_view = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.chat_views.get(sid).cloned())
        };
        match active_view {
            Some(view) => {
                let items = view.preview_items();
                let count = items.len();
                let tip = if count > 0 {
                    format!("Панель предпросмотра · объектов: {count} (Ctrl+Shift+I)")
                } else {
                    "Панель предпросмотра и объектов (Ctrl+Shift+I)".to_string()
                };
                self.preview_toggle_btn.set_tooltip_text(Some(&tip));
                self.preview_toggle_btn.set_visible(true);
                self.preview_pane.set_session_items(&items);
            }
            None => {
                let has_git = {
                    let st = self.state.borrow();
                    st.git_info_by_cwd.contains_key(&st.cwd)
                };
                let keep_visible = has_git || self.preview_pane.has_open_tabs();
                self.preview_toggle_btn.set_visible(keep_visible);
                if !keep_visible {
                    self.right_split.set_show_sidebar(false);
                }
                self.preview_pane.clear_session_data();
            }
        }
    }

    fn maybe_send_desktop_notification(&self, id: &str, title: &str, body: &str) {
        let enabled = self.state.borrow().config.settings.desktop_notifications;
        if !enabled || self.window.is_active() {
            return;
        }
        let notif = gio::Notification::new(title);
        notif.set_body(Some(body));
        self.app.send_notification(Some(id), &notif);
    }

    fn handle_uri_activation(&self, uri: &str, session_cwd: Option<&PathBuf>) {
        // Subagent / conversation links (`conversation://<id>`) jump directly to that session
        if let Some(rest) = uri.strip_prefix("conversation://") {
            let conv_id = rest
                .split(['#', '?'])
                .next()
                .unwrap_or(rest)
                .trim_matches('/')
                .to_string();
            if !conv_id.is_empty() {
                let (parent_sid, cwd) = {
                    let st = self.state.borrow();
                    (
                        st.active_session_id.clone().unwrap_or_default(),
                        session_cwd.cloned().unwrap_or_else(|| st.cwd.clone()),
                    )
                };
                self.open_subagent_session(conv_id, parent_sid, "Субагент".to_string(), cwd);
                return;
            }
        }

        // Local file links open directly inside the right Preview Pane when readable on disk
        let local_path = if let Some(stripped) = uri.strip_prefix("file://") {
            // Strip optional `#L12-L34` line fragments
            let clean = stripped.split('#').next().unwrap_or(stripped);
            Some(PathBuf::from(clean))
        } else if !uri.contains("://") && !uri.starts_with("mailto:") {
            let clean = uri.split('#').next().unwrap_or(uri);
            let p = PathBuf::from(clean);
            if p.is_absolute() {
                Some(p)
            } else {
                session_cwd.map(|cwd| cwd.join(p))
            }
        } else {
            None
        };

        if let Some(path) = local_path
            && path.is_file()
        {
            self.open_local_file_preview(path);
            return;
        }

        if uri.starts_with("file://") {
            let file = gio::File::for_uri(uri);
            gtk::FileLauncher::new(Some(&file)).launch(
                Some(&self.window),
                gio::Cancellable::NONE,
                |_| {},
            );
        } else if uri.contains("://") || uri.starts_with("mailto:") {
            gtk::UriLauncher::new(uri).launch(
                Some(&self.window),
                gio::Cancellable::NONE,
                |_| {},
            );
        }
    }

    fn markdown_callbacks(&self, session_cwd: PathBuf) -> MarkdownCallbacks {
        let w_toast = self.clone();
        let on_toast: Rc<dyn Fn(&str)> = Rc::new(move |msg| w_toast.show_toast(msg));

        let w_uri = self.clone();
        let cwd_for_uri = session_cwd.clone();
        let on_open_uri: Rc<dyn Fn(&str)> =
            Rc::new(move |uri| w_uri.handle_uri_activation(uri, Some(&cwd_for_uri)));

        let w_prev = self.clone();
        let on_preview: Rc<dyn Fn(PreviewItem)> =
            Rc::new(move |item| w_prev.open_preview_item(item));

        MarkdownCallbacks {
            on_toast,
            on_open_uri,
            on_preview: Some(on_preview),
            session_cwd: Some(session_cwd),
            code_line_numbers: Rc::clone(&self.code_line_numbers),
        }
    }

    fn show_toast(&self, message: &str) {
        let toast = adw::Toast::new(message);
        toast.set_timeout(3);
        self.toast_overlay.add_toast(toast);
    }
}
