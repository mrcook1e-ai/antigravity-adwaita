use std::collections::HashSet;
use std::path::PathBuf;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
use crate::state::folder_display_name;

use super::super::file_tree::{
    relative_display_path, validate_and_resolve_new_entry, validate_and_resolve_rename,
};
use super::FilesPanel;

impl FilesPanel {
    fn parent_window(&self) -> Option<gtk::Window> {
        self.root.root().and_downcast::<gtk::Window>()
    }

    pub(super) fn prompt_create_entry(&self, parent_dir: PathBuf, is_dir: bool) {
        let Some(win) = self.parent_window() else {
            return;
        };
        let rel_parent =
            relative_display_path(&parent_dir, &self.cwd.borrow(), &self.roots.borrow());
        let heading = if is_dir {
            i18n::t("preview.files.new_folder_title")
        } else {
            i18n::t("preview.files.new_file_title")
        };
        let body = i18n::tf("preview.files.location_body", &[("path", &rel_parent)]);
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .build();
        dialog.add_response("cancel", i18n::t("preview.common.cancel"));
        dialog.add_response("create", i18n::t("preview.files.create_btn"));
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");

        let entry = gtk::Entry::builder()
            .placeholder_text(if is_dir {
                i18n::t("preview.files.folder_placeholder")
            } else {
                i18n::t("preview.files.file_placeholder")
            })
            .activates_default(true)
            .margin_top(6)
            .build();
        let entry_focus = entry.clone();
        dialog.set_extra_child(Some(&entry));

        let p = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp != "create" {
                return;
            }
            let raw = entry.text().to_string();
            let target = match validate_and_resolve_new_entry(&parent_dir, &raw) {
                Ok(t) => t,
                Err(msg) => {
                    p.emit_toast(&msg);
                    return;
                }
            };

            let res = if is_dir {
                std::fs::create_dir_all(&target)
            } else {
                if let Some(par) = target.parent()
                    && let Err(e) = std::fs::create_dir_all(par)
                {
                    p.emit_toast(&i18n::tf(
                        "preview.files.err_create_dir",
                        &[("err", &e.to_string())],
                    ));
                    return;
                }
                std::fs::File::create_new(&target).map(|_| ())
            };

            match res {
                Ok(()) => {
                    // Expand ancestor chain so the newly created entry is immediately visible
                    let mut anc = target.parent();
                    while let Some(d) = anc {
                        if d == parent_dir {
                            p.expanded_dirs.borrow_mut().insert(d.to_path_buf());
                            break;
                        }
                        p.expanded_dirs.borrow_mut().insert(d.to_path_buf());
                        anc = d.parent();
                    }
                    p.rebuild_tree();
                    p.emit_fs_changed(true);
                    if !is_dir {
                        p.emit_open_file(target);
                    } else {
                        p.emit_toast(i18n::t("preview.files.folder_created"));
                    }
                }
                Err(err) => {
                    p.emit_toast(&i18n::tf(
                        "preview.files.err_create",
                        &[("err", &err.to_string())],
                    ));
                }
            }
        });

        glib::idle_add_local_once(move || {
            entry_focus.grab_focus();
        });
        dialog.present(Some(&win));
    }

    pub(super) fn prompt_rename_entry(&self, old_path: PathBuf, is_dir: bool) {
        let Some(win) = self.parent_window() else {
            return;
        };
        let current_name = folder_display_name(&old_path);
        let dialog = adw::AlertDialog::builder()
            .heading(if is_dir {
                i18n::t("preview.files.rename_folder_title")
            } else {
                i18n::t("preview.files.rename_file_title")
            })
            .body(&i18n::tf(
                "preview.files.current_name_body",
                &[("name", &current_name)],
            ))
            .build();
        dialog.add_response("cancel", i18n::t("preview.common.cancel"));
        dialog.add_response("rename", i18n::t("preview.files.rename_btn"));
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("rename"));
        dialog.set_close_response("cancel");

        let entry = gtk::Entry::builder()
            .text(&current_name)
            .activates_default(true)
            .margin_top(6)
            .build();
        let entry_focus = entry.clone();
        dialog.set_extra_child(Some(&entry));

        let p = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp != "rename" {
                return;
            }
            let raw = entry.text().to_string();
            let target = match validate_and_resolve_rename(&old_path, &raw) {
                Ok(t) => t,
                Err(msg) => {
                    p.emit_toast(&msg);
                    return;
                }
            };
            match std::fs::rename(&old_path, &target) {
                Ok(()) => {
                    // Remap expanded paths under renamed directory
                    if is_dir {
                        let mut exp = p.expanded_dirs.borrow_mut();
                        let updated: HashSet<PathBuf> = exp
                            .drain()
                            .map(|d| {
                                if let Ok(tail) = d.strip_prefix(&old_path) {
                                    target.join(tail)
                                } else {
                                    d
                                }
                            })
                            .collect();
                        *exp = updated;
                    }
                    p.rebuild_tree();
                    p.emit_fs_changed(true);
                    p.emit_toast(i18n::t("preview.files.renamed_toast"));
                }
                Err(err) => {
                    p.emit_toast(&i18n::tf(
                        "preview.files.err_rename",
                        &[("err", &err.to_string())],
                    ));
                }
            }
        });

        let select_end = if !is_dir {
            current_name
                .rfind('.')
                .filter(|&dot| dot > 0)
                .map(|dot| current_name[..dot].chars().count() as i32)
                .unwrap_or(-1)
        } else {
            -1
        };
        glib::idle_add_local_once(move || {
            entry_focus.grab_focus();
            entry_focus.select_region(0, select_end);
        });
        dialog.present(Some(&win));
    }

    pub(super) fn prompt_delete_entry(&self, target: PathBuf, is_dir: bool) {
        let Some(win) = self.parent_window() else {
            return;
        };
        let rel = relative_display_path(&target, &self.cwd.borrow(), &self.roots.borrow());
        let heading = if is_dir {
            i18n::t("preview.files.delete_folder_title")
        } else {
            i18n::t("preview.files.delete_file_title")
        };
        let body = if is_dir {
            i18n::tf("preview.files.delete_folder_body", &[("name", &rel)])
        } else {
            i18n::tf("preview.files.delete_file_body", &[("name", &rel)])
        };

        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .build();
        dialog.add_response("cancel", i18n::t("preview.common.cancel"));
        dialog.add_response("delete", i18n::t("preview.files.delete_btn"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let p = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp != "delete" {
                return;
            }
            let gfile = gio::File::for_path(&target);
            let res = match gfile.trash(gio::Cancellable::NONE) {
                Ok(()) => Ok(i18n::t("preview.files.moved_to_trash")),
                Err(_) => {
                    let fs_res = if is_dir {
                        std::fs::remove_dir_all(&target)
                    } else {
                        std::fs::remove_file(&target)
                    };
                    fs_res
                        .map(|()| i18n::t("preview.files.deleted_from_disk"))
                        .map_err(|e| e.to_string())
                }
            };
            match res {
                Ok(msg) => {
                    p.expanded_dirs
                        .borrow_mut()
                        .retain(|d| !d.starts_with(&target));
                    p.rebuild_tree();
                    if !p.filter_entry.text().trim().is_empty() {
                        p.rebuild_filter_results();
                    }
                    p.emit_fs_changed(true);
                    p.emit_toast(msg);
                }
                Err(err) => {
                    p.emit_toast(&i18n::tf("preview.files.err_delete", &[("err", &err)]));
                }
            }
        });
        dialog.present(Some(&win));
    }
}
