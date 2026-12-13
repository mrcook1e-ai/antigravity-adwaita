use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;

use super::viewer::{EditableTabHandle, SearchBarHandle};
use super::{PreviewPane, build_empty_placeholder};

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct TabPageSlot {
    pub page: adw::TabPage,
    pub container: gtk::Box,
    pub editor: Option<EditableTabHandle>,
    pub search: Option<SearchBarHandle>,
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
        i18n::t("preview.tabs.empty_title"),
        i18n::t("preview.tabs.empty_desc"),
    );

    let tab_view = adw::TabView::new();
    tab_view.set_vexpand(true);
    tab_view.set_hexpand(true);

    // Right-click context menu on tabs
    let ctx_menu = gio::Menu::new();
    ctx_menu.append(Some(i18n::t("preview.tabs.close_tab")), Some("preview-tab.ctx-close"));
    ctx_menu.append(Some(i18n::t("preview.tabs.close_others")), Some("preview-tab.ctx-close-others"));
    ctx_menu.append(Some(i18n::t("preview.tabs.close_all")), Some("preview-tab.ctx-close-all"));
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
        make_menu_btn("agy-x-symbolic", i18n::t("preview.tabs.close_tab_shortcut"));
    let menu_close_others_btn = make_menu_btn("agy-circle-x-symbolic", i18n::t("preview.tabs.close_others"));
    let menu_close_all_btn = make_menu_btn("agy-clear-all-symbolic", i18n::t("preview.tabs.close_all"));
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
        .icon_name("agy-dots-symbolic")
        .popover(&menu_popover)
        .tooltip_text(i18n::t("preview.tabs.actions_tip"))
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
        let batch_queue: Rc<RefCell<VecDeque<adw::TabPage>>> =
            Rc::new(RefCell::new(VecDeque::new()));
        let dialog_open: Rc<Cell<bool>> = Rc::new(Cell::new(false));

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
            let q = Rc::clone(&batch_queue);
            let dlg = Rc::clone(&dialog_open);
            self.tab_view.connect_close_page(move |tv, page| {
                let Some(id) = find_tab_id_for_page(&p.tab_pages, page) else {
                    tv.close_page_finish(page, true);
                    return glib::Propagation::Stop;
                };

                if !p.tab_state.borrow().is_dirty(&id) {
                    p.tab_pages.borrow_mut().remove(&id);
                    p.tab_state.borrow_mut().close_id(&id);
                    tv.close_page_finish(page, true);
                    p.sync_tab_chrome();
                    return glib::Propagation::Stop;
                }

                if dlg.get() {
                    tv.close_page_finish(page, false);
                    return glib::Propagation::Stop;
                }

                dlg.set(true);
                tv.set_selected_page(page);

                let title = p
                    .tab_state
                    .borrow()
                    .get(&id)
                    .map(|e| e.item.title.clone())
                    .unwrap_or_else(|| i18n::t("preview.tabs.fallback_filename").to_string());

                present_dirty_close_dialog(&p, tv, page, id, &title, &q, &dlg);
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
            let q = Rc::clone(&batch_queue);
            let dlg = Rc::clone(&dialog_open);
            widgets.ctx_close_others_action.connect_activate(move |_, _| {
                let target_id = p
                    .context_menu_tab_id
                    .borrow()
                    .clone()
                    .or_else(|| p.tab_state.borrow().active_id().map(str::to_string));
                if let Some(id) = target_id {
                    queue_close_other_tabs(&p, &id, &q, &dlg);
                }
            });
        }
        {
            let p = self.clone();
            let q = Rc::clone(&batch_queue);
            let dlg = Rc::clone(&dialog_open);
            widgets.ctx_close_all_action.connect_activate(move |_, _| {
                queue_close_all_tabs(&p, &q, &dlg);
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
            let q = Rc::clone(&batch_queue);
            let dlg = Rc::clone(&dialog_open);
            widgets.menu_close_others_btn.connect_clicked(move |_| {
                pop.popdown();
                let active_id = p.tab_state.borrow().active_id().map(str::to_string);
                if let Some(id) = active_id {
                    queue_close_other_tabs(&p, &id, &q, &dlg);
                }
            });
        }
        {
            let p = self.clone();
            let pop = widgets.menu_popover.clone();
            let q = Rc::clone(&batch_queue);
            let dlg = Rc::clone(&dialog_open);
            widgets.menu_close_all_btn.connect_clicked(move |_| {
                pop.popdown();
                queue_close_all_tabs(&p, &q, &dlg);
            });
        }
    }
}

fn present_dirty_close_dialog(
    pane: &PreviewPane,
    tv: &adw::TabView,
    page: &adw::TabPage,
    id: String,
    title: &str,
    batch_queue: &Rc<RefCell<VecDeque<adw::TabPage>>>,
    dialog_open: &Rc<Cell<bool>>,
) {
    let dialog = adw::AlertDialog::builder()
        .heading(i18n::t("preview.tabs.unsaved_heading"))
        .body(i18n::tf("preview.tabs.unsaved_body", &[("title", title)]))
        .build();
    dialog.add_response("cancel", i18n::t("preview.common.cancel"));
    dialog.add_response("discard", i18n::t("preview.tabs.unsaved_discard"));
    dialog.add_response("save", i18n::t("preview.common.save"));
    dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");

    let p = pane.clone();
    let tv_c = tv.clone();
    let page_c = page.clone();
    let q = Rc::clone(batch_queue);
    let dlg = Rc::clone(dialog_open);
    dialog.connect_response(None, move |_, resp| {
        dlg.set(false);
        match resp {
            "save" => {
                if p.save_tab_by_id(&id) {
                    p.tab_pages.borrow_mut().remove(&id);
                    p.tab_state.borrow_mut().close_id(&id);
                    tv_c.close_page_finish(&page_c, true);
                    p.sync_tab_chrome();
                    drain_close_batch(&p, &q, &dlg);
                } else {
                    q.borrow_mut().clear();
                    tv_c.close_page_finish(&page_c, false);
                }
            }
            "discard" => {
                p.tab_pages.borrow_mut().remove(&id);
                p.tab_state.borrow_mut().close_id(&id);
                tv_c.close_page_finish(&page_c, true);
                p.sync_tab_chrome();
                drain_close_batch(&p, &q, &dlg);
            }
            _ => {
                q.borrow_mut().clear();
                tv_c.close_page_finish(&page_c, false);
            }
        }
    });

    let parent: gtk::Widget = tv
        .root()
        .and_downcast::<gtk::Window>()
        .map(Cast::upcast::<gtk::Widget>)
        .unwrap_or_else(|| tv.clone().upcast());
    dialog.present(Some(&parent));
}

fn queue_close_other_tabs(
    pane: &PreviewPane,
    keep_id: &str,
    batch_queue: &Rc<RefCell<VecDeque<adw::TabPage>>>,
    dialog_open: &Rc<Cell<bool>>,
) {
    let pages: Vec<adw::TabPage> = {
        let ids = pane.tab_state.borrow().other_tab_ids(keep_id);
        let map = pane.tab_pages.borrow();
        ids.into_iter()
            .filter_map(|id| map.get(&id).map(|slot| slot.page.clone()))
            .collect()
    };
    enqueue_and_drain(pane, pages, batch_queue, dialog_open);
}

fn queue_close_all_tabs(
    pane: &PreviewPane,
    batch_queue: &Rc<RefCell<VecDeque<adw::TabPage>>>,
    dialog_open: &Rc<Cell<bool>>,
) {
    let pages: Vec<adw::TabPage> = {
        let ids = pane.tab_state.borrow().all_tab_ids();
        let map = pane.tab_pages.borrow();
        ids.into_iter()
            .filter_map(|id| map.get(&id).map(|slot| slot.page.clone()))
            .collect()
    };
    enqueue_and_drain(pane, pages, batch_queue, dialog_open);
}

fn enqueue_and_drain(
    pane: &PreviewPane,
    pages: Vec<adw::TabPage>,
    batch_queue: &Rc<RefCell<VecDeque<adw::TabPage>>>,
    dialog_open: &Rc<Cell<bool>>,
) {
    {
        let mut q = batch_queue.borrow_mut();
        q.clear();
        q.extend(pages);
    }
    drain_close_batch(pane, batch_queue, dialog_open);
}

fn drain_close_batch(
    pane: &PreviewPane,
    batch_queue: &Rc<RefCell<VecDeque<adw::TabPage>>>,
    dialog_open: &Rc<Cell<bool>>,
) {
    while !dialog_open.get() {
        let next_page = batch_queue.borrow_mut().pop_front();
        let Some(page) = next_page else {
            break;
        };
        if find_tab_id_for_page(&pane.tab_pages, &page).is_some() {
            pane.tab_view.close_page(&page);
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
