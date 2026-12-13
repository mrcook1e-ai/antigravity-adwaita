use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{GitRepoInfo, folder_display_name};

use super::{Composer, ComposerEvent, ComposerEventHandler, emit_composer_event};

pub(super) struct GitFooterWidgets {
    pub footer_strip: gtk::Box,
    pub worktree_box: gtk::Box,
    pub branch_box: gtk::Box,
    pub git_status_box: gtk::Box,
}

/// Builds the subtle attached bottom bar (`Local · ⎇ main ▾ · • 3`, shown in Git repos).
pub(super) fn build_git_footer() -> GitFooterWidgets {
    let footer_strip = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .valign(gtk::Align::Center)
        .css_classes(["composer-footer-strip"])
        .visible(false)
        .build();

    let worktree_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();

    let branch_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .visible(false)
        .build();

    let git_spacer = gtk::Box::builder().hexpand(true).build();

    let git_status_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();

    footer_strip.append(&worktree_box);
    footer_strip.append(&branch_box);
    footer_strip.append(&git_spacer);
    footer_strip.append(&git_status_box);

    GitFooterWidgets {
        footer_strip,
        worktree_box,
        branch_box,
        git_status_box,
    }
}

impl Composer {
    /// Updates the interactive Git footer strip (`Local / Worktree · ⎇ main ▾ · • N`)
    /// from a full [`GitRepoInfo`] (including brand-new unborn repositories with zero commits).
    pub fn set_git_info(&self, info: Option<&GitRepoInfo>) {
        let next = info.cloned();
        {
            let mut cached = self.last_git_info.borrow_mut();
            if cached.as_ref() == Some(&next) {
                return;
            }
            *cached = Some(next);
        }

        self.suppress_dropdowns.set(true);
        clear_box_children(&self.worktree_box);
        clear_box_children(&self.branch_box);
        clear_box_children(&self.git_status_box);

        let Some(repo) = info else {
            self.branch_box.set_visible(false);
            self.footer_strip.set_visible(false);
            self.suppress_dropdowns.set(false);
            return;
        };

        self.build_worktree_selector(repo);
        self.build_branch_selector(repo);
        self.build_git_status_indicator(repo);

        self.branch_box.set_visible(true);
        self.footer_strip.set_visible(true);
        self.suppress_dropdowns.set(false);
    }

    fn build_worktree_selector(&self, repo: &GitRepoInfo) {
        let wt_label_text = if repo.is_secondary_worktree() {
            "Worktree"
        } else {
            i18n::t("shell.composer.git_worktree_local")
        };
        let wt_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .valign(gtk::Align::Center)
            .build();
        let wt_icon = gtk::Image::from_icon_name("agy-device-desktop-symbolic");
        wt_icon.add_css_class("dim-label");
        let wt_lbl = gtk::Label::builder()
            .label(wt_label_text)
            .css_classes(["dim-label", "caption"])
            .build();
        wt_inner.append(&wt_icon);
        wt_inner.append(&wt_lbl);

        let wt_pop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(240)
            .build();

        let wt_hdr = gtk::Label::builder()
            .label(i18n::t("shell.composer.git_worktree_header"))
            .halign(gtk::Align::Start)
            .margin_start(4)
            .margin_bottom(2)
            .css_classes(["dim-label", "caption", "heading"])
            .build();
        wt_pop_box.append(&wt_hdr);

        let wt_pop = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Top)
            .child(&wt_pop_box)
            .build();

        for wt in &repo.worktrees {
            let title = format!(
                "{}  ({})",
                folder_display_name(&wt.path),
                wt.branch.as_deref().unwrap_or("HEAD")
            );
            let btn = build_popover_check_row(&title, wt.is_current);
            let target_path = wt.path.clone();
            let eh = Rc::clone(&self.event_handler);
            let pop_c = wt_pop.clone();
            btn.connect_clicked(move |_| {
                pop_c.popdown();
                emit_composer_event(&eh, ComposerEvent::SelectWorktree(target_path.clone()));
            });
            wt_pop_box.append(&btn);
        }

        if !repo.is_unborn {
            wt_pop_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            append_create_entry_row(
                &wt_pop_box,
                &wt_pop,
                i18n::t("shell.composer.git_worktree_create_placeholder"),
                i18n::t("shell.composer.git_worktree_create_tooltip"),
                Rc::clone(&self.event_handler),
                ComposerEvent::CreateWorktree,
            );
        } else {
            let hint = gtk::Label::builder()
                .label(i18n::t("shell.composer.git_worktree_unborn_hint"))
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .margin_start(4)
                .margin_top(2)
                .css_classes(["dim-label", "caption"])
                .build();
            wt_pop_box.append(&hint);
        }

