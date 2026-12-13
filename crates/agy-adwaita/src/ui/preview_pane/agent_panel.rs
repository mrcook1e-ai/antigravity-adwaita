use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{
    PreviewItem, PreviewObjectKind, SubagentItem, SubagentStatus, TodoItem, TodoStatus,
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

use super::{
    PreviewEvent, PreviewEventHandler, PreviewPane, build_empty_placeholder, emit_preview_event,
};

const SWARM_BOARD_SUMMARY_NAME: &str = "swarm-board-summary";
const AGENT_DISK_REFRESH_MIN_INTERVAL_MS: u64 = 800;

pub(super) struct AgentPanelCallbacks {
    pub show_item: Rc<dyn Fn(PreviewItem)>,
    pub set_badge: Rc<dyn Fn(Option<usize>)>,
}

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
    last_todo_fp: Option<u64>,
    last_subagents_fp: Option<u64>,
    session_id: Option<String>,
    swarm_title: Option<String>,
    todos: Vec<TodoItem>,
    subagents: Vec<SubagentItem>,
    plan: Option<SwarmPlan>,
    workers: HashMap<String, WorkerDiskSnapshot>,
}

impl AgentPanelCacheEntry {
    fn has_unresolved_or_stale(&self) -> bool {
        if self.subagents.is_empty() {
            return false;
        }
        let count_changed = self.last_worker_count != self.subagents.len();
        let has_unresolved = self
            .subagents
            .iter()
            .any(|sa| !self.workers.contains_key(&sa.tool_call_id));
        let interval_elapsed = self
            .last_fetch_at
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(AGENT_DISK_REFRESH_MIN_INTERVAL_MS));
        count_changed || has_unresolved || interval_elapsed
    }

    fn clear_stale_fetch_state(&mut self) {
        self.plan = None;
        self.workers.clear();
        self.last_worker_count = 0;
        self.last_fetch_at = None;
        self.in_flight = false;
        self.pending_refresh = false;
        self.fetch_gen = self.fetch_gen.wrapping_add(1);
    }

    fn finish_fetch_with_error(&mut self, fetch_gen: u64) -> bool {
        if self.fetch_gen != fetch_gen {
            return false;
        }
        self.in_flight = false;
        let followup = self.pending_refresh && !self.subagents.is_empty();
        self.pending_refresh = false;
        followup
    }
}

struct RenderedSummaryCard {
    struct_fp: u64,
    card: gtk::Box,
    pill: gtk::Label,
    bar: gtk::ProgressBar,
    last_done: usize,
    last_active: usize,
    last_total: usize,
}

struct RenderedWorkerSlot {
    worker_fp: u64,
    is_running: bool,
    status_tag: u8,
    calls_count: usize,
    model_key: Option<(bool, String)>,
    has_resolved_cid: bool,
    activity_text: Option<String>,
    is_active: bool,
    color_class: &'static str,
    role_icon: &'static str,
    avatar_slot: gtk::Box,
    status_slot: gtk::Box,
    calls_slot: gtk::Box,
    model_slot: gtk::Box,
    log_item: Rc<RefCell<PreviewItem>>,
    chat_btn: gtk::Button,
    chat_cid: Rc<RefCell<Option<String>>>,
    act_row: gtk::Box,
    act_label: gtk::Label,
    live_actions_slot: gtk::Box,
    live_actions_built: bool,
}

#[derive(Default)]
struct AgentRenderedUi {
    rendered_struct_fp: Option<u64>,
    summary: Option<RenderedSummaryCard>,
    workers: HashMap<String, RenderedWorkerSlot>,
    last_total_badge: Option<usize>,
    last_empty: Option<bool>,
    last_todo_visible: Option<bool>,
    last_subagents_visible: Option<bool>,
}

struct AgentRenderPlan {
    render_todos: Option<Vec<TodoItem>>,
    render_subagents: Option<SubagentsRenderSnapshot>,
    total_items: usize,
    todos_empty: bool,
    subagents_empty: bool,
}

struct SubagentsRenderSnapshot {
    struct_fp: u64,
    swarm_title: Option<String>,
    subagents: Vec<SubagentItem>,
    plan: Option<SwarmPlan>,
    workers: HashMap<String, WorkerDiskSnapshot>,
}

#[derive(Clone)]
struct AgentUiRefs {
    empty: gtk::Box,
    todo_section: gtk::Box,
    todo_hdr: gtk::Label,
    todo_box: gtk::Box,
    subagents_section: gtk::Box,
    subagents_hdr: gtk::Label,
    subagents_list: gtk::ListBox,
    agent_subagents: Rc<RefCell<Vec<SubagentItem>>>,
    rendered_ui: Rc<RefCell<AgentRenderedUi>>,
    dispatch_weak: Weak<RefCell<Option<AgentPanelCallbacks>>>,
    eh_weak: Weak<RefCell<Option<Rc<dyn Fn(PreviewEvent)>>>>,
}

#[derive(Clone)]
struct AgentUiWeak {
    empty: glib::WeakRef<gtk::Box>,
    todo_section: glib::WeakRef<gtk::Box>,
    todo_hdr: glib::WeakRef<gtk::Label>,
    todo_box: glib::WeakRef<gtk::Box>,
    subagents_section: glib::WeakRef<gtk::Box>,
    subagents_hdr: glib::WeakRef<gtk::Label>,
    subagents_list: glib::WeakRef<gtk::ListBox>,
    agent_subagents: Weak<RefCell<Vec<SubagentItem>>>,
    rendered_ui: Weak<RefCell<AgentRenderedUi>>,
    dispatch_weak: Weak<RefCell<Option<AgentPanelCallbacks>>>,
    eh_weak: Weak<RefCell<Option<Rc<dyn Fn(PreviewEvent)>>>>,
}

