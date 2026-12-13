use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{GitRepoInfo, GitStashAction, GitStashEntry, GitSyncAction};

use super::super::{PreviewEvent, PreviewEventHandler, emit_preview_event};

#[derive(Clone)]
pub(super) struct GitHeaderWidgets {
    pub root: gtk::Box,
    pub subtabs_bar: gtk::Box,
    pub branch_label: gtk::Label,
    pub fetch_btn: gtk::Button,
    pub pull_btn: gtk::Button,
    pub push_btn: gtk::Button,
    pub stash_btn: gtk::MenuButton,
    pub stash_popover: gtk::Popover,
    pub stash_msg_entry: gtk::Entry,
    pub stash_save_btn: gtk::Button,
    pub stash_pop_btn: gtk::Button,
    pub stash_list: gtk::Box,
    pub attach_btn: gtk::Button,
    pub refresh_btn: gtk::Button,
    pub tab_changes_btn: gtk::ToggleButton,
    pub tab_history_btn: gtk::ToggleButton,
    stashes: Rc<RefCell<Vec<GitStashEntry>>>,
    event_handler: PreviewEventHandler,
}

pub(super) fn build_git_header(event_handler: &PreviewEventHandler) -> GitHeaderWidgets {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar"])
        .build();

    let git_icon = gtk::Image::from_icon_name("agy-git-branch-symbolic");
    git_icon.add_css_class("sidebar-nav-icon");

    let branch_label = gtk::Label::builder()
        .label(i18n::t("preview.git.no_repo_label"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "heading"])
        .build();

    let fetch_btn = gtk::Button::builder()
        .icon_name("agy-cloud-download-symbolic")
        .tooltip_text(i18n::t("preview.git.fetch_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let pull_btn = gtk::Button::builder()
        .icon_name("agy-arrow-down-symbolic")
        .tooltip_text(i18n::t("preview.git.pull_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let push_btn = gtk::Button::builder()
        .icon_name("agy-arrow-up-symbolic")
        .tooltip_text(i18n::t("preview.git.push_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    // Stash menu popover
    let stash_pop_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .width_request(280)
        .build();

    stash_pop_box.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.git.stash_heading"))
            .halign(gtk::Align::Start)
            .css_classes(["caption", "heading", "dim-label"])
            .build(),
    );

    let stash_msg_entry = gtk::Entry::builder()
        .placeholder_text(i18n::t("preview.git.stash_msg_placeholder"))
        .build();
    stash_pop_box.append(&stash_msg_entry);

    let stash_actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .build();
    let stash_save_btn = gtk::Button::builder()
        .label(i18n::t("preview.git.stash_save"))
        .hexpand(true)
        .focus_on_click(false)
        .css_classes(["suggested-action", "caption"])
        .build();
    let stash_pop_btn = gtk::Button::builder()
        .label(i18n::t("preview.git.stash_pop"))
        .tooltip_text(i18n::t("preview.git.stash_pop_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["caption"])
        .build();
    stash_actions.append(&stash_save_btn);
    stash_actions.append(&stash_pop_btn);
    stash_pop_box.append(&stash_actions);

    stash_pop_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let stash_list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    let stash_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .propagate_natural_height(true)
        .max_content_height(210)
        .child(&stash_list)
        .build();
    stash_pop_box.append(&stash_scroll);

    let stash_popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .css_classes(["composer-ac-popover"])
        .child(&stash_pop_box)
        .build();

    let stash_btn = gtk::MenuButton::builder()
        .icon_name("agy-save-symbolic")
        .popover(&stash_popover)
        .tooltip_text(i18n::t("preview.git.stash_btn_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let attach_btn = gtk::Button::builder()
        .icon_name("agy-paperclip-symbolic")
        .tooltip_text(i18n::t("preview.git.attach_diff_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    let refresh_btn = gtk::Button::builder()
        .icon_name("agy-refresh-symbolic")
        .tooltip_text(i18n::t("preview.git.refresh_status_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    root.append(&git_icon);
    root.append(&branch_label);
    root.append(&fetch_btn);
    root.append(&pull_btn);
    root.append(&push_btn);
    root.append(&stash_btn);
    root.append(&attach_btn);
    root.append(&refresh_btn);

    // Segmented sub-tabs: Изменения / История
    let subtabs_wrap = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .homogeneous(true)
        .margin_start(8)
        .margin_end(8)
        .margin_top(6)
        .margin_bottom(4)
        .css_classes(["workspace-switcher"])
        .build();

    let tab_changes_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.git.tab_changes"))
        .active(true)
        .focus_on_click(false)
        .css_classes(["flat", "preview-icon-tab", "preview-mode-btn", "caption"])
        .build();
    let tab_history_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.git.tab_history"))
        .focus_on_click(false)
        .css_classes(["flat", "preview-icon-tab", "preview-mode-btn", "caption"])
        .build();
    tab_history_btn.set_group(Some(&tab_changes_btn));
    subtabs_wrap.append(&tab_changes_btn);
    subtabs_wrap.append(&tab_history_btn);

    let widgets = GitHeaderWidgets {
        root,
        subtabs_bar: subtabs_wrap,
        branch_label,
        fetch_btn,
        pull_btn,
        push_btn,
        stash_btn,
        stash_popover,
        stash_msg_entry,
        stash_save_btn,
        stash_pop_btn,
        stash_list,
        attach_btn,
        refresh_btn,
        tab_changes_btn,
        tab_history_btn,
        stashes: Rc::new(RefCell::new(Vec::new())),
        event_handler: Rc::clone(event_handler),
    };

    widgets.wire_signals();
    widgets.set_stashes(&[]);
    widgets
}

impl GitHeaderWidgets {
    fn wire_signals(&self) {
        {
            let eh = Rc::clone(&self.event_handler);
            self.refresh_btn
                .connect_clicked(move |_| emit_preview_event(&eh, PreviewEvent::RefreshGit));
        }
        {
            let eh = Rc::clone(&self.event_handler);
            self.attach_btn
                .connect_clicked(move |_| emit_preview_event(&eh, PreviewEvent::AttachGitDiff));
        }
        {
            let eh = Rc::clone(&self.event_handler);
            self.fetch_btn.connect_clicked(move |_| {
                emit_preview_event(&eh, PreviewEvent::GitSync(GitSyncAction::Fetch));
            });
        }
        {
            let eh = Rc::clone(&self.event_handler);
            self.pull_btn.connect_clicked(move |_| {
                emit_preview_event(&eh, PreviewEvent::GitSync(GitSyncAction::Pull));
            });
        }
        {
            let eh = Rc::clone(&self.event_handler);
            self.push_btn.connect_clicked(move |_| {
                emit_preview_event(&eh, PreviewEvent::GitSync(GitSyncAction::Push));
            });
        }
        {
            let eh = Rc::clone(&self.event_handler);
            let entry = self.stash_msg_entry.clone();
            let pop = self.stash_popover.clone();
            self.stash_save_btn.connect_clicked(move |_| {
                let raw = entry.text().to_string();
                let msg = if raw.trim().is_empty() {
                    None
                } else {
                    Some(raw.trim().to_string())
                };
                entry.set_text("");
                pop.popdown();
                emit_preview_event(&eh, PreviewEvent::GitStash(GitStashAction::Push { message: msg }));
            });
        }
        {
            let eh = Rc::clone(&self.event_handler);
            let entry = self.stash_msg_entry.clone();
            let pop = self.stash_popover.clone();
            self.stash_msg_entry.connect_activate(move |_| {
                let raw = entry.text().to_string();
                let msg = if raw.trim().is_empty() {
                    None
                } else {
                    Some(raw.trim().to_string())
                };
                entry.set_text("");
                pop.popdown();
                emit_preview_event(&eh, PreviewEvent::GitStash(GitStashAction::Push { message: msg }));
            });
        }
        {
            let eh = Rc::clone(&self.event_handler);
            let pop = self.stash_popover.clone();
            self.stash_pop_btn.connect_clicked(move |_| {
                pop.popdown();
                emit_preview_event(&eh, PreviewEvent::GitStash(GitStashAction::Pop));
            });
        }
        {
            let eh = Rc::clone(&self.event_handler);
            self.stash_popover.connect_show(move |_| {
                emit_preview_event(&eh, PreviewEvent::LoadGitLog);
            });
        }
    }

    pub(super) fn set_repo(&self, info: Option<&GitRepoInfo>) {
        let Some(repo) = info else {
            self.branch_label.set_label(i18n::t("preview.git.not_repo"));
            self.branch_label.set_tooltip_text(None);
            self.fetch_btn.set_sensitive(false);
            self.pull_btn.set_sensitive(false);
            self.push_btn.set_sensitive(false);
            self.stash_btn.set_sensitive(false);
            self.attach_btn.set_sensitive(false);
            self.set_stashes(&[]);
            return;
        };

        let mut hdr = repo.current_branch.clone();
        if repo.is_unborn {
            hdr.push_str(i18n::t("preview.git.unborn_suffix"));
        }
        if repo.ahead > 0 {
            hdr.push_str(&format!(" ↑{}", repo.ahead));
        }
        if repo.behind > 0 {
            hdr.push_str(&format!(" ↓{}", repo.behind));
        }
        self.branch_label.set_label(&hdr);
        self.branch_label.set_tooltip_text(Some(&hdr));

        let has_changes = !repo.changes.is_empty();
        self.fetch_btn.set_sensitive(!repo.is_unborn);
        self.pull_btn.set_sensitive(!repo.is_unborn);
        self.push_btn.set_sensitive(!repo.is_unborn);
        self.stash_btn.set_sensitive(!repo.is_unborn);
        self.attach_btn.set_sensitive(has_changes);
        self.stash_save_btn.set_sensitive(has_changes);
    }

    pub(super) fn set_stashes(&self, stashes: &[GitStashEntry]) {
        *self.stashes.borrow_mut() = stashes.to_vec();
        self.stash_pop_btn.set_sensitive(!stashes.is_empty());

        while let Some(c) = self.stash_list.first_child() {
            self.stash_list.remove(&c);
        }

        if stashes.is_empty() {
            self.stash_list.append(
                &gtk::Label::builder()
                    .label(i18n::t("preview.git.stash_empty"))
                    .halign(gtk::Align::Start)
                    .margin_start(4)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        }

        for entry in stashes {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .css_classes(["git-stash-row"])
                .build();

            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();

            let top = if entry.branch.is_empty() {
                entry.index.clone()
            } else {
                format!("{} · {}", entry.index, entry.branch)
            };
            col.append(
                &gtk::Label::builder()
                    .label(&top)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "dim-label", "monospace"])
                    .build(),
            );
            col.append(
                &gtk::Label::builder()
                    .label(&entry.message)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .tooltip_text(&entry.message)
                    .css_classes(["caption", "heading"])
                    .build(),
            );

            let apply_btn = gtk::Button::builder()
                .icon_name("agy-circle-check-symbolic")
                .tooltip_text(i18n::t("preview.git.stash_apply_tip"))
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            {
                let idx = entry.index.clone();
                let pop = self.stash_popover.clone();
                let eh = Rc::clone(&self.event_handler);
                apply_btn.connect_clicked(move |_| {
                    pop.popdown();
                    emit_preview_event(&eh, PreviewEvent::GitStash(GitStashAction::Apply(idx.clone())));
                });
            }

            let drop_btn = gtk::Button::builder()
                .icon_name("agy-trash-symbolic")
                .tooltip_text(i18n::t("preview.git.stash_drop_tip"))
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn", "destructive-action"])
                .build();
            {
                let idx = entry.index.clone();
                let pop = self.stash_popover.clone();
                let eh = Rc::clone(&self.event_handler);
                drop_btn.connect_clicked(move |_| {
                    pop.popdown();
                    emit_preview_event(&eh, PreviewEvent::GitStash(GitStashAction::Drop(idx.clone())));
                });
            }

            row.append(&col);
            row.append(&apply_btn);
            row.append(&drop_btn);
            self.stash_list.append(&row);
        }
    }
}
