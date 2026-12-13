use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{compact_path, folder_display_name};

use super::session_row::{SessionRowWidgets, apply_listbox_row_cap};
use super::{
    PROJECT_VISIBLE_LIMIT, ProjectAction, Sidebar, SidebarEvent, dismiss_popover_slot,
    emit_sidebar_event, wire_popover_lifecycle,
};

pub(super) struct ProjectSectionWidgets {
    pub(super) container: gtk::Box,
    pub(super) project_btn: gtk::Button,
    pub(super) folder_icon: gtk::Image,
    pub(super) chevron_btn: gtk::Button,
    pub(super) branch_label: gtk::Label,
    pub(super) count_label: gtk::Label,
    pub(super) actions_box: gtk::Box,
    pub(super) list_box: gtk::ListBox,
    pub(super) more_btn: gtk::Button,
    pub(super) empty_btn: gtk::Button,
    pub(super) expanded_all: Rc<Cell<bool>>,
    pub(super) revealer: gtk::Revealer,
    pub(super) user_collapsed: Rc<Cell<bool>>,
    pub(super) hovered: Rc<Cell<bool>>,
    pub(super) can_remove: Rc<Cell<bool>>,
    pub(super) has_branch: Rc<Cell<bool>>,
}

pub(super) fn build_project_section(
    sidebar: &Sidebar,
    path: &Path,
    collapsed: bool,
) -> ProjectSectionWidgets {
    let container = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .build();

    // Header: [chevron] [folder · name · branch/count]  + hover pill overlay [+ ⋯]
    let header_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .build();

    let chevron_btn = gtk::Button::builder()
        .icon_name(if collapsed {
            "agy-chevron-right-symbolic"
        } else {
            "agy-chevron-down-symbolic"
        })
        .focus_on_click(false)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "sidebar-chevron-btn"])
        .build();

    let folder_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    let folder_icon = gtk::Image::from_icon_name(if collapsed {
        "agy-folder-symbolic"
    } else {
        "agy-folder-open-symbolic"
    });
    folder_icon.add_css_class("sidebar-nav-icon");
    folder_icon.add_css_class("sidebar-project-icon");
    let folder_lbl = gtk::Label::builder()
        .label(folder_display_name(path))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .width_chars(0)
        .single_line_mode(true)
        .lines(1)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["sidebar-project-name"])
        .build();
    let branch_label = gtk::Label::builder()
        .valign(gtk::Align::Center)
        .width_chars(0)
        .single_line_mode(true)
        .lines(1)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(11)
        .visible(false)
        .css_classes(["dim-label", "caption", "sidebar-git-badge"])
        .build();
    let count_label = gtk::Label::builder()
        .valign(gtk::Align::Center)
        .visible(false)
        .css_classes(["dim-label", "caption", "sidebar-count-badge"])
        .build();

    folder_inner.append(&folder_icon);
    folder_inner.append(&folder_lbl);
    folder_inner.append(&branch_label);
    folder_inner.append(&count_label);

    let project_btn = gtk::Button::builder()
        .child(&folder_inner)
        .hexpand(true)
        .focus_on_click(false)
        .tooltip_text(compact_path(path))
        .css_classes(["flat", "sidebar-project-btn"])
        .build();

    header_row.append(&chevron_btn);
    header_row.append(&project_btn);

    // Floating hover-only actions pill: only safe actions (destructive ones live in the menu)
    let actions_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(1)
        .halign(gtk::Align::End)
        .valign(gtk::Align::Center)
        .margin_end(4)
        .visible(false)
        .css_classes(["sidebar-hover-pill"])
        .build();

    let new_in_proj_btn = gtk::Button::builder()
        .icon_name("agy-plus-symbolic")
        .tooltip_text(i18n::tf(
            "shell.sidebar.new_chat_in_project_tooltip",
            &[("project", &folder_display_name(path))],
        ))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "sidebar-row-action-btn"])
        .build();

    let menu_btn = gtk::Button::builder()
        .icon_name("agy-dots-symbolic")
        .tooltip_text(i18n::t("shell.sidebar.project_actions_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "sidebar-row-action-btn"])
        .build();

    actions_box.append(&new_in_proj_btn);
    actions_box.append(&menu_btn);

    let header_overlay = gtk::Overlay::new();
    header_overlay.set_child(Some(&header_row));
    header_overlay.add_overlay(&actions_box);

    let body_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .build();

    let list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "sidebar-project-list"])
        .build();
    sidebar.wire_listbox_selection(&list_box);

    let more_btn = gtk::Button::builder()
        .label(i18n::t("shell.sidebar.show_more"))
        .halign(gtk::Align::Start)
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "caption", "sidebar-more-btn", "sidebar-project-more-btn"])
        .build();

    // Quiet empty state so a project without chats never looks broken
    let empty_btn = gtk::Button::builder()
        .label(i18n::t("shell.sidebar.empty_project"))
        .halign(gtk::Align::Start)
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "caption", "sidebar-more-btn", "sidebar-project-more-btn"])
        .build();

    body_box.append(&list_box);
    body_box.append(&more_btn);
    body_box.append(&empty_btn);

    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(120)
        .reveal_child(!collapsed)
        .child(&body_box)
        .build();

    let hovered = Rc::new(Cell::new(false));
    let can_remove = Rc::new(Cell::new(false));
    let has_branch = Rc::new(Cell::new(false));
    let expanded_all = Rc::new(Cell::new(false));
    let user_collapsed = Rc::new(Cell::new(collapsed));

    let sec = ProjectSectionWidgets {
        container: container.clone(),
        project_btn: project_btn.clone(),
        folder_icon,
        chevron_btn: chevron_btn.clone(),
        branch_label,
        count_label,
        actions_box,
        list_box: list_box.clone(),
        more_btn: more_btn.clone(),
        empty_btn: empty_btn.clone(),
        expanded_all: Rc::clone(&expanded_all),
        revealer,
        user_collapsed,
        hovered,
        can_remove,
        has_branch,
    };

    // Expand/collapse extra chats for this project
    {
        let lb = list_box;
        let exp = Rc::clone(&expanded_all);
        let q = Rc::clone(&sidebar.search_query);
        let r2s = Rc::clone(&sidebar.row_to_session);
        let rows = Rc::clone(&sidebar.rows);
        more_btn.connect_clicked(move |btn| {
            let next = !exp.get();
            exp.set(next);
            apply_listbox_row_cap(
                &lb,
                btn,
                PROJECT_VISIBLE_LIMIT,
                next,
                &q.borrow(),
                &r2s.borrow(),
                &rows.borrow(),
            );
        });
    }

    // Hover controller on the overlay (zero layout impact!)
    {
        let motion = gtk::EventControllerMotion::new();
        let sb = sidebar.clone();
        let key = path.to_path_buf();
        motion.connect_contains_pointer_notify(move |ctrl| {
            if let Some(sec) = sb.project_sections.borrow().get(&key) {
                sec.hovered.set(ctrl.contains_pointer());
                sync_project_header_controls(sec, !sb.search_query.borrow().is_empty());
            }
        });
        header_overlay.add_controller(motion);
    }

    // Persistent chevron toggles collapse
    {
        let sb = sidebar.clone();
        let key = path.to_path_buf();
        chevron_btn.connect_clicked(move |_| toggle_project_collapsed(&sb, &key));
    }

    {
        let path_for_sel = path.to_path_buf();
        let eh = Rc::clone(&sidebar.event_handler);
        project_btn.connect_clicked(move |_| {
            emit_sidebar_event(&eh, SidebarEvent::SelectProject(path_for_sel.clone()));
        });
    }

    for btn in [&new_in_proj_btn, &empty_btn] {
        let path_for_new = path.to_path_buf();
        let eh = Rc::clone(&sidebar.event_handler);
        btn.connect_clicked(move |_| {
            emit_sidebar_event(&eh, SidebarEvent::NewChatInProject(path_for_new.clone()));
        });
    }

    // "⋯" button and right-click both open the project context menu
    {
        // Anchor to the always-mapped header row: the hover pill hides as soon as the
        // pointer moves into the popover, which would otherwise unmap its parent.
        let sb = sidebar.clone();
        let key = path.to_path_buf();
        let anchor_weak = header_overlay.downgrade();
        menu_btn.connect_clicked(move |btn| {
            let Some(anchor) = anchor_weak.upgrade() else {
                return;
            };
            let center = gtk::graphene::Point::new(btn.width() as f32 / 2.0, btn.height() as f32);
            let (x, y) = btn
                .compute_point(&anchor, &center)
                .map(|p| (f64::from(p.x()), f64::from(p.y())))
                .unwrap_or((anchor.width() as f64 - 16.0, anchor.height() as f64));
            show_project_menu(&sb, &anchor, x, y, &key);
        });
    }
    {
        let rclick = gtk::GestureClick::builder().button(3).build();
        let sb = sidebar.clone();
        let key = path.to_path_buf();
        let anchor_weak = header_overlay.downgrade();
        rclick.connect_pressed(move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            let Some(anchor) = anchor_weak.upgrade() else {
                return;
            };
            show_project_menu(&sb, &anchor, x, y, &key);
        });
        header_overlay.add_controller(rclick);
    }

    container.append(&header_overlay);
    container.append(&sec.revealer);

    sec
}