impl AgentUiRefs {
    fn downgrade(&self) -> AgentUiWeak {
        AgentUiWeak {
            empty: self.empty.downgrade(),
            todo_section: self.todo_section.downgrade(),
            todo_hdr: self.todo_hdr.downgrade(),
            todo_box: self.todo_box.downgrade(),
            subagents_section: self.subagents_section.downgrade(),
            subagents_hdr: self.subagents_hdr.downgrade(),
            subagents_list: self.subagents_list.downgrade(),
            agent_subagents: Rc::downgrade(&self.agent_subagents),
            rendered_ui: Rc::downgrade(&self.rendered_ui),
            dispatch_weak: Weak::clone(&self.dispatch_weak),
            eh_weak: Weak::clone(&self.eh_weak),
        }
    }
}

impl AgentUiWeak {
    fn upgrade(&self) -> Option<AgentUiRefs> {
        Some(AgentUiRefs {
            empty: self.empty.upgrade()?,
            todo_section: self.todo_section.upgrade()?,
            todo_hdr: self.todo_hdr.upgrade()?,
            todo_box: self.todo_box.upgrade()?,
            subagents_section: self.subagents_section.upgrade()?,
            subagents_hdr: self.subagents_hdr.upgrade()?,
            subagents_list: self.subagents_list.upgrade()?,
            agent_subagents: self.agent_subagents.upgrade()?,
            rendered_ui: self.rendered_ui.upgrade()?,
            dispatch_weak: Weak::clone(&self.dispatch_weak),
            eh_weak: Weak::clone(&self.eh_weak),
        })
    }
}

thread_local! {
    static AGENT_PANEL_CACHE: RefCell<HashMap<usize, AgentPanelCacheEntry>> =
        RefCell::new(HashMap::new());
    static AGENT_RENDERED_UIS: RefCell<HashMap<usize, Rc<RefCell<AgentRenderedUi>>>> =
        RefCell::new(HashMap::new());
}

fn get_or_create_rendered_ui(key: usize) -> Rc<RefCell<AgentRenderedUi>> {
    AGENT_RENDERED_UIS.with(|uis| {
        uis.borrow_mut()
            .entry(key)
            .or_insert_with(|| Rc::new(RefCell::new(AgentRenderedUi::default())))
            .clone()
    })
}

