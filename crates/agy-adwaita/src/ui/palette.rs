use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::fuzzy::rank_matches;
use crate::i18n;

#[derive(Debug, Clone)]
pub enum PaletteAction {
    NewChat,
    ForkActive,
    ToggleSidebar,
    TogglePreview,
    OpenFilesTab,
    OpenFile(PathBuf),
    OpenGit,
    OpenAgentTab,
    OpenTerminalTab,
    OpenWebPreview,
    OpenPreferences,
    OpenStats,
    ReconnectAcp,
    FocusSidebarSearch,
    SwitchSession(String),
    SelectProject(PathBuf),
}

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub title: String,
    pub subtitle: String,
    pub icon_name: &'static str,
    pub shortcut: Option<&'static str>,
    pub action: PaletteAction,
}

/// Presents a native `adw::Dialog` fuzzy Command Palette (`Ctrl+K`) for instant navigation
/// across actions, projects, chat sessions, and project files.
pub fn present_command_palette<F>(
    parent: &adw::ApplicationWindow,
    items: Vec<PaletteItem>,
    on_activate: F,
) where
    F: Fn(PaletteAction) + 'static,
{
    present_palette_dialog(
        parent,
        i18n::t("shell.palette.title"),
        i18n::t("shell.palette.search_placeholder"),
        items,
        on_activate,
    );
}

/// Presents a native `adw::Dialog` fuzzy Quick Open File dialog (`Ctrl+P`).
pub fn present_file_palette<F>(
    parent: &adw::ApplicationWindow,
    items: Vec<PaletteItem>,
    on_activate: F,
) where
    F: Fn(PaletteAction) + 'static,
{
    present_palette_dialog(
        parent,
        i18n::t("shell.palette.open_file_title"),
        i18n::t("shell.palette.open_file_placeholder"),
        items,
        on_activate,
    );
}

#[cfg(test)]
pub(crate) fn build_palette_widget_for_audit(items: Vec<PaletteItem>) -> gtk::Box {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let search = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("shell.palette.search_placeholder"))
        .hexpand(true)
        .build();

    let list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "composer-ac-list"])
        .build();

    for it in &items {
        let row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .valign(gtk::Align::Center)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(8)
            .margin_end(8)
            .build();

        let ic = gtk::Image::from_icon_name(it.icon_name);
        ic.add_css_class("sidebar-nav-icon");

        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        col.append(
            &gtk::Label::builder()
                .label(&it.title)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading", "caption"])
                .build(),
        );
        if !it.subtitle.is_empty() {
            col.append(
                &gtk::Label::builder()
                    .label(&it.subtitle)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }

        row_box.append(&ic);
        row_box.append(&col);

        if let Some(accel) = it.shortcut {
            let badge = gtk::Label::builder()
                .label(accel)
                .css_classes(["dim-label", "caption", "monospace"])
                .build();
            row_box.append(&badge);
        }

        let row = gtk::ListBoxRow::builder()
            .child(&row_box)
            .activatable(true)
            .build();
        list_box.append(&row);
    }

    if let Some(first) = list_box.row_at_index(0) {
        list_box.select_row(Some(&first));
    }

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(&list_box)
        .build();

    outer.append(&search);
    outer.append(&scroller);
    outer
}

fn present_palette_dialog<F>(
    parent: &adw::ApplicationWindow,
    title: &str,
    placeholder: &str,
    items: Vec<PaletteItem>,
    on_activate: F,
) where
    F: Fn(PaletteAction) + 'static,
{
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(540)
        .content_height(430)
        .build();

    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    let search = gtk::SearchEntry::builder()
        .placeholder_text(placeholder)
        .hexpand(true)
        .build();

    let list_box = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "composer-ac-list"])
        .build();

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(&list_box)
        .build();

    outer.append(&search);
    outer.append(&scroller);
    dialog.set_child(Some(&outer));

    let items_rc = Rc::new(items);
    let indexed_rc: Rc<Vec<(usize, String)>> = Rc::new(
        items_rc
            .iter()
            .enumerate()
            .map(|(i, it)| (i, format!("{} {}", it.title, it.subtitle)))
            .collect(),
    );
    let visible_actions: Rc<RefCell<Vec<PaletteAction>>> = Rc::new(RefCell::new(Vec::new()));
    let on_activate = Rc::new(on_activate);

    let rebuild = {
        let lb = list_box.clone();
        let all = Rc::clone(&items_rc);
        let indexed = Rc::clone(&indexed_rc);
        let vis = Rc::clone(&visible_actions);
        move |query: &str| {
            while let Some(c) = lb.first_child() {
                lb.remove(&c);
            }
            vis.borrow_mut().clear();

            let q = query.trim();
            let indices: Vec<usize> = if q.is_empty() {
                (0..all.len()).take(28).collect()
            } else {
                rank_matches(q, &indexed, |(_, label)| label.as_str(), 28)
                    .into_iter()
                    .map(|(i, _)| *i)
                    .collect()
            };

            for idx in indices {
                let it = &all[idx];
                vis.borrow_mut().push(it.action.clone());

                let row_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(10)
                    .valign(gtk::Align::Center)
                    .margin_top(6)
                    .margin_bottom(6)
                    .margin_start(8)
                    .margin_end(8)
                    .build();

                let ic = gtk::Image::from_icon_name(it.icon_name);
                ic.add_css_class("sidebar-nav-icon");

                let col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(1)
                    .hexpand(true)
                    .build();
                col.append(
                    &gtk::Label::builder()
                        .label(&it.title)
                        .halign(gtk::Align::Start)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["heading", "caption"])
                        .build(),
                );
                if !it.subtitle.is_empty() {
                    col.append(
                        &gtk::Label::builder()
                            .label(&it.subtitle)
                            .halign(gtk::Align::Start)
                            .ellipsize(gtk::pango::EllipsizeMode::End)
                            .css_classes(["dim-label", "caption"])
                            .build(),
                    );
                }

                row_box.append(&ic);
                row_box.append(&col);

                if let Some(accel) = it.shortcut {
                    let badge = gtk::Label::builder()
                        .label(accel)
                        .css_classes(["dim-label", "caption", "monospace"])
                        .build();
                    row_box.append(&badge);
                }

                let row = gtk::ListBoxRow::builder()
                    .child(&row_box)
                    .activatable(true)
                    .build();
                lb.append(&row);
            }

            if let Some(first) = lb.row_at_index(0) {
                lb.select_row(Some(&first));
            }
        }
    };

    rebuild("");

    {
        let rebuild_c = rebuild.clone();
        search.connect_search_changed(move |entry| {
            rebuild_c(&entry.text());
        });
    }

    let activate_selected = {
        let lb = list_box.clone();
        let vis = Rc::clone(&visible_actions);
        let cb = Rc::clone(&on_activate);
        let dlg_weak = dialog.downgrade();
        move |row_idx: Option<i32>| {
            let idx = row_idx.or_else(|| lb.selected_row().map(|r| r.index()));
            if let Some(i) = idx {
                if let Some(act) = vis.borrow().get(i as usize).cloned() {
                    if let Some(dlg) = dlg_weak.upgrade() {
                        dlg.close();
                    }
                    cb(act);
                }
            }
        }
    };

    {
        let act_fn = activate_selected.clone();
        list_box.connect_row_activated(move |_, row| {
            act_fn(Some(row.index()));
        });
    }

    {
        let act_fn = activate_selected;
        let lb = list_box.clone();
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Down => {
                let next = lb.selected_row().map(|r| r.index() + 1).unwrap_or(0);
                if let Some(row) = lb.row_at_index(next) {
                    lb.select_row(Some(&row));
                }
                glib::Propagation::Stop
            }
            gdk::Key::Up => {
                let prev = lb
                    .selected_row()
                    .map(|r| (r.index() - 1).max(0))
                    .unwrap_or(0);
                if let Some(row) = lb.row_at_index(prev) {
                    lb.select_row(Some(&row));
                }
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                act_fn(None);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        search.add_controller(key_ctrl);
    }

    let search_focus = search.clone();
    glib::idle_add_local_once(move || {
        search_focus.grab_focus();
    });
    dialog.present(Some(parent));
}

