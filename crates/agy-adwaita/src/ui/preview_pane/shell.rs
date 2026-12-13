use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{RightModuleId, RightPaneMode};

use super::{PreviewEvent, PreviewEventHandler, PreviewPane, emit_preview_event};

#[derive(Clone)]
pub(super) struct ModulePanel {
    pub(super) frame: gtk::Box,
    pub(super) header: gtk::Box,
    pub(super) toggle_btn: gtk::Button,
    pub(super) chevron: gtk::Image,
    pub(super) badge_label: gtk::Label,
    pub(super) up_btn: gtk::Button,
    pub(super) down_btn: gtk::Button,
    pub(super) focus_btn: gtk::Button,
    pub(super) hide_btn: gtk::Button,
    pub(super) menu_popover: gtk::Popover,
    pub(super) body: gtk::Widget,
    pub(super) tab_btn: gtk::ToggleButton,
    pub(super) tab_title: gtk::Label,
    pub(super) tab_badge: gtk::Label,
}

pub(super) struct ShellWidgets {
    pub(super) root: gtk::Box,
    pub(super) modules_host: gtk::Box,
    pub(super) mode_btn: gtk::Button,
    pub(super) modules_menu_box: gtk::Box,
    pub(super) resize_handle: gtk::Box,
    pub(super) primary_tabs: HashMap<RightModuleId, (gtk::ToggleButton, gtk::Label, gtk::Label)>,
    pub(super) tab_term_btn: gtk::ToggleButton,
    pub(super) title_term: gtk::Label,
    pub(super) badge_term: gtk::Label,
}

pub(super) fn build_shell_chrome(event_handler: &PreviewEventHandler) -> ShellWidgets {
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .show_title(false)
        .css_classes(["flat", "sidebar-headerbar", "preview-pane-header"])
        .build();

    let tabs_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-switcher"])
        .build();

    let make_icon_tab =
        |id: RightModuleId, tooltip: &str| -> (gtk::ToggleButton, gtk::Label, gtk::Label) {
            let inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(5)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(id.icon_name());
            let title = gtk::Label::builder()
                .label(id.title())
                .visible(false)
                .single_line_mode(true)
                .css_classes(["caption", "workspace-tab-title"])
                .build();
            let badge = gtk::Label::builder()
                .label("")
                .visible(false)
                .css_classes(["caption", "vscode-rail-badge"])
                .build();
            inner.append(&ic);
            inner.append(&title);
            inner.append(&badge);

            let btn = gtk::ToggleButton::builder()
                .child(&inner)
                .tooltip_text(tooltip)
                .focus_on_click(false)
                .css_classes(["flat", "preview-icon-tab"])
                .build();
            (btn, title, badge)
        };

    let mut primary_tabs: HashMap<RightModuleId, (gtk::ToggleButton, gtk::Label, gtk::Label)> =
        HashMap::with_capacity(RightModuleId::PRIMARY.len());
    for id in RightModuleId::PRIMARY {
        let tab = make_icon_tab(id, id.title());
        tabs_box.append(&tab.0);
        primary_tabs.insert(id, tab);
    }

    let tabs_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .valign(gtk::Align::Center)
        .child(&tabs_box)
        .build();

    header.pack_start(&tabs_scroll);

    let (tab_term_btn, title_term, badge_term) =
        make_icon_tab(RightModuleId::Terminal, i18n::t("preview.shell.terminal_tab"));
    tab_term_btn.add_css_class("workspace-terminal-toggle");

    let header_sep = gtk::Separator::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(2)
        .margin_end(2)
        .build();

    let mode_btn = gtk::Button::builder()
        .icon_name("agy-layout-rows-symbolic")
        .tooltip_text(i18n::t("preview.layout.mode_stack_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular"])
        .build();

    let modules_menu_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .width_request(232)
        .build();
    let modules_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&modules_menu_box)
        .build();
    let modules_menu_btn = gtk::MenuButton::builder()
        .icon_name("agy-menu-symbolic")
        .popover(&modules_popover)
        .tooltip_text(i18n::t("preview.shell.modules_menu_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular"])
        .build();

    let close_btn = gtk::Button::builder()
        .icon_name("agy-x-symbolic")
        .tooltip_text(i18n::t("preview.shell.hide_panel_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular"])
        .build();
    let eh_close = Rc::clone(event_handler);
    close_btn.connect_clicked(move |_| emit_preview_event(&eh_close, PreviewEvent::Close));

    header.pack_end(&close_btn);
    header.pack_end(&modules_menu_btn);
    header.pack_end(&mode_btn);
    header.pack_end(&header_sep);
    header.pack_end(&tab_term_btn);

    let modules_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .css_classes(["workspace-host"])
        .build();

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.set_hexpand(true);
    toolbar_view.set_vexpand(true);
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&modules_host));

    // Left-edge draggable width resize handle (VS Code style)
    let resize_handle = gtk::Box::builder()
        .width_request(5)
        .vexpand(true)
        .tooltip_text(i18n::t("preview.shell.resize_tip"))
        .css_classes(["pane-resize-handle"])
        .build();
    if let Some(cursor) = gdk::Cursor::from_name("ew-resize", None) {
        resize_handle.set_cursor(Some(&cursor));
    }

    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .css_classes(["preview-pane"])
        .build();
    root.append(&resize_handle);
    root.append(&toolbar_view);

    ShellWidgets {
        root,
        modules_host,
        mode_btn,
        modules_menu_box,
        resize_handle,
        primary_tabs,
        tab_term_btn,
        title_term,
        badge_term,
    }
}

