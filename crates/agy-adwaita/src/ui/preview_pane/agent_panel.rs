use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{
    PreviewItem, PreviewObjectKind, RightModuleId, SubagentItem, SubagentStatus, TodoItem,
    TodoStatus, truncate_chars,
};
use crate::transcript::{
    SwarmPlan, discover_child_conversation_id, load_swarm_plan, read_transcript,
};

use super::{PreviewEvent, PreviewEventHandler, PreviewPane, build_empty_placeholder};

const SWARM_BOARD_SUMMARY_NAME: &str = "swarm-board-summary";

pub(super) struct AgentPanelWidgets {
    pub scroll: gtk::ScrolledWindow,
    pub empty: gtk::Box,
    pub todo_section: gtk::Box,
    pub todo_hdr: gtk::Label,
    pub todo_box: gtk::Box,
    pub subagents_section: gtk::Box,
    pub subagents_hdr: gtk::Label,
    pub subagents_list: gtk::ListBox,
}

pub(super) fn build_agent_panel() -> AgentPanelWidgets {
    let agent_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(10)
        .margin_bottom(14)
        .margin_start(10)
        .margin_end(10)
        .vexpand(true)
        .build();

    let agent_empty = build_empty_placeholder(
        "agy-subagent-symbolic",
        "Нет задач и субагентов",
        "План шагов (Todo) и запущенные субагенты активной сессии появятся здесь.",
    );

    let agent_todo_section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .visible(false)
        .build();
    let agent_todo_hdr = gtk::Label::builder()
        .label("План агента")
        .halign(gtk::Align::Start)
        .css_classes(["caption", "heading", "dim-label"])
        .build();
    let agent_todo_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(5)
        .css_classes(["plan-box"])
        .build();
    agent_todo_section.append(&agent_todo_hdr);
    agent_todo_section.append(&agent_todo_box);

    let agent_subagents_section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .visible(false)
        .build();
    let agent_subagents_hdr = gtk::Label::builder()
        .label("Субагенты")
        .halign(gtk::Align::Start)
        .css_classes(["caption", "heading", "dim-label"])
        .build();
    let agent_subagents_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["navigation-sidebar", "preview-objects-list", "swarm-board-list"])
        .build();
    agent_subagents_section.append(&agent_subagents_hdr);
    agent_subagents_section.append(&agent_subagents_list);

    agent_content.append(&agent_empty);
    agent_content.append(&agent_todo_section);
    agent_content.append(&agent_subagents_section);

    let agent_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(&agent_content)
        .build();

    AgentPanelWidgets {
        scroll: agent_scroll,
        empty: agent_empty,
        todo_section: agent_todo_section,
        todo_hdr: agent_todo_hdr,
        todo_box: agent_todo_box,
        subagents_section: agent_subagents_section,
        subagents_hdr: agent_subagents_hdr,
        subagents_list: agent_subagents_list,
    }
}

pub(super) fn wire_agent_panel(
    widgets: &AgentPanelWidgets,
    pane: &PreviewPane,
    agent_subagents: &Rc<RefCell<Vec<SubagentItem>>>,
    _event_handler: &PreviewEventHandler,
) {
    let subagents_for_sel = Rc::clone(agent_subagents);
    let pane_cb = pane.clone();

    widgets.subagents_list.connect_row_activated(move |_lb, row| {
        let name = row.widget_name();
        let Some(idx_str) = name.as_str().strip_prefix("sa:") else {
            return;
        };
        let Ok(idx) = idx_str.parse::<usize>() else {
            return;
        };
        if let Some(sa) = subagents_for_sel.borrow().get(idx).cloned() {
            let item = build_transcript_preview_item(&sa, None, None);
            pane_cb.show_item(item);
        }
    });
}

