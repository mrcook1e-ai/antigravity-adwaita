use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::customizations::{global_mcp_config_path, global_skills_json_path};
use crate::i18n;
use crate::runtime::CURRENT_APP_VERSION;
use crate::state::{
    AgyCliSettings, AppSettings, QuotaPollPref, compact_path, default_wire_log_path,
};

use super::helpers::{
    PreferencesContext, add_row_icon, build_config_file_row, build_connection_apply_banner,
};

/// Widget state for Page 5 ("Система").
pub(super) struct SystemPageState {
    pub page: adw::PreferencesPage,
    pub apply_btn: gtk::Button,
    wire_row: adw::SwitchRow,
}

impl SystemPageState {
    pub fn wire_log_enabled(&self) -> bool {
        self.wire_row.is_active()
    }
}

/// Builds Page 5 ("Система") cleanly split into 4 focused groups:
/// 1. Обновления приложения (Auto-check toggle + Check / Install button)
/// 2. Интеграция с GNOME (Tray, Notifications, Quota polling)
/// 3. Данные и диагностика (Hidden chats + ACP wire-log)
/// 4. Файлы конфигурации (Lightweight icon-only actions for built-in preview & external editor)
pub(super) fn build_system_page(
    current: &AppSettings,
    hidden_sessions_count: usize,
    available_update_version: Option<&str>,
    dialog: &adw::PreferencesDialog,
    ctx: &Rc<PreferencesContext>,
) -> SystemPageState {
    let sys_page = adw::PreferencesPage::builder()
        .name("system")
        .title(i18n::t("prefs.system.page_title"))
        .icon_name("agy-settings-symbolic")
        .build();

    // Conditional top reconnect banner when wire-log toggle changes
    let wire_hint = i18n::t("prefs.system.wire_reconnect_hint");
    let wire_hint_esc = gtk::glib::markup_escape_text(wire_hint);
    let wire_banner = build_connection_apply_banner(
        i18n::t("prefs.banner.reconnect_title"),
        wire_hint_esc.as_str(),
        i18n::t("prefs.banner.reconnect_btn"),
        i18n::t("prefs.banner.reconnect_btn"),
    );
    wire_banner.mark_dirty(wire_hint);
    wire_banner.group.set_visible(false);
    sys_page.add(&wire_banner.group);

    // 1. App Updates
    let updates_group = adw::PreferencesGroup::builder()
        .title(i18n::t("prefs.system.updates.group_title"))
        .build();

    let auto_update_row = adw::SwitchRow::builder()
        .title(i18n::t("prefs.system.updates.auto_title"))
        .subtitle(i18n::t("prefs.system.updates.auto_subtitle"))
        .active(current.auto_check_updates)
        .build();
    add_row_icon(&auto_update_row, "agy-cloud-download-symbolic");

    let version_subtitle = match available_update_version {
        Some(ver) => i18n::tf(
            "prefs.system.updates.available_subtitle",
            &[("current", CURRENT_APP_VERSION), ("latest", ver)],
        ),
        None => i18n::tf(
            "prefs.system.updates.current_subtitle",
            &[("ver", CURRENT_APP_VERSION)],
        ),
    };
    let version_row = adw::ActionRow::builder()
        .title(i18n::t("prefs.system.updates.version_title"))
        .subtitle(&version_subtitle)
        .build();
    add_row_icon(&version_row, "agy-package-symbolic");

    let update_actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();

    let check_updates_btn = gtk::Button::builder()
        .label(i18n::t("prefs.system.updates.check_btn"))
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .build();
    update_actions.append(&check_updates_btn);

    if let Some(ver) = available_update_version {
        let install_btn = gtk::Button::builder()
            .label(i18n::tf("prefs.system.updates.install_btn", &[("ver", ver)]))
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .css_classes(["suggested-action"])
            .build();
        let on_open_upd = Rc::clone(&ctx.on_open_update_dialog);
        let dlg_weak = dialog.downgrade();
        install_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
            on_open_upd();
        });
        update_actions.append(&install_btn);
    }

    version_row.add_suffix(&update_actions);
    updates_group.add(&auto_update_row);
    updates_group.add(&version_row);
    sys_page.add(&updates_group);

    // 2. GNOME Integration
    let gnome_group = adw::PreferencesGroup::builder()
        .title(i18n::t("prefs.system.group_gnome"))
        .build();

    let tray_row = adw::SwitchRow::builder()
        .title(i18n::t("prefs.system.tray.title"))
        .subtitle(i18n::t("prefs.system.tray.subtitle"))
        .active(current.show_tray_indicator)
        .build();
    add_row_icon(&tray_row, "agy-gauge-symbolic");

    let notif_row = adw::SwitchRow::builder()
        .title(i18n::t("prefs.system.notif.title"))
        .subtitle(i18n::t("prefs.system.notif.subtitle"))
        .active(current.desktop_notifications)
        .build();
    add_row_icon(&notif_row, "agy-inbox-symbolic");

    let poll_model = gtk::StringList::new(&[
        i18n::t("prefs.system.poll.min2"),
        i18n::t("prefs.system.poll.min5"),
        i18n::t("prefs.system.poll.min10"),
        i18n::t("prefs.system.poll.min30"),
        i18n::t("prefs.system.poll.manual"),
    ]);
    let poll_row = adw::ComboRow::builder()
        .title(i18n::t("prefs.system.poll.title"))
        .subtitle(i18n::t("prefs.system.poll.subtitle"))
        .model(&poll_model)
        .selected(current.quota_poll.to_index())
        .build();
    add_row_icon(&poll_row, "agy-refresh-symbolic");

    gnome_group.add(&tray_row);
    gnome_group.add(&notif_row);
    gnome_group.add(&poll_row);
    sys_page.add(&gnome_group);

    // 2. Data & Diagnostics
    let diag_group = adw::PreferencesGroup::builder()
        .title(i18n::t("prefs.system.group_diag"))
        .build();

    let hidden_row = adw::ActionRow::builder()
        .title(i18n::t("prefs.system.hidden.title"))
        .subtitle(if hidden_sessions_count == 0 {
            i18n::t("prefs.system.hidden.none").to_string()
        } else {
            i18n::tn("prefs.system.hidden.count", hidden_sessions_count)
        })
        .build();
    add_row_icon(&hidden_row, "agy-eye-off-symbolic");

    let restore_btn = gtk::Button::builder()
        .label(i18n::t("prefs.system.hidden.restore_btn"))
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .visible(hidden_sessions_count > 0)
        .build();
    hidden_row.add_suffix(&restore_btn);

    let wire_path = default_wire_log_path();
    let wire_sub_esc = gtk::glib::markup_escape_text(&i18n::tf(
        "prefs.system.wire.subtitle",
        &[("path", &compact_path(&wire_path))],
    ));
    let wire_row = adw::SwitchRow::builder()
        .title(i18n::t("prefs.system.wire.title"))
        .subtitle(wire_sub_esc.as_str())
        .active(current.wire_log_enabled)
        .build();
    add_row_icon(&wire_row, "agy-file-text-symbolic");

    diag_group.add(&hidden_row);
    diag_group.add(&wire_row);
    sys_page.add(&diag_group);

    // 3. Configuration files (clean separated group with compact icon buttons)
    let files_group = adw::PreferencesGroup::builder()
        .title(i18n::t("prefs.system.files.group_title"))
        .description(i18n::t("prefs.system.files.group_desc"))
        .build();

    let cli_file_row = build_config_file_row(
        i18n::t("prefs.system.files.cli"),
        AgyCliSettings::settings_path(),
        "~/.gemini/antigravity-cli/settings.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );
    let mcp_file_row = build_config_file_row(
        i18n::t("prefs.system.files.mcp"),
        global_mcp_config_path(),
        "~/.gemini/config/mcp_config.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );
    let skills_file_row = build_config_file_row(
        i18n::t("prefs.system.files.skills"),
        global_skills_json_path(),
        "~/.gemini/config/skills.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );
    let app_file_row = build_config_file_row(
        i18n::t("prefs.system.files.app"),
        AppSettings::config_path(),
        "~/.config/agy-adwaita/config.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );

    files_group.add(&cli_file_row);
    files_group.add(&mcp_file_row);
    files_group.add(&skills_file_row);
    files_group.add(&app_file_row);
    sys_page.add(&files_group);

    {
        let ctx_c = Rc::clone(ctx);
        auto_update_row.connect_active_notify(move |row| {
            let val = row.is_active();
            ctx_c.emit_live(|s| s.auto_check_updates = val);
        });
    }
    {
        let on_check = Rc::clone(&ctx.on_check_updates);
        let dlg_weak = dialog.downgrade();
        check_updates_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
            on_check();
        });
    }
    {
        let ctx_c = Rc::clone(ctx);
        tray_row.connect_active_notify(move |row| {
            let val = row.is_active();
            ctx_c.emit_live(|s| s.show_tray_indicator = val);
        });
    }
    {
        let ctx_c = Rc::clone(ctx);
        notif_row.connect_active_notify(move |row| {
            let val = row.is_active();
            ctx_c.save_cli_setting("notifications", |cli| cli.notifications = val);
            ctx_c.emit_live(|s| s.desktop_notifications = val);
        });
    }
    {
        let ctx_c = Rc::clone(ctx);
        poll_row.connect_selected_notify(move |row| {
            let pref = QuotaPollPref::from_index(row.selected());
            ctx_c.emit_live(|s| s.quota_poll = pref);
        });
    }
    {
        let ctx_c = Rc::clone(ctx);
        let initial_wire = current.wire_log_enabled;
        let banner_grp_weak = wire_banner.group.downgrade();
        wire_row.connect_active_notify(move |row| {
            let val = row.is_active();
            if let Some(bg) = banner_grp_weak.upgrade() {
                bg.set_visible(val != initial_wire);
            }
            ctx_c.emit_live(|s| s.wire_log_enabled = val);
        });
    }
    {
        let restore_cb = Rc::clone(&ctx.on_restore);
        let row_weak = hidden_row.downgrade();
        restore_btn.connect_clicked(move |btn| {
            let restored = restore_cb();
            btn.set_visible(false);
            if let Some(row_ref) = row_weak.upgrade() {
                row_ref.set_subtitle(&i18n::tn("prefs.system.hidden.restored", restored));
            }
        });
    }

    SystemPageState {
        page: sys_page,
        apply_btn: wire_banner.button,
        wire_row,
    }
}