fn remove_agent_cache(key: usize) {
    AGENT_PANEL_CACHE.with(|cache| {
        cache.borrow_mut().remove(&key);
    });
    AGENT_RENDERED_UIS.with(|uis| {
        if let Some(ui) = uis.borrow_mut().remove(&key) {
            let mut guard = ui.borrow_mut();
            guard.summary = None;
            guard.workers.clear();
        }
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
        i18n::t("preview.agent.empty_title"),
        i18n::t("preview.agent.empty_desc"),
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
        .label(i18n::t("preview.agent.plan_title"))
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
        .label(i18n::t("preview.agent.subagents_title"))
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
    let subagents_weak = Rc::downgrade(agent_subagents);
    let dispatch_weak = Rc::downgrade(&pane.agent_dispatch);
    let cache_key = widgets.subagents_list.as_ptr() as usize;

    widgets.subagents_list.connect_row_activated(move |_lb, row| {
        let name = row.widget_name();
        let Some(idx_str) = name.as_str().strip_prefix("sa:") else {
            return;
        };
        let Ok(idx) = idx_str.parse::<usize>() else {
            return;
        };
        let Some(subagents_rc) = subagents_weak.upgrade() else {
            return;
        };
        if let Some(sa) = subagents_rc.borrow().get(idx).cloned() {
            let (cached_cid, cached_model) = lookup_cached_worker(cache_key, &sa.tool_call_id);
            let item = build_transcript_preview_item(&sa, cached_cid, cached_model);
            if let Some(dispatch_rc) = dispatch_weak.upgrade()
                && let Some(ref cb) = *dispatch_rc.borrow()
            {
                (cb.show_item)(item);
            }
        }
    });

    {
        let ui_weak = pane.agent_ui_refs().downgrade();
        widgets.subagents_list.connect_map(move |list| {
            if !list.is_mapped() {
                return;
            }
            let should_fetch = AGENT_PANEL_CACHE.with(|cache| {
                let map = cache.borrow();
                map.get(&cache_key)
                    .is_some_and(|e| !e.in_flight && e.has_unresolved_or_stale())
            });
            if should_fetch && let Some(ui) = ui_weak.upgrade() {
                spawn_agent_disk_refresh_with_ui(ui, cache_key);
            }
        });
    }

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
            i18n::t("preview.agent.worker_role").into()
        } else {
            i18n::t("preview.agent.subagent_role").into()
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
    fn agent_ui_refs(&self) -> AgentUiRefs {
        let cache_key = self.agent_subagents_list.as_ptr() as usize;
        AgentUiRefs {
            empty: self.agent_empty.clone(),
            todo_section: self.agent_todo_section.clone(),
            todo_hdr: self.agent_todo_hdr.clone(),
            todo_box: self.agent_todo_box.clone(),
            subagents_section: self.agent_subagents_section.clone(),
            subagents_hdr: self.agent_subagents_hdr.clone(),
            subagents_list: self.agent_subagents_list.clone(),
            agent_subagents: Rc::clone(&self.agent_subagents),
            rendered_ui: get_or_create_rendered_ui(cache_key),
            dispatch_weak: Rc::downgrade(&self.agent_dispatch),
            eh_weak: Rc::downgrade(&self.event_handler),
        }
    }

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
        let is_mapped = self.agent_subagents_list.is_mapped();

        let (render_plan, should_fetch) = AGENT_PANEL_CACHE.with(|cache| {
            let mut map = cache.borrow_mut();
            let entry = map.entry(cache_key).or_default();

            let session_changed = entry.session_id != clean_sid;
            if session_changed {
                entry.session_id = clean_sid.clone();
                entry.clear_stale_fetch_state();
            }

            entry.swarm_title = swarm_title.map(str::to_string);
            entry.todos = todos.to_vec();
            entry.subagents = subagents.to_vec();

            if subagents.is_empty() {
                entry.clear_stale_fetch_state();
            }

            let todo_fp = compute_todos_fingerprint(todos);
            let subagents_fp = compute_subagents_state_fingerprint(
                clean_sid.as_deref(),
                swarm_title,
                subagents,
                entry.plan.as_ref(),
                &entry.workers,
            );
            let todo_changed = entry.last_todo_fp != Some(todo_fp);
            let subagents_changed = entry.last_subagents_fp != Some(subagents_fp);
            entry.last_todo_fp = Some(todo_fp);
            entry.last_subagents_fp = Some(subagents_fp);

            let plan_for_render = if todo_changed || subagents_changed {
                let render_todos = todo_changed.then(|| todos.to_vec());
                let render_subagents = subagents_changed.then(|| SubagentsRenderSnapshot {
                    struct_fp: compute_subagents_struct_fingerprint(
                        clean_sid.as_deref(),
                        swarm_title,
                        subagents,
                        entry.plan.as_ref(),
                    ),
                    swarm_title: entry.swarm_title.clone(),
                    subagents: entry.subagents.clone(),
                    plan: entry.plan.clone(),
                    workers: entry.workers.clone(),
                });
                Some(AgentRenderPlan {
                    render_todos,
                    render_subagents,
                    total_items: todos.len() + subagents.len(),
                    todos_empty: todos.is_empty(),
                    subagents_empty: subagents.is_empty(),
                })
            } else {
                None
            };

            let fetch = if subagents.is_empty() {
                false
            } else if entry.in_flight {
                let count_changed = entry.last_worker_count != subagents.len();
                let has_unresolved = subagents
                    .iter()
                    .any(|sa| !entry.workers.contains_key(&sa.tool_call_id));
                if count_changed || has_unresolved || session_changed {
                    entry.pending_refresh = true;
                }
                false
            } else {
                is_mapped && (session_changed || entry.has_unresolved_or_stale())
            };

            (plan_for_render, fetch)
        });

        let ui = self.agent_ui_refs();
        if let Some(plan) = render_plan {
            render_agent_plan(&ui, plan);
        }

        if should_fetch {
            spawn_agent_disk_refresh_with_ui(ui, cache_key);
        }
    }
}

fn spawn_agent_disk_refresh_with_ui(ui: AgentUiRefs, cache_key: usize) {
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

    let ui_weak = ui.downgrade();
    drop(ui);
    glib::spawn_future_local(async move {
        let recv_res = rx.recv().await;
        let Ok(res) = recv_res else {
            let trigger_followup = AGENT_PANEL_CACHE.with(|cache| {
                let mut map = cache.borrow_mut();
                map.get_mut(&cache_key)
                    .is_some_and(|e| e.finish_fetch_with_error(my_gen))
            });
            if trigger_followup
                && let Some(ui_live) = ui_weak.upgrade()
                && ui_live.subagents_list.is_mapped()
            {
                spawn_agent_disk_refresh_with_ui(ui_live, cache_key);
            }
            return;
        };

        let Some(ui_live) = ui_weak.upgrade() else {
            AGENT_PANEL_CACHE.with(|cache| {
                let mut map = cache.borrow_mut();
                if let Some(entry) = map.get_mut(&cache_key)
                    && entry.fetch_gen == res.fetch_gen
                {
                    entry.in_flight = false;
                }
            });
            return;
        };

        let (render_plan, trigger_followup) = AGENT_PANEL_CACHE.with(|cache| {
            let mut map = cache.borrow_mut();
            let Some(entry) = map.get_mut(&cache_key) else {
                return (None, false);
            };
            if entry.fetch_gen != res.fetch_gen || entry.session_id != res.session_id {
                return (None, false);
            }
            entry.in_flight = false;
            entry.last_fetch_at = Some(Instant::now());
            entry.plan = res.plan;
            entry.workers = res.workers;

            let subagents_fp = compute_subagents_state_fingerprint(
                entry.session_id.as_deref(),
                entry.swarm_title.as_deref(),
                &entry.subagents,
                entry.plan.as_ref(),
                &entry.workers,
            );
            let plan_for_render = if entry.last_subagents_fp != Some(subagents_fp) {
                entry.last_subagents_fp = Some(subagents_fp);
                Some(AgentRenderPlan {
                    render_todos: None,
                    render_subagents: Some(SubagentsRenderSnapshot {
                        struct_fp: compute_subagents_struct_fingerprint(
                            entry.session_id.as_deref(),
                            entry.swarm_title.as_deref(),
                            &entry.subagents,
                            entry.plan.as_ref(),
                        ),
                        swarm_title: entry.swarm_title.clone(),
                        subagents: entry.subagents.clone(),
                        plan: entry.plan.clone(),
                        workers: entry.workers.clone(),
                    }),
                    total_items: entry.todos.len() + entry.subagents.len(),
                    todos_empty: entry.todos.is_empty(),
                    subagents_empty: entry.subagents.is_empty(),
                })
            } else {
                None
            };

            let followup = entry.pending_refresh && !entry.subagents.is_empty();
            entry.pending_refresh = false;
            (plan_for_render, followup)
        });

        if let Some(plan) = render_plan {
            render_agent_plan(&ui_live, plan);
        }
        if trigger_followup && ui_live.subagents_list.is_mapped() {
            spawn_agent_disk_refresh_with_ui(ui_live, cache_key);
        }
    });
}

fn render_agent_plan(ui: &AgentUiRefs, plan: AgentRenderPlan) {
    {
        let mut rui = ui.rendered_ui.borrow_mut();
        if rui.last_total_badge != Some(plan.total_items) {
            rui.last_total_badge = Some(plan.total_items);
            if let Some(dispatch_rc) = ui.dispatch_weak.upgrade()
                && let Some(ref cb) = *dispatch_rc.borrow()
            {
                (cb.set_badge)(Some(plan.total_items));
            }
        }
        let empty = plan.total_items == 0;
        if rui.last_empty != Some(empty) {
            rui.last_empty = Some(empty);
            ui.empty.set_visible(empty);
        }
        let todo_vis = !plan.todos_empty;
        if rui.last_todo_visible != Some(todo_vis) {
            rui.last_todo_visible = Some(todo_vis);
            ui.todo_section.set_visible(todo_vis);
        }
        let sub_vis = !plan.subagents_empty;
        if rui.last_subagents_visible != Some(sub_vis) {
            rui.last_subagents_visible = Some(sub_vis);
            ui.subagents_section.set_visible(sub_vis);
        }
    }

    if let Some(todos) = plan.render_todos {
        render_todos_section(ui, &todos);
    }
    if let Some(snapshot) = plan.render_subagents {
        render_subagents_section(ui, snapshot);
    }
}

fn render_todos_section(ui: &AgentUiRefs, todos: &[TodoItem]) {
    while let Some(c) = ui.todo_box.first_child() {
        ui.todo_box.remove(&c);
    }
    if todos.is_empty() {
        return;
    }
    let done_cnt = todos
        .iter()
        .filter(|t| matches!(t.status, TodoStatus::Done))
        .count();
    ui.todo_hdr.set_label(&i18n::tf(
        "preview.agent.plan_progress",
        &[
            ("done", &done_cnt.to_string()),
            ("total", &todos.len().to_string()),
        ],
    ));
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
        ui.todo_box.append(&row);
    }
}

