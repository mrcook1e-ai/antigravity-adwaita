use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;

use gtk4 as gtk;
use gtk::glib;
use gtk::glib::subclass::Signal;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;

use crate::i18n;

use super::super::file_tree::{FileEntryMeta, FileGitBadge, WorkspaceRoot};

/// Payload stored inside each [`FileTreeNode`] item.
#[derive(Debug, Clone, Default)]
pub(super) struct FileNodeData {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) subtitle: Option<String>,
    pub(super) is_dir: bool,
    pub(super) is_root_section: bool,
    pub(super) is_additional_root: bool,
    pub(super) is_hidden: bool,
    pub(super) is_ignored: bool,
    pub(super) git_badge: Option<FileGitBadge>,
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
    /// Custom GObject node stored inside `gio::ListStore` / `gtk::TreeListModel`.
    pub struct FileTreeNode(ObjectSubclass<node_imp::FileTreeNode>);
}

impl FileTreeNode {
    pub(super) fn new(data: FileNodeData) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().data.borrow_mut() = data;
        obj
    }

    pub(super) fn from_entry(entry: FileEntryMeta) -> Self {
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

    pub(super) fn from_root(root: &WorkspaceRoot, git_badge: Option<FileGitBadge>) -> Self {
        Self::new(FileNodeData {
            path: root.path.clone(),
            name: root.label.clone(),
            subtitle: root
                .is_additional
                .then(|| i18n::t("preview.files.extra_root_badge").to_string()),
            is_dir: true,
            is_root_section: true,
            is_additional_root: root.is_additional,
            is_hidden: false,
            is_ignored: false,
            git_badge,
        })
    }

    pub(super) fn data(&self) -> FileNodeData {
        self.imp().data.borrow().clone()
    }

    pub(super) fn path(&self) -> PathBuf {
        self.imp().data.borrow().path.clone()
    }

    pub(super) fn is_dir(&self) -> bool {
        self.imp().data.borrow().is_dir
    }

    pub(super) fn set_git_badge(&self, badge: Option<FileGitBadge>) -> bool {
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
