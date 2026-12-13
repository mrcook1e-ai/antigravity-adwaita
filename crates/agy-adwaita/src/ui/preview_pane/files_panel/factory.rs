use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::i18n;

use super::super::file_tree::{FileGitBadge, icon_name_for_path};
use super::FilesPanel;
use super::node::FileTreeNode;

/// Per-row recycled widget slots for `gtk::SignalListItemFactory`.
struct RowSlots {
    expander: Option<gtk::TreeExpander>,
    icon: gtk::Image,
    name_lbl: gtk::Label,
    sub_lbl: gtk::Label,
    badge_lbl: gtk::Label,
    bound_node: Rc<RefCell<Option<FileTreeNode>>>,
    badge_sig: Rc<RefCell<Option<(FileTreeNode, glib::SignalHandlerId)>>>,
    expand_sig: Rc<RefCell<Option<(gtk::TreeListRow, glib::SignalHandlerId)>>>,
}

impl FilesPanel {
    pub(super) fn build_row_factory(&self, is_tree: bool) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let slots_map: Rc<RefCell<HashMap<usize, RowSlots>>> =
            Rc::new(RefCell::new(HashMap::new()));

        // Setup
        {
            let map = Rc::clone(&slots_map);
            let panel = self.clone();
            factory.connect_setup(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                    return;
                };

                let row_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk::Align::Center)
                    .hexpand(true)
                    .css_classes(["file-tree-row"])
                    .build();

                let icon = gtk::Image::builder()
                    .icon_name("agy-file-text-symbolic")
                    .css_classes(["sidebar-nav-icon"])
                    .build();

