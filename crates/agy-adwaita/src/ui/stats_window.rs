use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

use agy_acp::{AccountInfo, AuthMethod, QuotaBucket, QuotaSnapshot};
use gtk4 as gtk;
use gtk::cairo;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{
    LifetimeStats, SessionSummaryItem, format_number_spaced, format_relative_delta, format_tokens,
};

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
    kpi_cache_val: gtk::Label,
    kpi_cache_sub: gtk::Label,
    kpi_tokens_val: gtk::Label,
    kpi_tokens_sub: gtk::Label,
    kpi_ctx_val: gtk::Label,
    kpi_ctx_sub: gtk::Label,
    kpi_quota_val: gtk::Label,
    kpi_quota_sub: gtk::Label,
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
        let kpi_grid = gtk::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(10)
            .row_spacing(10)
            .build();

        let (c1, kpi_cache_val, kpi_cache_sub) = make_kpi_card("Попадание в кэш", "—", "нет данных");
        let (c2, kpi_tokens_val, kpi_tokens_sub) = make_kpi_card("Всего токенов", "0", "0 ходов");
        let (c3, kpi_ctx_val, kpi_ctx_sub) = make_kpi_card("Контекст чата", "—", "не активен");
        let (c4, kpi_quota_val, kpi_quota_sub) = make_kpi_card("Лимит 5ч", "—", "загрузка…");

        kpi_grid.attach(&c1, 0, 0, 1, 1);
        kpi_grid.attach(&c2, 1, 0, 1, 1);
        kpi_grid.attach(&c3, 2, 0, 1, 1);
        kpi_grid.attach(&c4, 3, 0, 1, 1);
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
            kpi_cache_val,
            kpi_cache_sub,
            kpi_tokens_val,
            kpi_tokens_sub,
            kpi_ctx_val,
            kpi_ctx_sub,
            kpi_quota_val,
            kpi_quota_sub,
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
            *this_ref.show_lifetime.borrow_mut() = btn.is_active();
            let snapshot = this_ref.last_data.borrow().clone();
            this_ref.render_breakdown(&snapshot);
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

        // KPI 1: Cache Hit
        let stats_for_kpi = if data.lifetime_stats.input_tokens > 0 {
            &data.lifetime_stats
        } else {
            &data.run_stats
        };
        if let Some(hit) = stats_for_kpi.cache_hit_percent() {
            self.kpi_cache_val.set_label(&format!("{hit:.1}%"));
            self.kpi_cache_sub.set_label(&format!(
                "из кэша: {}",
                format_tokens(stats_for_kpi.cached_read_tokens)
            ));
            if hit >= 50.0 {
                self.kpi_cache_val.add_css_class("kpi-good");
            } else {
                self.kpi_cache_val.remove_css_class("kpi-good");
            }
        } else {
            self.kpi_cache_val.set_label("—");
            self.kpi_cache_sub.set_label("появится после ответа");
            self.kpi_cache_val.remove_css_class("kpi-good");
        }

        // KPI 2: Spent tokens
        self.kpi_tokens_val
            .set_label(&format_tokens(data.lifetime_stats.total_tokens));
        self.kpi_tokens_sub.set_label(&format!(
            "запуск: {} · ходов: {}",
            format_tokens(data.run_stats.total_tokens),
            data.lifetime_stats.turns
        ));

        // KPI 3: Context window
        if let Some((used, size)) = data.active_context {
            if size > 0 {
                let pct = (used as f64 / size as f64 * 100.0).clamp(0.0, 100.0);
                self.kpi_ctx_val.set_label(&format!("{pct:.1}%"));
                self.kpi_ctx_sub.set_label(&format!(
                    "{} / {}",
                    format_tokens(used),
                    format_tokens(size)
                ));
            } else {
                self.kpi_ctx_val.set_label("—");
                self.kpi_ctx_sub.set_label("нет активного чата");
            }
        } else {
            self.kpi_ctx_val.set_label("—");
            self.kpi_ctx_sub.set_label("нет активного чата");
        }

        // KPI 4: 5h Quota summary
        if let Some(q) = &data.quota {
            let min_pct = q.min_five_hour_fraction() * 100.0;
            self.kpi_quota_val.set_label(&format!("{min_pct:.0}%"));
            self.kpi_quota_sub.set_label(&q.tray_short_label());
            apply_quota_color_class(&self.kpi_quota_val, q.min_five_hour_fraction());
        } else if data.quota_loading {
            self.kpi_quota_val.set_label("…");
            self.kpi_quota_sub.set_label("обновление…");
        } else {
            self.kpi_quota_val.set_label("—");
            self.kpi_quota_sub.set_label("нет данных");
        }

        self.render_account_card(&data);
        self.render_quotas(&data);
        self.render_breakdown(&data);
        self.render_sessions(&data);
    }

    fn render_account_card(&self, data: &StatsDashboardData) {
        clear_box(&self.account_box);

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .css_classes(["stats-card", "account-profile-card"])
            .build();

        let top_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .valign(gtk::Align::Center)
            .build();

        let avatar = gtk::Box::builder()
            .width_request(40)
            .height_request(40)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["account-avatar-circle"])
            .build();
        let avatar_ic = gtk::Image::builder()
            .icon_name("avatar-default-symbolic")
            .pixel_size(20)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .vexpand(true)
            .build();
        avatar.append(&avatar_ic);

        let info_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .build();

        let name_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();

        let primary_name = data.account.primary_label();
        let name_lbl = gtk::Label::builder()
            .label(&primary_name)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        name_row.append(&name_lbl);

        if let Some(tier) = &data.account.tier_name {
            let tier_pill = gtk::Label::builder()
                .label(tier)
                .valign(gtk::Align::Center)
                .css_classes(["caption", "account-tier-pill"])
                .build();
            name_row.append(&tier_pill);
        }

        if let Some(credits) = &data.account.credits_label {
            let credits_pill = gtk::Label::builder()
                .label(credits)
                .valign(gtk::Align::Center)
                .css_classes(["caption", "monospace", "account-credits-pill"])
                .build();
            name_row.append(&credits_pill);
        }

        info_col.append(&name_row);

        // Status + connection + freshness line
        let mut meta_parts = Vec::new();
        let (status_dot, status_class) = if data.auth_required {
            ("● Требуется авторизация", "kpi-warn")
        } else if data.connected {
            ("● Подключён", "kpi-good")
        } else {
            ("● Не подключён", "dim-label")
        };

        let meta_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        meta_row.append(
            &gtk::Label::builder()
                .label(status_dot)
                .css_classes(["caption", status_class])
                .build(),
        );

        if !data.connection_summary.is_empty() {
            meta_parts.push(data.connection_summary.clone());
        }
        if let Some(method) = &data.account.auth_method {
            meta_parts.push(format!("вход: {method}"));
        }
        if let Some(q) = &data.quota {
            if q.fetched_at_unix > 0 {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let rel = format_relative_delta(now.saturating_sub(q.fetched_at_unix as i64));
                meta_parts.push(format!("обновлено {rel}"));
            }
        }
        if !meta_parts.is_empty() {
            meta_row.append(
                &gtk::Label::builder()
                    .label(meta_parts.join(" · "))
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
        info_col.append(&meta_row);

        top_row.append(&avatar);
        top_row.append(&info_col);

        // Right-side actions: Auth menu (if auth methods exist) + Preferences shortcut
        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();

        if !data.auth_methods.is_empty() {
            let auth_pop_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(3)
                .margin_top(6)
                .margin_bottom(6)
                .margin_start(6)
                .margin_end(6)
                .build();
            let auth_pop = gtk::Popover::builder()
                .has_arrow(false)
                .position(gtk::PositionType::Bottom)
                .child(&auth_pop_box)
                .build();

            for m in &data.auth_methods {
                let btn = gtk::Button::builder()
                    .label(&m.name)
                    .tooltip_text(m.description.as_deref().unwrap_or(&m.id))
                    .css_classes(["flat"])
                    .build();
                let method_id = m.id.clone();
                let auth_cb = Rc::clone(&self.on_authenticate);
                let pop_c = auth_pop.clone();
                btn.connect_clicked(move |_| {
                    pop_c.popdown();
                    auth_cb(method_id.clone());
                });
                auth_pop_box.append(&btn);
            }

            let auth_btn = gtk::MenuButton::builder()
                .label(if data.auth_required {
                    "Войти"
                } else {
                    "Аккаунт"
                })
                .popover(&auth_pop)
                .focus_on_click(false)
                .tooltip_text("Войти или сменить метод авторизации ACP")
                .css_classes(if data.auth_required {
                    vec!["suggested-action"]
                } else {
                    vec!["flat"]
                })
                .build();
            actions.append(&auth_btn);
        }

        let prefs_btn = gtk::Button::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text("Настройки подключения, прокси и CLI")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();
        let prefs_cb = Rc::clone(&self.on_open_preferences);
        prefs_btn.connect_clicked(move |_| prefs_cb());
        actions.append(&prefs_btn);

        top_row.append(&actions);
        card.append(&top_row);

        if let Some(desc) = data
            .quota
            .as_ref()
            .map(|q| q.description.trim())
            .filter(|s| !s.is_empty())
        {
            let desc_lbl = gtk::Label::builder()
                .label(desc)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .css_classes(["dim-label", "caption"])
                .build();
            card.append(&desc_lbl);
        }

        self.account_box.append(&card);
    }

    fn render_quotas(&self, data: &StatsDashboardData) {
        clear_box(&self.quotas_box);

        if let Some(err) = &data.quota_error {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .css_classes(["error-card"])
                .build();
            let ic = gtk::Image::from_icon_name("dialog-warning-symbolic");
            let lbl = gtk::Label::builder()
                .label(format!("Не удалось загрузить лимиты: {err}"))
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .selectable(true)
                .build();
            card.append(&ic);
            card.append(&lbl);
            self.quotas_box.append(&card);
        }

        let Some(quota) = &data.quota else {
            if data.quota_loading {
                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(10)
                    .css_classes(["stats-card"])
                    .build();
                row.append(&adw::Spinner::new());
                row.append(&gtk::Label::new(Some(
                    "Загрузка лимитов через `agy usage --json`…",
                )));
                self.quotas_box.append(&row);
            } else if data.quota_error.is_none() {
                let lbl = gtk::Label::builder()
                    .label("Нажмите «Обновить» для загрузки лимитов аккаунта.")
                    .halign(gtk::Align::Start)
                    .css_classes(["dim-label"])
                    .build();
                self.quotas_box.append(&lbl);
            }
            return;
        };

        for group in &quota.groups {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(12)
                .css_classes(["stats-card"])
                .build();

            let hdr = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .build();
            let name_lbl = gtk::Label::builder()
                .label(&group.name)
                .halign(gtk::Align::Start)
                .css_classes(["heading"])
                .build();
            hdr.append(&name_lbl);
            if !group.description.is_empty() {
                let clean_desc = group
                    .description
                    .strip_prefix("Models within this group:")
                    .unwrap_or(&group.description)
                    .trim();
                let desc_lbl = gtk::Label::builder()
                    .label(clean_desc)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["dim-label", "caption"])
                    .build();
                hdr.append(&desc_lbl);
            }
            card.append(&hdr);

            let buckets_grid = gtk::Grid::builder()
                .column_homogeneous(true)
                .column_spacing(14)
                .row_spacing(10)
                .build();

            // Display 5h first, then weekly
            let mut ordered: Vec<&QuotaBucket> = group.buckets.iter().collect();
            ordered.sort_by_key(|b| if b.is_five_hour() { 0 } else { 1 });

            for (idx, bucket) in ordered.into_iter().enumerate() {
                let bucket_widget = make_quota_bucket_widget(bucket);
                buckets_grid.attach(&bucket_widget, idx as i32, 0, 1, 1);
            }

            card.append(&buckets_grid);
            self.quotas_box.append(&card);
        }
    }

    fn render_breakdown(&self, data: &StatsDashboardData) {
        clear_box(&self.breakdown_box);

        let stats = if *self.show_lifetime.borrow() {
            &data.lifetime_stats
        } else {
            &data.run_stats
        };

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["stats-card"])
            .build();

        let cached_read = stats.cached_read_tokens;
        let cached_write = stats.cached_write_tokens;
        let uncached_in = stats.uncached_input_tokens();
        let output = stats.output_tokens;
        let thought = stats.thought_tokens;
        let sum = cached_read + cached_write + uncached_in + output + thought;

        // Cairo stacked proportional bar
        let bar = make_stacked_token_bar(cached_read, cached_write, uncached_in, output, thought);
        card.append(&bar);

        if sum == 0 {
            let empty = gtk::Label::builder()
                .label("Отправьте сообщение в чате, чтобы увидеть распределение токенов и кэша.")
                .halign(gtk::Align::Start)
                .css_classes(["dim-label", "caption"])
                .build();
            card.append(&empty);
        } else {
            let legend = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .build();

            let rows = [
                ("Кэш (чтение / hit)", cached_read, "#2ec27e"),
                ("Кэш (запись)", cached_write, "#3584e4"),
                ("Вход (без кэша)", uncached_in, "#9a9996"),
                ("Ответы (output)", output, "#9141ac"),
                ("Размышления (thought)", thought, "#e5a50a"),
            ];

            for (label, count, color_hex) in rows {
                let pct = count as f64 / sum as f64 * 100.0;
                legend.append(&make_legend_row(label, count, pct, color_hex));
            }
            card.append(&legend);
        }

        self.breakdown_box.append(&card);
    }

    fn render_sessions(&self, data: &StatsDashboardData) {
        clear_box(&self.sessions_box);

        if data.sessions.is_empty() {
            let lbl = gtk::Label::builder()
                .label("Нет открытых сессий в текущем запуске.")
                .halign(gtk::Align::Start)
                .css_classes(["dim-label", "caption"])
                .build();
            self.sessions_box.append(&lbl);
            return;
        }

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["stats-card"])
            .build();

        for s in &data.sessions {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(12)
                .valign(gtk::Align::Center)
                .build();

            let title = gtk::Label::builder()
                .label(&s.title)
                .halign(gtk::Align::Start)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();

            let cache_str = if s.usage.cumulative_input > 0 {
                let hit = s.usage.cumulative_cached_read as f64 / s.usage.cumulative_input as f64
                    * 100.0;
                format!("Кэш {hit:.0}%")
            } else {
                "Кэш —".to_string()
            };

            let ctx_str = if s.usage.context_size > 0 && s.usage.context_used > 0 {
                format!(
                    "{}/{}",
                    format_tokens(s.usage.context_used),
                    format_tokens(s.usage.context_size)
                )
            } else {
                "0".to_string()
            };

            let meta = gtk::Label::builder()
                .label(format!("{cache_str}  ·  контекст {ctx_str}"))
                .css_classes(["dim-label", "caption", "monospace"])
                .build();

            row.append(&title);
            row.append(&meta);
            card.append(&row);
        }

        self.sessions_box.append(&card);
    }
}

