use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{
    DiffCommentSide, GitFileChange, GitPanelScope, GitRepoInfo, GitReviewComment,
    folder_display_name,
};

use super::super::viewer::diff_view::format_review_comments_prompt;
use super::super::{
    PreviewEvent, PreviewEventHandler, build_empty_placeholder_parts, emit_preview_event,
};

pub(super) fn normalize_git_rel_path(raw: &str, repo_root: Option<&Path>) -> String {
    let mut s = raw.trim().replace('\\', "/");
    if let Some(root) = repo_root {
        let root_str = root.to_string_lossy().replace('\\', "/");
        let root_trimmed = root_str.trim_end_matches('/');
        if !root_trimmed.is_empty()
            && let Some(rest) = s.strip_prefix(root_trimmed)
            && rest.starts_with('/')
        {
            s = rest.trim_start_matches('/').to_string();
        }
    }
    while let Some(stripped) = s.strip_prefix("./") {
        s = stripped.to_string();
    }
    s.trim_start_matches('/').to_string()
}

pub(super) fn path_matches_session_list(
    change_path: &str,
    session_paths: &[String],
    repo_root: Option<&Path>,
) -> bool {
    let norm_change = normalize_git_rel_path(change_path, repo_root);
    if norm_change.is_empty() {
        return false;
    }
    session_paths.iter().any(|sp| {
        let norm_sp = normalize_git_rel_path(sp, repo_root);
        if norm_sp.is_empty() {
            return false;
        }
        norm_change == norm_sp
            || norm_sp.ends_with(&format!("/{norm_change}"))
            || norm_change.ends_with(&format!("/{norm_sp}"))
    })
}

pub(super) fn filter_changes_for_scope(
    changes: &[GitFileChange],
    scope: GitPanelScope,
    session_paths: &[String],
    repo_root: Option<&Path>,
) -> Vec<GitFileChange> {
    match scope {
        GitPanelScope::All => changes.to_vec(),
        GitPanelScope::Session => changes
            .iter()
            .filter(|ch| path_matches_session_list(&ch.path, session_paths, repo_root))
            .cloned()
            .collect(),
    }
}

#[derive(Clone)]
pub(super) struct ChangesTabWidgets {
    pub root: gtk::Box,
    scope_all_btn: gtk::ToggleButton,
    scope_session_btn: gtk::ToggleButton,
    scroll: gtk::ScrolledWindow,
    staged_section: gtk::Box,
    staged_hdr: gtk::Label,
    staged_list: gtk::ListBox,
    unstaged_section: gtk::Box,
    unstaged_hdr: gtk::Label,
    unstaged_list: gtk::ListBox,
    empty: gtk::Box,
    empty_title: gtk::Label,
    empty_desc: gtk::Label,
    review_banner: gtk::Box,
    review_count_lbl: gtk::Label,
    review_list_box: gtk::Box,
    review_popover: gtk::Popover,
    review_clear_btn: gtk::Button,
    review_send_btn: gtk::Button,
    commit_buffer: gtk::TextBuffer,
    commit_placeholder: gtk::Label,
    amend_check: gtk::CheckButton,
    gen_msg_btn: gtk::Button,
    commit_btn: gtk::Button,
    repo_info: Rc<RefCell<Option<GitRepoInfo>>>,
    session_paths: Rc<RefCell<Vec<String>>>,
    scope: Rc<Cell<GitPanelScope>>,
    staged_items: Rc<RefCell<Vec<GitFileChange>>>,
    unstaged_items: Rc<RefCell<Vec<GitFileChange>>>,
    review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    event_handler: PreviewEventHandler,
}

