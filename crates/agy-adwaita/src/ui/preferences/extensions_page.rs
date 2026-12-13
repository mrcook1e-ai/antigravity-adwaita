use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::customizations::{
    CustomizationScope, CustomizationsInventory, add_mcp_server, discover_customizations,
    global_mcp_config_path, global_skills_json_path, remove_mcp_server, set_mcp_server_enabled,
    set_skill_enabled, workspace_skills_json_path,
};
use crate::state::{compact_path, truncate_chars};

use super::helpers::{
    ApplyBanner, PreferencesContext, add_row_icon, build_connection_apply_banner, build_header_pill,
};

fn compact_command_summary(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((first, rest)) = trimmed.split_once(char::is_whitespace)
        && first.starts_with('/')
    {
        return format!("{} {}", compact_path(Path::new(first)), rest.trim());
    }
    if trimmed.starts_with('/') {
        return compact_path(Path::new(trimmed));
    }
    trimmed.to_string()
}

fn build_scope_pill(scope: CustomizationScope) -> gtk::Label {
    let label = match scope {
        CustomizationScope::Workspace => "Проект",
        CustomizationScope::Global => "Глобальный",
        CustomizationScope::Builtin => "Встроенный",
        CustomizationScope::Plugin(_) => "Плагин",
    };
    gtk::Label::builder()
        .label(label)
        .valign(gtk::Align::Center)
        .css_classes(["pref-scope-pill"])
        .build()
}

/// Builds Page 2 ("Расширения") for live toggling of MCP servers, Skills, and Plugins.
/// Places a conditional reconnect banner at the top so changes never require scrolling past 20+ skills.
pub(super) fn build_extensions_page(
    workspace_cwd: Option<&PathBuf>,
    dialog: &adw::PreferencesDialog,
    ctx: &Rc<PreferencesContext>,
) -> (adw::PreferencesPage, gtk::Button) {
    let ext_page = adw::PreferencesPage::builder()
        .name("extensions")
        .title("Расширения")
        .icon_name("agy-puzzle-symbolic")
        .build();

    let reconnect_banner = build_connection_apply_banner(
        "Требуется переподключение",
        "Изменения MCP и плагинов применятся после перезапуска ACP",
        "Переподключить",
        "Переподключить",
    );
    reconnect_banner.mark_dirty("Изменения MCP и плагинов применятся после перезапуска ACP");
    reconnect_banner.group.set_visible(false);
    ext_page.add(&reconnect_banner.group);

    let workspace_owned = workspace_cwd.cloned();
    let inventory = discover_customizations(workspace_owned.as_deref());

    ext_page.add(&build_mcp_group(
        &inventory,
        workspace_owned.clone(),
        &reconnect_banner,
        ctx,
    ));
    ext_page.add(&build_skills_group(
        &inventory,
        workspace_owned.as_deref(),
        dialog,
        ctx,
    ));

    if !inventory.plugins.is_empty() {
        ext_page.add(&build_plugins_group(&inventory, &reconnect_banner, ctx));
    }

    (ext_page, reconnect_banner.button)
}