fn make_kpi_card(title: &str, value: &str, subtitle: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .css_classes(["stats-kpi-card"])
        .build();

    let title_lbl = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .css_classes(["dim-label", "caption"])
        .build();

    let val_lbl = gtk::Label::builder()
        .label(value)
        .halign(gtk::Align::Start)
        .css_classes(["stats-kpi-value"])
        .build();

    let sub_lbl = gtk::Label::builder()
        .label(subtitle)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    card.append(&title_lbl);
    card.append(&val_lbl);
    card.append(&sub_lbl);
    (card, val_lbl, sub_lbl)
}

fn make_quota_bucket_widget(bucket: &QuotaBucket) -> gtk::Box {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .valign(gtk::Align::Center)
        .css_classes(["quota-bucket-box"])
        .build();

    let frac = bucket.remaining_fraction.clamp(0.0, 1.0);
    let ring = gtk::DrawingArea::builder()
        .content_width(72)
        .content_height(72)
        .valign(gtk::Align::Center)
        .build();

    ring.set_draw_func(move |_area, cr, w, h| {
        draw_quota_ring(cr, w as f64, h as f64, frac);
    });

    let text_col = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();

    let heading = if bucket.is_five_hour() {
        "5-часовой лимит"
    } else if bucket.is_weekly() {
        "Недельный лимит"
    } else {
        bucket.name.as_str()
    };

    let title_lbl = gtk::Label::builder()
        .label(heading)
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();

    let pct_lbl = gtk::Label::builder()
        .label(format!(
            "Осталось {:.1}% (использовано {:.1}%)",
            bucket.remaining_percent(),
            bucket.used_percent()
        ))
        .halign(gtk::Align::Start)
        .css_classes(["caption"])
        .build();

    let reset_text = format_reset_hint(bucket);
    let reset_lbl = gtk::Label::builder()
        .label(&reset_text)
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build();

    text_col.append(&title_lbl);
    text_col.append(&pct_lbl);
    text_col.append(&reset_lbl);

    row.append(&ring);
    row.append(&text_col);
    row
}

