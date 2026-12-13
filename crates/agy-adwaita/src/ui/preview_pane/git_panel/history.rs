use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{GitCommitEntry, GitRepoInfo};

use super::super::{
    PreviewEvent, PreviewEventHandler, build_empty_placeholder_parts, emit_preview_event,
};

pub(super) fn choose_default_base_branch(
    branches: &[String],
    current_branch: &str,
) -> Option<String> {
    if branches.is_empty() {
        return None;
    }
    for preferred in ["main", "master", "develop"] {
        if let Some(found) = branches
            .iter()
            .find(|b| b.as_str() == preferred && b.as_str() != current_branch)
        {
            return Some(found.clone());
        }
    }
    for preferred in ["main", "master"] {
        if let Some(found) = branches.iter().find(|b| b.as_str() == preferred) {
            return Some(found.clone());
        }
    }
    branches
        .iter()
        .find(|b| b.as_str() != current_branch)
        .or_else(|| branches.first())
        .cloned()
}

#[derive(Clone)]
pub(super) struct HistoryTabWidgets {
    pub root: gtk::Box,
    base_dropdown: gtk::DropDown,
    branch_diff_btn: gtk::Button,
    branch_review_btn: gtk::Button,
    create_pr_btn: gtk::Button,
    log_list: gtk::ListBox,
    log_scroll: gtk::ScrolledWindow,
    empty: gtk::Box,
    empty_title: gtk::Label,
    empty_desc: gtk::Label,
    branch_options: Rc<RefCell<Vec<String>>>,
    commits: Rc<RefCell<Vec<GitCommitEntry>>>,
    event_handler: PreviewEventHandler,
}

