use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::customizations::{global_mcp_config_path, global_skills_json_path};
use crate::state::{AgyCliSettings, AppSettings, QuotaPollPref, compact_path, default_wire_log_path};

use super::helpers::{PreferencesContext, build_apply_group, build_config_file_row};

/// Widget state for Page 5 ("Система и данные").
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

/// Builds Page 5 ("Система и данные") covering GNOME integration, wire-log, hidden chats, and config files.
pub(super) fn build_system_page(
    current: &AppSettings,
    hidden_sessions_count: usize,
    dialog: &adw::PreferencesDialog,
    ctx: &Rc<PreferencesContext>,
) -> SystemPageState {
    let sys_page = adw::PreferencesPage::builder()
        .name("system")
        .title("Система и данные")
        .icon_name("agy-settings-symbolic")
        .build();

    let gnome_group = adw::PreferencesGroup::builder()
        .title("Интеграция с GNOME")
        .build();

    let tray_row = adw::SwitchRow::builder()
        .title("Индикатор лимитов в трее")
        .subtitle("Показывать иконку и остаток квот в верхней панели GNOME Shell")
        .active(current.show_tray_indicator)
        .build();

    let notif_row = adw::SwitchRow::builder()
        .title("Уведомления рабочего стола")
        .subtitle("Оповещать в фоне при запросе разрешения или завершении ответа")
        .active(current.desktop_notifications)
        .build();

    let poll_model = gtk::StringList::new(&[
        "Каждые 2 минуты",
        "Каждые 5 минут",
        "Каждые 10 минут",
        "Каждые 30 минут",
        "Только вручную",
    ]);
    let poll_row = adw::ComboRow::builder()
        .title("Автообновление квот")
        .model(&poll_model)
        .selected(current.quota_poll.to_index())
        .build();

    gnome_group.add(&tray_row);
    gnome_group.add(&notif_row);
    gnome_group.add(&poll_row);
    sys_page.add(&gnome_group);

    let diag_group = adw::PreferencesGroup::builder()
        .title("Диагностика и файлы конфигурации")
        .build();

    let wire_path = default_wire_log_path();
    let wire_sub_esc = gtk::glib::markup_escape_text(&format!(
        "Редактированный NDJSON без секретов → {} (при переподключении)",
        compact_path(&wire_path)
    ));
    let wire_row = adw::SwitchRow::builder()
        .title("Запись протокола ACP (wire-log)")
        .subtitle(wire_sub_esc.as_str())
        .active(current.wire_log_enabled)
        .build();

    let hidden_row = adw::ActionRow::builder()
        .title("Скрытые чаты истории")
        .subtitle(if hidden_sessions_count == 0 {
            "Скрытых чатов нет".to_string()
        } else {
            format!("Скрыто из боковой панели: {hidden_sessions_count}")
        })
        .build();
    let restore_btn = gtk::Button::builder()
        .label("Восстановить")
        .valign(gtk::Align::Center)
        .sensitive(hidden_sessions_count > 0)
        .build();
    hidden_row.add_suffix(&restore_btn);

    let cli_file_row = build_config_file_row(
        "Конфигурация agy CLI",
        AgyCliSettings::settings_path(),
        "~/.gemini/antigravity-cli/settings.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );
    let mcp_file_row = build_config_file_row(
        "Конфигурация MCP-серверов",
        global_mcp_config_path(),
        "~/.gemini/config/mcp_config.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );
    let skills_file_row = build_config_file_row(
        "Манифест навыков (skills.json)",
        global_skills_json_path(),
        "~/.gemini/config/skills.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );
    let app_file_row = build_config_file_row(
        "Конфигурация Agy Desktop",
        AppSettings::config_path(),
        "~/.config/agy-adwaita/config.json",
        dialog,
        &ctx.on_preview_file,
        &ctx.on_open_file,
    );

    diag_group.add(&wire_row);
    diag_group.add(&hidden_row);
    diag_group.add(&cli_file_row);
    diag_group.add(&mcp_file_row);
    diag_group.add(&skills_file_row);
    diag_group.add(&app_file_row);
    sys_page.add(&diag_group);

    let (wire_apply_group, _wire_apply_row, apply_btn) = build_apply_group(
        "Требуется переподключение ACP",
        "Изменение записи wire-log вступит в силу после перезапуска ACP-сессии",
        "Переподключить ACP",
    );
    wire_apply_group.set_visible(false);
    sys_page.add(&wire_apply_group);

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
        let apply_grp_weak = wire_apply_group.downgrade();
        wire_row.connect_active_notify(move |row| {
            let val = row.is_active();
            if let Some(apply_grp) = apply_grp_weak.upgrade() {
                apply_grp.set_visible(val != initial_wire);
            }
            ctx_c.emit_live(|s| s.wire_log_enabled = val);
        });
    }
    {
        let restore_cb = Rc::clone(&ctx.on_restore);
        let row_weak = hidden_row.downgrade();
        restore_btn.connect_clicked(move |btn| {
            let restored = restore_cb();
            btn.set_sensitive(false);
            if let Some(row_ref) = row_weak.upgrade() {
                row_ref.set_subtitle(&format!("Восстановлено чатов: {restored}"));
            }
        });
    }

    SystemPageState {
        page: sys_page,
        apply_btn,
        wire_row,
    }
}
