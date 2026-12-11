use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{
    AcpProfileKind, AgentModePolicy, AgyCliSettings, AppSettings, EffortPolicy,
    ModelProviderPolicy, SandboxMode, ToolPermissionPolicy, format_comma_list, parse_comma_list,
};

use super::helpers::{build_apply_group, opt_trimmed};

/// Widget state for Page 1 ("Агент и права") read during "Применить и переподключить".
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

/// Builds Page 1 ("Агент и права") covering Sandbox, `agy settings.json` policies/model/effort/GCP/rules, and ACP flags.
pub(super) fn build_agent_page(
    parent: &adw::ApplicationWindow,
    current: &AppSettings,
    current_cli: &AgyCliSettings,
    status_escaped: &str,
) -> AgentPageState {
    let agent_page = adw::PreferencesPage::builder()
        .name("agent")
        .title("Агент и права")
        .icon_name("agy-sandbox-symbolic")
        .build();

    let policy_group = adw::PreferencesGroup::builder()
        .title("Песочница и политика выполнения")
        .description("Флаги запуска agy acp и глобальные параметры ~/.gemini/antigravity-cli/settings.json")
        .build();

    let sandbox_model = gtk::StringList::new(&[
        "Включена (--sandbox)",
        "Отключена (с подтверждением действий)",
        "Авто-апрув (--dangerously-skip-permissions)",
    ]);
    let sandbox_row = adw::ComboRow::builder()
        .title("Тип песочницы")
        .subtitle("Изоляция терминала и инструментов при запуске agy acp")
        .model(&sandbox_model)
        .selected(current.sandbox_mode.to_index())
        .build();

    let tool_perm_model = gtk::StringList::new(&[
        "Запрашивать подтверждение (request-review)",
        "Авто в песочнице (proceed-in-sandbox)",
        "Строгий режим (strict)",
        "Всегда выполнять (always-proceed)",
    ]);
    let tool_perm_row = adw::ComboRow::builder()
        .title("Политика инструментов")
        .subtitle("toolPermission в settings.json")
        .model(&tool_perm_model)
        .selected(current_cli.tool_permission.to_index())
        .build();

    let agent_mode_model = gtk::StringList::new(&[
        "По умолчанию (request-review)",
        "Авто (auto)",
        "Принимать правки (accept-edits)",
        "Режим плана (plan)",
    ]);
    let agent_mode_row = adw::ComboRow::builder()
        .title("Режим агента по умолчанию")
        .subtitle("agentMode в settings.json")
        .model(&agent_mode_model)
        .selected(current_cli.agent_mode.to_index())
        .build();

    let non_ws_row = adw::SwitchRow::builder()
        .title("Доступ к файлам вне проекта")
        .subtitle("allowNonWorkspaceAccess — разрешить чтение/запись вне корня проекта без запроса")
        .active(current_cli.allow_non_workspace_access)
        .build();

    policy_group.add(&sandbox_row);
    policy_group.add(&tool_perm_row);
    policy_group.add(&agent_mode_row);
    policy_group.add(&non_ws_row);
    agent_page.add(&policy_group);

    let model_group = adw::PreferencesGroup::builder()
        .title("Модель и провайдер (settings.json)")
        .description("Параметры по умолчанию для новых сессий agy CLI / ACP")
        .build();

    let cli_model_row = adw::EntryRow::builder()
        .title("Модель по умолчанию (model, опционально)")
        .text(current_cli.model.as_deref().unwrap_or(""))
        .build();

    let effort_model = gtk::StringList::new(&[
        "По умолчанию",
        "Низкий (low)",
        "Средний (medium)",
        "Высокий (high)",
        "Очень высокий (xhigh)",
        "Максимум (max)",
    ]);
    let effort_row = adw::ComboRow::builder()
        .title("Глубина рассуждений (effort)")
        .model(&effort_model)
        .selected(current_cli.effort.to_index())
        .build();

    let provider_model = gtk::StringList::new(&[
        "По умолчанию (Google Antigravity)",
        "Google (google)",
        "Gemini API Key (gemini)",
        "Vertex AI / GCP (vertex)",
    ]);
    let provider_row = adw::ComboRow::builder()
        .title("Провайдер моделей (modelProvider)")
        .model(&provider_model)
        .selected(current_cli.model_provider.to_index())
        .build();

    let show_gcp = current_cli.model_provider == ModelProviderPolicy::Vertex
        || current_cli.gcp_project.is_some()
        || current_cli.gcp_location.is_some();
    let gcp_project_row = adw::EntryRow::builder()
        .title("GCP Project ID (gcp.project)")
        .text(current_cli.gcp_project.as_deref().unwrap_or(""))
        .visible(show_gcp)
        .build();
    let gcp_location_row = adw::EntryRow::builder()
        .title("GCP Location (gcp.location, например us-central1)")
        .text(current_cli.gcp_location.as_deref().unwrap_or(""))
        .visible(show_gcp)
        .build();

    let gcp_p_vis = gcp_project_row.clone();
    let gcp_l_vis = gcp_location_row.clone();
    provider_row.connect_selected_notify(move |row| {
        let is_vertex = ModelProviderPolicy::from_index(row.selected()) == ModelProviderPolicy::Vertex;
        gcp_p_vis.set_visible(is_vertex || !gcp_p_vis.text().trim().is_empty());
        gcp_l_vis.set_visible(is_vertex || !gcp_l_vis.text().trim().is_empty());
    });

    model_group.add(&cli_model_row);
    model_group.add(&effort_row);
    model_group.add(&provider_row);
    model_group.add(&gcp_project_row);
    model_group.add(&gcp_location_row);
    agent_page.add(&model_group);

    let perms_group = adw::PreferencesGroup::builder()
        .title("Правила разрешений (permissions)")
        .description("Списки через запятую, например: command(git), unsandboxed(gcloud), write_file(/tmp/out)")
        .build();

    let perm_allow_row = adw::EntryRow::builder()
        .title("Разрешить (allow)")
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

    perms_group.add(&perm_allow_row);
    perms_group.add(&perm_ask_row);
    perms_group.add(&perm_deny_row);
    agent_page.add(&perms_group);

    let profile_group = adw::PreferencesGroup::builder()
        .title("Профиль ACP-бэкенда")
        .description("По умолчанию используется Google Antigravity (agy acp), но можно переключиться на OpenCode или любой совместимый ACP-сервер")
        .build();

    let profile_model = gtk::StringList::new(&[
        "Google Antigravity (agy acp)",
        "OpenCode (opencode acp)",
        "Пользовательский ACP-сервер",
    ]);
    let profile_row = adw::ComboRow::builder()
        .title("Активный ACP-сервер")
        .model(&profile_model)
        .selected(current.acp_profile.to_index())
        .build();

    let custom_acp_row = adw::EntryRow::builder()
        .title("Команда запуска (для пользовательского профиля)")
        .text(current.custom_acp_command.as_deref().unwrap_or(""))
        .visible(matches!(current.acp_profile, AcpProfileKind::Custom))
        .build();
    {
        let custom_ref = custom_acp_row.clone();
        profile_row.connect_selected_notify(move |r| {
            let is_custom = matches!(
                AcpProfileKind::from_index(r.selected()),
                AcpProfileKind::Custom
            );
            custom_ref.set_visible(is_custom);
            if !is_custom {
                custom_ref.remove_css_class("error");
            }
        });
    }
    custom_acp_row.connect_changed(|r| {
        if !r.text().trim().is_empty() {
            r.remove_css_class("error");
        }
    });

    profile_group.add(&profile_row);
    profile_group.add(&custom_acp_row);
    agent_page.add(&profile_group);

    let proc_group = adw::PreferencesGroup::builder()
        .title("Процесс ACP и кастомизации")
        .build();

    let pps_row = adw::SwitchRow::builder()
        .title("Изоляция процессов на сессию")
        .subtitle("Передавать --process-per-session при запуске agy acp")
        .active(current.process_per_session)
        .build();

    let default_cust_row = adw::SwitchRow::builder()
        .title("Встроенные навыки и кастомизации")
        .subtitle("Флаг --include-default-customizations (скиллы, правила, плагины)")
        .active(current.include_default_customizations)
        .build();

    let disable_tel_row = adw::SwitchRow::builder()
        .title("Отключить телеметрию CLI")
        .subtitle("Передавать --disable-telemetry при запуске agy acp")
        .active(current.disable_telemetry)
        .build();

    let add_dirs_row = adw::EntryRow::builder()
        .title("Дополнительные папки (--add-dir, через запятую)")
        .text(format_comma_list(&current.additional_dirs))
        .build();
    let add_dir_pick_btn = gtk::Button::builder()
        .icon_name("agy-folder-plus-symbolic")
        .tooltip_text("Выбрать и добавить папку")
        .valign(gtk::Align::Center)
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
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        let mut dirs = parse_comma_list(&r.text());
                        let s = p.to_string_lossy().into_owned();
                        if !dirs.iter().any(|d| d == &s) {
                            dirs.push(s);
                            r.set_text(&format_comma_list(&dirs));
                        }
                    }
                }
            });
        });
    }
    add_dirs_row.add_suffix(&add_dir_pick_btn);

    let agent_name_row = adw::EntryRow::builder()
        .title("Агент (--agent, опционально)")
        .text(current.agent_name.as_deref().unwrap_or(""))
        .build();

    proc_group.add(&pps_row);
    proc_group.add(&default_cust_row);
    proc_group.add(&disable_tel_row);
    proc_group.add(&add_dirs_row);
    proc_group.add(&agent_name_row);
    agent_page.add(&proc_group);

    let cli_tui_group = adw::PreferencesGroup::builder()
        .title("Дополнительные параметры CLI TUI")
        .description("Хранятся в ~/.gemini/antigravity-cli/settings.json")
        .build();
    let cli_tui_exp = adw::ExpanderRow::builder()
        .title("Оформление и скрипты терминального CLI")
        .subtitle("colorScheme, statusLine, title")
        .build();

    let cli_scheme_row = adw::EntryRow::builder()
        .title("Цветовая схема TUI (colorScheme)")
        .text(current_cli.cli_color_scheme.as_deref().unwrap_or(""))
        .build();
    let status_line_en_row = adw::SwitchRow::builder()
        .title("Пользовательская строка статуса (statusLine.enabled)")
        .active(current_cli.status_line_enabled)
        .build();
    let status_line_cmd_row = adw::EntryRow::builder()
        .title("Скрипт statusLine.command")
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
        .title("Динамический заголовок терминала (title.enabled)")
        .active(current_cli.title_enabled)
        .build();
    let title_cmd_row = adw::EntryRow::builder()
        .title("Скрипт title.command")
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
    cli_tui_group.add(&cli_tui_exp);
    agent_page.add(&cli_tui_group);

    let (agent_apply_group, apply_row, apply_btn) =
        build_apply_group("Текущее подключение", status_escaped, "Применить и переподключить");
    agent_page.add(&agent_apply_group);

    // Hint the user in the apply bar as soon as any reconnect-requiring control changes.
    let mark_dirty = {
        let row_c = apply_row.clone();
        std::rc::Rc::new(move || {
            row_c.set_subtitle("Есть несохранённые изменения — нажмите «Применить и переподключить»");
        })
    };
    for combo in [&sandbox_row, &tool_perm_row, &agent_mode_row, &effort_row, &provider_row, &profile_row] {
        let dirty = std::rc::Rc::clone(&mark_dirty);
        combo.connect_selected_notify(move |_| dirty());
    }
    for sw in [&non_ws_row, &pps_row, &default_cust_row, &disable_tel_row, &status_line_en_row, &title_en_row] {
        let dirty = std::rc::Rc::clone(&mark_dirty);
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
        let dirty = std::rc::Rc::clone(&mark_dirty);
        entry.connect_changed(move |_| dirty());
    }

    AgentPageState {
        page: agent_page,
        apply_btn,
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
