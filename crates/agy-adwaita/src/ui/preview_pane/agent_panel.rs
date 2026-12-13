use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;

use crate::state::{
    PreviewItem, PreviewObjectKind, RightModuleId, SubagentItem, SubagentStatus, TodoItem,
    TodoStatus,
};
use crate::transcript::{
    SwarmPlan, TranscriptSummary, discover_child_conversation_id, load_swarm_plan,
    read_transcript_summary_cached,
};
use crate::ui::swarm_style::{
    build_calls_badge, build_compact_icon_btn, build_icon_action_btn, build_model_pill,
    build_status_indicator, build_worker_avatar, clean_single_line, worker_color_class_by_index,
    worker_role_icon,
};

use super::{PreviewEvent, PreviewEventHandler, PreviewPane, build_empty_placeholder};

const SWARM_BOARD_SUMMARY_NAME: &str = "swarm-board-summary";
const AGENT_DISK_REFRESH_MIN_INTERVAL_MS: u64 = 800;

#[derive(Clone, Default)]
struct WorkerDiskSnapshot {
    resolved_cid: Option<String>,
    summary: Option<TranscriptSummary>,
}

#[derive(Default)]
struct AgentPanelCacheEntry {
    fetch_gen: u64,
    in_flight: bool,
    pending_refresh: bool,
    last_fetch_at: Option<Instant>,
    last_worker_count: usize,
    session_id: Option<String>,
    swarm_title: Option<String>,
    todos: Vec<TodoItem>,
    subagents: Vec<SubagentItem>,
    plan: Option<SwarmPlan>,
    workers: HashMap<String, WorkerDiskSnapshot>,
}

thread_local! {
    static AGENT_PANEL_CACHE: RefCell<HashMap<usize, AgentPanelCacheEntry>> =
        RefCell::new(HashMap::new());
}

fn remove_agent_cache(key: usize) {
    AGENT_PANEL_CACHE.with(|cache| {
        cache.borrow_mut().remove(&key);
    });
}

fn lookup_cached_worker(key: usize, tool_call_id: &str) -> (Option<String>, Option<String>) {
    AGENT_PANEL_CACHE.with(|cache| {
        cache
            .borrow()
            .get(&key)
            .and_then(|entry| entry.workers.get(tool_call_id))
            .map(|snap| {
                (
                    snap.resolved_cid.clone(),
                    snap.summary.as_ref().and_then(|s| s.model.clone()),
                )
            })
            .unwrap_or((None, None))
    })
}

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
    let agent_todo_hdr_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let todo_hdr_icon = gtk::Image::from_icon_name("agy-checklist-symbolic");
    todo_hdr_icon.set_pixel_size(14);
    todo_hdr_icon.add_css_class("dim-label");
    let agent_todo_hdr = gtk::Label::builder()
        .label("План агента")
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .css_classes(["caption", "heading", "dim-label"])
        .build();
    agent_todo_hdr_row.append(&todo_hdr_icon);
    agent_todo_hdr_row.append(&agent_todo_hdr);
    let agent_todo_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(5)
        .css_classes(["plan-box"])
        .build();
    agent_todo_section.append(&agent_todo_hdr_row);
    agent_todo_section.append(&agent_todo_box);

    let agent_subagents_section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .visible(false)
        .build();
    let agent_subagents_hdr_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let subagents_hdr_icon = gtk::Image::from_icon_name("agy-bee-symbolic");
    subagents_hdr_icon.set_pixel_size(14);
    subagents_hdr_icon.add_css_class("swarm-bee-tint");
    let agent_subagents_hdr = gtk::Label::builder()
        .label("Субагенты")
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .css_classes(["caption", "heading", "dim-label"])
        .build();
    agent_subagents_hdr_row.append(&subagents_hdr_icon);
    agent_subagents_hdr_row.append(&agent_subagents_hdr);
    let agent_subagents_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["navigation-sidebar", "preview-objects-list", "swarm-board-list"])
        .build();
    agent_subagents_section.append(&agent_subagents_hdr_row);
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
    let cache_key = widgets.subagents_list.as_ptr() as usize;

    widgets.subagents_list.connect_row_activated(move |_lb, row| {
        let name = row.widget_name();
        let Some(idx_str) = name.as_str().strip_prefix("sa:") else {
            return;
        };
        let Ok(idx) = idx_str.parse::<usize>() else {
            return;
        };
        if let Some(sa) = subagents_for_sel.borrow().get(idx).cloned() {
            let (cached_cid, cached_model) = lookup_cached_worker(cache_key, &sa.tool_call_id);
            let item = build_transcript_preview_item(&sa, cached_cid, cached_model);
            pane_cb.show_item(item);
        }
    });

    widgets.subagents_list.connect_destroy(move |_| {
        remove_agent_cache(cache_key);
    });
}