fn remove_swarm_summary_cards(section: &gtk::Box) {
    let mut child = section.first_child();
    while let Some(c) = child {
        let next = c.next_sibling();
        if c.widget_name() == SWARM_BOARD_SUMMARY_NAME {
            section.remove(&c);
        }
        child = next;
    }
}

fn render_subagents_section(ui: &AgentUiRefs, snap: SubagentsRenderSnapshot) {
    *ui.agent_subagents.borrow_mut() = snap.subagents.clone();

    if snap.subagents.is_empty() {
        {
            let mut rui = ui.rendered_ui.borrow_mut();
            rui.rendered_struct_fp = None;
            rui.summary = None;
            rui.workers.clear();
        }
        while let Some(c) = ui.subagents_list.first_child() {
            ui.subagents_list.remove(&c);
        }
        remove_swarm_summary_cards(&ui.subagents_section);
        return;
    }

    let subagents = &snap.subagents;
    let plan = snap.plan.as_ref();
    let swarm_title = snap.swarm_title.as_deref();
    let active_cnt = subagents.iter().filter(|s| s.status.is_active()).count();
    let done_cnt = subagents
        .iter()
        .filter(|s| matches!(s.status, SubagentStatus::Completed))
        .count();
    let any_swarm = subagents.iter().any(|s| s.is_swarm) || plan.is_some();

    ui.subagents_hdr.set_label(&if any_swarm {
        if active_cnt > 0 {
            i18n::tf(
                "preview.agent.swarm_active_count",
                &[
                    ("active", &active_cnt.to_string()),
                    ("total", &subagents.len().to_string()),
                ],
            )
        } else {
            i18n::tf(
                "preview.agent.swarm_done_count",
                &[
                    ("done", &done_cnt.to_string()),
                    ("total", &subagents.len().to_string()),
                ],
            )
        }
    } else if active_cnt > 0 {
        i18n::tf(
            "preview.agent.subagents_active_count",
            &[
                ("active", &active_cnt.to_string()),
                ("total", &subagents.len().to_string()),
            ],
        )
    } else {
        i18n::tf(
            "preview.agent.subagents_total_count",
            &[("total", &subagents.len().to_string())],
        )
    });

    // Update or rebuild the Swarm summary card
    let show_summary = any_swarm || subagents.len() > 1;
    let summary_struct_fp = compute_summary_struct_fp(swarm_title, plan);
    if !show_summary {
        ui.rendered_ui.borrow_mut().summary = None;
        remove_swarm_summary_cards(&ui.subagents_section);
    } else {
        let mut updated_in_place = false;
        {
            let mut rui = ui.rendered_ui.borrow_mut();
            if let Some(ref mut sc) = rui.summary
                && sc.struct_fp == summary_struct_fp
                && sc.card.parent().is_some()
            {
                if sc.last_done != done_cnt
                    || sc.last_active != active_cnt
                    || sc.last_total != subagents.len()
                {
                    update_swarm_summary_card(sc, done_cnt, active_cnt, subagents.len());
                }
                updated_in_place = true;
            }
        }
        if !updated_in_place {
            remove_swarm_summary_cards(&ui.subagents_section);
            let sc = build_swarm_summary_card(
                summary_struct_fp,
                swarm_title,
                plan,
                done_cnt,
                active_cnt,
                subagents.len(),
            );
            let anchor = ui.subagents_hdr.parent();
            ui.subagents_section
                .insert_child_after(&sc.card, anchor.as_ref());
            ui.rendered_ui.borrow_mut().summary = Some(sc);
        }
    }

    // Fast path: when worker order and thread grouping are unchanged, patch only modified rows.
    let can_patch_in_place = {
        let rui = ui.rendered_ui.borrow();
        rui.rendered_struct_fp == Some(snap.struct_fp)
            && subagents
                .iter()
                .all(|sa| rui.workers.contains_key(&sa.tool_call_id))
    };

    if can_patch_in_place {
        let mut rui = ui.rendered_ui.borrow_mut();
        for (idx, sa) in subagents.iter().enumerate() {
            let disk_info = snap.workers.get(&sa.tool_call_id);
            let w_fp = compute_single_worker_fingerprint(idx, sa, plan, disk_info);
            if let Some(slot) = rui.workers.get_mut(&sa.tool_call_id)
                && slot.worker_fp != w_fp
            {
                update_worker_row_in_place(slot, sa, disk_info, w_fp, &ui.eh_weak);
            }
        }
        return;
    }

    {
        let mut rui = ui.rendered_ui.borrow_mut();
        rui.workers.clear();
        rui.rendered_struct_fp = Some(snap.struct_fp);
    }
    while let Some(c) = ui.subagents_list.first_child() {
        ui.subagents_list.remove(&c);
    }

    let mut new_slots: HashMap<String, RenderedWorkerSlot> =
        HashMap::with_capacity(subagents.len());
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
            ui.subagents_list.append(&build_thread_header_row(thread));
            for (idx, sa) in matched {
                let disk_info = snap.workers.get(&sa.tool_call_id);
                let (row, slot) = build_worker_row_slot(idx, sa, plan, disk_info, ui);
                ui.subagents_list.append(&row);
                new_slots.insert(sa.tool_call_id.clone(), slot);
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
                .label(i18n::t("preview.agent.other_workers"))
                .halign(gtk::Align::Start)
                .margin_top(6)
                .margin_start(6)
                .css_classes(["caption", "heading", "dim-label"])
                .build();
            ui.subagents_list.append(
                &gtk::ListBoxRow::builder()
                    .child(&sep_lbl)
                    .activatable(false)
                    .selectable(false)
                    .build(),
            );
        }
        for (idx, sa) in remaining {
            let disk_info = snap.workers.get(&sa.tool_call_id);
            let (row, slot) = build_worker_row_slot(idx, sa, plan, disk_info, ui);
            ui.subagents_list.append(&row);
            new_slots.insert(sa.tool_call_id.clone(), slot);
        }
    }

    ui.rendered_ui.borrow_mut().workers = new_slots;
}

