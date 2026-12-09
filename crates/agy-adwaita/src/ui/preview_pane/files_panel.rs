use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use gtk4 as gtk;
use gtk::glib::subclass::Signal;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{GitRepoInfo, folder_display_name, normalize_dir_path};

use super::build_empty_placeholder;
use super::file_tree::{
    FileEntryMeta, FileGitBadge, GitStatusIndex, WorkspaceRoot, filter_workspace_files,
    icon_name_for_path, read_directory_entries, relative_display_path, resolve_workspace_roots,
    validate_and_resolve_new_entry, validate_and_resolve_rename,
};

const MAX_FILE_MONITORS: usize = 64;
const MONITOR_DEBOUNCE_MS: u64 = 260;
const FILTER_RESULT_LIMIT: usize = 120;

// ---------------------------------------------------------------------------
// Custom GObject node stored inside `gio::ListStore` / `gtk::TreeListModel`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct FileNodeData {
    path: PathBuf,
    name: String,
    subtitle: Option<String>,
    is_dir: bool,
    is_root_section: bool,
    is_additional_root: bool,
    is_hidden: bool,
    is_ignored: bool,
    git_badge: Option<FileGitBadge>,
}

mod node_imp {
    use super::*;

    #[derive(Default)]
    pub struct FileTreeNode {
        pub(super) data: RefCell<FileNodeData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileTreeNode {
        const NAME: &'static str = "AgyFileTreeNode";
        type Type = super::FileTreeNode;
        type ParentType = glib::Object;
    }

    impl ObjectImpl for FileTreeNode {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![Signal::builder("badge-changed").build()])
        }
    }
}

glib::wrapper! {
    pub struct FileTreeNode(ObjectSubclass<node_imp::FileTreeNode>);
}