pub(super) fn toggle_project_collapsed(sidebar: &Sidebar, path: &Path) {
    let now_collapsed = {
        let sections = sidebar.project_sections.borrow();
        let Some(sec) = sections.get(path) else {
            return;
        };
        let now_revealed = !sec.revealer.reveals_child();
        sec.user_collapsed.set(!now_revealed);
        sec.revealer.set_reveal_child(now_revealed);
        sync_project_header_controls(sec, !sidebar.search_query.borrow().is_empty());
        !now_revealed
    };
    sidebar.emit(SidebarEvent::ToggleProjectCollapse(
        path.to_path_buf(),
        now_collapsed,
    ));
}

pub(super) fn show_project_menu(
    sidebar: &Sidebar,
    anchor: &impl IsA<gtk::Widget>,
    x: f64,
    y: f64,
    path: &Path,
) {
    dismiss_popover_slot(&sidebar.active_popover);
    let (is_collapsed, can_remove) = {
        let sections = sidebar.project_sections.borrow();
        let Some(sec) = sections.get(path) else {
            return;
        };
        (!sec.revealer.reveals_child(), sec.can_remove.get())
    };

    let menu_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();

    let popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&menu_box)
        .build();
    popover.set_parent(anchor);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

    let add_item = |icon: &str, label: &str, destructive: bool| -> gtk::Button {
        let btn = make_menu_row(icon, label, destructive);
        menu_box.append(&btn);
        btn
    };

    let new_btn = add_item(
        "agy-plus-symbolic",
        i18n::t("shell.sidebar.new_chat_in_project"),
        false,
    );
    {
        let eh = Rc::clone(&sidebar.event_handler);
        let p = path.to_path_buf();
        let pop = popover.clone();
        new_btn.connect_clicked(move |_| {
            pop.popdown();
            emit_sidebar_event(&eh, SidebarEvent::NewChatInProject(p.clone()));
        });
    }

    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    for (icon, label, action) in [
        (
            "agy-files-symbolic",
            i18n::t("shell.sidebar.open_files"),
            ProjectAction::OpenFiles,
        ),
        (
            "agy-terminal-symbolic",
            i18n::t("shell.sidebar.open_terminal"),
            ProjectAction::OpenTerminal,
        ),
        (
            "agy-external-link-symbolic",
            i18n::t("shell.sidebar.open_external"),
            ProjectAction::OpenExternal,
        ),
    ] {
        let btn = add_item(icon, label, false);
        let eh = Rc::clone(&sidebar.event_handler);
        let p = path.to_path_buf();
        let pop = popover.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            emit_sidebar_event(&eh, SidebarEvent::ProjectAction(p.clone(), action));
        });
    }

    let copy_btn = add_item(
        "agy-copy-symbolic",
        i18n::t("shell.sidebar.copy_path"),
        false,
    );
    {
        let p = path.to_path_buf();
        let pop = popover.clone();
        copy_btn.connect_clicked(move |_| {
            pop.popdown();
            if let Some(display) = gtk::gdk::Display::default() {
                display.clipboard().set_text(&p.display().to_string());
            }
        });
    }

    let collapse_btn = add_item(
        if is_collapsed {
            "agy-chevron-down-symbolic"
        } else {
            "agy-chevron-right-symbolic"
        },
        if is_collapsed {
            i18n::t("shell.sidebar.expand_chats")
        } else {
            i18n::t("shell.sidebar.collapse_chats")
        },
        false,
    );
    {
        let sb = sidebar.clone();
        let p = path.to_path_buf();
        let pop = popover.clone();
        collapse_btn.connect_clicked(move |_| {
            pop.popdown();
            toggle_project_collapsed(&sb, &p);
        });
    }

    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let remove_btn = add_item(
        "agy-minus-symbolic",
        i18n::t("shell.sidebar.remove_from_list"),
        true,
    );
    remove_btn.set_sensitive(can_remove);
    if !can_remove {
        remove_btn.set_tooltip_text(Some(i18n::t("shell.sidebar.remove_only_project_tooltip")));
    }
    {
        let eh = Rc::clone(&sidebar.event_handler);
        let p = path.to_path_buf();
        let pop = popover.clone();
        remove_btn.connect_clicked(move |_| {
            pop.popdown();
            emit_sidebar_event(&eh, SidebarEvent::RemoveProject(p.clone()));
        });
    }

    wire_popover_lifecycle(&popover, anchor, &sidebar.active_popover);
    *sidebar.active_popover.borrow_mut() = Some(popover.clone());
    popover.popup();
}