fn build_transcript_preview_item(
    sa: &SubagentItem,
    resolved_cid: Option<String>,
    resolved_model: Option<String>,
) -> PreviewItem {
    let cid = resolved_cid.or_else(|| sa.child_session_id.clone());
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
        let cache_key = self.agent_subagents_list.as_ptr() as usize;
        let clean_sid = session_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let should_fetch = AGENT_PANEL_CACHE.with(|cache| {
            let mut map = cache.borrow_mut();
            let entry = map.entry(cache_key).or_default();

            let session_changed = entry.session_id != clean_sid;
            if session_changed {
                entry.session_id = clean_sid.clone();
                entry.plan = None;
                entry.workers.clear();
                entry.last_fetch_at = None;
                entry.last_worker_count = 0;
                entry.in_flight = false;
                entry.pending_refresh = false;
                entry.fetch_gen = entry.fetch_gen.wrapping_add(1);
            }

            entry.swarm_title = swarm_title.map(str::to_string);
            entry.todos = todos.to_vec();
            entry.subagents = subagents.to_vec();

            if subagents.is_empty() {
                entry.plan = None;
                entry.workers.clear();
                entry.last_worker_count = 0;
                entry.pending_refresh = false;
                entry.fetch_gen = entry.fetch_gen.wrapping_add(1);
            }

            let fp = compute_agent_state_fingerprint(
                clean_sid.as_deref(),
                swarm_title,
                todos,
                subagents,
                entry.plan.as_ref(),
                &entry.workers,
            );
            if *self.agent_state_fingerprint.borrow() != Some(fp) {
                *self.agent_state_fingerprint.borrow_mut() = Some(fp);
                self.render_agent_panel(entry);
            }

            if subagents.is_empty() {
                return false;
            }
            let count_changed = entry.last_worker_count != subagents.len();
            let has_unresolved = subagents
                .iter()
                .any(|sa| !entry.workers.contains_key(&sa.tool_call_id));
            let interval_elapsed = entry
                .last_fetch_at
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(AGENT_DISK_REFRESH_MIN_INTERVAL_MS));
            if entry.in_flight {
                if count_changed || has_unresolved || session_changed {
                    entry.pending_refresh = true;
                }
                false
            } else {
                session_changed || count_changed || has_unresolved || interval_elapsed
            }
        });

        if should_fetch {
            self.spawn_agent_disk_refresh(cache_key);
        }
    }

    fn spawn_agent_disk_refresh(&self, cache_key: usize) {
        struct WorkerQuery {
            tool_call_id: String,
            parent_sid: String,
            lookup_key: String,
            known_cid: Option<String>,
        }
        struct FetchResult {
            fetch_gen: u64,
            session_id: Option<String>,
            plan: Option<SwarmPlan>,
            workers: HashMap<String, WorkerDiskSnapshot>,
        }

        let job = AGENT_PANEL_CACHE.with(|cache| {
            let mut map = cache.borrow_mut();
            let entry = map.entry(cache_key).or_default();
            if entry.subagents.is_empty() || entry.in_flight {
                return None;
            }
            entry.fetch_gen = entry.fetch_gen.wrapping_add(1);
            entry.in_flight = true;
            entry.pending_refresh = false;
            entry.last_fetch_at = Some(Instant::now());
            entry.last_worker_count = entry.subagents.len();

            let queries: Vec<WorkerQuery> = entry
                .subagents
                .iter()
                .map(|sa| {
                    let parent_sid = if !sa.parent_session_id.is_empty() {
                        sa.parent_session_id.clone()
                    } else {
                        entry.session_id.clone().unwrap_or_default()
                    };
                    let lookup_key = sa.roster_name.as_deref().unwrap_or(&sa.role).to_string();
                    let known_cid = sa.child_session_id.clone().or_else(|| {
                        entry
                            .workers
                            .get(&sa.tool_call_id)
                            .and_then(|w| w.resolved_cid.clone())
                    });
                    WorkerQuery {
                        tool_call_id: sa.tool_call_id.clone(),
                        parent_sid,
                        lookup_key,
                        known_cid,
                    }
                })
                .collect();

            Some((entry.fetch_gen, entry.session_id.clone(), queries))
        });

        let Some((my_gen, sid_opt, queries)) = job else {
            return;
        };

        let (tx, rx) = async_channel::bounded::<FetchResult>(1);
        std::thread::spawn(move || {
            let plan = sid_opt.as_deref().and_then(load_swarm_plan);
            let mut workers = HashMap::with_capacity(queries.len());
            for q in queries {
                let resolved_cid = q.known_cid.or_else(|| {
                    if q.parent_sid.is_empty() {
                        None
                    } else {
                        discover_child_conversation_id(&q.parent_sid, &q.lookup_key)
                    }
                });
                let summary = resolved_cid
                    .as_deref()
                    .and_then(read_transcript_summary_cached);
                workers.insert(
                    q.tool_call_id,
                    WorkerDiskSnapshot {
                        resolved_cid,
                        summary,
                    },
                );
            }
            let _ = tx.send_blocking(FetchResult {
                fetch_gen: my_gen,
                session_id: sid_opt,
                plan,
                workers,
            });
        });

        let pane = self.clone();
        let list_weak = self.agent_subagents_list.downgrade();
        glib::spawn_future_local(async move {
            let Ok(res) = rx.recv().await else {
                return;
            };
            if list_weak.upgrade().is_none() {
                return;
            }
            let trigger_followup = AGENT_PANEL_CACHE.with(|cache| {
                let mut map = cache.borrow_mut();
                let Some(entry) = map.get_mut(&cache_key) else {
                    return false;
                };
                if entry.fetch_gen != res.fetch_gen || entry.session_id != res.session_id {
                    return false;
                }
                entry.in_flight = false;
                entry.plan = res.plan;
                entry.workers = res.workers;

                let fp = compute_agent_state_fingerprint(
                    entry.session_id.as_deref(),
                    entry.swarm_title.as_deref(),
                    &entry.todos,
                    &entry.subagents,
                    entry.plan.as_ref(),
                    &entry.workers,
                );
                if *pane.agent_state_fingerprint.borrow() != Some(fp) {
                    *pane.agent_state_fingerprint.borrow_mut() = Some(fp);
                    pane.render_agent_panel(entry);
                }

                let followup = entry.pending_refresh && !entry.subagents.is_empty();
                entry.pending_refresh = false;
                followup
            });
            if trigger_followup {
                pane.spawn_agent_disk_refresh(cache_key);
            }
        });
    }

    fn render_agent_panel(&self, cache: &AgentPanelCacheEntry) {
        let session_id = cache.session_id.as_deref();
        let swarm_title = cache.swarm_title.as_deref();
        let todos = &cache.todos;
        let subagents = &cache.subagents;
        let plan = cache.plan.as_ref();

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
                    .valign(gtk::Align::Center)
                    .css_classes(["task-activity-step-row"])
                    .build();
                match item.status {
                    TodoStatus::Done => {
                        let ic = gtk::Image::from_icon_name("agy-circle-check-symbolic");
                        ic.set_pixel_size(14);
                        ic.add_css_class("tool-status-ok");
                        row.append(&ic);
                    }
                    TodoStatus::InProgress => {
                        let ic = gtk::Image::from_icon_name("agy-bolt-symbolic");
                        ic.set_pixel_size(13);
                        ic.add_css_class("todo-status-active");
                        row.append(&ic);
                    }
                    TodoStatus::Failed => {
                        let ic = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
                        ic.set_pixel_size(14);
                        ic.add_css_class("tool-status-fail");
                        row.append(&ic);
                    }
                    TodoStatus::Skipped => {
                        let ic = gtk::Image::from_icon_name("agy-minus-symbolic");
                        ic.set_pixel_size(13);
                        ic.add_css_class("dim-label");
                        row.append(&ic);
                    }
                    TodoStatus::Pending => {
                        let dot = gtk::Box::builder()
                            .halign(gtk::Align::Center)
                            .valign(gtk::Align::Center)
                            .css_classes(["task-step-dot-pending"])
                            .build();
                        row.append(&dot);
                    }
                }
                let txt = gtk::Label::builder()
                    .label(&item.title)
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .hexpand(true)
                    .width_chars(0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .css_classes(match item.status {
                        TodoStatus::Done | TodoStatus::Skipped => vec!["caption", "task-step-done"],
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
                    plan,
                    done_cnt,
                    active_cnt,
                    subagents.len(),
                );
                let anchor = self.agent_subagents_hdr.parent();
                self.agent_subagents_section
                    .insert_child_after(&summary_card, anchor.as_ref());
            }

            let mut rendered_indices: HashSet<usize> = HashSet::new();
            if let Some(plan_ref) = plan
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
                        let disk_info = cache.workers.get(&sa.tool_call_id);
                        self.agent_subagents_list.append(&self.build_worker_row(
                            idx,
                            sa,
                            plan,
                            disk_info,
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
                    let disk_info = cache.workers.get(&sa.tool_call_id);
                    self.agent_subagents_list.append(&self.build_worker_row(
                        idx,
                        sa,
                        plan,
                        disk_info,
                    ));
                }
            }
        }
        let _ = session_id;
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
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let sum_badge = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(false)
            .vexpand(false)
            .width_request(28)
            .height_request(28)
            .css_classes(["swarm-header-badge"])
            .build();
        let sum_ic = gtk::Image::from_icon_name("agy-bee-symbolic");
        sum_ic.set_pixel_size(14);
        sum_ic.set_halign(gtk::Align::Center);
        sum_ic.set_valign(gtk::Align::Center);
        sum_ic.set_hexpand(true);
        sum_ic.set_vexpand(true);
        sum_ic.add_css_class("swarm-bee-tint");
        sum_badge.append(&sum_ic);
        hdr_row.append(&sum_badge);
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
        let all_done = active_cnt == 0 && done_cnt == total && total > 0;
        let badge_txt = if active_cnt > 0 {
            format!("{done_cnt}/{total} · {active_cnt} в работе")
        } else {
            format!("{done_cnt}/{total}")
        };
        let pill = gtk::Label::builder()
            .label(badge_txt)
            .css_classes(if all_done {
                vec!["caption", "subagent-type-pill", "swarm-pill-done"]
            } else {
                vec!["caption", "subagent-type-pill"]
            })
            .build();
        hdr_row.append(&pill);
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
                        .halign(gtk::Align::Fill)
                        .xalign(0.0)
                        .hexpand(true)
                        .width_chars(0)
                        .wrap(true)
                        .wrap_mode(gtk::pango::WrapMode::WordChar)
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }
        }

        let bar = gtk::ProgressBar::builder()
            .fraction((done_cnt as f64 / total.max(1) as f64).clamp(0.0, 1.0))
            .css_classes(if all_done {
                vec!["swarm-progress-bar", "progress-complete"]
            } else {
                vec!["swarm-progress-bar"]
            })
            .build();
        card.append(&bar);

        card
    }

    fn build_worker_row(
        &self,
        idx: usize,
        sa: &SubagentItem,
        plan: Option<&SwarmPlan>,
        disk_info: Option<&WorkerDiskSnapshot>,
    ) -> gtk::ListBoxRow {
        let color_class = worker_color_class_by_index(idx);
        let role_icon = worker_role_icon(sa);

        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["swarm-board-worker", color_class])
            .build();

        let main_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(9)
            .valign(gtk::Align::Center)
            .build();

        let avatar = build_worker_avatar(
            role_icon,
            color_class,
            matches!(sa.status, SubagentStatus::Running),
        );
        main_row.append(&avatar);

        let resolved_cid = sa
            .child_session_id
            .clone()
            .or_else(|| disk_info.and_then(|d| d.resolved_cid.clone()));
        let transcript = disk_info.and_then(|d| d.summary.as_ref());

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
                .tooltip_text(&sa.role)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading", "caption", "swarm-worker-name", color_class])
                .build(),
        );

        name_line.append(&build_status_indicator(sa.status));

        if let Some(calls) = transcript.map(|t| t.total_tool_calls).filter(|&c| c > 0) {
            name_line.append(&build_calls_badge(calls));
        }

        let spacer = gtk::Box::builder().hexpand(true).build();
        name_line.append(&spacer);

        let eff_model = sa
            .model
            .clone()
            .filter(|m| m != "inherit")
            .or_else(|| transcript.and_then(|t| t.model.clone()));
        if let Some(m) = eff_model.as_deref() {
            name_line.append(&build_model_pill(m));
        } else if let Some(kind) = sa.type_name.as_deref().filter(|t| !sa.is_swarm && !t.is_empty()) {
            name_line.append(
                &gtk::Label::builder()
                    .label(kind)
                    .tooltip_text(kind)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(16)
                    .css_classes(["caption", "subagent-type-pill"])
                    .build(),
            );
        }
        col.append(&name_line);

        let desc_line = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();

        let task_desc = plan
            .and_then(|p| {
                sa.roster_name
                    .as_deref()
                    .and_then(|r| p.tasks.get(r))
                    .or_else(|| p.tasks.get(&sa.role))
            })
            .map(|s| clean_single_line(s, 96))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                sa.prompt_preview
                    .as_deref()
                    .map(|s| clean_single_line(s, 96))
                    .filter(|s| !s.is_empty())
            });
        if let Some(desc) = task_desc {
            desc_line.append(
                &gtk::Label::builder()
                    .label(&desc)
                    .tooltip_text(&desc)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .hexpand(true)
                    .width_chars(0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "swarm-worker-desc"])
                    .build(),
            );
        } else {
            desc_line.append(&gtk::Box::builder().hexpand(true).build());
        }

        // Compact inline inspect buttons right on the 2nd line (zero wasted vertical space!)
        let inline_actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();
        {
            let log_btn = build_compact_icon_btn(
                "agy-eye-symbolic",
                "Открыть транскрипт воркера в «Просмотр»",
                &[],
            );
            let pane_c = self.clone();
            let item = build_transcript_preview_item(sa, resolved_cid.clone(), eff_model);
            log_btn.connect_clicked(move |_| pane_c.show_item(item.clone()));
            inline_actions.append(&log_btn);
        }
        if let Some(cid) = resolved_cid {
            let chat_btn = build_compact_icon_btn(
                "agy-message-circle-symbolic",
                &format!("Открыть дочернюю сессию ACP ({cid})"),
                &[],
            );
            let pane_c = self.clone();
            let role_owned = sa.role.clone();
            chat_btn.connect_clicked(move |_| {
                pane_c.emit(PreviewEvent::OpenSubagent {
                    child_session_id: cid.clone(),
                    role: role_owned.clone(),
                });
            });
            inline_actions.append(&chat_btn);
        }
        desc_line.append(&inline_actions);
        col.append(&desc_line);

        // Live activity + coordinator controls ONLY when actively running
        if sa.status.is_active() {
            if let Some(act) = transcript
                .and_then(|t| t.live_activity_summary(true))
                .or_else(|| {
                    sa.output_preview
                        .as_deref()
                        .map(|s| clean_single_line(s, 72))
                        .filter(|s| !s.is_empty())
                })
            {
                let act_row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(4)
                    .valign(gtk::Align::Center)
                    .build();
                let act_ic = gtk::Image::from_icon_name("agy-bolt-symbolic");
                act_ic.set_pixel_size(11);
                act_ic.add_css_class("todo-status-active");
                act_row.append(&act_ic);
                act_row.append(
                    &gtk::Label::builder()
                        .label(&act)
                        .halign(gtk::Align::Start)
                        .xalign(0.0)
                        .width_chars(0)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["caption", "todo-status-active"])
                        .build(),
                );
                col.append(&act_row);
            }
        }

        main_row.append(&col);
        outer.append(&main_row);

        if sa.status.is_active() {
            let live_actions = gtk::FlowBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .homogeneous(false)
                .halign(gtk::Align::Start)
                .column_spacing(6)
                .row_spacing(4)
                .min_children_per_line(1)
                .max_children_per_line(4)
                .margin_start(37)
                .build();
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

            for (icon, label, tip, text, extra_css) in [
                (
                    "agy-edit-symbolic",
                    "Написать",
                    "Вставить обращение к воркеру в поле ввода",
                    write_text,
                    None,
                ),
                (
                    "agy-radar-symbolic",
                    "Статус",
                    "Вставить запрос статуса воркера в поле ввода",
                    status_text,
                    None,
                ),
                (
                    "agy-player-stop-symbolic",
                    "Стоп",
                    "Вставить команду остановки воркера в поле ввода",
                    stop_text,
                    Some("tool-status-fail"),
                ),
            ] {
                let extra: Vec<&str> = extra_css.into_iter().collect();
                let btn = build_icon_action_btn(icon, label, tip, &extra);
                let pane_c = self.clone();
                btn.connect_clicked(move |_| {
                    pane_c.emit(PreviewEvent::InsertComposerText(text.clone()));
                });
                let child = gtk::FlowBoxChild::builder()
                    .child(&btn)
                    .halign(gtk::Align::Start)
                    .focusable(false)
                    .build();
                live_actions.append(&child);
            }
            outer.append(&live_actions);
        }

        let row = gtk::ListBoxRow::builder()
            .child(&outer)
            .activatable(true)
            .tooltip_text("Нажмите, чтобы открыть транскрипт в «Просмотр»")
            .css_classes(["swarm-board-list-row"])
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
    let title_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(5)
        .valign(gtk::Align::Center)
        .build();
    let hex_ic = gtk::Image::from_icon_name("agy-hexagons-symbolic");
    hex_ic.set_pixel_size(13);
    hex_ic.add_css_class("dim-label");
    title_row.append(&hex_ic);
    title_row.append(
        &gtk::Label::builder()
            .label(title)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading", "dim-label"])
            .build(),
    );
    box_el.append(&title_row);
    if !thread.goal.trim().is_empty() {
        box_el.append(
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
    gtk::ListBoxRow::builder()
        .child(&box_el)
        .activatable(false)
        .selectable(false)
        .build()
}

fn compute_agent_state_fingerprint(
    session_id: Option<&str>,
    swarm_title: Option<&str>,
    todos: &[TodoItem],
    subagents: &[SubagentItem],
    plan: Option<&SwarmPlan>,
    workers: &HashMap<String, WorkerDiskSnapshot>,
) -> u64 {
    let mut h = DefaultHasher::new();
    session_id.hash(&mut h);
    swarm_title.hash(&mut h);
    todos.len().hash(&mut h);
    for t in todos {
        t.title.hash(&mut h);
        std::mem::discriminant(&t.status).hash(&mut h);
    }
    subagents.len().hash(&mut h);
    for sa in subagents {
        sa.tool_call_id.hash(&mut h);
        sa.role.hash(&mut h);
        sa.roster_name.hash(&mut h);
        sa.model.hash(&mut h);
        sa.child_session_id.hash(&mut h);
        sa.prompt_preview.hash(&mut h);
        sa.output_preview.hash(&mut h);
        sa.is_swarm.hash(&mut h);
        std::mem::discriminant(&sa.status).hash(&mut h);
        if let Some(snap) = workers.get(&sa.tool_call_id) {
            snap.resolved_cid.hash(&mut h);
            if let Some(sum) = &snap.summary {
                sum.model.hash(&mut h);
                sum.total_tool_calls.hash(&mut h);
                sum.current_activity.hash(&mut h);
                sum.byte_offset.hash(&mut h);
                sum.latest_steps.len().hash(&mut h);
                for step in &sum.latest_steps {
                    step.title.hash(&mut h);
                    std::mem::discriminant(&step.status).hash(&mut h);
                }
            }
        }
    }
    if let Some(p) = plan {
        true.hash(&mut h);
        if let Some(g) = &p.goal {
            g.title.hash(&mut h);
            g.line.hash(&mut h);
        }
        p.threads.len().hash(&mut h);
        for th in &p.threads {
            th.id.hash(&mut h);
            th.title.hash(&mut h);
            th.goal.hash(&mut h);
            th.tasks.hash(&mut h);
        }
        p.tasks.len().hash(&mut h);
        let mut tasks_xor = 0u64;
        for (k, v) in &p.tasks {
            let mut pair_h = DefaultHasher::new();
            k.hash(&mut pair_h);
            v.hash(&mut pair_h);
            tasks_xor ^= pair_h.finish();
        }
        tasks_xor.hash(&mut h);
    } else {
        false.hash(&mut h);
    }
    h.finish()
}
