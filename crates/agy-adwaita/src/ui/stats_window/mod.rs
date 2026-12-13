use std::cell::RefCell;
use std::rc::Rc;

use agy_acp::{AccountInfo, QuotaSnapshot};
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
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
    pub quota: Option<QuotaSnapshot>,
    pub quota_loading: bool,
    pub quota_error: Option<String>,
    pub run_stats: LifetimeStats,
    pub lifetime_stats: LifetimeStats,
    pub active_context: Option<(u64, u64)>,
    pub sessions: Vec<SessionSummaryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QuotasFingerprint {
    loading: bool,
    error: Option<String>,
    groups: Option<Vec<(String, String, Vec<(String, String, String, String, u64, Option<String>)>)>>,
}

impl QuotasFingerprint {
    fn from_data(data: &StatsDashboardData) -> Self {
        Self {
            loading: data.quota_loading,
            error: data.quota_error.clone(),
            groups: data.quota.as_ref().map(|q| {
                q.groups
                    .iter()
                    .map(|g| {
                        let buckets = g
                            .buckets
                            .iter()
                            .map(|b| {
                                (
                                    b.id.clone(),
                                    b.name.clone(),
                                    b.description.clone(),
                                    b.window.clone(),
                                    b.remaining_fraction.to_bits(),
                                    b.reset_time.clone(),
                                )
                            })
                            .collect();
                        (g.name.clone(), g.description.clone(), buckets)
                    })
                    .collect()
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BreakdownFingerprint {
    show_lifetime: bool,
    stats: (u64, u64, u64, u64, u64, u64, u64),
    active_context: Option<(u64, u64)>,
}

impl BreakdownFingerprint {
    fn from_data(data: &StatsDashboardData, show_lifetime: bool) -> Self {
        let s = if show_lifetime {
            &data.lifetime_stats
        } else {
            &data.run_stats
        };
        Self {
            show_lifetime,
            stats: (
                s.turns,
                s.input_tokens,
                s.cached_read_tokens,
                s.cached_write_tokens,
                s.output_tokens,
                s.thought_tokens,
                s.total_tokens,
            ),
            active_context: data.active_context,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionsFingerprint(Vec<(String, u64, u64, u64, u64)>);

impl SessionsFingerprint {
    fn from_data(data: &StatsDashboardData) -> Self {
        Self(
            data.sessions
                .iter()
                .map(|s| {
                    (
                        s.title.clone(),
                        s.usage.cumulative_input,
                        s.usage.cumulative_cached_read,
                        s.usage.context_used,
                        s.usage.context_size,
                    )
                })
                .collect(),
        )
    }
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
    last_quotas_fp: Rc<RefCell<Option<QuotasFingerprint>>>,
    last_breakdown_fp: Rc<RefCell<Option<BreakdownFingerprint>>>,
    last_sessions_fp: Rc<RefCell<Option<SessionsFingerprint>>>,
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
        let window_title = i18n::t("shell.stats.title");
        let window = adw::Window::builder()
            .application(app)
            .title(window_title)
            .default_width(580)
            .default_height(660)
            .width_request(380)
            .height_request(420)
            .hide_on_close(true)
            .build();

        let header = adw::HeaderBar::new();

        let title_widget = adw::WindowTitle::new(window_title, "");
        header.set_title_widget(Some(&title_widget));

        let refresh_spinner = adw::Spinner::new();
        refresh_spinner.set_visible(false);

        let refresh_btn = gtk::Button::builder()
            .icon_name("agy-refresh-symbolic")
            .tooltip_text(i18n::t("shell.stats.refresh_tooltip"))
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
            .tooltip_text(i18n::t("shell.stats.info_tooltip"))
            .visible(false)
            .css_classes(["flat"])
            .build();

        let prefs_btn = gtk::Button::builder()
            .icon_name("agy-settings-symbolic")
            .tooltip_text(i18n::t("shell.stats.prefs_tooltip"))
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
        let btn_run = gtk::ToggleButton::with_label(i18n::t("shell.stats.scope.run"));
        let btn_all = gtk::ToggleButton::with_label(i18n::t("shell.stats.scope.all_time"));
        btn_all.set_group(Some(&btn_run));
        btn_all.set_active(true);
        scope_box.append(&btn_run);
        scope_box.append(&btn_all);

        let reset_btn = gtk::Button::builder()
            .icon_name("agy-trash-symbolic")
            .tooltip_text(i18n::t("shell.stats.reset_tooltip"))
            .css_classes(["flat"])
            .build();
        reset_btn.connect_clicked(move |_| on_reset_lifetime());

        breakdown_suffix.append(&scope_box);
        breakdown_suffix.append(&reset_btn);

        let breakdown_title = gtk::glib::markup_escape_text(i18n::t("shell.stats.breakdown.title"));
        let breakdown_group = adw::PreferencesGroup::builder()
            .title(breakdown_title.as_str())
            .header_suffix(&breakdown_suffix)
            .build();
        body.append(&breakdown_group);

        // 3. Per-session usage
        let sessions_title = gtk::glib::markup_escape_text(i18n::t("shell.stats.sessions.title"));
        let sessions_group = adw::PreferencesGroup::builder()
            .title(sessions_title.as_str())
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
            last_quotas_fp: Rc::new(RefCell::new(None)),
            last_breakdown_fp: Rc::new(RefCell::new(None)),
            last_sessions_fp: Rc::new(RefCell::new(None)),
        };

        // Wire Run / All Time toggle
        let this_ref = this.clone();
        btn_all.connect_toggled(move |btn| {
            let show_all = btn.is_active();
            *this_ref.show_lifetime.borrow_mut() = show_all;
            let snapshot = this_ref.last_data.borrow().clone();
            this_ref.render_breakdown_if_changed(&snapshot, show_all);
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

    fn render_breakdown_if_changed(&self, data: &StatsDashboardData, show_lifetime: bool) {
        let fp = BreakdownFingerprint::from_data(data, show_lifetime);
        if self.last_breakdown_fp.borrow().as_ref() != Some(&fp) {
            breakdown_card::render_breakdown(
                &self.breakdown_group,
                &self.breakdown_rows,
                data,
                show_lifetime,
            );
            *self.last_breakdown_fp.borrow_mut() = Some(fp);
        }
    }

    fn render_body(&self) {
        let data = self.last_data.borrow().clone();
        let show_lifetime = *self.show_lifetime.borrow();

        let q_fp = QuotasFingerprint::from_data(&data);
        if self.last_quotas_fp.borrow().as_ref() != Some(&q_fp) {
            quotas_card::render_quotas(&self.quotas_box, &data);
            *self.last_quotas_fp.borrow_mut() = Some(q_fp);
        }

        self.render_breakdown_if_changed(&data, show_lifetime);

        let s_fp = SessionsFingerprint::from_data(&data);
        if self.last_sessions_fp.borrow().as_ref() != Some(&s_fp) {
            sessions_card::render_sessions(&self.sessions_group, &self.sessions_rows, &data);
            *self.last_sessions_fp.borrow_mut() = Some(s_fp);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use agy_acp::{AccountInfo, QuotaBucket, QuotaGroup, QuotaSnapshot};

    use crate::state::{LifetimeStats, SessionSummaryItem};

    use super::{
        BreakdownFingerprint, QuotasFingerprint, SessionsFingerprint, StatsDashboardData,
    };

    #[test]
    fn fingerprints_ignore_non_body_fields_and_isolate_card_changes() {
        let mut session =
            SessionSummaryItem::new("s1".into(), PathBuf::from("/tmp"), None, Vec::new());
        session.title = "Chat 1".into();

        let mut a = StatsDashboardData {
            quota_loading: false,
            quota_error: None,
            quota: Some(QuotaSnapshot {
                description: String::new(),
                groups: vec![QuotaGroup {
                    name: "Gemini".into(),
                    description: String::new(),
                    buckets: vec![QuotaBucket {
                        id: "5h".into(),
                        name: "5h".into(),
                        description: String::new(),
                        window: "5h".into(),
                        remaining_fraction: 0.8,
                        reset_time: None,
                    }],
                }],
                account: AccountInfo::default(),
                fetched_at_unix: 0,
            }),
            lifetime_stats: LifetimeStats {
                turns: 3,
                total_tokens: 1500,
                ..Default::default()
            },
            active_context: Some((500, 100_000)),
            sessions: vec![session],
            ..Default::default()
        };

        let mut b = a.clone();
        b.account.email = Some("other@example.com".into());

        // Non-rendered metadata changes must leave all 3 body fingerprints identical.
        assert_eq!(QuotasFingerprint::from_data(&a), QuotasFingerprint::from_data(&b));
        assert_eq!(
            BreakdownFingerprint::from_data(&a, true),
            BreakdownFingerprint::from_data(&b, true)
        );
        assert_eq!(
            SessionsFingerprint::from_data(&a),
            SessionsFingerprint::from_data(&b)
        );

        // Streaming UsageUpdate changes breakdown/sessions without invalidating quotas.
        a.lifetime_stats.total_tokens = 2100;
        assert_eq!(QuotasFingerprint::from_data(&a), QuotasFingerprint::from_data(&b));
        assert_ne!(
            BreakdownFingerprint::from_data(&a, true),
            BreakdownFingerprint::from_data(&b, true)
        );
        assert_eq!(
            SessionsFingerprint::from_data(&a),
            SessionsFingerprint::from_data(&b)
        );
    }
}