pub(super) fn refresh_project_section(
    sec: &ProjectSectionWidgets,
    query: &str,
    row_to_session: &HashMap<gtk::ListBoxRow, String>,
    rows: &HashMap<String, SessionRowWidgets>,
) -> usize {
    let matched = apply_listbox_row_cap(
        &sec.list_box,
        &sec.more_btn,
        PROJECT_VISIBLE_LIMIT,
        sec.expanded_all.get(),
        query,
        row_to_session,
        rows,
    );
    if !query.is_empty() {
        if matched > 0 && !sec.revealer.reveals_child() {
            sec.revealer.set_reveal_child(true);
        }
    } else {
        let desired_revealed = !sec.user_collapsed.get();
        if sec.revealer.reveals_child() != desired_revealed {
            sec.revealer.set_reveal_child(desired_revealed);
        }
    }
    let desired_visible = query.is_empty() || matched > 0;
    if sec.container.is_visible() != desired_visible {
        sec.container.set_visible(desired_visible);
    }
    sync_project_header_controls_with_count(
        sec,
        !query.is_empty(),
        query.is_empty().then_some(matched),
    );
    matched
}

pub(super) fn sync_project_header_controls(sec: &ProjectSectionWidgets, filtering: bool) {
    sync_project_header_controls_with_count(sec, filtering, None);
}

