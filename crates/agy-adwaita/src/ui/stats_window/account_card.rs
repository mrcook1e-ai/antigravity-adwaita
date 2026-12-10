use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use super::helpers::clear_box;
use super::StatsDashboardData;
use crate::state::format_relative_delta;

pub(super) fn render_account_card(
    account_box: &gtk::Box,
    data: &StatsDashboardData,
    on_authenticate: &Rc<dyn Fn(String)>,
    on_open_preferences: &Rc<dyn Fn()>,
) {
    clear_box(account_box);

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
            let auth_cb = Rc::clone(on_authenticate);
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
    let prefs_cb = Rc::clone(on_open_preferences);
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

    account_box.append(&card);
}
