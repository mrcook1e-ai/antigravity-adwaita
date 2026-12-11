use std::cell::Cell;
use std::rc::{Rc, Weak};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{PreviewItem, PreviewObjectKind, SubagentItem, SubagentStatus, truncate_chars};
use crate::transcript::discover_child_conversation_id;

/// Corner-pinned floating dock rendered over the top-right corner of [`super::ChatView`] for active
/// and recent spawned subagents / `swarm` workers (`invoke_subagent`, `swarm`, `Agent`, `Task`),
/// keeping the chat stream clean while making live background workers immediately visible.
#[derive(Clone)]
pub(super) struct SubagentCornerDock {
    pub(super) container: gtk::Box,
    spinner: adw::Spinner,
    status_icon: gtk::Image,
    title_label: gtk::Label,
    dismiss_btn: gtk::Button,
    chevron: gtk::Image,
    revealer: gtk::Revealer,
    rows_box: gtk::Box,
    user_collapsed: Rc<Cell<bool>>,
    dismissed: Rc<Cell<bool>>,
    on_open_subagent: Rc<dyn Fn(String, String)>,
    on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
}

#[derive(Clone)]
pub(super) struct WeakSubagentCornerDock {
    container: glib::WeakRef<gtk::Box>,
    spinner: glib::WeakRef<adw::Spinner>,
    status_icon: glib::WeakRef<gtk::Image>,
    title_label: glib::WeakRef<gtk::Label>,
    dismiss_btn: glib::WeakRef<gtk::Button>,
    chevron: glib::WeakRef<gtk::Image>,
    revealer: glib::WeakRef<gtk::Revealer>,
    rows_box: glib::WeakRef<gtk::Box>,
    user_collapsed: Weak<Cell<bool>>,
    dismissed: Weak<Cell<bool>>,
    on_open_subagent: Weak<dyn Fn(String, String)>,
    on_preview: Option<Weak<dyn Fn(PreviewItem)>>,
}

impl WeakSubagentCornerDock {
    pub(super) fn upgrade(&self) -> Option<SubagentCornerDock> {
        let on_preview = match &self.on_preview {
            Some(w) => Some(w.upgrade()?),
            None => None,
        };
        Some(SubagentCornerDock {
            container: self.container.upgrade()?,
            spinner: self.spinner.upgrade()?,
            status_icon: self.status_icon.upgrade()?,
            title_label: self.title_label.upgrade()?,
            dismiss_btn: self.dismiss_btn.upgrade()?,
            chevron: self.chevron.upgrade()?,
            revealer: self.revealer.upgrade()?,
            rows_box: self.rows_box.upgrade()?,
            user_collapsed: self.user_collapsed.upgrade()?,
            dismissed: self.dismissed.upgrade()?,
            on_open_subagent: self.on_open_subagent.upgrade()?,
            on_preview,
        })
    }
}

impl SubagentCornerDock {
    pub(super) fn new(
        on_open_subagent: Rc<dyn Fn(String, String)>,
        on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    ) -> Self {
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .margin_top(10)
            .margin_end(26)
            .overflow(gtk::Overflow::Hidden)
            .visible(false)
            .css_classes(["subagent-corner-dock"])
            .build();

        let header_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["subagent-dock-header"])
            .build();

        let toggle_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();

        let spinner = adw::Spinner::new();
        spinner.set_visible(false);

        let status_icon = gtk::Image::from_icon_name("agy-users-symbolic");
        status_icon.add_css_class("capsule-icon");

        let title_label = gtk::Label::builder()
            .label("Субагенты")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();

        let chevron = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
        chevron.add_css_class("dim-label");

        toggle_inner.append(&spinner);
        toggle_inner.append(&status_icon);
        toggle_inner.append(&title_label);
        toggle_inner.append(&chevron);

        let toggle_btn = gtk::Button::builder()
            .child(&toggle_inner)
            .hexpand(true)
            .focus_on_click(false)
            .tooltip_text("Показать или скрыть список субагентов")
            .css_classes(["flat", "subagent-dock-toggle"])
            .build();

        let dismiss_btn = gtk::Button::builder()
            .icon_name("agy-x-symbolic")
            .focus_on_click(false)
            .visible(false)
            .tooltip_text("Скрыть плашку завершённых субагентов")
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        header_bar.append(&toggle_btn);
        header_bar.append(&dismiss_btn);

        let rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .margin_top(4)
            .margin_bottom(8)
            .margin_start(8)
            .margin_end(8)
            .width_request(300)
            .build();

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(248)
            .child(&rows_box)
            .build();