fn format_swarm_summary_badge(done_cnt: usize, active_cnt: usize, total: usize) -> String {
    if active_cnt > 0 {
        i18n::tf(
            "preview.agent.group_active_summary",
            &[
                ("done", &done_cnt.to_string()),
                ("total", &total.to_string()),
                ("active", &active_cnt.to_string()),
            ],
        )
    } else {
        format!("{done_cnt}/{total}")
    }
}

fn update_swarm_summary_card(
    sc: &mut RenderedSummaryCard,
    done_cnt: usize,
    active_cnt: usize,
    total: usize,
) {
    let all_done = active_cnt == 0 && done_cnt == total && total > 0;
    sc.pill
        .set_label(&format_swarm_summary_badge(done_cnt, active_cnt, total));
    if all_done {
        sc.pill.add_css_class("swarm-pill-done");
        sc.bar.add_css_class("progress-complete");
    } else {
        sc.pill.remove_css_class("swarm-pill-done");
        sc.bar.remove_css_class("progress-complete");
    }
    sc.bar
        .set_fraction((done_cnt as f64 / total.max(1) as f64).clamp(0.0, 1.0));
    sc.last_done = done_cnt;
    sc.last_active = active_cnt;
    sc.last_total = total;
}

fn build_swarm_summary_card(
    struct_fp: u64,
    swarm_title: Option<&str>,
    plan: Option<&SwarmPlan>,
    done_cnt: usize,
    active_cnt: usize,
    total: usize,
) -> RenderedSummaryCard {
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
        .unwrap_or_else(|| i18n::t("preview.agent.default_swarm_title").to_string());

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
    let pill = gtk::Label::builder()
        .label(format_swarm_summary_badge(done_cnt, active_cnt, total))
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

    RenderedSummaryCard {
        struct_fp,
        card,
        pill,
        bar,
        last_done: done_cnt,
        last_active: active_cnt,
        last_total: total,
    }
}

fn status_tag_u8(status: SubagentStatus) -> u8 {
    match status {
        SubagentStatus::Running => 0,
        SubagentStatus::Waiting => 1,
        SubagentStatus::Completed => 2,
        SubagentStatus::Failed => 3,
        SubagentStatus::Killed => 4,
    }
}

fn replace_single_child(container: &gtk::Box, child: Option<gtk::Widget>) {
    while let Some(c) = container.first_child() {
        container.remove(&c);
    }
    if let Some(w) = child {
        container.append(&w);
        container.set_visible(true);
    } else {
        container.set_visible(false);
    }
}

fn compute_worker_model_key(
    sa: &SubagentItem,
    transcript: Option<&TranscriptSummary>,
) -> Option<(bool, String)> {
    sa.model
        .as_deref()
        .filter(|&m| m != "inherit")
        .map(|m| (true, m.to_string()))
        .or_else(|| {
            transcript
                .and_then(|t| t.model.clone())
                .map(|m| (true, m))
        })
        .or_else(|| {
            sa.type_name
                .as_deref()
                .filter(|t| !sa.is_swarm && !t.is_empty())
                .map(|t| (false, t.to_string()))
        })
}

fn build_model_or_type_widget(model_key: Option<&(bool, String)>) -> Option<gtk::Widget> {
    let (is_model, val) = model_key?;
    if *is_model {
        Some(build_model_pill(val).upcast())
    } else {
        Some(
            gtk::Label::builder()
                .label(val)
                .tooltip_text(val)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(16)
                .css_classes(["caption", "subagent-type-pill"])
                .build()
                .upcast(),
        )
    }
}

fn compute_worker_activity_text(
    sa: &SubagentItem,
    transcript: Option<&TranscriptSummary>,
) -> Option<String> {
    if !sa.status.is_active() {
        return None;
    }
    transcript
        .and_then(|t| t.live_activity_summary(true))
        .or_else(|| {
            sa.output_preview
                .as_deref()
                .map(|s| clean_single_line(s, 72))
                .filter(|s| !s.is_empty())
        })
}

fn resolve_worker_task_desc(sa: &SubagentItem, plan: Option<&SwarmPlan>) -> Option<String> {
    plan.and_then(|p| {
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
    })
}