pub(super) fn build_history_tab(event_handler: &PreviewEventHandler) -> HistoryTabWidgets {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    // Branch Review bar
    let review_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(8)
        .margin_end(8)
        .margin_top(2)
        .margin_bottom(6)
        .css_classes(["git-history-review-bar"])
        .build();

    let base_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    base_row.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.git.base_label"))
            .css_classes(["caption", "dim-label"])
            .build(),
    );

    let empty_model = gtk::StringList::new(&[]);
    let base_dropdown = gtk::DropDown::builder()
        .model(&empty_model)
        .hexpand(true)
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["composer-dropdown"])
        .build();
    base_row.append(&base_dropdown);

    let actions_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .build();

    let branch_diff_btn = gtk::Button::builder()
        .label(i18n::t("preview.git.branch_diff"))
        .tooltip_text(i18n::t("preview.git.branch_diff_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["caption"])
        .build();

    let review_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .build();
    review_inner.append(&gtk::Image::from_icon_name("agy-sparkles-symbolic"));
    review_inner.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.git.agent_review"))
            .css_classes(["caption"])
            .build(),
    );
    let branch_review_btn = gtk::Button::builder()
        .child(&review_inner)
        .tooltip_text(i18n::t("preview.git.agent_review_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["caption"])
        .build();

    let create_pr_btn = gtk::Button::builder()
        .label(i18n::t("preview.git.create_pr"))
        .tooltip_text(i18n::t("preview.git.create_pr_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["suggested-action", "caption"])
        .build();

    actions_row.append(&branch_diff_btn);
    actions_row.append(&branch_review_btn);
    actions_row.append(&create_pr_btn);

    review_bar.append(&base_row);
    review_bar.append(&actions_row);
    root.append(&review_bar);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let log_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar", "preview-objects-list"])
        .build();
    let log_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .visible(false)
        .child(&log_list)
        .build();

    let (empty, empty_title, empty_desc) = build_empty_placeholder_parts(
        "agy-git-commit-symbolic",
        i18n::t("preview.git.history_empty_title"),
        i18n::t("preview.git.history_empty_desc"),
    );

    root.append(&empty);
    root.append(&log_scroll);

    let widgets = HistoryTabWidgets {
        root,
        base_dropdown,
        branch_diff_btn,
        branch_review_btn,
        create_pr_btn,
        log_list,
        log_scroll,
        empty,
        empty_title,
        empty_desc,
        branch_options: Rc::new(RefCell::new(Vec::new())),
        commits: Rc::new(RefCell::new(Vec::new())),
        event_handler: Rc::clone(event_handler),
    };

    widgets.wire_signals();
    widgets
}

impl HistoryTabWidgets {
    fn selected_base_branch(&self) -> Option<String> {
        let idx = self.base_dropdown.selected();
        if idx == gtk::INVALID_LIST_POSITION {
            return None;
        }
        self.branch_options.borrow().get(idx as usize).cloned()
    }

    fn wire_signals(&self) {
        {
            let w = self.clone();
            self.branch_diff_btn.connect_clicked(move |_| {
                if let Some(base_branch) = w.selected_base_branch() {
                    emit_preview_event(
                        &w.event_handler,
                        PreviewEvent::LoadBranchDiff { base_branch },
                    );
                }
            });
        }
        {
            let w = self.clone();
            self.branch_review_btn.connect_clicked(move |_| {
                if let Some(base_branch) = w.selected_base_branch() {
                    emit_preview_event(
                        &w.event_handler,
                        PreviewEvent::ReviewBranchWithAgent { base_branch },
                    );
                }
            });
        }
        {
            let w = self.clone();
            self.create_pr_btn.connect_clicked(move |_| {
                if let Some(base_branch) = w.selected_base_branch() {
                    emit_preview_event(
                        &w.event_handler,
                        PreviewEvent::CreatePullRequest { base_branch },
                    );
                }
            });
        }
        {
            let commits = Rc::clone(&self.commits);
            let eh = Rc::clone(&self.event_handler);
            self.log_list.connect_row_activated(move |_lb, row| {
                let idx = row.index();
                if idx >= 0
                    && let Some(c) = commits.borrow().get(idx as usize).cloned()
                {
                    emit_preview_event(
                        &eh,
                        PreviewEvent::OpenGitCommit {
                            hash: c.hash,
                            subject: c.subject,
                        },
                    );
                }
            });
        }
    }

    pub(super) fn set_git_info(&self, info: Option<&GitRepoInfo>) {
        let prev_selected = self.selected_base_branch();

        let Some(repo) = info else {
            self.branch_options.borrow_mut().clear();
            self.base_dropdown.set_model(Some(&gtk::StringList::new(&[])));
            self.base_dropdown.set_sensitive(false);
            self.branch_diff_btn.set_sensitive(false);
            self.branch_review_btn.set_sensitive(false);
            self.create_pr_btn.set_sensitive(false);
            self.set_git_log(&[]);
            self.empty_title.set_label(i18n::t("preview.git.not_repo"));
            self.empty_desc
                .set_label(i18n::t("preview.git.history_not_repo_desc"));
            return;
        };

        let branches = repo.branches.clone();
        *self.branch_options.borrow_mut() = branches.clone();
        let refs: Vec<&str> = branches.iter().map(String::as_str).collect();
        self.base_dropdown.set_model(Some(&gtk::StringList::new(&refs)));

        let target_branch = prev_selected
            .filter(|prev| branches.iter().any(|b| b == prev))
            .or_else(|| choose_default_base_branch(&branches, &repo.current_branch));

        if let Some(target) = target_branch
            && let Some(idx) = branches.iter().position(|b| b == &target)
        {
            self.base_dropdown.set_selected(idx as u32);
        }

        let enabled = !repo.is_unborn && !branches.is_empty();
        self.base_dropdown.set_sensitive(enabled);
        self.branch_diff_btn.set_sensitive(enabled);
        self.branch_review_btn.set_sensitive(enabled);
        self.create_pr_btn.set_sensitive(enabled);

        if repo.is_unborn {
            self.set_git_log(&[]);
        }
    }

    pub(super) fn set_git_log(&self, commits: &[GitCommitEntry]) {
        while let Some(c) = self.log_list.first_child() {
            self.log_list.remove(&c);
        }
        *self.commits.borrow_mut() = commits.to_vec();

        if commits.is_empty() {
            self.empty_title
                .set_label(i18n::t("preview.git.history_empty_title"));
            self.empty_desc
                .set_label(i18n::t("preview.git.history_empty_desc"));
            self.empty.set_visible(true);
            self.log_scroll.set_visible(false);
            return;
        }

        self.empty.set_visible(false);
        self.log_scroll.set_visible(true);

        for entry in commits {
            let row_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(3)
                .margin_top(5)
                .margin_bottom(5)
                .margin_start(6)
                .margin_end(6)
                .build();

            let top = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .build();

            top.append(
                &gtk::Label::builder()
                    .label(&entry.short_hash)
                    .css_classes(["caption", "monospace", "git-commit-hash"])
                    .build(),
            );

            if !entry.refs.is_empty() {
                top.append(
                    &gtk::Label::builder()
                        .label(&entry.refs)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["caption", "git-commit-ref-pill"])
                        .build(),
                );
            }

            top.append(
                &gtk::Label::builder()
                    .label(&entry.relative_time)
                    .halign(gtk::Align::End)
                    .hexpand(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );

            let subject_lbl = gtk::Label::builder()
                .label(&entry.subject)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "heading"])
                .build();

            let author_lbl = gtk::Label::builder()
                .label(&entry.author)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label"])
                .build();

            row_box.append(&top);
            row_box.append(&subject_lbl);
            row_box.append(&author_lbl);

            let tip = if entry.refs.is_empty() {
                format!("{}\n{} · {}", entry.subject, entry.short_hash, entry.author)
            } else {
                format!(
                    "{}\n{} ({}) · {}",
                    entry.subject, entry.short_hash, entry.refs, entry.author
                )
            };

            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(true)
                .tooltip_text(&tip)
                .build();
            self.log_list.append(&row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::choose_default_base_branch;

    #[test]
    fn chooses_sane_default_base_branch() {
        let branches = vec![
            "feat/ui".to_string(),
            "develop".to_string(),
            "main".to_string(),
        ];
        assert_eq!(
            choose_default_base_branch(&branches, "feat/ui").as_deref(),
            Some("main")
        );
        assert_eq!(
            choose_default_base_branch(&branches, "main").as_deref(),
            Some("develop")
        );
        assert_eq!(
            choose_default_base_branch(&["main".to_string()], "main").as_deref(),
            Some("main")
        );
        assert_eq!(choose_default_base_branch(&[], "main"), None);
    }
}
