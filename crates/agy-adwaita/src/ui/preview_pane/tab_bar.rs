use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;

use super::{PreviewPane, build_empty_placeholder};

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct TabPageSlot {
    pub page: adw::TabPage,
    pub container: gtk::Box,
}

pub(super) struct PreviewTabsWidgets {
    pub(super) stack: gtk::Stack,
    pub(super) tab_view: adw::TabView,
    pub(super) menu_popover: gtk::Popover,
    pub(super) menu_close_active_btn: gtk::Button,
    pub(super) menu_close_others_btn: gtk::Button,
    pub(super) menu_close_all_btn: gtk::Button,
    pub(super) ctx_close_action: gio::SimpleAction,
    pub(super) ctx_close_others_action: gio::SimpleAction,
    pub(super) ctx_close_all_action: gio::SimpleAction,
}

pub(super) fn build_preview_tabs_panel() -> PreviewTabsWidgets {
    let empty = build_empty_placeholder(
        "agy-preview-symbolic",
        "Предпросмотр объекта",
        "Нажмите на капсулу diff, блок кода, изображение или ссылку на файл в чате, чтобы открыть во вкладке.",
    );

    let tab_view = adw::TabView::new();
    tab_view.set_vexpand(true);
    tab_view.set_hexpand(true);

    // Right-click context menu on tabs
    let ctx_menu = gio::Menu::new();
    ctx_menu.append(Some("Закрыть вкладку"), Some("preview-tab.ctx-close"));
    ctx_menu.append(Some("Закрыть другие"), Some("preview-tab.ctx-close-others"));
    ctx_menu.append(Some("Закрыть все"), Some("preview-tab.ctx-close-all"));
    tab_view.set_menu_model(Some(&ctx_menu));

    let ctx_group = gio::SimpleActionGroup::new();
    let ctx_close_action = gio::SimpleAction::new("ctx-close", None);
    let ctx_close_others_action = gio::SimpleAction::new("ctx-close-others", None);
    let ctx_close_all_action = gio::SimpleAction::new("ctx-close-all", None);
    ctx_close_others_action.set_enabled(false);
    ctx_group.add_action(&ctx_close_action);
    ctx_group.add_action(&ctx_close_others_action);
    ctx_group.add_action(&ctx_close_all_action);

    // End-action popover menu on the TabBar
    let menu_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();

    let make_menu_btn = |icon: &str, label: &str| -> gtk::Button {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ic = gtk::Image::from_icon_name(icon);
        ic.add_css_class("sidebar-nav-icon");
        let lbl = gtk::Label::builder()
            .label(label)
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

    let menu_close_active_btn =
        make_menu_btn("window-close-symbolic", "Закрыть вкладку (Ctrl+W)");
    let menu_close_others_btn = make_menu_btn("edit-clear-symbolic", "Закрыть другие");
    let menu_close_all_btn = make_menu_btn("edit-clear-all-symbolic", "Закрыть все");
    menu_close_others_btn.set_sensitive(false);

    menu_box.append(&menu_close_active_btn);
    menu_box.append(&menu_close_others_btn);
    menu_box.append(&menu_close_all_btn);

    let menu_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&menu_box)
        .build();

    let menu_btn = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .popover(&menu_popover)
        .tooltip_text("Действия со вкладками")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "preview-tab-menu-btn"])
        .build();

    let tab_bar = adw::TabBar::builder()
        .view(&tab_view)
        .autohide(false)
        .expand_tabs(false)
        .css_classes(["inline", "preview-tab-bar"])
        .build();
    tab_bar.set_end_action_widget(Some(&menu_btn));

    let tabs_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();
    tabs_box.insert_action_group("preview-tab", Some(&ctx_group));
    tabs_box.append(&tab_bar);
    tabs_box.append(&tab_view);

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::None)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&tabs_box, Some("tabs"));
    stack.set_visible_child_name("empty");

    PreviewTabsWidgets {
        stack,
        tab_view,
        menu_popover,
        menu_close_active_btn,
        menu_close_others_btn,
        menu_close_all_btn,
        ctx_close_action,
        ctx_close_others_action,
        ctx_close_all_action,
    }
}

