use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::fuzzy::rank_matches;
use crate::i18n;
use crate::state::{ComposerAttachment, MentionCandidate, MentionKind, SlashCommandItem, truncate_chars};

use super::Composer;

#[derive(Debug, Clone)]
pub(super) enum AutocompleteTrigger {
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
pub(super) enum AutocompleteItem {
    Mention(MentionCandidate),
    Slash(SlashCommandItem),
}

pub(super) struct AutocompleteWidgets {
    pub popover: gtk::Popover,
    pub scroll: gtk::ScrolledWindow,
    pub list: gtk::ListBox,
    pub header: gtk::Label,
}

/// Builds the floating autocomplete popover attached to the composer shell.
pub(super) fn build_autocomplete_popover(parent: &gtk::Box) -> AutocompleteWidgets {
    let ac_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    let header = gtk::Label::builder()
        .label(i18n::t("shell.composer.ac.mention_header"))
        .halign(gtk::Align::Start)
        .css_classes(["caption", "dim-label", "composer-ac-header"])
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["composer-ac-list"])
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .propagate_natural_height(true)
        .max_content_height(264)
        .width_request(400)
        .child(&list)
        .build();
    ac_box.append(&header);
    ac_box.append(&scroll);
    let popover = gtk::Popover::builder()
        .has_arrow(false)
        .autohide(false)
        .can_focus(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&ac_box)
        .build();
    popover.set_parent(parent);
    {
        let pop_weak = popover.downgrade();
        parent.connect_destroy(move |_| {
            if let Some(pop) = pop_weak.upgrade()
                && pop.parent().is_some()
            {
                pop.unparent();
            }
        });
    }
    AutocompleteWidgets {
        popover,
        scroll,
        list,
        header,
    }
}

impl Composer {
    pub(super) fn insert_trigger_prefix(&self, ch: &str) {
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

    pub(super) fn hide_autocomplete(&self) {
        if self.ac_popover.is_visible() {
            self.ac_popover.popdown();
        }
        if !self.ac_items.borrow().is_empty() {
            self.ac_items.borrow_mut().clear();
        }
        if self.ac_trigger.borrow().is_some() {
            *self.ac_trigger.borrow_mut() = None;
        }
    }

    pub(super) fn refresh_autocomplete(&self) {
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
                (list, i18n::t("shell.composer.ac.mention_header"), *start_char)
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
                (list, i18n::t("shell.composer.ac.slash_header"), *start_char)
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
            self.ac_list.append(&build_autocomplete_row(item));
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

    pub(super) fn move_autocomplete_selection(&self, delta: i32) {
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

    pub(super) fn accept_autocomplete_row(&self, index: usize) {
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
                        label: i18n::t("shell.composer.git_diff_label").to_string(),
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

    /// Handles navigation/accept/dismiss keys when the autocomplete popover is open.
    pub(super) fn handle_autocomplete_key(&self, key: gdk::Key) -> Option<glib::Propagation> {
        if !self.ac_popover.is_visible() {
            return None;
        }
        match key {
            gdk::Key::Down => {
                self.move_autocomplete_selection(1);
                Some(glib::Propagation::Stop)
            }
            gdk::Key::Up => {
                self.move_autocomplete_selection(-1);
                Some(glib::Propagation::Stop)
            }
            gdk::Key::Tab | gdk::Key::Return | gdk::Key::KP_Enter => {
                let idx = self
                    .ac_list
                    .selected_row()
                    .map(|r| r.index().max(0) as usize)
                    .unwrap_or(0);
                self.accept_autocomplete_row(idx);
                Some(glib::Propagation::Stop)
            }
            gdk::Key::Escape => {
                self.hide_autocomplete();
                Some(glib::Propagation::Stop)
            }
            _ => None,
        }
    }

    pub(super) fn wire_autocomplete_row_activated(&self) {
        let this = self.clone();
        self.ac_list.connect_row_activated(move |_lb, row| {
            let idx = row.index();
            if idx >= 0 {
                this.accept_autocomplete_row(idx as usize);
            }
        });
    }
}

fn build_autocomplete_row(item: &AutocompleteItem) -> gtk::ListBoxRow {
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
        AutocompleteItem::Mention(m) => (m.icon_name, m.label.clone(), m.subtitle.clone()),
        AutocompleteItem::Slash(c) => (
            if c.is_local {
                "agy-settings-symbolic"
            } else {
                "agy-puzzle-symbolic"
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

    gtk::ListBoxRow::builder()
        .child(&row_box)
        .activatable(true)
        .build()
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
