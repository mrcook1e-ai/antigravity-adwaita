use std::rc::Rc;

use agy_acp::{SessionConfigOption, SessionModesState};
use gtk4 as gtk;
use gtk::prelude::*;
use serde_json::Value;

use crate::i18n;
use crate::state::{ComposerAttachment, SendKeyPref};

use super::{Composer, ComposerEvent, emit_composer_event};

pub(super) struct ActionRowWidgets {
    pub row: gtk::Box,
    pub plus_popover: gtk::Popover,
    pub plus_pop_box: gtk::Box,
    pub controls_box: gtk::Box,
    pub action_btn: gtk::Button,
}

/// Builds the bottom action strip inside the composer (`+` menu, dynamic selectors, Send/Stop).
pub(super) fn build_action_row() -> ActionRowWidgets {
    let row = gtk::Box::builder()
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
        .icon_name("agy-plus-symbolic")
        .popover(&plus_popover)
        .tooltip_text(i18n::t("shell.composer.plus_tooltip"))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .css_classes(["flat", "circular", "composer-plus-btn"])
        .build();

    let controls_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .build();

    let controls_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .child(&controls_box)
        .build();

    let action_btn = gtk::Button::builder()
        .icon_name("agy-arrow-up-symbolic")
        .tooltip_text(i18n::t("shell.composer.send_default_tooltip"))
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .width_request(32)
        .height_request(32)
        .focus_on_click(false)
        .css_classes(["circular", "composer-send-btn", "composer-send-idle"])
        .sensitive(false)
        .build();

    row.append(&plus_btn);
    row.append(&controls_scroll);
    row.append(&action_btn);

    ActionRowWidgets {
        row,
        plus_popover,
        plus_pop_box,
        controls_box,
        action_btn,
    }
}

impl Composer {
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
            let eh = Rc::clone(&self.event_handler);
            dropdown.connect_selected_notify(move |dd| {
                if suppress.get() {
                    return;
                }
                let idx = dd.selected() as usize;
                if let Some(val) = values.get(idx) {
                    emit_composer_event(
                        &eh,
                        ComposerEvent::ConfigChanged(config_id.clone(), val.clone()),
                    );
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
                        .tooltip_text(i18n::t("shell.composer.agent_mode_tooltip"))
                        .css_classes(["composer-dropdown"])
                        .build();

                    if let Some(idx) = ids.iter().position(|id| id == &modes_state.current_mode_id)
                    {
                        dropdown.set_selected(idx as u32);
                    }

                    let suppress = Rc::clone(&self.suppress_dropdowns);
                    let eh = Rc::clone(&self.event_handler);
                    dropdown.connect_selected_notify(move |dd| {
                        if suppress.get() {
                            return;
                        }
                        let idx = dd.selected() as usize;
                        if let Some(id) = ids.get(idx) {
                            emit_composer_event(&eh, ComposerEvent::ModeChanged(id.clone()));
                        }
                    });

                    self.controls_box.append(&dropdown);
                }
            }
        }

