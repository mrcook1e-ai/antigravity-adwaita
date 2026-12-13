mod attachments;
mod autocomplete;
mod controls;
mod git_footer;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use serde_json::Value;

use crate::i18n;
use crate::state::{
    ComposerAttachment, ComposerDraft, ComposerSubmission, MentionCandidate, SendKeyPref,
    SlashCommandItem,
};

use self::attachments::build_attachments_strip;
use self::autocomplete::{AutocompleteItem, AutocompleteTrigger, build_autocomplete_popover};
use self::controls::build_action_row;
use self::git_footer::build_git_footer;

/// Typed events emitted by [`Composer`].
#[derive(Debug, Clone)]
pub enum ComposerEvent {
    Send(ComposerSubmission),
    Toast(String),
    Cancel,
    ConfigChanged(String, Value),
    ModeChanged(String),
    BranchChanged(String),
    CreateBranch(String),
    SelectWorktree(PathBuf),
    CreateWorktree(String),
    OpenGitPanel,
}

pub(in crate::ui::composer) type ComposerEventHandler =
    Rc<RefCell<Option<Rc<dyn Fn(ComposerEvent)>>>>;

pub(in crate::ui::composer) fn emit_composer_event(
    handler: &ComposerEventHandler,
    ev: ComposerEvent,
) {
    // Clone the Rc and drop the RefCell borrow before invoking so handlers remain re-entrant.
    let cb = handler.borrow().clone();
    if let Some(cb) = cb {
        cb(ev);
    }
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
    shell_badge: gtk::Button,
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
    pub(super) last_git_info: Rc<RefCell<Option<Option<crate::state::GitRepoInfo>>>>,
    pub(in crate::ui::composer) event_handler: ComposerEventHandler,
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

        let att_widgets = build_attachments_strip();
        main_area.append(&att_widgets.scroll);

        // Input row: optional `!` Shell Mode pill aligned with the first text line + TextView overlay
        let input_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Start)
            .build();

        let shell_badge_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();
        shell_badge_inner.append(&gtk::Image::from_icon_name("agy-terminal-symbolic"));
        shell_badge_inner.append(
            &gtk::Label::builder()
                .label("!")
                .css_classes(["caption", "monospace", "heading"])
                .build(),
        );
        let shell_badge = gtk::Button::builder()
            .child(&shell_badge_inner)
            .tooltip_text(i18n::t("shell.composer.shell_badge_tooltip"))
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_top(2)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["flat", "composer-shell-badge"])
            .build();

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
            .label(i18n::t("shell.composer.placeholder"))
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

        let action_widgets = build_action_row();
        main_area.append(&action_widgets.row);

        let ac_widgets = build_autocomplete_popover(&shell);
        let git_widgets = build_git_footer();

        shell.append(&main_area);
        shell.append(&git_widgets.footer_strip);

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
            attachments_scroll: att_widgets.scroll,
            attachments_box: att_widgets.list_box,
            shell_badge,
            text_view,
            placeholder,
            controls_box: action_widgets.controls_box,
            action_btn: action_widgets.action_btn,
            footer_strip: git_widgets.footer_strip,
            worktree_box: git_widgets.worktree_box,
            branch_box: git_widgets.branch_box,
            git_status_box: git_widgets.git_status_box,
            ac_popover: ac_widgets.popover,
            ac_scroll: ac_widgets.scroll,
            ac_list: ac_widgets.list,
            ac_header: ac_widgets.header,
            ac_items: Rc::new(RefCell::new(Vec::new())),
            ac_trigger: Rc::new(RefCell::new(None)),
            plus_popover: action_widgets.plus_popover.clone(),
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
            last_git_info: Rc::new(RefCell::new(None)),
            event_handler: Rc::new(RefCell::new(None)),
        };

        composer.populate_plus_menu(&action_widgets.plus_pop_box, &action_widgets.plus_popover);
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
            self.text_view.add_css_class("composer-input-shell");
            self.placeholder.add_css_class("composer-input-shell");
            self.placeholder
                .set_label(i18n::t("shell.composer.placeholder_shell"));
            self.hide_autocomplete();
        } else {
            self.shell.remove_css_class("composer-shell-bash");
            self.text_view.remove_css_class("composer-input-shell");
            self.placeholder.remove_css_class("composer-input-shell");
            self.placeholder
                .set_label(i18n::t("shell.composer.placeholder"));
        }
        self.apply_action_button_icon();
        self.refresh_button_state();
    }

    pub(super) fn emit_toast(&self, msg: &str) {
        self.emit(ComposerEvent::Toast(msg.to_string()));
    }

    pub fn widget(&self) -> &adw::Clamp {
        &self.root
    }

    pub fn focus_input(&self) {
        self.text_view.grab_focus();
    }

    /// Inserts `text` into the composer input if empty (or appends on a new paragraph if non-empty)
    /// and moves focus to the input.
    pub fn insert_prompt_text(&self, text: &str, only_if_empty: bool) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let buf = self.text_view.buffer();
        let existing = buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string();
        if only_if_empty && !existing.trim().is_empty() {
            self.focus_input();
            return;
        }
        let mut end = buf.end_iter();
        if existing.trim().is_empty() {
            buf.set_text(trimmed);
        } else {
            let sep = if existing.ends_with("\n\n") {
                ""
            } else if existing.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            buf.insert(&mut end, &format!("{sep}{trimmed}"));
        }
        let after = buf.end_iter();
        buf.place_cursor(&after);
        self.placeholder.set_visible(buf.char_count() == 0);
        self.refresh_button_state();
        self.focus_input();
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
            self.action_btn
                .set_tooltip_text(Some(i18n::t("shell.composer.creating_session_tooltip")));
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

    pub fn connect_event<F: Fn(ComposerEvent) + 'static>(&self, cb: F) {
        *self.event_handler.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) fn emit(&self, ev: ComposerEvent) {
        emit_composer_event(&self.event_handler, ev);
    }

    fn wire_signals(&self) {
        let buffer = self.text_view.buffer();
        let this = self.clone();
        buffer.connect_changed(move |buf| {
            if this.suppress_text_signals.get() {
                return;
            }
            let char_count = buf.char_count();
            // Fallback for `!` via IME/paste: defer buffer clear until GTK exits its edit action
            // so we never invalidate TextView's in-flight iterator inside `changed`.
            if !this.shell_mode.get() && char_count == 1 {
                let text = buf.text(&buf.start_iter(), &buf.end_iter(), false);
                if text.as_str() == "!" {
                    let b = buf.clone();
                    let t = this.clone();
                    glib::idle_add_local_once(move || {
                        t.text_view.reset_im_context();
                        b.set_text("");
                        t.set_shell_mode(true);
                    });
                    return;
                }
            }
            let empty = char_count == 0;
            if this.placeholder.is_visible() != empty {
                this.placeholder.set_visible(empty);
            }
            this.refresh_button_state();
            this.refresh_autocomplete();
        });

        self.wire_autocomplete_row_activated();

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

            if let Some(prop) = this.handle_autocomplete_key(key) {
                return prop;
            }

            // Exit `!` shell mode cleanly on Escape or Backspace on empty input
            if this.shell_mode.get()
                && (key == gdk::Key::Escape
                    || (key == gdk::Key::BackSpace && this.text_view.buffer().char_count() == 0))
            {
                this.set_shell_mode(false);
                return glib::Propagation::Stop;
            }

            let is_enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            let should_send = match this.send_key.get() {
                SendKeyPref::Enter => is_enter && !mods.contains(gdk::ModifierType::SHIFT_MASK),
                SendKeyPref::CtrlEnter => {
                    is_enter && mods.contains(gdk::ModifierType::CONTROL_MASK)
                }
            };
            if should_send {
                if this.shell_mode.get()
                    || (!this.is_streaming.get() && !this.is_busy_creating.get())
                {
                    this.trigger_send();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.text_view.add_controller(key_ctrl);

        {
            let this = self.clone();
            self.shell_badge.connect_clicked(move |_| {
                this.set_shell_mode(false);
                this.focus_input();
            });
        }

        let this = self.clone();
        self.action_btn.connect_clicked(move |_| {
            if this.is_streaming.get() {
                this.emit(ComposerEvent::Cancel);
            } else if !this.is_busy_creating.get() {
                this.trigger_send();
            }
        });
    }

    pub(super) fn trigger_send(&self) {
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

        self.emit(ComposerEvent::Send(ComposerSubmission {
            text,
            attachments,
            is_shell_command: effective_shell,
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{ComposerEvent, ComposerEventHandler, emit_composer_event};

    #[test]
    fn composer_emit_is_reentrant_when_replacing_handler_and_reemitting() {
        let handler: ComposerEventHandler = Rc::new(RefCell::new(None));
        let events: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

        let h_inner = Rc::clone(&handler);
        let events_inner = Rc::clone(&events);
        *handler.borrow_mut() = Some(Rc::new(move |ev| match ev {
            ComposerEvent::Toast(msg) => {
                events_inner.borrow_mut().push(format!("toast:{msg}"));
                let events_nested = Rc::clone(&events_inner);
                *h_inner.borrow_mut() = Some(Rc::new(move |nested| {
                    if let ComposerEvent::Cancel = nested {
                        events_nested.borrow_mut().push("cancel".to_string());
                    }
                }));
                emit_composer_event(&h_inner, ComposerEvent::Cancel);
            }
            ComposerEvent::Cancel => events_inner.borrow_mut().push("cancel-orig".to_string()),
            _ => {}
        }));

        emit_composer_event(&handler, ComposerEvent::Toast("hello".to_string()));

        assert_eq!(
            *events.borrow(),
            vec!["toast:hello".to_string(), "cancel".to_string()]
        );
    }
}
