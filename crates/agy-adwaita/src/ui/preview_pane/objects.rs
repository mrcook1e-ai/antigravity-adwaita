use gtk4 as gtk;
use gtk::prelude::*;

use crate::state::{PreviewItem, RightModuleId};

use super::{PreviewPane, build_empty_placeholder};

pub(super) struct ObjectsPanelWidgets {
    pub root: gtk::Box,
    pub list: gtk::ListBox,
    pub scroll: gtk::ScrolledWindow,
    pub empty: gtk::Box,
}

pub(super) fn build_objects_panel() -> ObjectsPanelWidgets {
    let objects_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .build();

    let objects_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "preview-objects-list"])
        .build();

    let objects_empty = build_empty_placeholder(
        "agy-objects-symbolic",
        "Объектов пока нет",
        "Изменённые файлы, diff, код и выводы команд этого чата появятся здесь автоматически.",
    );

    let objects_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .visible(false)
        .child(&objects_list)
        .build();

    objects_box.append(&objects_empty);
    objects_box.append(&objects_scroll);

    ObjectsPanelWidgets {
        root: objects_box,
        list: objects_list,
        scroll: objects_scroll,
        empty: objects_empty,
    }
}

pub(super) fn wire_objects_panel(widgets: &ObjectsPanelWidgets, pane: &PreviewPane) {
    let pane_for_sel = pane.clone();
    widgets.list.connect_row_activated(move |_lb, row| {
        let idx = row.index();
        if idx >= 0 {
            let maybe_item = pane_for_sel.items.borrow().get(idx as usize).cloned();
            if let Some(item) = maybe_item {
                pane_for_sel.open_or_focus_tab(item);
                pane_for_sel.activate_module(RightModuleId::Preview);
            }
        }
    });
}

impl PreviewPane {
    /// Syncs the Objects list for the active chat session and updates any already-open clean tabs.
    pub fn set_session_items(&self, session_items: &[PreviewItem]) {
        let list_changed = {
            let mut items = self.items.borrow_mut();
            let same_meta = items.len() == session_items.len()
                && items.iter().zip(session_items.iter()).all(|(a, b)| {
                    a.id == b.id
                        && a.title == b.title
                        && a.subtitle == b.subtitle
                        && a.badge == b.badge
                        && a.icon_name == b.icon_name
                });
            *items = session_items.to_vec();
            !same_meta
        };
        if list_changed {
            self.rebuild_objects_list();
        }

        if !self.tab_pages.borrow().is_empty() {
            for item in session_items {
                if self.tab_pages.borrow().contains_key(&item.id) {
                    self.sync_open_tab_item(item);
                }
            }
        }
    }

    pub(super) fn rebuild_objects_list(&self) {
        while let Some(child) = self.objects_list.first_child() {
            self.objects_list.remove(&child);
        }

        let items = self.items.borrow();
        let count = items.len();
        self.set_module_badge(RightModuleId::Objects, (count > 0).then_some(count));
        self.objects_empty.set_visible(count == 0);
        self.objects_scroll.set_visible(count > 0);

        for item in items.iter() {
            let row_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(6)
                .margin_end(6)
                .build();

            let icon = gtk::Image::from_icon_name(item.icon_name);
            icon.add_css_class("sidebar-nav-icon");

            let text_col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            let title_lbl = gtk::Label::builder()
                .label(&item.title)
                .halign(gtk::Align::Start)
                .width_chars(0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading", "caption"])
                .build();
            text_col.append(&title_lbl);

            if let Some(sub) = &item.subtitle {
                let sub_lbl = gtk::Label::builder()
                    .label(sub)
                    .halign(gtk::Align::Start)
                    .width_chars(0)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["dim-label", "caption"])
                    .build();
                text_col.append(&sub_lbl);
            }

            row_box.append(&icon);
            row_box.append(&text_col);

            if let Some(badge) = &item.badge {
                let badge_lbl = gtk::Label::builder()
                    .label(badge)
                    .valign(gtk::Align::Center)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(14)
                    .css_classes(["dim-label", "caption", "monospace"])
                    .build();
                row_box.append(&badge_lbl);
            }

            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(true)
                .build();
            self.objects_list.append(&row);
        }
    }
}
