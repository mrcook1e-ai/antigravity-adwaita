use std::cell::{Cell, RefCell};
use std::rc::Rc;

use agy_acp::{AccountInfo, QuotaSnapshot};
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;

use super::{
    ConnectionState, SidebarAccountData, SidebarEvent, SidebarEventHandler, emit_sidebar_event,
};

impl ConnectionState {
    fn status_label(self) -> &'static str {
        match self {
            Self::Connecting => i18n::t("shell.sidebar.conn.connecting"),
            Self::Connected => i18n::t("shell.sidebar.conn.connected"),
            Self::Error => i18n::t("shell.sidebar.conn.error"),
            Self::Disconnected => i18n::t("shell.sidebar.conn.disconnected"),
        }
    }

    fn dot_css_class(self) -> Option<&'static str> {
        match self {
            Self::Connecting => None,
            Self::Connected => Some("acp-status-ok"),
            Self::Error => Some("acp-status-error"),
            Self::Disconnected => Some("acp-status-off"),
        }
    }

    fn badge_css_class(self) -> Option<&'static str> {
        match self {
            Self::Connecting => None,
            Self::Connected => Some("acp-badge-ok"),
            Self::Error => Some("acp-badge-error"),
            Self::Disconnected => Some("acp-badge-off"),
        }
    }
}

pub(super) struct FooterWidgets {
    pub(super) container: gtk::Box,
    pub(super) account_btn: gtk::MenuButton,
    pub(super) avatar_stack: gtk::Stack,
    pub(super) avatar_initials: gtk::Label,
    pub(super) avatar_status_badge: gtk::Box,
    pub(super) account_title: gtk::Label,
    pub(super) spinner: adw::Spinner,
    pub(super) status_label: gtk::Label,
    pub(super) popover: gtk::Popover,
    pub(super) popover_body: gtk::Box,
    pub(super) settings_btn: gtk::Button,
    pub(super) ext_btn: gtk::Button,
    pub(super) stats_btn: gtk::Button,
    pub(super) quota_label: gtk::Label,
    pub(super) account_data: Rc<RefCell<SidebarAccountData>>,
    pub(super) connection_tooltip: Rc<RefCell<Option<String>>>,
}

