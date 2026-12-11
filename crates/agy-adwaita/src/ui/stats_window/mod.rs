use std::cell::RefCell;
use std::rc::Rc;

use agy_acp::{AccountInfo, AuthMethod, QuotaSnapshot};
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::LifetimeStats;
use crate::state::SessionSummaryItem;

mod breakdown_card;
mod helpers;
mod quotas_card;
mod sessions_card;

pub use helpers::quota_rgb;

/// Snapshot of all data rendered inside [`StatsWindow`].
#[derive(Clone, Default)]
pub struct StatsDashboardData {
    pub account: AccountInfo,
    pub auth_required: bool,
    pub auth_methods: Vec<AuthMethod>,
    pub connection_summary: String,
    pub quota: Option<QuotaSnapshot>,
    pub quota_loading: bool,
    pub quota_error: Option<String>,
    pub run_stats: LifetimeStats,
    pub lifetime_stats: LifetimeStats,
    pub active_context: Option<(u64, u64)>,
    pub sessions: Vec<SessionSummaryItem>,
}

/// Native Libadwaita window displaying account quota meters, prompt cache hit rate,
/// token breakdown, and per-session context usage.
#[derive(Clone)]
pub struct StatsWindow {
    window: adw::Window,
    title_widget: adw::WindowTitle,
    refresh_spinner: adw::Spinner,
    refresh_btn: gtk::Button,
    info_btn: gtk::MenuButton,
    info_label: gtk::Label,
    quotas_box: gtk::Box,
    breakdown_group: adw::PreferencesGroup,
    breakdown_rows: Rc<RefCell<Vec<gtk::ListBoxRow>>>,
    sessions_group: adw::PreferencesGroup,
    sessions_rows: Rc<RefCell<Vec<adw::ActionRow>>>,
    show_lifetime: Rc<RefCell<bool>>,
    last_data: Rc<RefCell<StatsDashboardData>>,
}