fn draw_quota_ring(cr: &cairo::Context, w: f64, h: f64, fraction: f64) {
    let cx = w / 2.0;
    let cy = h / 2.0;
    let radius = (w.min(h) / 2.0) - 6.0;
    let line_width = 6.5;

    let is_dark = adw::StyleManager::default().is_dark();

    // Subtle track ring
    cr.set_line_width(line_width);
    if is_dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
    } else {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.09);
    }
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    // Active progress arc starting at 12 o'clock (-PI / 2)
    let (r, g, b) = quota_rgb(fraction);
    cr.set_source_rgba(r, g, b, 0.95);
    cr.set_line_cap(cairo::LineCap::Round);
    let start = -PI / 2.0;
    let end = start + (2.0 * PI * fraction.clamp(0.0, 1.0));
    cr.arc(cx, cy, radius, start, end);
    let _ = cr.stroke();

    // Centered bold percentage label
    let text = format!("{:.0}%", fraction * 100.0);
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(14.5);
    if is_dark {
        cr.set_source_rgba(0.95, 0.95, 0.95, 0.95);
    } else {
        cr.set_source_rgba(0.12, 0.12, 0.12, 0.92);
    }
    if let Ok(ext) = cr.text_extents(&text) {
        let tx = cx - (ext.width() / 2.0 + ext.x_bearing());
        let ty = cy - (ext.height() / 2.0 + ext.y_bearing());
        cr.move_to(tx, ty);
        let _ = cr.show_text(&text);
    }
}

