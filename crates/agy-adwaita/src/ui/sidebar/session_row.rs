use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{SessionStatus, SessionSummaryItem, compact_path};

use super::{
    SidebarEvent, SidebarEventHandler, dismiss_popover_slot, emit_sidebar_event,
    wire_popover_lifecycle,
};

pub(super) struct SessionRowWidgets {
    pub(super) row: gtk::ListBoxRow,
    pub(super) parent_list: gtk::ListBox,
    pub(super) parent_project: Option<PathBuf>,
    pub(super) title_label: gtk::Label,
    pub(super) last_title: Rc<RefCell<String>>,
    pub(super) title_lower: Rc<RefCell<String>>,
    pub(super) pin_icon: gtk::Image,
    pub(super) pinned: Rc<Cell<bool>>,
    pub(super) spinner: adw::Spinner,
    pub(super) dot_label: gtk::Label,
    pub(super) time_label: gtk::Label,
    pub(super) last_time_label: Rc<RefCell<Option<String>>>,
    pub(super) trailing_stack: gtk::Stack,
    pub(super) close_btn: gtk::Button,
    pub(super) is_loaded: Rc<Cell<bool>>,
    pub(super) hovered: Rc<Cell<bool>>,
    pub(super) status: Rc<Cell<SessionStatus>>,
    pub(super) unread_done: Rc<Cell<bool>>,
    pub(super) has_time: Rc<Cell<bool>>,
    pub(super) trailing_synced: Rc<Cell<bool>>,
}