                let text_col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk::Align::Center)
                    .hexpand(true)
                    .build();

                let name_lbl = gtk::Label::builder()
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "file-tree-name"])
                    .build();

                let sub_lbl = gtk::Label::builder()
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .hexpand(true)
                    .visible(false)
                    .css_classes(["caption", "dim-label", "file-tree-sub"])
                    .build();

                text_col.append(&name_lbl);
                text_col.append(&sub_lbl);

                let mention_btn = gtk::Button::builder()
                    .label("@")
                    .tooltip_text(i18n::t("preview.files.add_mention_tip"))
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "file-tree-mention-btn"])
                    .build();

                let badge_lbl = gtk::Label::builder()
                    .width_chars(1)
                    .xalign(0.5)
                    .visible(false)
                    .css_classes(["caption", "monospace", "file-tree-git-badge"])
                    .build();

                row_box.append(&icon);
                row_box.append(&text_col);
                row_box.append(&mention_btn);
                row_box.append(&badge_lbl);

                let bound_node: Rc<RefCell<Option<FileTreeNode>>> = Rc::new(RefCell::new(None));

                // 1-click `@` mention button
                {
                    let bn = Rc::clone(&bound_node);
                    let p = panel.clone();
                    mention_btn.connect_clicked(move |_| {
                        if let Some(node) = bn.borrow().as_ref() {
                            p.emit_mention_path(node.path());
                        }
                    });
                }

                // Drag-and-Drop (`gdk::FileList`) directly into Composer or external apps
                {
                    let drag = gtk::DragSource::builder()
                        .actions(gdk::DragAction::COPY)
                        .build();
                    let bn = Rc::clone(&bound_node);
                    drag.connect_prepare(move |_, _, _| {
                        let node = bn.borrow().clone()?;
                        let gfile = gio::File::for_path(node.path());
                        let list = gdk::FileList::from_array(&[gfile]);
                        Some(gdk::ContentProvider::for_value(&list.to_value()))
                    });
                    let row_for_icon = row_box.clone();
                    drag.connect_drag_begin(move |src, _| {
                        let paintable = gtk::WidgetPaintable::new(Some(&row_for_icon));
                        src.set_icon(Some(&paintable), 12, 12);
                    });
                    row_box.add_controller(drag);
                }

                // Right-click context menu on row
                {
                    let rclick = gtk::GestureClick::builder().button(3).build();
                    let bn = Rc::clone(&bound_node);
                    let p = panel.clone();
                    let anchor = row_box.clone();
                    rclick.connect_pressed(move |g, _, x, y| {
                        if let Some(node) = bn.borrow().clone() {
                            g.set_state(gtk::EventSequenceState::Claimed);
                            p.show_node_context_menu(&anchor, x, y, node.data());
                        }
                    });
                    row_box.add_controller(rclick);
                }

                let expander = if is_tree {
                    let exp = gtk::TreeExpander::builder()
                        .indent_for_depth(true)
                        .indent_for_icon(true)
                        .child(&row_box)
                        .build();
                    list_item.set_child(Some(&exp));
                    Some(exp)
                } else {
                    list_item.set_child(Some(&row_box));
                    None
                };

                let key = list_item.as_ptr() as usize;
                map.borrow_mut().insert(
                    key,
                    RowSlots {
                        expander,
                        icon,
                        name_lbl,
                        sub_lbl,
                        badge_lbl,
                        bound_node,
                        badge_sig: Rc::new(RefCell::new(None)),
                        expand_sig: Rc::new(RefCell::new(None)),
                    },
                );
            });
        }

        // Bind
        {
            let map = Rc::clone(&slots_map);
            let panel = self.clone();
            factory.connect_bind(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let key = list_item.as_ptr() as usize;
                let map_ref = map.borrow();
                let Some(slots) = map_ref.get(&key) else {
                    return;
                };

                let (tree_row_opt, node_opt) = if is_tree {
                    let row = list_item
                        .item()
                        .and_then(|it| it.downcast::<gtk::TreeListRow>().ok());
                    let node = row
                        .as_ref()
                        .and_then(|r| r.item())
                        .and_then(|it| it.downcast::<FileTreeNode>().ok());
                    (row, node)
                } else {
                    let node = list_item
                        .item()
                        .and_then(|it| it.downcast::<FileTreeNode>().ok());
                    (None, node)
                };

                let Some(node) = node_opt else {
                    return;
                };
                *slots.bound_node.borrow_mut() = Some(node.clone());
                let data = node.data();

                let is_expanded = tree_row_opt.as_ref().is_some_and(|r| r.is_expanded());
                if let Some(exp) = &slots.expander {
                    exp.set_list_row(tree_row_opt.as_ref());
                    exp.set_hide_expander(!data.is_dir);
                }

                slots.icon.set_icon_name(Some(icon_name_for_path(
                    &data.path,
                    data.is_dir,
                    is_expanded,
                    data.is_additional_root,
                )));
                slots.name_lbl.set_label(&data.name);
                slots
                    .name_lbl
                    .set_tooltip_text(Some(&data.path.display().to_string()));
                if data.is_root_section {
                    slots.name_lbl.add_css_class("heading");
                } else {
                    slots.name_lbl.remove_css_class("heading");
                }

                if let Some(sub) = &data.subtitle {
                    slots.sub_lbl.set_label(sub);
                    slots.sub_lbl.set_visible(true);
                } else {
                    slots.sub_lbl.set_visible(false);
                }

                apply_row_git_visuals(
                    &slots.name_lbl,
                    &slots.badge_lbl,
                    data.git_badge,
                    data.is_hidden || data.is_ignored,
                );

                // Subscribe to live in-place Git badge updates
                {
                    let name_c = slots.name_lbl.clone();
                    let badge_c = slots.badge_lbl.clone();
                    let dimmed = data.is_hidden || data.is_ignored;
                    let sig = node.connect_local("badge-changed", false, move |vals| {
                        if let Ok(n) = vals[0].get::<FileTreeNode>() {
                            apply_row_git_visuals(&name_c, &badge_c, n.data().git_badge, dimmed);
                        }
                        None
                    });
                    *slots.badge_sig.borrow_mut() = Some((node.clone(), sig));
                }

                // Track folder expand/collapse for icon swap, expansion restore, and live FileMonitor
                if let Some(tree_row) = tree_row_opt
                    && data.is_dir
                {
                    let icon_c = slots.icon.clone();
                    let dir_path = data.path.clone();
                    let is_add_root = data.is_additional_root;
                    let p = panel.clone();
                    let sig = tree_row.connect_expanded_notify(move |r| {
                        let exp = r.is_expanded();
                        icon_c.set_icon_name(Some(icon_name_for_path(
                            &dir_path,
                            true,
                            exp,
                            is_add_root,
                        )));
                        if !p.suppress_expand_track.get() {
                            if exp {
                                p.expanded_dirs.borrow_mut().insert(dir_path.clone());
                            } else {
                                p.expanded_dirs.borrow_mut().remove(&dir_path);
                            }
                            p.sync_directory_monitors();
                        }
                    });
                    *slots.expand_sig.borrow_mut() = Some((tree_row, sig));
                }
            });
        }

        // Unbind
        {
            let map = Rc::clone(&slots_map);
            factory.connect_unbind(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let key = list_item.as_ptr() as usize;
                if let Some(slots) = map.borrow().get(&key) {
                    if let Some((node, sig)) = slots.badge_sig.borrow_mut().take() {
                        node.disconnect(sig);
                    }
                    if let Some((row, sig)) = slots.expand_sig.borrow_mut().take() {
                        row.disconnect(sig);
                    }
                    if let Some(exp) = &slots.expander {
                        exp.set_list_row(None);
                    }
                    *slots.bound_node.borrow_mut() = None;
                }
            });
        }

        // Teardown
        {
            let map = Rc::clone(&slots_map);
            factory.connect_teardown(move |_, obj| {
                if let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() {
                    let key = list_item.as_ptr() as usize;
                    map.borrow_mut().remove(&key);
                }
            });
        }

        factory
    }
}

fn apply_row_git_visuals(
    name_lbl: &gtk::Label,
    badge_lbl: &gtk::Label,
    badge: Option<FileGitBadge>,
    dimmed: bool,
) {
    for cls in ["git-status-mod", "diff-stat-add", "diff-stat-del", "tool-status-fail", "dim-label"] {
        name_lbl.remove_css_class(cls);
        badge_lbl.remove_css_class(cls);
    }

    if let Some(b) = badge {
        let cls = b.css_class();
        name_lbl.add_css_class(cls);
        badge_lbl.set_label(b.letter());
        badge_lbl.add_css_class(cls);
        badge_lbl.set_tooltip_text(Some(b.tooltip()));
        badge_lbl.set_visible(true);
    } else {
        badge_lbl.set_visible(false);
        if dimmed {
            name_lbl.add_css_class("dim-label");
        }
    }
}
