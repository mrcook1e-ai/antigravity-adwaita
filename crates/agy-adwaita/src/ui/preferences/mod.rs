mod agent_page;
mod extensions_page;
mod helpers;
mod interface_page;
mod network_page;
mod system_page;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
use crate::state::{AgyCliSettings, AppSettings, ColorSchemePref};

use self::agent_page::build_agent_page;
use self::extensions_page::build_extensions_page;
use self::helpers::PreferencesContext;
use self::interface_page::build_interface_page;
use self::network_page::build_network_page;
use self::system_page::build_system_page;

/// Applies a [`ColorSchemePref`] live to the Libadwaita [`adw::StyleManager`].
pub fn apply_color_scheme(pref: ColorSchemePref) {
    let scheme = match pref {
        ColorSchemePref::System => adw::ColorScheme::Default,
        ColorSchemePref::Light => adw::ColorScheme::ForceLight,
        ColorSchemePref::Dark => adw::ColorScheme::ForceDark,
    };
    adw::StyleManager::default().set_color_scheme(scheme);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferencesPageTarget {
    Agent,
    Extensions,
}

pub struct PreferencesCallbacks {
    pub on_apply_connection: Box<dyn Fn(AppSettings, AgyCliSettings)>,
    pub on_live_settings_changed: Box<dyn Fn(AppSettings)>,
    pub on_restore_hidden_sessions: Box<dyn Fn() -> usize>,
    pub on_open_file: Box<dyn Fn(PathBuf)>,
    pub on_preview_file: Box<dyn Fn(PathBuf)>,
    pub on_toggle_mcp_cli: Box<dyn Fn(String, bool)>,
    pub on_toggle_plugin_cli: Box<dyn Fn(String, bool)>,
    pub on_customizations_changed: Box<dyn Fn()>,
    pub on_check_updates: Box<dyn Fn()>,
    pub on_open_update_dialog: Box<dyn Fn()>,
    pub on_toast: Box<dyn Fn(String)>,
}

/// Presents the 5-page native `adw::PreferencesDialog` (`Ctrl+,`) covering:
/// 1. Агент и права (Sandbox, `agy settings.json` policies/model/effort/GCP/rules, ACP flags)
/// 2. MCP и навыки (Live enable/disable for MCP servers, Skills, and Plugins)
/// 3. Сеть и прокси (Native `agy-proxied` pool / manual / system / direct)
/// 4. Чат и интерфейс (Theme, chat width, smooth streaming, thinking, code line numbers, Enter key)
/// 5. Система и данные (GNOME tray, notifications, quota polling, wire-log, hidden chats, config files)
#[allow(clippy::too_many_arguments)]
pub fn present_preferences_dialog(
    parent: &adw::ApplicationWindow,
    current: AppSettings,
    current_cli: AgyCliSettings,
    workspace_cwd: Option<PathBuf>,
    hidden_sessions_count: usize,
    available_update_version: Option<String>,
    status_subtitle: &str,
    initial_page: PreferencesPageTarget,
    callbacks: PreferencesCallbacks,
) {
    let dialog = adw::PreferencesDialog::builder()
        .title(i18n::t("prefs.dialog.title"))
        .search_enabled(true)
        .content_width(820)
        .content_height(680)
        .build();

    let ctx = Rc::new(PreferencesContext::new(
        current.clone(),
        current_cli.clone(),
        callbacks,
    ));
    let status_escaped = gtk::glib::markup_escape_text(status_subtitle);

    let agent_state = build_agent_page(parent, &current, &current_cli, status_escaped.as_str());
    let (ext_page, ext_apply_btn) =
        build_extensions_page(workspace_cwd.as_ref(), &dialog, &ctx);
    let network_state = build_network_page(&current, status_escaped.as_str());
    let ui_page = build_interface_page(&current, &ctx);
    let system_state = build_system_page(
        &current,
        hidden_sessions_count,
        available_update_version.as_deref(),
        &dialog,
        &ctx,
    );

    dialog.add(&agent_state.page);
    dialog.add(&ext_page);
    dialog.add(&network_state.page);
    dialog.add(&ui_page);
    dialog.add(&system_state.page);

    let initial_name = match initial_page {
        PreferencesPageTarget::Agent => "agent",
        PreferencesPageTarget::Extensions => "extensions",
    };
    dialog.set_visible_page_name(initial_name);

    // Shared "Применить и переподключить" handler (used on Agent, Extensions, Network, and System pages).
    let agent_apply_btn = agent_state.apply_btn.clone();
    let net_apply_btn = network_state.apply_btn.clone();
    let sys_apply_btn = system_state.apply_btn.clone();
    let dlg_weak = dialog.downgrade();
    let trigger_apply: Rc<RefCell<Option<Rc<dyn Fn()>>>> =
        Rc::new(RefCell::new(Some(Rc::new(move || {
            if let Err(msg) = agent_state.validate() {
                if let Some(d) = dlg_weak.upgrade() {
                    d.set_visible_page_name("agent");
                }
                (ctx.on_toast)(msg.to_string());
                return;
            }
            if let Err(msg) = network_state.validate() {
                if let Some(d) = dlg_weak.upgrade() {
                    d.set_visible_page_name("network");
                }
                (ctx.on_toast)(msg.to_string());
                return;
            }

            let mut settings = ctx.draft.borrow().clone();
            let mut cli = ctx.draft_cli.borrow().clone();

            agent_state.apply_to(&mut settings, &mut cli);
            settings.wire_log_enabled = system_state.wire_log_enabled();
            network_state.apply_to(&mut settings);

            cli.show_thinking = settings.show_thinking;
            cli.notifications = settings.desktop_notifications;

            (ctx.on_apply)(settings, cli);
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
        }))));

    for btn in [
        &agent_apply_btn,
        &ext_apply_btn,
        &net_apply_btn,
        &sys_apply_btn,
    ] {
        let apply_slot = Rc::clone(&trigger_apply);
        btn.connect_clicked(move |_| {
            let cb = apply_slot.borrow().clone();
            if let Some(cb) = cb {
                cb();
            }
        });
    }

    let apply_slot_close = Rc::clone(&trigger_apply);
    dialog.connect_closed(move |_| {
        // Drop captured page states when the dialog closes so widget/Rc cycles cannot leak.
        *apply_slot_close.borrow_mut() = None;
    });

    dialog.present(Some(parent));
}

#[cfg(test)]
pub(crate) fn build_pages_for_audit(
    parent: &adw::ApplicationWindow,
    current: AppSettings,
    current_cli: AgyCliSettings,
    workspace_cwd: Option<PathBuf>,
    hidden_sessions_count: usize,
    status_subtitle: &str,
) -> Vec<adw::PreferencesPage> {
    let dummy_dialog = adw::PreferencesDialog::new();
    let ctx = Rc::new(PreferencesContext::new(
        current.clone(),
        current_cli.clone(),
        PreferencesCallbacks {
            on_apply_connection: Box::new(|_, _| {}),
            on_live_settings_changed: Box::new(|_| {}),
            on_restore_hidden_sessions: Box::new(|| 0),
            on_open_file: Box::new(|_| {}),
            on_preview_file: Box::new(|_| {}),
            on_toggle_mcp_cli: Box::new(|_, _| {}),
            on_toggle_plugin_cli: Box::new(|_, _| {}),
            on_customizations_changed: Box::new(|| {}),
            on_check_updates: Box::new(|| {}),
            on_open_update_dialog: Box::new(|| {}),
            on_toast: Box::new(|_| {}),
        },
    ));
    let status_escaped = gtk::glib::markup_escape_text(status_subtitle);
    let agent_state = build_agent_page(parent, &current, &current_cli, status_escaped.as_str());
    let (ext_page, _) = build_extensions_page(workspace_cwd.as_ref(), &dummy_dialog, &ctx);
    let network_state = build_network_page(&current, status_escaped.as_str());
    let ui_page = build_interface_page(&current, &ctx);
    let system_state =
        build_system_page(&current, hidden_sessions_count, None, &dummy_dialog, &ctx);
    vec![
        agent_state.page,
        ext_page,
        network_state.page,
        ui_page,
        system_state.page,
    ]
}
