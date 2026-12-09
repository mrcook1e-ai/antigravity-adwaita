use std::cell::Cell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{PreviewItem, PreviewObjectKind, SubagentItem, SubagentStatus, truncate_chars};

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

        let status_icon = gtk::Image::from_icon_name("system-users-symbolic");
        status_icon.add_css_class("capsule-icon");

        let title_label = gtk::Label::builder()
            .label("Субагенты")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();

        let chevron = gtk::Image::from_icon_name("pan-down-symbolic");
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
            .icon_name("window-close-symbolic")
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
            .width_request(276)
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
            let rev = revealer.clone();
            let chev = chevron.clone();
            let uc = Rc::clone(&user_collapsed);
            toggle_btn.connect_clicked(move |_| {
                let next = !rev.reveals_child();
                rev.set_reveal_child(next);
                uc.set(!next);
                chev.set_icon_name(Some(if next {
                    "pan-down-symbolic"
                } else {
                    "pan-end-symbolic"
                }));
            });
        }

        {
            let cont = container.clone();
            let dis = Rc::clone(&dismissed);
            dismiss_btn.connect_clicked(move |_| {
                dis.set(true);
                cont.set_visible(false);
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
                self.status_icon.set_icon_name(Some("dialog-error-symbolic"));
                self.status_icon.add_css_class("tool-status-fail");
            } else {
                self.status_icon.set_icon_name(Some("system-users-symbolic"));
                self.status_icon.add_css_class("tool-status-ok");
            }
        }
        self.dismiss_btn.set_visible(active_count == 0);

        if active_count > 0 && !self.user_collapsed.get() {
            self.revealer.set_reveal_child(true);
            self.chevron.set_icon_name(Some("pan-down-symbolic"));
        } else if active_count == 0 && !self.user_collapsed.get() {
            self.revealer.set_reveal_child(false);
            self.chevron.set_icon_name(Some("pan-end-symbolic"));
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
                    let ic = gtk::Image::from_icon_name("media-playback-pause-symbolic");
                    ic.add_css_class("warning");
                    row.append(&ic);
                }
                SubagentStatus::Failed => {
                    let ic = gtk::Image::from_icon_name("dialog-error-symbolic");
                    ic.add_css_class("tool-status-fail");
                    row.append(&ic);
                }
                SubagentStatus::Killed => {
                    let ic = gtk::Image::from_icon_name("process-stop-symbolic");
                    ic.add_css_class("dim-label");
                    row.append(&ic);
                }
                SubagentStatus::Completed => {
                    let ic = gtk::Image::from_icon_name("emblem-ok-symbolic");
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
                    .label(truncate_chars(&sa.role, 26))
                    .halign(gtk::Align::Start)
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
                        .label(truncate_chars(&badge_txt, 18))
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

            if let Some(child_sid) = &sa.child_session_id {
                let open_btn = gtk::Button::builder()
                    .icon_name("go-next-symbolic")
                    .tooltip_text(format!("Открыть сессию ({child_sid})"))
                    .valign(gtk::Align::Center)
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "subagent-open-btn"])
                    .build();
                let cb = Rc::clone(&self.on_open_subagent);
                let sid_owned = child_sid.clone();
                let role_owned = sa.role.clone();
                open_btn.connect_clicked(move |_| cb(sid_owned.clone(), role_owned.clone()));
                row.append(&open_btn);
            } else if let Some(open_prev) = self.on_preview.clone()
                && (sa.prompt_preview.is_some() || sa.output_preview.is_some())
            {
                let eye_btn = gtk::Button::builder()
                    .icon_name("view-reveal-symbolic")
                    .tooltip_text("Посмотреть задание и статус субагента")
                    .valign(gtk::Align::Center)
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "capsule-mini-btn"])
                    .build();
                let sa_clone = sa.clone();
                eye_btn.connect_clicked(move |_| {
                    let mut md = format!("### {}\n\n", sa_clone.role);
                    if let Some(t) = &sa_clone.type_name {
                        md.push_str(&format!("- **Тип:** `{t}`\n"));
                    }
                    if let Some(m) = &sa_clone.model {
                        md.push_str(&format!("- **Модель:** `{m}`\n"));
                    }
                    if let Some(p) = &sa_clone.prompt_preview {
                        md.push_str(&format!("\n#### Задание\n\n{p}\n"));
                    }
                    if let Some(o) = &sa_clone.output_preview {
                        md.push_str(&format!("\n#### Статус / Вывод\n\n{o}\n"));
                    }
                    open_prev(PreviewItem {
                        id: format!("subagent:{}", sa_clone.tool_call_id),
                        title: sa_clone.role.clone(),
                        subtitle: Some(if sa_clone.is_swarm {
                            "Swarm-воркер".into()
                        } else {
                            "Субагент".into()
                        }),
                        icon_name: "system-users-symbolic",
                        badge: sa_clone.type_name.clone(),
                        kind: PreviewObjectKind::MarkdownText { markdown: md },
                    });
                });
                row.append(&eye_btn);
            }

            self.rows_box.append(&row);
        }

        self.container.set_visible(true);
    }
}