impl StatsWindow {
    pub fn new<FRefresh, FReset, FPrefs>(
        app: &adw::Application,
        on_refresh_quota: FRefresh,
        on_reset_lifetime: FReset,
        on_open_preferences: FPrefs,
    ) -> Self
    where
        FRefresh: Fn() + 'static,
        FReset: Fn() + 'static,
        FPrefs: Fn() + 'static,
    {
        let window = adw::Window::builder()
            .application(app)
            .title("Лимиты и статистика")
            .default_width(580)
            .default_height(660)
            .width_request(380)
            .height_request(420)
            .hide_on_close(true)
            .build();

        let header = adw::HeaderBar::new();

        let title_widget = adw::WindowTitle::new("Лимиты и статистика", "");
        header.set_title_widget(Some(&title_widget));

        let refresh_spinner = adw::Spinner::new();
        refresh_spinner.set_visible(false);

        let refresh_btn = gtk::Button::builder()
            .icon_name("agy-refresh-symbolic")
            .tooltip_text("Обновить лимиты (agy usage)")
            .build();
        let on_refresh_rc = Rc::new(on_refresh_quota);
        let r1 = Rc::clone(&on_refresh_rc);
        refresh_btn.connect_clicked(move |_| r1());

        header.pack_start(&refresh_btn);
        header.pack_start(&refresh_spinner);

        // Optional info popover for `quota.description` (keeps the main canvas calm & uncluttered)
        let info_label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(44)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(8)
            .margin_end(8)
            .css_classes(["caption"])
            .build();
        let info_popover = gtk::Popover::builder().child(&info_label).build();
        let info_btn = gtk::MenuButton::builder()
            .icon_name("agy-info-circle-symbolic")
            .popover(&info_popover)
            .tooltip_text("Как считаются лимиты")
            .visible(false)
            .css_classes(["flat"])
            .build();

        let prefs_btn = gtk::Button::builder()
            .icon_name("agy-settings-symbolic")
            .tooltip_text("Настройки (Ctrl+,)")
            .css_classes(["flat"])
            .build();
        prefs_btn.connect_clicked(move |_| on_open_preferences());

        header.pack_end(&prefs_btn);
        header.pack_end(&info_btn);

        // Main native PreferencesPage-style scrollable body
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(22)
            .margin_top(16)
            .margin_bottom(28)
            .margin_start(16)
            .margin_end(16)
            .build();

        // 1. Account Quotas (one native adw::PreferencesGroup per model family)
        let quotas_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        body.append(&quotas_box);

        // 2. Token & Cache Breakdown
        let breakdown_suffix = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();

        let scope_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked"])
            .build();
        let btn_run = gtk::ToggleButton::with_label("Запуск");
        let btn_all = gtk::ToggleButton::with_label("Всё время");
        btn_all.set_group(Some(&btn_run));
        btn_all.set_active(true);
        scope_box.append(&btn_run);
        scope_box.append(&btn_all);

        let reset_btn = gtk::Button::builder()
            .icon_name("agy-trash-symbolic")
            .tooltip_text("Сбросить накопленную статистику")
            .css_classes(["flat"])
            .build();
        reset_btn.connect_clicked(move |_| on_reset_lifetime());

        breakdown_suffix.append(&scope_box);
        breakdown_suffix.append(&reset_btn);

        let breakdown_group = adw::PreferencesGroup::builder()
            .title("Токены и кэш")
            .header_suffix(&breakdown_suffix)
            .build();
        body.append(&breakdown_group);

        // 3. Per-session usage
        let sessions_group = adw::PreferencesGroup::builder()
            .title("Активные сессии")
            .visible(false)
            .build();
        body.append(&sessions_group);

        let clamp = adw::Clamp::builder()
            .maximum_size(580)
            .tightening_threshold(420)
            .child(&body)
            .build();

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&clamp)
            .build();

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&header);
        toolbar_view.set_content(Some(&scroller));
        window.set_content(Some(&toolbar_view));

        let show_lifetime = Rc::new(RefCell::new(true));
        let last_data = Rc::new(RefCell::new(StatsDashboardData::default()));

        let this = Self {
            window,
            title_widget,
            refresh_spinner,
            refresh_btn,
            info_btn,
            info_label,
            quotas_box,
            breakdown_group,
            breakdown_rows: Rc::new(RefCell::new(Vec::new())),
            sessions_group,
            sessions_rows: Rc::new(RefCell::new(Vec::new())),
            show_lifetime,
            last_data,
        };

        // Wire Запуск / Всё время toggle
        let this_ref = this.clone();
        btn_all.connect_toggled(move |btn| {
            let show_all = btn.is_active();
            *this_ref.show_lifetime.borrow_mut() = show_all;
            let snapshot = this_ref.last_data.borrow().clone();
            breakdown_card::render_breakdown(
                &this_ref.breakdown_group,
                &this_ref.breakdown_rows,
                &snapshot,
                show_all,
            );
        });

        this
    }

    pub fn present(&self) {
        self.render_body();
        self.window.present();
    }

    pub fn update(&self, data: StatsDashboardData) {
        let subtitle = data
            .account
            .tier_name
            .as_deref()
            .or(data.account.email.as_deref())
            .unwrap_or("Antigravity ACP");
        self.title_widget.set_subtitle(subtitle);

        self.refresh_spinner.set_visible(data.quota_loading);
        self.refresh_btn.set_sensitive(!data.quota_loading);

        let info_text = data
            .quota
            .as_ref()
            .map(|q| q.description.trim())
            .filter(|d| !d.is_empty());
        if let Some(text) = info_text {
            self.info_label.set_label(text);
            self.info_btn.set_visible(true);
        } else {
            self.info_btn.set_visible(false);
        }

        *self.last_data.borrow_mut() = data;

        // Avoid rebuilding widgets while the window is hidden (re-rendered lazily in `present()`).
        if self.window.is_visible() {
            self.render_body();
        }
    }

    fn render_body(&self) {
        let data = self.last_data.borrow().clone();
        quotas_card::render_quotas(&self.quotas_box, &data);
        breakdown_card::render_breakdown(
            &self.breakdown_group,
            &self.breakdown_rows,
            &data,
            *self.show_lifetime.borrow(),
        );
        sessions_card::render_sessions(&self.sessions_group, &self.sessions_rows, &data);
    }
}
