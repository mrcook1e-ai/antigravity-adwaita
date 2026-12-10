mod acp_events;
mod actions;
mod chrome;
mod composer_bridge;
mod events;
mod palette_bridge;
mod preview_bridge;
mod sessions;

use std::cell::{Cell, OnceCell, RefCell};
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
    ComposerDraft, GitRepoInfo, LaunchConfig, LifetimeStats, SessionSummaryItem, SubagentItem,
    TodoItem, WorkspaceStore, composer_draft_key,
};
use crate::tray::{TrayAction, TrayIndicator};
use crate::ui::chat_view::ChatView;
use crate::ui::composer::Composer;
use crate::ui::preferences::apply_color_scheme;
use crate::ui::preview_pane::PreviewPane;
use crate::ui::sidebar::Sidebar;
use crate::ui::stats_window::StatsWindow;

use self::chrome::{
    build_header_bar, build_start_project_widgets, build_todo_strip_widgets,
    configure_window_breakpoints,
};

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

        let (backend, event_rx) = BackendController::start();
        let state = build_initial_window_state(
            &config,
            workspaces,
            active_cwd.clone(),
            pending_restore_session_id,
        );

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

        let header = build_header_bar();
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
        let sidebar = Sidebar::new();
        let window_cell: Rc<OnceCell<MainWindow>> = Rc::new(OnceCell::new());
        let stats_window = build_stats_window(app, &window_cell);

        let start_proj = build_start_project_widgets(&active_cwd);
        let top_spacer = gtk::Box::builder().vexpand(true).build();
        // Slight extra bottom weight lifts the start-screen composer to the true optical center
        let bottom_spacer = gtk::Box::builder().vexpand(true).margin_bottom(72).build();
        let todo_strip = build_todo_strip_widgets();

        let main_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["main-canvas"])
            .build();
        main_col.append(&banner);
        main_col.append(&top_spacer);
        main_col.append(&start_proj.clamp);
        main_col.append(&stack);
        main_col.append(&todo_strip.clamp);
        main_col.append(composer.widget());
        main_col.append(&bottom_spacer);

        let content_toolbar = adw::ToolbarView::new();
        content_toolbar.add_css_class("main-canvas");
        content_toolbar.add_top_bar(&header.header);
        content_toolbar.set_content(Some(&main_col));

        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&content_toolbar));

        let code_line_numbers = Rc::new(Cell::new(config.settings.code_line_numbers));
        let preview_pane = PreviewPane::new(Rc::clone(&code_line_numbers));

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
            .bind_property("show-sidebar", &header.show_sidebar_btn, "visible")
            .invert_boolean()
            .sync_create()
            .build();

        let sv_for_show = split_view.clone();
        header.show_sidebar_btn.connect_clicked(move |_| {
            sv_for_show.set_show_sidebar(true);
        });

        let rsv_for_btn = right_split.clone();
        header.preview_toggle_btn.connect_clicked(move |_| {
            rsv_for_btn.set_show_sidebar(!rsv_for_btn.shows_sidebar());
        });

        configure_window_breakpoints(&window, &split_view, &right_split);
        window.set_content(Some(&split_view));

        let initial_width = config.settings.chat_width.max_pixels();
        let initial_send_key = config.settings.send_key;
        let initial_show_tray = config.settings.show_tray_indicator;
        let initial_poll_secs = config.settings.quota_poll.interval_secs();

        start_proj.clamp.set_maximum_size(initial_width);
        todo_strip.clamp.set_maximum_size(initial_width);
        composer.set_max_width(initial_width);
        composer.set_send_key(initial_send_key);

        let this = Self {
            app: app.clone(),
            window,
            split_view,
            right_split,
            toast_overlay,
            banner,
            back_to_parent_btn: header.back_to_parent_btn,
            back_to_parent_label: header.back_to_parent_label,
            header_title_label: header.header_title_label,
            usage_pill_btn: header.usage_pill_btn,
            usage_pill_label: header.usage_pill_label,
            preview_toggle_btn: header.preview_toggle_btn,
            top_spacer,
            bottom_spacer,
            start_project_clamp: start_proj.clamp,
            start_project_btn: start_proj.btn,
            start_project_label: start_proj.label,
            start_project_popover: start_proj.popover,
            start_project_list: start_proj.list,
            todo_strip_clamp: todo_strip.clamp,
            todo_strip_label: todo_strip.label,
            todo_strip_chevron: todo_strip.chevron,
            todo_strip_revealer: todo_strip.revealer,
            todo_strip_list: todo_strip.list,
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
        let _ = window_cell.set(this.clone());

        // Withdraw desktop notifications automatically when window regains focus
        let app_for_focus = app.clone();
        this.window.connect_is_active_notify(move |win| {
            if win.is_active() {
                app_for_focus.withdraw_notification("agy-permission");
                app_for_focus.withdraw_notification("agy-done");
            }
        });

        this.sync_projects_ui();
        this.wire_actions(app);
        this.wire_events(event_rx);
        if initial_show_tray {
            this.start_tray_indicator();
        }
        this.reschedule_quota_timer(initial_poll_secs);
        this.initialize_backend(open_file_on_start);

        this
    }

    fn initialize_backend(&self, open_file_on_start: Option<PathBuf>) {
        let (initial_cfg, all_ws_paths) = {
            let st = self.state.borrow();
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
        self.backend.connect(initial_cfg);
        for ws_path in all_ws_paths {
            self.backend.detect_git_info(ws_path);
        }
        let (active_ws, additional_dirs) = {
            let st = self.state.borrow();
            (st.cwd.clone(), st.config.settings.additional_dirs.clone())
        };
        self.composer.set_cwd(active_ws.clone());
        self.preview_pane.set_workspace(&active_ws, &additional_dirs);
        self.backend.scan_workspace_files(active_ws);
        self.sync_composer_context_lists();
        self.refresh_quota();
        self.sync_stats_and_tray();

        if let Some(start_file) = open_file_on_start
            && start_file.is_file()
        {
            self.open_local_file_preview(start_file);
        }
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

        let w_ans = self.clone();
        let sid_ans = session_id.clone();
        let on_send_answer: Rc<dyn Fn(String)> = Rc::new(move |answer| {
            let trimmed = answer.trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            let (is_active, is_busy) = {
                let st = w_ans.state.borrow();
                let is_active = st.active_session_id.as_deref() == Some(sid_ans.as_str());
                let is_busy = st
                    .sessions
                    .get(&sid_ans)
                    .is_some_and(|s| s.status.is_busy());
                (is_active, is_busy)
            };
            if is_active && !is_busy {
                w_ans.submit_user_prompt(crate::state::ComposerSubmission {
                    text: trimmed,
                    attachments: Vec::new(),
                    is_shell_command: false,
                });
            } else {
                w_ans.composer.insert_prompt_text(&trimmed, false);
                w_ans.show_toast("Ответ добавлен в поле ввода");
            }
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
            on_send_answer,
        )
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

    fn show_toast(&self, message: &str) {
        let toast = adw::Toast::new(message);
        toast.set_timeout(3);
        self.toast_overlay.add_toast(toast);
    }
}

fn build_initial_window_state(
    config: &LaunchConfig,
    workspaces: WorkspaceStore,
    active_cwd: PathBuf,
    pending_restore_session_id: Option<String>,
) -> Rc<RefCell<WindowState>> {
    let active_draft_key = composer_draft_key(None, &active_cwd);
    Rc::new(RefCell::new(WindowState {
        cwd: active_cwd,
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
        active_draft_key,
        default_modes: None,
        default_config_options: Vec::new(),
        pending_config_overrides: HashMap::new(),
        pending_mode_override: None,
        session_order: Vec::new(),
        sessions: HashMap::new(),
        chat_views: HashMap::new(),
    }))
}

fn build_stats_window(
    app: &adw::Application,
    window_cell: &Rc<OnceCell<MainWindow>>,
) -> StatsWindow {
    let c_refresh = Rc::clone(window_cell);
    let c_reset = Rc::clone(window_cell);
    let c_auth = Rc::clone(window_cell);
    let c_prefs = Rc::clone(window_cell);
    StatsWindow::new(
        app,
        move || {
            if let Some(w) = c_refresh.get() {
                w.refresh_quota();
            }
        },
        move || {
            if let Some(w) = c_reset.get() {
                w.reset_lifetime_stats();
            }
        },
        move |method_id| {
            if let Some(w) = c_auth.get() {
                w.show_toast("Запуск авторизации ACP…");
                w.backend.authenticate(method_id);
            }
        },
        move || {
            if let Some(w) = c_prefs.get() {
                w.open_preferences();
            }
        },
    )
}
