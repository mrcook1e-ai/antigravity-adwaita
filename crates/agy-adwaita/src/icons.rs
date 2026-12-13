use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::state::{AppIconPref, write_bytes_atomic};

pub const APP_ID: &str = "io.github.agy.Desktop";
pub const ICON_RESOURCE_PREFIX: &str = "/io/github/agy/Desktop/icons";

static GRESOURCE_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/agy-adwaita.gresource"));
static DEFAULT_DESKTOP_ENTRY: &str = include_str!("../data/io.github.agy.Desktop.desktop");
static RESOURCE_REGISTERED: OnceLock<()> = OnceLock::new();

/// Complete set of bundled Tabler outline symbolic icons embedded in the binary.
///
/// Every UI icon across `agy-adwaita` uses one of these bundled `agy-*-symbolic`
/// icons so appearance is 100% uniform and never depends on host icon themes.
pub const BUNDLED_SYMBOLIC_ICONS: &[&str] = &[
    "agy-adjustments-symbolic",
    "agy-alert-circle-symbolic",
    "agy-alert-triangle-symbolic",
    "agy-arrow-down-symbolic",
    "agy-arrow-left-symbolic",
    "agy-arrow-right-symbolic",
    "agy-arrow-up-symbolic",
    "agy-bee-symbolic",
    "agy-bolt-symbolic",
    "agy-book-symbolic",
    "agy-bulb-symbolic",
    "agy-camera-symbolic",
    "agy-check-symbolic",
    "agy-checkbox-symbolic",
    "agy-checklist-symbolic",
    "agy-chevron-down-symbolic",
    "agy-chevron-right-symbolic",
    "agy-circle-check-symbolic",
    "agy-circle-x-symbolic",
    "agy-clear-all-symbolic",
    "agy-cloud-download-symbolic",
    "agy-code-dots-symbolic",
    "agy-copy-symbolic",
    "agy-cpu-symbolic",
    "agy-device-desktop-symbolic",
    "agy-device-mobile-symbolic",
    "agy-device-tablet-symbolic",
    "agy-dots-symbolic",
    "agy-download-symbolic",
    "agy-edit-symbolic",
    "agy-external-link-symbolic",
    "agy-eye-off-symbolic",
    "agy-eye-search-symbolic",
    "agy-eye-symbolic",
    "agy-file-code-symbolic",
    "agy-file-description-symbolic",
    "agy-file-import-symbolic",
    "agy-file-pdf-symbolic",
    "agy-file-plus-symbolic",
    "agy-file-text-symbolic",
    "agy-files-symbolic",
    "agy-fold-symbolic",
    "agy-folder-open-symbolic",
    "agy-folder-plus-symbolic",
    "agy-folder-symbolic",
    "agy-folder-symlink-symbolic",
    "agy-gauge-symbolic",
    "agy-git-branch-symbolic",
    "agy-git-commit-symbolic",
    "agy-git-diff-symbolic",
    "agy-git-merge-symbolic",
    "agy-git-worktree-symbolic",
    "agy-help-circle-symbolic",
    "agy-hexagons-symbolic",
    "agy-inbox-symbolic",
    "agy-info-circle-symbolic",
    "agy-layout-columns-symbolic",
    "agy-layout-rows-symbolic",
    "agy-math-symbolic",
    "agy-maximize-symbolic",
    "agy-mcp-symbolic",
    "agy-menu-symbolic",
    "agy-message-circle-symbolic",
    "agy-message-plus-symbolic",
    "agy-minus-symbolic",
    "agy-music-symbolic",
    "agy-objects-symbolic",
    "agy-package-symbolic",
    "agy-palette-symbolic",
    "agy-paperclip-symbolic",
    "agy-photo-off-symbolic",
    "agy-photo-plus-symbolic",
    "agy-photo-symbolic",
    "agy-pin-symbolic",
    "agy-player-pause-symbolic",
    "agy-player-stop-symbolic",
    "agy-plus-symbolic",
    "agy-preview-symbolic",
    "agy-puzzle-symbolic",
    "agy-radar-symbolic",
    "agy-redo-symbolic",
    "agy-refresh-symbolic",
    "agy-robot-symbolic",
    "agy-sandbox-symbolic",
    "agy-save-symbolic",
    "agy-scissors-symbolic",
    "agy-search-symbolic",
    "agy-send-symbolic",
    "agy-server-symbolic",
    "agy-settings-symbolic",
    "agy-shield-check-symbolic",
    "agy-sidebar-left-symbolic",
    "agy-sidebar-right-symbolic",
    "agy-sparkles-symbolic",
    "agy-subagent-symbolic",
    "agy-table-symbolic",
    "agy-terminal-symbolic",
    "agy-tool-symbolic",
    "agy-trash-symbolic",
    "agy-typography-symbolic",
    "agy-undo-symbolic",
    "agy-user-symbolic",
    "agy-users-symbolic",
    "agy-video-symbolic",
    "agy-world-symbolic",
    "agy-x-symbolic",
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

/// Applies the selected application icon to GTK windows immediately (no disk I/O).
pub fn apply_app_icon_gtk(pref: AppIconPref) {
    let icon_name = pref.icon_name();
    gtk::Window::set_default_icon_name(icon_name);

    let toplevels = gtk::Window::toplevels();
    let count = toplevels.n_items();
    for idx in 0..count {
        if let Some(obj) = toplevels.item(idx)
            && let Ok(win) = obj.downcast::<gtk::Window>()
        {
            win.set_icon_name(Some(icon_name));
        }
    }
}

/// Applies the selected application icon live to GTK windows and updates the user XDG
/// `.desktop` override on a background thread so GNOME Applications and Dash switch immediately.
pub fn apply_app_icon(pref: AppIconPref) {
    apply_app_icon_gtk(pref);

    let icon_name = pref.icon_name();
    let res_path = format!("{ICON_RESOURCE_PREFIX}/scalable/apps/{icon_name}.svg");
    let svg_bytes = gio::resources_lookup_data(&res_path, gio::ResourceLookupFlags::NONE)
        .ok()
        .map(|b| b.to_vec());

    let _ = std::thread::Builder::new()
        .name("agy-icon-sync".into())
        .spawn(move || {
            if let Err(err) = sync_user_desktop_icon(pref, svg_bytes.as_deref()) {
                tracing::warn!(%err, icon = icon_name, "failed to sync user desktop app icon");
            }
        });
}

fn user_data_home() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))
}

