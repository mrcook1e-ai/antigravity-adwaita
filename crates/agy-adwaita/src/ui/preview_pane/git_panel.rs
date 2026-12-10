use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::state::{
    GitCommitEntry, GitFileChange, GitRepoInfo, GitReviewComment, GitStashEntry,
    folder_display_name,
};

use super::{PreviewEvent, PreviewEventHandler, emit_preview_event};

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct GitPanel {
    pub root: gtk::Box,
    branch_label: gtk::Label,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    empty: gtk::Box,
    empty_title: gtk::Label,
    empty_desc: gtk::Label,
    attach_btn: gtk::Button,
    changes: Rc<RefCell<Vec<GitFileChange>>>,
    review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    event_handler: PreviewEventHandler,
}

impl GitPanel {
    pub fn new(
        event_handler: PreviewEventHandler,
        review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    ) -> Self {
        let git_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .build();

        let git_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-sub-bar"])
            .build();
        let git_icon = gtk::Image::from_icon_name("agy-git-branch-symbolic");
        git_icon.add_css_class("sidebar-nav-icon");
        let git_branch_label = gtk::Label::builder()
            .label("Нет Git-репозитория")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();
        let git_attach_btn = gtk::Button::builder()
            .icon_name("mail-attachment-symbolic")
            .tooltip_text("Прикрепить git diff к следующему сообщению")
            .focus_on_click(false)
            .sensitive(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        let git_refresh_btn = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Обновить git status")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        git_hdr.append(&git_icon);
        git_hdr.append(&git_branch_label);
        git_hdr.append(&git_attach_btn);
        git_hdr.append(&git_refresh_btn);

        let git_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar", "preview-objects-list"])
            .build();

        let (git_empty, git_empty_title, git_empty_desc) = super::build_empty_placeholder_parts(
            "agy-git-branch-symbolic",
            "Нет изменений Git",
            "В текущем рабочем дереве нет изменённых или неотслеживаемых файлов.",
        );

        let git_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .visible(false)
            .child(&git_list)
            .build();

        git_box.append(&git_hdr);
        git_box.append(&git_empty);
        git_box.append(&git_scroll);

        let changes: Rc<RefCell<Vec<GitFileChange>>> = Rc::new(RefCell::new(Vec::new()));

        let eh_refresh = Rc::clone(&event_handler);
        git_refresh_btn.connect_clicked(move |_| {
            emit_preview_event(&eh_refresh, PreviewEvent::RefreshGit);
        });

        let eh_attach = Rc::clone(&event_handler);
        git_attach_btn.connect_clicked(move |_| {
            emit_preview_event(&eh_attach, PreviewEvent::AttachGitDiff);
        });

        let changes_for_sel = Rc::clone(&changes);
        let eh_open = Rc::clone(&event_handler);
        git_list.connect_row_activated(move |_lb, row| {
            let idx = row.index();
            if idx >= 0
                && let Some(change) = changes_for_sel.borrow().get(idx as usize).cloned()
            {
                emit_preview_event(
                    &eh_open,
                    PreviewEvent::OpenGitChange {
                        rel_path: change.path,
                        untracked: change.untracked,
                    },
                );
            }
        });

        Self {
            root: git_box,
            branch_label: git_branch_label,
            list: git_list,
            scroll: git_scroll,
            empty: git_empty,
            empty_title: git_empty_title,
            empty_desc: git_empty_desc,
            attach_btn: git_attach_btn,
            changes,
            review_comments,
            event_handler,
        }
    }

    pub fn set_git_info(&self, info: Option<&GitRepoInfo>) -> Option<usize> {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        self.changes.borrow_mut().clear();

        let Some(repo) = info else {
            self.branch_label.set_label("Папка вне Git");
            self.empty_title.set_label("Папка вне Git");
            self.empty_desc.set_label(
                "Откройте проект с Git-репозиторием, чтобы видеть ветку и изменённые файлы.",
            );
            self.empty.set_visible(true);
            self.scroll.set_visible(false);
            self.attach_btn.set_sensitive(false);
            return None;
        };

        let count = repo.changes.len();
        let mut hdr = repo.current_branch.clone();
        if repo.is_unborn {
            hdr.push_str(" (без коммитов)");
        }
        if repo.ahead > 0 {
            hdr.push_str(&format!(" ↑{}", repo.ahead));
        }
        if repo.behind > 0 {
            hdr.push_str(&format!(" ↓{}", repo.behind));
        }
        self.branch_label.set_label(&hdr);
        if count == 0 {
            self.empty_title.set_label("Нет изменений Git");
            self.empty_desc.set_label(
                "В текущем рабочем дереве нет изменённых или неотслеживаемых файлов.",
            );
        }
        self.empty.set_visible(count == 0);
        self.scroll.set_visible(count > 0);
        self.attach_btn.set_sensitive(count > 0);

        *self.changes.borrow_mut() = repo.changes.clone();

        for ch in &repo.changes {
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
                    "list-remove-symbolic"
                } else {
                    "list-add-symbolic"
                })
                .tooltip_text(if ch.staged {
                    "Убрать из индекса (git reset)"
                } else {
                    "Добавить в индекс (git add)"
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
                .icon_name("edit-undo-symbolic")
                .tooltip_text(if ch.untracked {
                    "Удалить неотслеживаемый файл"
                } else {
                    "Отменить изменения (git checkout --)"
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

            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(true)
                .tooltip_text(&ch.path)
                .build();
            self.list.append(&row);
        }

        (count > 0).then_some(count)
    }

    pub fn set_session_edited_paths(&self, _paths: &[String]) {}

    pub fn set_git_log(&self, _commits: &[GitCommitEntry]) {}

    pub fn set_git_stashes(&self, _stashes: &[GitStashEntry]) {}

    pub fn set_commit_message_draft(&self, _msg: &str) {}

    pub fn sync_review_comments(&self) {
        let _ = self.review_comments.borrow().len();
    }
}