pub(super) fn build_session_row(
    item: &SessionSummaryItem,
    target_list: gtk::ListBox,
    parent_project: Option<PathBuf>,
    prepend: bool,
    event_handler: &SidebarEventHandler,
    active_popover: &Rc<RefCell<Option<gtk::Popover>>>,
) -> SessionRowWidgets {
    let row_class = if parent_project.is_some() {
        "sidebar-session-row"
    } else {
        "sidebar-other-row"
    };

    let hbox = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes([row_class])
        .build();

    let pin_icon = gtk::Image::builder()
        .icon_name("agy-pin-symbolic")
        .pixel_size(12)
        .visible(item.pinned)
        .css_classes(["dim-label"])
        .build();

    let clean_title = single_line_title(&item.title);
    let title_label = gtk::Label::builder()
        .label(&clean_title)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .width_chars(0)
        .single_line_mode(true)
        .lines(1)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let title_lower = Rc::new(RefCell::new(clean_title.to_ascii_lowercase()));
    let pinned_cell = Rc::new(Cell::new(item.pinned));

    // Fixed-geometry homogeneous trailing Stack so hovering NEVER changes row width or height!
    let info_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Center)
        .build();

    let spinner = adw::Spinner::new();
    spinner.set_visible(false);

    let dot_label = gtk::Label::builder()
        .label("●")
        .visible(false)
        .build();

    let rel_time = item.relative_time_label();
    let has_time = Rc::new(Cell::new(rel_time.is_some()));
    let time_label = gtk::Label::builder()
        .label(rel_time.as_deref().unwrap_or(""))
        .valign(gtk::Align::Center)
        .css_classes(["dim-label", "caption", "sidebar-time-label"])
        .visible(rel_time.is_some())
        .build();

    info_box.append(&spinner);
    info_box.append(&dot_label);
    info_box.append(&time_label);

    let close_tooltip = if item.is_loaded {
        i18n::t("shell.sidebar.close_chat")
    } else {
        i18n::t("shell.sidebar.hide_from_list")
    };
    let close_btn = gtk::Button::builder()
        .icon_name("agy-x-symbolic")
        .tooltip_text(close_tooltip)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .css_classes(["flat", "circular", "sidebar-row-action-btn"])
        .build();
    let sid_for_close = item.session_id.clone();
    let eh_close = Rc::clone(event_handler);
    close_btn.connect_clicked(move |_| {
        emit_sidebar_event(&eh_close, SidebarEvent::CloseSession(sid_for_close.clone()));
    });

    let trailing_stack = gtk::Stack::builder()
        .hhomogeneous(true)
        .vhomogeneous(true)
        .transition_type(gtk::StackTransitionType::None)
        .valign(gtk::Align::Center)
        .build();
    trailing_stack.add_named(&info_box, Some("info"));
    trailing_stack.add_named(&close_btn, Some("close"));
    trailing_stack.set_visible_child_name("info");

    hbox.append(&pin_icon);
    hbox.append(&title_label);
    hbox.append(&trailing_stack);

    let row = gtk::ListBoxRow::builder()
        .child(&hbox)
        .tooltip_text(compact_path(&item.cwd))
        .build();

    let is_loaded_cell = Rc::new(Cell::new(item.is_loaded));

    // Lazy right-click context popover (created on-demand and unparented on close/destroy
    // so GtkListBoxRow never leaks child GtkPopovers during sidebar rebucket/removal).
    let rclick = gtk::GestureClick::builder().button(3).build();
    {
        let row_weak = row.downgrade();
        let sid_owned = item.session_id.clone();
        let eh = Rc::clone(event_handler);
        let pop_slot = Rc::clone(active_popover);
        let pinned_ref = Rc::clone(&pinned_cell);
        let loaded_ref = Rc::clone(&is_loaded_cell);
        rclick.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let Some(anchor) = row_weak.upgrade() else {
                return;
            };
            present_session_context_popover(
                &anchor,
                x,
                y,
                &sid_owned,
                pinned_ref.get(),
                loaded_ref.get(),
                &eh,
                &pop_slot,
            );
        });
    }
    row.add_controller(rclick);

    let hovered = Rc::new(Cell::new(false));
    let status_cell = Rc::new(Cell::new(item.status));
    let unread_cell = Rc::new(Cell::new(item.unread_done));

    // Zero-shift hover swap between "info" (time/status) and "close" (×) inside homogeneous Stack
    let motion = gtk::EventControllerMotion::new();
    let hov_ref = Rc::clone(&hovered);
    let st_ref = Rc::clone(&status_cell);
    let unr_ref = Rc::clone(&unread_cell);
    let has_time_ref = Rc::clone(&has_time);
    let spin_ref = spinner.clone();
    let dot_ref = dot_label.clone();
    let time_ref = time_label.clone();
    let stack_ref = trailing_stack.clone();
    motion.connect_contains_pointer_notify(move |ctrl| {
        hov_ref.set(ctrl.contains_pointer());
        sync_row_trailing(
            &spin_ref,
            &dot_ref,
            &time_ref,
            &stack_ref,
            st_ref.get(),
            unr_ref.get(),
            has_time_ref.get(),
            hov_ref.get(),
        );
    });
    row.add_controller(motion);

    if prepend {
        target_list.prepend(&row);
    } else {
        target_list.append(&row);
    }

    let widgets = SessionRowWidgets {
        row,
        parent_list: target_list,
        parent_project,
        title_label,
        last_title: Rc::new(RefCell::new(clean_title)),
        title_lower,
        pin_icon,
        pinned: pinned_cell,
        spinner,
        dot_label,
        time_label,
        last_time_label: Rc::new(RefCell::new(rel_time)),
        trailing_stack,
        close_btn,
        is_loaded: is_loaded_cell,
        hovered,
        status: status_cell,
        unread_done: unread_cell,
        has_time,
        trailing_synced: Rc::new(Cell::new(false)),
    };
    apply_row_state(&widgets, item);
    widgets
}

pub(super) fn update_session_row(w: &SessionRowWidgets, item: &SessionSummaryItem) {
    let clean_title = single_line_title(&item.title);
    if *w.last_title.borrow() != clean_title {
        w.title_label.set_label(&clean_title);
        *w.title_lower.borrow_mut() = clean_title.to_ascii_lowercase();
        *w.last_title.borrow_mut() = clean_title;
    }
    if w.pinned.get() != item.pinned {
        w.pinned.set(item.pinned);
        w.pin_icon.set_visible(item.pinned);
    }
    if w.is_loaded.get() != item.is_loaded {
        w.is_loaded.set(item.is_loaded);
        let close_text = if item.is_loaded {
            i18n::t("shell.sidebar.close_chat")
        } else {
            i18n::t("shell.sidebar.hide_from_list")
        };
        w.close_btn.set_tooltip_text(Some(close_text));
    }
    apply_row_state(w, item);
}

