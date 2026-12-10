use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use super::ConnectionState;

impl ConnectionState {
    fn label(self) -> &'static str {
        match self {
            Self::Connecting => "Подключение…",
            Self::Connected => "ACP",
            Self::Error => "Ошибка ACP",
            Self::Disconnected => "Отключено",
        }
    }

    fn css_class(self) -> Option<&'static str> {
        match self {
            Self::Connecting => None,
            Self::Connected => Some("acp-status-ok"),
            Self::Error => Some("acp-status-error"),
            Self::Disconnected => Some("acp-status-off"),
        }
    }

    fn click_hint(self) -> Option<&'static str> {
        match self {
            Self::Connecting => None,
            Self::Connected => Some("Нажмите, чтобы открыть настройки агента"),
            Self::Error | Self::Disconnected => Some("Нажмите, чтобы переподключиться"),
        }
    }
}

pub(super) struct FooterWidgets {
    pub(super) container: gtk::Box,
    pub(super) spinner: adw::Spinner,
    pub(super) dot: gtk::Label,
    pub(super) status: gtk::Label,
    pub(super) status_btn: gtk::Button,
}

pub(super) fn build_footer<FStats, FExt, FPrefs>(
    on_open_preferences: FPrefs,
    on_open_stats: FStats,
    on_open_extensions: FExt,
) -> FooterWidgets
where
    FStats: Fn() + 'static,
    FExt: Fn() + 'static,
    FPrefs: Fn() + 'static,
{
    // Footer: icon shortcuts (Settings · Limits · MCP) + clickable ACP connection status
    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .css_classes(["sidebar-footer"])
        .build();

    let make_footer_icon = |icon: &str, tooltip: &str| -> gtk::Button {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .focus_on_click(false)
            .css_classes(["flat", "sidebar-footer-icon-btn"])
            .build()
    };
    let settings_btn = make_footer_icon("emblem-system-symbolic", "Настройки (Ctrl+,)");
    settings_btn.connect_clicked(move |_| on_open_preferences());
    let stats_btn = make_footer_icon(
        "power-profile-performance-symbolic",
        "Лимиты аккаунта и статистика (Ctrl+Shift+U)",
    );
    stats_btn.connect_clicked(move |_| on_open_stats());
    let ext_btn = make_footer_icon("agy-mcp-symbolic", "MCP-серверы, навыки и плагины");
    ext_btn.connect_clicked(move |_| on_open_extensions());

    let spacer = gtk::Box::builder().hexpand(true).build();

    let status_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let spinner = adw::Spinner::new();
    let dot = gtk::Label::builder()
        .label("●")
        .visible(false)
        .css_classes(["caption", "acp-status-dot"])
        .build();
    let status = gtk::Label::builder()
        .label("ACP…")
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(14)
        .css_classes(["dim-label", "caption"])
        .build();
    status_inner.append(&spinner);
    status_inner.append(&dot);
    status_inner.append(&status);
    let status_btn = gtk::Button::builder()
        .child(&status_inner)
        .focus_on_click(false)
        .css_classes(["flat", "sidebar-status-btn"])
        .build();

    container.append(&settings_btn);
    container.append(&stats_btn);
    container.append(&ext_btn);
    container.append(&spacer);
    container.append(&status_btn);

    FooterWidgets {
        container,
        spinner,
        dot,
        status,
        status_btn,
    }
}

pub(super) fn wire_footer(
    footer: &FooterWidgets,
    connection_state: &Rc<Cell<ConnectionState>>,
    on_status_clicked: &Rc<RefCell<Option<Box<dyn Fn(ConnectionState)>>>>,
) {
    let state_ref = Rc::clone(connection_state);
    let cb_ref = Rc::clone(on_status_clicked);
    footer.status_btn.connect_clicked(move |_| {
        if let Some(cb) = cb_ref.borrow().as_ref() {
            cb(state_ref.get());
        }
    });
}

/// Updates the footer ACP connection indicator (colored dot + short label + tooltip details).
pub(super) fn set_connection_state(
    footer: &FooterWidgets,
    connection_state: &Cell<ConnectionState>,
    state: ConnectionState,
    tooltip: Option<&str>,
) {
    connection_state.set(state);
    let busy = state == ConnectionState::Connecting;
    footer.spinner.set_visible(busy);
    footer.dot.set_visible(!busy);
    for cls in ["acp-status-ok", "acp-status-error", "acp-status-off"] {
        footer.dot.remove_css_class(cls);
    }
    if let Some(cls) = state.css_class() {
        footer.dot.add_css_class(cls);
    }
    footer.status.set_label(state.label());
    let hint = state.click_hint();
    let full_tip = match (tooltip, hint) {
        (Some(t), Some(h)) => Some(format!("{t}\n\n{h}")),
        (Some(t), None) => Some(t.to_string()),
        (None, Some(h)) => Some(h.to_string()),
        (None, None) => None,
    };
    footer.status_btn.set_tooltip_text(full_tip.as_deref());
}