fn populate_worker_live_actions(
    live_actions_slot: &gtk::Box,
    sa: &SubagentItem,
    eh_weak: &Weak<RefCell<Option<Rc<dyn Fn(PreviewEvent)>>>>,
) {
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
        i18n::tf("preview.agent.prompt_message_subagent", &[("target", target)])
    };
    let status_text = if sa.is_swarm {
        i18n::tf("preview.agent.prompt_status_worker", &[("target", target)])
    } else {
        i18n::tf("preview.agent.prompt_status_subagent", &[("target", target)])
    };
    let stop_text = if sa.is_swarm {
        i18n::tf("preview.agent.prompt_stop_worker", &[("target", target)])
    } else {
        i18n::tf("preview.agent.prompt_stop_subagent", &[("target", target)])
    };

    for (icon, label, tip, text, extra_css) in [
        (
            "agy-edit-symbolic",
            i18n::t("preview.agent.action_message"),
            i18n::t("preview.agent.action_message_tip"),
            write_text,
            None,
        ),
        (
            "agy-radar-symbolic",
            i18n::t("preview.agent.action_status"),
            i18n::t("preview.agent.action_status_tip"),
            status_text,
            None,
        ),
        (
            "agy-player-stop-symbolic",
            i18n::t("preview.agent.action_stop"),
            i18n::t("preview.agent.action_stop_tip"),
            stop_text,
            Some("tool-status-fail"),
        ),
    ] {
        let extra: Vec<&str> = extra_css.into_iter().collect();
        let btn = build_icon_action_btn(icon, label, tip, &extra);
        let eh_w = Weak::clone(eh_weak);
        btn.connect_clicked(move |_| {
            if let Some(eh) = eh_w.upgrade() {
                emit_preview_event(&eh, PreviewEvent::InsertComposerText(text.clone()));
            }
        });
        let child = gtk::FlowBoxChild::builder()
            .child(&btn)
            .halign(gtk::Align::Start)
            .focusable(false)
            .build();
        live_actions.append(&child);
    }
    live_actions_slot.append(&live_actions);
}

fn update_worker_row_in_place(
    slot: &mut RenderedWorkerSlot,
    sa: &SubagentItem,
    disk_info: Option<&WorkerDiskSnapshot>,
    new_fp: u64,
    eh_weak: &Weak<RefCell<Option<Rc<dyn Fn(PreviewEvent)>>>>,
) {
    slot.worker_fp = new_fp;
    let transcript = disk_info.and_then(|d| d.summary.as_ref());

    let is_running = matches!(sa.status, SubagentStatus::Running);
    if slot.is_running != is_running {
        slot.is_running = is_running;
        replace_single_child(
            &slot.avatar_slot,
            Some(build_worker_avatar(slot.role_icon, slot.color_class, is_running).upcast()),
        );
    }

    let status_tag = status_tag_u8(sa.status);
    if slot.status_tag != status_tag {
        slot.status_tag = status_tag;
        replace_single_child(
            &slot.status_slot,
            Some(build_status_indicator(sa.status).upcast()),
        );
    }

    let calls_count = transcript.map(|t| t.total_tool_calls).unwrap_or(0);
    if slot.calls_count != calls_count {
        slot.calls_count = calls_count;
        replace_single_child(
            &slot.calls_slot,
            (calls_count > 0).then(|| build_calls_badge(calls_count).upcast()),
        );
    }

    let model_key = compute_worker_model_key(sa, transcript);
    if slot.model_key != model_key {
        slot.model_key = model_key.clone();
        replace_single_child(
            &slot.model_slot,
            build_model_or_type_widget(slot.model_key.as_ref()),
        );
    }

    let resolved_cid = sa
        .child_session_id
        .clone()
        .or_else(|| disk_info.and_then(|d| d.resolved_cid.clone()));
    let eff_model = model_key
        .as_ref()
        .and_then(|(is_m, val)| is_m.then(|| val.clone()));
    *slot.log_item.borrow_mut() =
        build_transcript_preview_item(sa, resolved_cid.clone(), eff_model);

    let has_cid = resolved_cid.is_some();
    if *slot.chat_cid.borrow() != resolved_cid {
        if let Some(ref cid) = resolved_cid {
            slot.chat_btn.set_tooltip_text(Some(&i18n::tf(
                "preview.agent.open_acp_session_tip",
                &[("cid", cid)],
            )));
        }
        *slot.chat_cid.borrow_mut() = resolved_cid;
    }
    if slot.has_resolved_cid != has_cid {
        slot.has_resolved_cid = has_cid;
        slot.chat_btn.set_visible(has_cid);
    }

    let activity_text = compute_worker_activity_text(sa, transcript);
    if slot.activity_text != activity_text {
        slot.activity_text = activity_text.clone();
        if let Some(ref act) = activity_text {
            slot.act_label.set_label(act);
            slot.act_row.set_visible(true);
        } else {
            slot.act_row.set_visible(false);
        }
    }

    let is_active = sa.status.is_active();
    if slot.is_active != is_active {
        slot.is_active = is_active;
        if is_active && !slot.live_actions_built {
            populate_worker_live_actions(&slot.live_actions_slot, sa, eh_weak);
            slot.live_actions_built = true;
        }
        slot.live_actions_slot.set_visible(is_active);
    }
}