fn sync_project_header_controls_with_count(
    sec: &ProjectSectionWidgets,
    filtering: bool,
    known_session_count: Option<usize>,
) {
    let session_count =
        known_session_count.unwrap_or_else(|| count_listbox_children(&sec.list_box));
    let has_sessions = session_count > 0;
    let is_collapsed = !sec.revealer.reveals_child();
    let hovered = sec.hovered.get();

    let chev_icon = if is_collapsed {
        "agy-chevron-right-symbolic"
    } else {
        "agy-chevron-down-symbolic"
    };
    if sec.chevron_btn.icon_name().as_deref() != Some(chev_icon) {
        sec.chevron_btn.set_icon_name(chev_icon);
    }
    let folder_icon = if is_collapsed {
        "agy-folder-symbolic"
    } else {
        "agy-folder-open-symbolic"
    };
    if sec.folder_icon.icon_name().as_deref() != Some(folder_icon) {
        sec.folder_icon.set_icon_name(Some(folder_icon));
    }
    if sec.actions_box.is_visible() != hovered {
        sec.actions_box.set_visible(hovered);
    }
    let show_branch = sec.has_branch.get() && !hovered;
    if sec.branch_label.is_visible() != show_branch {
        sec.branch_label.set_visible(show_branch);
    }
    let show_empty = !has_sessions && !filtering;
    if sec.empty_btn.is_visible() != show_empty {
        sec.empty_btn.set_visible(show_empty);
    }

    if has_sessions && is_collapsed && !hovered {
        let count_str = session_count.to_string();
        if sec.count_label.label().as_str() != count_str {
            sec.count_label.set_label(&count_str);
        }
        if !sec.count_label.is_visible() {
            sec.count_label.set_visible(true);
        }
    } else if sec.count_label.is_visible() {
        sec.count_label.set_visible(false);
    }
}

fn count_listbox_children(lb: &gtk::ListBox) -> usize {
    let mut n = 0usize;
    let mut child = lb.first_child();
    while let Some(w) = child {
        n += 1;
        child = w.next_sibling();
    }
    n
}

fn make_menu_row(icon_name: &str, label: &str, destructive: bool) -> gtk::Button {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    let ic = gtk::Image::from_icon_name(icon_name);
    ic.add_css_class("sidebar-nav-icon");
    let lbl = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption"])
        .build();
    if destructive {
        ic.add_css_class("error");
        lbl.add_css_class("error");
    }
    row.append(&ic);
    row.append(&lbl);
    gtk::Button::builder()
        .child(&row)
        .focus_on_click(false)
        .css_classes(["flat", "preview-tab-action-row"])
        .build()
}