pub(super) fn build_footer() -> FooterWidgets {
    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes(["sidebar-footer"])
        .build();

    // 1. Account tile pinned strictly to the left sidebar grid:
    //    [Avatar + corner status dot]  [Name/Tier + calm status]  [subtle chevron]
    let account_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(9)
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();

    let avatar_icon = gtk::Image::builder()
        .icon_name("agy-user-symbolic")
        .pixel_size(15)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();

    let avatar_initials = gtk::Label::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .css_classes(["sidebar-avatar-initials"])
        .build();

    let avatar_stack = gtk::Stack::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    avatar_stack.add_named(&avatar_icon, Some("icon"));
    avatar_stack.add_named(&avatar_initials, Some("initials"));
    avatar_stack.set_visible_child_name("icon");

    let avatar_circle = adw::Bin::builder()
        .width_request(30)
        .height_request(30)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .child(&avatar_stack)
        .css_classes(["account-avatar-circle"])
        .build();

    let avatar_status_badge = gtk::Box::builder()
        .width_request(10)
        .height_request(10)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .hexpand(false)
        .vexpand(false)
        .visible(false)
        .css_classes(["sidebar-avatar-status"])
        .build();

    let avatar_overlay = gtk::Overlay::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .child(&avatar_circle)
        .build();
    avatar_overlay.add_overlay(&avatar_status_badge);

    let text_col = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();

    let account_title = gtk::Label::builder()
        .label("Google Antigravity")
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .hexpand(true)
        .width_chars(0)
        .single_line_mode(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["sidebar-account-title"])
        .build();

    let status_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(5)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .build();

    let spinner = adw::Spinner::new();
    let status_label = gtk::Label::builder()
        .label(i18n::t("shell.sidebar.conn.connecting"))
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .width_chars(0)
        .single_line_mode(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    status_row.append(&spinner);
    status_row.append(&status_label);

    text_col.append(&account_title);
    text_col.append(&status_row);

    let chevron = gtk::Image::builder()
        .icon_name("agy-chevron-down-symbolic")
        .pixel_size(13)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .css_classes(["sidebar-account-chevron"])
        .build();

    account_row.append(&avatar_overlay);
    account_row.append(&text_col);
    account_row.append(&chevron);

    let popover_body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .width_request(238)
        .css_classes(["sidebar-account-popover-body"])
        .build();

    let popover = gtk::Popover::builder()
        .position(gtk::PositionType::Top)
        .has_arrow(false)
        .child(&popover_body)
        .css_classes(["sidebar-account-popover"])
        .build();

    let account_btn = gtk::MenuButton::builder()
        .child(&account_row)
        .popover(&popover)
        .has_frame(false)
        .focus_on_click(false)
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .tooltip_text(i18n::t("shell.sidebar.account_tooltip"))
        .css_classes(["flat", "sidebar-account-btn"])
        .build();

    // 2. Slim bottom utility row with zero duplicate actions:
    //    Left: [Settings] [MCP/Skills]    Right: unified clickable Limits button [⏱ 74%]
    let actions_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();

    let make_footer_icon = |icon: &str, tooltip: &str| -> gtk::Button {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .focus_on_click(false)
            .css_classes(["flat", "sidebar-footer-icon-btn"])
            .build()
    };
    let settings_btn = make_footer_icon(
        "agy-settings-symbolic",
        i18n::t("shell.sidebar.settings_tooltip"),
    );
    let ext_btn = make_footer_icon(
        "agy-mcp-symbolic",
        i18n::t("shell.sidebar.extensions_tooltip"),
    );

    let spacer = gtk::Box::builder().hexpand(true).build();

    let stats_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(5)
        .valign(gtk::Align::Center)
        .build();
    let stats_icon = gtk::Image::builder()
        .icon_name("agy-gauge-symbolic")
        .pixel_size(15)
        .build();
    let quota_label = gtk::Label::builder()
        .width_chars(0)
        .single_line_mode(true)
        .visible(false)
        .css_classes(["caption", "numeric"])
        .build();
    stats_inner.append(&stats_icon);
    stats_inner.append(&quota_label);

    let stats_btn = gtk::Button::builder()
        .child(&stats_inner)
        .tooltip_text(i18n::t("shell.sidebar.quotas_stats_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat", "sidebar-quota-btn"])
        .build();

    actions_row.append(&settings_btn);
    actions_row.append(&ext_btn);
    actions_row.append(&spacer);
    actions_row.append(&stats_btn);

    container.append(&account_btn);
    container.append(&actions_row);

    FooterWidgets {
        container,
        account_btn,
        avatar_stack,
        avatar_initials,
        avatar_status_badge,
        account_title,
        spinner,
        status_label,
        popover,
        popover_body,
        settings_btn,
        ext_btn,
        stats_btn,
        quota_label,
        account_data: Rc::new(RefCell::new(SidebarAccountData::default())),
        connection_tooltip: Rc::new(RefCell::new(None)),
    }
}

pub(super) fn wire_footer(
    footer: &FooterWidgets,
    connection_state: &Rc<Cell<ConnectionState>>,
    event_handler: &SidebarEventHandler,
) {
    let eh_prefs = Rc::clone(event_handler);
    footer.settings_btn.connect_clicked(move |_| {
        emit_sidebar_event(&eh_prefs, SidebarEvent::OpenPreferences);
    });

    let eh_stats = Rc::clone(event_handler);
    footer.stats_btn.connect_clicked(move |_| {
        emit_sidebar_event(&eh_stats, SidebarEvent::OpenStats);
    });

    let eh_ext = Rc::clone(event_handler);
    footer.ext_btn.connect_clicked(move |_| {
        emit_sidebar_event(&eh_ext, SidebarEvent::OpenExtensions);
    });

    // Rebuild the account popover lazily right before showing (zero churn during streaming).
    let body = footer.popover_body.clone();
    let pop = footer.popover.clone();
    let data_ref = Rc::clone(&footer.account_data);
    let tip_ref = Rc::clone(&footer.connection_tooltip);
    let state_ref = Rc::clone(connection_state);
    let eh_pop = Rc::clone(event_handler);
    footer.popover.connect_show(move |_| {
        let data = data_ref.borrow().clone();
        let tip = tip_ref.borrow().clone();
        rebuild_account_popover(&body, &pop, &data, state_ref.get(), tip.as_deref(), &eh_pop);
    });
}

/// Updates the footer ACP connection indicator (avatar corner badge + short status + tooltip).
pub(super) fn set_connection_state(
    footer: &FooterWidgets,
    connection_state: &Cell<ConnectionState>,
    state: ConnectionState,
    tooltip: Option<&str>,
) {
    connection_state.set(state);
    *footer.connection_tooltip.borrow_mut() = tooltip.map(str::to_string);
    refresh_account_strip(footer, state);
}

/// Updates the sidebar account tile and bottom Limits indicator.
pub(super) fn set_account_data(
    footer: &FooterWidgets,
    connection_state: &Cell<ConnectionState>,
    data: SidebarAccountData,
) {
    *footer.account_data.borrow_mut() = data;
    refresh_account_strip(footer, connection_state.get());
}

fn refresh_account_strip(footer: &FooterWidgets, state: ConnectionState) {
    let data = footer.account_data.borrow();
    let (primary, secondary, initials) = account_display_parts(&data.account);

    footer.account_title.set_label(&primary);

    if let Some(init) = initials {
        footer.avatar_initials.set_label(&init);
        footer.avatar_stack.set_visible_child_name("initials");
    } else {
        footer.avatar_stack.set_visible_child_name("icon");
    }

    let busy = state == ConnectionState::Connecting;
    footer.spinner.set_visible(busy);
    footer.avatar_status_badge.set_visible(!busy);
    for cls in ["acp-badge-ok", "acp-badge-error", "acp-badge-off"] {
        footer.avatar_status_badge.remove_css_class(cls);
    }

    let status_text: String = if busy {
        state.status_label().to_string()
    } else if data.auth_required {
        footer.avatar_status_badge.add_css_class("acp-badge-off");
        i18n::t("shell.sidebar.sign_in_required").to_string()
    } else {
        if let Some(cls) = state.badge_css_class() {
            footer.avatar_status_badge.add_css_class(cls);
        }
        match state {
            ConnectionState::Connected => secondary
                .unwrap_or_else(|| i18n::t("shell.sidebar.conn.connected").to_string()),
            _ => state.status_label().to_string(),
        }
    };
    footer.status_label.set_label(&status_text);

    // Rich hover tooltip on the account button
    let mut tip_lines = vec![primary];
    if let Some(email) = data.account.email.as_deref() {
        if !tip_lines[0].eq_ignore_ascii_case(email) {
            tip_lines.push(email.to_string());
        }
    }
    if let Some(tier) = data.account.tier_name.as_deref() {
        if !tip_lines.iter().any(|l| l == tier) {
            tip_lines.push(tier.to_string());
        }
    }
    let conn_tip = footer.connection_tooltip.borrow();
    if let Some(ct) = conn_tip.as_deref().filter(|s| !s.is_empty()) {
        tip_lines.push(ct.to_string());
    } else if !data.connection_summary.is_empty() {
        tip_lines.push(data.connection_summary.clone());
    }
    footer
        .account_btn
        .set_tooltip_text(Some(&tip_lines.join("\n")));

    update_quota_button(footer, data.quota.as_ref());
}

fn compute_min_quota_fraction(quota: Option<&QuotaSnapshot>) -> Option<f64> {
    quota.and_then(|q| {
        q.groups
            .iter()
            .filter_map(|g| g.five_hour().or_else(|| g.buckets.first()))
            .map(|b| b.remaining_fraction.clamp(0.0, 1.0))
            .reduce(f64::min)
    })
}

fn resolve_connection_detail<'a>(
    state: ConnectionState,
    connection_summary: &'a str,
    connection_tooltip: Option<&'a str>,
) -> Option<&'a str> {
    let tip = connection_tooltip.map(str::trim).filter(|s| !s.is_empty());
    let summary = {
        let s = connection_summary.trim();
        if s.is_empty() { None } else { Some(s) }
    };
    if state != ConnectionState::Connected {
        tip.or(summary)
    } else {
        summary.or(tip)
    }
}