/// Presents a clean Libadwaita keyboard shortcuts overview dialog (`Ctrl+?` / `F1`).
pub fn present_shortcuts_dialog(parent: &adw::ApplicationWindow) {
    let dialog = adw::PreferencesDialog::builder()
        .title(i18n::t("shell.shortcuts.title"))
        .content_width(520)
        .content_height(520)
        .build();

    let page = adw::PreferencesPage::new();

    let nav_title = glib::markup_escape_text(i18n::t("shell.shortcuts.group.navigation"));
    let nav_group = adw::PreferencesGroup::builder()
        .title(nav_title.as_str())
        .build();
    let chat_title = glib::markup_escape_text(i18n::t("shell.shortcuts.group.chat"));
    let chat_group = adw::PreferencesGroup::builder()
        .title(chat_title.as_str())
        .build();

    let add_row = |group: &adw::PreferencesGroup, title: &str, accel: &str| {
        let row = adw::ActionRow::builder()
            .title(title)
            .use_markup(false)
            .build();
        let lbl = gtk::ShortcutLabel::new(accel);
        lbl.set_valign(gtk::Align::Center);
        row.add_suffix(&lbl);
        group.add(&row);
    };

    add_row(&nav_group, i18n::t("shell.shortcuts.command_palette"), "<Primary>k");
    add_row(&nav_group, i18n::t("shell.shortcuts.quick_open"), "<Primary>p");
    add_row(&nav_group, i18n::t("shell.shortcuts.new_chat"), "<Primary>n");
    add_row(&nav_group, i18n::t("shell.shortcuts.toggle_sidebar"), "<Primary>b");
    add_row(&nav_group, i18n::t("shell.shortcuts.toggle_preview"), "<Primary><Shift>i");
    add_row(&nav_group, i18n::t("shell.shortcuts.project_files"), "<Primary><Shift>e");
    add_row(&nav_group, i18n::t("shell.shortcuts.toggle_terminal"), "<Primary>grave");
    add_row(&nav_group, i18n::t("shell.shortcuts.close_preview_tab"), "<Primary>w");
    add_row(&nav_group, i18n::t("shell.shortcuts.save_file"), "<Primary>s");
    add_row(&nav_group, i18n::t("shell.shortcuts.find_in_file"), "<Primary>f");
    add_row(&nav_group, i18n::t("shell.shortcuts.search_chats"), "<Primary><Shift>f");
    add_row(&nav_group, i18n::t("shell.shortcuts.stats"), "<Primary><Shift>u");
    add_row(&nav_group, i18n::t("shell.shortcuts.preferences"), "<Primary>comma");

    add_row(&chat_group, i18n::t("shell.shortcuts.focus_input"), "<Primary>l");
    add_row(&chat_group, i18n::t("shell.shortcuts.stop_generation"), "Escape");
    add_row(&chat_group, i18n::t("shell.shortcuts.paste_image"), "<Primary>v");
    add_row(&chat_group, i18n::t("shell.shortcuts.mention"), "at");
    add_row(&chat_group, i18n::t("shell.shortcuts.slash_commands"), "slash");
    add_row(&chat_group, i18n::t("shell.shortcuts.shell_command"), "exclam");

    page.add(&nav_group);
    page.add(&chat_group);
    dialog.add(&page);
    dialog.present(Some(parent));
}