fn make_stacked_token_bar(
    cached_read: u64,
    cached_write: u64,
    uncached_in: u64,
    output: u64,
    thought: u64,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_height(14)
        .hexpand(true)
        .build();

    area.set_draw_func(move |_area, cr, w, h| {
        let wf = w as f64;
        let hf = h as f64;
        let r = hf / 2.0;

        // Pill clip path
        cr.new_sub_path();
        cr.arc(wf - r, r, r, -PI / 2.0, PI / 2.0);
        cr.arc(r, r, r, PI / 2.0, 3.0 * PI / 2.0);
        cr.close_path();
        cr.clip();

        let is_dark = adw::StyleManager::default().is_dark();
        if is_dark {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.07);
        }
        let _ = cr.paint();

        let total = (cached_read + cached_write + uncached_in + output + thought) as f64;
        if total <= 0.0 {
            return;
        }

        let segs = [
            (cached_read as f64, (0.18, 0.76, 0.49)),  // green: cache read
            (cached_write as f64, (0.21, 0.52, 0.89)), // blue: cache write
            (uncached_in as f64, (0.60, 0.60, 0.59)),  // neutral: uncached input
            (output as f64, (0.57, 0.25, 0.67)),       // purple: output
            (thought as f64, (0.90, 0.65, 0.04)),      // amber: thought
        ];

        let mut x = 0.0;
        for (val, (cr_r, cr_g, cr_b)) in segs {
            if val <= 0.0 {
                continue;
            }
            let seg_w = (val / total) * wf;
            cr.set_source_rgba(cr_r, cr_g, cr_b, 0.92);
            cr.rectangle(x, 0.0, seg_w, hf);
            let _ = cr.fill();
            x += seg_w;
        }
    });

    area
}

