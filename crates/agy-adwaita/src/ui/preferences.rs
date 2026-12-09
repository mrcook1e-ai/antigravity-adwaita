use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use agy_acp::{DEFAULT_NO_PROXY, PoolProxyEntry, ProxyConfig, ProxyMode, load_agy_proxy_pool};
use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::customizations::{
    CustomizationScope, add_mcp_server, discover_customizations, global_mcp_config_path,
    global_skills_json_path, remove_mcp_server, set_mcp_server_enabled, set_skill_enabled,
    workspace_skills_json_path,
};
use crate::state::{
    AcpProfileKind, AgentModePolicy, AgyCliSettings, AppSettings, ChatWidthPref, ColorSchemePref,
    EffortPolicy, ModelProviderPolicy, QuotaPollPref, SandboxMode, SendKeyPref,
    ToolPermissionPolicy, compact_path, default_wire_log_path, format_comma_list,
    parse_comma_list, truncate_chars,
};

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
    status_subtitle: &str,
    initial_page: PreferencesPageTarget,
    callbacks: PreferencesCallbacks,
) {
    let dialog = adw::PreferencesDialog::builder()
        .title("Настройки")
        .search_enabled(true)
        .content_width(720)
        .content_height(660)
        .build();

    let draft = Rc::new(RefCell::new(current.clone()));
    let draft_cli = Rc::new(RefCell::new(current_cli.clone()));
    let on_live = Rc::new(callbacks.on_live_settings_changed);
    let on_apply = Rc::new(callbacks.on_apply_connection);
    let on_open_file = Rc::new(callbacks.on_open_file);
    let on_preview_file = Rc::new(callbacks.on_preview_file);
    let on_toggle_mcp_cli = Rc::new(callbacks.on_toggle_mcp_cli);
    let on_toggle_plugin_cli = Rc::new(callbacks.on_toggle_plugin_cli);
    let on_toast = Rc::new(callbacks.on_toast);
    let on_restore = Rc::new(callbacks.on_restore_hidden_sessions);

    // =========================================================================
    // Page 1: Агент и права (Sandbox, agy settings.json, ACP process flags)
    // =========================================================================
    let agent_page = adw::PreferencesPage::builder()
        .name("agent")
        .title("Агент и права")
        .icon_name("security-high-symbolic")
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

    // --- CLI Model, Effort & Provider Group ---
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

    // --- Granular Permissions Group ---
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

    // --- ACP Backend Profile Group ---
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
            custom_ref.set_visible(matches!(
                AcpProfileKind::from_index(r.selected()),
                AcpProfileKind::Custom
            ));
        });
    }

    profile_group.add(&profile_row);
    profile_group.add(&custom_acp_row);
    agent_page.add(&profile_group);

    // --- ACP Process & Customizations Group ---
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
        .icon_name("folder-new-symbolic")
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

    // --- CLI TUI Extra Settings (`colorScheme`, `statusLine`, `title`) ---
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
        .build();
    let title_en_row = adw::SwitchRow::builder()
        .title("Динамический заголовок терминала (title.enabled)")
        .active(current_cli.title_enabled)
        .build();
    let title_cmd_row = adw::EntryRow::builder()
        .title("Скрипт title.command")
        .text(current_cli.title_command.as_deref().unwrap_or(""))
        .build();

    cli_tui_exp.add_row(&cli_scheme_row);
    cli_tui_exp.add_row(&status_line_en_row);
    cli_tui_exp.add_row(&status_line_cmd_row);
    cli_tui_exp.add_row(&title_en_row);
    cli_tui_exp.add_row(&title_cmd_row);
    cli_tui_group.add(&cli_tui_exp);
    agent_page.add(&cli_tui_group);

    let status_escaped = gtk::glib::markup_escape_text(status_subtitle);

    // Apply row on Page 1
    let agent_apply_group = adw::PreferencesGroup::new();
    let agent_apply_btn = gtk::Button::builder()
        .label("Применить и переподключить")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    let agent_status_row = adw::ActionRow::builder()
        .title("Текущее подключение")
        .subtitle(status_escaped.as_str())
        .build();
    agent_status_row.add_suffix(&agent_apply_btn);
    agent_apply_group.add(&agent_status_row);
    agent_page.add(&agent_apply_group);

    // =========================================================================
    // Page 2: MCP и навыки (MCP servers, Skills, Plugins — enable/disable)
    // =========================================================================
    let ext_page = adw::PreferencesPage::builder()
        .name("extensions")
        .title("MCP и навыки")
        .icon_name("application-x-addon-symbolic")
        .build();

    let inventory = discover_customizations(workspace_cwd.as_deref());

    // --- MCP Servers Group ---
    let mcp_group = adw::PreferencesGroup::builder()
        .title("MCP-серверы")
        .description("Включение и отключение серверов из ~/.gemini/config/mcp_config.json и проекта")
        .build();

    let mcp_list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();

    let render_mcp_rows: Rc<dyn Fn(&gtk::Box)> = {
        let ws_opt = workspace_cwd.clone();
        let on_mcp_cli = Rc::clone(&on_toggle_mcp_cli);
        let on_toast_c = Rc::clone(&on_toast);
        Rc::new(move |container: &gtk::Box| {
            while let Some(c) = container.first_child() {
                container.remove(&c);
            }
            let inv = discover_customizations(ws_opt.as_deref());
            let list_box = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list"])
                .build();

            if inv.mcp_servers.is_empty() {
                let empty_row = adw::ActionRow::builder()
                    .title("MCP-серверы не настроены")
                    .subtitle("Добавьте сервер ниже или отредактируйте ~/.gemini/config/mcp_config.json")
                    .build();
                list_box.append(&empty_row);
            } else {
                for server in inv.mcp_servers {
                    let sub = format!(
                        "{} · {} · {}",
                        server.scope.label(),
                        server.transport,
                        truncate_chars(&server.summary, 64)
                    );
                    let title_esc = gtk::glib::markup_escape_text(&server.name);
                    let sub_esc = gtk::glib::markup_escape_text(&sub);
                    let row = adw::SwitchRow::builder()
                        .title(title_esc.as_str())
                        .subtitle(sub_esc.as_str())
                        .active(server.enabled)
                        .sensitive(server.editable)
                        .build();

                    if server.editable {
                        let path_c = server.source_path.clone();
                        let name_c = server.name.clone();
                        let is_global = server.scope == CustomizationScope::Global;
                        let cli_cb = Rc::clone(&on_mcp_cli);
                        let toast_cb = Rc::clone(&on_toast_c);
                        row.connect_active_notify(move |sw| {
                            let active = sw.is_active();
                            match set_mcp_server_enabled(&path_c, &name_c, active) {
                                Ok(()) => {
                                    if is_global {
                                        cli_cb(name_c.clone(), active);
                                    } else {
                                        toast_cb(format!(
                                            "MCP «{}» {} (в проекте)",
                                            name_c,
                                            if active { "включён" } else { "отключён" }
                                        ));
                                    }
                                }
                                Err(err) => {
                                    toast_cb(format!("Ошибка mcp_config.json: {err}"));
                                }
                            }
                        });

                        let del_btn = gtk::Button::builder()
                            .icon_name("user-trash-symbolic")
                            .tooltip_text("Удалить MCP-сервер из конфига")
                            .valign(gtk::Align::Center)
                            .css_classes(["flat", "circular"])
                            .build();
                        let path_del = server.source_path.clone();
                        let name_del = server.name.clone();
                        let toast_del = Rc::clone(&on_toast_c);
                        let lb_ref = list_box.clone();
                        let row_ref = row.clone();
                        del_btn.connect_clicked(move |_| {
                            match remove_mcp_server(&path_del, &name_del) {
                                Ok(()) => {
                                    lb_ref.remove(&row_ref);
                                    toast_del(format!("MCP «{name_del}» удалён"));
                                }
                                Err(err) => {
                                    toast_del(format!("Не удалось удалить MCP: {err}"));
                                }
                            }
                        });
                        row.add_suffix(&del_btn);
                    } else {
                        row.set_tooltip_text(Some(
                            "Управляется вместе с родительским плагином ниже",
                        ));
                    }

                    list_box.append(&row);
                }
            }

            container.append(&list_box);
        })
    };
    render_mcp_rows(&mcp_list_box);
    mcp_group.add(&mcp_list_box);

    // Add MCP Server expander
    let add_mcp_exp = adw::ExpanderRow::builder()
        .title("Добавить MCP-сервер")
        .subtitle("Stdio-команда или Streamable HTTP URL → ~/.gemini/config/mcp_config.json")
        .build();
    let new_mcp_name = adw::EntryRow::builder()
        .title("Имя сервера (например, github или sqlite)")
        .build();
    let new_mcp_cmd = adw::EntryRow::builder()
        .title("Команда или URL (например, npx или https://.../mcp)")
        .build();
    let new_mcp_args = adw::EntryRow::builder()
        .title("Аргументы (через пробел, для stdio)")
        .build();
    let add_mcp_action_row = adw::ActionRow::builder()
        .title("Сохранить в глобальный mcp_config.json")
        .build();
    let add_mcp_btn = gtk::Button::builder()
        .label("Добавить")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    add_mcp_action_row.add_suffix(&add_mcp_btn);

    {
        let n_row = new_mcp_name.clone();
        let c_row = new_mcp_cmd.clone();
        let a_row = new_mcp_args.clone();
        let box_ref = mcp_list_box.clone();
        let rerender = Rc::clone(&render_mcp_rows);
        let toast_cb = Rc::clone(&on_toast);
        add_mcp_btn.connect_clicked(move |_| {
            let Some(mcp_path) = global_mcp_config_path() else {
                toast_cb("Не определён путь HOME для mcp_config.json".into());
                return;
            };
            let name = n_row.text().trim().to_string();
            let target = c_row.text().trim().to_string();
            let args: Vec<String> = a_row
                .text()
                .split_whitespace()
                .map(str::to_string)
                .collect();
            match add_mcp_server(&mcp_path, &name, &target, &args) {
                Ok(()) => {
                    n_row.set_text("");
                    c_row.set_text("");
                    a_row.set_text("");
                    rerender(&box_ref);
                    toast_cb(format!(
                        "MCP «{name}» добавлен (переподключите ACP для активации)"
                    ));
                }
                Err(err) => {
                    toast_cb(format!("Не удалось добавить MCP: {err}"));
                }
            }
        });
    }

    add_mcp_exp.add_row(&new_mcp_name);
    add_mcp_exp.add_row(&new_mcp_cmd);
    add_mcp_exp.add_row(&new_mcp_args);
    add_mcp_exp.add_row(&add_mcp_action_row);
    mcp_group.add(&add_mcp_exp);
    ext_page.add(&mcp_group);

    // --- Skills Group ---
    let skills_group = adw::PreferencesGroup::builder()
        .title(format!("Навыки / Skills ({})", inventory.skills.len()))
        .description("Переключение сохраняется в exclude списка skills.json; глаз открывает SKILL.md")
        .build();

    let skills_filter = gtk::SearchEntry::builder()
        .placeholder_text("Фильтр навыков по имени или описанию…")
        .margin_bottom(8)
        .build();
    skills_group.add(&skills_filter);

    let skills_list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();

    let mut skill_filter_items: Vec<(adw::SwitchRow, String)> = Vec::new();
    if inventory.skills.is_empty() {
        let empty = adw::ActionRow::builder()
            .title("Навыки не найдены")
            .subtitle("Проверьте ~/.gemini/config/skills, ~/.agents/skills или .agents/skills")
            .build();
        skills_list_box.append(&empty);
    } else {
        for skill in &inventory.skills {
            let sub = if skill.description.is_empty() {
                skill.scope.label()
            } else {
                format!(
                    "{} · {}",
                    skill.scope.label(),
                    truncate_chars(&skill.description, 88)
                )
            };
            let title_esc = gtk::glib::markup_escape_text(&skill.name);
            let sub_esc = gtk::glib::markup_escape_text(&sub);
            let row = adw::SwitchRow::builder()
                .title(title_esc.as_str())
                .subtitle(sub_esc.as_str())
                .active(skill.enabled)
                .build();

            let preview_btn = gtk::Button::builder()
                .icon_name("view-reveal-symbolic")
                .tooltip_text("Просмотреть SKILL.md в панели предпросмотра")
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build();
            let md_path = skill.skill_md_path.clone();
            let prev_cb = Rc::clone(&on_preview_file);
            let dlg_for_prev = dialog.downgrade();
            preview_btn.connect_clicked(move |_| {
                prev_cb(md_path.clone());
                if let Some(d) = dlg_for_prev.upgrade() {
                    d.close();
                }
            });
            row.add_suffix(&preview_btn);

            let skill_name = skill.name.clone();
            let target_json = match skill.scope {
                CustomizationScope::Workspace => workspace_cwd
                    .as_deref()
                    .map(workspace_skills_json_path)
                    .or_else(global_skills_json_path),
                _ => global_skills_json_path(),
            };
            let toast_cb = Rc::clone(&on_toast);
            row.connect_active_notify(move |sw| {
                let active = sw.is_active();
                let Some(path) = target_json.as_deref() else {
                    toast_cb("Не удалось определить путь к skills.json".into());
                    return;
                };
                match set_skill_enabled(path, &skill_name, active) {
                    Ok(()) => {
                        toast_cb(format!(
                            "Навык «{}» {} (применится в новой сессии)",
                            skill_name,
                            if active { "включён" } else { "отключён" }
                        ));
                    }
                    Err(err) => {
                        toast_cb(format!("Ошибка skills.json: {err}"));
                    }
                }
            });

            let search_hay = format!(
                "{} {} {}",
                skill.name.to_ascii_lowercase(),
                skill.description.to_ascii_lowercase(),
                skill.scope.label().to_ascii_lowercase()
            );
            skill_filter_items.push((row.clone(), search_hay));
            skills_list_box.append(&row);
        }
    }

    skills_filter.connect_search_changed(move |entry| {
        let q = entry.text().trim().to_ascii_lowercase();
        for (row, hay) in &skill_filter_items {
            row.set_visible(q.is_empty() || hay.contains(&q));
        }
    });

    skills_group.add(&skills_list_box);
    ext_page.add(&skills_group);

    // --- Plugins Group ---
    if !inventory.plugins.is_empty() {
        let plugins_group = adw::PreferencesGroup::builder()
            .title(format!("Плагины ({})", inventory.plugins.len()))
            .description("Пакеты навыков, правил и MCP-серверов (agy plugin enable/disable)")
            .build();

        for plugin in &inventory.plugins {
            let mut meta = vec![plugin.scope.label()];
            if plugin.skills_count > 0 {
                meta.push(format!("навыков: {}", plugin.skills_count));
            }
            if plugin.mcp_count > 0 {
                meta.push(format!("MCP: {}", plugin.mcp_count));
            }
            let sub = if plugin.description.is_empty() {
                meta.join(" · ")
            } else {
                format!(
                    "{} — {}",
                    meta.join(" · "),
                    truncate_chars(&plugin.description, 72)
                )
            };
            let title_esc = gtk::glib::markup_escape_text(&plugin.name);
            let sub_esc = gtk::glib::markup_escape_text(&sub);
            let row = adw::SwitchRow::builder()
                .title(title_esc.as_str())
                .subtitle(sub_esc.as_str())
                .active(plugin.enabled)
                .build();
            let dir_name = plugin.dir_name.clone();
            let plugin_cb = Rc::clone(&on_toggle_plugin_cli);
            row.connect_active_notify(move |sw| {
                plugin_cb(dir_name.clone(), sw.is_active());
            });
            plugins_group.add(&row);
        }

        ext_page.add(&plugins_group);
    }

    let ext_apply_group = adw::PreferencesGroup::new();
    let ext_apply_btn = gtk::Button::builder()
        .label("Переподключить ACP")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    let ext_apply_row = adw::ActionRow::builder()
        .title("Применить изменения MCP и навыков")
        .subtitle("Запускает обновлённый процесс agy acp для подхвата новых инструментов")
        .build();
    ext_apply_row.add_suffix(&ext_apply_btn);
    ext_apply_group.add(&ext_apply_row);
    ext_page.add(&ext_apply_group);

    // =========================================================================
    // Page 2: Сеть и прокси
    // =========================================================================
    let net_page = adw::PreferencesPage::builder()
        .name("network")
        .title("Сеть и прокси")
        .icon_name("network-server-symbolic")
        .build();

    let proxy_group = adw::PreferencesGroup::builder()
        .title("Нативный прокси")
        .description("Встроенная поддержка пула ~/.antigravity_tools/gui_config.json (как agy-proxied)")
        .build();

    let proxy_modes = gtk::StringList::new(&[
        "Agy Pool (gui_config.json)",
        "Вручную (URL)",
        "Системный прокси",
        "Напрямую (без прокси)",
    ]);
    let initial_proxy_idx = match current.proxy.mode {
        ProxyMode::AgyPool { .. } => 0,
        ProxyMode::Manual { .. } => 1,
        ProxyMode::System => 2,
        ProxyMode::Direct => 3,
    };
    let proxy_mode_row = adw::ComboRow::builder()
        .title("Режим прокси")
        .model(&proxy_modes)
        .selected(initial_proxy_idx)
        .build();

    let pool_path = default_agy_pool_path(&current.proxy.mode);
    let pool_entries: Vec<PoolProxyEntry> = pool_path
        .as_deref()
        .and_then(|p| load_agy_proxy_pool(p).ok())
        .unwrap_or_default();

    let mut pool_labels = vec!["Авто (первый включённый)".to_string()];
    let mut pool_names: Vec<Option<String>> = vec![None];
    for entry in &pool_entries {
        if entry.url.is_empty() {
            continue;
        }
        let name_part = entry.name.as_deref().unwrap_or("Unnamed");
        let state_suffix = if entry.enabled { "" } else { " [выкл]" };
        pool_labels.push(format!(
            "{name_part} · {}{state_suffix}",
            entry.redacted_url()
        ));
        pool_names.push(entry.name.clone());
    }
    let pool_label_refs: Vec<&str> = pool_labels.iter().map(String::as_str).collect();
    let pool_model = gtk::StringList::new(&pool_label_refs);

    let initial_preferred_name = match &current.proxy.mode {
        ProxyMode::AgyPool { preferred_name, .. } => preferred_name.clone(),
        _ => None,
    };
    let initial_pool_idx = initial_preferred_name
        .as_deref()
        .and_then(|target| {
            pool_names
                .iter()
                .position(|n| n.as_deref() == Some(target))
        })
        .unwrap_or(0) as u32;

    let pool_sub_esc = gtk::glib::markup_escape_text(
        &pool_path
            .as_ref()
            .map(|p| compact_path(p))
            .unwrap_or_else(|| "~/.antigravity_tools/gui_config.json".to_string()),
    );
    let pool_node_row = adw::ComboRow::builder()
        .title("Узел из пула")
        .subtitle(pool_sub_esc.as_str())
        .model(&pool_model)
        .selected(initial_pool_idx)
        .visible(initial_proxy_idx == 0)
        .build();

    let initial_manual_url = match &current.proxy.mode {
        ProxyMode::Manual { url } => url.clone(),
        _ => String::new(),
    };
    let manual_url_row = adw::EntryRow::builder()
        .title("URL прокси (http://, socks5://)")
        .text(&initial_manual_url)
        .visible(initial_proxy_idx == 1)
        .build();

    let no_proxy_row = adw::EntryRow::builder()
        .title("NO_PROXY (через запятую)")
        .text(
            current
                .proxy
                .no_proxy
                .as_deref()
                .unwrap_or(DEFAULT_NO_PROXY),
        )
        .visible(initial_proxy_idx == 0 || initial_proxy_idx == 1)
        .build();

    let disable_update_row = adw::SwitchRow::builder()
        .title("Отключить автообновление CLI")
        .subtitle("Экспортировать AGY_CLI_DISABLE_AUTO_UPDATE=true при работе через прокси")
        .active(current.proxy.disable_auto_update)
        .visible(initial_proxy_idx == 0 || initial_proxy_idx == 1)
        .build();

    proxy_group.add(&proxy_mode_row);
    proxy_group.add(&pool_node_row);
    proxy_group.add(&manual_url_row);
    proxy_group.add(&no_proxy_row);
    proxy_group.add(&disable_update_row);
    net_page.add(&proxy_group);

    let pool_vis = pool_node_row.clone();
    let manual_vis = manual_url_row.clone();
    let noproxy_vis = no_proxy_row.clone();
    let upd_vis = disable_update_row.clone();
    proxy_mode_row.connect_selected_notify(move |row| {
        let sel = row.selected();
        pool_vis.set_visible(sel == 0);
        manual_vis.set_visible(sel == 1);
        noproxy_vis.set_visible(sel == 0 || sel == 1);
        upd_vis.set_visible(sel == 0 || sel == 1);
    });

    let net_apply_group = adw::PreferencesGroup::new();
    let net_apply_btn = gtk::Button::builder()
        .label("Применить и переподключить")
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    let net_status_row = adw::ActionRow::builder()
        .title("Текущее подключение")
        .subtitle(status_escaped.as_str())
        .build();
    net_status_row.add_suffix(&net_apply_btn);
    net_apply_group.add(&net_status_row);
    net_page.add(&net_apply_group);

    // =========================================================================
    // Page 3: Чат и интерфейс (All live — instant feedback!)
    // =========================================================================
    let ui_page = adw::PreferencesPage::builder()
        .name("interface")
        .title("Чат и интерфейс")
        .icon_name("preferences-desktop-appearance-symbolic")
        .build();

    let theme_group = adw::PreferencesGroup::builder()
        .title("Оформление")
        .description("Изменения применяются мгновенно без переподключения")
        .build();

    let theme_model = gtk::StringList::new(&["Системная", "Светлая", "Тёмная"]);
    let theme_row = adw::ComboRow::builder()
        .title("Цветовая схема")
        .model(&theme_model)
        .selected(current.color_scheme.to_index())
        .build();

    let width_model = gtk::StringList::new(&[
        "Компактная (680 px)",
        "Стандартная (760 px)",
        "Широкая (920 px)",
    ]);
    let width_row = adw::ComboRow::builder()
        .title("Ширина ленты чата")
        .model(&width_model)
        .selected(current.chat_width.to_index())
        .build();

    theme_group.add(&theme_row);
    theme_group.add(&width_row);
    ui_page.add(&theme_group);

    let render_group = adw::PreferencesGroup::builder()
        .title("Отображение ответов")
        .build();

    let smooth_row = adw::SwitchRow::builder()
        .title("Плавный вывод текста (60 FPS)")
        .subtitle("Сглаживать появление чанков при стриминге ответа")
        .active(current.smooth_streaming)
        .build();

    let thinking_row = adw::SwitchRow::builder()
        .title("Показывать рассуждения (Thinking)")
        .subtitle("Отображать сворачиваемые блоки размышлений модели")
        .active(current.show_thinking)
        .build();

    let line_nums_row = adw::SwitchRow::builder()
        .title("Номера строк в блоках кода")
        .subtitle("Применяется ко всем новым блокам кода")
        .active(current.code_line_numbers)
        .build();

    render_group.add(&smooth_row);
    render_group.add(&thinking_row);
    render_group.add(&line_nums_row);
    ui_page.add(&render_group);

    let input_group = adw::PreferencesGroup::builder()
        .title("Ввод сообщений")
        .build();

    let send_key_model = gtk::StringList::new(&[
        "Enter (Shift+Enter — перенос строки)",
        "Ctrl+Enter (Enter — перенос строки)",
    ]);
    let send_key_row = adw::ComboRow::builder()
        .title("Отправка сообщения")
        .model(&send_key_model)
        .selected(current.send_key.to_index())
        .build();

    input_group.add(&send_key_row);
    ui_page.add(&input_group);

    // =========================================================================
    // Page 4: Система и данные
    // =========================================================================
    let sys_page = adw::PreferencesPage::builder()
        .name("system")
        .title("Система и данные")
        .icon_name("emblem-system-symbolic")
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

    let cli_cfg_path = AgyCliSettings::settings_path();
    let cli_sub_esc = gtk::glib::markup_escape_text(
        &cli_cfg_path
            .as_ref()
            .map(|p| compact_path(p))
            .unwrap_or_else(|| "~/.gemini/antigravity-cli/settings.json".to_string()),
    );
    let cli_file_row = adw::ActionRow::builder()
        .title("Конфигурация agy CLI")
        .subtitle(cli_sub_esc.as_str())
        .build();
    let open_cli_btn = gtk::Button::builder()
        .label("Открыть")
        .valign(gtk::Align::Center)
        .sensitive(cli_cfg_path.is_some())
        .build();
    cli_file_row.add_suffix(&open_cli_btn);

    let app_cfg_path = AppSettings::config_path();
    let app_sub_esc = gtk::glib::markup_escape_text(
        &app_cfg_path
            .as_ref()
            .map(|p| compact_path(p))
            .unwrap_or_else(|| "~/.config/agy-adwaita/config.json".to_string()),
    );
    let app_file_row = adw::ActionRow::builder()
        .title("Конфигурация Agy Desktop")
        .subtitle(app_sub_esc.as_str())
        .build();
    let open_app_btn = gtk::Button::builder()
        .label("Открыть")
        .valign(gtk::Align::Center)
        .sensitive(app_cfg_path.is_some())
        .build();
    app_file_row.add_suffix(&open_app_btn);

    let mcp_cfg_path = global_mcp_config_path();
    let mcp_sub_esc = gtk::glib::markup_escape_text(
        &mcp_cfg_path
            .as_ref()
            .map(|p| compact_path(p))
            .unwrap_or_else(|| "~/.gemini/config/mcp_config.json".to_string()),
    );
    let mcp_file_row = adw::ActionRow::builder()
        .title("Конфигурация MCP-серверов")
        .subtitle(mcp_sub_esc.as_str())
        .build();
    let open_mcp_btn = gtk::Button::builder()
        .label("Открыть")
        .valign(gtk::Align::Center)
        .sensitive(mcp_cfg_path.is_some())
        .build();
    mcp_file_row.add_suffix(&open_mcp_btn);

    let skills_cfg_path = global_skills_json_path();
    let skills_sub_esc = gtk::glib::markup_escape_text(
        &skills_cfg_path
            .as_ref()
            .map(|p| compact_path(p))
            .unwrap_or_else(|| "~/.gemini/config/skills.json".to_string()),
    );
    let skills_file_row = adw::ActionRow::builder()
        .title("Манифест навыков (skills.json)")
        .subtitle(skills_sub_esc.as_str())
        .build();
    let open_skills_btn = gtk::Button::builder()
        .label("Открыть")
        .valign(gtk::Align::Center)
        .sensitive(skills_cfg_path.is_some())
        .build();
    skills_file_row.add_suffix(&open_skills_btn);

    diag_group.add(&wire_row);
    diag_group.add(&hidden_row);
    diag_group.add(&cli_file_row);
    diag_group.add(&mcp_file_row);
    diag_group.add(&skills_file_row);
    diag_group.add(&app_file_row);
    sys_page.add(&diag_group);

    dialog.add(&agent_page);
    dialog.add(&ext_page);
    dialog.add(&net_page);
    dialog.add(&ui_page);
    dialog.add(&sys_page);

    let initial_name = match initial_page {
        PreferencesPageTarget::Agent => "agent",
        PreferencesPageTarget::Extensions => "extensions",
    };
    dialog.set_visible_page_name(initial_name);

    // =========================================================================
    // Live UI / System Signals (instant save & apply)
    // =========================================================================
    let emit_live = {
        let draft_ref = Rc::clone(&draft);
        let live_cb = Rc::clone(&on_live);
        Rc::new(move |mutate: &dyn Fn(&mut AppSettings)| {
            let updated = {
                let mut d = draft_ref.borrow_mut();
                mutate(&mut d);
                d.clone()
            };
            live_cb(updated);
        })
    };

    {
        let emit = Rc::clone(&emit_live);
        theme_row.connect_selected_notify(move |row| {
            let pref = ColorSchemePref::from_index(row.selected());
            apply_color_scheme(pref);
            emit(&move |s| s.color_scheme = pref);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        width_row.connect_selected_notify(move |row| {
            let pref = ChatWidthPref::from_index(row.selected());
            emit(&move |s| s.chat_width = pref);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        smooth_row.connect_active_notify(move |row| {
            let val = row.is_active();
            emit(&move |s| s.smooth_streaming = val);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        let cli_ref = Rc::clone(&draft_cli);
        thinking_row.connect_active_notify(move |row| {
            let val = row.is_active();
            {
                let mut cli = cli_ref.borrow_mut();
                cli.show_thinking = val;
                if let Err(err) = cli.save() {
                    tracing::warn!(error = %err, "Failed to persist showThinking to settings.json");
                }
            }
            emit(&move |s| s.show_thinking = val);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        line_nums_row.connect_active_notify(move |row| {
            let val = row.is_active();
            emit(&move |s| s.code_line_numbers = val);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        send_key_row.connect_selected_notify(move |row| {
            let pref = SendKeyPref::from_index(row.selected());
            emit(&move |s| s.send_key = pref);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        tray_row.connect_active_notify(move |row| {
            let val = row.is_active();
            emit(&move |s| s.show_tray_indicator = val);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        let cli_ref = Rc::clone(&draft_cli);
        notif_row.connect_active_notify(move |row| {
            let val = row.is_active();
            {
                let mut cli = cli_ref.borrow_mut();
                cli.notifications = val;
                if let Err(err) = cli.save() {
                    tracing::warn!(error = %err, "Failed to persist notifications to settings.json");
                }
            }
            emit(&move |s| s.desktop_notifications = val);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        poll_row.connect_selected_notify(move |row| {
            let pref = QuotaPollPref::from_index(row.selected());
            emit(&move |s| s.quota_poll = pref);
        });
    }
    {
        let emit = Rc::clone(&emit_live);
        wire_row.connect_active_notify(move |row| {
            let val = row.is_active();
            emit(&move |s| s.wire_log_enabled = val);
        });
    }

    // Restore hidden chats & open config files
    {
        let restore_cb = Rc::clone(&on_restore);
        let row_ref = hidden_row.clone();
        restore_btn.connect_clicked(move |btn| {
            let restored = restore_cb();
            btn.set_sensitive(false);
            row_ref.set_subtitle(&format!("Восстановлено чатов: {restored}"));
        });
    }
    if let Some(path) = cli_cfg_path {
        let open_cb = Rc::clone(&on_open_file);
        open_cli_btn.connect_clicked(move |_| open_cb(path.clone()));
    }
    if let Some(path) = mcp_cfg_path {
        let open_cb = Rc::clone(&on_open_file);
        open_mcp_btn.connect_clicked(move |_| open_cb(path.clone()));
    }
    if let Some(path) = skills_cfg_path {
        let open_cb = Rc::clone(&on_open_file);
        open_skills_btn.connect_clicked(move |_| open_cb(path.clone()));
    }
    if let Some(path) = app_cfg_path {
        let open_cb = Rc::clone(&on_open_file);
        open_app_btn.connect_clicked(move |_| open_cb(path.clone()));
    }

    // =========================================================================
    // Shared "Применить и переподключить" handler (used on Page 1 and Page 2)
    // =========================================================================
    let existing_pool_cfg_path = match current.proxy.mode {
        ProxyMode::AgyPool { config_path, .. } => config_path,
        _ => None,
    };
    let dlg_weak = dialog.downgrade();
    let trigger_apply = Rc::new(move || {
        let mut settings = draft.borrow().clone();
        settings.acp_profile = AcpProfileKind::from_index(profile_row.selected());
        settings.custom_acp_command = opt_trimmed(&custom_acp_row.text());
        settings.sandbox_mode = SandboxMode::from_index(sandbox_row.selected());
        settings.process_per_session = pps_row.is_active();
        settings.include_default_customizations = default_cust_row.is_active();
        settings.disable_telemetry = disable_tel_row.is_active();
        settings.additional_dirs = parse_comma_list(&add_dirs_row.text());
        let agent_txt = agent_name_row.text().trim().to_string();
        settings.agent_name = if agent_txt.is_empty() {
            None
        } else {
            Some(agent_txt)
        };
        settings.wire_log_enabled = wire_row.is_active();

        let no_proxy_txt = no_proxy_row.text().trim().to_string();
        let no_proxy = if no_proxy_txt.is_empty() || no_proxy_txt == DEFAULT_NO_PROXY {
            None
        } else {
            Some(no_proxy_txt)
        };
        let disable_auto_update = disable_update_row.is_active();

        let mode = match proxy_mode_row.selected() {
            0 => {
                let preferred_name = pool_names
                    .get(pool_node_row.selected() as usize)
                    .cloned()
                    .flatten();
                ProxyMode::AgyPool {
                    config_path: existing_pool_cfg_path.clone(),
                    preferred_name,
                }
            }
            1 => ProxyMode::Manual {
                url: manual_url_row.text().trim().to_string(),
            },
            3 => ProxyMode::Direct,
            _ => ProxyMode::System,
        };

        settings.proxy = ProxyConfig {
            mode,
            no_proxy,
            disable_auto_update,
        };

        let mut cli = draft_cli.borrow().clone();
        cli.enable_terminal_sandbox = settings.sandbox_mode.uses_sandbox_flag();
        cli.tool_permission = ToolPermissionPolicy::from_index(tool_perm_row.selected());
        cli.agent_mode = AgentModePolicy::from_index(agent_mode_row.selected());
        cli.allow_non_workspace_access = non_ws_row.is_active();
        cli.model = opt_trimmed(&cli_model_row.text());
        cli.effort = EffortPolicy::from_index(effort_row.selected());
        cli.model_provider = ModelProviderPolicy::from_index(provider_row.selected());
        cli.gcp_project = opt_trimmed(&gcp_project_row.text());
        cli.gcp_location = opt_trimmed(&gcp_location_row.text());
        cli.cli_color_scheme = opt_trimmed(&cli_scheme_row.text());
        cli.status_line_enabled = status_line_en_row.is_active();
        cli.status_line_command = opt_trimmed(&status_line_cmd_row.text());
        cli.title_enabled = title_en_row.is_active();
        cli.title_command = opt_trimmed(&title_cmd_row.text());
        cli.permissions_allow = parse_comma_list(&perm_allow_row.text());
        cli.permissions_ask = parse_comma_list(&perm_ask_row.text());
        cli.permissions_deny = parse_comma_list(&perm_deny_row.text());
        cli.show_thinking = settings.show_thinking;
        cli.notifications = settings.desktop_notifications;

        on_apply(settings, cli);
        if let Some(d) = dlg_weak.upgrade() {
            d.close();
        }
    });

    {
        let apply1 = Rc::clone(&trigger_apply);
        agent_apply_btn.connect_clicked(move |_| apply1());
    }
    {
        let apply_ext = Rc::clone(&trigger_apply);
        ext_apply_btn.connect_clicked(move |_| apply_ext());
    }
    {
        let apply2 = Rc::clone(&trigger_apply);
        net_apply_btn.connect_clicked(move |_| apply2());
    }

    dialog.present(Some(parent));
}

fn opt_trimmed(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn default_agy_pool_path(mode: &ProxyMode) -> Option<PathBuf> {
    if let ProxyMode::AgyPool {
        config_path: Some(p),
        ..
    } = mode
    {
        return Some(p.clone());
    }
    std::env::var("AGY_CONFIG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".antigravity_tools/gui_config.json"))
        })
}
