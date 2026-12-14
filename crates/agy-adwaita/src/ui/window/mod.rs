mod acp_events;
mod actions;
mod chrome;
mod composer_bridge;
mod events;
mod palette_bridge;
mod preview_bridge;
mod sessions;
mod updater_ui;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ops::Deref;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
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

use crate::i18n;
use crate::runtime::{BackendController, ReleaseUpdateInfo};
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
const STATS_SYNC_DEBOUNCE_MS: u64 = 250;
const PREVIEW_SYNC_DEBOUNCE_MS: u64 = 100;

struct DraftSession {
    session_id: String,
    cwd: PathBuf,
    modes: Option<SessionModesState>,
    config_options: Vec<SessionConfigOption>,
}

pub(super) struct WindowState {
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
    chat_view_lru: VecDeque<String>,
    next_load_gen: u64,
    session_load_gens: HashMap<String, u64>,
    available_update: Option<ReleaseUpdateInfo>,
    update_checking: bool,
    update_installing: bool,
}

#[doc(hidden)]
pub struct MainWindowInner {
    pub(super) app: adw::Application,
    pub(super) window: adw::ApplicationWindow,
    pub(super) split_view: adw::OverlaySplitView,
    pub(super) right_split: adw::OverlaySplitView,
    pub(super) toast_overlay: adw::ToastOverlay,
    pub(super) banner: adw::Banner,
    pub(super) update_banner: adw::Banner,
    pub(super) back_to_parent_btn: gtk::Button,
    pub(super) back_to_parent_label: gtk::Label,
    pub(super) header_title_label: gtk::Label,
    pub(super) usage_pill_btn: gtk::Button,
    pub(super) usage_pill_label: gtk::Label,
    pub(super) preview_toggle_btn: gtk::Button,
    pub(super) top_spacer: gtk::Box,
    pub(super) bottom_spacer: gtk::Box,
    pub(super) start_project_clamp: adw::Clamp,
    pub(super) start_project_btn: gtk::Button,
    pub(super) start_project_label: gtk::Label,
    pub(super) start_project_popover: gtk::Popover,
    pub(super) start_project_list: gtk::Box,
    pub(super) todo_strip_clamp: adw::Clamp,
    pub(super) todo_strip_label: gtk::Label,
    pub(super) todo_strip_chevron: gtk::Image,
    pub(super) todo_strip_revealer: gtk::Revealer,
    pub(super) todo_strip_list: gtk::Box,
    pub(super) last_todo_strip_fp: RefCell<Option<(bool, Vec<TodoItem>)>>,
    pub(super) stack: gtk::Stack,
    pub(super) sidebar: Sidebar,
    pub(super) preview_pane: PreviewPane,
    pub(super) composer: Composer,
    pub(super) stats_window: StatsWindow,
    pub(super) tray: RefCell<Option<TrayIndicator>>,
    pub(super) quota_timer: RefCell<Option<glib::SourceId>>,
    pub(super) reconnect_timer: RefCell<Option<glib::SourceId>>,
    pub(super) stats_sync_timer: RefCell<Option<glib::SourceId>>,
    pub(super) preview_sync_timer: RefCell<Option<glib::SourceId>>,
    pub(super) code_line_numbers: Rc<Cell<bool>>,
    pub(super) backend: BackendController,
    pub(super) state: RefCell<WindowState>,
}

/// Pure flat Antigravity App-inspired main window:
/// - Persistent multi-project `Sidebar` with grouped sessions + `session/list` & `session/load`
/// - Centered single `Composer` with start-screen project popover, pre-warmed Model/Thinking/Mode, and Git branch picker
/// - Clickable cache/context pill shown only during active usage
/// - Native `adw::PreferencesDialog` (`Ctrl+,`), standalone `StatsWindow` (`Ctrl+Shift+U`), and GNOME Shell Tray.
#[derive(Clone)]
pub struct MainWindow {
    inner: Rc<MainWindowInner>,
}

#[derive(Clone)]
pub(super) struct WeakMainWindow {
    inner: Weak<MainWindowInner>,
}

impl WeakMainWindow {
    pub(super) fn upgrade(&self) -> Option<MainWindow> {
        self.inner.upgrade().map(|inner| MainWindow { inner })
    }
}

