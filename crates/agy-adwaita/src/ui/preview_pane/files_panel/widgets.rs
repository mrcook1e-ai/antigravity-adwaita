use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;

use crate::i18n;

use super::super::build_empty_placeholder;
use super::super::file_tree::{GitStatusIndex, read_directory_entries};
use super::FilesPanel;
use super::node::FileTreeNode;

pub(super) struct FilesPanelHeaderWidgets {
    pub(super) hdr: gtk::Box,
    pub(super) cwd_label: gtk::Label,
    pub(super) new_file_btn: gtk::Button,
    pub(super) new_dir_btn: gtk::Button,
    pub(super) hidden_btn: gtk::ToggleButton,
    pub(super) collapse_btn: gtk::Button,
    pub(super) refresh_btn: gtk::Button,
}

pub(super) struct FilesPanelViews {
    pub(super) filter_bar: gtk::Box,
    pub(super) filter_entry: gtk::SearchEntry,
    pub(super) stack: gtk::Stack,
    pub(super) tree_root_store: gio::ListStore,
    pub(super) tree_model: gtk::TreeListModel,
    pub(super) tree_selection: gtk::SingleSelection,
    pub(super) tree_view: gtk::ListView,
    pub(super) filter_store: gio::ListStore,
    pub(super) filter_selection: gtk::SingleSelection,
    pub(super) filter_view: gtk::ListView,
}

