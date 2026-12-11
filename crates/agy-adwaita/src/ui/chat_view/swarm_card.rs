//! Inline Swarm Card embedded directly in the chat stream showing roles, stages, and live progress.
//! Implemented by the `swarm-transcripts` track.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{PreviewItem, PreviewObjectKind, SubagentItem, SubagentStatus, truncate_chars};
use crate::transcript::{
    SwarmPlan, TranscriptSummary, discover_child_conversation_id, load_swarm_plan,
    read_transcript_summary_cached,
};

const LIVE_POLL_INTERVAL_MS: u64 = 1500;

struct LiveActivityTarget {
    parent_session_id: String,
    lookup_key: String,
    known_child_id: Option<String>,
    fallback_text: String,
    label: gtk::Label,
}

#[derive(Clone)]
pub(super) struct InlineSwarmCard {
    container: gtk::Box,
    spinner: adw::Spinner,
    status_icon: gtk::Image,
    title_label: gtk::Label,
    goal_label: gtk::Label,
    progress_pill: gtk::Label,
    progress_bar: gtk::ProgressBar,
    chevron: gtk::Image,
    revealer: gtk::Revealer,
    body_box: gtk::Box,
    user_collapsed: Rc<Cell<bool>>,
    parent_session_id: String,
    on_open_subagent: Rc<dyn Fn(String, String)>,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    live_targets: Rc<RefCell<Vec<LiveActivityTarget>>>,
    poll_source: Rc<RefCell<Option<glib::SourceId>>>,
    has_active: Rc<Cell<bool>>,
}

impl InlineSwarmCard {
    pub(super) fn new(
        parent_session_id: String,
        on_open_subagent: Rc<dyn Fn(String, String)>,
        on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    ) -> Self {
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .halign(gtk::Align::Fill)
            .overflow(gtk::Overflow::Hidden)
            .visible(false)
            .css_classes(["step-capsule", "swarm-inline-card"])
            .build();

        let header_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .margin_top(6)
            .margin_bottom(4)
            .margin_start(10)
            .margin_end(8)
            .css_classes(["swarm-card-header"])
            .build();

        let toggle_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();

        let spinner = adw::Spinner::new();
        spinner.set_visible(false);

        let status_icon = gtk::Image::from_icon_name("agy-subagent-symbolic");
        status_icon.add_css_class("capsule-icon");

        let title_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();

        let title_label = gtk::Label::builder()
            .label("Swarm")
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["capsule-title"])
            .build();

        let goal_label = gtk::Label::builder()
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .hexpand(true)
            .width_chars(0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .visible(false)
            .css_classes(["dim-label", "caption"])
            .build();

        title_col.append(&title_label);
        title_col.append(&goal_label);

        let progress_pill = gtk::Label::builder()
            .label("0/0")
            .valign(gtk::Align::Center)
            .css_classes(["caption", "subagent-type-pill", "swarm-progress-pill"])
            .build();

        let chevron = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
        chevron.add_css_class("dim-label");

        toggle_inner.append(&spinner);
        toggle_inner.append(&status_icon);
        toggle_inner.append(&title_col);
        toggle_inner.append(&progress_pill);
        toggle_inner.append(&chevron);

        let toggle_btn = gtk::Button::builder()
            .child(&toggle_inner)
            .hexpand(true)
            .focus_on_click(false)
            .tooltip_text("Свернуть или развернуть карточку роя")
            .css_classes(["flat", "step-capsule-btn"])
            .build();

        header_bar.append(&toggle_btn);

        let progress_bar = gtk::ProgressBar::builder()
            .fraction(0.0)
            .margin_start(10)
            .margin_end(10)
            .margin_bottom(6)
            .css_classes(["swarm-progress-bar"])
            .build();

        let body_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(2)
            .margin_bottom(10)
            .margin_start(10)
            .margin_end(10)
            .css_classes(["step-capsule-body", "swarm-card-body"])
            .build();

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(150)
            .reveal_child(true)
            .child(&body_box)
            .build();

        let user_collapsed = Rc::new(Cell::new(false));
        {
            let rev = revealer.clone();
            let chev = chevron.clone();
            let uc = Rc::clone(&user_collapsed);
            toggle_btn.connect_clicked(move |_| {
                let next = !rev.reveals_child();
                rev.set_reveal_child(next);
                uc.set(!next);
                chev.set_icon_name(Some(if next {
                    "agy-chevron-down-symbolic"
                } else {
                    "agy-chevron-right-symbolic"
                }));
            });
        }

        container.append(&header_bar);
        container.append(&progress_bar);
        container.append(&revealer);

        let card = Self {
            container,
            spinner,
            status_icon,
            title_label,
            goal_label,
            progress_pill,
            progress_bar,
            chevron,
            revealer,
            body_box,
            user_collapsed,
            parent_session_id,
            on_open_subagent,
            on_open_preview,
            live_targets: Rc::new(RefCell::new(Vec::new())),
            poll_source: Rc::new(RefCell::new(None)),
            has_active: Rc::new(Cell::new(false)),
        };

        card.wire_lifecycle();
        card
    }

