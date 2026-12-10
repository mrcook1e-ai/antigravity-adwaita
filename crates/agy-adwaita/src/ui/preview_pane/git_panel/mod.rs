mod changes;
mod header;
mod history;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::state::{GitCommitEntry, GitRepoInfo, GitReviewComment, GitStashEntry};

use super::{PreviewEvent, PreviewEventHandler, emit_preview_event};

use self::changes::{ChangesTabWidgets, build_changes_tab};
use self::header::{GitHeaderWidgets, build_git_header};
use self::history::{HistoryTabWidgets, build_history_tab};

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct GitPanel {
    pub root: gtk::Box,
    header: GitHeaderWidgets,
    changes: ChangesTabWidgets,
    history: HistoryTabWidgets,
    last_repo_root: Rc<RefCell<Option<PathBuf>>>,
    event_handler: PreviewEventHandler,
}

impl GitPanel {
    pub fn new(
        event_handler: PreviewEventHandler,
        review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    ) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();

        let header = build_git_header(&event_handler);
        let changes = build_changes_tab(&event_handler, Rc::clone(&review_comments));
        let history = build_history_tab(&event_handler);

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::None)
            .vexpand(true)
            .hexpand(true)
            .build();
        stack.add_named(&changes.root, Some("changes"));
        stack.add_named(&history.root, Some("history"));
        stack.set_visible_child_name("changes");

        root.append(&header.root);
        root.append(&header.subtabs_bar);
        root.append(&stack);

        {
            let st = stack.clone();
            header.tab_changes_btn.connect_toggled(move |btn| {
                if btn.is_active() {
                    st.set_visible_child_name("changes");
                }
            });
        }
        {
            let st = stack.clone();
            let eh = Rc::clone(&event_handler);
            header.tab_history_btn.connect_toggled(move |btn| {
                if btn.is_active() {
                    st.set_visible_child_name("history");
                    emit_preview_event(&eh, PreviewEvent::LoadGitLog);
                }
            });
        }

        Self {
            root,
            header,
            changes,
            history,
            last_repo_root: Rc::new(RefCell::new(None)),
            event_handler,
        }
    }

    pub fn set_git_info(&self, info: Option<&GitRepoInfo>) -> Option<usize> {
        let next_root = info.map(|r| r.repo_root.clone());
        let repo_changed = *self.last_repo_root.borrow() != next_root;
        *self.last_repo_root.borrow_mut() = next_root;

        self.header.set_repo(info);
        self.history.set_git_info(info);
        let badge = self.changes.set_git_info(info);

        if repo_changed && self.header.tab_history_btn.is_active() && info.is_some() {
            emit_preview_event(&self.event_handler, PreviewEvent::LoadGitLog);
        }
        badge
    }

    pub fn set_session_edited_paths(&self, paths: &[String]) {
        self.changes.set_session_edited_paths(paths);
    }

    pub fn set_git_log(&self, commits: &[GitCommitEntry]) {
        self.history.set_git_log(commits);
    }

    pub fn set_git_stashes(&self, stashes: &[GitStashEntry]) {
        self.header.set_stashes(stashes);
    }

    pub fn sync_review_comments(&self) {
        self.changes.sync_review_comments();
    }
}