        let body_wrap = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["subagent-dock-body"])
            .build();
        body_wrap.append(&scroller);

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(true)
            .child(&body_wrap)
            .build();

        let user_collapsed = Rc::new(Cell::new(false));
        let dismissed = Rc::new(Cell::new(false));

        {
            let rev = revealer.downgrade();
            let chev = chevron.downgrade();
            let uc = Rc::clone(&user_collapsed);
            toggle_btn.connect_clicked(move |_| {
                let (Some(rev_w), Some(chev_w)) = (rev.upgrade(), chev.upgrade()) else {
                    return;
                };
                let next = !rev_w.reveals_child();
                rev_w.set_reveal_child(next);
                uc.set(!next);
                chev_w.set_icon_name(Some(if next {
                    "agy-chevron-down-symbolic"
                } else {
                    "agy-chevron-right-symbolic"
                }));
            });
        }

        {
            let cont = container.downgrade();
            let dis = Rc::clone(&dismissed);
            dismiss_btn.connect_clicked(move |_| {
                dis.set(true);
                if let Some(cont_w) = cont.upgrade() {
                    cont_w.set_visible(false);
                }
            });
        }

        container.append(&header_bar);
        container.append(&revealer);

        Self {
            container,
            spinner,
            status_icon,
            title_label,
            dismiss_btn,
            chevron,
            revealer,
            rows_box,
            user_collapsed,
            dismissed,
            on_open_subagent,
            on_preview,
        }
    }

    pub(super) fn downgrade(&self) -> WeakSubagentCornerDock {
        WeakSubagentCornerDock {
            container: self.container.downgrade(),
            spinner: self.spinner.downgrade(),
            status_icon: self.status_icon.downgrade(),
            title_label: self.title_label.downgrade(),
            dismiss_btn: self.dismiss_btn.downgrade(),
            chevron: self.chevron.downgrade(),
            revealer: self.revealer.downgrade(),
            rows_box: self.rows_box.downgrade(),
            user_collapsed: Rc::downgrade(&self.user_collapsed),
            dismissed: Rc::downgrade(&self.dismissed),
            on_open_subagent: Rc::downgrade(&self.on_open_subagent),
            on_preview: self.on_preview.as_ref().map(Rc::downgrade),
        }
    }

    pub(super) fn render(
        &self,
        items: &[SubagentItem],
        swarm_title: Option<&str>,
        replaying: bool,
    ) {
        while let Some(c) = self.rows_box.first_child() {
            self.rows_box.remove(&c);
        }

        if items.is_empty() {
            self.container.set_visible(false);
            return;
        }

        let active_count = if replaying {
            0
        } else {
            items.iter().filter(|s| s.status.is_active()).count()
        };
        // On replayed historical chats with no active workers, don't float a redundant
        // corner overlay over chat text (the inline Swarm Card & right-pane Agent tab remain).
        if replaying && active_count == 0 {
            self.container.set_visible(false);
            return;
        }
        if active_count > 0 {
            self.dismissed.set(false);
        }
        if self.dismissed.get() {
            self.container.set_visible(false);
            return;
        }

        let failed_count = items
            .iter()
            .filter(|s| matches!(s.status, SubagentStatus::Failed))
            .count();
        let any_swarm = items.iter().any(|s| s.is_swarm);
        let prefix = match swarm_title.filter(|t| !t.trim().is_empty()) {
            Some(t) => truncate_chars(t.trim(), 22),
            None if any_swarm => "Swarm".to_string(),
            None if items.len() == 1 => "Субагент".to_string(),
            None => "Субагенты".to_string(),
        };

        let summary = if active_count > 0 {
            if items.len() == 1 {
                format!("{prefix} · работает")
            } else {
                format!("{prefix} · {active_count}/{} работают", items.len())
            }
        } else if failed_count > 0 {
            format!("{prefix} · ошибок: {failed_count}")
        } else if items.len() == 1 {
            format!("{prefix} · готов")
        } else {
            format!("{prefix} · {} готовы", items.len())
        };
        self.title_label.set_label(&summary);

        self.spinner.set_visible(active_count > 0);
        self.status_icon.set_visible(active_count == 0);
        self.status_icon.remove_css_class("tool-status-ok");
        self.status_icon.remove_css_class("tool-status-fail");
        if active_count == 0 {
            if failed_count > 0 {
                self.status_icon.set_icon_name(Some("agy-alert-circle-symbolic"));
                self.status_icon.add_css_class("tool-status-fail");
            } else {
                self.status_icon.set_icon_name(Some("agy-users-symbolic"));
                self.status_icon.add_css_class("tool-status-ok");
            }
        }
        self.dismiss_btn.set_visible(active_count == 0);

        if active_count > 0 && !self.user_collapsed.get() {
            self.revealer.set_reveal_child(true);
            self.chevron.set_icon_name(Some("agy-chevron-down-symbolic"));
        } else if active_count == 0 && !self.user_collapsed.get() {
            self.revealer.set_reveal_child(false);
            self.chevron.set_icon_name(Some("agy-chevron-right-symbolic"));
        }

        for sa in items {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(7)
                .valign(gtk::Align::Center)
                .css_classes(["subagent-corner-row"])
                .build();

            let eff_status = if replaying && sa.status.is_active() {
                SubagentStatus::Completed
            } else {
                sa.status
            };

            match eff_status {
                SubagentStatus::Running => {
                    let sp = adw::Spinner::new();
                    row.append(&sp);
                }
                SubagentStatus::Waiting => {
                    let ic = gtk::Image::from_icon_name("agy-player-pause-symbolic");
                    ic.add_css_class("warning");
                    row.append(&ic);
                }
                SubagentStatus::Failed => {
                    let ic = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
                    ic.add_css_class("tool-status-fail");
                    row.append(&ic);
                }
                SubagentStatus::Killed => {
                    let ic = gtk::Image::from_icon_name("agy-circle-x-symbolic");
                    ic.add_css_class("dim-label");
                    row.append(&ic);
                }
                SubagentStatus::Completed => {
                    let ic = gtk::Image::from_icon_name("agy-circle-check-symbolic");
                    ic.add_css_class("tool-status-ok");
                    row.append(&ic);
                }
            }

            let text_col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();

            let top_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(5)
                .valign(gtk::Align::Center)
                .build();

            top_row.append(
                &gtk::Label::builder()
                    .label(&sa.role)
                    .tooltip_text(&sa.role)
                    .halign(gtk::Align::Start)
                    .hexpand(true)
                    .width_chars(8)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "heading"])
                    .build(),
            );

            let badge = match (&sa.type_name, &sa.model) {
                (Some(k), Some(m)) if m != "inherit" => Some(format!("{k}·{m}")),
                (Some(k), _) => Some(k.clone()),
                (None, Some(m)) if m != "inherit" => Some(m.clone()),
                (None, _) if sa.is_swarm => Some("swarm".to_string()),
                _ => None,
            };
            if let Some(badge_txt) = badge {
                top_row.append(
                    &gtk::Label::builder()
                        .label(&badge_txt)
                        .tooltip_text(&badge_txt)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .max_width_chars(14)
                        .css_classes(["caption", "subagent-type-pill"])
                        .build(),
                );
            }
            text_col.append(&top_row);

            let sub_text = match (&sa.output_preview, &sa.prompt_preview) {
                (Some(out), _) if !out.trim().is_empty() => truncate_chars(out.trim(), 56),
                (_, Some(pr)) if !pr.trim().is_empty() => truncate_chars(pr.trim(), 56),
                _ => match eff_status {
                    SubagentStatus::Running => "Работает в фоне…".to_string(),
                    SubagentStatus::Waiting => "Ожидает ответа…".to_string(),
                    SubagentStatus::Completed => "Готов".to_string(),
                    SubagentStatus::Failed => "Ошибка".to_string(),
                    SubagentStatus::Killed => "Остановлен".to_string(),
                },
            };
            text_col.append(
                &gtk::Label::builder()
                    .label(&sub_text)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );

            row.append(&text_col);

            let lookup_key = sa.roster_name.as_deref().unwrap_or(&sa.role);
            let resolved_cid = sa.child_session_id.clone().or_else(|| {
                if sa.parent_session_id.is_empty() {
                    None
                } else {
                    discover_child_conversation_id(&sa.parent_session_id, lookup_key)
                }
            });

            if let Some(open_prev) = self.on_preview.clone() {
                let eye_btn = gtk::Button::builder()
                    .icon_name("agy-eye-symbolic")
                    .tooltip_text("Открыть живой транскрипт субагента")
                    .valign(gtk::Align::Center)
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "capsule-mini-btn"])
                    .build();
                let sa_clone = sa.clone();
                let cid_for_log = resolved_cid.clone();
                let is_active = eff_status.is_active();
                eye_btn.connect_clicked(move |_| {
                    let model = sa_clone
                        .model
                        .clone()
                        .filter(|m| !m.trim().is_empty() && m != "inherit");
                    open_prev(PreviewItem {
                        id: format!("subagent-transcript:{}", sa_clone.tool_call_id),
                        title: sa_clone.role.clone(),
                        subtitle: Some(if sa_clone.is_swarm {
                            "Swarm-воркер".into()
                        } else {
                            "Субагент".into()
                        }),
                        icon_name: "agy-subagent-symbolic",
                        badge: model.clone().or_else(|| sa_clone.type_name.clone()),
                        kind: PreviewObjectKind::SubagentTranscript {
                            conversation_id: cid_for_log.clone(),
                            parent_session_id: sa_clone.parent_session_id.clone(),
                            role: sa_clone.role.clone(),
                            roster_name: sa_clone.roster_name.clone(),
                            type_name: sa_clone.type_name.clone(),
                            model,
                            prompt_preview: sa_clone.prompt_preview.clone(),
                            output_preview: sa_clone.output_preview.clone(),
                            is_swarm: sa_clone.is_swarm,
                            is_active,
                        },
                    });
                });
                row.append(&eye_btn);
            }

            if let Some(child_sid) = resolved_cid {
                let open_btn = gtk::Button::builder()
                    .icon_name("agy-arrow-right-symbolic")
                    .tooltip_text(format!("Открыть сессию ACP ({child_sid})"))
                    .valign(gtk::Align::Center)
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "subagent-open-btn"])
                    .build();
                let cb = Rc::clone(&self.on_open_subagent);
                let role_owned = sa.role.clone();
                open_btn.connect_clicked(move |_| cb(child_sid.clone(), role_owned.clone()));
                row.append(&open_btn);
            }

            self.rows_box.append(&row);
        }

        self.container.set_visible(true);
    }
}
