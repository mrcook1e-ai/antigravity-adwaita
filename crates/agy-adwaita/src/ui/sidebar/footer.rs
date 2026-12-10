use std::cell::Cell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use super::{ConnectionState, SidebarEvent, SidebarEventHandler, emit_sidebar_event};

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
    pub(super) settings_btn: gtk::Button,
    pub(super) stats_btn: gtk::Button,
    pub(super) ext_btn: gtk::Button,
    pub(super) spinner: adw::Spinner,
    pub(super) dot: gtk::Label,
    pub(super) status: gtk::Label,
    pub(super) status_btn: gtk::Button,
}

pub(super) fn build_footer() -> FooterWidgets {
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
    let stats_btn = make_footer_icon(
        "power-profile-performance-symbolic",
        "Лимиты аккаунта и статистика (Ctrl+Shift+U)",
    );
    let ext_btn = make_footer_icon("agy-mcp-symbolic", "MCP-серверы, навыки и плагины");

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
        settings_btn,
        stats_btn,
        ext_btn,
        spinner,
        dot,
        status,
        status_btn,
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

    let state_ref = Rc::clone(connection_state);
    let eh_status = Rc::clone(event_handler);
    footer.status_btn.connect_clicked(move |_| {
        emit_sidebar_event(&eh_status, SidebarEvent::StatusClicked(state_ref.get()));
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
