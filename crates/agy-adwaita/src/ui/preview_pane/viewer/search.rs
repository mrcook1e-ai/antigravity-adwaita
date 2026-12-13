use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use sourceview5 as sv;
use sourceview5::prelude::*;

use crate::i18n;

/// Formats the search match indicator (`"1/5"`, `"0"`, `"…"`, or `""` when query is empty).
pub fn format_search_counter(query_empty: bool, occurrences: i32, active_pos: i32) -> String {
    if query_empty {
        return String::new();
    }
    if occurrences < 0 {
        return "…".to_string();
    }
    if occurrences == 0 {
        return "0".to_string();
    }
    if active_pos > 0 {
        format!("{active_pos}/{occurrences}")
    } else {
        format!("0/{occurrences}")
    }
}

/// Collapsible inline search bar backed by `sourceview5::SearchSettings` and `SearchContext`.
#[derive(Clone)]
pub(in crate::ui::preview_pane) struct SearchBarHandle {
    pub(super) revealer: gtk::Revealer,
    entry: gtk::SearchEntry,
    count_label: gtk::Label,
    prev_btn: gtk::Button,
    next_btn: gtk::Button,
    view: sv::View,
    buffer: sv::Buffer,
    settings: sv::SearchSettings,
    context: sv::SearchContext,
}

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct WeakSearchBarHandle {
    revealer: glib::WeakRef<gtk::Revealer>,
    entry: glib::WeakRef<gtk::SearchEntry>,
    count_label: glib::WeakRef<gtk::Label>,
    prev_btn: glib::WeakRef<gtk::Button>,
    next_btn: glib::WeakRef<gtk::Button>,
    view: glib::WeakRef<sv::View>,
    buffer: glib::WeakRef<sv::Buffer>,
    settings: glib::WeakRef<sv::SearchSettings>,
    context: glib::WeakRef<sv::SearchContext>,
}

impl WeakSearchBarHandle {
    pub(super) fn upgrade(&self) -> Option<SearchBarHandle> {
        Some(SearchBarHandle {
            revealer: self.revealer.upgrade()?,
            entry: self.entry.upgrade()?,
            count_label: self.count_label.upgrade()?,
            prev_btn: self.prev_btn.upgrade()?,
            next_btn: self.next_btn.upgrade()?,
            view: self.view.upgrade()?,
            buffer: self.buffer.upgrade()?,
            settings: self.settings.upgrade()?,
            context: self.context.upgrade()?,
        })
    }
}