fn make_legend_row(label: &str, count: u64, pct: f64, color_hex: &str) -> gtk::Box {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let dot = gtk::Label::new(None);
    dot.set_markup(&format!("<span foreground=\"{color_hex}\">●</span>"));

    let name_lbl = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption"])
        .build();

    let val_lbl = gtk::Label::builder()
        .label(format!("{}  ({pct:.1}%)", format_number_spaced(count)))
        .css_classes(["caption", "monospace", "dim-label"])
        .build();

    row.append(&dot);
    row.append(&name_lbl);
    row.append(&val_lbl);
    row
}

fn format_reset_hint(bucket: &QuotaBucket) -> String {
    let lower = bucket.description.to_ascii_lowercase();
    let rest_opt = lower
        .find("refreshes in ")
        .map(|pos| &bucket.description[pos + "refreshes in ".len()..])
        .or_else(|| {
            lower
                .find("refresh in ")
                .map(|pos| &bucket.description[pos + "refresh in ".len()..])
        });
    if let Some(rest_raw) = rest_opt {
        let rest = rest_raw.trim_end_matches('.');
        let ru = rest
            .replace("days", "дн.")
            .replace("day", "д.")
            .replace("hours", "ч.")
            .replace("hour", "ч.")
            .replace("minutes", "мин.")
            .replace("minute", "мин.");
        return format!("Обновится через {ru}");
    }
    if let Some(ts) = &bucket.reset_time {
        return format!("Сброс: {ts}");
    }
    bucket.description.clone()
}

pub fn quota_rgb(fraction: f64) -> (f64, f64, f64) {
    if fraction >= 0.50 {
        (0.18, 0.76, 0.49) // GNOME green
    } else if fraction >= 0.20 {
        (0.90, 0.65, 0.04) // GNOME amber
    } else {
        (0.88, 0.11, 0.14) // GNOME red
    }
}

fn apply_quota_color_class(label: &gtk::Label, fraction: f64) {
    label.remove_css_class("kpi-good");
    label.remove_css_class("kpi-warn");
    label.remove_css_class("kpi-bad");
    if fraction >= 0.50 {
        label.add_css_class("kpi-good");
    } else if fraction >= 0.20 {
        label.add_css_class("kpi-warn");
    } else {
        label.add_css_class("kpi-bad");
    }
}

fn clear_box(bx: &gtk::Box) {
    while let Some(c) = bx.first_child() {
        bx.remove(&c);
    }
}