impl PreviewPane {
    pub(super) fn wire_preview_tabs(&self, widgets: &PreviewTabsWidgets) {
        // Sync active tab selection into pure state
        {
            let p = self.clone();
            self.tab_view.connect_selected_page_notify(move |tv| {
                if let Some(page) = tv.selected_page()
                    && let Some(id) = find_tab_id_for_page(&p.tab_pages, &page)
                {
                    p.tab_state.borrow_mut().select_id(&id);
                }
            });
        }

        // Sync drag-and-drop tab reordering into pure state
        {
            let p = self.clone();
            self.tab_view.connect_page_reordered(move |_tv, page, pos| {
                if let Some(id) = find_tab_id_for_page(&p.tab_pages, page) {
                    p.tab_state.borrow_mut().reorder(&id, pos as usize);
                }
            });
        }

        // Track which tab was right-clicked for the context menu
        {
            let p = self.clone();
            self.tab_view.connect_setup_menu(move |_tv, maybe_page| {
                if let Some(page) = maybe_page
                    && let Some(id) = find_tab_id_for_page(&p.tab_pages, page)
                {
                    *p.context_menu_tab_id.borrow_mut() = Some(id);
                    let count = p.tab_state.borrow().len();
                    p.ctx_close_others_action.set_enabled(count > 1);
                }
            });
        }

        // Handle tab close requests (middle-click, tab × button, Ctrl+W, Close Others/All)
        {
            let p = self.clone();
            self.tab_view.connect_close_page(move |tv, page| {
                if let Some(id) = find_tab_id_for_page(&p.tab_pages, page) {
                    p.tab_pages.borrow_mut().remove(&id);
                    p.tab_state.borrow_mut().close_id(&id);
                }
                tv.close_page_finish(page, true);
                p.sync_tab_chrome();
                glib::Propagation::Stop
            });
        }

        // Context menu actions (on right-clicked tab)
        {
            let p = self.clone();
            widgets.ctx_close_action.connect_activate(move |_, _| {
                let target_id = p
                    .context_menu_tab_id
                    .borrow()
                    .clone()
                    .or_else(|| p.tab_state.borrow().active_id().map(str::to_string));
                if let Some(id) = target_id {
                    p.close_tab_by_id(&id);
                }
            });
        }
        {
            let p = self.clone();
            widgets.ctx_close_others_action.connect_activate(move |_, _| {
                let target_id = p
                    .context_menu_tab_id
                    .borrow()
                    .clone()
                    .or_else(|| p.tab_state.borrow().active_id().map(str::to_string));
                if let Some(id) = target_id {
                    p.close_other_tabs(&id);
                }
            });
        }
        {
            let p = self.clone();
            widgets.ctx_close_all_action.connect_activate(move |_, _| {
                p.close_all_tabs();
            });
        }

        // End-action tab menu popover buttons (acting on active tab)
        {
            let p = self.clone();
            let pop = widgets.menu_popover.clone();
            widgets.menu_close_active_btn.connect_clicked(move |_| {
                pop.popdown();
                p.close_active_tab();
            });
        }
        {
            let p = self.clone();
            let pop = widgets.menu_popover.clone();
            widgets.menu_close_others_btn.connect_clicked(move |_| {
                pop.popdown();
                let active_id = p.tab_state.borrow().active_id().map(str::to_string);
                if let Some(id) = active_id {
                    p.close_other_tabs(&id);
                }
            });
        }
        {
            let p = self.clone();
            let pop = widgets.menu_popover.clone();
            widgets.menu_close_all_btn.connect_clicked(move |_| {
                pop.popdown();
                p.close_all_tabs();
            });
        }
    }
}

fn find_tab_id_for_page(
    tab_pages: &Rc<RefCell<HashMap<String, TabPageSlot>>>,
    target: &adw::TabPage,
) -> Option<String> {
    tab_pages
        .borrow()
        .iter()
        .find_map(|(id, slot)| (slot.page == *target).then(|| id.clone()))
}