pub(super) fn build_module_panel(
    id: RightModuleId,
    body: gtk::Widget,
    tab_btn: gtk::ToggleButton,
    tab_title: gtk::Label,
    tab_badge: gtk::Label,
) -> ModulePanel {
    let frame = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["workspace-zone-card"])
        .build();

    let hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-card-header"])
        .build();

    let chevron = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
    chevron.add_css_class("dim-label");
    let icon = gtk::Image::from_icon_name(id.icon_name());
    icon.add_css_class("sidebar-nav-icon");
    let title_lbl = gtk::Label::builder()
        .label(id.title())
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "heading"])
        .build();
    let badge_label = gtk::Label::builder()
        .label("")
        .visible(false)
        .css_classes(["caption", "vscode-section-badge"])
        .build();

    let toggle_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    toggle_inner.append(&chevron);
    toggle_inner.append(&icon);
    toggle_inner.append(&title_lbl);
    toggle_inner.append(&badge_label);

    let toggle_btn = gtk::Button::builder()
        .child(&toggle_inner)
        .hexpand(true)
        .focus_on_click(false)
        .css_classes(["flat", "vscode-section-toggle"])
        .build();

    let focus_btn = gtk::Button::builder()
        .icon_name("agy-maximize-symbolic")
        .tooltip_text(i18n::t("preview.shell.open_workspace_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    // Compact overflow popover for reorder & hide (avoids micro-button clutter on every header)
    let menu_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();

    let make_action_row = |icon_name: &str, text: &str| -> gtk::Button {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ic = gtk::Image::from_icon_name(icon_name);
        ic.add_css_class("sidebar-nav-icon");
        let lbl = gtk::Label::builder()
            .label(text)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .css_classes(["caption"])
            .build();
        row.append(&ic);
        row.append(&lbl);
        gtk::Button::builder()
            .child(&row)
            .focus_on_click(false)
            .css_classes(["flat", "preview-tab-action-row"])
            .build()
    };

    let up_btn = make_action_row("agy-arrow-up-symbolic", i18n::t("preview.shell.move_up"));
    let down_btn = make_action_row("agy-arrow-down-symbolic", i18n::t("preview.shell.move_down"));
    let hide_btn = make_action_row("agy-x-symbolic", i18n::t("preview.shell.hide_module"));
    menu_box.append(&up_btn);
    menu_box.append(&down_btn);
    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_box.append(&hide_btn);

    let menu_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&menu_box)
        .build();
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("agy-dots-symbolic")
        .popover(&menu_popover)
        .tooltip_text(i18n::t("preview.shell.module_actions_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    hdr.append(&toggle_btn);
    hdr.append(&focus_btn);
    hdr.append(&menu_btn);

    frame.append(&hdr);
    frame.append(&body);

    ModulePanel {
        frame,
        header: hdr,
        toggle_btn,
        chevron,
        badge_label,
        up_btn,
        down_btn,
        focus_btn,
        hide_btn,
        menu_popover,
        body,
        tab_btn,
        tab_title,
        tab_badge,
    }
}

pub(super) fn wire_resize_handle(resize_handle: &gtk::Box, event_handler: &PreviewEventHandler) {
    let drag = gtk::GestureDrag::new();
    let eh_end = Rc::clone(event_handler);
    let prev_root_x = Rc::new(Cell::new(None::<f64>));
    let handle_start = resize_handle.clone();
    let prev_start = Rc::clone(&prev_root_x);
    drag.connect_drag_begin(move |_, sx, sy| {
        let x = handle_start.root().and_then(|root| {
            let pt = gtk::graphene::Point::new(sx as f32, sy as f32);
            handle_start
                .compute_point(&root, &pt)
                .map(|p| f64::from(p.x()))
        });
        prev_start.set(x);
    });
    let eh_upd = Rc::clone(event_handler);
    let handle_upd = resize_handle.clone();
    let prev_upd = Rc::clone(&prev_root_x);
    drag.connect_drag_update(move |g, dx, dy| {
        let Some(root) = handle_upd.root() else {
            return;
        };
        let (sx, sy) = g.start_point().unwrap_or((0.0, 0.0));
        let pt = gtk::graphene::Point::new((sx + dx) as f32, (sy + dy) as f32);
        let Some(cur_x) = handle_upd.compute_point(&root, &pt).map(|p| f64::from(p.x())) else {
            return;
        };
        if let Some(prev_x) = prev_upd.get() {
            let delta = cur_x - prev_x;
            if delta.abs() > 0.5 {
                prev_upd.set(Some(cur_x));
                emit_preview_event(
                    &eh_upd,
                    PreviewEvent::ResizeDrag {
                        delta_x: delta,
                        drag_end: false,
                    },
                );
            }
        } else {
            prev_upd.set(Some(cur_x));
        }
    });
    let prev_end = Rc::clone(&prev_root_x);
    drag.connect_drag_end(move |_, _, _| {
        prev_end.set(None);
        emit_preview_event(
            &eh_end,
            PreviewEvent::ResizeDrag {
                delta_x: 0.0,
                drag_end: true,
            },
        );
    });
    resize_handle.add_controller(drag);
}

impl PreviewPane {
    pub(super) fn wire_shell_controls(&self, mode_btn: &gtk::Button) {
        // Wire top bar module buttons
        for id in RightModuleId::ALL {
            let Some(btn) = self
                .modules
                .borrow()
                .get(&id)
                .map(|panel| panel.tab_btn.clone())
            else {
                continue;
            };
            let p = self.clone();
            btn.connect_toggled(move |b| {
                if p.suppress_layout_events.get() {
                    return;
                }
                let is_active = b.is_active();
                if id.is_terminal() {
                    p.set_terminal_drawer_open(is_active);
                    return;
                }
                let is_stacked = p.layout.borrow().is_stacked();
                if is_stacked {
                    p.set_module_collapsed(id, !is_active);
                } else if is_active {
                    p.activate_module(id);
                } else {
                    // Keep the active primary tab checked in Workspace mode
                    p.suppress_layout_events.set(true);
                    b.set_active(true);
                    p.suppress_layout_events.set(false);
                }
            });
        }

        // Wire Terminal drawer close button (Workspace mode)
        {
            let p = self.clone();
            self.terminal_panel.connect_drawer_close(move || {
                p.set_terminal_drawer_open(false);
            });
        }

        // Wire per-module card header controls (Stacked mode: collapse, focus, menu up/down/hide)
        for id in RightModuleId::ALL {
            let Some(panel) = self.modules.borrow().get(&id).cloned() else {
                continue;
            };
            {
                let p = self.clone();
                panel.toggle_btn.connect_clicked(move |_| {
                    p.toggle_module_collapsed(id);
                });
            }
            {
                let p = self.clone();
                let pop = panel.menu_popover.clone();
                panel.up_btn.connect_clicked(move |_| {
                    pop.popdown();
                    p.move_module(id, -1);
                });
            }
            {
                let p = self.clone();
                let pop = panel.menu_popover.clone();
                panel.down_btn.connect_clicked(move |_| {
                    pop.popdown();
                    p.move_module(id, 1);
                });
            }
            {
                let p = self.clone();
                let pop = panel.menu_popover.clone();
                panel.hide_btn.connect_clicked(move |_| {
                    pop.popdown();
                    p.set_module_visible(id, false);
                });
            }
            {
                let p = self.clone();
                panel.focus_btn.connect_clicked(move |_| {
                    p.isolate_module_in_workspace(id);
                });
            }
        }

        // Wire layout mode toggle (Workspace <-> Stacked)
        {
            let p = self.clone();
            mode_btn.connect_clicked(move |_| {
                {
                    let mut lay = p.layout.borrow_mut();
                    lay.mode = match lay.mode {
                        RightPaneMode::Workspace => RightPaneMode::Stacked,
                        RightPaneMode::Stacked => RightPaneMode::Workspace,
                    };
                }
                p.rebuild_layout(true);
            });
        }
    }
}
