use std::sync::OnceLock;

use gtk4 as gtk;
use gtk::{gdk, gio, glib};

pub const APP_ID: &str = "io.github.agy.Desktop";
pub const ICON_RESOURCE_PREFIX: &str = "/io/github/agy/Desktop/icons";

static GRESOURCE_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/agy-adwaita.gresource"));
static RESOURCE_REGISTERED: OnceLock<()> = OnceLock::new();

/// Curated hybrid Tabler-style symbolic icons embedded in the binary.
pub const BUNDLED_SYMBOLIC_ICONS: &[&str] = &[
    "agy-git-branch-symbolic",
    "agy-git-commit-symbolic",
    "agy-git-diff-symbolic",
    "agy-git-worktree-symbolic",
    "agy-files-symbolic",
    "agy-inbox-symbolic",
    "agy-mcp-symbolic",
    "agy-objects-symbolic",
    "agy-preview-symbolic",
    "agy-sandbox-symbolic",
    "agy-sparkles-symbolic",
    "agy-subagent-symbolic",
    "agy-terminal-symbolic",
];

/// Registers the compiled `GResource` bundle once per process.
pub fn register_resources() {
    RESOURCE_REGISTERED.get_or_init(|| {
        let bytes = glib::Bytes::from_static(GRESOURCE_BYTES);
        match gio::Resource::from_data(&bytes) {
            Ok(resource) => {
                gio::resources_register(&resource);
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to register bundled icon GResource");
            }
        }
    });
}

/// Registers bundled GResource icons and attaches them to the active display's `IconTheme`.
pub fn setup_icons() {
    register_resources();
    gtk::Window::set_default_icon_name(APP_ID);

    if let Some(display) = gdk::Display::default() {
        let icon_theme = gtk::IconTheme::for_display(&display);
        icon_theme.add_resource_path(ICON_RESOURCE_PREFIX);
        tracing::debug!(
            bundled_icons = BUNDLED_SYMBOLIC_ICONS.len(),
            prefix = ICON_RESOURCE_PREFIX,
            "Registered bundled GResource icon theme path"
        );

        // Keep dev-tree fallback for local overrides while developing.
        let local_icons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/icons");
        if local_icons.is_dir() {
            icon_theme.add_search_path(&local_icons);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_gresource_contains_app_and_all_symbolic_icons() {
        register_resources();

        let app_icon_path = format!("{ICON_RESOURCE_PREFIX}/scalable/apps/{APP_ID}.svg");
        let app_bytes = gio::resources_lookup_data(&app_icon_path, gio::ResourceLookupFlags::NONE)
            .expect("bundled app icon must exist in GResource");
        assert!(!app_bytes.is_empty());

        let app_sym_path = format!("{ICON_RESOURCE_PREFIX}/symbolic/apps/{APP_ID}-symbolic.svg");
        let app_sym_bytes =
            gio::resources_lookup_data(&app_sym_path, gio::ResourceLookupFlags::NONE)
                .expect("bundled symbolic app icon must exist in GResource");
        assert!(!app_sym_bytes.is_empty());

        for name in BUNDLED_SYMBOLIC_ICONS {
            let path = format!("{ICON_RESOURCE_PREFIX}/scalable/actions/{name}.svg");
            let data = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE)
                .unwrap_or_else(|e| panic!("missing bundled icon {path}: {e}"));
            let svg = std::str::from_utf8(&data).expect("valid utf-8 svg");
            assert!(svg.contains("<svg"), "{name} should be valid SVG");
            assert!(
                svg.contains("fill=\"#222222\""),
                "{name} must use filled symbolic paths (`fill=\"#222222\"`) for GTK4 recoloring"
            );
            assert!(
                !svg.contains("stroke="),
                "{name} must not use raw `stroke=` attributes (breaks GTK4 symbolic SVG recoloring)"
            );
        }
    }
}
