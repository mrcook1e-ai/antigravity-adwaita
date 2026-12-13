use std::path::Path;

use gtk4 as gtk;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{ComposerAttachment, folder_display_name, truncate_chars};

use super::Composer;

pub(super) struct AttachmentsStripWidgets {
    pub scroll: gtk::ScrolledWindow,
    pub list_box: gtk::Box,
}

/// Builds the horizontal attachment chip & thumbnail strip (hidden when empty).
pub(super) fn build_attachments_strip() -> AttachmentsStripWidgets {
    let list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .visible(false)
        .child(&list_box)
        .build();
    AttachmentsStripWidgets { scroll, list_box }
}

impl Composer {
    pub fn add_attachment(&self, att: ComposerAttachment) {
        self.attachments.borrow_mut().push(att);
        self.rebuild_attachments_strip();
        self.refresh_button_state();
    }

    pub(super) fn open_attachment_dialog(&self, images_only: bool) {
        let dialog = gtk::FileDialog::builder()
            .title(if images_only {
                i18n::t("shell.composer.attach_image_dialog")
            } else {
                i18n::t("shell.composer.attach_file_dialog")
            })
            .modal(true)
            .build();
        if images_only {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some(i18n::t("shell.composer.image_filter_name")));
            filter.add_mime_type("image/png");
            filter.add_mime_type("image/jpeg");
            filter.add_mime_type("image/webp");
            filter.add_mime_type("image/gif");
            let list = gio::ListStore::new::<gtk::FileFilter>();
            list.append(&filter);
            dialog.set_filters(Some(&list));
        }
        let cwd = self.cwd.borrow().clone();
        if cwd.is_dir() {
            dialog.set_initial_folder(Some(&gio::File::for_path(&cwd)));
        }
        let parent = self
            .root
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok());
        let this = self.clone();
        dialog.open(parent.as_ref(), gio::Cancellable::NONE, move |res| {
            if let Ok(file) = res {
                if let Some(path) = file.path() {
                    this.attach_path(&path);
                }
            }
        });
    }

    pub fn attach_path(&self, path: &Path) {
        if !path.is_file() {
            return;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let img_mime = match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "webp" => Some("image/webp"),
            "gif" => Some("image/gif"),
            _ => None,
        };
        if let Some(mime) = img_mime {
            const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
            if !self.supports_image.get() {
                self.emit_toast(i18n::t("shell.composer.err_images_unsupported"));
                return;
            }
            match std::fs::metadata(path) {
                Ok(meta) if meta.len() > MAX_IMAGE_BYTES => {
                    self.emit_toast(i18n::t("shell.composer.err_image_too_large"));
                }
                Ok(_) => match std::fs::read(path) {
                    Ok(bytes) if bytes.len() <= MAX_IMAGE_BYTES as usize => {
                        self.add_attachment(ComposerAttachment::Image {
                            name: folder_display_name(path),
                            mime_type: mime.to_string(),
                            bytes,
                            source_path: Some(path.to_path_buf()),
                        });
                    }
                    Ok(_) => self.emit_toast(i18n::t("shell.composer.err_image_too_large")),
                    Err(err) => self.emit_toast(&i18n::tf(
                        "shell.composer.err_read_image",
                        &[("err", &err.to_string())],
                    )),
                },
                Err(err) => self.emit_toast(&i18n::tf(
                    "shell.composer.err_read_image",
                    &[("err", &err.to_string())],
                )),
            }
        } else {
            let already_attached = self.attachments.borrow().iter().any(|att| {
                matches!(att, ComposerAttachment::File { path: p, .. } if p == path)
            });
            if already_attached {
                self.emit_toast(i18n::t("shell.composer.err_already_attached"));
                return;
            }
            let cwd = self.cwd.borrow();
            let display_label = path
                .strip_prefix(&*cwd)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| folder_display_name(path));
            drop(cwd);
            self.add_attachment(ComposerAttachment::File {
                path: path.to_path_buf(),
                display_label,
            });
        }
    }

    /// Inserts a directory `@rel/dir/ ` mention into the composer input buffer and focuses it.
    pub fn insert_dir_mention(&self, path: &Path) {
        let cwd = self.cwd.borrow();
        let display = path
            .strip_prefix(&*cwd)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path.display().to_string());
        drop(cwd);

        let token = format!("@{}/ ", display.trim_end_matches('/'));
        let buf = self.text_view.buffer();
        let existing = buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string();
        let prefix = if existing.is_empty() || existing.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        let mut end = buf.end_iter();
        buf.insert(&mut end, &format!("{prefix}{token}"));
        let end_after = buf.end_iter();
        buf.place_cursor(&end_after);
        self.placeholder.set_visible(buf.char_count() == 0);
        self.refresh_button_state();
        self.focus_input();
    }

    pub(super) fn rebuild_attachments_strip(&self) {
        while let Some(c) = self.attachments_box.first_child() {
            self.attachments_box.remove(&c);
        }
        let items = self.attachments.borrow().clone();
        self.attachments_scroll.set_visible(!items.is_empty());

        for (idx, att) in items.iter().enumerate() {
            let chip = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .css_classes(["composer-attach-chip"])
                .build();

            if let ComposerAttachment::Image { bytes, .. } = att {
                let gbytes = glib::Bytes::from(bytes);
                if let Ok(tex) = gdk::Texture::from_bytes(&gbytes) {
                    let pic = gtk::Picture::for_paintable(&tex);
                    pic.set_size_request(28, 28);
                    pic.set_can_shrink(true);
                    pic.set_content_fit(gtk::ContentFit::Cover);
                    pic.add_css_class("composer-thumb");
                    chip.append(&pic);
                } else {
                    chip.append(&gtk::Image::from_icon_name(att.icon_name()));
                }
            } else {
                let ic = gtk::Image::from_icon_name(att.icon_name());
                ic.add_css_class("dim-label");
                chip.append(&ic);
            }

            let lbl = gtk::Label::builder()
                .label(truncate_chars(&att.chip_label(), 30))
                .css_classes(["caption"])
                .build();
            chip.append(&lbl);

            let rm_btn = gtk::Button::builder()
                .icon_name("agy-x-symbolic")
                .tooltip_text(i18n::t("shell.composer.remove_attachment_tooltip"))
                .focus_on_click(false)
                .css_classes(["flat", "circular", "composer-chip-close"])
                .build();
            let this = self.clone();
            rm_btn.connect_clicked(move |_| {
                let mut list = this.attachments.borrow_mut();
                if idx < list.len() {
                    list.remove(idx);
                }
                drop(list);
                this.rebuild_attachments_strip();
                this.refresh_button_state();
            });
            chip.append(&rm_btn);

            self.attachments_box.append(&chip);
        }
    }

    pub(super) fn wire_drop_target(&self) {
        let drop_target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        {
            let shell = self.shell.clone();
            drop_target.connect_enter(move |_, _, _| {
                shell.add_css_class("composer-drop-active");
                gdk::DragAction::COPY
            });
        }
        {
            let shell = self.shell.clone();
            drop_target.connect_leave(move |_| {
                shell.remove_css_class("composer-drop-active");
            });
        }
        let this = self.clone();
        drop_target.connect_drop(move |_target, value, _x, _y| {
            this.shell.remove_css_class("composer-drop-active");
            if let Ok(file_list) = value.get::<gdk::FileList>() {
                let mut handled = false;
                for file in file_list.files() {
                    if let Some(path) = file.path() {
                        if path.is_dir() {
                            this.insert_dir_mention(&path);
                            handled = true;
                        } else if path.is_file() {
                            this.attach_path(&path);
                            handled = true;
                        }
                    }
                }
                return handled;
            }
            false
        });
        self.shell.add_controller(drop_target);
    }

    pub(super) fn try_paste_clipboard_image(&self) -> bool {
        let Some(display) = gdk::Display::default() else {
            return false;
        };
        let clipboard = display.clipboard();
        if !clipboard
            .formats()
            .contains_type(gdk::Texture::static_type())
        {
            return false;
        }
        if !self.supports_image.get() {
            self.emit_toast(i18n::t("shell.composer.err_images_unsupported"));
            return true;
        }
        let this = self.clone();
        clipboard.read_texture_async(gio::Cancellable::NONE, move |res| {
            if let Ok(Some(tex)) = res {
                let png = tex.save_to_png_bytes();
                let bytes = png.to_vec();
                let count = this.attachments.borrow().len() + 1;
                this.add_attachment(ComposerAttachment::Image {
                    name: i18n::tf(
                        "shell.composer.clipboard_image_name",
                        &[("n", &count.to_string())],
                    ),
                    mime_type: "image/png".to_string(),
                    bytes,
                    source_path: None,
                });
            }
        });
        true
    }
}