fn build_worker_row_slot(
    idx: usize,
    sa: &SubagentItem,
    plan: Option<&SwarmPlan>,
    disk_info: Option<&WorkerDiskSnapshot>,
    ui: &AgentUiRefs,
) -> (gtk::ListBoxRow, RenderedWorkerSlot) {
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

    let is_running = matches!(sa.status, SubagentStatus::Running);
    let avatar_slot = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .valign(gtk::Align::Center)
        .build();
    avatar_slot.append(&build_worker_avatar(role_icon, color_class, is_running));
    main_row.append(&avatar_slot);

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

    let status_slot = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .valign(gtk::Align::Center)
        .build();
    status_slot.append(&build_status_indicator(sa.status));
    name_line.append(&status_slot);

    let calls_count = transcript.map(|t| t.total_tool_calls).unwrap_or(0);
    let calls_slot = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .valign(gtk::Align::Center)
        .visible(calls_count > 0)
        .build();
    if calls_count > 0 {
        calls_slot.append(&build_calls_badge(calls_count));
    }
    name_line.append(&calls_slot);

    let spacer = gtk::Box::builder().hexpand(true).build();
    name_line.append(&spacer);

    let model_key = compute_worker_model_key(sa, transcript);
    let model_slot = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .valign(gtk::Align::Center)
        .visible(model_key.is_some())
        .build();
    if let Some(w) = build_model_or_type_widget(model_key.as_ref()) {
        model_slot.append(&w);
    }
    name_line.append(&model_slot);
    col.append(&name_line);

    let desc_line = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();

    let task_desc = resolve_worker_task_desc(sa, plan);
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

    let inline_actions = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();
    let eff_model = model_key
        .as_ref()
        .and_then(|(is_m, val)| is_m.then(|| val.clone()));
    let log_item = Rc::new(RefCell::new(build_transcript_preview_item(
        sa,
        resolved_cid.clone(),
        eff_model,
    )));
    {
        let log_btn = build_compact_icon_btn(
            "agy-eye-symbolic",
            i18n::t("preview.agent.open_transcript_tip"),
            &[],
        );
        let dispatch_w = Weak::clone(&ui.dispatch_weak);
        let item_ref = Rc::clone(&log_item);
        log_btn.connect_clicked(move |_| {
            if let Some(dispatch_rc) = dispatch_w.upgrade()
                && let Some(ref cb) = *dispatch_rc.borrow()
            {
                (cb.show_item)(item_ref.borrow().clone());
            }
        });
        inline_actions.append(&log_btn);
    }

    let has_resolved_cid = resolved_cid.is_some();
    let chat_cid = Rc::new(RefCell::new(resolved_cid.clone()));
    let chat_tip = resolved_cid
        .as_deref()
        .map(|cid| i18n::tf("preview.agent.open_acp_session_tip", &[("cid", cid)]))
        .unwrap_or_default();
    let chat_btn = build_compact_icon_btn("agy-message-circle-symbolic", &chat_tip, &[]);
    chat_btn.set_visible(has_resolved_cid);
    {
        let eh_w = Weak::clone(&ui.eh_weak);
        let cid_ref = Rc::clone(&chat_cid);
        let role_owned = sa.role.clone();
        chat_btn.connect_clicked(move |_| {
            if let Some(cid) = cid_ref.borrow().clone()
                && let Some(eh) = eh_w.upgrade()
            {
                emit_preview_event(
                    &eh,
                    PreviewEvent::OpenSubagent {
                        child_session_id: cid,
                        role: role_owned.clone(),
                    },
                );
            }
        });
    }
    inline_actions.append(&chat_btn);
    desc_line.append(&inline_actions);
    col.append(&desc_line);

    let activity_text = compute_worker_activity_text(sa, transcript);
    let act_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .visible(activity_text.is_some())
        .build();
    let act_ic = gtk::Image::from_icon_name("agy-bolt-symbolic");
    act_ic.set_pixel_size(11);
    act_ic.add_css_class("todo-status-active");
    act_row.append(&act_ic);
    let act_label = gtk::Label::builder()
        .label(activity_text.as_deref().unwrap_or(""))
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .width_chars(0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "todo-status-active"])
        .build();
    act_row.append(&act_label);
    col.append(&act_row);

    main_row.append(&col);
    outer.append(&main_row);

    let is_active = sa.status.is_active();
    let live_actions_slot = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .visible(is_active)
        .build();
    if is_active {
        populate_worker_live_actions(&live_actions_slot, sa, &ui.eh_weak);
    }
    outer.append(&live_actions_slot);

    let row = gtk::ListBoxRow::builder()
        .child(&outer)
        .activatable(true)
        .tooltip_text(i18n::t("preview.agent.row_open_transcript_tip"))
        .css_classes(["swarm-board-list-row"])
        .build();
    row.set_widget_name(&format!("sa:{idx}"));

    let slot = RenderedWorkerSlot {
        worker_fp: compute_single_worker_fingerprint(idx, sa, plan, disk_info),
        is_running,
        status_tag: status_tag_u8(sa.status),
        calls_count,
        model_key,
        has_resolved_cid,
        activity_text,
        is_active,
        color_class,
        role_icon,
        avatar_slot,
        status_slot,
        calls_slot,
        model_slot,
        log_item,
        chat_btn,
        chat_cid,
        act_row,
        act_label,
        live_actions_slot,
        live_actions_built: is_active,
    };

    (row, slot)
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

fn compute_todos_fingerprint(todos: &[TodoItem]) -> u64 {
    let mut h = DefaultHasher::new();
    todos.len().hash(&mut h);
    for t in todos {
        t.title.hash(&mut h);
        std::mem::discriminant(&t.status).hash(&mut h);
    }
    h.finish()
}

fn compute_summary_struct_fp(swarm_title: Option<&str>, plan: Option<&SwarmPlan>) -> u64 {
    let mut h = DefaultHasher::new();
    swarm_title.map(str::trim).hash(&mut h);
    if let Some(p) = plan
        && let Some(g) = &p.goal
    {
        g.title.trim().hash(&mut h);
        g.line.trim().hash(&mut h);
    }
    h.finish()
}

fn compute_subagents_struct_fingerprint(
    session_id: Option<&str>,
    swarm_title: Option<&str>,
    subagents: &[SubagentItem],
    plan: Option<&SwarmPlan>,
) -> u64 {
    let mut h = DefaultHasher::new();
    session_id.hash(&mut h);
    swarm_title.hash(&mut h);
    subagents.len().hash(&mut h);
    for sa in subagents {
        sa.tool_call_id.hash(&mut h);
        sa.role.hash(&mut h);
        sa.roster_name.hash(&mut h);
        sa.type_name.hash(&mut h);
        sa.prompt_preview.hash(&mut h);
        sa.is_swarm.hash(&mut h);
        resolve_worker_task_desc(sa, plan).hash(&mut h);
    }
    if let Some(p) = plan {
        true.hash(&mut h);
        p.threads.len().hash(&mut h);
        for th in &p.threads {
            th.id.hash(&mut h);
            th.title.hash(&mut h);
            th.goal.hash(&mut h);
            th.tasks.hash(&mut h);
        }
    } else {
        false.hash(&mut h);
    }
    h.finish()
}

