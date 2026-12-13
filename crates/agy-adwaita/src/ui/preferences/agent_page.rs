use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{
    AcpProfileKind, AgentModePolicy, AgyCliSettings, AppSettings, EffortPolicy,
    ModelProviderPolicy, SandboxMode, ToolPermissionPolicy, format_comma_list, parse_comma_list,
};

use super::helpers::{
    add_expander_icon, add_row_icon, build_connection_apply_banner, opt_trimmed,
};

/// Widget state for Page 1 ("Агент") read during "Применить и переподключить".
pub(super) struct AgentPageState {
    pub page: adw::PreferencesPage,
    pub apply_btn: gtk::Button,
    sandbox_row: adw::ComboRow,
    tool_perm_row: adw::ComboRow,
    agent_mode_row: adw::ComboRow,
    non_ws_row: adw::SwitchRow,
    cli_model_row: adw::EntryRow,
    effort_row: adw::ComboRow,
    provider_row: adw::ComboRow,
    gcp_project_row: adw::EntryRow,
    gcp_location_row: adw::EntryRow,
    perm_allow_row: adw::EntryRow,
    perm_ask_row: adw::EntryRow,
    perm_deny_row: adw::EntryRow,
    profile_row: adw::ComboRow,
    custom_acp_row: adw::EntryRow,
    pps_row: adw::SwitchRow,
    default_cust_row: adw::SwitchRow,
    disable_tel_row: adw::SwitchRow,
    add_dirs_row: adw::EntryRow,
    agent_name_row: adw::EntryRow,
    cli_scheme_row: adw::EntryRow,
    status_line_en_row: adw::SwitchRow,
    status_line_cmd_row: adw::EntryRow,
    title_en_row: adw::SwitchRow,
    title_cmd_row: adw::EntryRow,
}

impl AgentPageState {
    /// Validates required fields before reconnecting ACP.
    pub fn validate(&self) -> Result<(), &'static str> {
        let is_custom = matches!(
            AcpProfileKind::from_index(self.profile_row.selected()),
            AcpProfileKind::Custom
        );
        if is_custom && opt_trimmed(&self.custom_acp_row.text()).is_none() {
            self.custom_acp_row.add_css_class("error");
            self.custom_acp_row.grab_focus();
            return Err("Укажите команду запуска для пользовательского ACP-сервера");
        }
        self.custom_acp_row.remove_css_class("error");
        Ok(())
    }

    /// Writes all agent, sandbox, ACP profile, and CLI settings into `settings` and `cli`.
    pub fn apply_to(&self, settings: &mut AppSettings, cli: &mut AgyCliSettings) {
        settings.acp_profile = AcpProfileKind::from_index(self.profile_row.selected());
        settings.custom_acp_command = opt_trimmed(&self.custom_acp_row.text());
        settings.sandbox_mode = SandboxMode::from_index(self.sandbox_row.selected());
        settings.process_per_session = self.pps_row.is_active();
        settings.include_default_customizations = self.default_cust_row.is_active();
        settings.disable_telemetry = self.disable_tel_row.is_active();
        settings.additional_dirs = parse_comma_list(&self.add_dirs_row.text());
        settings.agent_name = opt_trimmed(&self.agent_name_row.text());

        cli.enable_terminal_sandbox = settings.sandbox_mode.uses_sandbox_flag();
        cli.tool_permission = ToolPermissionPolicy::from_index(self.tool_perm_row.selected());
        cli.agent_mode = AgentModePolicy::from_index(self.agent_mode_row.selected());
        cli.allow_non_workspace_access = self.non_ws_row.is_active();
        cli.model = opt_trimmed(&self.cli_model_row.text());
        cli.effort = EffortPolicy::from_index(self.effort_row.selected());
        cli.model_provider = ModelProviderPolicy::from_index(self.provider_row.selected());
        cli.gcp_project = opt_trimmed(&self.gcp_project_row.text());
        cli.gcp_location = opt_trimmed(&self.gcp_location_row.text());
        cli.cli_color_scheme = opt_trimmed(&self.cli_scheme_row.text());
        cli.status_line_enabled = self.status_line_en_row.is_active();
        cli.status_line_command = opt_trimmed(&self.status_line_cmd_row.text());
        cli.title_enabled = self.title_en_row.is_active();
        cli.title_command = opt_trimmed(&self.title_cmd_row.text());
        cli.permissions_allow = parse_comma_list(&self.perm_allow_row.text());
        cli.permissions_ask = parse_comma_list(&self.perm_ask_row.text());
        cli.permissions_deny = parse_comma_list(&self.perm_deny_row.text());
    }
}