        let wt_menu_btn = gtk::MenuButton::builder()
            .child(&wt_inner)
            .popover(&wt_pop)
            .focus_on_click(false)
            .tooltip_text(i18n::t("shell.composer.git_worktree_tooltip"))
            .css_classes(["flat", "composer-git-btn"])
            .build();
        self.worktree_box.append(&wt_menu_btn);
    }

    fn build_branch_selector(&self, repo: &GitRepoInfo) {
        let curr = &repo.current_branch;
        let icon = gtk::Image::from_icon_name("agy-git-branch-symbolic");
        icon.set_pixel_size(13);
        icon.add_css_class("dim-label");
        self.branch_box.append(&icon);

        let mut list: Vec<String> = repo.branches.clone();
        if !curr.is_empty() && !list.iter().any(|b| b == curr) {
            list.insert(0, curr.clone());
        }

        let branch_label_txt = if repo.is_unborn {
            i18n::tf("shell.composer.git_branch_unborn", &[("branch", curr)])
        } else if repo.is_detached {
            format!("@{curr}")
        } else {
            curr.clone()
        };

        let branch_pop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(220)
            .build();
        let branch_pop = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Top)
            .child(&branch_pop_box)
            .build();

        for b in &list {
            let btn = build_popover_check_row(b, b == curr);
            let target = b.clone();
            let curr_owned = curr.clone();
            let eh = Rc::clone(&self.event_handler);
            let pop_c = branch_pop.clone();
            btn.connect_clicked(move |_| {
                pop_c.popdown();
                if target != curr_owned {
                    emit_composer_event(&eh, ComposerEvent::BranchChanged(target.clone()));
                }
            });
            branch_pop_box.append(&btn);
        }

        branch_pop_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        append_create_entry_row(
            &branch_pop_box,
            &branch_pop,
            i18n::t("shell.composer.git_branch_create_placeholder"),
            i18n::t("shell.composer.git_branch_create_tooltip"),
            Rc::clone(&self.event_handler),
            ComposerEvent::CreateBranch,
        );

        let br_btn_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(3)
            .valign(gtk::Align::Center)
            .build();
        br_btn_inner.append(
            &gtk::Label::builder()
                .label(&branch_label_txt)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(24)
                .css_classes(["caption"])
                .build(),
        );
        let chev = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
        chev.add_css_class("dim-label");
        br_btn_inner.append(&chev);

        let br_menu_btn = gtk::MenuButton::builder()
            .child(&br_btn_inner)
            .popover(&branch_pop)
            .focus_on_click(false)
            .tooltip_text(i18n::t("shell.composer.git_branch_tooltip"))
            .css_classes(["flat", "composer-git-btn"])
            .build();
        self.branch_box.append(&br_menu_btn);
    }

    fn build_git_status_indicator(&self, repo: &GitRepoInfo) {
        if repo.ahead > 0 || repo.behind > 0 {
            let mut sync_parts = Vec::new();
            if repo.ahead > 0 {
                sync_parts.push(format!("↑{}", repo.ahead));
            }
            if repo.behind > 0 {
                sync_parts.push(format!("↓{}", repo.behind));
            }
            let sync_lbl = gtk::Label::builder()
                .label(sync_parts.join(" "))
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(10)
                .css_classes(["dim-label", "caption", "monospace"])
                .build();
            self.git_status_box.append(&sync_lbl);
        }

        let dirty = repo.dirty_count();
        let status_label = if dirty > 0 {
            i18n::tn("shell.composer.git_dirty", dirty)
        } else {
            i18n::t("shell.composer.git_clean").to_string()
        };
        let status_btn = gtk::Button::builder()
            .label(&status_label)
            .tooltip_text(i18n::t("shell.composer.git_status_tooltip"))
            .focus_on_click(false)
            .css_classes(if dirty > 0 {
                vec!["flat", "caption", "composer-git-dirty-btn"]
            } else {
                vec!["flat", "caption", "dim-label", "composer-git-btn"]
            })
            .build();
        let eh = Rc::clone(&self.event_handler);
        status_btn.connect_clicked(move |_| {
            emit_composer_event(&eh, ComposerEvent::OpenGitPanel);
        });
        self.git_status_box.append(&status_btn);
    }
}

fn clear_box_children(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn build_popover_check_row(label: &str, is_active: bool) -> gtk::Button {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let lbl = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption"])
        .build();
    row.append(&lbl);
    if is_active {
        row.append(&gtk::Image::from_icon_name("agy-check-symbolic"));
    }
    gtk::Button::builder()
        .child(&row)
        .css_classes(["flat"])
        .build()
}

fn append_create_entry_row(
    pop_box: &gtk::Box,
    popover: &gtk::Popover,
    placeholder: &str,
    tooltip: &str,
    event_handler: ComposerEventHandler,
    make_event: fn(String) -> ComposerEvent,
) {
    let create_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .build();
    let entry = gtk::Entry::builder()
        .placeholder_text(placeholder)
        .hexpand(true)
        .build();
    let add_btn = gtk::Button::builder()
        .icon_name("agy-plus-symbolic")
        .tooltip_text(tooltip)
        .css_classes(["flat"])
        .build();
    let e_clone = entry.clone();
    let pop_c = popover.clone();
    let submit = Rc::new(move || {
        let name = e_clone.text().trim().to_string();
        if !name.is_empty() {
            pop_c.popdown();
            emit_composer_event(&event_handler, make_event(name));
        }
    });
    let s1 = Rc::clone(&submit);
    add_btn.connect_clicked(move |_| s1());
    let s2 = Rc::clone(&submit);
    entry.connect_activate(move |_| s2());
    create_row.append(&entry);
    create_row.append(&add_btn);
    pop_box.append(&create_row);
}