impl Deref for MainWindow {
    type Target = MainWindowInner;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl MainWindow {
    pub fn build(app: &adw::Application, mut config: LaunchConfig) -> Self {
        apply_color_scheme(config.settings.color_scheme);
        crate::icons::apply_app_icon_gtk(config.settings.app_icon);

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
            .button_label(i18n::t("shell.banner.reconnect"))
            .build();
        let update_banner = adw::Banner::builder()
            .revealed(false)
            .button_label(i18n::t("shell.update.banner_btn"))
            .build();
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .hhomogeneous(false)
            .vhomogeneous(false)
            .vexpand(true)
            .hexpand(true)
            .visible(false)
            .build();

        let composer = Composer::new();
        let sidebar = Sidebar::new();
        let window_cell: Rc<OnceCell<WeakMainWindow>> = Rc::new(OnceCell::new());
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
        main_col.append(&update_banner);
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
            inner: Rc::new(MainWindowInner {
                app: app.clone(),
                window,
                split_view,
                right_split,
                toast_overlay,
                banner,
                update_banner,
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
                last_todo_strip_fp: RefCell::new(None),
                stack,
                sidebar,
                preview_pane,
                composer,
                stats_window,
                tray: RefCell::new(None),
                quota_timer: RefCell::new(None),
                reconnect_timer: RefCell::new(None),
                stats_sync_timer: RefCell::new(None),
                preview_sync_timer: RefCell::new(None),
                code_line_numbers,
                backend,
                state,
            }),
        };
        let _ = window_cell.set(this.downgrade());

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

        {
            let w_banner = this.downgrade();
            this.update_banner.connect_button_clicked(move |_| {
                if let Some(w) = w_banner.upgrade() {
                    w.open_update_dialog();
                }
            });
        }

        if !config.use_mock && config.settings.auto_check_updates {
            let w_upd = this.downgrade();
            glib::timeout_add_local_once(Duration::from_secs(4), move || {
                if let Some(w) = w_upd.upgrade() {
                    w.check_for_updates(false);
                }
            });
        }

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

    pub(super) fn downgrade(&self) -> WeakMainWindow {
        WeakMainWindow {
            inner: Rc::downgrade(&self.inner),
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
        let w_weak = self.downgrade();
        let tray = TrayIndicator::start(move |action| {
            let Some(w) = w_weak.upgrade() else {
                return;
            };
            match action {
                TrayAction::OpenStats => w.open_stats_window(),
                TrayAction::RefreshQuota => w.refresh_quota(),
                TrayAction::OpenMain => w.present(),
                TrayAction::Quit => w.finalize_window_shutdown(),
            }
        });
        *self.tray.borrow_mut() = tray;
    }

    fn stop_tray_indicator(&self) {
        *self.tray.borrow_mut() = None;
    }

    pub(super) fn cancel_all_timers(&self) {
        if let Some(old_id) = self.quota_timer.borrow_mut().take() {
            old_id.remove();
        }
        self.cancel_reconnect_timer();
        if let Some(old_id) = self.stats_sync_timer.borrow_mut().take() {
            old_id.remove();
        }
        if let Some(old_id) = self.preview_sync_timer.borrow_mut().take() {
            old_id.remove();
        }
    }

    fn reschedule_quota_timer(&self, interval_secs: Option<u64>) {
        if let Some(old_id) = self.quota_timer.borrow_mut().take() {
            old_id.remove();
        }
        let Some(secs) = interval_secs else {
            return;
        };
        let w_weak = self.downgrade();
        let win_weak = self.window.downgrade();
        let id = glib::timeout_add_local(Duration::from_secs(secs), move || {
            let (Some(_win), Some(w)) = (win_weak.upgrade(), w_weak.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            if w.state.borrow().shutting_down {
                *w.quota_timer.borrow_mut() = None;
                return glib::ControlFlow::Break;
            }
            w.refresh_quota();
            glib::ControlFlow::Continue
        });
        *self.quota_timer.borrow_mut() = Some(id);
    }

    pub(super) fn schedule_stats_and_tray_sync(&self) {
        if self.stats_sync_timer.borrow().is_some() {
            return;
        }
        let w_weak = self.downgrade();
        let id = glib::timeout_add_local_once(
            Duration::from_millis(STATS_SYNC_DEBOUNCE_MS),
            move || {
                if let Some(w) = w_weak.upgrade() {
                    *w.stats_sync_timer.borrow_mut() = None;
                    if !w.state.borrow().shutting_down {
                        w.sync_stats_and_tray();
                    }
                }
            },
        );
        *self.stats_sync_timer.borrow_mut() = Some(id);
    }

    pub(super) fn flush_stats_and_tray_now(&self) {
        if let Some(id) = self.stats_sync_timer.borrow_mut().take() {
            id.remove();
        }
        self.sync_stats_and_tray();
    }

    pub(super) fn schedule_active_preview_pane_sync(&self) {
        if self.preview_sync_timer.borrow().is_some() {
            return;
        }
        let w_weak = self.downgrade();
        let id = glib::timeout_add_local_once(
            Duration::from_millis(PREVIEW_SYNC_DEBOUNCE_MS),
            move || {
                if let Some(w) = w_weak.upgrade() {
                    *w.preview_sync_timer.borrow_mut() = None;
                    if !w.state.borrow().shutting_down {
                        w.sync_active_preview_pane();
                    }
                }
            },
        );
        *self.preview_sync_timer.borrow_mut() = Some(id);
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
        let w_obj = self.downgrade();
        let sid_obj = session_id.clone();
        let on_objects_changed: Rc<dyn Fn()> = Rc::new(move || {
            let Some(w) = w_obj.upgrade() else {
                return;
            };
            let is_active = w.state.borrow().active_session_id.as_deref() == Some(sid_obj.as_str());
            if is_active {
                w.schedule_active_preview_pane_sync();
            }
        });

        let w_todo = self.downgrade();
        let sid_todo = session_id.clone();
        let on_todos_changed: Rc<dyn Fn(Vec<TodoItem>)> = Rc::new(move |todos| {
            let Some(w) = w_todo.upgrade() else {
                return;
            };
            let is_active = {
                let mut st = w.state.borrow_mut();
                if let Some(item) = st.sessions.get_mut(&sid_todo) {
                    item.todos = todos;
                }
                st.active_session_id.as_deref() == Some(sid_todo.as_str())
            };
            if is_active {
                w.sync_active_agent_widgets();
            }
        });

        let w_sub = self.downgrade();
        let sid_sub = session_id.clone();
        let on_subagents_changed: Rc<dyn Fn(Vec<SubagentItem>)> = Rc::new(move |subagents| {
            let Some(w) = w_sub.upgrade() else {
                return;
            };
            let is_active = {
                let mut st = w.state.borrow_mut();
                if let Some(item) = st.sessions.get_mut(&sid_sub) {
                    item.subagents = subagents;
                }
                st.active_session_id.as_deref() == Some(sid_sub.as_str())
            };
            if is_active {
                w.sync_active_agent_widgets();
            }
        });

        let w_open = self.downgrade();
        let parent_sid = session_id.clone();
        let cwd_for_sub = session_cwd.clone();
        let on_open_subagent: Rc<dyn Fn(String, String)> = Rc::new(move |child_sid, role| {
            if let Some(w) = w_open.upgrade() {
                w.open_subagent_session(child_sid, parent_sid.clone(), role, cwd_for_sub.clone());
            }
        });

        let w_ans = self.downgrade();
        let sid_ans = session_id.clone();
        let on_send_answer: Rc<dyn Fn(String)> = Rc::new(move |answer| {
            let Some(w) = w_ans.upgrade() else {
                return;
            };
            let trimmed = answer.trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            let (is_active, is_busy) = {
                let st = w.state.borrow();
                let is_active = st.active_session_id.as_deref() == Some(sid_ans.as_str());
                let is_busy = st
                    .sessions
                    .get(&sid_ans)
                    .is_some_and(|s| s.status.is_busy());
                (is_active, is_busy)
            };
            if is_active && !is_busy {
                w.submit_user_prompt(crate::state::ComposerSubmission {
                    text: trimmed,
                    attachments: Vec::new(),
                    is_shell_command: false,
                });
            } else {
                w.composer.insert_prompt_text(&trimmed, false);
                w.show_toast(i18n::t("shell.toast.answer_inserted"));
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
) -> RefCell<WindowState> {
    let active_draft_key = composer_draft_key(None, &active_cwd);
    RefCell::new(WindowState {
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
        connection_summary: i18n::t("shell.window.connecting").to_string(),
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
        chat_view_lru: VecDeque::new(),
        next_load_gen: 1,
        session_load_gens: HashMap::new(),
        available_update: None,
        update_checking: false,
        update_installing: false,
    })
}

fn build_stats_window(
    app: &adw::Application,
    window_cell: &Rc<OnceCell<WeakMainWindow>>,
) -> StatsWindow {
    let c_refresh = Rc::clone(window_cell);
    let c_reset = Rc::clone(window_cell);
    let c_prefs = Rc::clone(window_cell);
    StatsWindow::new(
        app,
        move || {
            if let Some(w) = c_refresh.get().and_then(WeakMainWindow::upgrade) {
                w.refresh_quota();
            }
        },
        move || {
            if let Some(w) = c_reset.get().and_then(WeakMainWindow::upgrade) {
                w.reset_lifetime_stats();
            }
        },
        move || {
            if let Some(w) = c_prefs.get().and_then(WeakMainWindow::upgrade) {
                w.open_preferences();
            }
        },
    )
}