        self.suppress_dropdowns.set(false);
    }

    pub(super) fn populate_plus_menu(&self, menu_box: &gtk::Box, popover: &gtk::Popover) {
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
            "agy-paperclip-symbolic",
            i18n::t("shell.composer.ac.mention_header"),
            i18n::t("shell.composer.action.mention_sub"),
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
            "agy-puzzle-symbolic",
            i18n::t("shell.composer.ac.slash_header"),
            i18n::t("shell.composer.action.slash_sub"),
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
            "agy-terminal-symbolic",
            i18n::t("shell.composer.action.run_shell_title"),
            i18n::t("shell.composer.action.run_shell_sub"),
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
            "agy-file-plus-symbolic",
            i18n::t("shell.composer.action.attach_file_title"),
            i18n::t("shell.composer.action.attach_file_sub"),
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
            "agy-photo-plus-symbolic",
            i18n::t("shell.composer.action.attach_image_title"),
            i18n::t("shell.composer.action.attach_image_sub"),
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
            "agy-edit-symbolic",
            i18n::t("shell.composer.action.attach_diff_title"),
            i18n::t("shell.composer.action.attach_diff_sub"),
        );
        {
            let this = self.clone();
            let pop = popover.clone();
            b_diff.connect_clicked(move |_| {
                pop.popdown();
                let cwd = this.cwd.borrow().clone();
                this.add_attachment(ComposerAttachment::GitDiff {
                    cwd,
                    label: i18n::t("shell.composer.git_diff_label").to_string(),
                });
                this.focus_input();
            });
        }
    }

    pub(super) fn apply_action_button_icon(&self) {
        if self.is_streaming.get() {
            self.action_btn
                .set_icon_name("agy-player-stop-symbolic");
            self.action_btn
                .set_tooltip_text(Some(i18n::t("shell.composer.stop_tooltip")));
            self.action_btn.remove_css_class("suggested-action");
            self.action_btn.remove_css_class("composer-send-idle");
            self.action_btn.add_css_class("destructive-action");
        } else if self.shell_mode.get() {
            self.action_btn.set_icon_name("agy-terminal-symbolic");
            self.action_btn
                .set_tooltip_text(Some(i18n::t("shell.composer.shell_run_tooltip")));
            self.action_btn.remove_css_class("destructive-action");
        } else {
            self.action_btn.set_icon_name("agy-arrow-up-symbolic");
            let tip = match self.send_key.get() {
                SendKeyPref::Enter => i18n::t("shell.composer.send_enter_tooltip"),
                SendKeyPref::CtrlEnter => i18n::t("shell.composer.send_ctrl_enter_tooltip"),
            };
            self.action_btn.set_tooltip_text(Some(tip));
            self.action_btn.remove_css_class("destructive-action");
        }
    }

    pub(super) fn refresh_button_state(&self) {
        if self.is_busy_creating.get() {
            if self.action_btn.has_css_class("suggested-action") {
                self.action_btn.remove_css_class("suggested-action");
            }
            if self.action_btn.has_css_class("destructive-action") {
                self.action_btn.remove_css_class("destructive-action");
            }
            if !self.action_btn.has_css_class("composer-send-idle") {
                self.action_btn.add_css_class("composer-send-idle");
            }
            if self.action_btn.is_sensitive() {
                self.action_btn.set_sensitive(false);
            }
            return;
        }
        if self.is_streaming.get() {
            if !self.action_btn.is_sensitive() {
                self.action_btn.set_sensitive(true);
            }
            return;
        }
        let buf = self.text_view.buffer();
        let has_text = buffer_has_non_whitespace(&buf);
        let has_attachments = !self.attachments.borrow().is_empty();
        let ready = if self.shell_mode.get() {
            has_text
        } else {
            self.is_connected.get() && (has_text || has_attachments)
        };
        if self.action_btn.is_sensitive() != ready {
            self.action_btn.set_sensitive(ready);
        }
        if ready {
            if self.action_btn.has_css_class("composer-send-idle") {
                self.action_btn.remove_css_class("composer-send-idle");
            }
            if !self.action_btn.has_css_class("suggested-action") {
                self.action_btn.add_css_class("suggested-action");
            }
        } else {
            if self.action_btn.has_css_class("suggested-action") {
                self.action_btn.remove_css_class("suggested-action");
            }
            if !self.action_btn.has_css_class("composer-send-idle") {
                self.action_btn.add_css_class("composer-send-idle");
            }
        }
    }
}

fn buffer_has_non_whitespace(buf: &gtk::TextBuffer) -> bool {
    if buf.char_count() == 0 {
        return false;
    }
    let mut iter = buf.start_iter();
    while !iter.is_end() {
        if !iter.char().is_whitespace() {
            return true;
        }
        if !iter.forward_char() {
            break;
        }
    }
    false
}