pub(super) fn build_header_widgets() -> FilesPanelHeaderWidgets {
    // Top sub-bar (workspace folder name + quick file/folder/hidden/collapse/refresh actions)
    let hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar"])
        .build();

    let root_icon = gtk::Image::from_icon_name("agy-files-symbolic");
    root_icon.add_css_class("sidebar-nav-icon");

    let cwd_label = gtk::Label::builder()
        .label(i18n::t("preview.files.default_project"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "heading"])
        .build();

    let new_file_btn = gtk::Button::builder()
        .icon_name("agy-file-plus-symbolic")
        .tooltip_text(i18n::t("preview.files.root_new_file_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let new_dir_btn = gtk::Button::builder()
        .icon_name("agy-folder-plus-symbolic")
        .tooltip_text(i18n::t("preview.files.root_new_folder_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let hidden_btn = gtk::ToggleButton::builder()
        .icon_name("agy-eye-symbolic")
        .tooltip_text(i18n::t("preview.files.show_hidden_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let collapse_btn = gtk::Button::builder()
        .icon_name("agy-fold-symbolic")
        .tooltip_text(i18n::t("preview.files.collapse_all_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let refresh_btn = gtk::Button::builder()
        .icon_name("agy-refresh-symbolic")
        .tooltip_text(i18n::t("preview.files.refresh_tree_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    hdr.append(&root_icon);
    hdr.append(&cwd_label);
    hdr.append(&new_file_btn);
    hdr.append(&new_dir_btn);
    hdr.append(&hidden_btn);
    hdr.append(&collapse_btn);
    hdr.append(&refresh_btn);

    FilesPanelHeaderWidgets {
        hdr,
        cwd_label,
        new_file_btn,
        new_dir_btn,
        hidden_btn,
        collapse_btn,
        refresh_btn,
    }
}

pub(super) fn build_panel_views(
    git_index: &Rc<RefCell<GitStatusIndex>>,
    show_hidden: &Rc<Cell<bool>>,
) -> FilesPanelViews {
    // Quick filter bar
    let filter_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .css_classes(["files-filter-bar"])
        .build();
    let filter_entry = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("preview.files.filter_placeholder"))
        .hexpand(true)
        .css_classes(["files-filter-entry"])
        .build();
    filter_bar.append(&filter_entry);

    // Lazy `gtk::TreeListModel` backed by `gio::ListStore` of `FileTreeNode`
    let tree_root_store = gio::ListStore::new::<FileTreeNode>();
    let git_idx_for_lazy = Rc::clone(git_index);
    let hidden_for_lazy = Rc::clone(show_hidden);
    let tree_model = gtk::TreeListModel::new(
        tree_root_store.clone(),
        false,
        false,
        move |obj| {
            let node = obj.downcast_ref::<FileTreeNode>()?;
            if !node.is_dir() {
                return None;
            }
            let path = node.path();
            let entries =
                read_directory_entries(&path, &git_idx_for_lazy.borrow(), hidden_for_lazy.get());
            let child_store = gio::ListStore::new::<FileTreeNode>();
            for entry in entries {
                child_store.append(&FileTreeNode::from_entry(entry));
            }
            Some(child_store.upcast::<gio::ListModel>())
        },
    );

    let tree_selection = gtk::SingleSelection::builder()
        .model(&tree_model)
        .autoselect(false)
        .can_unselect(true)
        .build();
    let tree_view = gtk::ListView::builder()
        .model(&tree_selection)
        .single_click_activate(true)
        .css_classes(["navigation-sidebar", "files-tree-list"])
        .build();

    let tree_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&tree_view)
        .build();

    // Flat fuzzy filter `gtk::ListView` (keeps tree state & scroll position intact when filtering)
    let filter_store = gio::ListStore::new::<FileTreeNode>();
    let filter_selection = gtk::SingleSelection::builder()
        .model(&filter_store)
        .autoselect(false)
        .can_unselect(true)
        .build();
    let filter_view = gtk::ListView::builder()
        .model(&filter_selection)
        .single_click_activate(true)
        .css_classes(["navigation-sidebar", "files-tree-list"])
        .build();

    let filter_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&filter_view)
        .build();

    let empty_tree = build_empty_placeholder(
        "agy-files-symbolic",
        i18n::t("preview.files.empty_folder_title"),
        i18n::t("preview.files.empty_folder_desc"),
    );
    let empty_filter = build_empty_placeholder(
        "agy-search-symbolic",
        i18n::t("preview.files.not_found_title"),
        i18n::t("preview.files.not_found_desc"),
    );

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::None)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&tree_scroll, Some("tree"));
    stack.add_named(&filter_scroll, Some("filter"));
    stack.add_named(&empty_tree, Some("empty-tree"));
    stack.add_named(&empty_filter, Some("empty-filter"));
    stack.set_visible_child_name("empty-tree");

    FilesPanelViews {
        filter_bar,
        filter_entry,
        stack,
        tree_root_store,
        tree_model,
        tree_selection,
        tree_view,
        filter_store,
        filter_selection,
        filter_view,
    }
}

impl FilesPanel {
    pub(super) fn wire_controls(
        &self,
        hdr: &FilesPanelHeaderWidgets,
        views: &FilesPanelViews,
    ) {
        // Wire factories for both tree & flat filter ListViews
        views
            .tree_view
            .set_factory(Some(&self.build_row_factory(true)));
        views
            .filter_view
            .set_factory(Some(&self.build_row_factory(false)));

        // Activate row (click or Enter): toggle folder expand / open file in Preview tab
        {
            let p = self.clone();
            let sel = views.tree_selection.clone();
            views.tree_view.connect_activate(move |_, pos| {
                let Some(obj) = sel.item(pos) else {
                    return;
                };
                let Ok(tree_row) = obj.downcast::<gtk::TreeListRow>() else {
                    return;
                };
                let Some(node) = tree_row
                    .item()
                    .and_then(|it| it.downcast::<FileTreeNode>().ok())
                else {
                    return;
                };
                if node.is_dir() {
                    tree_row.set_expanded(!tree_row.is_expanded());
                } else {
                    p.emit_open_file(node.path());
                }
            });
        }
        {
            let p = self.clone();
            let sel = views.filter_selection.clone();
            views.filter_view.connect_activate(move |_, pos| {
                let Some(obj) = sel.item(pos) else {
                    return;
                };
                let Ok(node) = obj.downcast::<FileTreeNode>() else {
                    return;
                };
                if !node.is_dir() {
                    p.emit_open_file(node.path());
                }
            });
        }

        // Right-click on empty tree space opens root creation menu
        {
            let p = self.clone();
            let gesture = gtk::GestureClick::builder().button(3).build();
            let tv = views.tree_view.clone();
            gesture.connect_pressed(move |g, _, x, y| {
                // Only handle if no row popover intercepted it; check if click is on empty background
                if let Some(picked) = tv.pick(x, y, gtk::PickFlags::DEFAULT)
                    && picked.is::<gtk::ListView>()
                {
                    let root_dir = p.cwd.borrow().clone();
                    if root_dir.is_dir() {
                        g.set_state(gtk::EventSequenceState::Claimed);
                        p.show_background_context_menu(&tv, x, y, root_dir);
                    }
                }
            });
            views.tree_view.add_controller(gesture);
        }

        // Header button wiring
        {
            let p = self.clone();
            hdr.new_file_btn.connect_clicked(move |_| {
                let dir = p.cwd.borrow().clone();
                if dir.is_dir() {
                    p.prompt_create_entry(dir, false);
                }
            });
        }
        {
            let p = self.clone();
            hdr.new_dir_btn.connect_clicked(move |_| {
                let dir = p.cwd.borrow().clone();
                if dir.is_dir() {
                    p.prompt_create_entry(dir, true);
                }
            });
        }
        {
            let p = self.clone();
            hdr.hidden_btn.connect_toggled(move |btn| {
                let show = btn.is_active();
                btn.set_icon_name(if show {
                    "agy-eye-off-symbolic"
                } else {
                    "agy-eye-symbolic"
                });
                p.show_hidden.set(show);
                p.rebuild_tree();
                if !p.filter_entry.text().trim().is_empty() {
                    p.rebuild_filter_results();
                }
            });
        }
        {
            let p = self.clone();
            hdr.collapse_btn.connect_clicked(move |_| {
                p.collapse_all_folders();
            });
        }
        {
            let p = self.clone();
            hdr.refresh_btn.connect_clicked(move |_| {
                p.rebuild_tree();
                if !p.filter_entry.text().trim().is_empty() {
                    p.rebuild_filter_results();
                }
                p.emit_fs_changed(true);
            });
        }

        // Quick filter wiring (live fuzzy filter + Enter opens first hit + Esc clears filter)
        {
            let p = self.clone();
            self.filter_entry.connect_search_changed(move |_| {
                p.rebuild_filter_results();
            });
        }
        {
            let p = self.clone();
            self.filter_entry.connect_activate(move |_| {
                if let Some(obj) = p.filter_store.item(0)
                    && let Ok(node) = obj.downcast::<FileTreeNode>()
                    && !node.is_dir()
                {
                    p.emit_open_file(node.path());
                }
            });
        }
        {
            let entry = self.filter_entry.clone();
            self.filter_entry.connect_stop_search(move |_| {
                if !entry.text().is_empty() {
                    entry.set_text("");
                }
            });
        }
    }
}
