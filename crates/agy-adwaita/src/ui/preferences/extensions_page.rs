use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::customizations::{
    CustomizationsInventory, CustomizationScope, add_mcp_server, discover_customizations,
    global_mcp_config_path, global_skills_json_path, remove_mcp_server, set_mcp_server_enabled,
    set_skill_enabled, workspace_skills_json_path,
};
use crate::state::truncate_chars;

use super::helpers::{PreferencesContext, build_apply_group};

/// Builds Page 2 ("MCP и навыки") for live toggling of MCP servers, Skills, and Plugins.
/// Returns the constructed page and its "Переподключить ACP" button.
pub(super) fn build_extensions_page(
    workspace_cwd: Option<&PathBuf>,
    dialog: &adw::PreferencesDialog,
    ctx: &Rc<PreferencesContext>,
) -> (adw::PreferencesPage, gtk::Button) {
    let ext_page = adw::PreferencesPage::builder()
        .name("extensions")
        .title("MCP и навыки")
        .icon_name("application-x-addon-symbolic")
        .build();

    let workspace_owned = workspace_cwd.cloned();
    let inventory = discover_customizations(workspace_owned.as_deref());

    ext_page.add(&build_mcp_group(workspace_owned.clone(), ctx));
    ext_page.add(&build_skills_group(
        &inventory,
        workspace_owned.as_deref(),
        dialog,
        ctx,
    ));

    if !inventory.plugins.is_empty() {
        ext_page.add(&build_plugins_group(&inventory, ctx));
    }

    let (ext_apply_group, ext_apply_btn) = build_apply_group(
        "Применить изменения MCP и навыков",
        "Запускает обновлённый процесс agy acp для подхвата новых инструментов",
        "Переподключить ACP",
    );
    ext_page.add(&ext_apply_group);

    (ext_page, ext_apply_btn)
}

fn build_mcp_group(
    workspace_cwd: Option<PathBuf>,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesGroup {
    let mcp_group = adw::PreferencesGroup::builder()
        .title("MCP-серверы")
        .description("Включение и отключение серверов из ~/.gemini/config/mcp_config.json и проекта")
        .build();

    let mcp_list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();

    let render_mcp_rows: Rc<dyn Fn(&gtk::Box)> = {
        let ws_opt = workspace_cwd;
        let on_mcp_cli = Rc::clone(&ctx.on_toggle_mcp_cli);
        let on_toast_c = Rc::clone(&ctx.on_toast);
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
        let toast_cb = Rc::clone(&ctx.on_toast);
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
    mcp_group
}

fn build_skills_group(
    inventory: &CustomizationsInventory,
    workspace_cwd: Option<&std::path::Path>,
    dialog: &adw::PreferencesDialog,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesGroup {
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
            let prev_cb = Rc::clone(&ctx.on_preview_file);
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
                    .map(workspace_skills_json_path)
                    .or_else(global_skills_json_path),
                _ => global_skills_json_path(),
            };
            let toast_cb = Rc::clone(&ctx.on_toast);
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
    skills_group
}

fn build_plugins_group(
    inventory: &CustomizationsInventory,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesGroup {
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
        let plugin_cb = Rc::clone(&ctx.on_toggle_plugin_cli);
        row.connect_active_notify(move |sw| {
            plugin_cb(dir_name.clone(), sw.is_active());
        });
        plugins_group.add(&row);
    }

    plugins_group
}