    pub(super) fn widget(&self) -> &gtk::Box {
        &self.container
    }

    pub(super) fn render(
        &self,
        items: &[SubagentItem],
        swarm_title: Option<&str>,
        replaying: bool,
    ) {
        while let Some(c) = self.body_box.first_child() {
            self.body_box.remove(&c);
        }
        self.live_targets.borrow_mut().clear();

        if items.is_empty() {
            self.has_active.set(false);
            self.stop_polling();
            self.container.set_visible(false);
            return;
        }

        let plan: Option<SwarmPlan> = load_swarm_plan(&self.parent_session_id);

        let active_count = if replaying {
            0
        } else {
            items.iter().filter(|s| s.status.is_active()).count()
        };
        let done_count = items
            .iter()
            .filter(|s| {
                let st = if replaying && s.status.is_active() {
                    SubagentStatus::Completed
                } else {
                    s.status
                };
                matches!(st, SubagentStatus::Completed)
            })
            .count();
        let failed_count = items
            .iter()
            .filter(|s| matches!(s.status, SubagentStatus::Failed))
            .count();
        let any_swarm = items.iter().any(|s| s.is_swarm) || plan.is_some();

        let header_title = swarm_title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or_else(|| {
                plan.as_ref()
                    .and_then(|p| p.goal.as_ref())
                    .map(|g| g.title.trim().to_string())
                    .filter(|t| !t.is_empty())
            })
            .unwrap_or_else(|| {
                if any_swarm {
                    "Swarm-команда".to_string()
                } else if items.len() == 1 {
                    "Субагент".to_string()
                } else {
                    "Субагенты".to_string()
                }
            });
        self.title_label.set_label(&header_title);

        let goal_line = plan.as_ref().and_then(|p| p.goal.as_ref()).and_then(|g| {
            let line = g.line.trim();
            if !line.is_empty() {
                Some(line.to_string())
            } else {
                let t = g.title.trim();
                if !t.is_empty() && t != header_title {
                    Some(t.to_string())
                } else {
                    None
                }
            }
        });
        if let Some(goal) = goal_line {
            self.goal_label.set_label(&goal);
            self.goal_label.set_visible(true);
        } else {
            self.goal_label.set_visible(false);
        }

        let total = items.len();
        let pill_text = if active_count > 0 {
            format!("{done_count}/{total} · {active_count} активн.")
        } else if failed_count > 0 {
            format!("{done_count}/{total} · ошибок: {failed_count}")
        } else {
            format!("{done_count}/{total} готово")
        };
        self.progress_pill.set_label(&pill_text);
        self.progress_bar
            .set_fraction((done_count as f64 / total.max(1) as f64).clamp(0.0, 1.0));

        self.spinner.set_visible(active_count > 0);
        self.status_icon.set_visible(active_count == 0);
        self.status_icon.remove_css_class("tool-status-ok");
        self.status_icon.remove_css_class("tool-status-fail");
        if active_count == 0 {
            if failed_count > 0 {
                self.status_icon.set_icon_name(Some("agy-alert-circle-symbolic"));
                self.status_icon.add_css_class("tool-status-fail");
            } else {
                self.status_icon.set_icon_name(Some("agy-subagent-symbolic"));
                self.status_icon.add_css_class("tool-status-ok");
            }
        }

        if !self.user_collapsed.get() {
            self.revealer.set_reveal_child(true);
            self.chevron.set_icon_name(Some("agy-chevron-down-symbolic"));
        }

        // Group workers by SwarmPlan threads when available, otherwise flat list.
        let mut rendered_indices: HashSet<usize> = HashSet::new();
        if let Some(plan_ref) = &plan
            && !plan_ref.threads.is_empty()
        {
            for thread in &plan_ref.threads {
                let mut matched = Vec::new();
                for (idx, sa) in items.iter().enumerate() {
                    if rendered_indices.contains(&idx) {
                        continue;
                    }
                    let matches_thread = thread.tasks.iter().any(|t| {
                        sa.roster_name.as_deref() == Some(t.as_str()) || sa.role == *t
                    });
                    if matches_thread {
                        rendered_indices.insert(idx);
                        matched.push(sa);
                    }
                }
                if matched.is_empty() {
                    continue;
                }

                let stage_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(4)
                    .css_classes(["swarm-thread-group"])
                    .build();

                let stage_hdr = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(1)
                    .margin_top(2)
                    .css_classes(["swarm-thread-header"])
                    .build();
                let st_title = if thread.title.trim().is_empty() {
                    thread.id.as_str()
                } else {
                    thread.title.trim()
                };
                stage_hdr.append(
                    &gtk::Label::builder()
                        .label(st_title)
                        .halign(gtk::Align::Start)
                        .xalign(0.0)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["caption", "heading", "dim-label"])
                        .build(),
                );
                if !thread.goal.trim().is_empty() {
                    stage_hdr.append(
                        &gtk::Label::builder()
                            .label(thread.goal.trim())
                            .halign(gtk::Align::Fill)
                            .xalign(0.0)
                            .hexpand(true)
                            .width_chars(0)
                            .wrap(true)
                            .wrap_mode(gtk::pango::WrapMode::WordChar)
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                }
                stage_box.append(&stage_hdr);

                for sa in matched {
                    stage_box.append(&self.build_worker_row(sa, plan.as_ref(), replaying));
                }
                self.body_box.append(&stage_box);
            }
        }

        let remaining: Vec<&SubagentItem> = items
            .iter()
            .enumerate()
            .filter(|(idx, _)| !rendered_indices.contains(idx))
            .map(|(_, sa)| sa)
            .collect();
        if !remaining.is_empty() {
            if !rendered_indices.is_empty() {
                self.body_box.append(
                    &gtk::Label::builder()
                        .label("Прочие воркеры")
                        .halign(gtk::Align::Start)
                        .css_classes(["caption", "heading", "dim-label"])
                        .build(),
                );
            }
            for sa in remaining {
                self.body_box
                    .append(&self.build_worker_row(sa, plan.as_ref(), replaying));
            }
        }

        self.has_active.set(active_count > 0);
        if active_count > 0 && self.container.is_mapped() {
            self.start_polling();
        } else if active_count == 0 {
            self.stop_polling();
        }

        self.container.set_visible(true);
    }

