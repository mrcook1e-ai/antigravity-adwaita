use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::InboxEntry;

use super::{SidebarEvent, SidebarEventHandler, emit_sidebar_event};

pub(super) struct InboxWidgets {
    pub(super) section: gtk::Box,
    pub(super) count_label: gtk::Label,
    pub(super) list: gtk::ListBox,
    pub(super) clear_btn: gtk::Button,
    pub(super) entries: Rc<RefCell<Vec<InboxEntry>>>,
}

pub(super) fn build_inbox() -> InboxWidgets {
    // "Входящие" (Inbox / Mission Control): background sessions needing attention
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_bottom(6)
        .visible(false)
        .css_classes(["sidebar-inbox"])
        .build();

    let hdr_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();

    let hdr_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    let icon = gtk::Image::from_icon_name("agy-inbox-symbolic");
    icon.add_css_class("sidebar-nav-icon");
    let lbl = gtk::Label::builder()
        .label(i18n::t("shell.inbox.title"))
        .halign(gtk::Align::Start)
        .build();
    let count_label = gtk::Label::builder()
        .label("0")
        .valign(gtk::Align::Center)
        .css_classes(["caption", "sidebar-inbox-badge"])
        .build();
    let spacer = gtk::Box::builder().hexpand(true).build();
    let chevron = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
    chevron.add_css_class("dim-label");
    hdr_inner.append(&icon);
    hdr_inner.append(&lbl);
    hdr_inner.append(&count_label);
    hdr_inner.append(&spacer);
    hdr_inner.append(&chevron);

    let hdr_btn = gtk::Button::builder()
        .child(&hdr_inner)
        .hexpand(true)
        .tooltip_text(i18n::t("shell.inbox.header_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat", "sidebar-nav-btn"])
        .build();

    let clear_btn = gtk::Button::builder()
        .icon_name("agy-clear-all-symbolic")
        .tooltip_text(i18n::t("shell.inbox.mark_all_read_tooltip"))
        .focus_on_click(false)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular", "sidebar-header-icon-btn"])
        .build();

    hdr_row.append(&hdr_btn);
    hdr_row.append(&clear_btn);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["navigation-sidebar", "sidebar-inbox-list"])
        .build();
    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(120)
        .reveal_child(true)
        .child(&list)
        .build();

    {
        let rev = revealer.clone();
        let chev = chevron.clone();
        hdr_btn.connect_clicked(move |_| {
            let next = !rev.reveals_child();
            rev.set_reveal_child(next);
            chev.set_icon_name(Some(if next {
                "agy-chevron-down-symbolic"
            } else {
                "agy-chevron-right-symbolic"
            }));
        });
    }

    section.append(&hdr_row);
    section.append(&revealer);

    InboxWidgets {
        section,
        count_label,
        list,
        clear_btn,
        entries: Rc::new(RefCell::new(Vec::new())),
    }
}

pub(super) fn wire_inbox(inbox: &InboxWidgets, event_handler: &SidebarEventHandler) {
    let entries_ref = Rc::clone(&inbox.entries);
    let eh_sel = Rc::clone(event_handler);
    inbox.list.connect_row_activated(move |_, row| {
        let idx = row.index();
        if idx < 0 {
            return;
        }
        let sid = entries_ref
            .borrow()
            .get(idx as usize)
            .map(|e| e.session_id.clone());
        if let Some(sid) = sid {
            emit_sidebar_event(&eh_sel, SidebarEvent::SelectSession(sid));
        }
    });

    let eh_clear = Rc::clone(event_handler);
    inbox.clear_btn.connect_clicked(move |_| {
        emit_sidebar_event(&eh_clear, SidebarEvent::DismissAllInbox);
    });
}

/// Rebuilds the "Входящие" attention list (hidden entirely when nothing needs attention).
pub(super) fn set_inbox(
    inbox: &InboxWidgets,
    entries: Vec<InboxEntry>,
    event_handler: &SidebarEventHandler,
) {
    if *inbox.entries.borrow() == entries {
        return;
    }
    while let Some(c) = inbox.list.first_child() {
        inbox.list.remove(&c);
    }

    let count = entries.len();
    inbox.section.set_visible(count > 0);
    inbox.count_label.set_label(&count.to_string());
    let has_approval = entries.iter().any(|e| !e.kind.is_dismissable());
    if has_approval {
        inbox.count_label.add_css_class("sidebar-inbox-badge-urgent");
    } else {
        inbox
            .count_label
            .remove_css_class("sidebar-inbox-badge-urgent");
    }
    inbox
        .clear_btn
        .set_visible(entries.iter().any(|e| e.kind.is_dismissable()));

    for entry in &entries {
        let row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .margin_top(3)
            .margin_bottom(3)
            .margin_start(2)
            .margin_end(2)
            .build();

        let ic = gtk::Image::from_icon_name(entry.kind.icon_name());
        ic.add_css_class(entry.kind.css_class());

        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        col.append(
            &gtk::Label::builder()
                .label(&entry.title)
                .halign(gtk::Align::Start)
                .width_chars(0)
                .single_line_mode(true)
                .lines(1)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "heading"])
                .build(),
        );
        let mut sub = format!("{} · {}", entry.kind.label(), entry.project_label);
        if let Some(t) = &entry.time_label {
            sub.push_str(" · ");
            sub.push_str(t);
        }
        col.append(
            &gtk::Label::builder()
                .label(&sub)
                .halign(gtk::Align::Start)
                .width_chars(0)
                .single_line_mode(true)
                .lines(1)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label", entry.kind.css_class()])
                .build(),
        );

        row_box.append(&ic);
        row_box.append(&col);

        if entry.kind.is_dismissable() {
            let dismiss_btn = gtk::Button::builder()
                .icon_name("agy-x-symbolic")
                .tooltip_text(i18n::t("shell.inbox.dismiss_tooltip"))
                .focus_on_click(false)
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular", "sidebar-inbox-dismiss"])
                .build();
            let sid = entry.session_id.clone();
            let eh = Rc::clone(event_handler);
            dismiss_btn.connect_clicked(move |_| {
                emit_sidebar_event(&eh, SidebarEvent::DismissInbox(sid.clone()));
            });
            row_box.append(&dismiss_btn);
        }

        let row = gtk::ListBoxRow::builder()
            .child(&row_box)
            .activatable(true)
            .tooltip_text(i18n::tf(
                "shell.inbox.open_chat_tooltip",
                &[("title", &entry.title)],
            ))
            .build();
        inbox.list.append(&row);
    }

    *inbox.entries.borrow_mut() = entries;
}
