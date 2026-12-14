use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use agy_acp::ProxyMode;
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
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
    pub on_customizations_changed: Rc<dyn Fn()>,
    pub on_check_updates: Rc<dyn Fn()>,
    pub on_open_update_dialog: Rc<dyn Fn()>,
    pub on_toast: Rc<dyn Fn(String)>,
    pub on_restore: Rc<dyn Fn() -> usize>,
}

impl PreferencesContext {
    pub fn new(
        current: AppSettings,
        current_cli: AgyCliSettings,
        callbacks: PreferencesCallbacks,
    ) -> Self {
        Self {
            draft: Rc::new(RefCell::new(current)),
            draft_cli: Rc::new(RefCell::new(current_cli)),
            on_live: Rc::new(callbacks.on_live_settings_changed),
            on_apply: Rc::new(callbacks.on_apply_connection),
            on_open_file: Rc::new(callbacks.on_open_file),
            on_preview_file: Rc::new(callbacks.on_preview_file),
            on_toggle_mcp_cli: Rc::new(callbacks.on_toggle_mcp_cli),
            on_toggle_plugin_cli: Rc::new(callbacks.on_toggle_plugin_cli),
            on_customizations_changed: Rc::new(callbacks.on_customizations_changed),
            on_check_updates: Rc::new(callbacks.on_check_updates),
            on_open_update_dialog: Rc::new(callbacks.on_open_update_dialog),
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

    pub fn save_cli_setting(
        &self,
        field_name: &'static str,
        mutate: impl FnOnce(&mut AgyCliSettings),
    ) {
        let mut cli = self.draft_cli.borrow_mut();
        mutate(&mut cli);
        if let Err(err) = cli.save() {
            tracing::warn!(error = %err, field = field_name, "Failed to persist setting to settings.json");
        }
    }
}

/// Adds a consistent, calm 16px bundled Tabler symbolic icon as row prefix.
pub(super) fn add_row_icon(row: &impl IsA<adw::ActionRow>, icon_name: &str) {
    let ic = gtk::Image::from_icon_name(icon_name);
    ic.set_pixel_size(16);
    ic.set_valign(gtk::Align::Center);
    ic.add_css_class("pref-row-icon");
    row.add_prefix(&ic);
}

/// Adds a consistent, calm 16px bundled Tabler symbolic icon as `adw::ExpanderRow` prefix.
pub(super) fn add_expander_icon(row: &adw::ExpanderRow, icon_name: &str) {
    let ic = gtk::Image::from_icon_name(icon_name);
    ic.set_pixel_size(16);
    ic.set_valign(gtk::Align::Center);
    ic.add_css_class("pref-row-icon");
    row.add_prefix(&ic);
}

/// Builds a quiet header badge pill suitable for `adw::PreferencesGroup::set_header_suffix`.
pub(super) fn build_header_pill(text: &str, accent: bool) -> gtk::Label {
    let mut classes = vec!["pref-header-pill", "numeric"];
    if accent {
        classes.push("pref-header-pill-accent");
    }
    gtk::Label::builder()
        .label(text)
        .valign(gtk::Align::Center)
        .css_classes(classes)
        .build()
}

/// Handle for a top-of-page Connection Status & Apply strip whose visual emphasis
/// elevates only when reconnect-requiring settings have unsaved changes.
#[derive(Clone)]
pub(super) struct ApplyBanner {
    pub group: adw::PreferencesGroup,
    pub button: gtk::Button,
    row: adw::ActionRow,
    status_icon: gtk::Image,
    dirty_button_label: &'static str,
}

impl ApplyBanner {
    pub fn mark_dirty(&self, hint: &str) {
        let hint_esc = gtk::glib::markup_escape_text(hint);
        self.row.set_subtitle(hint_esc.as_str());
        self.status_icon
            .set_icon_name(Some("agy-alert-circle-symbolic"));
        self.status_icon.remove_css_class("pref-status-icon-ok");
        self.status_icon.add_css_class("pref-status-icon-dirty");
        self.button.set_label(self.dirty_button_label);
        self.button.add_css_class("suggested-action");
    }
}

/// Builds a compact top Connection Status + Apply card.
/// Stays calm while clean (`Переподключить`) and highlights (`suggested-action`) as soon
/// as any reconnect-requiring option changes.
pub(super) fn build_connection_apply_banner(
    title: &str,
    escaped_subtitle: &str,
    clean_button_label: &str,
    dirty_button_label: &'static str,
) -> ApplyBanner {
    let group = adw::PreferencesGroup::new();

    let status_icon = gtk::Image::from_icon_name("agy-circle-check-symbolic");
    status_icon.set_pixel_size(18);
    status_icon.set_valign(gtk::Align::Center);
    status_icon.add_css_class("pref-status-icon-ok");

    let button = gtk::Button::builder()
        .label(clean_button_label)
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .build();

    let title_esc = gtk::glib::markup_escape_text(title);
    let row = adw::ActionRow::builder()
        .title(title_esc.as_str())
        .subtitle(escaped_subtitle)
        .build();
    row.add_prefix(&status_icon);
    row.add_suffix(&button);
    group.add(&row);

    ApplyBanner {
        group,
        button,
        row,
        status_icon,
        dirty_button_label,
    }
}

/// Builds a linked segmented toggle strip (`Option A | Option B | Option C`) for 1-click choices.
pub(super) fn build_segmented_toggle<F>(
    items: &[(&str, &str)],
    initial_idx: usize,
    on_selected: F,
) -> gtk::Box
where
    F: Fn(usize) + 'static,
{
    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "pref-segmented"])
        .build();