impl SearchBarHandle {
    pub(in crate::ui::preview_pane) fn downgrade(&self) -> WeakSearchBarHandle {
        WeakSearchBarHandle {
            revealer: self.revealer.downgrade(),
            entry: self.entry.downgrade(),
            count_label: self.count_label.downgrade(),
            prev_btn: self.prev_btn.downgrade(),
            next_btn: self.next_btn.downgrade(),
            view: self.view.downgrade(),
            buffer: self.buffer.downgrade(),
            settings: self.settings.downgrade(),
            context: self.context.downgrade(),
        }
    }
    pub(super) fn new(view: sv::View, buffer: sv::Buffer) -> Self {
        let settings = sv::SearchSettings::new();
        settings.set_wrap_around(true);
        settings.set_case_sensitive(false);

        let context = sv::SearchContext::new(&buffer, Some(&settings));
        context.set_highlight(false);

        let bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-sub-bar", "preview-search-bar"])
            .build();

        let entry = gtk::SearchEntry::builder()
            .placeholder_text(i18n::t("preview.search.placeholder"))
            .hexpand(true)
            .css_classes(["preview-search-entry"])
            .build();

        let count_label = gtk::Label::builder()
            .label("")
            .width_chars(5)
            .xalign(1.0)
            .css_classes(["caption", "dim-label", "monospace", "preview-search-count"])
            .build();

        let prev_btn = gtk::Button::builder()
            .icon_name("agy-arrow-up-symbolic")
            .tooltip_text(i18n::t("preview.search.prev_tip"))
            .focus_on_click(false)
            .sensitive(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        let next_btn = gtk::Button::builder()
            .icon_name("agy-arrow-down-symbolic")
            .tooltip_text(i18n::t("preview.search.next_tip"))
            .focus_on_click(false)
            .sensitive(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        let case_btn = gtk::ToggleButton::builder()
            .label("Aa")
            .tooltip_text(i18n::t("preview.search.match_case_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "caption", "preview-search-case-btn"])
            .build();

        let close_btn = gtk::Button::builder()
            .icon_name("agy-x-symbolic")
            .tooltip_text(i18n::t("preview.search.close_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        bar.append(&entry);
        bar.append(&count_label);
        bar.append(&prev_btn);
        bar.append(&next_btn);
        bar.append(&case_btn);
        bar.append(&close_btn);

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(false)
            .child(&bar)
            .build();

        let handle = Self {
            revealer,
            entry: entry.clone(),
            count_label,
            prev_btn: prev_btn.clone(),
            next_btn: next_btn.clone(),
            view,
            buffer,
            settings: settings.clone(),
            context: context.clone(),
        };

        handle.wire_signals(&bar, &case_btn, &close_btn);
        handle
    }

    fn wire_signals(
        &self,
        bar: &gtk::Box,
        case_btn: &gtk::ToggleButton,
        close_btn: &gtk::Button,
    ) {
        {
            let hw = self.downgrade();
            self.entry.connect_search_changed(move |entry| {
                let Some(h) = hw.upgrade() else {
                    return;
                };
                let query = entry.text().to_string();
                if query.is_empty() {
                    h.settings.set_search_text(None);
                    h.context.set_highlight(false);
                } else {
                    h.settings.set_search_text(Some(&query));
                    h.context.set_highlight(true);
                    h.jump_from_selection_start();
                }
                h.sync_counter();
            });
        }

        {
            let hw = self.downgrade();
            self.context.connect_occurrences_count_notify(move |_| {
                if let Some(h) = hw.upgrade() {
                    h.sync_counter();
                }
            });
        }

        {
            let hw = self.downgrade();
            self.buffer.connect_mark_set(move |_buf, _iter, mark| {
                let Some(h) = hw.upgrade() else {
                    return;
                };
                if !h.revealer.reveals_child() {
                    return;
                }
                if matches!(mark.name().as_deref(), Some("insert" | "selection_bound")) {
                    h.sync_counter();
                }
            });
        }

        {
            let hw = self.downgrade();
            self.next_btn.connect_clicked(move |_| {
                if let Some(h) = hw.upgrade() {
                    h.jump_next();
                }
            });
        }

        {
            let hw = self.downgrade();
            self.prev_btn.connect_clicked(move |_| {
                if let Some(h) = hw.upgrade() {
                    h.jump_prev();
                }
            });
        }

        {
            let hw = self.downgrade();
            case_btn.connect_toggled(move |btn| {
                let Some(h) = hw.upgrade() else {
                    return;
                };
                h.settings.set_case_sensitive(btn.is_active());
                if !h.entry.text().is_empty() {
                    h.jump_from_selection_start();
                }
                h.sync_counter();
            });
        }

        {
            let hw = self.downgrade();
            close_btn.connect_clicked(move |_| {
                if let Some(h) = hw.upgrade() {
                    h.hide_and_focus_editor();
                }
            });
        }

        {
            let hw = self.downgrade();
            self.entry.connect_stop_search(move |_| {
                if let Some(h) = hw.upgrade() {
                    h.hide_and_focus_editor();
                }
            });
        }

        // Capture Enter / Shift+Enter inside the SearchEntry and Escape anywhere in the bar.
        {
            let hw = self.downgrade();
            let entry_ctrl = gtk::EventControllerKey::new();
            entry_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            entry_ctrl.connect_key_pressed(move |_, key, _, mods| {
                if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
                    if let Some(h) = hw.upgrade() {
                        if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                            h.jump_prev();
                        } else {
                            h.jump_next();
                        }
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            self.entry.add_controller(entry_ctrl);
        }

        {
            let hw = self.downgrade();
            let bar_ctrl = gtk::EventControllerKey::new();
            bar_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            bar_ctrl.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    if let Some(h) = hw.upgrade() {
                        h.hide_and_focus_editor();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            bar.add_controller(bar_ctrl);
        }
    }

    pub(in crate::ui::preview_pane) fn reveal_and_focus(&self) {
        self.revealer.set_reveal_child(true);
        let has_query = !self.entry.text().is_empty();
        self.context.set_highlight(has_query);
        self.sync_counter();

        let entry = self.entry.clone();
        glib::idle_add_local_once(move || {
            if entry.is_visible() && entry.is_sensitive() {
                entry.grab_focus();
                entry.select_region(0, -1);
            }
        });
    }

    pub(super) fn hide_quietly(&self) {
        self.revealer.set_reveal_child(false);
        self.context.set_highlight(false);
    }

    fn hide_and_focus_editor(&self) {
        self.hide_quietly();
        self.view.grab_focus();
    }

    fn jump_from_selection_start(&self) {
        let start = self
            .buffer
            .selection_bounds()
            .map(|(s, _)| s)
            .unwrap_or_else(|| self.buffer.iter_at_mark(&self.buffer.get_insert()));
        if let Some((ms, me, _wrapped)) = self.context.forward(&start) {
            self.select_and_scroll(&ms, &me);
        }
    }

    fn jump_next(&self) {
        if self.entry.text().is_empty() {
            return;
        }
        self.context.set_highlight(true);
        let start = self
            .buffer
            .selection_bounds()
            .map(|(_, e)| e)
            .unwrap_or_else(|| self.buffer.iter_at_mark(&self.buffer.get_insert()));
        if let Some((ms, me, _wrapped)) = self.context.forward(&start) {
            self.select_and_scroll(&ms, &me);
        }
        self.sync_counter();
    }

    fn jump_prev(&self) {
        if self.entry.text().is_empty() {
            return;
        }
        self.context.set_highlight(true);
        let start = self
            .buffer
            .selection_bounds()
            .map(|(s, _)| s)
            .unwrap_or_else(|| self.buffer.iter_at_mark(&self.buffer.get_insert()));
        if let Some((ms, me, _wrapped)) = self.context.backward(&start) {
            self.select_and_scroll(&ms, &me);
        }
        self.sync_counter();
    }

    fn select_and_scroll(&self, match_start: &gtk::TextIter, match_end: &gtk::TextIter) {
        self.buffer.select_range(match_start, match_end);
        self.view
            .scroll_to_mark(&self.buffer.get_insert(), 0.15, true, 0.0, 0.3);
    }

    fn sync_counter(&self) {
        let query_empty = self.entry.text().is_empty();
        let count = self.context.occurrences_count();
        let pos = if let Some((s, e)) = self.buffer.selection_bounds() {
            self.context.occurrence_position(&s, &e)
        } else {
            0
        };
        self.count_label
            .set_label(&format_search_counter(query_empty, count, pos));

        let no_matches = !query_empty && count == 0;
        if no_matches {
            self.count_label.add_css_class("preview-search-empty");
            self.count_label.add_css_class("error");
        } else {
            self.count_label.remove_css_class("preview-search-empty");
            self.count_label.remove_css_class("error");
        }

        let can_step = !query_empty && count > 0;
        self.prev_btn.set_sensitive(can_step);
        self.next_btn.set_sensitive(can_step);
    }
}

#[cfg(test)]
mod tests {
    use super::format_search_counter;

    #[test]
    fn formats_search_match_counters() {
        assert_eq!(format_search_counter(true, 0, 0), "");
        assert_eq!(format_search_counter(true, 5, 2), "");
        assert_eq!(format_search_counter(false, -1, 0), "…");
        assert_eq!(format_search_counter(false, 0, 0), "0");
        assert_eq!(format_search_counter(false, 5, 1), "1/5");
        assert_eq!(format_search_counter(false, 5, 3), "3/5");
        assert_eq!(format_search_counter(false, 5, 0), "0/5");
        assert_eq!(format_search_counter(false, 5, -1), "0/5");
    }
}
