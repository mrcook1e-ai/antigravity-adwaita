use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
use crate::runtime::{CURRENT_APP_VERSION, ReleaseUpdateInfo, format_package_size};

use super::MainWindow;

impl MainWindow {
    pub(super) fn check_for_updates(&self, manual: bool) {
        let proxy = {
            let mut st = self.state.borrow_mut();
            if st.update_checking || st.update_installing {
                if manual {
                    return;
                }
                return;
            }
            if !manual && st.config.use_mock {
                return;
            }
            st.update_checking = true;
            st.config.settings.proxy.clone()
        };

        if manual {
            self.show_toast(i18n::t("shell.update.toast_checking"));
        }
        self.backend.check_for_updates(proxy, manual);
    }

    pub(super) fn handle_update_check_finished(
        &self,
        manual: bool,
        result: Result<Option<ReleaseUpdateInfo>, String>,
    ) {
        match result {
            Ok(Some(info)) => {
                let is_skipped = {
                    let mut st = self.state.borrow_mut();
                    st.update_checking = false;
                    let skipped = st.config.settings.skipped_update_version.as_deref()
                        == Some(info.version.as_str());
                    st.available_update = Some(info.clone());
                    skipped
                };

                if manual || !is_skipped {
                    self.update_banner.set_title(&i18n::tf(
                        "shell.update.banner_title",
                        &[("ver", &info.version)],
                    ));
                    self.update_banner
                        .set_button_label(Some(i18n::t("shell.update.banner_btn")));
                    self.update_banner.set_revealed(true);
                }

                if manual {
                    self.open_update_dialog();
                }
            }
            Ok(None) => {
                {
                    let mut st = self.state.borrow_mut();
                    st.update_checking = false;
                    st.available_update = None;
                }
                self.update_banner.set_revealed(false);
                if manual {
                    self.show_toast(&i18n::tf(
                        "shell.update.toast_up_to_date",
                        &[("ver", CURRENT_APP_VERSION)],
                    ));
                }
            }
            Err(err) => {
                self.state.borrow_mut().update_checking = false;
                tracing::debug!(error = %err, "Update check failed");
                if manual {
                    self.show_toast(&i18n::tf(
                        "shell.update.toast_check_failed",
                        &[("err", &err)],
                    ));
                }
            }
        }
    }

    pub(super) fn open_update_dialog(&self) {
        let (info, installing) = {
            let st = self.state.borrow();
            (st.available_update.clone(), st.update_installing)
        };
        let Some(info) = info else {
            self.check_for_updates(true);
            return;
        };

        let dialog = adw::AlertDialog::builder()
            .heading(i18n::tf(
                "shell.update.dialog.heading",
                &[("ver", &info.version)],
            ))
            .body(i18n::tf(
                "shell.update.dialog.body",
                &[("current", CURRENT_APP_VERSION), ("latest", &info.version)],
            ))
            .build();

        let extra_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(6)
            .build();

        if let Some(asset) = &info.package_asset {
            let pkg_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .halign(gtk::Align::Center)
                .build();
            let pkg_icon = gtk::Image::from_icon_name("agy-package-symbolic");
            pkg_icon.add_css_class("dim-label");
            let size_label = format_package_size(asset.size);
            let pkg_lbl = gtk::Label::builder()
                .label(format!("{} · {size_label}", asset.name))
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["caption", "dim-label", "monospace"])
                .build();
            pkg_row.append(&pkg_icon);
            pkg_row.append(&pkg_lbl);
            extra_box.append(&pkg_row);
        }

        if !info.release_notes.is_empty() {
            let preview_notes: String = info.release_notes.chars().take(1800).collect();
            let notes_label = gtk::Label::builder()
                .label(&preview_notes)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .xalign(0.0)
                .yalign(0.0)
                .selectable(true)
                .css_classes(["caption"])
                .build();
            let scroll = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .min_content_height(90)
                .max_content_height(210)
                .propagate_natural_height(true)
                .child(&notes_label)
                .css_classes(["card"])
                .build();
            notes_label.set_margin_top(10);
            notes_label.set_margin_bottom(10);
            notes_label.set_margin_start(12);
            notes_label.set_margin_end(12);
            extra_box.append(&scroll);
        }

        if extra_box.first_child().is_some() {
            dialog.set_extra_child(Some(&extra_box));
        }

