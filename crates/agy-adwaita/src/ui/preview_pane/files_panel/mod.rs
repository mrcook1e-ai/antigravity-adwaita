mod crud;
mod factory;
mod menu;
mod node;
mod widgets;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};

use crate::state::{GitRepoInfo, folder_display_name, normalize_dir_path};

use super::file_tree::{
    GitStatusIndex, WorkspaceRoot, filter_workspace_files, read_directory_entries,
    resolve_workspace_roots,
};
use self::node::{FileNodeData, FileTreeNode};
use self::widgets::{build_header_widgets, build_panel_views};

const MAX_FILE_MONITORS: usize = 64;
const MONITOR_DEBOUNCE_MS: u64 = 260;
const FILTER_RESULT_LIMIT: usize = 120;

/// Project File Explorer controller & widgets.
#[derive(Clone)]
pub(super) struct FilesPanel {
    pub root: gtk::Box,
    cwd_label: gtk::Label,
    pub(super) filter_entry: gtk::SearchEntry,
    stack: gtk::Stack,
    tree_root_store: gio::ListStore,
    tree_model: gtk::TreeListModel,
    pub(super) filter_store: gio::ListStore,
    pub(super) cwd: Rc<RefCell<PathBuf>>,
    additional_dirs: Rc<RefCell<Vec<String>>>,
    pub(super) roots: Rc<RefCell<Vec<WorkspaceRoot>>>,
    workspace_files: Rc<RefCell<Vec<String>>>,
    git_index: Rc<RefCell<GitStatusIndex>>,
    pub(super) show_hidden: Rc<Cell<bool>>,
    pub(super) expanded_dirs: Rc<RefCell<HashSet<PathBuf>>>,
    pub(super) suppress_expand_track: Rc<Cell<bool>>,
    monitors: Rc<RefCell<HashMap<PathBuf, gio::FileMonitor>>>,
    monitor_debounce_timer: Rc<RefCell<Option<glib::SourceId>>>,
    pending_structural_refresh: Rc<Cell<bool>>,
    pending_git_refresh: Rc<Cell<bool>>,
    pub(super) active_popover: Rc<RefCell<Option<gtk::Popover>>>,
    pub(super) on_toast: Rc<dyn Fn(&str)>,
    pub(super) on_open_external: Rc<dyn Fn(PathBuf)>,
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

        let hdr = build_header_widgets();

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

        let views = build_panel_views(&git_index, &show_hidden);

        root.append(&hdr.hdr);
        root.append(&views.filter_bar);
        root.append(&views.stack);

        let panel = Self {
            root,
            cwd_label: hdr.cwd_label.clone(),
            filter_entry: views.filter_entry.clone(),
            stack: views.stack.clone(),
            tree_root_store: views.tree_root_store.clone(),
            tree_model: views.tree_model.clone(),
            filter_store: views.filter_store.clone(),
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

        panel.wire_controls(&hdr, &views);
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

    pub(super) fn collapse_all_folders(&self) {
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

    pub(super) fn rebuild_tree(&self) {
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

    pub(super) fn rebuild_filter_results(&self) {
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

    pub(super) fn sync_directory_monitors(&self) {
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
    // Callback dispatch helpers
    // -----------------------------------------------------------------------

    pub(super) fn emit_open_file(&self, path: PathBuf) {
        if let Some(cb) = self.on_open_workspace_file.borrow().as_ref() {
            cb(path);
        }
    }

    pub(super) fn emit_mention_path(&self, path: PathBuf) {
        if let Some(cb) = self.on_mention_path.borrow().as_ref() {
            cb(path);
        }
    }

    pub(super) fn emit_fs_changed(&self, structural: bool) {
        if let Some(cb) = self.on_fs_changed.borrow().as_ref() {
            cb(structural);
        }
    }
}