fn update_quota_button(footer: &FooterWidgets, quota: Option<&QuotaSnapshot>) {
    for cls in ["kpi-warn", "kpi-bad"] {
        footer.stats_btn.remove_css_class(cls);
    }

    let min_frac = compute_min_quota_fraction(quota);

    let Some(min_frac) = min_frac else {
        footer.quota_label.set_visible(false);
        footer
            .stats_btn
            .set_tooltip_text(Some(i18n::t("shell.sidebar.quotas_stats_tooltip")));
        return;
    };

    if min_frac < 0.20 {
        footer.stats_btn.add_css_class("kpi-bad");
    } else if min_frac < 0.50 {
        footer.stats_btn.add_css_class("kpi-warn");
    }

    footer
        .quota_label
        .set_label(&format!("{:.0}%", min_frac * 100.0));
    footer.quota_label.set_visible(true);

    let mut lines = Vec::new();
    if let Some(q) = quota {
        for g in &q.groups {
            let mut parts = Vec::new();
            if let Some(b5) = g.five_hour() {
                parts.push(i18n::tf(
                    "shell.sidebar.quota_5h_short",
                    &[("pct", &format!("{:.0}", b5.remaining_percent()))],
                ));
            }
            if let Some(bw) = g.weekly() {
                parts.push(i18n::tf(
                    "shell.sidebar.quota_weekly_short",
                    &[("pct", &format!("{:.0}", bw.remaining_percent()))],
                ));
            }
            if parts.is_empty()
                && let Some(first) = g.buckets.first()
            {
                parts.push(format!("{} {:.0}%", first.name, first.remaining_percent()));
            }
            if !parts.is_empty() {
                lines.push(format!("{}: {}", g.name, parts.join(" · ")));
            }
        }
    }
    if !lines.is_empty() {
        lines.push(i18n::t("shell.sidebar.quotas_stats_tooltip").to_string());
        footer.stats_btn.set_tooltip_text(Some(&lines.join("\n")));
    } else {
        footer
            .stats_btn
            .set_tooltip_text(Some(i18n::t("shell.sidebar.quotas_stats_tooltip")));
    }
}