fn build_transcript_preview_item(
    sa: &SubagentItem,
    resolved_cid: Option<String>,
    resolved_model: Option<String>,
) -> PreviewItem {
    let lookup_key = sa.roster_name.as_deref().unwrap_or(&sa.role);
    let cid = resolved_cid.or_else(|| sa.child_session_id.clone()).or_else(|| {
        if sa.parent_session_id.is_empty() {
            None
        } else {
            discover_child_conversation_id(&sa.parent_session_id, lookup_key)
        }
    });
    let model = resolved_model.or_else(|| {
        sa.model
            .clone()
            .filter(|m| !m.trim().is_empty() && m != "inherit")
    });
    PreviewItem {
        id: format!("subagent-transcript:{}", sa.tool_call_id),
        title: sa.role.clone(),
        subtitle: Some(if sa.is_swarm {
            "Swarm-воркер".into()
        } else {
            "Субагент".into()
        }),
        icon_name: "agy-subagent-symbolic",
        badge: model.clone().or_else(|| sa.type_name.clone()),
        kind: PreviewObjectKind::SubagentTranscript {
            conversation_id: cid,
            parent_session_id: sa.parent_session_id.clone(),
            role: sa.role.clone(),
            roster_name: sa.roster_name.clone(),
            type_name: sa.type_name.clone(),
            model,
            prompt_preview: sa.prompt_preview.clone(),
            output_preview: sa.output_preview.clone(),
            is_swarm: sa.is_swarm,
            is_active: sa.status.is_active(),
        },
    }
}

impl PreviewPane {
    pub fn set_agent_state(
        &self,
        session_id: Option<&str>,
        swarm_title: Option<&str>,
        todos: &[TodoItem],
        subagents: &[SubagentItem],
    ) {
        while let Some(c) = self.agent_todo_box.first_child() {
            self.agent_todo_box.remove(&c);
        }
        while let Some(c) = self.agent_subagents_list.first_child() {
            self.agent_subagents_list.remove(&c);
        }
        let mut child = self.agent_subagents_section.first_child();
        while let Some(c) = child {
            let next = c.next_sibling();
            if c.widget_name() == SWARM_BOARD_SUMMARY_NAME {
                self.agent_subagents_section.remove(&c);
            }
            child = next;
        }
        *self.agent_subagents.borrow_mut() = subagents.to_vec();

        let total_items = todos.len() + subagents.len();
        self.set_module_badge(RightModuleId::Agent, Some(total_items));

        self.agent_empty.set_visible(total_items == 0);
        self.agent_todo_section.set_visible(!todos.is_empty());
        self.agent_subagents_section
            .set_visible(!subagents.is_empty());

        if !todos.is_empty() {
            let done_cnt = todos
                .iter()
                .filter(|t| matches!(t.status, TodoStatus::Done))
                .count();
            self.agent_todo_hdr
                .set_label(&format!("План агента ({done_cnt}/{})", todos.len()));
            for item in todos {
                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Start)
                    .build();
                let (marker, css) = match item.status {
                    TodoStatus::Done => ("✓", "tool-status-ok"),
                    TodoStatus::InProgress => ("●", "todo-status-active"),
                    TodoStatus::Failed => ("✕", "tool-status-fail"),
                    TodoStatus::Skipped => ("–", "dim-label"),
                    TodoStatus::Pending => ("○", "dim-label"),
                };
                row.append(
                    &gtk::Label::builder()
                        .label(marker)
                        .css_classes(["caption", css])
                        .build(),
                );
                let txt = gtk::Label::builder()
                    .label(&item.title)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .hexpand(true)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .css_classes(match item.status {
                        TodoStatus::Done | TodoStatus::Skipped => vec!["caption", "dim-label"],
                        TodoStatus::InProgress => vec!["caption", "heading"],
                        _ => vec!["caption"],
                    })
                    .build();
                row.append(&txt);
                self.agent_todo_box.append(&row);
            }
        }

