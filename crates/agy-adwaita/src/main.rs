mod customizations;
mod fuzzy;
mod runtime;
mod state;
mod tray;
mod ui;

use std::cell::RefCell;

use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::LaunchConfig;
use crate::ui::window::MainWindow;

const APP_ID: &str = "io.github.agy.Desktop";

fn main() -> gtk::glib::ExitCode {
    // Prefer GTK4's hardware-accelerated `gl` renderer by default on Wayland unless
    // the user explicitly overrides `GSK_RENDERER`, avoiding noisy Vulkan swapchain
    // `VK_SUBOPTIMAL_KHR` / `gdk_frame_timings_presented` warnings on fractional-scaled Mutter.
    if std::env::var_os("GSK_RENDERER").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        // SAFETY: Executed once on the main thread before GTK or any worker threads are spawned.
        unsafe {
            std::env::set_var("GSK_RENDERER", "gl");
        }
    }

    let raw_args: Vec<String> = std::env::args().collect();
    let program_name = raw_args
        .first()
        .cloned()
        .unwrap_or_else(|| "agy-adwaita".to_string());
    let launch_cfg = LaunchConfig::from_args(raw_args);

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .build();

    app.connect_startup(|_| {
        load_css();
        setup_icons();
    });

    let cfg_cell = RefCell::new(Some(launch_cfg));
    app.connect_activate(move |app| {
        if let Some(existing) = app.active_window() {
            existing.present();
            return;
        }
        let cfg = cfg_cell
            .borrow_mut()
            .take()
            .unwrap_or_else(|| LaunchConfig::from_args(std::iter::empty::<String>()));
        let main_window = MainWindow::build(app, cfg);
        main_window.present();
    });

    // Pass only argv[0] so Gio::Application doesn't reject our custom CLI flags (--mock, --proxy-pool, etc.).
    app.run_with_args(&[program_name])
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));

    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn setup_icons() {
    gtk::Window::set_default_icon_name(APP_ID);
    if let Some(display) = gdk::Display::default() {
        let icon_theme = gtk::IconTheme::for_display(&display);
        let local_icons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/icons");
        if local_icons.is_dir() {
            icon_theme.add_search_path(&local_icons);
        }
    }
}