fn format_permissions_summary(allow: usize, ask: usize, deny: usize) -> String {
    if allow == 0 && ask == 0 && deny == 0 {
        "Списки allow / ask / deny не заданы".to_string()
    } else {
        format!("allow: {allow} · ask: {ask} · deny: {deny}")
    }
}

fn format_profile_summary(profile: AcpProfileKind) -> &'static str {
    match profile {
        AcpProfileKind::Antigravity => "Google Antigravity (agy acp) · флаги запуска и папки",
        AcpProfileKind::OpenCode => "OpenCode (opencode acp) · флаги запуска и папки",
        AcpProfileKind::Custom => "Пользовательский ACP-сервер · флаги запуска и папки",
    }
}

/// Builds Page 1 ("Агент") with calm progressive disclosure:
/// 1. Top live Connection Status & Apply strip (always visible without scrolling)
/// 2. Безопасность и режим (Sandbox, tool permissions, agent mode, workspace boundary)
/// 3. Модель по умолчанию (Model, reasoning effort, provider / GCP)
/// 4. Дополнительно (3 tidy `ExpanderRow`s for permission lists, ACP backend flags, and CLI TUI)
pub(super) fn build_agent_page(
    parent: &adw::ApplicationWindow,
    current: &AppSettings,
    current_cli: &AgyCliSettings,
    status_escaped: &str,
) -> AgentPageState {
    let agent_page = adw::PreferencesPage::builder()
        .name("agent")
        .title("Агент")
        .icon_name("agy-sandbox-symbolic")
        .build();

    // 1. Top live Connection Status & Apply bar
    let banner = build_connection_apply_banner(
        "Подключение ACP",
        status_escaped,
        "Переподключить",
        "Применить",
    );
    agent_page.add(&banner.group);

    // 2. Security & execution mode (human-readable labels, zero truncation)
    let policy_group = adw::PreferencesGroup::builder()
        .title("Безопасность и режим")
        .build();

    let sandbox_model = gtk::StringList::new(&["Включена", "Отключена", "Авто-апрув"]);
    let sandbox_row = adw::ComboRow::builder()
        .title("Песочница")
        .subtitle("Изоляция терминала и инструментов при запуске")
        .model(&sandbox_model)
        .selected(current.sandbox_mode.to_index())
        .build();
    add_row_icon(&sandbox_row, "agy-shield-check-symbolic");

    let tool_perm_model = gtk::StringList::new(&[
        "С подтверждением",
        "Авто в песочнице",
        "Строгий режим",
        "Всегда выполнять",
    ]);
    let tool_perm_row = adw::ComboRow::builder()
        .title("Политика инструментов")
        .subtitle("Когда запрашивать разрешение на команды и правки")
        .model(&tool_perm_model)
        .selected(current_cli.tool_permission.to_index())
        .build();
    add_row_icon(&tool_perm_row, "agy-tool-symbolic");

    let agent_mode_model =
        gtk::StringList::new(&["По умолчанию", "Авто", "Принимать правки", "План"]);
    let agent_mode_row = adw::ComboRow::builder()
        .title("Режим агента")
        .subtitle("Стартовый режим для новых сессий")
        .model(&agent_mode_model)
        .selected(current_cli.agent_mode.to_index())
        .build();
    add_row_icon(&agent_mode_row, "agy-robot-symbolic");

    let non_ws_row = adw::SwitchRow::builder()
        .title("Файлы вне проекта")
        .subtitle("Разрешить чтение и запись за пределами рабочей папки")
        .active(current_cli.allow_non_workspace_access)
        .build();
    add_row_icon(&non_ws_row, "agy-folder-open-symbolic");

    policy_group.add(&sandbox_row);
    policy_group.add(&tool_perm_row);
    policy_group.add(&agent_mode_row);
    policy_group.add(&non_ws_row);
    agent_page.add(&policy_group);

    // 3. Default model & provider
    let model_group = adw::PreferencesGroup::builder()
        .title("Модель по умолчанию")
        .build();

    let cli_model_row = adw::EntryRow::builder()
        .title("Идентификатор модели (необязательно)")
        .text(current_cli.model.as_deref().unwrap_or(""))
        .build();

    let effort_model = gtk::StringList::new(&[
        "По умолчанию",
        "Низкая",
        "Средняя",
        "Высокая",
        "Очень высокая",
        "Максимум",
    ]);
    let effort_row = adw::ComboRow::builder()
        .title("Глубина рассуждений")
        .model(&effort_model)
        .selected(current_cli.effort.to_index())
        .build();
    add_row_icon(&effort_row, "agy-bulb-symbolic");

    let provider_model =
        gtk::StringList::new(&["Antigravity", "Google", "Gemini API", "Vertex AI"]);
    let provider_row = adw::ComboRow::builder()
        .title("Провайдер моделей")
        .model(&provider_model)
        .selected(current_cli.model_provider.to_index())
        .build();
    add_row_icon(&provider_row, "agy-world-symbolic");

    let show_gcp = current_cli.model_provider == ModelProviderPolicy::Vertex
        || current_cli.gcp_project.is_some()
        || current_cli.gcp_location.is_some();
    let gcp_project_row = adw::EntryRow::builder()
        .title("GCP Project ID")
        .text(current_cli.gcp_project.as_deref().unwrap_or(""))
        .visible(show_gcp)
        .build();
    let gcp_location_row = adw::EntryRow::builder()
        .title("GCP Location (например, us-central1)")
        .text(current_cli.gcp_location.as_deref().unwrap_or(""))
        .visible(show_gcp)
        .build();

    let gcp_p_vis = gcp_project_row.clone();
    let gcp_l_vis = gcp_location_row.clone();
    provider_row.connect_selected_notify(move |row| {
        let is_vertex =
            ModelProviderPolicy::from_index(row.selected()) == ModelProviderPolicy::Vertex;
        gcp_p_vis.set_visible(is_vertex || !gcp_p_vis.text().trim().is_empty());
        gcp_l_vis.set_visible(is_vertex || !gcp_l_vis.text().trim().is_empty());
    });

    model_group.add(&cli_model_row);
    model_group.add(&effort_row);
    model_group.add(&provider_row);
    model_group.add(&gcp_project_row);
    model_group.add(&gcp_location_row);
    agent_page.add(&model_group);

    // 4. Advanced (progressive disclosure via 3 clean ExpanderRows)
    let adv_group = adw::PreferencesGroup::builder()
        .title("Дополнительно")
        .build();

    // 4a. Permission rules
    let perms_exp = adw::ExpanderRow::builder()
        .title("Правила разрешений")
        .subtitle(format_permissions_summary(
            current_cli.permissions_allow.len(),
            current_cli.permissions_ask.len(),
            current_cli.permissions_deny.len(),
        ))
        .build();
    add_expander_icon(&perms_exp, "agy-adjustments-symbolic");

    let perm_allow_row = adw::EntryRow::builder()
        .title("Разрешить (allow, через запятую)")
        .text(format_comma_list(&current_cli.permissions_allow))
        .build();
    let perm_ask_row = adw::EntryRow::builder()
        .title("Всегда спрашивать (ask)")
        .text(format_comma_list(&current_cli.permissions_ask))
        .build();
    let perm_deny_row = adw::EntryRow::builder()
        .title("Запретить (deny)")
        .text(format_comma_list(&current_cli.permissions_deny))
        .build();
    perms_exp.add_row(&perm_allow_row);
    perms_exp.add_row(&perm_ask_row);
    perms_exp.add_row(&perm_deny_row);

    // 4b. ACP backend & launch flags
    let acp_exp = adw::ExpanderRow::builder()
        .title("Бэкенд ACP и запуск")
        .subtitle(format_profile_summary(current.acp_profile))
        .build();
    add_expander_icon(&acp_exp, "agy-terminal-symbolic");

    let profile_model = gtk::StringList::new(&[
        "Google Antigravity",
        "OpenCode",
        "Своя команда",
    ]);
    let profile_row = adw::ComboRow::builder()
        .title("Активный ACP-сервер")
        .model(&profile_model)
        .selected(current.acp_profile.to_index())
        .build();

    let custom_acp_row = adw::EntryRow::builder()
        .title("Команда запуска ACP")
        .text(current.custom_acp_command.as_deref().unwrap_or(""))
        .visible(matches!(current.acp_profile, AcpProfileKind::Custom))
        .build();
    {
        let custom_ref = custom_acp_row.clone();
        let exp_weak = acp_exp.downgrade();
        profile_row.connect_selected_notify(move |r| {
            let kind = AcpProfileKind::from_index(r.selected());
            let is_custom = matches!(kind, AcpProfileKind::Custom);
            custom_ref.set_visible(is_custom);
            if !is_custom {
                custom_ref.remove_css_class("error");
            }
            if let Some(exp) = exp_weak.upgrade() {
                exp.set_subtitle(format_profile_summary(kind));
            }
        });
    }
    custom_acp_row.connect_changed(|r| {
        if !r.text().trim().is_empty() {
            r.remove_css_class("error");
        }
    });

    let pps_row = adw::SwitchRow::builder()
        .title("Изоляция процессов на сессию")
        .subtitle("Флаг --process-per-session при запуске agy acp")
        .active(current.process_per_session)
        .build();

    let default_cust_row = adw::SwitchRow::builder()
        .title("Встроенные навыки и кастомизации")
        .subtitle("Подключать стандартные скиллы, правила и плагины")
        .active(current.include_default_customizations)
        .build();

    let disable_tel_row = adw::SwitchRow::builder()
        .title("Отключить телеметрию CLI")
        .subtitle("Передавать --disable-telemetry")
        .active(current.disable_telemetry)
        .build();

    let add_dirs_row = adw::EntryRow::builder()
        .title("Дополнительные папки (--add-dir)")
        .text(format_comma_list(&current.additional_dirs))
        .build();
    let add_dir_pick_btn = gtk::Button::builder()
        .icon_name("agy-folder-plus-symbolic")
        .tooltip_text("Выбрать и добавить папку")
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .css_classes(["flat", "circular"])
        .build();
    {
        let row_ref = add_dirs_row.clone();
        let parent_ref = parent.clone();
        add_dir_pick_btn.connect_clicked(move |_| {
            let dlg = gtk::FileDialog::builder()
                .title("Добавить дополнительную папку (--add-dir)")
                .modal(true)
                .build();
            let r = row_ref.clone();
            dlg.select_folder(Some(&parent_ref), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(p) = file.path()
                {
                    let mut dirs = parse_comma_list(&r.text());
                    let s = p.to_string_lossy().into_owned();
                    if !dirs.iter().any(|d| d == &s) {
                        dirs.push(s);
                        r.set_text(&format_comma_list(&dirs));
                    }
                }
            });
        });
    }
    add_dirs_row.add_suffix(&add_dir_pick_btn);

    let agent_name_row = adw::EntryRow::builder()
        .title("Имя агента (--agent, необязательно)")
        .text(current.agent_name.as_deref().unwrap_or(""))
        .build();

    acp_exp.add_row(&profile_row);
    acp_exp.add_row(&custom_acp_row);
    acp_exp.add_row(&pps_row);
    acp_exp.add_row(&default_cust_row);
    acp_exp.add_row(&disable_tel_row);
    acp_exp.add_row(&add_dirs_row);
    acp_exp.add_row(&agent_name_row);

    // 4c. CLI TUI extras
    let cli_tui_exp = adw::ExpanderRow::builder()
        .title("Параметры терминального CLI")
        .subtitle("Цветовая схема, строка статуса и заголовок TUI")
        .build();
    add_expander_icon(&cli_tui_exp, "agy-code-dots-symbolic");

    let cli_scheme_row = adw::EntryRow::builder()
        .title("Цветовая схема TUI")
        .text(current_cli.cli_color_scheme.as_deref().unwrap_or(""))
        .build();
    let status_line_en_row = adw::SwitchRow::builder()
        .title("Пользовательская строка статуса")
        .active(current_cli.status_line_enabled)
        .build();
    let status_line_cmd_row = adw::EntryRow::builder()
        .title("Скрипт строки статуса")
        .text(current_cli.status_line_command.as_deref().unwrap_or(""))
        .sensitive(current_cli.status_line_enabled)
        .build();
    {
        let cmd_ref = status_line_cmd_row.clone();
        status_line_en_row.connect_active_notify(move |sw| {
            cmd_ref.set_sensitive(sw.is_active());
        });
    }
    let title_en_row = adw::SwitchRow::builder()
        .title("Динамический заголовок терминала")
        .active(current_cli.title_enabled)
        .build();
    let title_cmd_row = adw::EntryRow::builder()
        .title("Скрипт заголовка")
        .text(current_cli.title_command.as_deref().unwrap_or(""))
        .sensitive(current_cli.title_enabled)
        .build();
    {
        let cmd_ref = title_cmd_row.clone();
        title_en_row.connect_active_notify(move |sw| {
            cmd_ref.set_sensitive(sw.is_active());
        });
    }

    cli_tui_exp.add_row(&cli_scheme_row);
    cli_tui_exp.add_row(&status_line_en_row);
    cli_tui_exp.add_row(&status_line_cmd_row);
    cli_tui_exp.add_row(&title_en_row);
    cli_tui_exp.add_row(&title_cmd_row);

    adv_group.add(&perms_exp);
    adv_group.add(&acp_exp);
    adv_group.add(&cli_tui_exp);
    agent_page.add(&adv_group);

    // Live dirty feedback on the top connection banner
    let mark_dirty = {
        let b = banner.clone();
        Rc::new(move || {
            b.mark_dirty("Есть несохранённые изменения — нажмите «Применить» для переподключения");
        })
    };
    for combo in [
        &sandbox_row,
        &tool_perm_row,
        &agent_mode_row,
        &effort_row,
        &provider_row,
        &profile_row,
    ] {
        let dirty = Rc::clone(&mark_dirty);
        combo.connect_selected_notify(move |_| dirty());
    }
    for sw in [
        &non_ws_row,
        &pps_row,
        &default_cust_row,
        &disable_tel_row,
        &status_line_en_row,
        &title_en_row,
    ] {
        let dirty = Rc::clone(&mark_dirty);
        sw.connect_active_notify(move |_| dirty());
    }
    for entry in [
        &cli_model_row,
        &gcp_project_row,
        &gcp_location_row,
        &perm_allow_row,
        &perm_ask_row,
        &perm_deny_row,
        &custom_acp_row,
        &add_dirs_row,
        &agent_name_row,
        &cli_scheme_row,
        &status_line_cmd_row,
        &title_cmd_row,
    ] {
        let dirty = Rc::clone(&mark_dirty);
        entry.connect_changed(move |_| dirty());
    }

    // Keep permissions expander subtitle fresh as user edits rules
    {
        let a_weak = perm_allow_row.downgrade();
        let ask_weak = perm_ask_row.downgrade();
        let d_weak = perm_deny_row.downgrade();
        let exp_weak = perms_exp.downgrade();
        let sync_perms = Rc::new(move || {
            if let (Some(a), Some(ask), Some(d), Some(exp)) = (
                a_weak.upgrade(),
                ask_weak.upgrade(),
                d_weak.upgrade(),
                exp_weak.upgrade(),
            ) {
                exp.set_subtitle(&format_permissions_summary(
                    parse_comma_list(&a.text()).len(),
                    parse_comma_list(&ask.text()).len(),
                    parse_comma_list(&d.text()).len(),
                ));
            }
        });
        for e in [&perm_allow_row, &perm_ask_row, &perm_deny_row] {
            let s = Rc::clone(&sync_perms);
            e.connect_changed(move |_| s());
        }
    }

    AgentPageState {
        page: agent_page,
        apply_btn: banner.button,
        sandbox_row,
        tool_perm_row,
        agent_mode_row,
        non_ws_row,
        cli_model_row,
        effort_row,
        provider_row,
        gcp_project_row,
        gcp_location_row,
        perm_allow_row,
        perm_ask_row,
        perm_deny_row,
        profile_row,
        custom_acp_row,
        pps_row,
        default_cust_row,
        disable_tel_row,
        add_dirs_row,
        agent_name_row,
        cli_scheme_row,
        status_line_en_row,
        status_line_cmd_row,
        title_en_row,
        title_cmd_row,
    }
}
