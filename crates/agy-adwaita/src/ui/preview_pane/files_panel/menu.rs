use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;

use crate::i18n;

use super::super::file_tree::relative_display_path;
use super::FilesPanel;
use super::node::FileNodeData;

impl FilesPanel {
    fn present_popover_at(&self, anchor: &impl IsA<gtk::Widget>, x: f64, y: f64, content: gtk::Box) {
        self.close_active_popover();
        let popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&content)
            .build();
        popover.set_parent(anchor);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

        let slot = Rc::clone(&self.active_popover);
        popover.connect_closed(move |pop| {
            let is_current = slot.borrow().as_ref() == Some(pop);
            if is_current {
                *slot.borrow_mut() = None;
            }
            if pop.parent().is_some() {
                pop.unparent();
            }
        });
        *self.active_popover.borrow_mut() = Some(popover.clone());
        popover.popup();
    }

    pub(super) fn show_background_context_menu(
        &self,
        anchor: &impl IsA<gtk::Widget>,
        x: f64,
        y: f64,
        root_dir: PathBuf,
    ) {
        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();

        let new_file_btn =
            make_ctx_menu_button("agy-file-plus-symbolic", i18n::t("preview.files.menu_new_file"), false);
        let new_dir_btn =
            make_ctx_menu_button("agy-folder-plus-symbolic", i18n::t("preview.files.menu_new_folder"), false);
        let refresh_btn =
            make_ctx_menu_button("agy-refresh-symbolic", i18n::t("preview.files.menu_refresh"), false);

        {
            let p = self.clone();
            let dir = root_dir.clone();
            new_file_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), false);
            });
        }
        {
            let p = self.clone();
            let dir = root_dir;
            new_dir_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), true);
            });
        }
        {
            let p = self.clone();
            refresh_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.rebuild_tree();
                p.emit_fs_changed(true);
            });
        }

        menu_box.append(&new_file_btn);
        menu_box.append(&new_dir_btn);
        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        menu_box.append(&refresh_btn);

        self.present_popover_at(anchor, x, y, menu_box);
    }

    pub(super) fn show_node_context_menu(
        &self,
        anchor: &impl IsA<gtk::Widget>,
        x: f64,
        y: f64,
        data: FileNodeData,
    ) {
        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();

        if !data.is_dir {
            let open_btn = make_ctx_menu_button(
                "agy-preview-symbolic",
                i18n::t("preview.files.menu_open_tab"),
                false,
            );
            let p = self.clone();
            let path = data.path.clone();
            open_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.emit_open_file(path.clone());
            });
            menu_box.append(&open_btn);
        }

        {
            let mention_btn = make_ctx_menu_button(
                "agy-file-import-symbolic",
                i18n::t("preview.files.menu_add_at"),
                false,
            );
            let p = self.clone();
            let path = data.path.clone();
            mention_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.emit_mention_path(path.clone());
            });
            menu_box.append(&mention_btn);
        }

        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let create_parent = if data.is_dir {
            data.path.clone()
        } else {
            data.path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.cwd.borrow().clone())
        };
        {
            let new_file_lbl = if data.is_dir {
                i18n::t("preview.files.menu_new_file")
            } else {
                i18n::t("preview.files.menu_new_file_next")
            };
            let btn = make_ctx_menu_button("agy-file-plus-symbolic", new_file_lbl, false);
            let p = self.clone();
            let dir = create_parent.clone();
            btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), false);
            });
            menu_box.append(&btn);
        }
        {
            let new_dir_lbl = if data.is_dir {
                i18n::t("preview.files.menu_new_folder")
            } else {
                i18n::t("preview.files.menu_new_folder_next")
            };
            let btn = make_ctx_menu_button("agy-folder-plus-symbolic", new_dir_lbl, false);
            let p = self.clone();
            let dir = create_parent;
            btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), true);
            });
            menu_box.append(&btn);
        }

        if !data.is_root_section {
            let rename_btn = make_ctx_menu_button(
                "agy-edit-symbolic",
                i18n::t("preview.files.menu_rename"),
                false,
            );
            {
                let p = self.clone();
                let path = data.path.clone();
                let is_dir = data.is_dir;
                rename_btn.connect_clicked(move |_| {
                    p.close_active_popover();
                    p.prompt_rename_entry(path.clone(), is_dir);
                });
            }
            menu_box.append(&rename_btn);

            let del_lbl = if data.is_dir {
                i18n::t("preview.files.menu_delete_folder")
            } else {
                i18n::t("preview.files.menu_delete_file")
            };
            let del_btn = make_ctx_menu_button("agy-trash-symbolic", del_lbl, true);
            {
                let p = self.clone();
                let path = data.path.clone();
                let is_dir = data.is_dir;
                del_btn.connect_clicked(move |_| {
                    p.close_active_popover();
                    p.prompt_delete_entry(path.clone(), is_dir);
                });
            }
            menu_box.append(&del_btn);
        }

        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        {
            let copy_rel_btn = make_ctx_menu_button(
                "agy-copy-symbolic",
                i18n::t("preview.files.menu_copy_rel_path"),
                false,
            );
            let p = self.clone();
            let path = data.path.clone();
            copy_rel_btn.connect_clicked(move |_| {
                p.close_active_popover();
                let rel = relative_display_path(&path, &p.cwd.borrow(), &p.roots.borrow());
                copy_to_clipboard(&rel);
                p.emit_toast(i18n::t("preview.files.rel_path_copied"));
            });
            menu_box.append(&copy_rel_btn);
        }
        {
            let copy_abs_btn = make_ctx_menu_button(
                "agy-copy-symbolic",
                i18n::t("preview.files.menu_copy_full_path"),
                false,
            );
            let p = self.clone();
            let path = data.path.clone();
            copy_abs_btn.connect_clicked(move |_| {
                p.close_active_popover();
                copy_to_clipboard(&path.display().to_string());
                p.emit_toast(i18n::t("preview.files.full_path_copied"));
            });
            menu_box.append(&copy_abs_btn);
        }
        {
            let ext_btn = make_ctx_menu_button(
                "agy-external-link-symbolic",
                i18n::t("preview.files.menu_open_system"),
                false,
            );
            let p = self.clone();
            let path = data.path;
            ext_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.emit_open_external(path.clone());
            });
            menu_box.append(&ext_btn);
        }

        self.present_popover_at(anchor, x, y, menu_box);
    }

    fn close_active_popover(&self) {
        let pop = self.active_popover.borrow_mut().take();
        if let Some(pop) = pop {
            pop.popdown();
            if pop.parent().is_some() {
                pop.unparent();
            }
        }
    }
}

fn make_ctx_menu_button(icon_name: &str, label: &str, destructive: bool) -> gtk::Button {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    let ic = gtk::Image::from_icon_name(icon_name);
    ic.add_css_class("sidebar-nav-icon");
    let lbl = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption"])
        .build();
    if destructive {
        ic.add_css_class("error");
        lbl.add_css_class("error");
    }
    row.append(&ic);
    row.append(&lbl);
    gtk::Button::builder()
        .child(&row)
        .focus_on_click(false)
        .css_classes(["flat", "preview-tab-action-row"])
        .build()
}

fn copy_to_clipboard(text: &str) {
    if let Some(display) = gdk::Display::default() {
        display.clipboard().set_text(text);
    }
}
