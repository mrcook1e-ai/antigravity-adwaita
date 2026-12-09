use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use agy_acp::{SessionConfigOption, SessionModesState};
use gtk4 as gtk;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use serde_json::Value;

use crate::fuzzy::rank_matches;
use crate::state::{
    ComposerAttachment, ComposerDraft, ComposerSubmission, GitRepoInfo, MentionCandidate,
    MentionKind, SendKeyPref, SlashCommandItem, folder_display_name, truncate_chars,
};

#[derive(Debug, Clone)]
enum AutocompleteTrigger {
    Mention {
        start_char: i32,
        end_char: i32,
        query: String,
    },
    Slash {
        start_char: i32,
        end_char: i32,
        query: String,
    },
}

#[derive(Debug, Clone)]
enum AutocompleteItem {
    Mention(MentionCandidate),
    Slash(SlashCommandItem),
}

/// Clean flat Antigravity App-style Smart Composer:
/// - `+` action menu (`@` mentions, `/` commands, `!` shell mode, attach files/images/Git diff)
/// - Live fuzzy popovers for `@file`/`@rule`/`@skill` and `/` slash commands
/// - `!` terminal shell command mode with visual accent badge
/// - Multimodal attachments (`Ctrl+V` clipboard images, Drag-and-Drop, `+` picker)
/// - Dynamic ACP Model / Thinking / Mode dropdowns (`configOptions` / `modes`)
/// - Attached Git strip (`Local / Worktree · ⎇ branch · • N`).
#[derive(Clone)]
pub struct Composer {
    root: adw::Clamp,
    shell: gtk::Box,
    attachments_scroll: gtk::ScrolledWindow,
    attachments_box: gtk::Box,
    shell_badge: gtk::Box,
    text_view: gtk::TextView,
    placeholder: gtk::Label,
    controls_box: gtk::Box,
    action_btn: gtk::Button,
    footer_strip: gtk::Box,
    worktree_box: gtk::Box,
    branch_box: gtk::Box,
    git_status_box: gtk::Box,
    ac_popover: gtk::Popover,
    ac_scroll: gtk::ScrolledWindow,
    ac_list: gtk::ListBox,
    ac_header: gtk::Label,
    ac_items: Rc<RefCell<Vec<AutocompleteItem>>>,
    ac_trigger: Rc<RefCell<Option<AutocompleteTrigger>>>,
    plus_popover: gtk::Popover,
    attachments: Rc<RefCell<Vec<ComposerAttachment>>>,
    mention_candidates: Rc<RefCell<Vec<MentionCandidate>>>,
    slash_commands: Rc<RefCell<Vec<SlashCommandItem>>>,
    cwd: Rc<RefCell<PathBuf>>,
    shell_mode: Rc<Cell<bool>>,
    supports_image: Rc<Cell<bool>>,
    is_streaming: Rc<Cell<bool>>,
    is_connected: Rc<Cell<bool>>,
    is_busy_creating: Rc<Cell<bool>>,
    suppress_dropdowns: Rc<Cell<bool>>,
    suppress_text_signals: Rc<Cell<bool>>,
    send_key: Rc<Cell<SendKeyPref>>,
    on_send: Rc<RefCell<Option<Box<dyn Fn(ComposerSubmission)>>>>,
    on_cancel: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_config_changed: Rc<RefCell<Option<Box<dyn Fn(String, Value)>>>>,
    on_mode_changed: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_branch_changed: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_create_branch: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_select_worktree: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    on_create_worktree: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_open_git_panel: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_toast: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
}

impl Composer {
    pub fn new() -> Self {
        let shell = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["composer-shell"])
            .build();