    let cb = Rc::new(on_selected);
    let mut first_btn: Option<gtk::ToggleButton> = None;

    for (idx, (label, tooltip)) in items.iter().enumerate() {
        let btn = gtk::ToggleButton::builder()
            .label(*label)
            .tooltip_text(*tooltip)
            .focus_on_click(false)
            .active(idx == initial_idx)
            .build();
        if let Some(ref group_head) = first_btn {
            btn.set_group(Some(group_head));
        } else {
            first_btn = Some(btn.clone());
        }
        let cb_c = Rc::clone(&cb);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                cb_c(idx);
            }
        });
        box_.append(&btn);
    }

    box_
}

/// Builds an [`adw::ActionRow`] for a JSON config file with crisp symbolic icon prefix
/// and sleek circular preview + external open icon buttons (zero heavy grey button walls).
pub(super) fn build_config_file_row(
    title: &str,
    path: Option<PathBuf>,
    fallback_display: &str,
    dialog: &adw::PreferencesDialog,
    on_preview_file: &Rc<dyn Fn(PathBuf)>,
    on_open_file: &Rc<dyn Fn(PathBuf)>,
) -> adw::ActionRow {
    let title_esc = gtk::glib::markup_escape_text(title);
    let sub_esc = gtk::glib::markup_escape_text(
        &path
            .as_ref()
            .map(|p| compact_path(p))
            .unwrap_or_else(|| fallback_display.to_string()),
    );
    let row = adw::ActionRow::builder()
        .title(title_esc.as_str())
        .subtitle(sub_esc.as_str())
        .build();
    add_row_icon(&row, "agy-file-code-symbolic");

    let suffix_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();

    let preview_btn = gtk::Button::builder()
        .icon_name("agy-eye-symbolic")
        .tooltip_text(i18n::t("prefs.files.preview_tooltip"))
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .sensitive(path.as_ref().is_some_and(|p| p.is_file()))
        .css_classes(["flat", "circular"])
        .build();
    let open_btn = gtk::Button::builder()
        .icon_name("agy-external-link-symbolic")
        .tooltip_text(i18n::t("prefs.files.open_external_tooltip"))
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .sensitive(path.is_some())
        .css_classes(["flat", "circular"])
        .build();

    if let Some(p) = path {
        let p_prev = p.clone();
        let prev_cb = Rc::clone(on_preview_file);
        let dlg_weak = dialog.downgrade();
        preview_btn.connect_clicked(move |_| {
            prev_cb(p_prev.clone());
            if let Some(d) = dlg_weak.upgrade() {
                d.close();
            }
        });

        let open_cb = Rc::clone(on_open_file);
        open_btn.connect_clicked(move |_| open_cb(p.clone()));
    }

    suffix_box.append(&preview_btn);
    suffix_box.append(&open_btn);
    row.add_suffix(&suffix_box);
    row
}

/// Validates a manual proxy URL entered in Network preferences.
pub(super) fn validate_manual_proxy_url(raw: &str) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(i18n::t("prefs.network.err_empty_url"));
    }
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("socks5://"))
        .or_else(|| trimmed.strip_prefix("socks5h://"))
        .or_else(|| trimmed.strip_prefix("socks4://"))
        .ok_or_else(|| i18n::t("prefs.network.err_url_scheme"))?;
    let host = rest.split('/').next().unwrap_or("").trim();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(i18n::t("prefs.network.err_invalid_host"));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::validate_manual_proxy_url;

    #[test]
    fn validates_manual_proxy_urls() {
        assert!(validate_manual_proxy_url("http://127.0.0.1:7890").is_ok());
        assert!(validate_manual_proxy_url("socks5://user:pass@127.0.0.1:1080").is_ok());
        assert!(validate_manual_proxy_url("socks5h://proxy.local:1080").is_ok());
        assert!(validate_manual_proxy_url("").is_err());
        assert!(validate_manual_proxy_url("127.0.0.1:7890").is_err());
        assert!(validate_manual_proxy_url("http://").is_err());
        assert!(validate_manual_proxy_url("http://bad host:8080").is_err());
    }
}
