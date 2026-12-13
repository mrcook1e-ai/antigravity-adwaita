use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{RightModuleId, RightPaneLayout, RightPaneMode};

use super::PreviewPane;

impl PreviewPane {
    pub(super) fn rebuild_modules_menu(&self) {
        while let Some(c) = self.modules_menu_box.first_child() {
            self.modules_menu_box.remove(&c);
        }

        let lay = self.layout.borrow().normalized();

        self.modules_menu_box.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.modules_menu.panel_mode"))
                .halign(gtk::Align::Start)
                .css_classes(["caption", "dim-label", "composer-ac-header"])
                .build(),
        );

        let mode_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .margin_start(6)
            .margin_end(6)
            .margin_bottom(4)
            .css_classes(["linked"])
            .build();
        let ws_btn = gtk::ToggleButton::builder()
            .label(i18n::t("preview.modules_menu.mode_workspace"))
            .active(!lay.is_stacked())
            .hexpand(true)
            .focus_on_click(false)
            .css_classes(["caption"])
            .build();
        let stack_btn = gtk::ToggleButton::builder()
            .label(i18n::t("preview.modules_menu.mode_stack"))
            .active(lay.is_stacked())
            .group(&ws_btn)
            .hexpand(true)
            .focus_on_click(false)
            .css_classes(["caption"])
            .build();
        {
            let p = self.clone();
            ws_btn.connect_toggled(move |b| {
                if b.is_active() && p.layout.borrow().is_stacked() {
                    p.layout.borrow_mut().mode = RightPaneMode::Workspace;
                    p.rebuild_layout(true);
                }
            });
        }
        {
            let p = self.clone();
            stack_btn.connect_toggled(move |b| {
                if b.is_active() && !p.layout.borrow().is_stacked() {
                    p.layout.borrow_mut().mode = RightPaneMode::Stacked;
                    p.rebuild_layout(true);
                }
            });
        }
        mode_row.append(&ws_btn);
        mode_row.append(&stack_btn);
        self.modules_menu_box.append(&mode_row);

        self.modules_menu_box.append(
            &gtk::Separator::builder()
                .orientation(gtk::Orientation::Horizontal)
                .margin_top(2)
                .margin_bottom(2)
                .build(),
        );

        self.modules_menu_box.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.modules_menu.visible_modules"))
                .halign(gtk::Align::Start)
                .css_classes(["caption", "dim-label", "composer-ac-header"])
                .build(),
        );

        for id in &lay.module_order {
            if !lay.is_stacked() && id.is_terminal() {
                continue;
            }
            let is_visible = !lay.hidden_modules.contains(id);
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_start(6)
                .margin_end(6)
                .margin_top(2)
                .margin_bottom(2)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(id.icon_name());
            ic.add_css_class("sidebar-nav-icon");
            let lbl = gtk::Label::builder()
                .label(id.title())
                .halign(gtk::Align::Start)
                .hexpand(true)
                .css_classes(["caption"])
                .build();
            let chk = gtk::CheckButton::builder()
                .active(is_visible)
                .focus_on_click(false)
                .build();
            let p = self.clone();
            let mod_id = *id;
            chk.connect_toggled(move |c| {
                p.set_module_visible(mod_id, c.is_active());
            });
            row.append(&ic);
            row.append(&lbl);
            row.append(&chk);
            self.modules_menu_box.append(&row);
        }

        if !lay.is_stacked() {
            let term_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_start(6)
                .margin_end(6)
                .margin_top(2)
                .margin_bottom(2)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(RightModuleId::Terminal.icon_name());
            ic.add_css_class("sidebar-nav-icon");
            let lbl = gtk::Label::builder()
                .label(i18n::t("preview.modules_menu.bottom_terminal"))
                .halign(gtk::Align::Start)
                .hexpand(true)
                .css_classes(["caption"])
                .build();
            let chk = gtk::CheckButton::builder()
                .active(lay.terminal_drawer_open)
                .focus_on_click(false)
                .build();
            let p = self.clone();
            chk.connect_toggled(move |c| {
                p.set_terminal_drawer_open(c.is_active());
            });
            term_row.append(&ic);
            term_row.append(&lbl);
            term_row.append(&chk);
            self.modules_menu_box.append(&term_row);
        }

        self.modules_menu_box.append(
            &gtk::Separator::builder()
                .orientation(gtk::Orientation::Horizontal)
                .margin_top(4)
                .margin_bottom(2)
                .build(),
        );

        let reset_btn = gtk::Button::builder()
            .label(i18n::t("preview.modules_menu.reset_layout"))
            .focus_on_click(false)
            .css_classes(["flat", "caption"])
            .build();
        let p_reset = self.clone();
        reset_btn.connect_clicked(move |_| {
            *p_reset.layout.borrow_mut() = RightPaneLayout::default();
            p_reset.rebuild_layout(true);
        });
        self.modules_menu_box.append(&reset_btn);
    }
}
