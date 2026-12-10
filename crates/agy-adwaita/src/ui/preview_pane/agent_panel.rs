use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{
    PreviewItem, PreviewObjectKind, RightModuleId, SubagentItem, SubagentStatus, TodoItem,
    TodoStatus, truncate_chars,
};

use super::{
    PreviewEvent, PreviewEventHandler, PreviewPane, build_empty_placeholder, emit_preview_event,
};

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
        .css_classes(["navigation-sidebar", "preview-objects-list"])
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
    event_handler: &PreviewEventHandler,
) {
    let subagents_for_sel = Rc::clone(agent_subagents);
    let eh = Rc::clone(event_handler);
    let pane_cb = pane.clone();

    widgets.subagents_list.connect_row_activated(move |_lb, row| {
        let idx = row.index();
        if idx >= 0
            && let Some(sa) = subagents_for_sel.borrow().get(idx as usize).cloned()
        {
            if let Some(child_id) = sa.child_session_id {
                emit_preview_event(
                    &eh,
                    PreviewEvent::OpenSubagent {
                        child_session_id: child_id,
                        role: sa.role,
                    },
                );
            } else {
                let mut md = format!("### {}\n\n", sa.role);
                if let Some(t) = &sa.type_name {
                    md.push_str(&format!("- **Тип:** `{t}`\n"));
                }
                if let Some(m) = &sa.model {
                    md.push_str(&format!("- **Модель:** `{m}`\n"));
                }
                if let Some(p) = &sa.prompt_preview {
                    md.push_str(&format!("\n#### Задание\n\n{p}\n"));
                }
                if let Some(o) = &sa.output_preview {
                    md.push_str(&format!("\n#### Статус / Вывод\n\n{o}\n"));
                }
                pane_cb.show_item(PreviewItem {
                    id: format!("subagent:{}", sa.tool_call_id),
                    title: sa.role,
                    subtitle: Some(if sa.is_swarm {
                        "Swarm-воркер".into()
                    } else {
                        "Субагент".into()
                    }),
                    icon_name: "agy-subagent-symbolic",
                    badge: sa.type_name,
                    kind: PreviewObjectKind::MarkdownText { markdown: md },
                });
            }
        }
    });
}

impl PreviewPane {
    pub fn set_agent_state(
        &self,
        _session_id: Option<&str>,
        _swarm_title: Option<&str>,
        todos: &[TodoItem],
        subagents: &[SubagentItem],
    ) {
        while let Some(c) = self.agent_todo_box.first_child() {
            self.agent_todo_box.remove(&c);
        }
        while let Some(c) = self.agent_subagents_list.first_child() {
            self.agent_subagents_list.remove(&c);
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
            let active_cnt = subagents.iter().filter(|s| s.status.is_active()).count();
            self.agent_subagents_hdr.set_label(&if active_cnt > 0 {
                format!("Субагенты ({active_cnt} активн. / {})", subagents.len())
            } else {
                format!("Субагенты ({})", subagents.len())
            });
            for sa in subagents {
                let row_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Center)
                    .margin_top(5)
                    .margin_bottom(5)
                    .margin_start(6)
                    .margin_end(6)
                    .build();

                match sa.status {
                    SubagentStatus::Running => {
                        let sp = adw::Spinner::new();
                        row_box.append(&sp);
                    }
                    SubagentStatus::Waiting => {
                        let ic = gtk::Image::from_icon_name("media-playback-pause-symbolic");
                        ic.add_css_class("warning");
                        row_box.append(&ic);
                    }
                    SubagentStatus::Failed => {
                        let ic = gtk::Image::from_icon_name("dialog-error-symbolic");
                        ic.add_css_class("tool-status-fail");
                        row_box.append(&ic);
                    }
                    SubagentStatus::Killed => {
                        let ic = gtk::Image::from_icon_name("process-stop-symbolic");
                        ic.add_css_class("dim-label");
                        row_box.append(&ic);
                    }
                    SubagentStatus::Completed => {
                        let ic = gtk::Image::from_icon_name("agy-subagent-symbolic");
                        ic.add_css_class("tool-status-ok");
                        row_box.append(&ic);
                    }
                }

                let col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(2)
                    .hexpand(true)
                    .build();

                let top = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk::Align::Center)
                    .build();
                top.append(
                    &gtk::Label::builder()
                        .label(&sa.role)
                        .halign(gtk::Align::Start)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["heading", "caption"])
                        .build(),
                );
                let badge_txt = match (&sa.type_name, &sa.model) {
                    (Some(k), Some(m)) if m != "inherit" => Some(format!("{k} · {m}")),
                    (Some(k), _) => Some(k.clone()),
                    (None, Some(m)) if m != "inherit" => Some(m.clone()),
                    (None, _) if sa.is_swarm => Some("swarm".to_string()),
                    _ => None,
                };
                if let Some(badge) = badge_txt {
                    top.append(
                        &gtk::Label::builder()
                            .label(&badge)
                            .css_classes(["caption", "subagent-type-pill"])
                            .build(),
                    );
                }
                col.append(&top);

                if let Some(preview) = sa.output_preview.as_ref().or(sa.prompt_preview.as_ref()) {
                    col.append(
                        &gtk::Label::builder()
                            .label(truncate_chars(preview, 64))
                            .halign(gtk::Align::Start)
                            .ellipsize(gtk::pango::EllipsizeMode::End)
                            .css_classes(["dim-label", "caption"])
                            .build(),
                    );
                }
                row_box.append(&col);

                if sa.child_session_id.is_some() {
                    let arrow = gtk::Image::from_icon_name("go-next-symbolic");
                    arrow.add_css_class("dim-label");
                    row_box.append(&arrow);
                }

                let row = gtk::ListBoxRow::builder()
                    .child(&row_box)
                    .activatable(true)
                    .tooltip_text(if let Some(cid) = &sa.child_session_id {
                        format!("Открыть сессию субагента ({cid})")
                    } else {
                        "Нажмите, чтобы посмотреть задание и статус субагента".to_string()
                    })
                    .build();
                self.agent_subagents_list.append(&row);
            }
        }
    }
}