impl FileTreeNode {
    fn new(data: FileNodeData) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().data.borrow_mut() = data;
        obj
    }

    fn from_entry(entry: FileEntryMeta) -> Self {
        Self::new(FileNodeData {
            path: entry.path,
            name: entry.name,
            subtitle: None,
            is_dir: entry.is_dir,
            is_root_section: false,
            is_additional_root: false,
            is_hidden: entry.is_hidden,
            is_ignored: entry.is_ignored,
            git_badge: entry.git_badge,
        })
    }

    fn from_root(root: &WorkspaceRoot, git_badge: Option<FileGitBadge>) -> Self {
        Self::new(FileNodeData {
            path: root.path.clone(),
            name: root.label.clone(),
            subtitle: root.is_additional.then(|| "доп.".to_string()),
            is_dir: true,
            is_root_section: true,
            is_additional_root: root.is_additional,
            is_hidden: false,
            is_ignored: false,
            git_badge,
        })
    }

    fn data(&self) -> FileNodeData {
        self.imp().data.borrow().clone()
    }

    fn path(&self) -> PathBuf {
        self.imp().data.borrow().path.clone()
    }

    fn is_dir(&self) -> bool {
        self.imp().data.borrow().is_dir
    }

    fn set_git_badge(&self, badge: Option<FileGitBadge>) -> bool {
        let changed = {
            let mut d = self.imp().data.borrow_mut();
            if d.git_badge == badge {
                false
            } else {
                d.git_badge = badge;
                true
            }
        };
        if changed {
            self.emit_by_name::<()>("badge-changed", &[]);
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// Per-row recycled widget slots for `gtk::SignalListItemFactory`
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Project File Explorer controller & widgets
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub(super) struct FilesPanel {
    pub root: gtk::Box,
    cwd_label: gtk::Label,
    filter_entry: gtk::SearchEntry,
    hidden_btn: gtk::ToggleButton,
    stack: gtk::Stack,
    tree_root_store: gio::ListStore,
    tree_model: gtk::TreeListModel,
    filter_store: gio::ListStore,
    cwd: Rc<RefCell<PathBuf>>,
    additional_dirs: Rc<RefCell<Vec<String>>>,
    roots: Rc<RefCell<Vec<WorkspaceRoot>>>,
    workspace_files: Rc<RefCell<Vec<String>>>,
    git_index: Rc<RefCell<GitStatusIndex>>,
    show_hidden: Rc<Cell<bool>>,
    expanded_dirs: Rc<RefCell<HashSet<PathBuf>>>,
    suppress_expand_track: Rc<Cell<bool>>,
    monitors: Rc<RefCell<HashMap<PathBuf, gio::FileMonitor>>>,
    monitor_debounce_timer: Rc<RefCell<Option<glib::SourceId>>>,
    pending_structural_refresh: Rc<Cell<bool>>,
    pending_git_refresh: Rc<Cell<bool>>,
    active_popover: Rc<RefCell<Option<gtk::Popover>>>,
    on_toast: Rc<dyn Fn(&str)>,
    on_open_external: Rc<dyn Fn(PathBuf)>,
    on_open_workspace_file: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    on_mention_path: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>>,
    on_fs_changed: Rc<RefCell<Option<Box<dyn Fn(bool)>>>>,
}

impl FilesPanel {
    pub fn new(on_toast: Rc<dyn Fn(&str)>, on_open_external: Rc<dyn Fn(PathBuf)>) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();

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
            .label("Проект")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();

        let new_file_btn = gtk::Button::builder()
            .icon_name("document-new-symbolic")
            .tooltip_text("Новый файл в корне проекта")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        let new_dir_btn = gtk::Button::builder()
            .icon_name("folder-new-symbolic")
            .tooltip_text("Новая папка в корне проекта")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        let hidden_btn = gtk::ToggleButton::builder()
            .icon_name("view-reveal-symbolic")
            .tooltip_text("Показать скрытые и игнорируемые (.gitignore) файлы")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        let collapse_btn = gtk::Button::builder()
            .icon_name("view-restore-symbolic")
            .tooltip_text("Свернуть все папки")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        let refresh_btn = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Обновить дерево файлов")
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

        // Quick filter bar
        let filter_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .css_classes(["files-filter-bar"])
            .build();
        let filter_entry = gtk::SearchEntry::builder()
            .placeholder_text("Фильтр файлов…")
            .hexpand(true)
            .css_classes(["files-filter-entry"])
            .build();
        filter_bar.append(&filter_entry);

        // Shared reactive state
        let cwd = Rc::new(RefCell::new(PathBuf::new()));
        let additional_dirs = Rc::new(RefCell::new(Vec::new()));
        let roots = Rc::new(RefCell::new(Vec::new()));
        let workspace_files = Rc::new(RefCell::new(Vec::new()));
        let git_index = Rc::new(RefCell::new(GitStatusIndex::default()));
        let show_hidden = Rc::new(Cell::new(false));
        let expanded_dirs = Rc::new(RefCell::new(HashSet::new()));
        let suppress_expand_track = Rc::new(Cell::new(false));
        let monitors = Rc::new(RefCell::new(HashMap::new()));
        let monitor_debounce_timer = Rc::new(RefCell::new(None));
        let pending_structural_refresh = Rc::new(Cell::new(false));
        let pending_git_refresh = Rc::new(Cell::new(false));
        let active_popover: Rc<RefCell<Option<gtk::Popover>>> = Rc::new(RefCell::new(None));
        let on_open_workspace_file: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>> =
            Rc::new(RefCell::new(None));
        let on_mention_path: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>> =
            Rc::new(RefCell::new(None));
        let on_fs_changed: Rc<RefCell<Option<Box<dyn Fn(bool)>>>> = Rc::new(RefCell::new(None));

        // Lazy `gtk::TreeListModel` backed by `gio::ListStore` of `FileTreeNode`
        let tree_root_store = gio::ListStore::new::<FileTreeNode>();
        let git_idx_for_lazy = Rc::clone(&git_index);
        let hidden_for_lazy = Rc::clone(&show_hidden);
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
            "Папка пуста",
            "Создайте файл или папку кнопками выше, либо включите показ скрытых файлов.",
        );
        let empty_filter = build_empty_placeholder(
            "system-search-symbolic",
            "Файлы не найдены",
            "Попробуйте другой запрос или включите показ скрытых файлов.",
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

        root.append(&hdr);
        root.append(&filter_bar);
        root.append(&stack);

        let panel = Self {
            root,
            cwd_label,
            filter_entry,
            hidden_btn,
            stack,
            tree_root_store,
            tree_model,
            filter_store,
            cwd,
            additional_dirs,
            roots,
            workspace_files,
            git_index,
            show_hidden,
            expanded_dirs,
            suppress_expand_track,
            monitors,
            monitor_debounce_timer,
            pending_structural_refresh,
            pending_git_refresh,
            active_popover,
            on_toast,
            on_open_external,
            on_open_workspace_file,
            on_mention_path,
            on_fs_changed,
        };

        // Wire factories for both tree & flat filter ListViews
        tree_view.set_factory(Some(&panel.build_row_factory(true)));
        filter_view.set_factory(Some(&panel.build_row_factory(false)));

        // Activate row (click or Enter): toggle folder expand / open file in Preview tab
        {
            let p = panel.clone();
            let sel = tree_selection.clone();
            tree_view.connect_activate(move |_, pos| {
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
            let p = panel.clone();
            let sel = filter_selection.clone();
            filter_view.connect_activate(move |_, pos| {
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
            let p = panel.clone();
            let gesture = gtk::GestureClick::builder().button(3).build();
            let tv = tree_view.clone();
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
            tree_view.add_controller(gesture);
        }

        // Header button wiring
        {
            let p = panel.clone();
            new_file_btn.connect_clicked(move |_| {
                let dir = p.cwd.borrow().clone();
                if dir.is_dir() {
                    p.prompt_create_entry(dir, false);
                }
            });
        }
        {
            let p = panel.clone();
            new_dir_btn.connect_clicked(move |_| {
                let dir = p.cwd.borrow().clone();
                if dir.is_dir() {
                    p.prompt_create_entry(dir, true);
                }
            });
        }
        {
            let p = panel.clone();
            panel.hidden_btn.connect_toggled(move |btn| {
                let show = btn.is_active();
                btn.set_icon_name(if show {
                    "view-conceal-symbolic"
                } else {
                    "view-reveal-symbolic"
                });
                p.show_hidden.set(show);
                p.rebuild_tree();
                if !p.filter_entry.text().trim().is_empty() {
                    p.rebuild_filter_results();
                }
            });
        }
        {
            let p = panel.clone();
            collapse_btn.connect_clicked(move |_| {
                p.collapse_all_folders();
            });
        }
        {
            let p = panel.clone();
            refresh_btn.connect_clicked(move |_| {
                p.rebuild_tree();
                if !p.filter_entry.text().trim().is_empty() {
                    p.rebuild_filter_results();
                }
                p.emit_fs_changed(true);
            });
        }

        // Quick filter wiring (live fuzzy filter + Enter opens first hit + Esc clears filter)
        {
            let p = panel.clone();
            panel.filter_entry.connect_search_changed(move |_| {
                p.rebuild_filter_results();
            });
        }
        {
            let p = panel.clone();
            panel.filter_entry.connect_activate(move |_| {
                if let Some(obj) = p.filter_store.item(0)
                    && let Ok(node) = obj.downcast::<FileTreeNode>()
                    && !node.is_dir()
                {
                    p.emit_open_file(node.path());
                }
            });
        }
        {
            let entry = panel.filter_entry.clone();
            panel.filter_entry.connect_stop_search(move |_| {
                if !entry.text().is_empty() {
                    entry.set_text("");
                }
            });
        }

        panel
    }

    pub fn connect_open_workspace_file<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        *self.on_open_workspace_file.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_mention_path<F: Fn(PathBuf) + 'static>(&self, cb: F) {
        *self.on_mention_path.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_fs_changed<F: Fn(bool) + 'static>(&self, cb: F) {
        *self.on_fs_changed.borrow_mut() = Some(Box::new(cb));
    }

    pub fn focus_filter(&self) {
        let entry = self.filter_entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
        });
    }

    pub fn set_workspace(&self, cwd: &Path, additional_dirs: &[String]) {
        let norm = normalize_dir_path(cwd);
        let cwd_changed = *self.cwd.borrow() != norm;
        let extra_changed = *self.additional_dirs.borrow() != additional_dirs;
        if !cwd_changed && !extra_changed && self.tree_root_store.n_items() > 0 {
            return;
        }

        if cwd_changed {
            self.expanded_dirs.borrow_mut().clear();
            self.clear_all_monitors();
            self.workspace_files.borrow_mut().clear();
            if !self.filter_entry.text().is_empty() {
                self.filter_entry.set_text("");
            }
        }

        *self.cwd.borrow_mut() = norm.clone();
        *self.additional_dirs.borrow_mut() = additional_dirs.to_vec();
        self.cwd_label.set_label(&folder_display_name(&norm));
        self.cwd_label
            .set_tooltip_text(Some(&norm.display().to_string()));

        let resolved = resolve_workspace_roots(&norm, additional_dirs);
        if resolved.len() > 1 {
            // Auto-expand the primary workspace root in multi-root mode
            self.expanded_dirs.borrow_mut().insert(norm);
        }
        *self.roots.borrow_mut() = resolved;

        self.rebuild_tree();
        if !self.filter_entry.text().trim().is_empty() {
            self.rebuild_filter_results();
        }
    }

    pub fn set_additional_dirs(&self, additional_dirs: &[String]) {
        let cwd = self.cwd.borrow().clone();
        if cwd.as_os_str().is_empty() {
            return;
        }
        self.set_workspace(&cwd, additional_dirs);
    }

    pub fn set_workspace_files(&self, files: &[String]) {
        *self.workspace_files.borrow_mut() = files.to_vec();
        if !self.filter_entry.text().trim().is_empty() {
            self.rebuild_filter_results();
        }
    }

    pub fn set_git_info(&self, info: Option<&GitRepoInfo>) {
        let next_idx = GitStatusIndex::from_git_info(info);
        let same_ignored = self.git_index.borrow().ignored_set_matches(&next_idx);
        *self.git_index.borrow_mut() = next_idx;

        if !same_ignored && !self.show_hidden.get() {
            // `.gitignore` rules or repository root changed -> rebuild tree preserving expanded dirs
            self.rebuild_tree();
        } else {
            // Fast in-place badge update across all live nodes (zero flicker, zero scroll jump)
            self.refresh_live_badges();
        }

        if !self.filter_entry.text().trim().is_empty() {
            self.rebuild_filter_results();
        }
    }

    fn refresh_live_badges(&self) {
        let idx = self.git_index.borrow();
        let n = self.tree_model.n_items();
        for i in 0..n {
            if let Some(obj) = self.tree_model.item(i)
                && let Ok(row) = obj.downcast::<gtk::TreeListRow>()
                && let Some(node) = row.item().and_then(|it| it.downcast::<FileTreeNode>().ok())
            {
                let badge = idx.badge_for(&node.path(), node.is_dir());
                node.set_git_badge(badge);
            }
        }
        let fn_n = self.filter_store.n_items();
        for i in 0..fn_n {
            if let Some(obj) = self.filter_store.item(i)
                && let Ok(node) = obj.downcast::<FileTreeNode>()
            {
                let badge = idx.badge_for(&node.path(), node.is_dir());
                node.set_git_badge(badge);
            }
        }
    }

    fn collapse_all_folders(&self) {
        self.suppress_expand_track.set(true);
        let n = self.tree_model.n_items();
        // Collapse in reverse order so nested rows collapse cleanly
        for i in (0..n).rev() {
            if let Some(obj) = self.tree_model.item(i)
                && let Ok(row) = obj.downcast::<gtk::TreeListRow>()
                && row.is_expanded()
            {
                row.set_expanded(false);
            }
        }
        self.suppress_expand_track.set(false);
        self.expanded_dirs.borrow_mut().clear();
        self.sync_directory_monitors();
    }

    fn rebuild_tree(&self) {
        let roots = self.roots.borrow().clone();
        if roots.is_empty() || !roots[0].path.is_dir() {
            self.tree_root_store.remove_all();
            self.sync_visible_stack_page();
            return;
        }

        // Prune deleted directories from saved expansion set
        self.expanded_dirs.borrow_mut().retain(|p| p.is_dir());

        self.suppress_expand_track.set(true);
        self.tree_root_store.remove_all();

        let git_idx = self.git_index.borrow();
        if roots.len() == 1 {
            let entries = read_directory_entries(&roots[0].path, &git_idx, self.show_hidden.get());
            for entry in entries {
                self.tree_root_store
                    .append(&FileTreeNode::from_entry(entry));
            }
        } else {
            for r in &roots {
                let badge = git_idx.badge_for(&r.path, true);
                self.tree_root_store
                    .append(&FileTreeNode::from_root(r, badge));
            }
        }
        drop(git_idx);

        // Re-expand previously opened folders in a single top-down pass
        let expanded_snapshot = self.expanded_dirs.borrow().clone();
        if !expanded_snapshot.is_empty() {
            let mut idx = 0u32;
            while idx < self.tree_model.n_items() {
                if let Some(obj) = self.tree_model.item(idx)
                    && let Ok(row) = obj.downcast::<gtk::TreeListRow>()
                    && let Some(node) = row
                        .item()
                        .and_then(|it| it.downcast::<FileTreeNode>().ok())
                    && node.is_dir()
                    && expanded_snapshot.contains(&node.path())
                    && !row.is_expanded()
                {
                    row.set_expanded(true);
                }
                idx += 1;
            }
        }
        self.suppress_expand_track.set(false);

        self.sync_directory_monitors();
        self.sync_visible_stack_page();
    }

    fn rebuild_filter_results(&self) {
        let query = self.filter_entry.text().to_string();
        if query.trim().is_empty() {
            self.filter_store.remove_all();
            self.sync_visible_stack_page();
            return;
        }

        let cwd = self.cwd.borrow().clone();
        let files = self.workspace_files.borrow().clone();
        let roots = self.roots.borrow().clone();
        let git_idx = self.git_index.borrow();
        let matches = filter_workspace_files(
            &query,
            &cwd,
            &files,
            &roots,
            &git_idx,
            self.show_hidden.get(),
            FILTER_RESULT_LIMIT,
        );
        drop(git_idx);

        self.filter_store.remove_all();
        for m in matches {
            self.filter_store.append(&FileTreeNode::new(FileNodeData {
                path: m.path,
                name: m.name,
                subtitle: (!m.subtitle.is_empty()).then_some(m.subtitle),
                is_dir: false,
                is_root_section: false,
                is_additional_root: false,
                is_hidden: false,
                is_ignored: false,
                git_badge: m.git_badge,
            }));
        }
        self.sync_visible_stack_page();
    }

    fn sync_visible_stack_page(&self) {
        if !self.filter_entry.text().trim().is_empty() {
            let page = if self.filter_store.n_items() > 0 {
                "filter"
            } else {
                "empty-filter"
            };
            self.stack.set_visible_child_name(page);
        } else {
            let page = if self.tree_root_store.n_items() > 0 {
                "tree"
            } else {
                "empty-tree"
            };
            self.stack.set_visible_child_name(page);
        }
    }

    // -----------------------------------------------------------------------
    // Live `gio::FileMonitor` with debounce (watches roots + expanded dirs)
    // -----------------------------------------------------------------------

    fn clear_all_monitors(&self) {
        if let Some(src) = self.monitor_debounce_timer.borrow_mut().take() {
            src.remove();
        }
        let mut map = self.monitors.borrow_mut();
        for (_, mon) in map.drain() {
            mon.cancel();
        }
    }

    fn sync_directory_monitors(&self) {
        let mut desired: Vec<PathBuf> = self
            .roots
            .borrow()
            .iter()
            .map(|r| r.path.clone())
            .filter(|p| p.is_dir())
            .collect();
        for dir in self.expanded_dirs.borrow().iter() {
            if desired.len() >= MAX_FILE_MONITORS {
                break;
            }
            if dir.is_dir() && !desired.contains(dir) {
                desired.push(dir.clone());
            }
        }
        let desired_set: HashSet<PathBuf> = desired.iter().cloned().collect();

        // Cancel monitors for collapsed or removed directories
        {
            let mut map = self.monitors.borrow_mut();
            let stale: Vec<PathBuf> = map
                .keys()
                .filter(|k| !desired_set.contains(*k))
                .cloned()
                .collect();
            for key in stale {
                if let Some(mon) = map.remove(&key) {
                    mon.cancel();
                }
            }
        }

        // Attach monitors for newly visible directories
        for dir in desired {
            if self.monitors.borrow().contains_key(&dir) {
                continue;
            }
            let file = gio::File::for_path(&dir);
            let Ok(monitor) =
                file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            else {
                continue;
            };
            let p = self.clone();
            monitor.connect_changed(move |_mon, changed_file, _other, event| {
                p.handle_file_monitor_event(changed_file, event);
            });
            self.monitors.borrow_mut().insert(dir, monitor);
        }
    }

    fn handle_file_monitor_event(&self, file: &gio::File, event: gio::FileMonitorEvent) {
        let is_structural = matches!(
            event,
            gio::FileMonitorEvent::Created
                | gio::FileMonitorEvent::Deleted
                | gio::FileMonitorEvent::MovedIn
                | gio::FileMonitorEvent::MovedOut
                | gio::FileMonitorEvent::Renamed
                | gio::FileMonitorEvent::Unmounted
        );
        let is_content_change = matches!(event, gio::FileMonitorEvent::Changed);
        if !is_structural && !is_content_change {
            return;
        }

        if let Some(path) = file.path() {
            // Skip `.git` internals (index.lock, refs, objects)
            if path.components().any(|c| c.as_os_str() == ".git") {
                return;
            }
            // Skip `.gitignore`-ignored build output (e.g. `target/`, `node_modules/`)
            if !self.show_hidden.get() && self.git_index.borrow().is_ignored(&path) {
                return;
            }
        }

        if is_structural {
            self.pending_structural_refresh.set(true);
        }
        self.pending_git_refresh.set(true);
        self.schedule_monitor_flush();
    }

    fn schedule_monitor_flush(&self) {
        if let Some(src) = self.monitor_debounce_timer.borrow_mut().take() {
            src.remove();
        }
        let p = self.clone();
        let src = glib::timeout_add_local_once(Duration::from_millis(MONITOR_DEBOUNCE_MS), move || {
            *p.monitor_debounce_timer.borrow_mut() = None;
            let structural = p.pending_structural_refresh.replace(false);
            let git_dirty = p.pending_git_refresh.replace(false);
            if structural {
                p.rebuild_tree();
                if !p.filter_entry.text().trim().is_empty() {
                    p.rebuild_filter_results();
                }
            }
            if structural || git_dirty {
                p.emit_fs_changed(structural);
            }
        });
        *self.monitor_debounce_timer.borrow_mut() = Some(src);
    }

    // -----------------------------------------------------------------------
    // `SignalListItemFactory` shared by TreeView and FilterView
    // -----------------------------------------------------------------------

    fn build_row_factory(&self, is_tree: bool) -> gtk::SignalListItemFactory {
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
                    .icon_name("text-x-generic-symbolic")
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
                    .tooltip_text("Добавить в контекст чата (@)")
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

    // -----------------------------------------------------------------------
    // Context menus (node + background)
    // -----------------------------------------------------------------------

    fn present_popover_at(&self, anchor: &impl IsA<gtk::Widget>, x: f64, y: f64, content: gtk::Box) {
        if let Some(prev) = self.active_popover.borrow_mut().take() {
            prev.unparent();
        }
        let popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&content)
            .build();
        popover.set_parent(anchor);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

        let slot = Rc::clone(&self.active_popover);
        popover.connect_closed(move |pop| {
            if slot.borrow().as_ref() == Some(pop) {
                *slot.borrow_mut() = None;
            }
            pop.unparent();
        });
        *self.active_popover.borrow_mut() = Some(popover.clone());
        popover.popup();
    }

    fn show_background_context_menu(
        &self,
        anchor: &impl IsA<gtk::Widget>,
        x: f64,
        y: f64,
        root_dir: PathBuf,
    ) {
        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();

        let new_file_btn = make_ctx_menu_button("document-new-symbolic", "Новый файл…", false);
        let new_dir_btn = make_ctx_menu_button("folder-new-symbolic", "Новая папка…", false);
        let refresh_btn = make_ctx_menu_button("view-refresh-symbolic", "Обновить дерево", false);

        {
            let p = self.clone();
            let dir = root_dir.clone();
            new_file_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), false);
            });
        }
        {
            let p = self.clone();
            let dir = root_dir.clone();
            new_dir_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), true);
            });
        }
        {
            let p = self.clone();
            refresh_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.rebuild_tree();
                p.emit_fs_changed(true);
            });
        }

        menu_box.append(&new_file_btn);
        menu_box.append(&new_dir_btn);
        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        menu_box.append(&refresh_btn);

        self.present_popover_at(anchor, x, y, menu_box);
    }

    fn show_node_context_menu(
        &self,
        anchor: &impl IsA<gtk::Widget>,
        x: f64,
        y: f64,
        data: FileNodeData,
    ) {
        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();

        if !data.is_dir {
            let open_btn =
                make_ctx_menu_button("agy-preview-symbolic", "Открыть во вкладке", false);
            let p = self.clone();
            let path = data.path.clone();
            open_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.emit_open_file(path.clone());
            });
            menu_box.append(&open_btn);
        }

        {
            let mention_btn =
                make_ctx_menu_button("insert-text-symbolic", "Добавить @ в чат", false);
            let p = self.clone();
            let path = data.path.clone();
            mention_btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.emit_mention_path(path.clone());
            });
            menu_box.append(&mention_btn);
        }

        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let create_parent = if data.is_dir {
            data.path.clone()
        } else {
            data.path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.cwd.borrow().clone())
        };
        {
            let new_file_lbl = if data.is_dir {
                "Новый файл…"
            } else {
                "Новый файл рядом…"
            };
            let btn = make_ctx_menu_button("document-new-symbolic", new_file_lbl, false);
            let p = self.clone();
            let dir = create_parent.clone();
            btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), false);
            });
            menu_box.append(&btn);
        }
        {
            let new_dir_lbl = if data.is_dir {
                "Новая папка…"
            } else {
                "Новая папка рядом…"
            };
            let btn = make_ctx_menu_button("folder-new-symbolic", new_dir_lbl, false);
            let p = self.clone();
            let dir = create_parent;
            btn.connect_clicked(move |_| {
                p.close_active_popover();
                p.prompt_create_entry(dir.clone(), true);
            });
            menu_box.append(&btn);
        }

        if !data.is_root_section {
            let rename_btn =
                make_ctx_menu_button("document-edit-symbolic", "Переименовать…", false);
            {
                let p = self.clone();
                let path = data.path.clone();
                let is_dir = data.is_dir;
                rename_btn.connect_clicked(move |_| {
                    p.close_active_popover();
                    p.prompt_rename_entry(path.clone(), is_dir);
                });
            }
            menu_box.append(&rename_btn);

            let del_lbl = if data.is_dir {
                "Удалить папку…"
            } else {
                "Удалить файл…"
            };
            let del_btn = make_ctx_menu_button("edit-delete-symbolic", del_lbl, true);
            {
                let p = self.clone();
                let path = data.path.clone();
                let is_dir = data.is_dir;
                del_btn.connect_clicked(move |_| {
                    p.close_active_popover();
                    p.prompt_delete_entry(path.clone(), is_dir);
                });
            }
            menu_box.append(&del_btn);
        }

        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        {
            let copy_rel_btn =
                make_ctx_menu_button("edit-copy-symbolic", "Копировать относительный путь", false);
            let p = self.clone();
            let path = data.path.clone();
            copy_rel_btn.connect_clicked(move |_| {
                p.close_active_popover();
                let rel = relative_display_path(&path, &p.cwd.borrow(), &p.roots.borrow());
                copy_to_clipboard(&rel);
                (p.on_toast)("Относительный путь скопирован");
            });
            menu_box.append(&copy_rel_btn);
        }
        {
            let copy_abs_btn =
                make_ctx_menu_button("edit-copy-symbolic", "Копировать полный путь", false);
            let p = self.clone();
            let path = data.path.clone();
            copy_abs_btn.connect_clicked(move |_| {
                p.close_active_popover();
                copy_to_clipboard(&path.display().to_string());
                (p.on_toast)("Полный путь скопирован");
            });
            menu_box.append(&copy_abs_btn);
        }
        {
            let ext_btn =
                make_ctx_menu_button("document-open-symbolic", "Открыть в системе", false);
            let p = self.clone();
            let path = data.path;
            ext_btn.connect_clicked(move |_| {
                p.close_active_popover();
                (p.on_open_external)(path.clone());
            });
            menu_box.append(&ext_btn);
        }

        self.present_popover_at(anchor, x, y, menu_box);
    }

    fn close_active_popover(&self) {
        if let Some(pop) = self.active_popover.borrow().clone() {
            pop.popdown();
        }
    }

    // -----------------------------------------------------------------------
    // File & Folder CRUD dialogs (`adw::AlertDialog`)
    // -----------------------------------------------------------------------

    fn parent_window(&self) -> Option<gtk::Window> {
        self.root.root().and_downcast::<gtk::Window>()
    }

    fn prompt_create_entry(&self, parent_dir: PathBuf, is_dir: bool) {
        let Some(win) = self.parent_window() else {
            return;
        };
        let rel_parent = relative_display_path(&parent_dir, &self.cwd.borrow(), &self.roots.borrow());
        let heading = if is_dir {
            "Новая папка"
        } else {
            "Новый файл"
        };
        let body = format!("Расположение: {rel_parent}");
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("create", "Создать");
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");

        let entry = gtk::Entry::builder()
            .placeholder_text(if is_dir {
                "например: components/modals"
            } else {
                "например: utils.rs"
            })
            .activates_default(true)
            .margin_top(6)
            .build();
        let entry_focus = entry.clone();
        dialog.set_extra_child(Some(&entry));

        let p = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp != "create" {
                return;
            }
            let raw = entry.text().to_string();
            let target = match validate_and_resolve_new_entry(&parent_dir, &raw) {
                Ok(t) => t,
                Err(msg) => {
                    (p.on_toast)(&msg);
                    return;
                }
            };

            let res = if is_dir {
                std::fs::create_dir_all(&target)
            } else {
                if let Some(par) = target.parent()
                    && let Err(e) = std::fs::create_dir_all(par)
                {
                    (p.on_toast)(&format!("Ошибка создания папки: {e}"));
                    return;
                }
                std::fs::File::create_new(&target).map(|_| ())
            };

            match res {
                Ok(()) => {
                    // Expand ancestor chain so the newly created entry is immediately visible
                    let mut anc = target.parent();
                    while let Some(d) = anc {
                        if d == parent_dir {
                            p.expanded_dirs.borrow_mut().insert(d.to_path_buf());
                            break;
                        }
                        p.expanded_dirs.borrow_mut().insert(d.to_path_buf());
                        anc = d.parent();
                    }
                    p.rebuild_tree();
                    p.emit_fs_changed(true);
                    if !is_dir {
                        p.emit_open_file(target);
                    } else {
                        (p.on_toast)("Папка создана");
                    }
                }
                Err(err) => {
                    (p.on_toast)(&format!("Не удалось создать: {err}"));
                }
            }
        });

        glib::idle_add_local_once(move || {
            entry_focus.grab_focus();
        });
        dialog.present(Some(&win));
    }

    fn prompt_rename_entry(&self, old_path: PathBuf, is_dir: bool) {
        let Some(win) = self.parent_window() else {
            return;
        };
        let current_name = folder_display_name(&old_path);
        let dialog = adw::AlertDialog::builder()
            .heading(if is_dir {
                "Переименовать папку"
            } else {
                "Переименовать файл"
            })
            .body(&format!("Текущее имя: {current_name}"))
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("rename", "Переименовать");
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("rename"));
        dialog.set_close_response("cancel");

        let entry = gtk::Entry::builder()
            .text(&current_name)
            .activates_default(true)
            .margin_top(6)
            .build();
        let entry_focus = entry.clone();
        dialog.set_extra_child(Some(&entry));

        let p = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp != "rename" {
                return;
            }
            let raw = entry.text().to_string();
            let target = match validate_and_resolve_rename(&old_path, &raw) {
                Ok(t) => t,
                Err(msg) => {
                    (p.on_toast)(&msg);
                    return;
                }
            };
            match std::fs::rename(&old_path, &target) {
                Ok(()) => {
                    // Remap expanded paths under renamed directory
                    if is_dir {
                        let mut exp = p.expanded_dirs.borrow_mut();
                        let updated: HashSet<PathBuf> = exp
                            .drain()
                            .map(|d| {
                                if let Ok(tail) = d.strip_prefix(&old_path) {
                                    target.join(tail)
                                } else {
                                    d
                                }
                            })
                            .collect();
                        *exp = updated;
                    }
                    p.rebuild_tree();
                    p.emit_fs_changed(true);
                    (p.on_toast)("Переименовано");
                }
                Err(err) => {
                    (p.on_toast)(&format!("Ошибка переименования: {err}"));
                }
            }
        });

        let select_end = if !is_dir {
            current_name
                .rfind('.')
                .filter(|&dot| dot > 0)
                .map(|dot| current_name[..dot].chars().count() as i32)
                .unwrap_or(-1)
        } else {
            -1
        };
        glib::idle_add_local_once(move || {
            entry_focus.grab_focus();
            entry_focus.select_region(0, select_end);
        });
        dialog.present(Some(&win));
    }

    fn prompt_delete_entry(&self, target: PathBuf, is_dir: bool) {
        let Some(win) = self.parent_window() else {
            return;
        };
        let rel = relative_display_path(&target, &self.cwd.borrow(), &self.roots.borrow());
        let heading = if is_dir {
            "Удалить папку?"
        } else {
            "Удалить файл?"
        };
        let body = if is_dir {
            format!("Папка «{rel}» и всё её содержимое будут перемещены в корзину (или удалены).")
        } else {
            format!("Файл «{rel}» будет перемещён в корзину (или удалён).")
        };

        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .build();
        dialog.add_response("cancel", "Отмена");
        dialog.add_response("delete", "Удалить");
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let p = self.clone();
        dialog.connect_response(None, move |_, resp| {
            if resp != "delete" {
                return;
            }
            let gfile = gio::File::for_path(&target);
            let res = match gfile.trash(gio::Cancellable::NONE) {
                Ok(()) => Ok("Перемещено в корзину"),
                Err(_) => {
                    let fs_res = if is_dir {
                        std::fs::remove_dir_all(&target)
                    } else {
                        std::fs::remove_file(&target)
                    };
                    fs_res.map(|()| "Удалено с диска").map_err(|e| e.to_string())
                }
            };
            match res {
                Ok(msg) => {
                    p.expanded_dirs
                        .borrow_mut()
                        .retain(|d| !d.starts_with(&target));
                    p.rebuild_tree();
                    if !p.filter_entry.text().trim().is_empty() {
                        p.rebuild_filter_results();
                    }
                    p.emit_fs_changed(true);
                    (p.on_toast)(msg);
                }
                Err(err) => {
                    (p.on_toast)(&format!("Не удалось удалить: {err}"));
                }
            }
        });
        dialog.present(Some(&win));
    }

    // -----------------------------------------------------------------------
    // Callback dispatch helpers
    // -----------------------------------------------------------------------

    fn emit_open_file(&self, path: PathBuf) {
        if let Some(cb) = self.on_open_workspace_file.borrow().as_ref() {
            cb(path);
        }
    }

    fn emit_mention_path(&self, path: PathBuf) {
        if let Some(cb) = self.on_mention_path.borrow().as_ref() {
            cb(path);
        }
    }

    fn emit_fs_changed(&self, structural: bool) {
        if let Some(cb) = self.on_fs_changed.borrow().as_ref() {
            cb(structural);
        }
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

fn make_ctx_menu_button(icon_name: &str, label: &str, destructive: bool) -> gtk::Button {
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

fn copy_to_clipboard(text: &str) {
    if let Some(display) = gdk::Display::default() {
        display.clipboard().set_text(text);
    }
}