#[allow(clippy::too_many_arguments)]
fn present_session_context_popover(
    anchor: &gtk::ListBoxRow,
    x: f64,
    y: f64,
    session_id: &str,
    pinned: bool,
    is_loaded: bool,
    event_handler: &SidebarEventHandler,
    active_popover: &Rc<RefCell<Option<gtk::Popover>>>,
) {
    dismiss_popover_slot(active_popover);

    let ctx_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .width_request(186)
        .build();
    let ctx_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&ctx_box)
        .build();
    ctx_popover.set_parent(anchor);
    ctx_popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

    let mk_ctx_btn = |icon: &str, label: &str| -> gtk::Button {
        let b_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ic = gtk::Image::from_icon_name(icon);
        ic.add_css_class("sidebar-nav-icon");
        b_row.append(&ic);
        let lbl = gtk::Label::builder()
            .label(label)
            .halign(gtk::Align::Start)
            .css_classes(["caption"])
            .build();
        b_row.append(&lbl);
        gtk::Button::builder()
            .child(&b_row)
            .focus_on_click(false)
            .css_classes(["flat"])
            .build()
    };

    let close_label = if is_loaded {
        i18n::t("shell.sidebar.close_chat")
    } else {
        i18n::t("shell.sidebar.hide_from_list")
    };
    let pin_btn = mk_ctx_btn(
        "agy-pin-symbolic",
        if pinned {
            i18n::t("shell.sidebar.unpin")
        } else {
            i18n::t("shell.sidebar.pin")
        },
    );
    let rename_btn = mk_ctx_btn("agy-edit-symbolic", i18n::t("shell.sidebar.rename"));
    let fork_btn = mk_ctx_btn("agy-copy-symbolic", i18n::t("shell.sidebar.fork_chat"));
    let ctx_close_btn = mk_ctx_btn("agy-x-symbolic", close_label);
    ctx_box.append(&pin_btn);
    ctx_box.append(&rename_btn);
    ctx_box.append(&fork_btn);
    ctx_box.append(&ctx_close_btn);

    let wire_ctx_action = |btn: &gtk::Button, make_event: fn(String) -> SidebarEvent| {
        let sid = session_id.to_string();
        let eh = Rc::clone(event_handler);
        let pop = ctx_popover.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            emit_sidebar_event(&eh, make_event(sid.clone()));
        });
    };
    wire_ctx_action(&pin_btn, SidebarEvent::PinSession);
    wire_ctx_action(&rename_btn, SidebarEvent::RenameSession);
    wire_ctx_action(&fork_btn, SidebarEvent::ForkSession);
    wire_ctx_action(&ctx_close_btn, SidebarEvent::CloseSession);

    wire_popover_lifecycle(&ctx_popover, anchor, active_popover);

    *active_popover.borrow_mut() = Some(ctx_popover.clone());
    ctx_popover.popup();
}

pub(super) fn apply_listbox_row_cap(
    lb: &gtk::ListBox,
    toggle_btn: &gtk::Button,
    limit: usize,
    expanded_all: bool,
    query: &str,
    row_to_session: &HashMap<gtk::ListBoxRow, String>,
    rows: &HashMap<String, SessionRowWidgets>,
) -> usize {
    let selected_row = lb.selected_row();
    let filtering = !query.is_empty();
    let mut total_matched = 0usize;
    let mut hidden_count = 0usize;
    let mut child = lb.first_child();
    while let Some(widget) = child {
        let next = widget.next_sibling();
        let matches_query = if !filtering {
            true
        } else if let Ok(lb_row) = widget.clone().downcast::<gtk::ListBoxRow>() {
            row_to_session
                .get(&lb_row)
                .and_then(|sid| rows.get(sid))
                .is_some_and(|w| w.title_lower.borrow().contains(query))
        } else {
            true
        };

        if !matches_query {
            widget.set_visible(false);
            child = next;
            continue;
        }

        let is_selected = selected_row
            .as_ref()
            .is_some_and(|sel| sel.upcast_ref::<gtk::Widget>() == &widget);
        let show = filtering || expanded_all || total_matched < limit || is_selected;
        if widget.is_visible() != show {
            widget.set_visible(show);
        }
        if !show {
            hidden_count += 1;
        }
        total_matched += 1;
        child = next;
    }

    if !filtering && total_matched > limit {
        if !toggle_btn.is_visible() {
            toggle_btn.set_visible(true);
        }
        let target_label = if expanded_all {
            i18n::t("shell.sidebar.show_less").to_string()
        } else {
            i18n::tf(
                "shell.sidebar.show_more_count",
                &[("count", &hidden_count.to_string())],
            )
        };
        if toggle_btn.label().as_deref() != Some(target_label.as_str()) {
            toggle_btn.set_label(&target_label);
        }
    } else if toggle_btn.is_visible() {
        toggle_btn.set_visible(false);
    }
    total_matched
}