fn rebuild_account_popover(
    body: &gtk::Box,
    popover: &gtk::Popover,
    data: &SidebarAccountData,
    state: ConnectionState,
    connection_tooltip: Option<&str>,
    event_handler: &SidebarEventHandler,
) {
    while let Some(c) = body.first_child() {
        body.remove(&c);
    }

    let (primary, _, _) = account_display_parts(&data.account);

    // Compact identity & connection summary block
    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(6)
        .margin_start(8)
        .margin_end(8)
        .build();

    let title_lbl = gtk::Label::builder()
        .label(&primary)
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(28)
        .css_classes(["heading"])
        .build();
    header.append(&title_lbl);

    if let Some(email) = data.account.email.as_deref() {
        if !email.eq_ignore_ascii_case(&primary) {
            header.append(
                &gtk::Label::builder()
                    .label(email)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(30)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
    }

    let show_tier_pill = data
        .account
        .tier_name
        .as_deref()
        .is_some_and(|t| !t.eq_ignore_ascii_case(&primary));
    let has_credits = data
        .account
        .credits_label
        .as_deref()
        .is_some_and(|c| !c.is_empty());

    if show_tier_pill || has_credits {
        let pills = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .margin_top(2)
            .build();
        if show_tier_pill {
            if let Some(tier) = data.account.tier_name.as_deref() {
                pills.append(
                    &gtk::Label::builder()
                        .label(tier)
                        .css_classes(["caption", "account-tier-pill"])
                        .build(),
                );
            }
        }
        if let Some(credits) = data.account.credits_label.as_deref().filter(|c| !c.is_empty()) {
            pills.append(
                &gtk::Label::builder()
                    .label(credits)
                    .css_classes(["caption", "account-credits-pill"])
                    .build(),
            );
        }
        header.append(&pills);
    }

    let status_line = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(5)
        .margin_top(3)
        .valign(gtk::Align::Center)
        .build();
    let dot_cls = if data.auth_required {
        "acp-status-off"
    } else {
        state.dot_css_class().unwrap_or("acp-status-off")
    };
    let status_text = if data.auth_required {
        i18n::t("shell.sidebar.auth_required")
    } else {
        state.status_label()
    };
    status_line.append(
        &gtk::Label::builder()
            .label("●")
            .css_classes(["caption", "acp-status-dot", dot_cls])
            .build(),
    );
    status_line.append(
        &gtk::Label::builder()
            .label(status_text)
            .halign(gtk::Align::Start)
            .css_classes(["caption"])
            .build(),
    );
    header.append(&status_line);

    let conn_detail = resolve_connection_detail(state, &data.connection_summary, connection_tooltip);
    if let Some(detail) = conn_detail {
        for part in detail.split(" · ").map(str::trim).filter(|s| !s.is_empty()) {
            header.append(
                &gtk::Label::builder()
                    .label(part)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .single_line_mode(true)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .max_width_chars(32)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
    }

    body.append(&header);
    body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let add_action = |parent: &gtk::Box,
                      icon: Option<&str>,
                      label: &str,
                      tooltip: Option<&str>,
                      extra_class: Option<&str>,
                      ev: SidebarEvent| {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        if let Some(ic) = icon {
            row.append(
                &gtk::Image::builder()
                    .icon_name(ic)
                    .pixel_size(14)
                    .build(),
            );
        }
        row.append(
            &gtk::Label::builder()
                .label(label)
                .halign(gtk::Align::Start)
                .hexpand(true)
                .width_chars(0)
                .single_line_mode(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        let btn = gtk::Button::builder()
            .child(&row)
            .focus_on_click(false)
            .css_classes(["flat", "sidebar-popover-item"])
            .build();
        if let Some(cls) = extra_class {
            btn.add_css_class(cls);
        }
        if let Some(tip) = tooltip {
            btn.set_tooltip_text(Some(tip));
        }
        let pop_ref = popover.clone();
        let eh = Rc::clone(event_handler);
        btn.connect_clicked(move |_| {
            pop_ref.popdown();
            emit_sidebar_event(&eh, ev.clone());
        });
        parent.append(&btn);
    };

    add_action(
        body,
        Some("agy-gauge-symbolic"),
        i18n::t("shell.sidebar.quotas_stats"),
        None,
        None,
        SidebarEvent::OpenStats,
    );
    add_action(
        body,
        Some("agy-settings-symbolic"),
        i18n::t("shell.sidebar.connection_settings"),
        None,
        None,
        SidebarEvent::OpenPreferences,
    );
    add_action(
        body,
        Some("agy-refresh-symbolic"),
        i18n::t("shell.sidebar.reconnect_acp"),
        None,
        None,
        SidebarEvent::Reconnect,
    );

    // Collapsible auth/account switcher (auto-expanded only when auth is actually required)
    if !data.auth_methods.is_empty() {
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        if data.auth_methods.len() == 1 {
            let method = &data.auth_methods[0];
            let label = if data.auth_required {
                i18n::tf("shell.sidebar.sign_in_with", &[("method", &method.name)])
            } else {
                i18n::t("shell.sidebar.switch_account_ellipsis").to_string()
            };
            let tip = method.description.as_deref().filter(|d| !d.is_empty());
            add_action(
                body,
                Some("agy-user-symbolic"),
                &label,
                tip,
                None,
                SidebarEvent::Authenticate(method.id.clone()),
            );
        } else {
            let expanded_initially = data.auth_required;
            let toggle_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .build();
            toggle_row.append(
                &gtk::Image::builder()
                    .icon_name("agy-user-symbolic")
                    .pixel_size(14)
                    .build(),
            );
            toggle_row.append(
                &gtk::Label::builder()
                    .label(if data.auth_required {
                        i18n::t("shell.sidebar.sign_in")
                    } else {
                        i18n::t("shell.sidebar.switch_account")
                    })
                    .halign(gtk::Align::Start)
                    .hexpand(true)
                    .width_chars(0)
                    .single_line_mode(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            let chev = gtk::Image::builder()
                .icon_name(if expanded_initially {
                    "agy-chevron-down-symbolic"
                } else {
                    "agy-chevron-right-symbolic"
                })
                .pixel_size(12)
                .css_classes(["dim-label"])
                .build();
            toggle_row.append(&chev);

            let toggle_btn = gtk::Button::builder()
                .child(&toggle_row)
                .focus_on_click(false)
                .css_classes(["flat", "sidebar-popover-item"])
                .build();

            let methods_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .build();
            for method in &data.auth_methods {
                let tip = method.description.as_deref().filter(|d| !d.is_empty());
                add_action(
                    &methods_box,
                    None,
                    &method.name,
                    tip,
                    Some("sidebar-popover-subitem"),
                    SidebarEvent::Authenticate(method.id.clone()),
                );
            }

            let revealer = gtk::Revealer::builder()
                .transition_type(gtk::RevealerTransitionType::SlideDown)
                .transition_duration(120)
                .reveal_child(expanded_initially)
                .child(&methods_box)
                .build();

            let rev_c = revealer.clone();
            let chev_c = chev.clone();
            toggle_btn.connect_clicked(move |_| {
                let next = !rev_c.reveals_child();
                rev_c.set_reveal_child(next);
                chev_c.set_icon_name(Some(if next {
                    "agy-chevron-down-symbolic"
                } else {
                    "agy-chevron-right-symbolic"
                }));
            });

            body.append(&toggle_btn);
            body.append(&revealer);
        }
    }
}

fn account_display_parts(account: &AccountInfo) -> (String, Option<String>, Option<String>) {
    if let Some(name) = account
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let secondary = account
            .tier_name
            .as_deref()
            .or(account.email.as_deref().filter(|e| !e.eq_ignore_ascii_case(name)))
            .map(str::to_string);
        let initials = extract_initials(name);
        return (name.to_string(), secondary, initials);
    }
    if let Some(email) = account
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let secondary = account.tier_name.clone();
        let initials = email
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().to_string());
        return (email.to_string(), secondary, initials);
    }
    if let Some(tier) = account
        .tier_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let secondary = account.credits_label.clone();
        return (tier.to_string(), secondary, None);
    }
    ("Google Antigravity".to_string(), None, None)
}

fn extract_initials(name: &str) -> Option<String> {
    let mut chars = Vec::with_capacity(2);
    for word in name.split_whitespace().take(2) {
        if let Some(c) = word.chars().find(|c| c.is_alphanumeric()) {
            chars.push(c.to_uppercase().to_string());
        }
    }
    if chars.is_empty() {
        None
    } else {
        Some(chars.concat())
    }
}

#[cfg(test)]
mod tests {
    use agy_acp::{AccountInfo, QuotaBucket, QuotaGroup, QuotaSnapshot};

    use super::{
        ConnectionState, account_display_parts, compute_min_quota_fraction, extract_initials,
        resolve_connection_detail,
    };

    #[test]
    fn tier_only_account_omits_redundant_prefix_and_uses_icon_avatar() {
        let info = AccountInfo {
            tier_name: Some("Google AI Ultra".into()),
            ..Default::default()
        };
        let (title, sub, initials) = account_display_parts(&info);
        assert_eq!(title, "Google AI Ultra");
        assert_eq!(sub, None);
        assert_eq!(initials, None);
    }

    #[test]
    fn named_account_extracts_initials_and_tier_subtitle() {
        let info = AccountInfo {
            display_name: Some("Alice Smith".into()),
            email: Some("alice@example.com".into()),
            tier_name: Some("Google AI Pro".into()),
            ..Default::default()
        };
        let (title, sub, initials) = account_display_parts(&info);
        assert_eq!(title, "Alice Smith");
        assert_eq!(sub.as_deref(), Some("Google AI Pro"));
        assert_eq!(initials.as_deref(), Some("AS"));
        assert_eq!(extract_initials("mrcook1e").as_deref(), Some("M"));
    }

    #[test]
    fn quota_button_falls_back_to_first_bucket_when_five_hour_is_missing() {
        let snap = QuotaSnapshot {
            description: String::new(),
            groups: vec![
                QuotaGroup {
                    name: "Weekly-only".into(),
                    description: String::new(),
                    buckets: vec![QuotaBucket {
                        id: "weekly".into(),
                        name: "Weekly".into(),
                        description: String::new(),
                        window: "7d".into(),
                        remaining_fraction: 0.42,
                        reset_time: None,
                    }],
                },
                QuotaGroup {
                    name: "FiveHour".into(),
                    description: String::new(),
                    buckets: vec![QuotaBucket {
                        id: "5h".into(),
                        name: "5h".into(),
                        description: String::new(),
                        window: "5h".into(),
                        remaining_fraction: 0.75,
                        reset_time: None,
                    }],
                },
            ],
            account: AccountInfo::default(),
            fetched_at_unix: 0,
        };
        let min_frac = compute_min_quota_fraction(Some(&snap));
        assert_eq!(min_frac, Some(0.42));
        assert_eq!(compute_min_quota_fraction(None), None);
    }

    #[test]
    fn disconnected_states_prioritize_connection_tooltip_over_stale_summary() {
        let stale = "gemini-2.5-pro · Direct";
        let err_reason = "ACP process exited (status 1)";

        for state in [
            ConnectionState::Connecting,
            ConnectionState::Error,
            ConnectionState::Disconnected,
        ] {
            assert_eq!(
                resolve_connection_detail(state, stale, Some(err_reason)),
                Some(err_reason)
            );
            assert_eq!(
                resolve_connection_detail(state, stale, Some("  ")),
                Some(stale)
            );
        }

        assert_eq!(
            resolve_connection_detail(ConnectionState::Connected, stale, Some("Connected")),
            Some(stale)
        );
        assert_eq!(
            resolve_connection_detail(ConnectionState::Connected, "", Some("Connected")),
            Some("Connected")
        );
    }
}