fn build_mcp_group(
    initial_inventory: &CustomizationsInventory,
    workspace_cwd: Option<PathBuf>,
    reconnect_banner: &ApplyBanner,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesGroup {
    let mcp_group = adw::PreferencesGroup::builder()
        .title("MCP-серверы")
        .description("Инструменты из mcp_config.json и конфигурации проекта")
        .build();

    let hdr_suffix = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let count_pill = build_header_pill("0", false);

    let add_toggle_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    let add_ic = gtk::Image::from_icon_name("agy-plus-symbolic");
    add_ic.set_pixel_size(13);
    add_toggle_inner.append(&add_ic);
    add_toggle_inner.append(
        &gtk::Label::builder()
            .label("Добавить")
            .css_classes(["caption"])
            .build(),
    );
    let add_toggle_btn = gtk::ToggleButton::builder()
        .child(&add_toggle_inner)
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .tooltip_text("Добавить новый MCP-сервер")
        .css_classes(["flat"])
        .build();

    hdr_suffix.append(&count_pill);
    hdr_suffix.append(&add_toggle_btn);
    mcp_group.set_header_suffix(Some(&hdr_suffix));

    let mcp_list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();

    let banner_for_render = reconnect_banner.clone();
    let count_pill_weak = count_pill.downgrade();
    let render_mcp_rows: Rc<dyn Fn(&gtk::Box, Option<&CustomizationsInventory>)> = {
        let ws_opt = workspace_cwd;
        let on_mcp_cli = Rc::clone(&ctx.on_toggle_mcp_cli);
        let on_cust_changed = Rc::clone(&ctx.on_customizations_changed);
        let on_toast_c = Rc::clone(&ctx.on_toast);
        Rc::new(
            move |container: &gtk::Box, cached_inv: Option<&CustomizationsInventory>| {
                while let Some(c) = container.first_child() {
                    container.remove(&c);
                }
                let owned_inv;
                let inv = match cached_inv {
                    Some(inv) => inv,
                    None => {
                        owned_inv = discover_customizations(ws_opt.as_deref());
                        &owned_inv
                    }
                };

                let total = inv.mcp_servers.len();
                let enabled = inv.mcp_servers.iter().filter(|s| s.enabled).count();
                if let Some(pill) = count_pill_weak.upgrade() {
                    if total == 0 {
                        pill.set_label("0");
                        pill.remove_css_class("pref-header-pill-accent");
                    } else {
                        pill.set_label(&format!("{enabled} / {total}"));
                        if enabled > 0 {
                            pill.add_css_class("pref-header-pill-accent");
                        } else {
                            pill.remove_css_class("pref-header-pill-accent");
                        }
                    }
                }

                let list_box = gtk::ListBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .css_classes(["boxed-list"])
                    .build();

                if inv.mcp_servers.is_empty() {
                    let empty_row = adw::ActionRow::builder()
                        .title("MCP-серверы не настроены")
                        .subtitle("Нажмите «+ Добавить» сверху, чтобы подключить stdio или HTTP сервер")
                        .build();
                    add_row_icon(&empty_row, "agy-mcp-symbolic");
                    list_box.append(&empty_row);
                } else {
                    for server in &inv.mcp_servers {
                        let clean_summary = compact_command_summary(&server.summary);
                        let sub = format!(
                            "{} · {}",
                            server.transport,
                            truncate_chars(&clean_summary, 58)
                        );
                        let title_esc = gtk::glib::markup_escape_text(&server.name);
                        let sub_esc = gtk::glib::markup_escape_text(&sub);
                        let row = adw::SwitchRow::builder()
                            .title(title_esc.as_str())
                            .subtitle(sub_esc.as_str())
                            .active(server.enabled)
                            .sensitive(server.editable)
                            .build();
                        add_row_icon(&row, "agy-mcp-symbolic");

                        if server.scope != CustomizationScope::Global {
                            row.add_suffix(&build_scope_pill(server.scope.clone()));
                        }

                        if server.editable {
                            let path_c = server.source_path.clone();
                            let name_c = server.name.clone();
                            let is_global = server.scope == CustomizationScope::Global;
                            let cli_cb = Rc::clone(&on_mcp_cli);
                            let cust_cb = Rc::clone(&on_cust_changed);
                            let toast_cb = Rc::clone(&on_toast_c);
                            let banner_grp = banner_for_render.group.downgrade();
                            row.connect_active_notify(move |sw| {
                                let active = sw.is_active();
                                match set_mcp_server_enabled(&path_c, &name_c, active) {
                                    Ok(()) => {
                                        if let Some(bg) = banner_grp.upgrade() {
                                            bg.set_visible(true);
                                        }
                                        cust_cb();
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
                                .icon_name("agy-trash-symbolic")
                                .tooltip_text("Удалить MCP-сервер из конфига")
                                .valign(gtk::Align::Center)
                                .focus_on_click(false)
                                .css_classes(["flat", "circular"])
                                .build();
                            let path_del = server.source_path.clone();
                            let name_del = server.name.clone();
                            let toast_del = Rc::clone(&on_toast_c);
                            let cust_del = Rc::clone(&on_cust_changed);
                            let lb_weak = list_box.downgrade();
                            let row_weak = row.downgrade();
                            let banner_grp_del = banner_for_render.group.downgrade();
                            del_btn.connect_clicked(move |_| {
                                match remove_mcp_server(&path_del, &name_del) {
                                    Ok(()) => {
                                        if let Some(bg) = banner_grp_del.upgrade() {
                                            bg.set_visible(true);
                                        }
                                        if let (Some(lb_ref), Some(row_ref)) =
                                            (lb_weak.upgrade(), row_weak.upgrade())
                                        {
                                            lb_ref.remove(&row_ref);
                                            if lb_ref.first_child().is_none() {
                                                let empty_row = adw::ActionRow::builder()
                                                    .title("MCP-серверы не настроены")
                                                    .subtitle("Нажмите «+ Добавить» сверху, чтобы подключить сервер")
                                                    .build();
                                                add_row_icon(&empty_row, "agy-mcp-symbolic");
                                                lb_ref.append(&empty_row);
                                            }
                                        }
                                        cust_del();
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
            },
        )
    };
    render_mcp_rows(&mcp_list_box, Some(initial_inventory));
    mcp_group.add(&mcp_list_box);

    // Inline add-server form revealed cleanly BELOW the MCP list when «+ Добавить» is clicked
    let add_form_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list", "pref-add-panel"])
        .build();
    let new_mcp_name = adw::EntryRow::builder()
        .title("Имя сервера (например, github или sqlite)")
        .build();
    let new_mcp_cmd = adw::EntryRow::builder()
        .title("Команда или URL (npx или https://.../mcp)")
        .build();
    let new_mcp_args = adw::EntryRow::builder()
        .title("Аргументы (через пробел, для stdio)")
        .build();
    let add_mcp_action_row = adw::ActionRow::builder()
        .title("Новый MCP-сервер")
        .subtitle("Сохранится в ~/.gemini/config/mcp_config.json")
        .build();
    let add_mcp_btn = gtk::Button::builder()
        .label("Сохранить")
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    add_mcp_action_row.add_suffix(&add_mcp_btn);

    add_form_list.append(&new_mcp_name);
    add_form_list.append(&new_mcp_cmd);
    add_form_list.append(&new_mcp_args);
    add_form_list.append(&add_mcp_action_row);

    let add_revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(150)
        .reveal_child(false)
        .child(&add_form_list)
        .build();
    mcp_group.add(&add_revealer);

    {
        let rev_weak = add_revealer.downgrade();
        let name_weak = new_mcp_name.downgrade();
        add_toggle_btn.connect_toggled(move |btn| {
            let open = btn.is_active();
            if let Some(rev) = rev_weak.upgrade() {
                rev.set_reveal_child(open);
            }
            if open && let Some(n) = name_weak.upgrade() {
                n.grab_focus();
            }
        });
    }

    // Enable «Сохранить» only when both name and command/URL are non-empty.
    {
        let sync_add_sens = {
            let n_weak = new_mcp_name.downgrade();
            let c_weak = new_mcp_cmd.downgrade();
            let b_weak = add_mcp_btn.downgrade();
            Rc::new(move || {
                if let (Some(n), Some(c), Some(b)) =
                    (n_weak.upgrade(), c_weak.upgrade(), b_weak.upgrade())
                {
                    b.set_sensitive(!n.text().trim().is_empty() && !c.text().trim().is_empty());
                }
            })
        };
        let s1 = Rc::clone(&sync_add_sens);
        new_mcp_name.connect_changed(move |_| s1());
        let s2 = Rc::clone(&sync_add_sens);
        new_mcp_cmd.connect_changed(move |_| s2());
    }

    let submit_mcp: Rc<dyn Fn()> = {
        let n_weak = new_mcp_name.downgrade();
        let c_weak = new_mcp_cmd.downgrade();
        let a_weak = new_mcp_args.downgrade();
        let toggle_weak = add_toggle_btn.downgrade();
        let box_weak = mcp_list_box.downgrade();
        let rerender = Rc::clone(&render_mcp_rows);
        let cust_cb = Rc::clone(&ctx.on_customizations_changed);
        let toast_cb = Rc::clone(&ctx.on_toast);
        let banner_grp = reconnect_banner.group.downgrade();
        Rc::new(move || {
            let (Some(n_row), Some(c_row), Some(a_row), Some(box_ref)) = (
                n_weak.upgrade(),
                c_weak.upgrade(),
                a_weak.upgrade(),
                box_weak.upgrade(),
            ) else {
                return;
            };
            let Some(mcp_path) = global_mcp_config_path() else {
                toast_cb("Не определён путь HOME для mcp_config.json".into());
                return;
            };
            let name = n_row.text().trim().to_string();
            let target = c_row.text().trim().to_string();
            if name.is_empty() || target.is_empty() {
                return;
            }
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
                    if let Some(t) = toggle_weak.upgrade() {
                        t.set_active(false);
                    }
                    if let Some(bg) = banner_grp.upgrade() {
                        bg.set_visible(true);
                    }
                    rerender(&box_ref, None);
                    cust_cb();
                    toast_cb(format!(
                        "MCP «{name}» добавлен (переподключите ACP для активации)"
                    ));
                }
                Err(err) => {
                    toast_cb(format!("Не удалось добавить MCP: {err}"));
                }
            }
        })
    };
    {
        let sub = Rc::clone(&submit_mcp);
        add_mcp_btn.connect_clicked(move |_| sub());
    }
    for entry in [&new_mcp_name, &new_mcp_cmd, &new_mcp_args] {
        let sub = Rc::clone(&submit_mcp);
        entry.connect_entry_activated(move |_| sub());
    }

    mcp_group
}

fn build_skills_group(
    inventory: &CustomizationsInventory,
    workspace_cwd: Option<&Path>,
    dialog: &adw::PreferencesDialog,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesGroup {
    let total_skills = inventory.skills.len();
    let initial_enabled = inventory.skills.iter().filter(|s| s.enabled).count();
    let enabled_count = Rc::new(Cell::new(initial_enabled));

    let skills_group = adw::PreferencesGroup::builder()
        .title("Навыки")
        .description("Подключаемые инструкции SKILL.md для агента")
        .build();

    let skills_pill = build_header_pill(
        &if total_skills > 0 {
            format!("{initial_enabled} / {total_skills}")
        } else {
            "0".to_string()
        },
        initial_enabled > 0,
    );
    skills_group.set_header_suffix(Some(&skills_pill));

    let skills_filter = gtk::SearchEntry::builder()
        .placeholder_text("Поиск навыков по имени или описанию…")
        .margin_bottom(8)
        .visible(total_skills > 0)
        .build();
    skills_group.add(&skills_filter);

    let skills_list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();

    let no_match_row = adw::ActionRow::builder()
        .title("Ничего не найдено")
        .subtitle("Попробуйте изменить запрос фильтра")
        .visible(false)
        .build();

    let mut skill_filter_items: Vec<(gtk::glib::WeakRef<adw::SwitchRow>, String)> = Vec::new();
    if inventory.skills.is_empty() {
        let empty = adw::ActionRow::builder()
            .title("Навыки не найдены")
            .subtitle("Проверьте ~/.gemini/config/skills, ~/.agents/skills или .agents/skills")
            .build();
        add_row_icon(&empty, "agy-sparkles-symbolic");
        skills_list_box.append(&empty);
    } else {
        for skill in &inventory.skills {
            let desc_clean = if skill.description.is_empty() {
                skill.scope.label()
            } else {
                truncate_chars(&skill.description, 110)
            };
            let title_esc = gtk::glib::markup_escape_text(&skill.name);
            let sub_esc = gtk::glib::markup_escape_text(&desc_clean);
            let row = adw::SwitchRow::builder()
                .title(title_esc.as_str())
                .subtitle(sub_esc.as_str())
                .subtitle_lines(2)
                .active(skill.enabled)
                .build();
            add_row_icon(&row, "agy-sparkles-symbolic");

            if skill.scope != CustomizationScope::Global {
                row.add_suffix(&build_scope_pill(skill.scope.clone()));
            }

            let preview_btn = gtk::Button::builder()
                .icon_name("agy-eye-symbolic")
                .tooltip_text("Открыть SKILL.md в предпросмотре")
                .valign(gtk::Align::Center)
                .focus_on_click(false)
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
            let cust_cb = Rc::clone(&ctx.on_customizations_changed);
            let enabled_ref = Rc::clone(&enabled_count);
            let pill_weak = skills_pill.downgrade();
            row.connect_active_notify(move |sw| {
                let active = sw.is_active();
                let Some(path) = target_json.as_deref() else {
                    toast_cb("Не удалось определить путь к skills.json".into());
                    return;
                };
                match set_skill_enabled(path, &skill_name, active) {
                    Ok(()) => {
                        let cur = enabled_ref.get();
                        let next = if active {
                            (cur + 1).min(total_skills)
                        } else {
                            cur.saturating_sub(1)
                        };
                        enabled_ref.set(next);
                        if let Some(pill) = pill_weak.upgrade() {
                            pill.set_label(&format!("{next} / {total_skills}"));
                            if next > 0 {
                                pill.add_css_class("pref-header-pill-accent");
                            } else {
                                pill.remove_css_class("pref-header-pill-accent");
                            }
                        }
                        cust_cb();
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
            skill_filter_items.push((row.downgrade(), search_hay));
            skills_list_box.append(&row);
        }
        skills_list_box.append(&no_match_row);
    }

    let no_match_weak = no_match_row.downgrade();
    skills_filter.connect_search_changed(move |entry| {
        let q = entry.text().trim().to_ascii_lowercase();
        let mut shown = 0usize;
        for (row_weak, hay) in &skill_filter_items {
            if let Some(row) = row_weak.upgrade() {
                let visible = q.is_empty() || hay.contains(&q);
                row.set_visible(visible);
                if visible {
                    shown += 1;
                }
            }
        }
        if let Some(no_match_ref) = no_match_weak.upgrade() {
            no_match_ref.set_visible(!q.is_empty() && shown == 0);
        }
    });

    skills_group.add(&skills_list_box);
    skills_group
}

fn build_plugins_group(
    inventory: &CustomizationsInventory,
    reconnect_banner: &ApplyBanner,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesGroup {
    let plugins_group = adw::PreferencesGroup::builder()
        .title("Плагины")
        .description("Пакеты навыков, правил и MCP-серверов")
        .build();
    let count_pill = build_header_pill(&inventory.plugins.len().to_string(), true);
    plugins_group.set_header_suffix(Some(&count_pill));

    for plugin in &inventory.plugins {
        let mut meta = Vec::new();
        if plugin.skills_count > 0 {
            meta.push(format!("навыков: {}", plugin.skills_count));
        }
        if plugin.mcp_count > 0 {
            meta.push(format!("MCP: {}", plugin.mcp_count));
        }
        let sub = if plugin.description.is_empty() {
            if meta.is_empty() {
                plugin.scope.label()
            } else {
                meta.join(" · ")
            }
        } else if meta.is_empty() {
            truncate_chars(&plugin.description, 84)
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
            .subtitle_lines(2)
            .active(plugin.enabled)
            .build();
        add_row_icon(&row, "agy-package-symbolic");

        let dir_name = plugin.dir_name.clone();
        let plugin_cb = Rc::clone(&ctx.on_toggle_plugin_cli);
        let banner_grp = reconnect_banner.group.downgrade();
        row.connect_active_notify(move |sw| {
            if let Some(bg) = banner_grp.upgrade() {
                bg.set_visible(true);
            }
            plugin_cb(dir_name.clone(), sw.is_active());
        });
        plugins_group.add(&row);
    }

    plugins_group
}
