use std::cell::RefCell;
use std::rc::Rc;

use agy_acp::{AccountInfo, AuthMethod, QuotaSnapshot};
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::LifetimeStats;
use crate::state::SessionSummaryItem;

mod account_card;
mod breakdown_card;
mod helpers;
mod kpi;
mod quotas_card;
mod sessions_card;

pub use helpers::quota_rgb;

/// Snapshot of all data rendered inside [`StatsWindow`].
#[derive(Clone, Default)]
pub struct StatsDashboardData {
    pub account: AccountInfo,
    pub connected: bool,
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

/// Standalone Libadwaita window displaying live account profile & status, account quotas (Cairo radial rings),
/// prompt cache hit rate, token breakdown (Cairo stacked bar), and per-session usage.
#[derive(Clone)]
pub struct StatsWindow {
    window: adw::Window,
    title_widget: adw::WindowTitle,
    refresh_spinner: adw::Spinner,
    refresh_btn: gtk::Button,
    account_box: gtk::Box,
    kpi: kpi::KpiStrip,
    quotas_box: gtk::Box,
    breakdown_box: gtk::Box,
    sessions_box: gtk::Box,
    show_lifetime: Rc<RefCell<bool>>,
    last_data: Rc<RefCell<StatsDashboardData>>,
    on_authenticate: Rc<dyn Fn(String)>,
    on_open_preferences: Rc<dyn Fn()>,
}

impl StatsWindow {
    pub fn new<FRefresh, FReset, FAuth, FPrefs>(
        app: &adw::Application,
        on_refresh_quota: FRefresh,
        on_reset_lifetime: FReset,
        on_authenticate: FAuth,
        on_open_preferences: FPrefs,
    ) -> Self
    where
        FRefresh: Fn() + 'static,
        FReset: Fn() + 'static,
        FAuth: Fn(String) + 'static,
        FPrefs: Fn() + 'static,
    {
        let window = adw::Window::builder()
            .application(app)
            .title("Лимиты и статистика")
            .default_width(780)
            .default_height(680)
            .width_request(420)
            .height_request(460)
            .hide_on_close(true)
            .build();

        let header = adw::HeaderBar::builder()
            .css_classes(["clean-headerbar"])
            .build();

        let title_widget = adw::WindowTitle::new("Лимиты и статистика", "");
        header.set_title_widget(Some(&title_widget));

        let refresh_spinner = adw::Spinner::new();
        refresh_spinner.set_visible(false);

        let refresh_btn = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Обновить лимиты (agy usage)")
            .build();
        let on_refresh_rc = Rc::new(on_refresh_quota);
        let r1 = Rc::clone(&on_refresh_rc);
        refresh_btn.connect_clicked(move |_| r1());

        header.pack_start(&refresh_btn);
        header.pack_start(&refresh_spinner);

        // Main scrollable content
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(18)
            .margin_end(18)
            .build();

        // 0. Account & Connection Profile Card
        let account_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .build();
        body.append(&account_box);

        // 1. Hero KPI strip (4 cards)
        let (kpi_grid, kpi) = kpi::build_kpi_strip();
        body.append(&kpi_grid);

        // 2. Account Quotas section
        let quota_heading = gtk::Label::builder()
            .label("Лимиты аккаунта")
            .halign(gtk::Align::Start)
            .css_classes(["title-4"])
            .margin_top(4)
            .build();
        body.append(&quota_heading);

        let quotas_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        body.append(&quotas_box);

        // 3. Token & Cache Breakdown section
        let breakdown_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .margin_top(4)
            .build();

        let breakdown_heading = gtk::Label::builder()
            .label("Токены и кэш")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["title-4"])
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
            .icon_name("user-trash-symbolic")
            .tooltip_text("Сбросить накопленную статистику")
            .css_classes(["flat"])
            .build();
        reset_btn.connect_clicked(move |_| on_reset_lifetime());

        breakdown_hdr.append(&breakdown_heading);
        breakdown_hdr.append(&scope_box);
        breakdown_hdr.append(&reset_btn);
        body.append(&breakdown_hdr);

        let breakdown_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        body.append(&breakdown_box);

        // 4. Per-session usage section
        let sessions_heading = gtk::Label::builder()
            .label("Активные сессии")
            .halign(gtk::Align::Start)
            .css_classes(["title-4"])
            .margin_top(4)
            .build();
        body.append(&sessions_heading);

        let sessions_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .build();
        body.append(&sessions_box);

        let clamp = adw::Clamp::builder()
            .maximum_size(760)
            .tightening_threshold(560)
            .child(&body)
            .build();

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&clamp)
            .build();

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_css_class("main-canvas");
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
            account_box,
            kpi,
            quotas_box,
            breakdown_box,
            sessions_box,
            show_lifetime,
            last_data,
            on_authenticate: Rc::new(on_authenticate),
            on_open_preferences: Rc::new(on_open_preferences),
        };

        // Wire Запуск / Всё время toggle
        let this_ref = this.clone();
        btn_all.connect_toggled(move |btn| {
            let show_all = btn.is_active();
            *this_ref.show_lifetime.borrow_mut() = show_all;
            let snapshot = this_ref.last_data.borrow().clone();
            breakdown_card::render_breakdown(&this_ref.breakdown_box, &snapshot, show_all);
        });

        this
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn update(&self, data: StatsDashboardData) {
        *self.last_data.borrow_mut() = data.clone();

        let subtitle = data
            .account
            .tier_name
            .as_deref()
            .or(data.account.email.as_deref())
            .unwrap_or("Antigravity ACP");
        self.title_widget.set_subtitle(subtitle);

        self.refresh_spinner.set_visible(data.quota_loading);
        self.refresh_btn.set_sensitive(!data.quota_loading);

        self.kpi.update(&data);

        account_card::render_account_card(
            &self.account_box,
            &data,
            &self.on_authenticate,
            &self.on_open_preferences,
        );
        quotas_card::render_quotas(&self.quotas_box, &data);
        breakdown_card::render_breakdown(
            &self.breakdown_box,
            &data,
            *self.show_lifetime.borrow(),
        );
        sessions_card::render_sessions(&self.sessions_box, &data);
    }
}