        let main_area = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["composer-main"])
            .build();

        // Attachment chips & image thumbnails strip (hidden when empty)
        let attachments_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let attachments_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .visible(false)
            .child(&attachments_box)
            .build();
        main_area.append(&attachments_scroll);

        // Input row: optional `$` Shell Mode pill + TextView overlay
        let input_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Start)
            .build();

        let shell_badge = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .margin_top(4)
            .visible(false)
            .css_classes(["composer-shell-badge"])
            .build();
        shell_badge.append(&gtk::Image::from_icon_name("utilities-terminal-symbolic"));
        shell_badge.append(
            &gtk::Label::builder()
                .label("!")
                .css_classes(["caption", "monospace", "heading"])
                .build(),
        );

        let text_view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .hexpand(true)
            .top_margin(4)
            .bottom_margin(4)
            .left_margin(2)
            .right_margin(2)
            .css_classes(["composer-input"])
            .build();

        let placeholder = gtk::Label::builder()
            .label("Спросите что угодно… (@ файлы, / команды, ! терминал)")
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_top(4)
            .margin_start(3)
            .can_target(false)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["composer-placeholder"])
            .build();

        let input_overlay = gtk::Overlay::new();
        input_overlay.set_hexpand(true);
        input_overlay.set_child(Some(&text_view));
        input_overlay.add_overlay(&placeholder);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .hexpand(true)
            .min_content_height(38)
            .max_content_height(176)
            .child(&input_overlay)
            .build();

        input_row.append(&shell_badge);
        input_row.append(&scroller);
        main_area.append(&input_row);

        // Action strip inside composer: `+` button + dynamic model/thinking/mode dropdowns + Send/Stop
        let action_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();

        let plus_pop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .width_request(256)
            .build();
        let plus_popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&plus_pop_box)
            .build();

        let plus_btn = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .popover(&plus_popover)
            .tooltip_text("Добавить контекст, файл, изображение или команду (+)")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "composer-plus-btn"])
            .build();

        let controls_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();

        let spacer = gtk::Box::builder().hexpand(true).build();

        let action_btn = gtk::Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("Отправить (Enter)")
            .focus_on_click(false)
            .css_classes(["circular", "composer-send-btn", "composer-send-idle"])
            .sensitive(false)
            .build();

        action_row.append(&plus_btn);
        action_row.append(&controls_box);
        action_row.append(&spacer);
        action_row.append(&action_btn);
        main_area.append(&action_row);

        // Autocomplete popover for `@` mentions & `/` slash commands (keeps keyboard focus in TextView!)
        let ac_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        let ac_header = gtk::Label::builder()
            .label("Контекст (@)")
            .halign(gtk::Align::Start)
            .css_classes(["caption", "dim-label", "composer-ac-header"])
            .build();
        let ac_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["composer-ac-list"])
            .build();
        let ac_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(264)
            .width_request(400)
            .child(&ac_list)
            .build();
        ac_box.append(&ac_header);
        ac_box.append(&ac_scroll);
        let ac_popover = gtk::Popover::builder()
            .has_arrow(false)
            .autohide(false)
            .can_focus(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&ac_box)
            .build();
        ac_popover.set_parent(&shell);

        // Subtle attached bottom bar (like `Local · ⎇ main ▾ · • 3` in Antigravity App; shown in Git repos)
        let footer_strip = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .valign(gtk::Align::Center)
            .css_classes(["composer-footer-strip"])
            .visible(false)
            .build();

        let worktree_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();

        let branch_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .visible(false)
            .build();

        let git_spacer = gtk::Box::builder().hexpand(true).build();

        let git_status_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();

        footer_strip.append(&worktree_box);
        footer_strip.append(&branch_box);
        footer_strip.append(&git_spacer);
        footer_strip.append(&git_status_box);

        shell.append(&main_area);
        shell.append(&footer_strip);

        let root = adw::Clamp::builder()
            .maximum_size(740)
            .tightening_threshold(580)
            .margin_start(18)
            .margin_end(18)
            .margin_top(0)
            .margin_bottom(14)
            .child(&shell)
            .build();

        let composer = Self {
            root,
            shell,
            attachments_scroll,
            attachments_box,
            shell_badge,
            text_view,
            placeholder,
            controls_box,
            action_btn,
            footer_strip,
            worktree_box,
            branch_box,
            git_status_box,
            ac_popover,
            ac_scroll,
            ac_list,
            ac_header,
            ac_items: Rc::new(RefCell::new(Vec::new())),
            ac_trigger: Rc::new(RefCell::new(None)),
            plus_popover: plus_popover.clone(),
            attachments: Rc::new(RefCell::new(Vec::new())),
            mention_candidates: Rc::new(RefCell::new(Vec::new())),
            slash_commands: Rc::new(RefCell::new(Vec::new())),
            cwd: Rc::new(RefCell::new(PathBuf::from("."))),
            shell_mode: Rc::new(Cell::new(false)),
            supports_image: Rc::new(Cell::new(true)),
            is_streaming: Rc::new(Cell::new(false)),
            is_connected: Rc::new(Cell::new(false)),
            is_busy_creating: Rc::new(Cell::new(false)),
            suppress_dropdowns: Rc::new(Cell::new(false)),
            suppress_text_signals: Rc::new(Cell::new(false)),
            send_key: Rc::new(Cell::new(SendKeyPref::Enter)),
            on_send: Rc::new(RefCell::new(None)),
            on_cancel: Rc::new(RefCell::new(None)),
            on_config_changed: Rc::new(RefCell::new(None)),
            on_mode_changed: Rc::new(RefCell::new(None)),
            on_branch_changed: Rc::new(RefCell::new(None)),
            on_create_branch: Rc::new(RefCell::new(None)),
            on_select_worktree: Rc::new(RefCell::new(None)),
            on_create_worktree: Rc::new(RefCell::new(None)),
            on_open_git_panel: Rc::new(RefCell::new(None)),
            on_toast: Rc::new(RefCell::new(None)),
        };

        composer.populate_plus_menu(&plus_pop_box, &plus_popover);
        composer.wire_signals();
        composer.wire_drop_target();
        composer
    }

    pub fn set_cwd(&self, cwd: PathBuf) {
        *self.cwd.borrow_mut() = cwd;
    }

    pub fn set_supports_image(&self, supported: bool) {
        self.supports_image.set(supported);
    }

    pub fn set_mention_candidates(&self, items: Vec<MentionCandidate>) {
        *self.mention_candidates.borrow_mut() = items;
    }

    pub fn set_slash_commands(&self, commands: Vec<SlashCommandItem>) {
        *self.slash_commands.borrow_mut() = commands;
    }

    pub fn add_attachment(&self, att: ComposerAttachment) {
        self.attachments.borrow_mut().push(att);
        self.rebuild_attachments_strip();
        self.refresh_button_state();
    }

    /// Captures current unsent text, attachments, and `!` shell mode for per-session draft isolation.
    pub fn snapshot_draft(&self) -> ComposerDraft {
        let buf = self.text_view.buffer();
        let text = buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string();
        ComposerDraft {
            text,
            attachments: self.attachments.borrow().clone(),
            shell_mode: self.shell_mode.get(),
        }
    }

    /// Replaces composer contents with a saved session/project draft without triggering `!` or popovers.
    pub fn restore_draft(&self, draft: ComposerDraft) {
        self.hide_autocomplete();
        self.plus_popover.popdown();
        self.text_view.reset_im_context();

        self.suppress_text_signals.set(true);
        let buf = self.text_view.buffer();
        buf.set_text(&draft.text);
        let end = buf.end_iter();
        buf.place_cursor(&end);
        self.placeholder.set_visible(buf.char_count() == 0);
        self.suppress_text_signals.set(false);

        *self.attachments.borrow_mut() = draft.attachments;
        self.rebuild_attachments_strip();
        self.set_shell_mode(draft.shell_mode);
    }

    pub fn set_shell_mode(&self, enabled: bool) {
        self.shell_mode.set(enabled);
        self.shell_badge.set_visible(enabled);
        if enabled {
            self.shell.add_css_class("composer-shell-bash");
            self.placeholder
                .set_label("Команда терминала (Enter — выполнить, Esc — выход)…");
            self.hide_autocomplete();
        } else {
            self.shell.remove_css_class("composer-shell-bash");
            self.placeholder
                .set_label("Спросите что угодно… (@ файлы, / команды, ! терминал)");
        }
        self.apply_action_button_icon();
        self.refresh_button_state();
    }

    fn populate_plus_menu(&self, menu_box: &gtk::Box, popover: &gtk::Popover) {
        let add_item = |icon: &str, title: &str, subtitle: &str| -> gtk::Button {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(9)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(icon);
            ic.add_css_class("sidebar-nav-icon");
            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            col.append(
                &gtk::Label::builder()
                    .label(title)
                    .halign(gtk::Align::Start)
                    .css_classes(["caption", "heading"])
                    .build(),
            );
            col.append(
                &gtk::Label::builder()
                    .label(subtitle)
                    .halign(gtk::Align::Start)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
            row.append(&ic);
            row.append(&col);
            let btn = gtk::Button::builder()
                .child(&row)
                .focus_on_click(false)
                .css_classes(["flat"])
                .build();
            menu_box.append(&btn);
            btn
        };

        // 1. `@` Mention files/rules/skills
        let b_at = add_item(
            "mail-attachment-symbolic",
            "Упомянуть контекст (@)",
            "Файлы проекта, правила и навыки",
        );
        {
            let this = self.clone();
            let pop = popover.clone();
            b_at.connect_clicked(move |_| {
                pop.popdown();
                this.set_shell_mode(false);
                this.insert_trigger_prefix("@");
            });
        }

        // 2. `/` Slash command
        let b_slash = add_item(
            "application-x-addon-symbolic",
            "Команды и навыки (/)",
            "Slash-команды агента и быстрые действия",
        );
        {
            let this = self.clone();
            let pop = popover.clone();
            b_slash.connect_clicked(move |_| {
                pop.popdown();
                this.set_shell_mode(false);
                let buf = this.text_view.buffer();
                if buf.char_count() == 0 {
                    buf.set_text("/");
                } else {
                    this.insert_trigger_prefix("/");
                }
                this.focus_input();
                this.refresh_autocomplete();
            });
        }

        // 3. `!` Shell command mode
        let b_bang = add_item(
            "utilities-terminal-symbolic",
            "Команда терминала (!)",
            "Выполнить локально и показать вывод в чате",
        );
        {
            let this = self.clone();
            let pop = popover.clone();
            b_bang.connect_clicked(move |_| {
                pop.popdown();
                this.set_shell_mode(!this.shell_mode.get());
                this.focus_input();
            });
        }

        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        // 4. Attach file from disk
        let b_file = add_item(
            "document-open-symbolic",
            "Прикрепить файл…",
            "Вложить текст или код в контекст",
        );
        {
            let this = self.clone();
            let pop = popover.clone();
            b_file.connect_clicked(move |_| {
                pop.popdown();
                this.open_attachment_dialog(false);
            });
        }

        // 5. Attach image from disk
        let b_img = add_item(
            "insert-image-symbolic",
            "Прикрепить изображение…",
            "PNG/JPG/WebP (также Ctrl+V или перетаскивание)",
        );
        {
            let this = self.clone();
            let pop = popover.clone();
            b_img.connect_clicked(move |_| {
                pop.popdown();
                this.open_attachment_dialog(true);
            });
        }

        // 6. Attach Git diff
        let b_diff = add_item(
            "document-edit-symbolic",
            "Прикрепить Git diff",
            "Добавить текущие изменения репозитория",
        );
        {
            let this = self.clone();
            let pop = popover.clone();
            b_diff.connect_clicked(move |_| {
                pop.popdown();
                let cwd = this.cwd.borrow().clone();
                this.add_attachment(ComposerAttachment::GitDiff {
                    cwd,
                    label: "Git diff".to_string(),
                });
                this.focus_input();
            });
        }
    }

    fn insert_trigger_prefix(&self, ch: &str) {
        self.text_view.reset_im_context();
        let buf = self.text_view.buffer();
        let mut iter = buf.iter_at_offset(buf.cursor_position());
        let needs_space = if iter.offset() > 0 {
            let mut prev = iter;
            prev.backward_char();
            !prev.char().is_whitespace()
        } else {
            false
        };
        let to_insert = if needs_space {
            format!(" {ch}")
        } else {
            ch.to_string()
        };
        buf.insert(&mut iter, &to_insert);
        self.focus_input();
        self.refresh_autocomplete();
    }

    fn open_attachment_dialog(&self, images_only: bool) {
        let dialog = gtk::FileDialog::builder()
            .title(if images_only {
                "Прикрепить изображение"
            } else {
                "Прикрепить файл"
            })
            .modal(true)
            .build();
        if images_only {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Изображения (PNG, JPEG, WebP, GIF)"));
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
            if !self.supports_image.get() {
                self.emit_toast("Текущий ACP-агент не поддерживает вложения изображений");
                return;
            }
            match std::fs::read(path) {
                Ok(bytes) if bytes.len() <= 10 * 1024 * 1024 => {
                    self.add_attachment(ComposerAttachment::Image {
                        name: folder_display_name(path),
                        mime_type: mime.to_string(),
                        bytes,
                        source_path: Some(path.to_path_buf()),
                    });
                }
                Ok(_) => self.emit_toast("Изображение больше 10 МБ"),
                Err(err) => self.emit_toast(&format!("Не удалось прочитать изображение: {err}")),
            }
        } else {
            let already_attached = self.attachments.borrow().iter().any(|att| {
                matches!(att, ComposerAttachment::File { path: p, .. } if p == path)
            });
            if already_attached {
                self.emit_toast("Файл уже добавлен в контекст");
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

    fn rebuild_attachments_strip(&self) {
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
                .icon_name("window-close-symbolic")
                .tooltip_text("Убрать вложение")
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

    fn wire_drop_target(&self) {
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

    fn try_paste_clipboard_image(&self) -> bool {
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
            self.emit_toast("Текущий ACP-агент не поддерживает вложения изображений");
            return true;
        }
        let this = self.clone();
        clipboard.read_texture_async(gio::Cancellable::NONE, move |res| {
            if let Ok(Some(tex)) = res {
                let png = tex.save_to_png_bytes();
                let bytes = png.to_vec();
                let count = this.attachments.borrow().len() + 1;
                this.add_attachment(ComposerAttachment::Image {
                    name: format!("Снимок {count}.png"),
                    mime_type: "image/png".to_string(),
                    bytes,
                    source_path: None,
                });
            }
        });
        true
    }

    fn emit_toast(&self, msg: &str) {
        if let Some(cb) = self.on_toast.borrow().as_ref() {
            cb(msg.to_string());
        }
    }

    pub fn widget(&self) -> &adw::Clamp {
        &self.root
    }

    pub fn focus_input(&self) {
        self.text_view.grab_focus();
    }

    pub fn set_max_width(&self, max_px: i32) {
        self.root.set_maximum_size(max_px);
    }

    pub fn set_send_key(&self, pref: SendKeyPref) {
        self.send_key.set(pref);
        if !self.is_streaming.get() && !self.is_busy_creating.get() {
            self.apply_action_button_icon();
        }
    }

    pub fn set_connected(&self, connected: bool) {
        self.is_connected.set(connected);
        self.refresh_button_state();
    }

    pub fn set_on_start_screen(&self, on_start: bool) {
        let pos = if on_start {
            gtk::PositionType::Bottom
        } else {
            gtk::PositionType::Top
        };
        self.ac_popover.set_position(pos);
        self.plus_popover.set_position(pos);
    }

    pub fn set_creating_session(&self, creating: bool) {
        self.is_busy_creating.set(creating);
        if creating {
            let spinner = adw::Spinner::new();
            self.action_btn.set_child(Some(&spinner));
            self.action_btn.set_tooltip_text(Some("Создание сессии…"));
            self.action_btn.set_sensitive(false);
        } else {
            self.apply_action_button_icon();
            self.refresh_button_state();
        }
    }

    pub fn set_streaming(&self, streaming: bool) {
        self.is_streaming.set(streaming);
        if !self.is_busy_creating.get() {
            self.apply_action_button_icon();
        }
        self.refresh_button_state();
    }

    pub fn is_streaming(&self) -> bool {
        self.is_streaming.get()
    }

    /// Updates the interactive Git footer strip (`Local / Worktree · ⎇ main ▾ · • N`)
    /// from a full [`GitRepoInfo`] (including brand-new unborn repositories with zero commits).
    pub fn set_git_info(&self, info: Option<&GitRepoInfo>) {
        self.suppress_dropdowns.set(true);
        while let Some(child) = self.worktree_box.first_child() {
            self.worktree_box.remove(&child);
        }
        while let Some(child) = self.branch_box.first_child() {
            self.branch_box.remove(&child);
        }
        while let Some(child) = self.git_status_box.first_child() {
            self.git_status_box.remove(&child);
        }

        let Some(repo) = info else {
            self.branch_box.set_visible(false);
            self.footer_strip.set_visible(false);
            self.suppress_dropdowns.set(false);
            return;
        };

        // 1. Local / Worktree selector popover
        let wt_label_text = if repo.is_secondary_worktree() {
            "Worktree"
        } else {
            "Local"
        };
        let wt_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .valign(gtk::Align::Center)
            .build();
        let wt_icon = gtk::Image::from_icon_name("computer-symbolic");
        wt_icon.add_css_class("dim-label");
        let wt_lbl = gtk::Label::builder()
            .label(wt_label_text)
            .css_classes(["dim-label", "caption"])
            .build();
        wt_inner.append(&wt_icon);
        wt_inner.append(&wt_lbl);

        let wt_pop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(240)
            .build();

        let wt_hdr = gtk::Label::builder()
            .label("Рабочие копии (Git Worktree)")
            .halign(gtk::Align::Start)
            .margin_start(4)
            .margin_bottom(2)
            .css_classes(["dim-label", "caption", "heading"])
            .build();
        wt_pop_box.append(&wt_hdr);

        let wt_pop = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Top)
            .child(&wt_pop_box)
            .build();

        for wt in &repo.worktrees {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .build();
            let title = format!(
                "{}  ({})",
                folder_display_name(&wt.path),
                wt.branch.as_deref().unwrap_or("HEAD")
            );
            let lbl = gtk::Label::builder()
                .label(&title)
                .halign(gtk::Align::Start)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption"])
                .build();
            row.append(&lbl);
            if wt.is_current {
                row.append(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            let btn = gtk::Button::builder()
                .child(&row)
                .css_classes(["flat"])
                .build();
            let target_path = wt.path.clone();
            let on_wt = Rc::clone(&self.on_select_worktree);
            let pop_c = wt_pop.clone();
            btn.connect_clicked(move |_| {
                pop_c.popdown();
                if let Some(cb) = on_wt.borrow().as_ref() {
                    cb(target_path.clone());
                }
            });
            wt_pop_box.append(&btn);
        }

        if !repo.is_unborn {
            wt_pop_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let create_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(4)
                .build();
            let entry = gtk::Entry::builder()
                .placeholder_text("Новая ветка worktree…")
                .hexpand(true)
                .build();
            let add_btn = gtk::Button::builder()
                .icon_name("list-add-symbolic")
                .tooltip_text("Создать новый Git worktree")
                .css_classes(["flat"])
                .build();
            let e_clone = entry.clone();
            let on_create_wt = Rc::clone(&self.on_create_worktree);
            let pop_c = wt_pop.clone();
            let submit_wt = Rc::new(move || {
                let name = e_clone.text().trim().to_string();
                if !name.is_empty() {
                    pop_c.popdown();
                    if let Some(cb) = on_create_wt.borrow().as_ref() {
                        cb(name);
                    }
                }
            });
            let s1 = Rc::clone(&submit_wt);
            add_btn.connect_clicked(move |_| s1());
            let s2 = Rc::clone(&submit_wt);
            entry.connect_activate(move |_| s2());
            create_row.append(&entry);
            create_row.append(&add_btn);
            wt_pop_box.append(&create_row);
        } else {
            let hint = gtk::Label::builder()
                .label("Репозиторий без коммитов — worktree доступен после первого коммита")
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .margin_start(4)
                .margin_top(2)
                .css_classes(["dim-label", "caption"])
                .build();
            wt_pop_box.append(&hint);
        }

        let wt_menu_btn = gtk::MenuButton::builder()
            .child(&wt_inner)
            .popover(&wt_pop)
            .focus_on_click(false)
            .tooltip_text("Среда выполнения и Git worktree")
            .css_classes(["flat", "composer-git-btn"])
            .build();
        self.worktree_box.append(&wt_menu_btn);

        // 2. Branch switcher + new branch popover
        let curr = &repo.current_branch;
        let icon = gtk::Label::builder()
            .label("⎇")
            .css_classes(["dim-label", "caption"])
            .build();
        self.branch_box.append(&icon);

        let mut list: Vec<String> = repo.branches.clone();
        if !curr.is_empty() && !list.iter().any(|b| b == curr) {
            list.insert(0, curr.clone());
        }

        let branch_label_txt = if repo.is_unborn {
            format!("{curr} (новый)")
        } else if repo.is_detached {
            format!("@{curr}")
        } else {
            curr.clone()
        };

        let branch_pop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(220)
            .build();
        let branch_pop = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Top)
            .child(&branch_pop_box)
            .build();

        for b in &list {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .build();
            let lbl = gtk::Label::builder()
                .label(b)
                .halign(gtk::Align::Start)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption"])
                .build();
            row.append(&lbl);
            if b == curr {
                row.append(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            let btn = gtk::Button::builder()
                .child(&row)
                .css_classes(["flat"])
                .build();
            let target = b.clone();
            let curr_owned = curr.clone();
            let on_branch = Rc::clone(&self.on_branch_changed);
            let pop_c = branch_pop.clone();
            btn.connect_clicked(move |_| {
                pop_c.popdown();
                if target != curr_owned {
                    if let Some(cb) = on_branch.borrow().as_ref() {
                        cb(target.clone());
                    }
                }
            });
            branch_pop_box.append(&btn);
        }

        branch_pop_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let new_br_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        let new_br_entry = gtk::Entry::builder()
            .placeholder_text("Новая ветка…")
            .hexpand(true)
            .build();
        let new_br_btn = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Создать и переключить ветку (git checkout -b)")
            .css_classes(["flat"])
            .build();
        let e_br = new_br_entry.clone();
        let on_create_br = Rc::clone(&self.on_create_branch);
        let pop_br = branch_pop.clone();
        let submit_br = Rc::new(move || {
            let name = e_br.text().trim().to_string();
            if !name.is_empty() {
                pop_br.popdown();
                if let Some(cb) = on_create_br.borrow().as_ref() {
                    cb(name);
                }
            }
        });
        let sb1 = Rc::clone(&submit_br);
        new_br_btn.connect_clicked(move |_| sb1());
        let sb2 = Rc::clone(&submit_br);
        new_br_entry.connect_activate(move |_| sb2());
        new_br_row.append(&new_br_entry);
        new_br_row.append(&new_br_btn);
        branch_pop_box.append(&new_br_row);

        let br_btn_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(3)
            .valign(gtk::Align::Center)
            .build();
        br_btn_inner.append(
            &gtk::Label::builder()
                .label(&branch_label_txt)
                .css_classes(["caption"])
                .build(),
        );
        let chev = gtk::Image::from_icon_name("pan-down-symbolic");
        chev.add_css_class("dim-label");
        br_btn_inner.append(&chev);

        let br_menu_btn = gtk::MenuButton::builder()
            .child(&br_btn_inner)
            .popover(&branch_pop)
            .focus_on_click(false)
            .tooltip_text("Переключить или создать ветку Git")
            .css_classes(["flat", "composer-git-btn"])
            .build();
        self.branch_box.append(&br_menu_btn);

        // 3. Ahead/behind + clickable changes pill opening right PreviewPane Git tab
        if repo.ahead > 0 || repo.behind > 0 {
            let mut sync_parts = Vec::new();
            if repo.ahead > 0 {
                sync_parts.push(format!("↑{}", repo.ahead));
            }
            if repo.behind > 0 {
                sync_parts.push(format!("↓{}", repo.behind));
            }
            let sync_lbl = gtk::Label::builder()
                .label(sync_parts.join(" "))
                .css_classes(["dim-label", "caption", "monospace"])
                .build();
            self.git_status_box.append(&sync_lbl);
        }

        let dirty = repo.dirty_count();
        let status_label = if dirty > 0 {
            format!("• {dirty} изм.")
        } else {
            "чисто".to_string()
        };
        let status_btn = gtk::Button::builder()
            .label(&status_label)
            .tooltip_text("Открыть вкладку изменений Git в боковой панели")
            .focus_on_click(false)
            .css_classes(if dirty > 0 {
                vec!["flat", "caption", "composer-git-dirty-btn"]
            } else {
                vec!["flat", "caption", "dim-label", "composer-git-btn"]
            })
            .build();
        let on_open_git = Rc::clone(&self.on_open_git_panel);
        status_btn.connect_clicked(move |_| {
            if let Some(cb) = on_open_git.borrow().as_ref() {
                cb();
            }
        });
        self.git_status_box.append(&status_btn);

        self.branch_box.set_visible(true);
        self.footer_strip.set_visible(true);
        self.suppress_dropdowns.set(false);
    }

    /// Rebuilds the clean flat `Model ▾` / `Thinking ▾` / `Mode ▾` dropdowns from ACP session state.
    pub fn set_session_controls(
        &self,
        modes: Option<&SessionModesState>,
        config_options: &[SessionConfigOption],
    ) {
        self.suppress_dropdowns.set(true);
        while let Some(child) = self.controls_box.first_child() {
            self.controls_box.remove(&child);
        }

        let mut has_mode_in_config = false;

        // Sort configOptions so Model comes first, then Thinking Level, then Mode, then others.
        let mut sorted: Vec<&SessionConfigOption> = config_options
            .iter()
            .filter(|o| !o.options.is_empty())
            .collect();
        sorted.sort_by_key(|o| match o.category.as_deref().unwrap_or(o.id.as_str()) {
            "model" => 0,
            "thought_level" => 1,
            "mode" => 2,
            _ => 3,
        });

        for opt in sorted {
            if opt.category.as_deref() == Some("mode") || opt.id == "mode" {
                has_mode_in_config = true;
            }
            let names: Vec<&str> = opt.options.iter().map(|o| o.name.as_str()).collect();
            let values: Vec<Value> = opt.options.iter().map(|o| o.value.clone()).collect();
            let model = gtk::StringList::new(&names);
            let dropdown = gtk::DropDown::builder()
                .model(&model)
                .focus_on_click(false)
                .tooltip_text(&opt.name)
                .css_classes(["composer-dropdown"])
                .build();

            if let Some(curr) = &opt.current_value {
                if let Some(idx) = values.iter().position(|v| v == curr) {
                    dropdown.set_selected(idx as u32);
                }
            }

            let config_id = opt.id.clone();
            let suppress = Rc::clone(&self.suppress_dropdowns);
            let on_cfg = Rc::clone(&self.on_config_changed);
            dropdown.connect_selected_notify(move |dd| {
                if suppress.get() {
                    return;
                }
                let idx = dd.selected() as usize;
                if let Some(val) = values.get(idx) {
                    if let Some(cb) = on_cfg.borrow().as_ref() {
                        cb(config_id.clone(), val.clone());
                    }
                }
            });

            self.controls_box.append(&dropdown);
        }

        // Fallback to `modes` when `configOptions` didn't already include a mode selector.
        if !has_mode_in_config {
            if let Some(modes_state) = modes {
                if !modes_state.available_modes.is_empty() {
                    let names: Vec<&str> = modes_state
                        .available_modes
                        .iter()
                        .map(|m| m.name.as_str())
                        .collect();
                    let ids: Vec<String> = modes_state
                        .available_modes
                        .iter()
                        .map(|m| m.id.clone())
                        .collect();
                    let model = gtk::StringList::new(&names);
                    let dropdown = gtk::DropDown::builder()
                        .model(&model)
                        .focus_on_click(false)
                        .tooltip_text("Режим работы агента")
                        .css_classes(["composer-dropdown"])
                        .build();

                    if let Some(idx) = ids.iter().position(|id| id == &modes_state.current_mode_id)
                    {
                        dropdown.set_selected(idx as u32);
                    }

                    let suppress = Rc::clone(&self.suppress_dropdowns);
                    let on_mode = Rc::clone(&self.on_mode_changed);
                    dropdown.connect_selected_notify(move |dd| {
                        if suppress.get() {
                            return;
                        }
                        let idx = dd.selected() as usize;
                        if let Some(id) = ids.get(idx) {
                            if let Some(cb) = on_mode.borrow().as_ref() {
                                cb(id.clone());
                            }
                        }
                    });

                    self.controls_box.append(&dropdown);
                }
            }
        }

        self.suppress_dropdowns.set(false);
    }

    pub fn connect_send<F: Fn(ComposerSubmission) + 'static>(&self, cb: F) {
        *self.on_send.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_toast<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_toast.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_cancel<F: Fn() + 'static>(&self, cb: F) {
        *self.on_cancel.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_config_changed<F: Fn(String, Value) + 'static>(&self, cb: F) {
        *self.on_config_changed.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_mode_changed<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_mode_changed.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_branch_changed<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_branch_changed.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_create_branch<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_create_branch.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_select_worktree<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        *self.on_select_worktree.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_create_worktree<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_create_worktree.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_open_git_panel<F: Fn() + 'static>(&self, cb: F) {
        *self.on_open_git_panel.borrow_mut() = Some(Box::new(cb));
    }

    fn apply_action_button_icon(&self) {
        if self.is_streaming.get() {
            self.action_btn
                .set_icon_name("media-playback-stop-symbolic");
            self.action_btn
                .set_tooltip_text(Some("Остановить генерацию (Esc)"));
            self.action_btn.remove_css_class("suggested-action");
            self.action_btn.remove_css_class("composer-send-idle");
            self.action_btn.add_css_class("destructive-action");
        } else if self.shell_mode.get() {
            self.action_btn.set_icon_name("utilities-terminal-symbolic");
            self.action_btn
                .set_tooltip_text(Some("Выполнить команду в терминале (Enter)"));
            self.action_btn.remove_css_class("destructive-action");
        } else {
            self.action_btn.set_icon_name("go-up-symbolic");
            let tip = match self.send_key.get() {
                SendKeyPref::Enter => "Отправить (Enter, перенос — Shift+Enter)",
                SendKeyPref::CtrlEnter => "Отправить (Ctrl+Enter)",
            };
            self.action_btn.set_tooltip_text(Some(tip));
            self.action_btn.remove_css_class("destructive-action");
        }
    }

    fn hide_autocomplete(&self) {
        self.ac_popover.popdown();
        self.ac_items.borrow_mut().clear();
        *self.ac_trigger.borrow_mut() = None;
    }

    fn refresh_autocomplete(&self) {
        if self.shell_mode.get() {
            self.hide_autocomplete();
            return;
        }
        let buf = self.text_view.buffer();
        let Some(trigger) = detect_autocomplete_trigger(&buf) else {
            self.hide_autocomplete();
            return;
        };

        let (items, header_title, trigger_start): (Vec<AutocompleteItem>, &str, i32) = match &trigger {
            AutocompleteTrigger::Mention {
                start_char, query, ..
            } => {
                let all = self.mention_candidates.borrow();
                let list = rank_matches(query, &all, |m| &m.label, 12)
                    .into_iter()
                    .cloned()
                    .map(AutocompleteItem::Mention)
                    .collect();
                (list, "Упомянуть контекст (@)", *start_char)
            }
            AutocompleteTrigger::Slash {
                start_char, query, ..
            } => {
                let all = self.slash_commands.borrow();
                let list = rank_matches(query, &all, |c| &c.name, 12)
                    .into_iter()
                    .cloned()
                    .map(AutocompleteItem::Slash)
                    .collect();
                (list, "Команды и навыки (/)", *start_char)
            }
        };

        if items.is_empty() {
            self.hide_autocomplete();
            return;
        }

        self.ac_header.set_label(header_title);

        while let Some(c) = self.ac_list.first_child() {
            self.ac_list.remove(&c);
        }

        for item in &items {
            let row_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(9)
                .valign(gtk::Align::Center)
                .margin_top(5)
                .margin_bottom(5)
                .margin_start(8)
                .margin_end(8)
                .build();

            let (icon_name, title, subtitle) = match item {
                AutocompleteItem::Mention(m) => {
                    (m.icon_name, m.label.clone(), m.subtitle.clone())
                }
                AutocompleteItem::Slash(c) => (
                    if c.is_local {
                        "emblem-system-symbolic"
                    } else {
                        "application-x-addon-symbolic"
                    },
                    format!("/{}", c.name),
                    c.description.clone(),
                ),
            };

            let ic = gtk::Image::from_icon_name(icon_name);
            ic.add_css_class("sidebar-nav-icon");

            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            col.append(
                &gtk::Label::builder()
                    .label(&title)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["caption", "heading"])
                    .build(),
            );
            if !subtitle.is_empty() {
                col.append(
                    &gtk::Label::builder()
                        .label(truncate_chars(&subtitle, 64))
                        .halign(gtk::Align::Start)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }

            row_box.append(&ic);
            row_box.append(&col);

            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(true)
                .build();
            self.ac_list.append(&row);
        }

        *self.ac_items.borrow_mut() = items;
        *self.ac_trigger.borrow_mut() = Some(trigger);
        if let Some(first) = self.ac_list.row_at_index(0) {
            self.ac_list.select_row(Some(&first));
        }
        self.ac_scroll.vadjustment().set_value(0.0);

        // Anchor flush with the trigger `@`/`/` (without spilling left past the composer edge)
        let pop_w = 400i32;
        let iter = buf.iter_at_offset(trigger_start);
        let loc = self.text_view.iter_location(&iter);
        let (wx, _) = self
            .text_view
            .buffer_to_window_coords(gtk::TextWindowType::Widget, loc.x(), loc.y());
        let anchor_x = self
            .text_view
            .compute_point(&self.shell, &gtk::graphene::Point::new(wx as f32, 0.0))
            .map(|p| p.x() as i32)
            .unwrap_or(0);
        let shell_h = self.shell.height().max(40);
        let shell_w = self.shell.width().max(pop_w);
        let target_x = (anchor_x - 14).clamp(0, (shell_w - pop_w).max(0));
        self.ac_popover
            .set_pointing_to(Some(&gdk::Rectangle::new(target_x, 0, pop_w, shell_h)));

        if !self.ac_popover.is_visible() {
            self.ac_popover.popup();
        }
    }

    fn move_autocomplete_selection(&self, delta: i32) {
        let len = self.ac_items.borrow().len() as i32;
        if len == 0 {
            return;
        }
        let cur = self
            .ac_list
            .selected_row()
            .map(|r| r.index())
            .unwrap_or(0);
        let next = (cur + delta).rem_euclid(len);
        if let Some(row) = self.ac_list.row_at_index(next) {
            self.ac_list.select_row(Some(&row));
            if let Some(bounds) = row.compute_bounds(&self.ac_list) {
                let adj = self.ac_scroll.vadjustment();
                let y = bounds.y() as f64;
                let h = bounds.height() as f64;
                let cur_v = adj.value();
                let page = adj.page_size();
                if y < cur_v {
                    adj.set_value(y);
                } else if y + h > cur_v + page {
                    adj.set_value(y + h - page);
                }
            }
        }
    }

    fn accept_autocomplete_row(&self, index: usize) {
        let item = self.ac_items.borrow().get(index).cloned();
        let trigger = self.ac_trigger.borrow().clone();
        self.hide_autocomplete();

        let (Some(item), Some(trigger)) = (item, trigger) else {
            return;
        };

        self.text_view.reset_im_context();
        let buf = self.text_view.buffer();
        let (start_off, end_off) = match trigger {
            AutocompleteTrigger::Mention {
                start_char,
                end_char,
                ..
            }
            | AutocompleteTrigger::Slash {
                start_char,
                end_char,
                ..
            } => (start_char, end_char),
        };
        let mut s_it = buf.iter_at_offset(start_off);
        let mut e_it = buf.iter_at_offset(end_off);
        buf.delete(&mut s_it, &mut e_it);

        match item {
            AutocompleteItem::Mention(m) => match m.kind {
                MentionKind::GitDiff => {
                    let cwd = self.cwd.borrow().clone();
                    self.add_attachment(ComposerAttachment::GitDiff {
                        cwd,
                        label: "Git diff".to_string(),
                    });
                }
                MentionKind::Skill => {
                    if let Some(path) = m.path {
                        self.add_attachment(ComposerAttachment::Skill {
                            name: m.label,
                            path,
                        });
                    }
                }
                MentionKind::File | MentionKind::Rule => {
                    if let Some(path) = m.path {
                        self.add_attachment(ComposerAttachment::File {
                            path,
                            display_label: m.label,
                        });
                    }
                }
            },
            AutocompleteItem::Slash(cmd) => {
                if cmd.is_local {
                    buf.set_text(&format!("/{}", cmd.name));
                    self.trigger_send();
                    return;
                } else {
                    let mut ins = buf.iter_at_offset(start_off);
                    buf.insert(&mut ins, &format!("/{} ", cmd.name));
                }
            }
        }
        self.focus_input();
    }

    fn wire_signals(&self) {
        let buffer = self.text_view.buffer();
        let this = self.clone();
        buffer.connect_changed(move |buf| {
            if this.suppress_text_signals.get() {
                return;
            }
            let text = buf.text(&buf.start_iter(), &buf.end_iter(), false);
            // Fallback for `!` via IME/paste: defer buffer clear until GTK exits its edit action
            // so we never invalidate TextView's in-flight iterator inside `changed`.
            if !this.shell_mode.get() && text.as_str() == "!" {
                let b = buf.clone();
                let t = this.clone();
                glib::idle_add_local_once(move || {
                    t.text_view.reset_im_context();
                    b.set_text("");
                    t.set_shell_mode(true);
                });
                return;
            }
            let empty = buf.char_count() == 0;
            this.placeholder.set_visible(empty);
            this.refresh_button_state();
            this.refresh_autocomplete();
        });

        let this = self.clone();
        self.ac_list.connect_row_activated(move |_lb, row| {
            let idx = row.index();
            if idx >= 0 {
                this.accept_autocomplete_row(idx as usize);
            }
        });

        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = self.clone();
        key_ctrl.connect_key_pressed(move |_ctrl, key, _keycode, mods| {
            // Ctrl+V clipboard screenshot/image paste
            if mods.contains(gdk::ModifierType::CONTROL_MASK)
                && matches!(key, gdk::Key::v | gdk::Key::V)
                && this.try_paste_clipboard_image()
            {
                return glib::Propagation::Stop;
            }

            // Typing `!` at an empty prompt switches directly into `!` Shell Mode cleanly
            if !this.shell_mode.get()
                && key == gdk::Key::exclam
                && this.text_view.buffer().char_count() == 0
            {
                this.set_shell_mode(true);
                return glib::Propagation::Stop;
            }

            // Autocomplete popover navigation when visible
            if this.ac_popover.is_visible() {
                match key {
                    gdk::Key::Down => {
                        this.move_autocomplete_selection(1);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Up => {
                        this.move_autocomplete_selection(-1);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Tab | gdk::Key::Return | gdk::Key::KP_Enter => {
                        let idx = this
                            .ac_list
                            .selected_row()
                            .map(|r| r.index().max(0) as usize)
                            .unwrap_or(0);
                        this.accept_autocomplete_row(idx);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Escape => {
                        this.hide_autocomplete();
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            // Exit `!` shell mode cleanly on Escape or Backspace on empty input
            if this.shell_mode.get() {
                if key == gdk::Key::Escape
                    || (key == gdk::Key::BackSpace && this.text_view.buffer().char_count() == 0)
                {
                    this.set_shell_mode(false);
                    return glib::Propagation::Stop;
                }
            }

            let is_enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            let should_send = match this.send_key.get() {
                SendKeyPref::Enter => is_enter && !mods.contains(gdk::ModifierType::SHIFT_MASK),
                SendKeyPref::CtrlEnter => {
                    is_enter && mods.contains(gdk::ModifierType::CONTROL_MASK)
                }
            };
            if should_send {
                if !this.is_streaming.get() && !this.is_busy_creating.get() {
                    this.trigger_send();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.text_view.add_controller(key_ctrl);

        let this = self.clone();
        self.action_btn.connect_clicked(move |_| {
            if this.is_streaming.get() {
                if let Some(cb) = this.on_cancel.borrow().as_ref() {
                    cb();
                }
            } else if !this.is_busy_creating.get() {
                this.trigger_send();
            }
        });
    }

    fn trigger_send(&self) {
        self.hide_autocomplete();
        let is_shell = self.shell_mode.get();
        if !is_shell
            && (!self.is_connected.get()
                || self.is_streaming.get()
                || self.is_busy_creating.get())
        {
            return;
        }
        let buf = self.text_view.buffer();
        let raw_text = buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .trim()
            .to_string();

        let (text, effective_shell) = if is_shell {
            (raw_text, true)
        } else if let Some(stripped) = raw_text.strip_prefix('!') {
            let cmd = stripped.trim().to_string();
            if cmd.is_empty() {
                return;
            }
            (cmd, true)
        } else {
            (raw_text, false)
        };

        let attachments = if effective_shell {
            Vec::new()
        } else {
            std::mem::take(&mut *self.attachments.borrow_mut())
        };

        if text.is_empty() && attachments.is_empty() {
            return;
        }

        self.text_view.reset_im_context();
        buf.set_text("");
        if effective_shell {
            self.set_shell_mode(false);
        } else {
            self.rebuild_attachments_strip();
        }
        self.refresh_button_state();

        if let Some(cb) = self.on_send.borrow().as_ref() {
            cb(ComposerSubmission {
                text,
                attachments,
                is_shell_command: effective_shell,
            });
        }
    }

    fn refresh_button_state(&self) {
        if self.is_busy_creating.get() {
            self.action_btn.remove_css_class("suggested-action");
            self.action_btn.remove_css_class("destructive-action");
            self.action_btn.add_css_class("composer-send-idle");
            self.action_btn.set_sensitive(false);
            return;
        }
        if self.is_streaming.get() {
            self.action_btn.set_sensitive(true);
            return;
        }
        let buf = self.text_view.buffer();
        let has_text = !buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .trim()
            .is_empty();
        let has_attachments = !self.attachments.borrow().is_empty();
        let ready = if self.shell_mode.get() {
            has_text
        } else {
            self.is_connected.get() && (has_text || has_attachments)
        };
        self.action_btn.set_sensitive(ready);
        if ready {
            self.action_btn.remove_css_class("composer-send-idle");
            self.action_btn.add_css_class("suggested-action");
        } else {
            self.action_btn.remove_css_class("suggested-action");
            self.action_btn.add_css_class("composer-send-idle");
        }
    }
}

fn detect_autocomplete_trigger(buf: &gtk::TextBuffer) -> Option<AutocompleteTrigger> {
    let cursor = buf.cursor_position();
    if cursor <= 0 {
        return None;
    }
    let start = buf.start_iter();
    let end = buf.iter_at_offset(cursor);
    let prefix = buf.text(&start, &end, false);

    // 1. Slash command at the very start of the input (before any whitespace)
    if let Some(rest) = prefix.strip_prefix('/') {
        if !rest.chars().any(char::is_whitespace) {
            return Some(AutocompleteTrigger::Slash {
                start_char: 0,
                end_char: cursor,
                query: rest.to_string(),
            });
        }
    }

    // 2. `@mention` token right before the cursor (preceded by start-of-text or whitespace)
    let chars: Vec<char> = prefix.chars().collect();
    let mut i = chars.len();
    while i > 0 {
        let ch = chars[i - 1];
        if ch.is_whitespace() {
            return None;
        }
        if ch == '@' {
            let preceded_ok = i == 1 || chars[i - 2].is_whitespace();
            if preceded_ok {
                let query: String = chars[i..].iter().collect();
                return Some(AutocompleteTrigger::Mention {
                    start_char: (i - 1) as i32,
                    end_char: cursor,
                    query,
                });
            }
            return None;
        }
        i -= 1;
    }
    None
}
