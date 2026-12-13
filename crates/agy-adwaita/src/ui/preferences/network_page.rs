use std::path::PathBuf;
use std::rc::Rc;

use agy_acp::{DEFAULT_NO_PROXY, PoolProxyEntry, ProxyConfig, ProxyMode, load_agy_proxy_pool};
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
use crate::state::{AppSettings, compact_path};

use super::helpers::{
    add_row_icon, build_connection_apply_banner, build_header_pill, default_agy_pool_path,
    validate_manual_proxy_url,
};

/// Widget state for Page 3 ("Сеть") read during "Применить и переподключить".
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
        if self.proxy_mode_row.selected() == 1
            && let Err(msg) = validate_manual_proxy_url(&self.manual_url_row.text())
        {
            self.manual_url_row.add_css_class("error");
            self.manual_url_row.grab_focus();
            return Err(msg);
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

/// Builds Page 3 ("Сеть") for native `agy-proxied` pool / manual / system / direct proxy setup.
pub(super) fn build_network_page(current: &AppSettings, status_escaped: &str) -> NetworkPageState {
    let net_page = adw::PreferencesPage::builder()
        .name("network")
        .title(i18n::t("prefs.network.page_title"))
        .icon_name("agy-server-symbolic")
        .build();

    let banner = build_connection_apply_banner(
        i18n::t("prefs.banner.acp_title"),
        status_escaped,
        i18n::t("prefs.banner.reconnect_btn"),
        i18n::t("prefs.banner.apply_btn"),
    );
    net_page.add(&banner.group);

    let pool_path = default_agy_pool_path(&current.proxy.mode);
    let pool_entries: Vec<PoolProxyEntry> = pool_path
        .as_deref()
        .and_then(|p| load_agy_proxy_pool(p).ok())
        .unwrap_or_default();
    let valid_pool_count = pool_entries.iter().filter(|e| !e.url.is_empty()).count();

    let proxy_group = adw::PreferencesGroup::builder()
        .title(i18n::t("prefs.network.group_proxy"))
        .description(i18n::t("prefs.network.group_proxy_desc"))
        .build();

    let initial_proxy_idx = match current.proxy.mode {
        ProxyMode::AgyPool { .. } => 0,
        ProxyMode::Manual { .. } => 1,
        ProxyMode::System => 2,
        ProxyMode::Direct => 3,
    };

    let pool_pill = build_header_pill(
        &if valid_pool_count > 0 {
            i18n::tf(
                "prefs.network.pool_count",
                &[("n", &valid_pool_count.to_string())],
            )
        } else {
            i18n::t("prefs.network.pool_not_found").to_string()
        },
        valid_pool_count > 0,
    );
    pool_pill.set_visible(initial_proxy_idx == 0);
    proxy_group.set_header_suffix(Some(&pool_pill));

    let proxy_modes = gtk::StringList::new(&[
        i18n::t("prefs.network.mode.pool"),
        i18n::t("prefs.network.mode.manual"),
        i18n::t("prefs.network.mode.system"),
        i18n::t("prefs.network.mode.direct"),
    ]);
    let proxy_mode_row = adw::ComboRow::builder()
        .title(i18n::t("prefs.network.mode.title"))
        .subtitle(i18n::t("prefs.network.mode.subtitle"))
        .model(&proxy_modes)
        .selected(initial_proxy_idx)
        .build();
    add_row_icon(&proxy_mode_row, "agy-server-symbolic");

    let mut pool_labels = vec![i18n::t("prefs.network.pool.auto").to_string()];
    let mut pool_names: Vec<Option<String>> = vec![None];
    let unnamed = i18n::t("prefs.network.pool.unnamed");
    for entry in &pool_entries {
        if entry.url.is_empty() {
            continue;
        }
        let name_part = entry.name.as_deref().unwrap_or(unnamed);
        let redacted = entry.redacted_url();
        let label = if entry.enabled {
            i18n::tf(
                "prefs.network.pool.entry_enabled",
                &[("name", name_part), ("url", &redacted)],
            )
        } else {
            i18n::tf(
                "prefs.network.pool.entry_disabled",
                &[("name", name_part), ("url", &redacted)],
            )
        };
        pool_labels.push(label);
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
        .title(i18n::t("prefs.network.pool.node_title"))
        .subtitle(pool_sub_esc.as_str())
        .model(&pool_model)
        .selected(initial_pool_idx)
        .visible(initial_proxy_idx == 0)
        .build();
    add_row_icon(&pool_node_row, "agy-world-symbolic");

    let initial_manual_url = match &current.proxy.mode {
        ProxyMode::Manual { url } => url.clone(),
        _ => String::new(),
    };
    let manual_url_row = adw::EntryRow::builder()
        .title(i18n::t("prefs.network.manual_url_title"))
        .text(&initial_manual_url)
        .visible(initial_proxy_idx == 1)
        .build();

    proxy_group.add(&proxy_mode_row);
    proxy_group.add(&pool_node_row);
    proxy_group.add(&manual_url_row);
    net_page.add(&proxy_group);

    let extra_group = adw::PreferencesGroup::builder()
        .title(i18n::t("prefs.network.group_extra"))
        .visible(initial_proxy_idx == 0 || initial_proxy_idx == 1)
        .build();

    let no_proxy_row = adw::EntryRow::builder()
        .title(i18n::t("prefs.network.no_proxy_title"))
        .text(
            current
                .proxy
                .no_proxy
                .as_deref()
                .unwrap_or(DEFAULT_NO_PROXY),
        )
        .build();

    let disable_update_row = adw::SwitchRow::builder()
        .title(i18n::t("prefs.network.disable_update_title"))
        .subtitle(i18n::t("prefs.network.disable_update_subtitle"))
        .active(current.proxy.disable_auto_update)
        .build();
    add_row_icon(&disable_update_row, "agy-shield-check-symbolic");

    extra_group.add(&no_proxy_row);
    extra_group.add(&disable_update_row);
    net_page.add(&extra_group);

    let pool_vis = pool_node_row.clone();
    let pill_vis = pool_pill.clone();
    let manual_vis = manual_url_row.clone();
    let extra_vis = extra_group.clone();
    proxy_mode_row.connect_selected_notify(move |row| {
        let sel = row.selected();
        pool_vis.set_visible(sel == 0);
        pill_vis.set_visible(sel == 0);
        manual_vis.set_visible(sel == 1);
        if sel != 1 {
            manual_vis.remove_css_class("error");
        }
        extra_vis.set_visible(sel == 0 || sel == 1);
    });
    manual_url_row.connect_changed(|r| {
        if validate_manual_proxy_url(&r.text()).is_ok() {
            r.remove_css_class("error");
        }
    });

    let mark_dirty = {
        let b = banner.clone();
        Rc::new(move || {
            b.mark_dirty(i18n::t("prefs.banner.unsaved_hint"));
        })
    };
    for combo in [&proxy_mode_row, &pool_node_row] {
        let dirty = Rc::clone(&mark_dirty);
        combo.connect_selected_notify(move |_| dirty());
    }
    for entry in [&manual_url_row, &no_proxy_row] {
        let dirty = Rc::clone(&mark_dirty);
        entry.connect_changed(move |_| dirty());
    }
    {
        let dirty = Rc::clone(&mark_dirty);
        disable_update_row.connect_active_notify(move |_| dirty());
    }

    NetworkPageState {
        page: net_page,
        apply_btn: banner.button,
        proxy_mode_row,
        pool_node_row,
        manual_url_row,
        no_proxy_row,
        disable_update_row,
        pool_names,
        existing_pool_cfg_path,
    }
}