pub(super) fn build_changes_tab(
    event_handler: &PreviewEventHandler,
    review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
) -> ChangesTabWidgets {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    // Scope toggle pill: Весь git status / Правки сессии (N)
    let scope_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .homogeneous(true)
        .margin_start(8)
        .margin_end(8)
        .margin_top(2)
        .margin_bottom(4)
        .css_classes(["workspace-switcher"])
        .build();
    let scope_all_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.git.scope_all"))
        .active(true)
        .focus_on_click(false)
        .css_classes(["flat", "preview-icon-tab", "preview-mode-btn", "caption"])
        .build();
    let scope_session_btn = gtk::ToggleButton::builder()
        .label(i18n::tf("preview.git.scope_session", &[("n", "0")]))
        .focus_on_click(false)
        .css_classes(["flat", "preview-icon-tab", "preview-mode-btn", "caption"])
        .build();
    scope_session_btn.set_group(Some(&scope_all_btn));
    scope_bar.append(&scope_all_btn);
    scope_bar.append(&scope_session_btn);
    root.append(&scope_bar);

    // Inline review comments banner (shown when !review_comments.is_empty())
    let review_banner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(8)
        .margin_end(8)
        .margin_bottom(6)
        .visible(false)
        .css_classes(["git-review-banner"])
        .build();

    let review_top = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let review_count_lbl = gtk::Label::builder()
        .label(i18n::tf("preview.git.comments_count", &[("n", "0")]))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption", "heading"])
        .build();

    let review_list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    let review_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .propagate_natural_height(true)
        .max_content_height(240)
        .child(&review_list_box)
        .build();
    let review_pop_wrap = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .width_request(290)
        .build();
    review_pop_wrap.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.git.review_comments_heading"))
            .halign(gtk::Align::Start)
            .css_classes(["caption", "heading", "dim-label"])
            .build(),
    );
    review_pop_wrap.append(&review_scroll);
    let review_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&review_pop_wrap)
        .build();
    let review_inspect_btn = gtk::MenuButton::builder()
        .icon_name("agy-layout-rows-symbolic")
        .popover(&review_popover)
        .tooltip_text(i18n::t("preview.git.review_comments_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let review_clear_btn = gtk::Button::builder()
        .label(i18n::t("preview.git.clear_comments"))
        .focus_on_click(false)
        .css_classes(["flat", "caption"])
        .build();
    review_top.append(&review_count_lbl);
    review_top.append(&review_inspect_btn);
    review_top.append(&review_clear_btn);

    let review_send_btn = gtk::Button::builder()
        .label(i18n::tn("preview.review.send", 0))
        .focus_on_click(false)
        .css_classes(["suggested-action", "caption"])
        .build();

    review_banner.append(&review_top);
    review_banner.append(&review_send_btn);
    root.append(&review_banner);

    // Grouped Staged & Unstaged lists inside a single ScrolledWindow
    let lists_col = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(2)
        .margin_bottom(8)
        .build();

    let staged_section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .visible(false)
        .build();
    let staged_hdr = gtk::Label::builder()
        .label(i18n::t("preview.git.staged_heading"))
        .halign(gtk::Align::Start)
        .css_classes(["caption", "heading", "dim-label", "git-panel-section-hdr"])
        .build();
    let staged_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "preview-objects-list"])
        .build();
    staged_section.append(&staged_hdr);
    staged_section.append(&staged_list);

    let unstaged_section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .visible(false)
        .build();
    let unstaged_hdr = gtk::Label::builder()
        .label(i18n::t("preview.git.unstaged_heading"))
        .halign(gtk::Align::Start)
        .css_classes(["caption", "heading", "dim-label", "git-panel-section-hdr"])
        .build();
    let unstaged_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "preview-objects-list"])
        .build();
    unstaged_section.append(&unstaged_hdr);
    unstaged_section.append(&unstaged_list);

    lists_col.append(&staged_section);
    lists_col.append(&unstaged_section);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .visible(false)
        .child(&lists_col)
        .build();

    let (empty, empty_title, empty_desc) = build_empty_placeholder_parts(
        "agy-git-branch-symbolic",
        i18n::t("preview.git.no_changes_title"),
        i18n::t("preview.git.no_changes_desc"),
    );

    root.append(&empty);
    root.append(&scroll);

    // Bottom Commit & Amend box
    let commit_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["git-commit-box"])
        .build();

    let commit_tv = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .css_classes(["composer-input", "caption"])
        .build();
    let commit_buffer = commit_tv.buffer();

    let commit_placeholder = gtk::Label::builder()
        .label(i18n::t("preview.git.commit_placeholder"))
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .margin_top(6)
        .margin_start(8)
        .can_target(false)
        .css_classes(["caption", "composer-placeholder"])
        .build();

    let commit_overlay = gtk::Overlay::builder().child(&commit_tv).build();
    commit_overlay.add_overlay(&commit_placeholder);

    let commit_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .propagate_natural_height(true)
        .min_content_height(52)
        .max_content_height(104)
        .css_classes(["git-commit-input-wrap"])
        .child(&commit_overlay)
        .build();

    let commit_controls = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();

    let gen_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    gen_inner.append(&gtk::Image::from_icon_name("agy-sparkles-symbolic"));
    gen_inner.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.git.by_agent"))
            .css_classes(["caption"])
            .build(),
    );
    let gen_msg_btn = gtk::Button::builder()
        .child(&gen_inner)
        .tooltip_text(i18n::t("preview.git.by_agent_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "caption"])
        .build();

    let amend_check = gtk::CheckButton::builder()
        .label(i18n::t("preview.git.amend"))
        .tooltip_text(i18n::t("preview.git.amend_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["caption"])
        .build();

    let spacer = gtk::Box::builder().hexpand(true).build();

    let commit_btn = gtk::Button::builder()
        .label(i18n::t("preview.git.commit_btn"))
        .tooltip_text(i18n::t("preview.git.commit_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["suggested-action", "caption"])
        .build();

    commit_controls.append(&gen_msg_btn);
    commit_controls.append(&amend_check);
    commit_controls.append(&spacer);
    commit_controls.append(&commit_btn);

    commit_box.append(&commit_scroll);
    commit_box.append(&commit_controls);
    root.append(&commit_box);

    let widgets = ChangesTabWidgets {
        root,
        scope_all_btn,
        scope_session_btn,
        scroll,
        staged_section,
        staged_hdr,
        staged_list,
        unstaged_section,
        unstaged_hdr,
        unstaged_list,
        empty,
        empty_title,
        empty_desc,
        review_banner,
        review_count_lbl,
        review_list_box,
        review_popover,
        review_clear_btn,
        review_send_btn,
        commit_buffer,
        commit_placeholder,
        amend_check,
        gen_msg_btn,
        commit_btn,
        repo_info: Rc::new(RefCell::new(None)),
        session_paths: Rc::new(RefCell::new(Vec::new())),
        scope: Rc::new(Cell::new(GitPanelScope::All)),
        staged_items: Rc::new(RefCell::new(Vec::new())),
        unstaged_items: Rc::new(RefCell::new(Vec::new())),
        review_comments,
        event_handler: Rc::clone(event_handler),
    };

    widgets.wire_signals(&commit_tv);
    widgets.sync_review_comments();
    widgets
}

impl ChangesTabWidgets {
    fn wire_signals(&self, commit_tv: &gtk::TextView) {
        {
            let w = self.clone();
            self.scope_all_btn.connect_toggled(move |btn| {
                if btn.is_active() {
                    w.scope.set(GitPanelScope::All);
                    w.rebuild_list();
                }
            });
        }
        {
            let w = self.clone();
            self.scope_session_btn.connect_toggled(move |btn| {
                if btn.is_active() {
                    w.scope.set(GitPanelScope::Session);
                    w.rebuild_list();
                }
            });
        }
        {
            let items = Rc::clone(&self.staged_items);
            let eh = Rc::clone(&self.event_handler);
            self.staged_list.connect_row_activated(move |_lb, row| {
                let idx = row.index();
                if idx >= 0
                    && let Some(ch) = items.borrow().get(idx as usize).cloned()
                {
                    emit_preview_event(
                        &eh,
                        PreviewEvent::OpenGitChange {
                            rel_path: ch.path,
                            untracked: ch.untracked,
                        },
                    );
                }
            });
        }
        {
            let items = Rc::clone(&self.unstaged_items);
            let eh = Rc::clone(&self.event_handler);
            self.unstaged_list.connect_row_activated(move |_lb, row| {
                let idx = row.index();
                if idx >= 0
                    && let Some(ch) = items.borrow().get(idx as usize).cloned()
                {
                    emit_preview_event(
                        &eh,
                        PreviewEvent::OpenGitChange {
                            rel_path: ch.path,
                            untracked: ch.untracked,
                        },
                    );
                }
            });
        }
        {
            let w = self.clone();
            self.review_clear_btn.connect_clicked(move |_| {
                w.review_comments.borrow_mut().clear();
                w.sync_review_comments();
            });
        }
        {
            let rc = Rc::clone(&self.review_comments);
            let eh = Rc::clone(&self.event_handler);
            self.review_send_btn.connect_clicked(move |_| {
                let prompt = format_review_comments_prompt(&rc.borrow());
                if !prompt.is_empty() {
                    emit_preview_event(&eh, PreviewEvent::SendReviewComments { prompt });
                }
            });
        }
        {
            let eh = Rc::clone(&self.event_handler);
            self.gen_msg_btn.connect_clicked(move |_| {
                emit_preview_event(&eh, PreviewEvent::GenerateCommitMessage);
            });
        }
        {
            let w = self.clone();
            self.commit_buffer.connect_changed(move |_| {
                w.sync_commit_controls();
            });
        }
        {
            let w = self.clone();
            self.commit_btn.connect_clicked(move |_| {
                w.submit_commit();
            });
        }
        {
            let w = self.clone();
            let key_ctrl = gtk::EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_, key, _, mods| {
                let clean = mods & gtk::accelerator_get_default_mod_mask();
                if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                    && clean.contains(gdk::ModifierType::CONTROL_MASK)
                {
                    w.submit_commit();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            commit_tv.add_controller(key_ctrl);
        }
    }

    fn current_commit_text(&self) -> String {
        self.commit_buffer
            .text(
                &self.commit_buffer.start_iter(),
                &self.commit_buffer.end_iter(),
                false,
            )
            .to_string()
    }

    fn submit_commit(&self) {
        if self.repo_info.borrow().is_none() {
            return;
        }
        let msg = self.current_commit_text();
        if msg.trim().is_empty() {
            return;
        }
        let amend = self.amend_check.is_active();
        emit_preview_event(
            &self.event_handler,
            PreviewEvent::CommitGit {
                message: msg,
                amend,
            },
        );
        self.commit_buffer.set_text("");
        self.amend_check.set_active(false);
    }

    fn sync_commit_controls(&self) {
        let text = self.current_commit_text();
        self.commit_placeholder.set_visible(text.is_empty());
        let has_repo = self.repo_info.borrow().is_some();
        let is_unborn = self
            .repo_info
            .borrow()
            .as_ref()
            .is_some_and(|r| r.is_unborn);
        let has_changes = self
            .repo_info
            .borrow()
            .as_ref()
            .is_some_and(|r| !r.changes.is_empty());
        self.gen_msg_btn.set_sensitive(has_repo && has_changes);
        self.amend_check.set_sensitive(has_repo && !is_unborn);
        self.commit_btn
            .set_sensitive(has_repo && !text.trim().is_empty());
    }

    pub(super) fn set_git_info(&self, info: Option<&GitRepoInfo>) -> Option<usize> {
        *self.repo_info.borrow_mut() = info.cloned();
        self.rebuild_list();
        self.sync_commit_controls();
        info.and_then(|r| {
            let cnt = r.changes.len();
            (cnt > 0).then_some(cnt)
        })
    }

    pub(super) fn set_session_edited_paths(&self, paths: &[String]) {
        *self.session_paths.borrow_mut() = paths.to_vec();
        self.rebuild_list();
    }

    pub(super) fn sync_review_comments(&self) {
        let comments = self.review_comments.borrow().clone();
        let count = comments.len();
        self.review_banner.set_visible(count > 0);
        self.review_count_lbl
            .set_label(&i18n::tf("preview.git.comments_count", &[("n", &count.to_string())]));
        self.review_send_btn
            .set_label(&i18n::tn("preview.review.send", count));

        while let Some(c) = self.review_list_box.first_child() {
            self.review_list_box.remove(&c);
        }

        for comment in comments {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Start)
                .build();

            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .hexpand(true)
                .build();

            let side_str = match comment.side {
                DiffCommentSide::Old => "old",
                DiffCommentSide::New => "new",
            };
            col.append(
                &gtk::Label::builder()
                    .label(format!("{}:{} ({side_str})", comment.rel_path, comment.line_number))
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["caption", "dim-label", "monospace"])
                    .build(),
            );
            col.append(
                &gtk::Label::builder()
                    .label(&comment.comment)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .css_classes(["caption"])
                    .build(),
            );

            let del_btn = gtk::Button::builder()
                .icon_name("agy-x-symbolic")
                .tooltip_text(i18n::t("preview.git.delete_comment_tip"))
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            {
                let w = self.clone();
                let cid = comment.id.clone();
                del_btn.connect_clicked(move |_| {
                    w.review_comments.borrow_mut().retain(|c| c.id != cid);
                    w.sync_review_comments();
                    if w.review_comments.borrow().is_empty() {
                        w.review_popover.popdown();
                    }
                });
            }

            row.append(&col);
            row.append(&del_btn);
            self.review_list_box.append(&row);
        }
    }

    fn rebuild_list(&self) {
        while let Some(c) = self.staged_list.first_child() {
            self.staged_list.remove(&c);
        }
        while let Some(c) = self.unstaged_list.first_child() {
            self.unstaged_list.remove(&c);
        }
        self.staged_items.borrow_mut().clear();
        self.unstaged_items.borrow_mut().clear();

        let repo_guard = self.repo_info.borrow();
        let Some(repo) = repo_guard.as_ref() else {
            self.scope_session_btn
                .set_label(&i18n::tf("preview.git.scope_session", &[("n", "0")]));
            self.empty_title.set_label(i18n::t("preview.git.not_repo"));
            self.empty_desc
                .set_label(i18n::t("preview.git.changes_not_repo_desc"));
            self.empty.set_visible(true);
            self.scroll.set_visible(false);
            self.staged_section.set_visible(false);
            self.unstaged_section.set_visible(false);
            return;
        };

        let sess_paths = self.session_paths.borrow();
        let session_matches = filter_changes_for_scope(
            &repo.changes,
            GitPanelScope::Session,
            &sess_paths,
            Some(&repo.repo_root),
        );
        self.scope_session_btn.set_label(&i18n::tf(
            "preview.git.scope_session",
            &[("n", &session_matches.len().to_string())],
        ));

        let active_changes = match self.scope.get() {
            GitPanelScope::All => repo.changes.clone(),
            GitPanelScope::Session => session_matches,
        };

        if active_changes.is_empty() {
            if self.scope.get() == GitPanelScope::Session && !repo.changes.is_empty() {
                self.empty_title
                    .set_label(i18n::t("preview.git.no_session_edits_title"));
                self.empty_desc
                    .set_label(i18n::t("preview.git.no_session_edits_desc"));
            } else {
                self.empty_title
                    .set_label(i18n::t("preview.git.no_changes_title"));
                self.empty_desc
                    .set_label(i18n::t("preview.git.no_changes_desc"));
            }
            self.empty.set_visible(true);
            self.scroll.set_visible(false);
            self.staged_section.set_visible(false);
            self.unstaged_section.set_visible(false);
            return;
        }

        let mut staged = Vec::new();
        let mut unstaged = Vec::new();
        for ch in active_changes {
            if ch.staged {
                staged.push(ch);
            } else {
                unstaged.push(ch);
            }
        }

        self.staged_section.set_visible(!staged.is_empty());
        self.staged_hdr.set_label(&i18n::tf(
            "preview.git.staged_count",
            &[("n", &staged.len().to_string())],
        ));
        for ch in &staged {
            self.staged_list.append(&self.build_change_row(ch));
        }

        self.unstaged_section.set_visible(!unstaged.is_empty());
        self.unstaged_hdr.set_label(&i18n::tf(
            "preview.git.working_tree_count",
            &[("n", &unstaged.len().to_string())],
        ));
        for ch in &unstaged {
            self.unstaged_list.append(&self.build_change_row(ch));
        }

        *self.staged_items.borrow_mut() = staged;
        *self.unstaged_items.borrow_mut() = unstaged;
        self.empty.set_visible(false);
        self.scroll.set_visible(true);
    }

    fn build_change_row(&self, ch: &GitFileChange) -> gtk::ListBoxRow {
        let row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(6)
            .margin_end(6)
            .build();

        let status_class = if ch.untracked || ch.status.contains('A') {
            "diff-stat-add"
        } else if ch.status.contains('D') {
            "diff-stat-del"
        } else {
            "git-status-mod"
        };
        let badge = gtk::Label::builder()
            .label(&ch.status)
            .width_chars(2)
            .xalign(0.5)
            .css_classes(["caption", "monospace", status_class])
            .build();
        if ch.staged {
            badge.add_css_class("git-panel-staged-badge");
        }

        let p = Path::new(&ch.path);
        let file_name = folder_display_name(p);
        let parent_dir = p
            .parent()
            .and_then(|d| d.to_str())
            .filter(|s| !s.is_empty());

        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        col.append(
            &gtk::Label::builder()
                .label(&file_name)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading", "caption"])
                .build(),
        );
        if let Some(dir) = parent_dir {
            col.append(
                &gtk::Label::builder()
                    .label(dir)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }

        row_box.append(&badge);
        row_box.append(&col);

        let stage_btn = gtk::Button::builder()
            .icon_name(if ch.staged {
                "agy-minus-symbolic"
            } else {
                "agy-plus-symbolic"
            })
            .tooltip_text(if ch.staged {
                i18n::t("preview.git.unstage_file_tip")
            } else {
                i18n::t("preview.git.stage_file_tip")
            })
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        {
            let path = ch.path.clone();
            let next_stage = !ch.staged;
            let eh = Rc::clone(&self.event_handler);
            stage_btn.connect_clicked(move |_| {
                emit_preview_event(
                    &eh,
                    PreviewEvent::StageGitChange {
                        rel_path: path.clone(),
                        stage: next_stage,
                    },
                );
            });
        }

        let revert_btn = gtk::Button::builder()
            .icon_name("agy-undo-symbolic")
            .tooltip_text(if ch.untracked {
                i18n::t("preview.git.delete_untracked_tip")
            } else {
                i18n::t("preview.git.revert_file_tip")
            })
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        {
            let path = ch.path.clone();
            let untracked = ch.untracked;
            let eh = Rc::clone(&self.event_handler);
            revert_btn.connect_clicked(move |_| {
                emit_preview_event(
                    &eh,
                    PreviewEvent::RevertGitChange {
                        rel_path: path.clone(),
                        untracked,
                    },
                );
            });
        }

        row_box.append(&stage_btn);
        row_box.append(&revert_btn);

        gtk::ListBoxRow::builder()
            .child(&row_box)
            .activatable(true)
            .tooltip_text(&ch.path)
            .build()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::state::{GitFileChange, GitPanelScope};

    use super::{filter_changes_for_scope, normalize_git_rel_path, path_matches_session_list};

    #[test]
    fn normalizes_and_matches_session_edited_paths() {
        let root = Path::new("/home/user/repo");
        assert_eq!(
            normalize_git_rel_path("./crates/agy/src/main.rs", Some(root)),
            "crates/agy/src/main.rs"
        );
        assert_eq!(
            normalize_git_rel_path("/home/user/repo/crates/agy/src/main.rs", Some(root)),
            "crates/agy/src/main.rs"
        );

        let sess = vec![
            "./src/lib.rs".to_string(),
            "/home/user/repo/crates/app/main.rs".to_string(),
        ];
        assert!(path_matches_session_list("src/lib.rs", &sess, Some(root)));
        assert!(path_matches_session_list(
            "crates/app/main.rs",
            &sess,
            Some(root)
        ));
        assert!(!path_matches_session_list(
            "other_lib.rs",
            &sess,
            Some(root)
        ));
    }

    #[test]
    fn filters_changes_by_scope() {
        let changes = vec![
            GitFileChange {
                path: "src/a.rs".into(),
                status: "M".into(),
                staged: false,
                untracked: false,
            },
            GitFileChange {
                path: "src/b.rs".into(),
                status: "A".into(),
                staged: true,
                untracked: false,
            },
        ];
        let sess = vec!["./src/a.rs".into()];

        assert_eq!(
            filter_changes_for_scope(&changes, GitPanelScope::All, &sess, None).len(),
            2
        );
        let filtered = filter_changes_for_scope(&changes, GitPanelScope::Session, &sess, None);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].path, "src/a.rs");
    }
}