pub(super) fn apply_row_state(w: &SessionRowWidgets, item: &SessionSummaryItem) {
    let rel = item.relative_time_label();
    let new_has_time = rel.is_some();
    if *w.last_time_label.borrow() != rel {
        if let Some(ref txt) = rel {
            w.time_label.set_label(txt);
        }
        *w.last_time_label.borrow_mut() = rel;
    }

    let first_sync = !w.trailing_synced.get();
    let state_changed = first_sync
        || w.status.get() != item.status
        || w.unread_done.get() != item.unread_done
        || w.has_time.get() != new_has_time;
    w.status.set(item.status);
    w.unread_done.set(item.unread_done);
    w.has_time.set(new_has_time);

    if state_changed {
        w.trailing_synced.set(true);
        sync_row_trailing(
            &w.spinner,
            &w.dot_label,
            &w.time_label,
            &w.trailing_stack,
            item.status,
            item.unread_done,
            new_has_time,
            w.hovered.get(),
        );
    }
}

fn set_widget_visible_if_changed(w: &impl IsA<gtk::Widget>, visible: bool) {
    if w.is_visible() != visible {
        w.set_visible(visible);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sync_row_trailing(
    spinner: &adw::Spinner,
    dot_label: &gtk::Label,
    time_label: &gtk::Label,
    trailing_stack: &gtk::Stack,
    status: SessionStatus,
    unread_done: bool,
    has_time: bool,
    hovered: bool,
) {
    match status {
        SessionStatus::Thinking | SessionStatus::Streaming => {
            set_widget_visible_if_changed(spinner, true);
            set_widget_visible_if_changed(dot_label, false);
            set_widget_visible_if_changed(time_label, false);
        }
        SessionStatus::AwaitingPermission => {
            set_widget_visible_if_changed(spinner, false);
            set_widget_visible_if_changed(dot_label, true);
            if dot_label.has_css_class("session-dot-unread") {
                dot_label.remove_css_class("session-dot-unread");
            }
            if !dot_label.has_css_class("session-dot-warn") {
                dot_label.add_css_class("session-dot-warn");
            }
            dot_label.set_tooltip_text(Some(i18n::t("shell.sidebar.status_awaiting_permission")));
            set_widget_visible_if_changed(time_label, false);
        }
        SessionStatus::Error => {
            set_widget_visible_if_changed(spinner, false);
            set_widget_visible_if_changed(dot_label, true);
            if dot_label.has_css_class("session-dot-unread") {
                dot_label.remove_css_class("session-dot-unread");
            }
            if !dot_label.has_css_class("session-dot-warn") {
                dot_label.add_css_class("session-dot-warn");
            }
            dot_label.set_tooltip_text(Some(i18n::t("shell.sidebar.status_error")));
            set_widget_visible_if_changed(time_label, false);
        }
        SessionStatus::Idle => {
            set_widget_visible_if_changed(spinner, false);
            if unread_done {
                set_widget_visible_if_changed(dot_label, true);
                if dot_label.has_css_class("session-dot-warn") {
                    dot_label.remove_css_class("session-dot-warn");
                }
                if !dot_label.has_css_class("session-dot-unread") {
                    dot_label.add_css_class("session-dot-unread");
                }
                dot_label.set_tooltip_text(Some(i18n::t("shell.sidebar.status_ready")));
                set_widget_visible_if_changed(time_label, false);
            } else {
                set_widget_visible_if_changed(dot_label, false);
                set_widget_visible_if_changed(time_label, has_time);
            }
        }
    }

    let target_child = if hovered { "close" } else { "info" };
    if trailing_stack.visible_child_name().as_deref() != Some(target_child) {
        trailing_stack.set_visible_child_name(target_child);
    }
}

fn single_line_title(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.contains(['\n', '\r', '\t']) {
        return trimmed.to_string();
    }
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}
