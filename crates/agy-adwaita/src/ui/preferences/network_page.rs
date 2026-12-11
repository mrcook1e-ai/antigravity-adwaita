use std::path::PathBuf;

use agy_acp::{DEFAULT_NO_PROXY, PoolProxyEntry, ProxyConfig, ProxyMode, load_agy_proxy_pool};
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{AppSettings, compact_path};

use super::helpers::{build_apply_group, default_agy_pool_path, validate_manual_proxy_url};

/// Widget state for Page 3 ("Сеть и прокси") read during "Применить и переподключить".
pub(super) struct NetworkPageState {
    pub page: adw::PreferencesPage,
    pub apply_btn: gtk::Button,
    proxy_mode_row: adw::ComboRow,
    pool_node_row: adw::ComboRow,
    manual_url_row: adw::EntryRow,
    no_proxy_row: adw::EntryRow,
    disable_update_row: adw::SwitchRow,
    pool_names: Vec<Option<String>>,
    existing_pool_cfg_path: Option<PathBuf>,
}

impl NetworkPageState {
    /// Validates proxy fields before reconnecting ACP.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.proxy_mode_row.selected() == 1 {
            if let Err(msg) = validate_manual_proxy_url(&self.manual_url_row.text()) {
                self.manual_url_row.add_css_class("error");
                self.manual_url_row.grab_focus();
                return Err(msg);
            }
        }
        self.manual_url_row.remove_css_class("error");
        Ok(())
    }

    /// Writes the selected proxy configuration into `settings`.
    pub fn apply_to(&self, settings: &mut AppSettings) {
        let no_proxy_txt = self.no_proxy_row.text().trim().to_string();
        let no_proxy = if no_proxy_txt.is_empty() || no_proxy_txt == DEFAULT_NO_PROXY {
            None
        } else {
            Some(no_proxy_txt)
        };
        let disable_auto_update = self.disable_update_row.is_active();

        let mode = match self.proxy_mode_row.selected() {
            0 => {
                let preferred_name = self
                    .pool_names
                    .get(self.pool_node_row.selected() as usize)
                    .cloned()
                    .flatten();
                ProxyMode::AgyPool {
                    config_path: self.existing_pool_cfg_path.clone(),
                    preferred_name,
                }
            }
            1 => ProxyMode::Manual {
                url: self.manual_url_row.text().trim().to_string(),
            },
            3 => ProxyMode::Direct,
            _ => ProxyMode::System,
        };

        settings.proxy = ProxyConfig {
            mode,
            no_proxy,
            disable_auto_update,
        };
    }
}

/// Builds Page 3 ("Сеть и прокси") for native `agy-proxied` pool / manual / system / direct proxy configuration.
pub(super) fn build_network_page(current: &AppSettings, status_escaped: &str) -> NetworkPageState {
    let net_page = adw::PreferencesPage::builder()
        .name("network")
        .title("Сеть и прокси")
        .icon_name("agy-server-symbolic")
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

    let (existing_pool_cfg_path, initial_preferred_name) = match &current.proxy.mode {
        ProxyMode::AgyPool {
            config_path,
            preferred_name,
        } => (config_path.clone(), preferred_name.clone()),
        _ => (None, None),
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
        if sel != 1 {
            manual_vis.remove_css_class("error");
        }
        noproxy_vis.set_visible(sel == 0 || sel == 1);
        upd_vis.set_visible(sel == 0 || sel == 1);
    });
    manual_url_row.connect_changed(|r| {
        if validate_manual_proxy_url(&r.text()).is_ok() {
            r.remove_css_class("error");
        }
    });

    let (net_apply_group, apply_row, apply_btn) =
        build_apply_group("Текущее подключение", status_escaped, "Применить и переподключить");
    net_page.add(&net_apply_group);

    let mark_dirty = {
        let row_c = apply_row.clone();
        std::rc::Rc::new(move || {
            row_c.set_subtitle("Есть несохранённые изменения — нажмите «Применить и переподключить»");
        })
    };
    for combo in [&proxy_mode_row, &pool_node_row] {
        let dirty = std::rc::Rc::clone(&mark_dirty);
        combo.connect_selected_notify(move |_| dirty());
    }
    for entry in [&manual_url_row, &no_proxy_row] {
        let dirty = std::rc::Rc::clone(&mark_dirty);
        entry.connect_changed(move |_| dirty());
    }
    {
        let dirty = std::rc::Rc::clone(&mark_dirty);
        disable_update_row.connect_active_notify(move |_| dirty());
    }

    NetworkPageState {
        page: net_page,
        apply_btn,
        proxy_mode_row,
        pool_node_row,
        manual_url_row,
        no_proxy_row,
        disable_update_row,
        pool_names,
        existing_pool_cfg_path,
    }
}