pub(crate) fn rewrite_desktop_icon_line(content: &str, icon_name: &str) -> String {
    let mut out = String::with_capacity(content.len() + icon_name.len() + 16);
    let mut replaced = false;
    for line in content.lines() {
        if !replaced && line.starts_with("Icon=") {
            out.push_str("Icon=");
            out.push_str(icon_name);
            out.push('\n');
            replaced = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !replaced {
        out.push_str("Icon=");
        out.push_str(icon_name);
        out.push('\n');
    }
    out
}

fn sync_user_desktop_icon(pref: AppIconPref, svg_bytes: Option<&[u8]>) -> std::io::Result<()> {
    let Some(data_home) = user_data_home() else {
        return Ok(());
    };
    let icon_name = pref.icon_name();

    // Ensure the chosen icon SVG is discoverable in hicolor even when running outside RPM.
    let system_icon = Path::new("/usr/share/icons/hicolor/scalable/apps")
        .join(format!("{icon_name}.svg"));
    if !system_icon.is_file()
        && let Some(bytes) = svg_bytes
    {
        let user_icon_dir = data_home.join("icons/hicolor/scalable/apps");
        let user_icon = user_icon_dir.join(format!("{icon_name}.svg"));
        write_bytes_atomic(&user_icon, bytes)?;
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .args(["-q", "-f", "-t"])
            .arg(data_home.join("icons/hicolor"))
            .status();
    }

    let system_desktop = Path::new("/usr/share/applications").join(format!("{APP_ID}.desktop"));
    let user_desktop = data_home.join("applications").join(format!("{APP_ID}.desktop"));

    if pref == AppIconPref::default() && system_desktop.is_file() {
        match std::fs::remove_file(&user_desktop) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        return Ok(());
    }

    let base = std::fs::read_to_string(&system_desktop)
        .unwrap_or_else(|_| DEFAULT_DESKTOP_ENTRY.to_string());
    let updated = rewrite_desktop_icon_line(&base, icon_name);
    write_bytes_atomic(&user_desktop, updated.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;

    use super::*;

    fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn extract_symbolic_literals(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        let bytes = source.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'"' {
                let start = i + 1;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                }
                if i < bytes.len() {
                    let lit = &source[start..i];
                    if let Some(prefix) = lit.strip_suffix("-symbolic")
                        && !prefix.is_empty()
                        && prefix
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                        && prefix.as_bytes()[0].is_ascii_alphanumeric()
                    {
                        found.push(lit.to_string());
                    }
                }
            }
            i += 1;
        }
        found
    }

    #[test]
    fn bundled_gresource_contains_app_and_all_symbolic_icons() {
        register_resources();

        let default_app_path = format!("{ICON_RESOURCE_PREFIX}/scalable/apps/{APP_ID}.svg");
        assert!(
            !gio::resources_lookup_data(&default_app_path, gio::ResourceLookupFlags::NONE)
                .expect("default APP_ID icon must exist in GResource")
                .is_empty()
        );
        for variant in AppIconPref::ALL {
            let icon_name = variant.icon_name();
            let app_icon_path = format!("{ICON_RESOURCE_PREFIX}/scalable/apps/{icon_name}.svg");
            let app_bytes =
                gio::resources_lookup_data(&app_icon_path, gio::ResourceLookupFlags::NONE)
                    .unwrap_or_else(|e| panic!("bundled app icon {app_icon_path} missing: {e}"));
            assert!(!app_bytes.is_empty());
        }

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

    #[test]
    fn all_ui_symbolic_icons_use_bundled_tabler_set_with_full_coverage() {
        let bundled: BTreeSet<&str> = BUNDLED_SYMBOLIC_ICONS.iter().copied().collect();
        assert_eq!(
            bundled.len(),
            BUNDLED_SYMBOLIC_ICONS.len(),
            "BUNDLED_SYMBOLIC_ICONS must not contain duplicates"
        );

        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let actions_dir = manifest_dir.join("data/icons/hicolor/scalable/actions");
        let mut disk_icons = BTreeSet::new();
        for entry in fs::read_dir(&actions_dir)
            .expect("read actions icons dir")
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(stem) = name.strip_suffix(".svg") {
                disk_icons.insert(stem.to_string());
            }
        }
        let bundled_owned: BTreeSet<String> = bundled.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(
            disk_icons, bundled_owned,
            "data/icons/hicolor/scalable/actions must match BUNDLED_SYMBOLIC_ICONS 1-to-1"
        );

        let src_dir = manifest_dir.join("src");
        let mut rs_files = Vec::new();
        collect_rs_files(&src_dir, &mut rs_files);

        let mut referenced = BTreeSet::new();
        let mut unbundled = Vec::new();
        for file in rs_files {
            if file.file_name().and_then(|n| n.to_str()) == Some("icons.rs") {
                continue;
            }
            let src = fs::read_to_string(&file).expect("read rs source");
            for lit in extract_symbolic_literals(&src) {
                if !bundled.contains(lit.as_str()) {
                    unbundled.push(format!("{}: {lit}", file.display()));
                } else {
                    referenced.insert(lit);
                }
            }
        }

        assert!(
            unbundled.is_empty(),
            "Found non-Tabler or unbundled symbolic icons (must use bundled agy-*-symbolic):\n{}",
            unbundled.join("\n")
        );

        let unused: Vec<_> = bundled_owned.difference(&referenced).cloned().collect();
        assert!(
            unused.is_empty(),
            "Found unused bundled SVG icons in BUNDLED_SYMBOLIC_ICONS: {unused:?}"
        );
    }

    #[test]
    fn rewrite_desktop_icon_line_replaces_or_appends_icon_key() {
        let base = "[Desktop Entry]\nName=Agy Desktop\nIcon=io.github.agy.Desktop\nExec=agy-adwaita %F\n";
        let updated = rewrite_desktop_icon_line(base, "io.github.agy.Desktop-light");
        assert!(updated.contains("Icon=io.github.agy.Desktop-light\n"));
        assert!(!updated.contains("Icon=io.github.agy.Desktop\n"));
        assert!(updated.contains("Exec=agy-adwaita %F\n"));

        let missing = "[Desktop Entry]\nName=Agy Desktop\n";
        let appended = rewrite_desktop_icon_line(missing, "io.github.agy.Desktop-mono");
        assert!(appended.ends_with("Icon=io.github.agy.Desktop-mono\n"));
    }
}
