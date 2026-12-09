use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use agy_acp::{
    AccountInfo, AgentCapabilities, AuthMethod, AvailableCommand, QuotaSnapshot,
    SessionConfigOption, SessionModesState, SessionUpdate,
};
use gtk4 as gtk;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::Value;

use crate::customizations::discover_customizations;
use crate::runtime::{BackendController, BackendEvent};
use crate::state::{
    AgyCliSettings, AppSettings, ComposerAttachment, ComposerSubmission, GitRepoInfo, LaunchConfig,
    LifetimeStats, MentionCandidate, MentionKind, PreviewItem, PreviewObjectKind, SessionStatus,
    SessionSummaryItem, SlashCommandItem, SubagentItem, TodoItem, TodoStatus, WorkspaceStore,
    compact_path, folder_display_name, format_tokens, normalize_dir_path, truncate_chars,
};
use crate::tray::{TrayAction, TrayIndicator};
use crate::ui::chat_view::ChatView;
use crate::ui::composer::Composer;
use crate::ui::markdown::MarkdownCallbacks;
use crate::ui::palette::{
    PaletteAction, PaletteItem, present_command_palette, present_shortcuts_dialog,
};
use crate::ui::preferences::{
    PreferencesCallbacks, PreferencesPageTarget, apply_color_scheme, present_preferences_dialog,
};
use crate::ui::preview_pane::PreviewPane;
use crate::ui::sidebar::Sidebar;
use crate::ui::stats_window::{StatsDashboardData, StatsWindow};

