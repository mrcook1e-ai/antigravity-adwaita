use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use agy_acp::ProxyMode;
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{AgyCliSettings, AppSettings, compact_path};

use super::PreferencesCallbacks;

/// Shared reactive state and host callbacks passed across preferences page builders.
pub(super) struct PreferencesContext {
    pub draft: Rc<RefCell<AppSettings>>,
    pub draft_cli: Rc<RefCell<AgyCliSettings>>,
    pub on_live: Rc<dyn Fn(AppSettings)>,
    pub on_apply: Rc<dyn Fn(AppSettings, AgyCliSettings)>,
    pub on_open_file: Rc<dyn Fn(PathBuf)>,
    pub on_preview_file: Rc<dyn Fn(PathBuf)>,
    pub on_toggle_mcp_cli: Rc<dyn Fn(String, bool)>,
    pub on_toggle_plugin_cli: Rc<dyn Fn(String, bool)>,
    pub on_toast: Rc<dyn Fn(String)>,
    pub on_restore: Rc<dyn Fn() -> usize>,
}

impl PreferencesContext {
    pub fn new(current: AppSettings, current_cli: AgyCliSettings, callbacks: PreferencesCallbacks) -> Self {
        Self {
            draft: Rc::new(RefCell::new(current)),
            draft_cli: Rc::new(RefCell::new(current_cli)),
            on_live: Rc::new(callbacks.on_live_settings_changed),
            on_apply: Rc::new(callbacks.on_apply_connection),
            on_open_file: Rc::new(callbacks.on_open_file),
            on_preview_file: Rc::new(callbacks.on_preview_file),
            on_toggle_mcp_cli: Rc::new(callbacks.on_toggle_mcp_cli),
            on_toggle_plugin_cli: Rc::new(callbacks.on_toggle_plugin_cli),
            on_toast: Rc::new(callbacks.on_toast),
            on_restore: Rc::new(callbacks.on_restore_hidden_sessions),
        }
    }

    pub fn emit_live(&self, mutate: impl FnOnce(&mut AppSettings)) {
        let updated = {
            let mut d = self.draft.borrow_mut();
            mutate(&mut d);
            d.clone()
        };
        (self.on_live)(updated);
    }

    pub fn save_cli_setting(&self, field_name: &'static str, mutate: impl FnOnce(&mut AgyCliSettings)) {
        let mut cli = self.draft_cli.borrow_mut();
        mutate(&mut cli);
        if let Err(err) = cli.save() {
            tracing::warn!(error = %err, field = field_name, "Failed to persist setting to settings.json");
        }
    }
}

/// Builds a trailing action group with a suggested apply button.
pub(super) fn build_apply_group(
    title: &str,
    escaped_subtitle: &str,
    button_label: &str,
) -> (adw::PreferencesGroup, gtk::Button) {
    let group = adw::PreferencesGroup::new();
    let button = gtk::Button::builder()
        .label(button_label)
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .build();
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(escaped_subtitle)
        .build();
    row.add_suffix(&button);
    group.add(&row);
    (group, button)
}

/// Builds an [`adw::ActionRow`] with an "Открыть" button for a configuration file path.
pub(super) fn build_config_file_row(
    title: &str,
    path: Option<PathBuf>,
    fallback_display: &str,
    on_open_file: &Rc<dyn Fn(PathBuf)>,
) -> adw::ActionRow {
    let sub_esc = gtk::glib::markup_escape_text(
        &path
            .as_ref()
            .map(|p| compact_path(p))
            .unwrap_or_else(|| fallback_display.to_string()),
    );
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(sub_esc.as_str())
        .build();
    let open_btn = gtk::Button::builder()
        .label("Открыть")
        .valign(gtk::Align::Center)
        .sensitive(path.is_some())
        .build();
    if let Some(p) = path {
        let open_cb = Rc::clone(on_open_file);
        open_btn.connect_clicked(move |_| open_cb(p.clone()));
    }
    row.add_suffix(&open_btn);
    row
}

pub(super) fn opt_trimmed(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

pub(super) fn default_agy_pool_path(mode: &ProxyMode) -> Option<PathBuf> {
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