fn hash_single_worker(
    idx: usize,
    sa: &SubagentItem,
    plan: Option<&SwarmPlan>,
    disk_info: Option<&WorkerDiskSnapshot>,
    h: &mut DefaultHasher,
) {
    idx.hash(h);
    sa.tool_call_id.hash(h);
    sa.role.hash(h);
    sa.roster_name.hash(h);
    sa.type_name.hash(h);
    sa.model.hash(h);
    sa.child_session_id.hash(h);
    sa.prompt_preview.hash(h);
    sa.output_preview.hash(h);
    sa.is_swarm.hash(h);
    std::mem::discriminant(&sa.status).hash(h);
    resolve_worker_task_desc(sa, plan).hash(h);
    if let Some(snap) = disk_info {
        snap.resolved_cid.hash(h);
        if let Some(sum) = &snap.summary {
            sum.model.hash(h);
            sum.total_tool_calls.hash(h);
            sum.current_activity.hash(h);
            sum.byte_offset.hash(h);
            sum.latest_steps.len().hash(h);
            for step in &sum.latest_steps {
                step.title.hash(h);
                std::mem::discriminant(&step.status).hash(h);
            }
        }
    }
}

fn compute_single_worker_fingerprint(
    idx: usize,
    sa: &SubagentItem,
    plan: Option<&SwarmPlan>,
    disk_info: Option<&WorkerDiskSnapshot>,
) -> u64 {
    let mut h = DefaultHasher::new();
    hash_single_worker(idx, sa, plan, disk_info, &mut h);
    h.finish()
}

fn compute_subagents_state_fingerprint(
    session_id: Option<&str>,
    swarm_title: Option<&str>,
    subagents: &[SubagentItem],
    plan: Option<&SwarmPlan>,
    workers: &HashMap<String, WorkerDiskSnapshot>,
) -> u64 {
    let mut h = DefaultHasher::new();
    session_id.hash(&mut h);
    swarm_title.hash(&mut h);
    subagents.len().hash(&mut h);
    for (idx, sa) in subagents.iter().enumerate() {
        hash_single_worker(idx, sa, plan, workers.get(&sa.tool_call_id), &mut h);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_subagent(id: &str, status: SubagentStatus) -> SubagentItem {
        SubagentItem {
            tool_call_id: id.into(),
            parent_session_id: "p1".into(),
            role: "worker".into(),
            roster_name: Some("worker".into()),
            type_name: None,
            model: None,
            child_session_id: None,
            prompt_preview: Some("Fix perf".into()),
            output_preview: None,
            is_swarm: true,
            status,
        }
    }

    #[test]
    fn clear_stale_fetch_state_resets_in_flight_even_with_empty_subagents() {
        let mut entry = AgentPanelCacheEntry {
            fetch_gen: 4,
            in_flight: true,
            pending_refresh: true,
            last_worker_count: 2,
            ..Default::default()
        };
        entry.clear_stale_fetch_state();
        assert_eq!(entry.fetch_gen, 5);
        assert!(!entry.in_flight);
        assert!(!entry.pending_refresh);
        assert_eq!(entry.last_worker_count, 0);
    }

    #[test]
    fn finish_fetch_with_error_clears_in_flight_for_matching_gen_only() {
        let mut entry = AgentPanelCacheEntry {
            fetch_gen: 3,
            in_flight: true,
            pending_refresh: true,
            subagents: vec![mk_subagent("tc1", SubagentStatus::Running)],
            ..Default::default()
        };
        // Stale gen must not clear newer fetch state.
        assert!(!entry.finish_fetch_with_error(2));
        assert!(entry.in_flight);

        // Matching gen clears in_flight and reports followup.
        assert!(entry.finish_fetch_with_error(3));
        assert!(!entry.in_flight);
        assert!(!entry.pending_refresh);
    }

    #[test]
    fn split_fingerprints_isolate_todos_and_preserve_worker_structure_on_live_updates() {
        let todos_a = vec![TodoItem {
            title: "Audit".into(),
            status: TodoStatus::InProgress,
        }];
        let todos_b = vec![TodoItem {
            title: "Audit".into(),
            status: TodoStatus::Done,
        }];
        let sa_running = mk_subagent("tc1", SubagentStatus::Running);
        let sa_done = mk_subagent("tc1", SubagentStatus::Completed);

        assert_ne!(
            compute_todos_fingerprint(&todos_a),
            compute_todos_fingerprint(&todos_b)
        );
        // Subagents fingerprints must ignore todo changes completely.
        let s_fp1 = compute_subagents_state_fingerprint(
            Some("s1"),
            Some("Title"),
            std::slice::from_ref(&sa_running),
            None,
            &HashMap::new(),
        );
        let s_struct1 = compute_subagents_struct_fingerprint(
            Some("s1"),
            Some("Title"),
            std::slice::from_ref(&sa_running),
            None,
        );
        let s_struct2 = compute_subagents_struct_fingerprint(
            Some("s1"),
            Some("Title"),
            std::slice::from_ref(&sa_done),
            None,
        );
        // Live status change keeps structure fingerprint unchanged so rows update in-place.
        assert_eq!(s_struct1, s_struct2);

        let s_fp2 = compute_subagents_state_fingerprint(
            Some("s1"),
            Some("Title"),
            std::slice::from_ref(&sa_done),
            None,
            &HashMap::new(),
        );
        assert_ne!(s_fp1, s_fp2);
    }
}