        if !subagents.is_empty() {
            let plan: Option<SwarmPlan> = session_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(load_swarm_plan);

            let active_cnt = subagents.iter().filter(|s| s.status.is_active()).count();
            let done_cnt = subagents
                .iter()
                .filter(|s| matches!(s.status, SubagentStatus::Completed))
                .count();
            let any_swarm = subagents.iter().any(|s| s.is_swarm) || plan.is_some();

            self.agent_subagents_hdr.set_label(&if any_swarm {
                if active_cnt > 0 {
                    format!("Swarm-доска ({active_cnt} активн. / {})", subagents.len())
                } else {
                    format!("Swarm-доска ({done_cnt}/{})", subagents.len())
                }
            } else if active_cnt > 0 {
                format!("Субагенты ({active_cnt} активн. / {})", subagents.len())
            } else {
                format!("Субагенты ({})", subagents.len())
            });

            // Build Swarm summary + goal + progress bar card when swarm/plan is active
            if any_swarm || subagents.len() > 1 {
                let summary_card = self.build_swarm_summary_card(
                    swarm_title,
                    plan.as_ref(),
                    done_cnt,
                    active_cnt,
                    subagents.len(),
                );
                self.agent_subagents_section
                    .insert_child_after(&summary_card, Some(&self.agent_subagents_hdr));
            }

            let mut rendered_indices: HashSet<usize> = HashSet::new();
            if let Some(plan_ref) = &plan
                && !plan_ref.threads.is_empty()
            {
                for thread in &plan_ref.threads {
                    let mut matched = Vec::new();
                    for (idx, sa) in subagents.iter().enumerate() {
                        if rendered_indices.contains(&idx) {
                            continue;
                        }
                        let matches_thread = thread.tasks.iter().any(|t| {
                            sa.roster_name.as_deref() == Some(t.as_str()) || sa.role == *t
                        });
                        if matches_thread {
                            rendered_indices.insert(idx);
                            matched.push((idx, sa));
                        }
                    }
                    if matched.is_empty() {
                        continue;
                    }
                    self.agent_subagents_list
                        .append(&build_thread_header_row(thread));
                    for (idx, sa) in matched {
                        self.agent_subagents_list.append(&self.build_worker_row(
                            idx,
                            sa,
                            session_id,
                            plan.as_ref(),
                        ));
                    }
                }
            }

            let remaining: Vec<(usize, &SubagentItem)> = subagents
                .iter()
                .enumerate()
                .filter(|(idx, _)| !rendered_indices.contains(idx))
                .collect();
            if !remaining.is_empty() {
                if !rendered_indices.is_empty() {
                    let sep_lbl = gtk::Label::builder()
                        .label("Прочие воркеры")
                        .halign(gtk::Align::Start)
                        .margin_top(6)
                        .margin_start(6)
                        .css_classes(["caption", "heading", "dim-label"])
                        .build();
                    self.agent_subagents_list.append(
                        &gtk::ListBoxRow::builder()
                            .child(&sep_lbl)
                            .activatable(false)
                            .selectable(false)
                            .build(),
                    );
                }
                for (idx, sa) in remaining {
                    self.agent_subagents_list.append(&self.build_worker_row(
                        idx,
                        sa,
                        session_id,
                        plan.as_ref(),
                    ));
                }
            }
        }
    }

    fn build_swarm_summary_card(
        &self,
        swarm_title: Option<&str>,
        plan: Option<&SwarmPlan>,
        done_cnt: usize,
        active_cnt: usize,
        total: usize,
    ) -> gtk::Box {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["step-card", "swarm-board-summary"])
            .build();
        card.set_widget_name(SWARM_BOARD_SUMMARY_NAME);

        let title = swarm_title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or_else(|| {
                plan.and_then(|p| p.goal.as_ref())
                    .map(|g| g.title.trim().to_string())
                    .filter(|t| !t.is_empty())
            })
            .unwrap_or_else(|| "Координация воркеров".to_string());

        let hdr_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        hdr_row.append(
            &gtk::Label::builder()
                .label(&title)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading", "caption"])
                .build(),
        );
        let badge_txt = if active_cnt > 0 {
            format!("{done_cnt}/{total} · {active_cnt} в работе")
        } else {
            format!("{done_cnt}/{total}")
        };
        hdr_row.append(
            &gtk::Label::builder()
                .label(badge_txt)
                .css_classes(["caption", "subagent-type-pill"])
                .build(),
        );
        card.append(&hdr_row);

        if let Some(goal) = plan.and_then(|p| p.goal.as_ref()) {
            let line = goal.line.trim();
            let sub = if !line.is_empty() {
                Some(line)
            } else if !goal.title.trim().is_empty() && goal.title.trim() != title {
                Some(goal.title.trim())
            } else {
                None
            };
            if let Some(goal_txt) = sub {
                card.append(
                    &gtk::Label::builder()
                        .label(goal_txt)
                        .halign(gtk::Align::Start)
                        .xalign(0.0)
                        .wrap(true)
                        .wrap_mode(gtk::pango::WrapMode::WordChar)
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }
        }

        let bar = gtk::ProgressBar::builder()
            .fraction((done_cnt as f64 / total.max(1) as f64).clamp(0.0, 1.0))
            .css_classes(["swarm-progress-bar"])
            .build();
        card.append(&bar);

        card
    }

    fn build_worker_row(
        &self,
        idx: usize,
        sa: &SubagentItem,
        session_id: Option<&str>,
        plan: Option<&SwarmPlan>,
    ) -> gtk::ListBoxRow {
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .css_classes(["swarm-board-worker"])
            .build();

        let top_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Start)
            .build();

        match sa.status {
            SubagentStatus::Running => {
                top_row.append(&adw::Spinner::new());
            }
            SubagentStatus::Waiting => {
                let ic = gtk::Image::from_icon_name("agy-player-pause-symbolic");
                ic.add_css_class("warning");
                top_row.append(&ic);
            }
            SubagentStatus::Failed => {
                let ic = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
                ic.add_css_class("tool-status-fail");
                top_row.append(&ic);
            }
            SubagentStatus::Killed => {
                let ic = gtk::Image::from_icon_name("agy-circle-x-symbolic");
                ic.add_css_class("dim-label");
                top_row.append(&ic);
            }
            SubagentStatus::Completed => {
                let ic = gtk::Image::from_icon_name("agy-circle-check-symbolic");
                ic.add_css_class("tool-status-ok");
                top_row.append(&ic);
            }
        }

        let parent_sid = if !sa.parent_session_id.is_empty() {
            sa.parent_session_id.as_str()
        } else {
            session_id.unwrap_or("")
        };
        let lookup_key = sa.roster_name.as_deref().unwrap_or(&sa.role);
        let resolved_cid = sa.child_session_id.clone().or_else(|| {
            if parent_sid.is_empty() {
                None
            } else {
                discover_child_conversation_id(parent_sid, lookup_key)
            }
        });
        let transcript = resolved_cid.as_deref().and_then(read_transcript);

        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();

        let name_line = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        name_line.append(
            &gtk::Label::builder()
                .label(&sa.role)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading", "caption"])
                .build(),
        );

        let eff_model = sa
            .model
            .clone()
            .filter(|m| m != "inherit")
            .or_else(|| transcript.as_ref().and_then(|t| t.model.clone()));
        let badge_txt = match (&sa.type_name, &eff_model) {
            (Some(k), Some(m)) => Some(format!("{k} · {m}")),
            (Some(k), None) => Some(k.clone()),
            (None, Some(m)) => Some(m.clone()),
            (None, None) if sa.is_swarm => Some("swarm".to_string()),
            _ => None,
        };
        if let Some(badge) = badge_txt {
            name_line.append(
                &gtk::Label::builder()
                    .label(truncate_chars(&badge, 24))
                    .css_classes(["caption", "subagent-type-pill"])
                    .build(),
            );
        }
        col.append(&name_line);

        let task_desc = plan
            .and_then(|p| {
                sa.roster_name
                    .as_deref()
                    .and_then(|r| p.tasks.get(r))
                    .or_else(|| p.tasks.get(&sa.role))
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                sa.prompt_preview
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_chars(s, 72))
            });
        if let Some(desc) = task_desc {
            col.append(
                &gtk::Label::builder()
                    .label(&desc)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption"])
                    .build(),
            );
        }

        let live_summary = transcript
            .as_ref()
            .and_then(|t| t.live_activity_summary(sa.status.is_active()))
            .or_else(|| {
                sa.output_preview
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_chars(s, 64))
            });
        if let Some(act) = live_summary {
            col.append(
                &gtk::Label::builder()
                    .label(&act)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(if sa.status.is_active() {
                        vec!["caption", "todo-status-active"]
                    } else {
                        vec!["caption", "dim-label"]
                    })
                    .build(),
            );
        }

        top_row.append(&col);
        outer.append(&top_row);

        // Explicit action strip: Лог, Чат, Написать, Статус, Стоп
        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .margin_start(22)
            .build();

        {
            let log_btn = gtk::Button::builder()
                .label("Лог")
                .tooltip_text("Открыть локальный транскрипт воркера в «Просмотр»")
                .focus_on_click(false)
                .css_classes(["flat", "caption", "subagent-open-btn", "swarm-action-btn"])
                .build();
            let pane_c = self.clone();
            let item = build_transcript_preview_item(sa, resolved_cid.clone(), eff_model);
            log_btn.connect_clicked(move |_| pane_c.show_item(item.clone()));
            actions.append(&log_btn);
        }

        if let Some(cid) = resolved_cid {
            let chat_btn = gtk::Button::builder()
                .label("Чат")
                .tooltip_text(format!("Открыть дочернюю сессию ACP ({cid})"))
                .focus_on_click(false)
                .css_classes(["flat", "caption", "subagent-open-btn", "swarm-action-btn"])
                .build();
            let pane_c = self.clone();
            let role_owned = sa.role.clone();
            chat_btn.connect_clicked(move |_| {
                pane_c.emit(PreviewEvent::OpenSubagent {
                    child_session_id: cid.clone(),
                    role: role_owned.clone(),
                });
            });
            actions.append(&chat_btn);
        }

        let target = sa.roster_name.as_deref().unwrap_or(&sa.role).trim();
        let write_text = if sa.is_swarm {
            format!("@{target} ")
        } else {
            format!("Передай субагенту «{target}»: ")
        };
        let status_text = if sa.is_swarm {
            format!("Проверь статус воркера @{target} и кратко доложи прогресс.")
        } else {
            format!("Проверь статус субагента «{target}» и его текущий прогресс.")
        };
        let stop_text = if sa.is_swarm {
            format!("Останови воркера @{target} (swarm kill {target}).")
        } else {
            format!("Останови субагента «{target}».")
        };

        for (label, tip, text, extra_css) in [
            (
                "Написать",
                "Вставить обращение к воркеру в поле ввода",
                write_text,
                None,
            ),
            (
                "Статус",
                "Вставить запрос статуса воркера в поле ввода",
                status_text,
                None,
            ),
            (
                "Стоп",
                "Вставить команду остановки воркера в поле ввода",
                stop_text,
                Some("tool-status-fail"),
            ),
        ] {
            let btn = gtk::Button::builder()
                .label(label)
                .tooltip_text(tip)
                .focus_on_click(false)
                .css_classes(["flat", "caption", "swarm-action-btn"])
                .build();
            if let Some(css) = extra_css {
                btn.add_css_class(css);
            }
            let pane_c = self.clone();
            btn.connect_clicked(move |_| {
                pane_c.emit(PreviewEvent::InsertComposerText(text.clone()));
            });
            actions.append(&btn);
        }

        outer.append(&actions);

        let row = gtk::ListBoxRow::builder()
            .child(&outer)
            .activatable(true)
            .tooltip_text("Нажмите, чтобы открыть транскрипт в «Просмотр»")
            .build();
        row.set_widget_name(&format!("sa:{idx}"));
        row
    }
}

fn build_thread_header_row(thread: &crate::transcript::SwarmThread) -> gtk::ListBoxRow {
    let box_el = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .margin_top(6)
        .margin_bottom(2)
        .margin_start(6)
        .margin_end(6)
        .css_classes(["swarm-thread-header"])
        .build();
    let title = if thread.title.trim().is_empty() {
        thread.id.as_str()
    } else {
        thread.title.trim()
    };
    box_el.append(
        &gtk::Label::builder()
            .label(title)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .css_classes(["caption", "heading", "dim-label"])
            .build(),
    );
    if !thread.goal.trim().is_empty() {
        box_el.append(
            &gtk::Label::builder()
                .label(thread.goal.trim())
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
    }
    gtk::ListBoxRow::builder()
        .child(&box_el)
        .activatable(false)
        .selectable(false)
        .build()
}