        let can_auto_install = info.package_asset.is_some() && !installing;
        dialog.add_response("skip", i18n::t("shell.update.dialog.skip"));
        dialog.add_response("release", i18n::t("shell.update.dialog.open_release"));
        if can_auto_install {
            dialog.add_response("install", i18n::t("shell.update.dialog.install"));
            dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("install"));
        } else {
            dialog.set_response_appearance("release", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("release"));
        }
        dialog.set_close_response("cancel");

        let w = self.downgrade();
        let info_c = info.clone();
        dialog.connect_response(None, move |_, resp| {
            let Some(w) = w.upgrade() else {
                return;
            };
            match resp {
                "skip" => {
                    let snap = {
                        let mut st = w.state.borrow_mut();
                        st.config.settings.skipped_update_version = Some(info_c.version.clone());
                        st.config.settings.snapshot_for_persist()
                    };
                    if let Some((path, bytes)) = snap {
                        w.backend.persist_file(path, bytes);
                    }
                    w.update_banner.set_revealed(false);
                }
                "release" => {
                    gtk::UriLauncher::new(&info_c.html_url).launch(
                        Some(&w.window),
                        gio::Cancellable::NONE,
                        |_| {},
                    );
                }
                "install" => {
                    w.start_update_install(info_c.clone());
                }
                _ => {}
            }
        });

        dialog.present(Some(&self.window));
    }

    fn start_update_install(&self, info: ReleaseUpdateInfo) {
        let proxy = {
            let mut st = self.state.borrow_mut();
            if st.update_installing {
                return;
            }
            st.update_installing = true;
            st.config.settings.proxy.clone()
        };

        self.update_banner.set_title(&i18n::tf(
            "shell.update.banner_installing",
            &[("ver", &info.version)],
        ));
        self.update_banner.set_button_label(None);
        self.update_banner.set_revealed(true);
        self.show_toast(&i18n::tf(
            "shell.update.toast_downloading",
            &[("ver", &info.version)],
        ));
        self.backend.install_update(info, proxy);
    }

    pub(super) fn handle_update_install_finished(
        &self,
        version: String,
        result: Result<(), String>,
    ) {
        let available = {
            let mut st = self.state.borrow_mut();
            st.update_installing = false;
            st.available_update.clone()
        };

        match result {
            Ok(()) => {
                self.update_banner.set_revealed(false);
                let dialog = adw::AlertDialog::builder()
                    .heading(i18n::tf(
                        "shell.update.installed.heading",
                        &[("ver", &version)],
                    ))
                    .body(i18n::t("shell.update.installed.body"))
                    .build();
                dialog.add_response("later", i18n::t("shell.update.installed.later"));
                dialog.add_response("restart", i18n::t("shell.update.installed.restart"));
                dialog.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
                dialog.set_default_response(Some("restart"));
                dialog.set_close_response("later");

                let w = self.downgrade();
                dialog.connect_response(None, move |_, resp| {
                    if resp == "restart"
                        && let Some(w) = w.upgrade()
                    {
                        w.restart_after_update();
                    }
                });
                dialog.present(Some(&self.window));
            }
            Err(err) => {
                if let Some(info) = available {
                    self.update_banner.set_title(&i18n::tf(
                        "shell.update.banner_title",
                        &[("ver", &info.version)],
                    ));
                    self.update_banner
                        .set_button_label(Some(i18n::t("shell.update.banner_btn")));
                    self.update_banner.set_revealed(true);
                } else {
                    self.update_banner.set_revealed(false);
                }
                self.show_toast(&i18n::tf(
                    "shell.update.toast_install_failed",
                    &[("err", &err)],
                ));
            }
        }
    }

    fn restart_after_update(&self) {
        let exe = std::env::current_exe()
            .ok()
            .filter(|p| p.is_file())
            .unwrap_or_else(|| std::path::PathBuf::from("/usr/bin/agy-adwaita"));
        if let Err(err) = std::process::Command::new(&exe).spawn() {
            tracing::warn!(%err, path = %exe.display(), "Failed to relaunch agy-adwaita after update");
            self.show_toast(&i18n::tf(
                "shell.update.toast_restart_failed",
                &[("err", &err.to_string())],
            ));
            return;
        }
        self.finalize_window_shutdown();
    }
}