const QUOTA_POST_TURN_DEBOUNCE_SECS: u64 = 60;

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

        let (backend, event_rx) = BackendController::start();

        let state = Rc::new(RefCell::new(WindowState {
            cwd: active_cwd.clone(),
            workspaces,
            git_info_by_cwd: HashMap::new(),
            workspace_files: HashMap::new(),
            available_commands: Vec::new(),
            config: config.clone(),
            connected: false,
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
            .default_width(1160)
            .default_height(760)
            .width_request(380)
            .height_request(480)
            .build();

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
            *on_open_ext_slot.borrow_mut() =
                Some(Box::new(move || w.open_preferences_page(PreferencesPageTarget::Extensions)));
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
            let mut paths: Vec<PathBuf> =
                st.workspaces.workspaces.iter().map(|w| w.path.clone()).collect();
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
                self.preview_toggle_btn.set_visible(has_git);
                if !has_git {
                    self.right_split.set_show_sidebar(false);
                }
                self.preview_pane.clear();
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

    fn wire_actions(&self, app: &adw::Application) {
        let w = self.clone();
        self.composer
            .connect_send(move |submission| w.submit_user_prompt(submission));

        let w = self.clone();
        self.composer
            .connect_toast(move |msg| w.show_toast(&msg));

        let w = self.clone();
        self.composer
            .connect_cancel(move || w.cancel_active_session());

        let w = self.clone();
        self.composer
            .connect_config_changed(move |cfg_id, val| w.on_config_option_selected(cfg_id, val));

        let w = self.clone();
        self.composer
            .connect_mode_changed(move |mode_id| w.on_mode_selected(mode_id));

        let w = self.clone();
        self.composer
            .connect_branch_changed(move |branch| w.on_git_branch_selected(branch));

        let w = self.clone();
        self.composer
            .connect_create_branch(move |branch| w.on_git_create_branch(branch));

        let w = self.clone();
        self.composer
            .connect_select_worktree(move |path| w.add_or_select_workspace(path, false));

        let w = self.clone();
        self.composer
            .connect_create_worktree(move |branch| w.on_git_create_worktree(branch));

        let w = self.clone();
        self.composer.connect_open_git_panel(move || {
            w.preview_pane.show_git_tab();
            w.preview_toggle_btn.set_visible(true);
            w.right_split.set_show_sidebar(true);
            let cwd = w.state.borrow().cwd.clone();
            w.backend.detect_git_info(cwd);
        });

        let w = self.clone();
        self.preview_pane.connect_refresh_git(move || {
            let cwd = w.state.borrow().cwd.clone();
            w.backend.detect_git_info(cwd);
        });

        let w = self.clone();
        self.preview_pane
            .connect_open_git_change(move |rel_path, untracked| {
                let cwd = w.state.borrow().cwd.clone();
                w.backend.load_git_diff(cwd, rel_path, untracked);
            });

        let w = self.clone();
        self.preview_pane
            .connect_stage_git_change(move |rel_path, stage| {
                let cwd = w.state.borrow().cwd.clone();
                w.backend.toggle_git_stage(cwd, rel_path, stage);
            });

        let w = self.clone();
        self.preview_pane
            .connect_revert_git_change(move |rel_path, untracked| {
                w.confirm_revert_git_file(rel_path, untracked);
            });

        let w = self.clone();
        self.preview_pane.connect_attach_git_diff(move || {
            let cwd = w.state.borrow().cwd.clone();
            let label = format!("git-diff ({})", folder_display_name(&cwd));
            w.composer
                .add_attachment(ComposerAttachment::GitDiff { cwd, label });
            w.show_toast("git diff прикреплён к сообщению");
        });

        let w = self.clone();
        self.preview_pane.connect_run_terminal(move |cmd| {
            let cwd = w.state.borrow().cwd.clone();
            w.backend.run_pane_terminal_command(cwd, cmd);
        });

        let w = self.clone();
        self.preview_pane
            .connect_attach_terminal_output(move |cmd, out| {
                w.composer.add_attachment(ComposerAttachment::ShellOutput {
                    command: cmd,
                    output: out,
                });
                w.show_toast("Вывод терминала прикреплён к сообщению");
            });

        let w = self.clone();
        self.preview_pane
            .connect_open_subagent(move |child_sid, role| {
                let (parent_sid, cwd) = {
                    let st = w.state.borrow();
                    (
                        st.active_session_id.clone().unwrap_or_default(),
                        st.cwd.clone(),
                    )
                };
                w.open_subagent_session(child_sid, parent_sid, role, cwd);
            });

        let w = self.clone();
        self.preview_pane.connect_layout_changed(move |layout| {
            let mut st = w.state.borrow_mut();
            let preserved_width = st.config.settings.right_pane.width_fraction_x1000;
            st.config.settings.right_pane = layout;
            st.config.settings.right_pane.width_fraction_x1000 = preserved_width;
            let _ = st.config.settings.save();
        });

        let w = self.clone();
        self.preview_pane
            .connect_resize_drag(move |delta_x, drag_end| {
                if delta_x.abs() > 0.1 {
                    let win_w = f64::from(w.window.width().max(400));
                    let cur_frac = w.right_split.sidebar_width_fraction();
                    let next_frac = (cur_frac - delta_x / win_w).clamp(0.20, 0.72);
                    w.right_split.set_sidebar_width_fraction(next_frac);
                }
                if drag_end {
                    let frac_x1000 =
                        (w.right_split.sidebar_width_fraction() * 1000.0).round() as u16;
                    let mut st = w.state.borrow_mut();
                    st.config.settings.right_pane.width_fraction_x1000 = frac_x1000.clamp(200, 720);
                    let _ = st.config.settings.save();
                }
            });

        let w = self.clone();
        self.back_to_parent_btn.connect_clicked(move |_| {
            let parent_id = {
                let st = w.state.borrow();
                st.active_session_id
                    .as_ref()
                    .and_then(|sid| st.sessions.get(sid))
                    .and_then(|s| s.parent_session_id.clone())
            };
            if let Some(pid) = parent_id {
                w.switch_to_session(&pid);
            }
        });

        // Sidebar signals
        let w = self.clone();
        self.sidebar
            .connect_select(move |sid| w.switch_to_session(&sid));

        let w = self.clone();
        self.sidebar
            .connect_close(move |sid| w.close_session_by_id(&sid));

        let w = self.clone();
        self.sidebar
            .connect_pin(move |sid| w.toggle_pin_session(&sid));

        let w = self.clone();
        self.sidebar
            .connect_rename(move |sid| w.present_rename_session_dialog(&sid));

        let w = self.clone();
        self.sidebar
            .connect_fork(move |sid| w.fork_session_by_id(&sid));

        let w = self.clone();
        self.sidebar.connect_select_project(move |path| {
            w.add_or_select_workspace(path, true);
        });

        let w = self.clone();
        self.sidebar.connect_new_chat_in_project(move |path| {
            w.add_or_select_workspace(path, true);
        });

        let w = self.clone();
        self.sidebar
            .connect_remove_project(move |path| w.remove_workspace(path));

        let w = self.clone();
        self.sidebar
            .connect_toggle_collapse(move |path, collapsed| {
                w.state.borrow_mut().workspaces.set_collapsed(&path, collapsed);
            });

        // Start-screen project switcher popover
        let w = self.clone();
        self.start_project_btn.connect_clicked(move |_| {
            w.rebuild_start_project_popover();
            w.start_project_popover.popup();
        });

        let w = self.clone();
        self.usage_pill_btn
            .connect_clicked(move |_| w.open_stats_window());

        let w = self.clone();
        self.banner.connect_button_clicked(move |_| {
            w.reconnect_backend();
        });

        let new_chat = gio::SimpleAction::new("new-chat", None);
        let w = self.clone();
        new_chat.connect_activate(move |_, _| w.show_new_chat_screen());
        self.window.add_action(&new_chat);

        let toggle_sb = gio::SimpleAction::new("toggle-sidebar", None);
        let sv = self.split_view.clone();
        toggle_sb.connect_activate(move |_, _| {
            sv.set_show_sidebar(!sv.shows_sidebar());
        });
        self.window.add_action(&toggle_sb);

        let focus_input = gio::SimpleAction::new("focus-input", None);
        let w = self.clone();
        focus_input.connect_activate(move |_, _| w.composer.focus_input());
        self.window.add_action(&focus_input);

        let prefs_act = gio::SimpleAction::new("preferences", None);
        let w = self.clone();
        prefs_act.connect_activate(move |_, _| w.open_preferences());
        self.window.add_action(&prefs_act);

        let stats_act = gio::SimpleAction::new("open-stats", None);
        let w = self.clone();
        stats_act.connect_activate(move |_, _| w.open_stats_window());
        self.window.add_action(&stats_act);

        let toggle_prev = gio::SimpleAction::new("toggle-preview", None);
        let rsv = self.right_split.clone();
        toggle_prev.connect_activate(move |_, _| {
            rsv.set_show_sidebar(!rsv.shows_sidebar());
        });
        self.window.add_action(&toggle_prev);

        let cmd_palette = gio::SimpleAction::new("command-palette", None);
        let w = self.clone();
        cmd_palette.connect_activate(move |_, _| w.open_command_palette());
        self.window.add_action(&cmd_palette);

        let focus_search = gio::SimpleAction::new("focus-search", None);
        let w = self.clone();
        focus_search.connect_activate(move |_, _| {
            w.split_view.set_show_sidebar(true);
            w.sidebar.focus_search();
        });
        self.window.add_action(&focus_search);

        let shortcuts_act = gio::SimpleAction::new("show-shortcuts", None);
        let w = self.clone();
        shortcuts_act.connect_activate(move |_, _| present_shortcuts_dialog(&w.window));
        self.window.add_action(&shortcuts_act);

        app.set_accels_for_action("win.new-chat", &["<Primary>n"]);
        app.set_accels_for_action("win.command-palette", &["<Primary>k"]);
        app.set_accels_for_action("win.toggle-sidebar", &["<Primary>b"]);
        app.set_accels_for_action("win.toggle-preview", &["<Primary><Shift>i"]);
        app.set_accels_for_action("win.focus-search", &["<Primary><Shift>f"]);
        app.set_accels_for_action("win.focus-input", &["<Primary>l"]);
        app.set_accels_for_action("win.preferences", &["<Primary>comma"]);
        app.set_accels_for_action("win.open-stats", &["<Primary><Shift>u"]);
        app.set_accels_for_action("win.show-shortcuts", &["<Primary>question", "F1"]);

        let key_ctrl = gtk::EventControllerKey::new();
        let w = self.clone();
        key_ctrl.connect_key_pressed(move |_ctrl, key, _keycode, _mods| {
            if key == gdk::Key::Escape && w.composer.is_streaming() {
                w.cancel_active_session();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(key_ctrl);

        let backend = self.backend.clone();
        let app_for_close = self.app.clone();
        self.window.connect_close_request(move |_| {
            backend.shutdown();
            app_for_close.quit();
            glib::Propagation::Proceed
        });
    }

    fn wire_events(&self, event_rx: async_channel::Receiver<BackendEvent>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(event) = event_rx.recv().await {
                w.handle_backend_event(event);
            }
        });
    }

    fn handle_backend_event(&self, event: BackendEvent) {
        match event {
            BackendEvent::Connecting => {
                {
                    let mut st = self.state.borrow_mut();
                    st.connected = false;
                    st.creating_session = false;
                    st.preparing_draft = false;
                    st.draft_session = None;
                    st.connection_summary = "Подключение к ACP…".to_string();
                }
                self.composer.set_creating_session(false);
                self.composer.set_connected(false);
                self.banner.set_revealed(false);
                self.sidebar.set_footer_status("ACP…", None, true);
            }
            BackendEvent::Connected {
                agent_name,
                agent_version,
                capabilities,
                auth_methods,
                account_hint,
                resolved_proxy,
                is_mock,
            } => {
                let short_ver = if is_mock {
                    "Mock".to_string()
                } else if agent_version.is_empty() {
                    "ACP".to_string()
                } else {
                    format!("v{agent_version}")
                };

                let proxy_info = if is_mock {
                    "Mock-сервер".to_string()
                } else if let Some(proxy) = &resolved_proxy {
                    format!("Proxy: {}", proxy.redacted_url())
                } else {
                    "Без прокси / системный".to_string()
                };

                let summary = format!("{agent_name} {short_ver} · {proxy_info}");
                let tooltip = format!(
                    "{summary}\nCapabilities: image={}, context={}, fork={}, list={}",
                    capabilities.supports_image(),
                    capabilities.supports_embedded_context(),
                    capabilities.supports_fork(),
                    capabilities.supports_list(),
                );
                let supports_list = capabilities.supports_list();

                let supports_image = capabilities.supports_image();
                {
                    let mut st = self.state.borrow_mut();
                    st.connected = true;
                    st.auth_required = false;
                    st.auth_methods = auth_methods;
                    st.account.merge_from(&account_hint);
                    st.capabilities = capabilities;
                    st.connection_summary = summary;
                }
                self.composer.set_supports_image(supports_image);
                self.composer.set_connected(true);
                self.banner.set_revealed(false);
                self.sidebar
                    .set_footer_status(&short_ver, Some(&tooltip), false);
                self.prepare_draft_session_if_needed();
                self.sync_stats_and_tray();

                // Load saved session history from ACP so past chats under every project appear!
                if supports_list {
                    self.backend.list_sessions(None);
                }
            }
            BackendEvent::Authenticated { method_id, error } => {
                if let Some(err) = error {
                    self.show_toast(&format!("Ошибка входа ({method_id}): {err}"));
                } else {
                    {
                        let mut st = self.state.borrow_mut();
                        st.auth_required = false;
                        st.account.auth_method = Some(method_id.clone());
                    }
                    self.show_toast(&format!("Авторизация выполнена ({method_id})"));
                    self.refresh_quota();
                    self.prepare_draft_session_if_needed();
                    self.sync_stats_and_tray();
                }
            }
            BackendEvent::CustomizationCliResult { message, is_error } => {
                if is_error {
                    self.show_toast(&format!("⚠ {message}"));
                } else {
                    self.show_toast(&message);
                }
            }
            BackendEvent::ConnectionError(msg) => {
                {
                    let mut st = self.state.borrow_mut();
                    st.connected = false;
                    st.creating_session = false;
                    st.preparing_draft = false;
                    st.draft_session = None;
                    st.connection_summary = format!("Ошибка: {msg}");
                }
                self.composer.set_creating_session(false);
                self.composer.set_connected(false);
                self.banner.set_title(&format!("Ошибка подключения: {msg}"));
                self.banner.set_revealed(true);
                self.sidebar
                    .set_footer_status("Ошибка", Some(&msg), false);
            }
            BackendEvent::GitInfoDetected { cwd, info } => {
                let norm = normalize_dir_path(&cwd);
                let is_current_cwd = {
                    let mut st = self.state.borrow_mut();
                    if let Some(repo) = &info {
                        st.git_info_by_cwd.insert(norm.clone(), repo.clone());
                    } else {
                        st.git_info_by_cwd.remove(&norm);
                    }
                    st.cwd == norm
                };
                self.sidebar.set_project_git_branch(
                    &norm,
                    info.as_ref().map(|r| r.current_branch.as_str()),
                    info.as_ref().map(|r| r.dirty_count()).unwrap_or(0),
                );
                if is_current_cwd {
                    self.composer.set_git_info(info.as_ref());
                    self.preview_pane.set_git_info(info.as_ref());
                    if info.is_some() {
                        self.preview_toggle_btn.set_visible(true);
                    }
                    self.sync_composer_context_lists();
                }
            }
            BackendEvent::GitCheckoutFinished { branch, error } => {
                if let Some(err) = error {
                    self.show_toast(&format!("Не удалось переключить ветку: {err}"));
                } else {
                    self.show_toast(&format!("Ветка переключена на {branch}"));
                }
            }
            BackendEvent::GitWorktreeCreated {
                path,
                branch,
                error,
            } => {
                if let Some(err) = error {
                    self.show_toast(&format!("Не удалось создать worktree: {err}"));
                } else {
                    self.show_toast(&format!("Создан Git worktree ({branch})"));
                    self.add_or_select_workspace(path, true);
                }
            }
            BackendEvent::GitDiffLoaded {
                rel_path,
                full_path,
                diff_text,
                error,
            } => {
                if let Some(err) = error {
                    self.show_toast(&format!("Ошибка git diff: {err}"));
                } else if let Some(diff) = diff_text {
                    let item = PreviewItem {
                        id: format!("gitdiff:{rel_path}"),
                        title: folder_display_name(std::path::Path::new(&rel_path)),
                        subtitle: Some(format!("git diff · {rel_path}")),
                        icon_name: "document-edit-symbolic",
                        badge: Some("diff".to_string()),
                        kind: PreviewObjectKind::RawDiff {
                            path: full_path,
                            diff_text: diff,
                        },
                    };
                    self.open_preview_item(item);
                } else if full_path.is_file() {
                    let ext = full_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase());
                    let item = PreviewItem {
                        id: format!("file:{}", full_path.display()),
                        title: folder_display_name(&full_path),
                        subtitle: Some(compact_path(&full_path)),
                        icon_name: "text-x-generic-symbolic",
                        badge: ext,
                        kind: PreviewObjectKind::File { path: full_path },
                    };
                    self.open_preview_item(item);
                } else {
                    self.show_toast(&format!("Изменения для {rel_path} недоступны"));
                }
            }
            BackendEvent::GitFileActionFinished { message, is_error } => {
                if is_error {
                    self.show_toast(&format!("⚠ {message}"));
                } else {
                    self.show_toast(&message);
                }
            }
            BackendEvent::PaneTerminalFinished {
                cwd,
                command,
                output,
                failed,
            } => {
                let is_curr = self.state.borrow().cwd == normalize_dir_path(&cwd);
                if is_curr {
                    self.preview_pane
                        .append_terminal_output(&command, &output, failed);
                }
            }
            BackendEvent::WorkspaceFilesScanned { cwd, files } => {
                let norm = normalize_dir_path(&cwd);
                let is_curr = {
                    let mut st = self.state.borrow_mut();
                    st.workspace_files.insert(norm.clone(), files);
                    st.cwd == norm
                };
                if is_curr {
                    self.sync_composer_context_lists();
                }
            }
            BackendEvent::ShellCommandFinished {
                session_id,
                command,
                output,
                failed,
                ..
            } => {
                let view = {
                    let st = self.state.borrow();
                    session_id
                        .as_deref()
                        .and_then(|sid| st.chat_views.get(sid).cloned())
                        .or_else(|| {
                            st.active_session_id
                                .as_deref()
                                .and_then(|sid| st.chat_views.get(sid).cloned())
                        })
                };
                if let Some(chat_view) = view {
                    let comp = self.composer.clone();
                    let w = self.clone();
                    chat_view.append_local_shell_output(&command, &output, failed, move |att| {
                        comp.add_attachment(att);
                        w.show_toast("Вывод команды прикреплён к контексту");
                    });
                } else {
                    let item = PreviewItem {
                        id: format!("shell:{}:{}", command, output.len()),
                        title: format!("$ {}", crate::state::truncate_chars(&command, 42)),
                        subtitle: Some(format!("{} строк вывода", output.lines().count())),
                        icon_name: "utilities-terminal-symbolic",
                        badge: Some(if failed { "err".into() } else { "ok".into() }),
                        kind: PreviewObjectKind::CommandOutput {
                            command,
                            output,
                            failed,
                        },
                    };
                    self.open_preview_item(item);
                }
            }
            BackendEvent::DraftSessionReady {
                session_id,
                cwd,
                modes,
                config_options,
                account_hint,
            } => {
                let (stale_to_close, should_sync_controls) = {
                    let mut st = self.state.borrow_mut();
                    st.preparing_draft = false;
                    st.account.merge_from(&account_hint);
                    if st.cwd != cwd {
                        (Some(session_id), false)
                    } else {
                        let old_draft = st.draft_session.take().map(|d| d.session_id);
                        if modes.is_some() {
                            st.default_modes = modes.clone();
                        }
                        if !config_options.is_empty() {
                            st.default_config_options = config_options.clone();
                        }
                        st.draft_session = Some(DraftSession {
                            session_id,
                            cwd,
                            modes,
                            config_options,
                        });
                        (old_draft, st.active_session_id.is_none())
                    }
                };
                if let Some(stale) = stale_to_close {
                    self.backend.close_session(stale);
                }
                if should_sync_controls {
                    self.sync_active_composer_controls();
                }
                self.sync_stats_and_tray();
            }
            BackendEvent::QuotaLoading => {
                self.state.borrow_mut().quota_loading = true;
                self.sync_stats_and_tray();
            }
            BackendEvent::QuotaUpdated(snapshot) => {
                {
                    let mut st = self.state.borrow_mut();
                    st.quota_loading = false;
                    st.quota_error = None;
                    st.account.merge_from(&snapshot.account);
                    st.quota = Some(snapshot);
                    st.last_quota_fetch = Some(Instant::now());
                }
                self.sync_stats_and_tray();
            }
            BackendEvent::QuotaError(err) => {
                {
                    let mut st = self.state.borrow_mut();
                    st.quota_loading = false;
                    st.quota_error = Some(err);
                }
                self.sync_stats_and_tray();
            }
            BackendEvent::SessionsListed { sessions } => {
                let mut any_pinned = false;
                let mut added_items = Vec::new();
                {
                    let mut st = self.state.borrow_mut();
                    let draft_id = st.draft_session.as_ref().map(|d| d.session_id.clone());
                    for summary in sessions {
                        if draft_id.as_deref() == Some(summary.session_id.as_str()) {
                            continue;
                        }
                        if st.workspaces.is_session_hidden(&summary.session_id) {
                            continue;
                        }
                        if st.sessions.contains_key(&summary.session_id) {
                            continue;
                        }
                        let cwd = summary
                            .cwd
                            .as_deref()
                            .map(PathBuf::from)
                            .unwrap_or_else(|| st.cwd.clone());
                        let mut item = SessionSummaryItem::from_history(
                            summary.session_id.clone(),
                            cwd,
                            summary.title,
                            summary.updated_at,
                        );
                        item.pinned = st.workspaces.is_session_pinned(&item.session_id);
                        if item.pinned {
                            any_pinned = true;
                        }
                        if let Some(custom) = st.workspaces.custom_title(&item.session_id) {
                            item.title = custom.to_string();
                            item.has_custom_title = true;
                        }
                        st.session_order.push(summary.session_id.clone());
                        st.sessions.insert(summary.session_id, item.clone());
                        added_items.push(item);
                    }
                }
                if any_pinned {
                    self.rebucket_sidebar_sessions();
                } else {
                    for item in &added_items {
                        self.sidebar.add_session(item, false);
                    }
                }
            }
            BackendEvent::SessionLoaded {
                session_id,
                modes,
                config_options,
                account_hint,
            } => {
                let (is_active, view) = {
                    let mut st = self.state.borrow_mut();
                    st.account.merge_from(&account_hint);
                    if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.is_loaded = true;
                        item.is_loading = false;
                        if modes.is_some() {
                            item.modes = modes.clone();
                        }
                        if !config_options.is_empty() {
                            item.config_options = config_options.clone();
                        }
                    }
                    (
                        st.active_session_id.as_deref() == Some(session_id.as_str()),
                        st.chat_views.get(&session_id).cloned(),
                    )
                };
                if let Some(chat_view) = view {
                    chat_view.set_replaying(false);
                }
                if is_active {
                    self.sync_active_composer_controls();
                    self.sync_active_usage_pill();
                }
                self.sync_stats_and_tray();
            }
            BackendEvent::SessionLoadError {
                session_id,
                message,
            } => {
                let view = {
                    let mut st = self.state.borrow_mut();
                    if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.is_loading = false;
                    }
                    st.chat_views.get(&session_id).cloned()
                };
                if let Some(chat_view) = view {
                    chat_view.set_replaying(false);
                    chat_view.append_error(&message);
                }
                self.show_toast(&message);
            }
            BackendEvent::SessionCreated {
                session_id,
                cwd,
                modes,
                config_options,
                account_hint,
                initial_prompt,
                initial_attachments,
            } => {
                let mut item = SessionSummaryItem::new(
                    session_id.clone(),
                    cwd,
                    modes.clone(),
                    config_options.clone(),
                );
                if let Some(prompt) = &initial_prompt {
                    item.maybe_set_title_from_prompt(prompt);
                }

                let chat_view = self.create_chat_view(session_id.clone(), item.cwd.clone());
                if initial_prompt.is_some() || !initial_attachments.is_empty() {
                    chat_view.append_user_message_with_attachments(
                        initial_prompt.as_deref().unwrap_or(""),
                        &initial_attachments,
                    );
                }

                self.stack.add_named(chat_view.widget(), Some(&session_id));
                self.sidebar.add_session(&item, true);

                {
                    let mut st = self.state.borrow_mut();
                    st.creating_session = false;
                    st.account.merge_from(&account_hint);
                    if modes.is_some() {
                        st.default_modes = modes;
                    }
                    if !config_options.is_empty() {
                        st.default_config_options = config_options;
                    }
                    st.session_order.insert(0, session_id.clone());
                    st.sessions.insert(session_id.clone(), item);
                    st.chat_views.insert(session_id.clone(), chat_view);
                }
                self.composer.set_creating_session(false);
                self.switch_to_session(&session_id);
                self.sync_stats_and_tray();
            }
            BackendEvent::ConfigOptionsUpdated {
                session_id,
                config_options,
            } => {
                let should_sync = {
                    let mut st = self.state.borrow_mut();
                    if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.config_options = config_options.clone();
                    }
                    if let Some(draft) = st.draft_session.as_mut() {
                        if draft.session_id == session_id {
                            draft.config_options = config_options.clone();
                        }
                    }
                    st.default_config_options = config_options;
                    st.active_session_id.as_deref() == Some(session_id.as_str())
                        || (st.active_session_id.is_none()
                            && st
                                .draft_session
                                .as_ref()
                                .is_some_and(|d| d.session_id == session_id))
                };
                if should_sync {
                    self.sync_active_composer_controls();
                }
            }
            BackendEvent::SessionError(msg) => {
                self.state.borrow_mut().creating_session = false;
                self.composer.set_creating_session(false);
                self.show_toast(&msg);
            }
            BackendEvent::PromptStarted { session_id } => {
                self.set_session_status(&session_id, SessionStatus::Thinking, false);
                self.sync_active_composer_streaming();
            }
            BackendEvent::SessionUpdate(notif) => {
                let sid = notif.session_id.clone();
                let is_replaying = self
                    .state
                    .borrow()
                    .sessions
                    .get(&sid)
                    .is_some_and(|s| s.is_loading);

                match &notif.update {
                    SessionUpdate::SessionInfoUpdate {
                        title: Some(ai_title),
                        ..
                    } => {
                        let trimmed = ai_title.trim();
                        if !trimmed.is_empty() {
                            let (updated_item, is_active) = {
                                let mut st = self.state.borrow_mut();
                                let is_active =
                                    st.active_session_id.as_deref() == Some(sid.as_str());
                                let item = st.sessions.get_mut(&sid).map(|it| {
                                    it.title = trimmed.to_string();
                                    it.has_custom_title = true;
                                    it.clone()
                                });
                                (item, is_active)
                            };
                            if let Some(item) = updated_item {
                                self.sidebar.update_session(&item);
                                if is_active {
                                    self.header_title_label.set_label(&item.title);
                                }
                            }
                        }
                    }
                    SessionUpdate::UsageUpdate { used, size, .. } => {
                        let is_active = {
                            let mut st = self.state.borrow_mut();
                            if let Some(item) = st.sessions.get_mut(&sid) {
                                item.usage.record_context(*used, *size);
                            }
                            st.active_session_id.as_deref() == Some(sid.as_str())
                        };
                        if is_active {
                            self.sync_active_usage_pill();
                        }
                        self.sync_stats_and_tray();
                    }
                    SessionUpdate::CurrentModeUpdate { current_mode_id } => {
                        let is_active = {
                            let mut st = self.state.borrow_mut();
                            if let Some(item) = st.sessions.get_mut(&sid) {
                                if let Some(m) = item.modes.as_mut() {
                                    m.current_mode_id = current_mode_id.clone();
                                }
                            }
                            st.active_session_id.as_deref() == Some(sid.as_str())
                        };
                        if is_active {
                            self.sync_active_composer_controls();
                        }
                    }
                    SessionUpdate::ConfigOptionUpdate { config_options } => {
                        let is_active = {
                            let mut st = self.state.borrow_mut();
                            if let Some(item) = st.sessions.get_mut(&sid) {
                                item.config_options = config_options.clone();
                            }
                            st.active_session_id.as_deref() == Some(sid.as_str())
                        };
                        if is_active {
                            self.sync_active_composer_controls();
                        }
                    }
                    SessionUpdate::AvailableCommandsUpdate { available_commands } => {
                        self.state.borrow_mut().available_commands = available_commands.clone();
                        self.sync_composer_context_lists();
                    }
                    _ => {}
                }

                if !is_replaying {
                    let next_status = match &notif.update {
                        SessionUpdate::AgentThoughtChunk { .. } => Some(SessionStatus::Thinking),
                        SessionUpdate::AgentMessageChunk { .. }
                        | SessionUpdate::ToolCall(_)
                        | SessionUpdate::ToolCallUpdate(_) => Some(SessionStatus::Streaming),
                        _ => None,
                    };
                    if let Some(status) = next_status {
                        self.set_session_status(&sid, status, false);
                    }
                }

                let view = self.state.borrow().chat_views.get(&sid).cloned();
                if let Some(chat_view) = view {
                    chat_view.handle_session_update(notif.update);
                }
            }
            BackendEvent::PermissionRequested(req) => {
                let sid = req.params.session_id.clone();
                self.set_session_status(&sid, SessionStatus::AwaitingPermission, false);

                let view = self.state.borrow().chat_views.get(&sid).cloned();
                if let Some(chat_view) = view {
                    let w = self.clone();
                    let sid_done = sid.clone();
                    chat_view.append_permission_request(req, move || {
                        w.set_session_status(&sid_done, SessionStatus::Streaming, false);
                    });
                } else {
                    let _ = req.cancel();
                }

                if self.state.borrow().active_session_id.as_deref() != Some(&sid) {
                    self.show_toast("Сессия в фоне ждёт подтверждения действия");
                }
                let title = self
                    .state
                    .borrow()
                    .sessions
                    .get(&sid)
                    .map(|s| s.title.clone())
                    .unwrap_or_else(|| "Agy Desktop".to_string());
                self.maybe_send_desktop_notification(
                    "agy-permission",
                    "Требуется подтверждение",
                    &format!("Чат «{title}» ждёт разрешения на выполнение действия."),
                );
            }
            BackendEvent::PromptFinished {
                session_id,
                stop_reason,
                usage,
            } => {
                let (is_active, cwd, should_refresh_quota) = {
                    let mut st = self.state.borrow_mut();
                    let cwd = st.sessions.get(&session_id).map(|s| s.cwd.clone());
                    if let Some(item) = st.sessions.get_mut(&session_id) {
                        item.touch_updated_now();
                        if let Some(u) = &usage {
                            item.usage.record_turn_usage(u.clone());
                        }
                    }
                    if let Some(u) = &usage {
                        st.run_stats.record(u);
                        st.lifetime_stats.record(u);
                        let _ = st.lifetime_stats.save();
                    }
                    let should_refresh = st
                        .last_quota_fetch
                        .map(|t| t.elapsed() >= Duration::from_secs(QUOTA_POST_TURN_DEBOUNCE_SECS))
                        .unwrap_or(true);
                    (
                        st.active_session_id.as_deref() == Some(&session_id),
                        cwd,
                        should_refresh,
                    )
                };
                self.set_session_status(&session_id, SessionStatus::Idle, !is_active);

                let view = self.state.borrow().chat_views.get(&session_id).cloned();
                if let Some(chat_view) = view {
                    chat_view.finish_turn(&stop_reason, usage.as_ref());
                }
                self.sync_active_composer_streaming();
                if is_active {
                    self.sync_active_usage_pill();
                }
                self.sync_stats_and_tray();
                if should_refresh_quota {
                    self.refresh_quota();
                }
                if let Some(dir) = cwd {
                    self.backend.detect_git_info(dir);
                }
                if !matches!(stop_reason, agy_acp::StopReason::Cancelled) {
                    let title = self
                        .state
                        .borrow()
                        .sessions
                        .get(&session_id)
                        .map(|s| s.title.clone())
                        .unwrap_or_else(|| "Чат".to_string());
                    self.maybe_send_desktop_notification(
                        "agy-done",
                        "Ответ готов",
                        &format!("Агент завершил работу в чате «{title}»."),
                    );
                }
            }
            BackendEvent::PromptError {
                session_id,
                message,
                auth_required,
            } => {
                self.set_session_status(&session_id, SessionStatus::Error, false);
                let (view, auth_methods) = {
                    let mut st = self.state.borrow_mut();
                    if auth_required {
                        st.auth_required = true;
                    }
                    (
                        st.chat_views.get(&session_id).cloned(),
                        if auth_required {
                            st.auth_methods.clone()
                        } else {
                            Vec::new()
                        },
                    )
                };
                if auth_required {
                    self.sync_stats_and_tray();
                }
                let display = if auth_required {
                    format!(
                        "Требуется авторизация ACP (`agy acp --login`): {message}"
                    )
                } else {
                    format!("Ошибка ответа агента: {message}")
                };
                if let Some(chat_view) = view {
                    if auth_required && !auth_methods.is_empty() {
                        let w_auth = self.clone();
                        chat_view.append_auth_error(&display, &auth_methods, move |method_id| {
                            w_auth.show_toast("Запуск авторизации ACP…");
                            w_auth.backend.authenticate(method_id);
                        });
                    } else {
                        chat_view.append_error(&display);
                    }
                }
                self.sync_active_composer_streaming();
            }
            BackendEvent::Disconnected {
                reason,
                stderr_tail,
            } => {
                let (reset_items, views) = {
                    let mut st = self.state.borrow_mut();
                    st.connected = false;
                    st.creating_session = false;
                    st.preparing_draft = false;
                    st.draft_session = None;
                    st.connection_summary = format!("Отключено: {reason}");
                    let mut updated = Vec::new();
                    for item in st.sessions.values_mut() {
                        if item.status.is_busy() {
                            item.status = SessionStatus::Idle;
                            updated.push(item.clone());
                        }
                    }
                    let views: Vec<ChatView> = st.chat_views.values().cloned().collect();
                    (updated, views)
                };
                for item in &reset_items {
                    self.sidebar.update_session(item);
                }
                for view in views {
                    view.mark_disconnected();
                }
                self.composer.set_creating_session(false);
                self.composer.set_connected(false);
                self.composer.set_streaming(false);
                self.banner.set_title(&reason);
                self.banner.set_revealed(true);
                let tip = if stderr_tail.is_empty() {
                    reason.clone()
                } else {
                    format!("{reason}\n\n{stderr_tail}")
                };
                self.sidebar
                    .set_footer_status("Откл.", Some(&tip), false);
            }
        }
    }

    fn submit_user_prompt(&self, submission: ComposerSubmission) {
        let ComposerSubmission {
            text,
            attachments,
            is_shell_command,
        } = submission;

        let (connected, creating, active_sid, cwd, pending_cfg, pending_mode) = {
            let st = self.state.borrow();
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
                self.show_toast(&format!("Выполняется: $ {}", crate::state::truncate_chars(&text, 36)));
                self.backend.run_shell_command(active_sid, cwd, text);
            }
            return;
        }

        // 2. Client-side slash commands (`/stats`, `/config`, `/mcp`, `/skills`, `/git`, `/new`, `/fork`)
        if attachments.is_empty() && self.try_handle_local_slash_command(&text, active_sid.as_deref(), &cwd) {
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

                    let chat_view = self.create_chat_view(draft.session_id.clone(), item.cwd.clone());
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

    fn sync_composer_context_lists(&self) {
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
            ("git", "Открыть вкладку изменений Git"),
            ("term", "Открыть встроенный терминал проекта"),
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

    fn on_config_option_selected(&self, config_id: String, value: Value) {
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

    fn on_mode_selected(&self, mode_id: String) {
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

    fn on_git_branch_selected(&self, branch: String) {
        let cwd = self.state.borrow().cwd.clone();
        self.backend.checkout_git_branch(cwd, branch);
    }

    fn on_git_create_branch(&self, branch: String) {
        let cwd = self.state.borrow().cwd.clone();
        self.backend.create_git_branch(cwd, branch);
    }

    fn on_git_create_worktree(&self, branch: String) {
        let cwd = self.state.borrow().cwd.clone();
        self.backend.create_git_worktree(cwd, branch);
    }

    fn prepare_draft_session_if_needed(&self) {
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

    fn cancel_active_session(&self) {
        let sid = self.state.borrow().active_session_id.clone();
        if let Some(sid) = sid {
            self.backend.cancel_session(sid);
        }
    }

    fn toggle_pin_session(&self, sid: &str) {
        let pinned = {
            let mut st = self.state.borrow_mut();
            let pinned = st.workspaces.toggle_pin_session(sid);
            if let Some(item) = st.sessions.get_mut(sid) {
                item.pinned = pinned;
            }
            pinned
        };
        self.rebucket_sidebar_sessions();
        self.show_toast(if pinned {
            "Чат закреплён"
        } else {
            "Чат откреплён"
        });
    }

    fn present_rename_session_dialog(&self, sid: &str) {
        let current_title = self
            .state
            .borrow()
            .sessions
            .get(sid)
            .map(|s| s.title.clone())
            .unwrap_or_default();

        let dialog = adw::AlertDialog::builder()
            .heading("Переименовать чат")
            .body("Введите новое название для отображения в списке сессий")
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("save", "Сохранить");
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");

        let entry = gtk::Entry::builder()
            .text(&current_title)
            .activates_default(true)
            .margin_top(6)
            .build();
        dialog.set_extra_child(Some(&entry));

        let w = self.clone();
        let sid_owned = sid.to_string();
        dialog.connect_response(None, move |_, resp| {
            if resp == "save" {
                let new_title = entry.text().trim().to_string();
                if !new_title.is_empty() {
                    let (updated, is_active) = {
                        let mut st = w.state.borrow_mut();
                        st.workspaces.set_custom_title(&sid_owned, new_title.clone());
                        let is_active = st.active_session_id.as_deref() == Some(sid_owned.as_str());
                        let updated = st.sessions.get_mut(&sid_owned).map(|it| {
                            it.title = new_title.clone();
                            it.has_custom_title = true;
                            it.clone()
                        });
                        (updated, is_active)
                    };
                    if let Some(item) = updated {
                        w.sidebar.update_session(&item);
                        if is_active {
                            w.header_title_label.set_label(&item.title);
                        }
                    }
                }
            }
        });
        dialog.present(Some(&self.window));
    }

    fn fork_session_by_id(&self, sid: &str) {
        let (can_fork, cwd) = {
            let st = self.state.borrow();
            let cwd = st
                .sessions
                .get(sid)
                .map(|s| s.cwd.clone())
                .unwrap_or_else(|| st.cwd.clone());
            (st.capabilities.supports_fork(), cwd)
        };
        if can_fork {
            self.show_toast("Создание ветки чата (fork)…");
            self.backend.fork_session(sid.to_string(), cwd);
        } else {
            self.show_toast("Активный ACP-агент не поддерживает session/fork");
        }
    }

    fn open_command_palette(&self) {
        let mut items = vec![
            PaletteItem {
                title: "Новый чат".into(),
                subtitle: "Перейти на стартовый экран".into(),
                icon_name: "list-add-symbolic",
                shortcut: Some("Ctrl+N"),
                action: PaletteAction::NewChat,
            },
            PaletteItem {
                title: "Ответвить текущий чат (Fork)".into(),
                subtitle: "Создать дочернюю ветку диалога по ACP".into(),
                icon_name: "edit-copy-symbolic",
                shortcut: None,
                action: PaletteAction::ForkActive,
            },
            PaletteItem {
                title: "Переключить боковую панель".into(),
                subtitle: "Показать или скрыть список проектов и чатов".into(),
                icon_name: "sidebar-show-symbolic",
                shortcut: Some("Ctrl+B"),
                action: PaletteAction::ToggleSidebar,
            },
            PaletteItem {
                title: "Панель предпросмотра и инспектор".into(),
                subtitle: "Показать или скрыть правую панель".into(),
                icon_name: "sidebar-show-right-symbolic",
                shortcut: Some("Ctrl+Shift+I"),
                action: PaletteAction::TogglePreview,
            },
            PaletteItem {
                title: "Открыть изменения Git".into(),
                subtitle: "Показать статус репозитория и diff файлов".into(),
                icon_name: "document-edit-symbolic",
                shortcut: None,
                action: PaletteAction::OpenGit,
            },
            PaletteItem {
                title: "Открыть план задач и субагентов".into(),
                subtitle: "Вкладка «Агент» в правой панели".into(),
                icon_name: "system-users-symbolic",
                shortcut: None,
                action: PaletteAction::OpenAgentTab,
            },
            PaletteItem {
                title: "Открыть терминал проекта".into(),
                subtitle: "Вкладка «Терминал» в правой панели".into(),
                icon_name: "utilities-terminal-symbolic",
                shortcut: None,
                action: PaletteAction::OpenTerminalTab,
            },
            PaletteItem {
                title: "Поиск по чатам".into(),
                subtitle: "Фильтрация сессий в сайдбаре".into(),
                icon_name: "system-search-symbolic",
                shortcut: Some("Ctrl+Shift+F"),
                action: PaletteAction::FocusSidebarSearch,
            },
            PaletteItem {
                title: "Лимиты аккаунта и статистика".into(),
                subtitle: "Квоты моделей, кэш и расход токенов".into(),
                icon_name: "power-profile-performance-symbolic",
                shortcut: Some("Ctrl+Shift+U"),
                action: PaletteAction::OpenStats,
            },
            PaletteItem {
                title: "Настройки".into(),
                subtitle: "Профиль ACP, прокси, песочница, тема и MCP".into(),
                icon_name: "emblem-system-symbolic",
                shortcut: Some("Ctrl+,"),
                action: PaletteAction::OpenPreferences,
            },
            PaletteItem {
                title: "Переподключить ACP".into(),
                subtitle: "Перезапустить процесс агента".into(),
                icon_name: "view-refresh-symbolic",
                shortcut: None,
                action: PaletteAction::ReconnectAcp,
            },
        ];

        {
            let st = self.state.borrow();
            for ws in &st.workspaces.workspaces {
                items.push(PaletteItem {
                    title: format!("Проект: {}", folder_display_name(&ws.path)),
                    subtitle: compact_path(&ws.path),
                    icon_name: "folder-symbolic",
                    shortcut: None,
                    action: PaletteAction::SelectProject(ws.path.clone()),
                });
            }
            for sid in &st.session_order {
                if let Some(s) = st.sessions.get(sid) {
                    items.push(PaletteItem {
                        title: s.title.clone(),
                        subtitle: format!("Чат · {}", compact_path(&s.cwd)),
                        icon_name: "chat-message-new-symbolic",
                        shortcut: None,
                        action: PaletteAction::SwitchSession(s.session_id.clone()),
                    });
                }
            }
        }

        let w = self.clone();
        present_command_palette(&self.window, items, move |action| match action {
            PaletteAction::NewChat => w.show_new_chat_screen(),
            PaletteAction::ForkActive => {
                if let Some(sid) = w.state.borrow().active_session_id.clone() {
                    w.fork_session_by_id(&sid);
                } else {
                    w.show_toast("Нет активного чата для /fork");
                }
            }
            PaletteAction::ToggleSidebar => {
                w.split_view.set_show_sidebar(!w.split_view.shows_sidebar());
            }
            PaletteAction::TogglePreview => {
                w.right_split.set_show_sidebar(!w.right_split.shows_sidebar());
            }
            PaletteAction::OpenGit => {
                w.preview_pane.show_git_tab();
                w.preview_toggle_btn.set_visible(true);
                w.right_split.set_show_sidebar(true);
                let cwd = w.state.borrow().cwd.clone();
                w.backend.detect_git_info(cwd);
            }
            PaletteAction::OpenAgentTab => {
                w.preview_pane.show_agent_tab();
                w.preview_toggle_btn.set_visible(true);
                w.right_split.set_show_sidebar(true);
            }
            PaletteAction::OpenTerminalTab => {
                w.preview_pane.show_terminal_tab();
                w.preview_toggle_btn.set_visible(true);
                w.right_split.set_show_sidebar(true);
            }
            PaletteAction::OpenPreferences => w.open_preferences(),
            PaletteAction::OpenStats => w.open_stats_window(),
            PaletteAction::ReconnectAcp => w.reconnect_backend(),
            PaletteAction::FocusSidebarSearch => {
                w.split_view.set_show_sidebar(true);
                w.sidebar.focus_search();
            }
            PaletteAction::SwitchSession(sid) => w.switch_to_session(&sid),
            PaletteAction::SelectProject(path) => w.add_or_select_workspace(path, true),
        });
    }

    fn confirm_revert_git_file(&self, rel_path: String, untracked: bool) {
        let heading = if untracked {
            "Удалить неотслеживаемый файл?"
        } else {
            "Отменить изменения в файле?"
        };
        let body = if untracked {
            format!("Файл «{rel_path}» будет безвозвратно удалён с диска.")
        } else {
            format!("Все незафиксированные изменения в «{rel_path}» будут потеряны.")
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("revert", if untracked { "Удалить" } else { "Отменить" });
        dialog.set_response_appearance("revert", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let w = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp == "revert" {
                let cwd = w.state.borrow().cwd.clone();
                w.backend
                    .revert_git_file(cwd, rel_path.clone(), untracked);
            }
        });
        dialog.present(Some(&self.window));
    }

    fn close_session_by_id(&self, sid: &str) {
        let (was_busy, was_active, was_loaded, view) = {
            let mut st = self.state.borrow_mut();
            st.session_order.retain(|id| id != sid);
            let removed = st.sessions.remove(sid);
            st.workspaces.hide_session(sid);
            let was_busy = removed.as_ref().is_some_and(|item| item.status.is_busy());
            let was_loaded = removed.as_ref().is_some_and(|item| item.is_loaded);
            let view = st.chat_views.remove(sid);
            let was_active = st.active_session_id.as_deref() == Some(sid);
            if was_active {
                st.active_session_id = None;
            }
            (was_busy, was_active, was_loaded, view)
        };

        if was_busy {
            self.backend.cancel_session(sid.to_string());
        }
        if was_loaded {
            self.backend.close_session(sid.to_string());
        }
        self.sidebar.remove_session(sid);
        if let Some(chat_view) = view {
            self.stack.remove(chat_view.widget());
        }
        if was_active {
            self.show_new_chat_screen();
        }
        self.sync_stats_and_tray();
    }

    fn show_new_chat_screen(&self) {
        let git_info = {
            let mut st = self.state.borrow_mut();
            st.active_session_id = None;
            st.git_info_by_cwd.get(&st.cwd).cloned()
        };
        self.sidebar.select_session(None);
        self.set_start_layout(true);
        self.header_title_label.set_label("");
        self.usage_pill_btn.set_visible(false);
        self.sync_active_preview_pane();
        self.sync_active_agent_widgets();
        self.composer.set_streaming(false);
        self.composer.set_git_info(git_info.as_ref());
        self.preview_pane.set_git_info(git_info.as_ref());
        self.sync_active_composer_controls();
        self.prepare_draft_session_if_needed();
        self.composer.focus_input();
        if self.split_view.is_collapsed() {
            self.split_view.set_show_sidebar(false);
        }
    }

    fn switch_to_session(&self, session_id: &str) {
        let (item_opt, need_load, needs_view) = {
            let mut st = self.state.borrow_mut();
            st.active_session_id = Some(session_id.to_string());
            let mut need_load = false;
            let item = if let Some(item) = st.sessions.get_mut(session_id) {
                item.unread_done = false;
                if !item.is_loaded && !item.is_loading {
                    item.is_loading = true;
                    need_load = true;
                }
                Some(item.clone())
            } else {
                None
            };
            let needs_view = !st.chat_views.contains_key(session_id);
            (item, need_load, needs_view)
        };

        let Some(item) = item_opt else {
            return;
        };

        if needs_view {
            let chat_view = self.create_chat_view(item.session_id.clone(), item.cwd.clone());
            if need_load {
                chat_view.set_replaying(true);
            }
            self.stack
                .add_named(chat_view.widget(), Some(&item.session_id));
            self.state
                .borrow_mut()
                .chat_views
                .insert(item.session_id.clone(), chat_view);
        }

        if need_load {
            self.backend
                .load_session(item.session_id.clone(), item.cwd.clone());
        }

        // Sync active workspace indicator if this session belongs to a saved project
        let git_info = {
            let mut st = self.state.borrow_mut();
            if st.workspaces.contains(&item.cwd) && st.cwd != item.cwd {
                st.cwd = item.cwd.clone();
                st.workspaces.active_workspace = Some(item.cwd.clone());
                let _ = st.workspaces.save();
                self.backend.detect_git_info(item.cwd.clone());
                self.backend.scan_workspace_files(item.cwd.clone());
                self.composer.set_cwd(item.cwd.clone());
                self.preview_pane.set_terminal_cwd(&item.cwd);
            }
            st.git_info_by_cwd.get(&st.cwd).cloned()
        };
        self.sync_projects_ui();
        self.sync_composer_context_lists();

        self.sidebar.select_session(Some(&item.session_id));
        self.sidebar.update_session(&item);
        self.set_start_layout(false);
        self.stack.set_visible_child_name(&item.session_id);
        self.header_title_label.set_label(&item.title);
        self.composer.set_streaming(item.status.is_busy());
        self.composer.set_git_info(git_info.as_ref());
        self.preview_pane.set_git_info(git_info.as_ref());
        self.sync_active_composer_controls();
        self.sync_active_usage_pill();
        self.sync_active_preview_pane();
        self.sync_active_agent_widgets();
        self.sync_stats_and_tray();
        let composer_for_focus = self.composer.clone();
        glib::idle_add_local_once(move || composer_for_focus.focus_input());
        if self.split_view.is_collapsed() {
            self.split_view.set_show_sidebar(false);
        }
    }

    fn set_start_layout(&self, on_start: bool) {
        self.top_spacer.set_visible(on_start);
        self.bottom_spacer.set_visible(on_start);
        self.start_project_clamp.set_visible(on_start);
        self.stack.set_visible(!on_start);
        self.composer.set_on_start_screen(on_start);
    }

    fn set_session_status(&self, session_id: &str, status: SessionStatus, mark_unread: bool) {
        let updated = {
            let mut st = self.state.borrow_mut();
            if let Some(item) = st.sessions.get_mut(session_id) {
                item.status = status;
                if mark_unread {
                    item.unread_done = true;
                }
                Some(item.clone())
            } else {
                None
            }
        };
        if let Some(item) = updated {
            self.sidebar.update_session(&item);
        }
    }

    fn sync_active_composer_streaming(&self) {
        let busy = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
                .is_some_and(|item| item.status.is_busy())
        };
        self.composer.set_streaming(busy);
    }

    fn sync_active_composer_controls(&self) {
        let (modes, config_options) = {
            let st = self.state.borrow();
            if let Some(item) = st
                .active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
            {
                (item.modes.clone(), item.config_options.clone())
            } else {
                (st.default_modes.clone(), st.default_config_options.clone())
            }
        };
        self.composer
            .set_session_controls(modes.as_ref(), &config_options);
    }

    fn sync_active_usage_pill(&self) {
        let display = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
                .and_then(|item| item.usage.chip_display())
        };
        match display {
            Some((text, tip, good)) => {
                self.usage_pill_label.set_label(&text);
                self.usage_pill_btn
                    .set_tooltip_text(Some(&format!("{tip}\n\nНажмите, чтобы открыть статистику")));
                if good {
                    self.usage_pill_btn.add_css_class("usage-pill-good");
                } else {
                    self.usage_pill_btn.remove_css_class("usage-pill-good");
                }
                self.usage_pill_btn.set_visible(true);
            }
            None => {
                self.usage_pill_btn.set_visible(false);
            }
        }
    }

    fn sync_projects_ui(&self) {
        let (entries, active_cwd) = {
            let st = self.state.borrow();
            (st.workspaces.workspaces.clone(), st.cwd.clone())
        };
        self.sidebar.sync_projects(&entries, &active_cwd);
        self.start_project_label
            .set_label(&folder_display_name(&active_cwd));
        self.start_project_btn
            .set_tooltip_text(Some(&compact_path(&active_cwd)));
    }

    fn rebucket_sidebar_sessions(&self) {
        let (ordered, active_sid) = {
            let st = self.state.borrow();
            let ordered: Vec<SessionSummaryItem> = st
                .session_order
                .iter()
                .filter_map(|id| st.sessions.get(id).cloned())
                .collect();
            (ordered, st.active_session_id.clone())
        };
        self.sidebar
            .rebucket_sessions(&ordered, active_sid.as_deref());
    }

    fn rebuild_start_project_popover(&self) {
        while let Some(child) = self.start_project_list.first_child() {
            self.start_project_list.remove(&child);
        }

        let (entries, active_cwd) = {
            let st = self.state.borrow();
            (st.workspaces.workspaces.clone(), st.cwd.clone())
        };

        for entry in entries {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name("folder-symbolic");
            ic.add_css_class("dim-label");

            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            let name_lbl = gtk::Label::builder()
                .label(folder_display_name(&entry.path))
                .halign(gtk::Align::Start)
                .build();
            let path_lbl = gtk::Label::builder()
                .label(compact_path(&entry.path))
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(32)
                .css_classes(["dim-label", "caption"])
                .build();
            col.append(&name_lbl);
            col.append(&path_lbl);

            row.append(&ic);
            row.append(&col);

            if entry.path == active_cwd {
                let check = gtk::Image::from_icon_name("object-select-symbolic");
                row.append(&check);
            }

            let btn = gtk::Button::builder()
                .child(&row)
                .css_classes(["flat"])
                .build();

            let w = self.clone();
            let p = entry.path.clone();
            let pop = self.start_project_popover.clone();
            btn.connect_clicked(move |_| {
                pop.popdown();
                w.add_or_select_workspace(p.clone(), true);
            });
            self.start_project_list.append(&btn);
        }

        let sep = gtk::Separator::builder()
            .orientation(gtk::Orientation::Horizontal)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        self.start_project_list.append(&sep);

        let add_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        add_row.append(&gtk::Image::from_icon_name("folder-new-symbolic"));
        add_row.append(
            &gtk::Label::builder()
                .label("Добавить папку проекта…")
                .halign(gtk::Align::Start)
                .build(),
        );
        let add_btn = gtk::Button::builder()
            .child(&add_row)
            .css_classes(["flat"])
            .build();
        let w = self.clone();
        let pop = self.start_project_popover.clone();
        add_btn.connect_clicked(move |_| {
            pop.popdown();
            w.open_folder_dialog();
        });
        self.start_project_list.append(&add_btn);
    }

    fn sync_stats_and_tray(&self) {
        let (dashboard, cache_line, account_line) = {
            let st = self.state.borrow();
            let active_context = st
                .active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid))
                .map(|s| (s.usage.context_used, s.usage.context_size))
                .filter(|(_, size)| *size > 0);

            let sessions: Vec<SessionSummaryItem> = st
                .session_order
                .iter()
                .filter_map(|id| st.sessions.get(id).cloned())
                .filter(|s| s.is_loaded)
                .collect();

            let cache_line = if st.lifetime_stats.total_tokens > 0 {
                let hit = st
                    .lifetime_stats
                    .cache_hit_percent()
                    .map(|p| format!("Кэш: {p:.0}%"))
                    .unwrap_or_else(|| "Кэш: —".into());
                Some(format!(
                    "{hit}  ·  Токены: {}",
                    format_tokens(st.lifetime_stats.total_tokens)
                ))
            } else {
                None
            };

            let account_line = {
                let label = st.account.primary_label();
                match &st.account.tier_name {
                    Some(tier) if !label.contains(tier.as_str()) => Some(format!("{label} · {tier}")),
                    _ => Some(label),
                }
            };

            let data = StatsDashboardData {
                account: st.account.clone(),
                connected: st.connected,
                auth_required: st.auth_required,
                auth_methods: st.auth_methods.clone(),
                connection_summary: st.connection_summary.clone(),
                quota: st.quota.clone(),
                quota_loading: st.quota_loading,
                quota_error: st.quota_error.clone(),
                run_stats: st.run_stats.clone(),
                lifetime_stats: st.lifetime_stats.clone(),
                active_context,
                sessions,
            };
            (data, cache_line, account_line)
        };

        self.stats_window.update(dashboard.clone());

        if let Some(tray) = self.tray.borrow().as_ref() {
            tray.update(
                dashboard.quota.as_ref(),
                cache_line.as_deref(),
                account_line.as_deref(),
            );
        }
    }

    fn open_stats_window(&self) {
        self.sync_stats_and_tray();
        self.stats_window.present();
        let needs_fetch = self
            .state
            .borrow()
            .last_quota_fetch
            .map(|t| t.elapsed() >= Duration::from_secs(30))
            .unwrap_or(true);
        if needs_fetch && !self.state.borrow().quota_loading {
            self.refresh_quota();
        }
    }

    fn refresh_quota(&self) {
        let (proxy, use_mock) = {
            let st = self.state.borrow();
            (st.config.settings.proxy.clone(), st.config.use_mock)
        };
        self.backend.fetch_quota(proxy, use_mock);
    }

    fn reset_lifetime_stats(&self) {
        {
            let mut st = self.state.borrow_mut();
            st.lifetime_stats = LifetimeStats::default();
            st.run_stats = LifetimeStats::default();
            let _ = st.lifetime_stats.save();
        }
        self.sync_stats_and_tray();
        self.show_toast("Статистика токенов сброшена");
    }

    fn open_folder_dialog(&self) {
        let dialog = gtk::FileDialog::builder()
            .title("Добавить папку проекта")
            .modal(true)
            .build();

        let current_dir = self.state.borrow().cwd.clone();
        let initial_file = gio::File::for_path(&current_dir);
        dialog.set_initial_folder(Some(&initial_file));

        let w = self.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |res| {
            if let Ok(file) = res {
                if let Some(path) = file.path() {
                    w.add_or_select_workspace(path, true);
                }
            }
        });
    }

    fn add_or_select_workspace(&self, path: PathBuf, open_start_screen: bool) {
        let (norm_cwd, was_added, cwd_changed, old_draft, supports_list) = {
            let mut st = self.state.borrow_mut();
            let (norm, added) = st.workspaces.add_or_select(path);
            let changed = st.cwd != norm;
            st.cwd = norm.clone();
            st.config.initial_cwd = norm.clone();
            let old_draft = if changed {
                st.draft_session.take().map(|d| d.session_id)
            } else {
                None
            };
            (norm, added, changed, old_draft, st.capabilities.supports_list())
        };

        if let Some(stale) = old_draft {
            self.backend.close_session(stale);
        }

        self.sync_projects_ui();
        if was_added {
            self.rebucket_sidebar_sessions();
            if supports_list {
                self.backend.list_sessions(Some(norm_cwd.clone()));
            }
        }

        if open_start_screen {
            self.show_new_chat_screen();
        }

        if cwd_changed {
            let cached_git = self.state.borrow().git_info_by_cwd.get(&norm_cwd).cloned();
            self.composer.set_cwd(norm_cwd.clone());
            self.preview_pane.set_terminal_cwd(&norm_cwd);
            self.composer.set_git_info(cached_git.as_ref());
            self.preview_pane.set_git_info(cached_git.as_ref());
            self.backend.detect_git_info(norm_cwd.clone());
            self.backend.scan_workspace_files(norm_cwd.clone());
            self.sync_composer_context_lists();
            self.prepare_draft_session_if_needed();
        }

        if was_added {
            self.show_toast(&format!(
                "Проект добавлен: {}",
                folder_display_name(&norm_cwd)
            ));
        }
    }

    fn remove_workspace(&self, path: PathBuf) {
        let norm = normalize_dir_path(&path);
        let (new_active, old_draft) = {
            let mut st = self.state.borrow_mut();
            if st.workspaces.workspaces.len() <= 1 {
                return;
            }
            let next = st.workspaces.remove(&norm);
            let mut old_draft = None;
            if st.cwd == norm {
                if let Some(next_path) = &next {
                    st.cwd = next_path.clone();
                    st.config.initial_cwd = next_path.clone();
                    old_draft = st.draft_session.take().map(|d| d.session_id);
                }
            }
            (next, old_draft)
        };

        if let Some(stale) = old_draft {
            self.backend.close_session(stale);
        }

        self.sync_projects_ui();
        self.rebucket_sidebar_sessions();

        if let Some(next_cwd) = new_active {
            self.backend.detect_git_info(next_cwd);
            self.prepare_draft_session_if_needed();
        }
        self.show_toast(&format!(
            "Проект убран из списка: {}",
            folder_display_name(&norm)
        ));
    }

    fn open_preferences(&self) {
        self.open_preferences_page(PreferencesPageTarget::Agent);
    }

    fn open_preferences_page(&self, initial_page: PreferencesPageTarget) {
        let (settings, summary, hidden_count, cwd) = {
            let st = self.state.borrow();
            (
                st.config.settings.clone(),
                st.connection_summary.clone(),
                st.workspaces.hidden_sessions.len(),
                st.cwd.clone(),
            )
        };
        let cli_settings = AgyCliSettings::load();

        let w_apply = self.clone();
        let w_live = self.clone();
        let w_restore = self.clone();
        let w_open = self.clone();
        let w_prev = self.clone();
        let w_mcp = self.clone();
        let w_plug = self.clone();
        let w_toast = self.clone();
        present_preferences_dialog(
            &self.window,
            settings,
            cli_settings,
            Some(cwd),
            hidden_count,
            &summary,
            initial_page,
            PreferencesCallbacks {
                on_apply_connection: Box::new(move |new_settings, new_cli| {
                    w_apply.apply_connection_settings(new_settings, new_cli);
                }),
                on_live_settings_changed: Box::new(move |new_settings| {
                    w_live.apply_live_settings(new_settings);
                }),
                on_restore_hidden_sessions: Box::new(move || w_restore.restore_hidden_sessions()),
                on_open_file: Box::new(move |path| w_open.open_config_file(path)),
                on_preview_file: Box::new(move |path| {
                    let item = PreviewItem {
                        id: format!("file:{}", path.display()),
                        title: folder_display_name(&path),
                        subtitle: Some(compact_path(&path)),
                        icon_name: "text-x-generic-symbolic",
                        badge: path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|s| s.to_ascii_lowercase()),
                        kind: PreviewObjectKind::File { path },
                    };
                    w_prev.open_preview_item(item);
                }),
                on_toggle_mcp_cli: Box::new(move |name, enabled| {
                    w_mcp.backend.toggle_mcp_cli(name, enabled);
                }),
                on_toggle_plugin_cli: Box::new(move |name, enabled| {
                    w_plug.backend.toggle_plugin_cli(name, enabled);
                }),
                on_toast: Box::new(move |msg| w_toast.show_toast(&msg)),
            },
        );
    }

    fn apply_live_settings(&self, new_settings: AppSettings) {
        let (prev_tray, prev_poll, views) = {
            let mut st = self.state.borrow_mut();
            let prev_tray = st.config.settings.show_tray_indicator;
            let prev_poll = st.config.settings.quota_poll;
            let preserved_right_pane = st.config.settings.right_pane.clone();
            st.config.settings = new_settings.clone();
            st.config.settings.right_pane = preserved_right_pane;
            let _ = st.config.settings.save();
            let views: Vec<ChatView> = st.chat_views.values().cloned().collect();
            (prev_tray, prev_poll, views)
        };

        let max_px = new_settings.chat_width.max_pixels();
        self.start_project_clamp.set_maximum_size(max_px);
        self.todo_strip_clamp.set_maximum_size(max_px);
        self.composer.set_max_width(max_px);
        self.composer.set_send_key(new_settings.send_key);
        self.code_line_numbers.set(new_settings.code_line_numbers);

        for view in views {
            view.apply_ui_prefs(
                max_px,
                new_settings.smooth_streaming,
                new_settings.show_thinking,
            );
        }

        if new_settings.show_tray_indicator != prev_tray {
            if new_settings.show_tray_indicator {
                self.start_tray_indicator();
                self.sync_stats_and_tray();
            } else {
                self.stop_tray_indicator();
            }
        }
        if new_settings.quota_poll != prev_poll {
            self.reschedule_quota_timer(new_settings.quota_poll.interval_secs());
        }
    }

    fn apply_connection_settings(&self, new_settings: AppSettings, new_cli: AgyCliSettings) {
        if let Err(err) = new_cli.save() {
            self.show_toast(&format!("Не удалось сохранить settings.json: {err}"));
        }
        self.apply_live_settings(new_settings);
        self.state.borrow_mut().config.use_mock = false;
        self.reconnect_backend();
        self.refresh_quota();
        self.show_toast("Настройки сохранены — переподключение ACP…");
    }

    fn restore_hidden_sessions(&self) -> usize {
        let (restored, can_list) = {
            let mut st = self.state.borrow_mut();
            let restored = st.workspaces.clear_hidden_sessions();
            (restored, st.connected && st.capabilities.supports_list())
        };
        if can_list {
            self.backend.list_sessions(None);
        }
        if restored > 0 {
            self.show_toast(&format!("Восстановлено скрытых чатов: {restored}"));
        }
        restored
    }

    fn open_config_file(&self, path: PathBuf) {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, "{}\n");
        }
        let file = gio::File::for_path(&path);
        gtk::FileLauncher::new(Some(&file)).launch(
            Some(&self.window),
            gio::Cancellable::NONE,
            |_| {},
        );
    }

    fn reconnect_backend(&self) {
        let cfg = self.state.borrow().config.clone();
        self.backend.connect(cfg);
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

        if let Some(path) = local_path {
            if path.is_file() {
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
                return;
            }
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
        let on_preview: Rc<dyn Fn(PreviewItem)> = Rc::new(move |item| w_prev.open_preview_item(item));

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