    fn build_worker_row(
        &self,
        sa: &SubagentItem,
        plan: Option<&SwarmPlan>,
        replaying: bool,
    ) -> gtk::Box {
        let eff_status = if replaying && sa.status.is_active() {
            SubagentStatus::Completed
        } else {
            sa.status
        };

        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .css_classes(["subagent-corner-row", "swarm-worker-row"])
            .build();

        match eff_status {
            SubagentStatus::Running => {
                row.append(&adw::Spinner::new());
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

        let lookup_key = sa
            .roster_name
            .as_deref()
            .unwrap_or(&sa.role)
            .to_string();
        let resolved_cid = sa
            .child_session_id
            .clone()
            .or_else(|| discover_child_conversation_id(&self.parent_session_id, &lookup_key));

        let transcript = resolved_cid
            .as_deref()
            .and_then(read_transcript_summary_cached);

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
                .tooltip_text(&sa.role)
                .halign(gtk::Align::Start)
                .width_chars(8)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "heading"])
                .build(),
        );

        let eff_model = sa
            .model
            .clone()
            .filter(|m| m != "inherit")
            .or_else(|| transcript.as_ref().and_then(|t| t.model.clone()));
        let badge = match (&sa.type_name, &eff_model) {
            (Some(k), Some(m)) => Some(format!("{k} · {m}")),
            (Some(k), None) => Some(k.clone()),
            (None, Some(m)) => Some(m.clone()),
            (None, None) if sa.is_swarm => Some("swarm".to_string()),
            _ => None,
        };
        if let Some(badge_txt) = badge {
            top.append(
                &gtk::Label::builder()
                    .label(&badge_txt)
                    .tooltip_text(&badge_txt)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(20)
                    .css_classes(["caption", "subagent-type-pill"])
                    .build(),
            );
        }
        col.append(&top);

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
                    .map(|s| truncate_chars(s, 86))
            });

        if let Some(desc) = task_desc {
            col.append(
                &gtk::Label::builder()
                    .label(desc)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption"])
                    .build(),
            );
        }

        let fallback_activity = sa
            .output_preview
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 72))
            .unwrap_or_else(|| match eff_status {
                SubagentStatus::Running => "Работает в фоне…".to_string(),
                SubagentStatus::Waiting => "Ожидает ответа…".to_string(),
                SubagentStatus::Completed => "Готов".to_string(),
                SubagentStatus::Failed => "Ошибка".to_string(),
                SubagentStatus::Killed => "Остановлен".to_string(),
            });

        let activity_text = format_live_activity(transcript.as_ref(), eff_status, &fallback_activity);
        let activity_lbl = gtk::Label::builder()
            .label(&activity_text)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(if eff_status.is_active() {
                vec!["caption", "todo-status-active"]
            } else {
                vec!["caption", "dim-label"]
            })
            .build();
        col.append(&activity_lbl);

        if eff_status.is_active() {
            self.live_targets.borrow_mut().push(LiveActivityTarget {
                parent_session_id: self.parent_session_id.clone(),
                lookup_key,
                known_child_id: resolved_cid.clone(),
                fallback_text: fallback_activity,
                label: activity_lbl,
            });
        }

        row.append(&col);

        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();

        if let Some(open_prev) = self.on_open_preview.clone() {
            let log_inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(4)
                .valign(gtk::Align::Center)
                .build();
            log_inner.append(&gtk::Image::from_icon_name("agy-eye-symbolic"));
            log_inner.append(
                &gtk::Label::builder()
                    .label("Лог")
                    .css_classes(["caption"])
                    .build(),
            );
            let log_btn = gtk::Button::builder()
                .child(&log_inner)
                .tooltip_text("Открыть живой транскрипт в панели предпросмотра")
                .focus_on_click(false)
                .css_classes(["flat", "capsule-mini-btn", "swarm-action-btn"])
                .build();
            let item = PreviewItem {
                id: format!("subagent-transcript:{}", sa.tool_call_id),
                title: sa.role.clone(),
                subtitle: Some(if sa.is_swarm {
                    "Swarm-воркер".into()
                } else {
                    "Субагент".into()
                }),
                icon_name: "agy-subagent-symbolic",
                badge: eff_model.clone().or_else(|| sa.type_name.clone()),
                kind: PreviewObjectKind::SubagentTranscript {
                    conversation_id: resolved_cid.clone(),
                    parent_session_id: self.parent_session_id.clone(),
                    role: sa.role.clone(),
                    roster_name: sa.roster_name.clone(),
                    type_name: sa.type_name.clone(),
                    model: eff_model,
                    prompt_preview: sa.prompt_preview.clone(),
                    output_preview: sa.output_preview.clone(),
                    is_swarm: sa.is_swarm,
                    is_active: eff_status.is_active(),
                },
            };
            log_btn.connect_clicked(move |_| open_prev(item.clone()));
            actions.append(&log_btn);
        }

        if let Some(cid) = resolved_cid {
            let chat_btn = gtk::Button::builder()
                .label("Чат →")
                .tooltip_text(format!("Открыть дочернюю сессию ACP ({cid})"))
                .focus_on_click(false)
                .css_classes(["flat", "caption", "subagent-open-btn", "swarm-action-btn"])
                .build();
            let cb = Rc::clone(&self.on_open_subagent);
            let role_owned = sa.role.clone();
            chat_btn.connect_clicked(move |_| cb(cid.clone(), role_owned.clone()));
            actions.append(&chat_btn);
        }

        row.append(&actions);
        row
    }

    fn wire_lifecycle(&self) {
        let this_map = self.clone();
        self.container.connect_map(move |_| {
            if this_map.has_active.get() {
                this_map.start_polling();
            }
        });
        let this_unmap = self.clone();
        self.container.connect_unmap(move |_| {
            this_unmap.stop_polling();
        });
    }

    fn start_polling(&self) {
        if self.poll_source.borrow().is_some() {
            return;
        }
        let weak_box = self.container.downgrade();
        let targets = Rc::clone(&self.live_targets);
        let source_slot = Rc::clone(&self.poll_source);
        let has_active = Rc::clone(&self.has_active);

        let sid = glib::timeout_add_local(Duration::from_millis(LIVE_POLL_INTERVAL_MS), move || {
            let Some(widget) = weak_box.upgrade() else {
                *source_slot.borrow_mut() = None;
                return glib::ControlFlow::Break;
            };
            if !widget.is_mapped() || !has_active.get() {
                *source_slot.borrow_mut() = None;
                return glib::ControlFlow::Break;
            }
            for t in targets.borrow().iter() {
                let cid = t.known_child_id.clone().or_else(|| {
                    discover_child_conversation_id(&t.parent_session_id, &t.lookup_key)
                });
                if let Some(cid) = cid
                    && let Some(parsed) = read_transcript_summary_cached(&cid)
                {
                    let txt =
                        format_live_activity(Some(&parsed), SubagentStatus::Running, &t.fallback_text);
                    if t.label.label() != txt {
                        t.label.set_label(&txt);
                    }
                }
            }
            glib::ControlFlow::Continue
        });
        *self.poll_source.borrow_mut() = Some(sid);
    }

    fn stop_polling(&self) {
        if let Some(sid) = self.poll_source.borrow_mut().take() {
            sid.remove();
        }
    }
}

fn format_live_activity(
    transcript: Option<&TranscriptSummary>,
    status: SubagentStatus,
    fallback: &str,
) -> String {
    transcript
        .and_then(|tr| tr.live_activity_summary(status.is_active()))
        .unwrap_or_else(|| fallback.to_string())
}
