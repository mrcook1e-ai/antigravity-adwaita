//! Inline Swarm Card embedded directly in the chat stream showing roles, stages, and live progress.
//! Implemented by the `swarm-transcripts` track.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind, SubagentItem, SubagentStatus};
use crate::transcript::{
    SwarmPlan, TranscriptSummary, discover_child_conversation_id, load_swarm_plan,
    read_transcript_summary_cached,
};
use crate::ui::swarm_style::{
    build_calls_badge, build_icon_action_btn, build_model_pill, build_status_indicator,
    build_worker_avatar, clean_single_line, worker_color_class_by_index, worker_role_icon,
};

const LIVE_POLL_INTERVAL_MS: u64 = 1500;
const IO_COALESCE_MIN_MS: u64 = 350;

struct PollTimerSlot(RefCell<Option<glib::SourceId>>);

impl PollTimerSlot {
    fn new() -> Self {
        Self(RefCell::new(None))
    }

    fn take(&self) -> Option<glib::SourceId> {
        self.0.borrow_mut().take()
    }

    fn is_some(&self) -> bool {
        self.0.borrow().is_some()
    }

    fn replace(&self, sid: glib::SourceId) {
        if let Some(prev) = self.0.borrow_mut().replace(sid) {
            prev.remove();
        }
    }

    fn stop(&self) {
        if let Some(sid) = self.take() {
            sid.remove();
        }
    }
}

impl Drop for PollTimerSlot {
    fn drop(&mut self) {
        if let Some(sid) = self.0.get_mut().take() {
            sid.remove();
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct HeaderState {
    title: String,
    goal: Option<String>,
    pill_text: String,
    all_done: bool,
    failed_count: usize,
    active_count: usize,
    any_swarm: bool,
    total: usize,
    done_count: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct SectionKey {
    id: String,
    title: String,
    goal: String,
}

#[derive(Clone, PartialEq, Eq)]
struct WorkerRowFingerprint {
    tool_call_id: String,
    worker_idx: usize,
    eff_status: SubagentStatus,
    role: String,
    roster_name: Option<String>,
    eff_model: Option<String>,
    type_name: Option<String>,
    calls: usize,
    task_desc: Option<String>,
    resolved_cid: Option<String>,
    prompt_preview: Option<String>,
    output_preview: Option<String>,
    activity_text: String,
    fallback_activity: String,
    is_swarm: bool,
    replaying: bool,
}

impl WorkerRowFingerprint {
    fn same_layout(&self, other: &Self) -> bool {
        self.tool_call_id == other.tool_call_id && self.worker_idx == other.worker_idx
    }

    fn only_activity_changed(&self, other: &Self) -> bool {
        self.worker_idx == other.worker_idx
            && self.eff_status == other.eff_status
            && self.role == other.role
            && self.roster_name == other.roster_name
            && self.eff_model == other.eff_model
            && self.type_name == other.type_name
            && self.calls == other.calls
            && self.task_desc == other.task_desc
            && self.resolved_cid == other.resolved_cid
            && self.prompt_preview == other.prompt_preview
            && self.output_preview == other.output_preview
            && self.is_swarm == other.is_swarm
            && self.replaying == other.replaying
            && self.activity_text != other.activity_text
    }
}

struct RenderedWorkerRow {
    fp: WorkerRowFingerprint,
    widget: gtk::Box,
    activity_label: Option<gtk::Label>,
}

struct RenderedSection {
    key: SectionKey,
    container: gtk::Box,
    rows: Vec<RenderedWorkerRow>,
}

struct BuiltWorkerRow {
    widget: gtk::Box,
    activity_label: Option<gtk::Label>,
}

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
    poll_source: Rc<PollTimerSlot>,
    has_active: Rc<Cell<bool>>,
    render_gen: Rc<Cell<u64>>,
    poll_in_flight: Rc<Cell<bool>>,
    io_in_flight: Rc<Cell<bool>>,
    io_dirty: Rc<Cell<bool>>,
    last_io_at: Rc<Cell<Option<Instant>>>,
    last_header: Rc<RefCell<Option<HeaderState>>>,
    rendered_sections: Rc<RefCell<Vec<RenderedSection>>>,
    cached_plan: Rc<RefCell<Option<SwarmPlan>>>,
    discovered_cids: Rc<RefCell<HashMap<String, String>>>,
    cached_transcripts: Rc<RefCell<HashMap<String, TranscriptSummary>>>,
    last_render: Rc<RefCell<Option<(Vec<SubagentItem>, Option<String>, bool)>>>,
}

#[derive(Clone)]
struct WeakInlineSwarmCard {
    container: glib::WeakRef<gtk::Box>,
    spinner: glib::WeakRef<adw::Spinner>,
    status_icon: glib::WeakRef<gtk::Image>,
    title_label: glib::WeakRef<gtk::Label>,
    goal_label: glib::WeakRef<gtk::Label>,
    progress_pill: glib::WeakRef<gtk::Label>,
    progress_bar: glib::WeakRef<gtk::ProgressBar>,
    chevron: glib::WeakRef<gtk::Image>,
    revealer: glib::WeakRef<gtk::Revealer>,
    body_box: glib::WeakRef<gtk::Box>,
    user_collapsed: Weak<Cell<bool>>,
    parent_session_id: String,
    on_open_subagent: Weak<dyn Fn(String, String)>,
    on_open_preview: Option<Weak<dyn Fn(PreviewItem)>>,
    live_targets: Weak<RefCell<Vec<LiveActivityTarget>>>,
    poll_source: Weak<PollTimerSlot>,
    has_active: Weak<Cell<bool>>,
    render_gen: Weak<Cell<u64>>,
    poll_in_flight: Weak<Cell<bool>>,
    io_in_flight: Weak<Cell<bool>>,
    io_dirty: Weak<Cell<bool>>,
    last_io_at: Weak<Cell<Option<Instant>>>,
    last_header: Weak<RefCell<Option<HeaderState>>>,
    rendered_sections: Weak<RefCell<Vec<RenderedSection>>>,
    cached_plan: Weak<RefCell<Option<SwarmPlan>>>,
    discovered_cids: Weak<RefCell<HashMap<String, String>>>,
    cached_transcripts: Weak<RefCell<HashMap<String, TranscriptSummary>>>,
    last_render: Weak<RefCell<Option<(Vec<SubagentItem>, Option<String>, bool)>>>,
}

impl WeakInlineSwarmCard {
    fn upgrade(&self) -> Option<InlineSwarmCard> {
        let on_open_preview = match &self.on_open_preview {
            Some(w) => Some(w.upgrade()?),
            None => None,
        };
        Some(InlineSwarmCard {
            container: self.container.upgrade()?,
            spinner: self.spinner.upgrade()?,
            status_icon: self.status_icon.upgrade()?,
            title_label: self.title_label.upgrade()?,
            goal_label: self.goal_label.upgrade()?,
            progress_pill: self.progress_pill.upgrade()?,
            progress_bar: self.progress_bar.upgrade()?,
            chevron: self.chevron.upgrade()?,
            revealer: self.revealer.upgrade()?,
            body_box: self.body_box.upgrade()?,
            user_collapsed: self.user_collapsed.upgrade()?,
            parent_session_id: self.parent_session_id.clone(),
            on_open_subagent: self.on_open_subagent.upgrade()?,
            on_open_preview,
            live_targets: self.live_targets.upgrade()?,
            poll_source: self.poll_source.upgrade()?,
            has_active: self.has_active.upgrade()?,
            render_gen: self.render_gen.upgrade()?,
            poll_in_flight: self.poll_in_flight.upgrade()?,
            io_in_flight: self.io_in_flight.upgrade()?,
            io_dirty: self.io_dirty.upgrade()?,
            last_io_at: self.last_io_at.upgrade()?,
            last_header: self.last_header.upgrade()?,
            rendered_sections: self.rendered_sections.upgrade()?,
            cached_plan: self.cached_plan.upgrade()?,
            discovered_cids: self.discovered_cids.upgrade()?,
            cached_transcripts: self.cached_transcripts.upgrade()?,
            last_render: self.last_render.upgrade()?,
        })
    }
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
            .css_classes(["swarm-inline-card"])
            .build();

        let header_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["swarm-card-header"])
            .build();

        let toggle_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();

        let spinner = adw::Spinner::new();
        spinner.set_margin_top(6);
        spinner.set_margin_bottom(6);
        spinner.set_margin_start(6);
        spinner.set_margin_end(6);
        spinner.set_halign(gtk::Align::Center);
        spinner.set_valign(gtk::Align::Center);
        spinner.set_hexpand(true);
        spinner.set_vexpand(true);
        spinner.set_visible(false);

        let status_icon = gtk::Image::from_icon_name("agy-bee-symbolic");
        status_icon.set_pixel_size(15);
        status_icon.set_halign(gtk::Align::Center);
        status_icon.set_valign(gtk::Align::Center);
        status_icon.set_hexpand(true);
        status_icon.set_vexpand(true);
        status_icon.add_css_class("swarm-header-icon");

        let header_badge = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(false)
            .vexpand(false)
            .width_request(28)
            .height_request(28)
            .css_classes(["swarm-header-badge"])
            .build();
        header_badge.append(&spinner);
        header_badge.append(&status_icon);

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

        toggle_inner.append(&header_badge);
        toggle_inner.append(&title_col);
        toggle_inner.append(&progress_pill);
        toggle_inner.append(&chevron);

        let toggle_btn = gtk::Button::builder()
            .child(&toggle_inner)
            .hexpand(true)
            .focus_on_click(false)
            .tooltip_text(i18n::t("chat.swarm.toggle_card_tooltip"))
            .css_classes(["flat", "step-capsule-btn"])
            .build();

        header_bar.append(&toggle_btn);

        let progress_bar = gtk::ProgressBar::builder()
            .fraction(0.0)
            .css_classes(["swarm-progress-bar", "swarm-card-progress"])
            .build();

        let body_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .css_classes(["swarm-card-body"])
            .build();

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(150)
            .reveal_child(true)
            .child(&body_box)
            .build();

        let user_collapsed = Rc::new(Cell::new(false));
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
            poll_source: Rc::new(PollTimerSlot::new()),
            has_active: Rc::new(Cell::new(false)),
            render_gen: Rc::new(Cell::new(0)),
            poll_in_flight: Rc::new(Cell::new(false)),
            io_in_flight: Rc::new(Cell::new(false)),
            io_dirty: Rc::new(Cell::new(false)),
            last_io_at: Rc::new(Cell::new(None)),
            last_header: Rc::new(RefCell::new(None)),
            rendered_sections: Rc::new(RefCell::new(Vec::new())),
            cached_plan: Rc::new(RefCell::new(None)),
            discovered_cids: Rc::new(RefCell::new(HashMap::new())),
            cached_transcripts: Rc::new(RefCell::new(HashMap::new())),
            last_render: Rc::new(RefCell::new(None)),
        };

        card.wire_lifecycle();
        card
    }

    fn downgrade(&self) -> WeakInlineSwarmCard {
        WeakInlineSwarmCard {
            container: self.container.downgrade(),
            spinner: self.spinner.downgrade(),
            status_icon: self.status_icon.downgrade(),
            title_label: self.title_label.downgrade(),
            goal_label: self.goal_label.downgrade(),
            progress_pill: self.progress_pill.downgrade(),
            progress_bar: self.progress_bar.downgrade(),
            chevron: self.chevron.downgrade(),
            revealer: self.revealer.downgrade(),
            body_box: self.body_box.downgrade(),
            user_collapsed: Rc::downgrade(&self.user_collapsed),
            parent_session_id: self.parent_session_id.clone(),
            on_open_subagent: Rc::downgrade(&self.on_open_subagent),
            on_open_preview: self.on_open_preview.as_ref().map(Rc::downgrade),
            live_targets: Rc::downgrade(&self.live_targets),
            poll_source: Rc::downgrade(&self.poll_source),
            has_active: Rc::downgrade(&self.has_active),
            render_gen: Rc::downgrade(&self.render_gen),
            poll_in_flight: Rc::downgrade(&self.poll_in_flight),
            io_in_flight: Rc::downgrade(&self.io_in_flight),
            io_dirty: Rc::downgrade(&self.io_dirty),
            last_io_at: Rc::downgrade(&self.last_io_at),
            last_header: Rc::downgrade(&self.last_header),
            rendered_sections: Rc::downgrade(&self.rendered_sections),
            cached_plan: Rc::downgrade(&self.cached_plan),
            discovered_cids: Rc::downgrade(&self.discovered_cids),
            cached_transcripts: Rc::downgrade(&self.cached_transcripts),
            last_render: Rc::downgrade(&self.last_render),
        }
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
        if items.is_empty() {
            self.render_gen.set(self.render_gen.get().wrapping_add(1));
            self.io_dirty.set(false);
            *self.last_render.borrow_mut() = None;
            self.render_from_caches(items, swarm_title, replaying);
            return;
        }

        {
            let prev = self.last_render.borrow();
            if let Some((prev_items, prev_title, prev_replaying)) = prev.as_ref()
                && prev_items.as_slice() == items
                && prev_title.as_deref() == swarm_title
                && *prev_replaying == replaying
            {
                return;
            }
        }

        let render_seq = self.render_gen.get().wrapping_add(1);
        self.render_gen.set(render_seq);
        *self.last_render.borrow_mut() = Some((
            items.to_vec(),
            swarm_title.map(str::to_string),
            replaying,
        ));
        self.render_from_caches(items, swarm_title, replaying);
        self.schedule_background_io(false);
    }

    fn schedule_background_io(&self, force: bool) {
        if self.io_in_flight.get() {
            self.io_dirty.set(true);
            return;
        }
        if !force
            && let Some(last) = self.last_io_at.get()
            && last.elapsed() < Duration::from_millis(IO_COALESCE_MIN_MS)
        {
            // Wait until active poll or next unthrottled update rather than spawning a thread
            // per streaming token/tool update burst, while keeping dirty state clean once settled.
            if !self.io_dirty.replace(true) {
                let weak_card = self.downgrade();
                let delay = Duration::from_millis(IO_COALESCE_MIN_MS)
                    .saturating_sub(last.elapsed())
                    .max(Duration::from_millis(20));
                glib::timeout_add_local_once(delay, move || {
                    if let Some(card) = weak_card.upgrade()
                        && card.io_dirty.replace(false)
                    {
                        card.schedule_background_io(true);
                    }
                });
            }
            return;
        }

        let snapshot = self.last_render.borrow().clone();
        let Some((items, _, _)) = snapshot else {
            return;
        };
        if items.is_empty() {
            return;
        }

        self.io_in_flight.set(true);
        self.io_dirty.set(false);
        self.last_io_at.set(Some(Instant::now()));

        // Coalesced single-flight off-thread plan/transcript discovery.
        let parent_sid = self.parent_session_id.clone();
        let queries: Vec<(String, Option<String>)> = {
            let cids = self.discovered_cids.borrow();
            items
                .iter()
                .map(|sa| {
                    let key = sa.roster_name.as_deref().unwrap_or(&sa.role).to_string();
                    let known = sa
                        .child_session_id
                        .clone()
                        .or_else(|| cids.get(&key).cloned());
                    (key, known)
                })
                .collect()
        };

        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let plan = load_swarm_plan(&parent_sid);
            let mut resolved = Vec::with_capacity(queries.len());
            for (key, known_cid) in queries {
                let cid = known_cid
                    .or_else(|| discover_child_conversation_id(&parent_sid, &key));
                let summary = cid.as_deref().and_then(read_transcript_summary_cached);
                resolved.push((key, cid, summary));
            }
            let _ = tx.send_blocking((plan, resolved));
        });

        let weak_card = self.downgrade();
        let in_flight = Rc::clone(&self.io_in_flight);
        glib::spawn_future_local(async move {
            let recv_res = rx.recv().await;
            in_flight.set(false);
            let Some(card) = weak_card.upgrade() else {
                return;
            };
            if let Ok((plan, resolved)) = recv_res {
                let mut changed = *card.cached_plan.borrow() != plan;
                if changed {
                    *card.cached_plan.borrow_mut() = plan;
                }
                {
                    let mut cids = card.discovered_cids.borrow_mut();
                    let mut transcripts = card.cached_transcripts.borrow_mut();
                    for (key, cid_opt, sum_opt) in resolved {
                        if let Some(cid) = cid_opt {
                            if cids.get(&key).map(String::as_str) != Some(cid.as_str()) {
                                cids.insert(key, cid.clone());
                                changed = true;
                            }
                            if let Some(sum) = sum_opt {
                                let tr_changed = transcripts.get(&cid).is_none_or(|prev| {
                                    prev.byte_offset != sum.byte_offset
                                        || prev.total_tool_calls != sum.total_tool_calls
                                        || prev.model != sum.model
                                        || prev.current_activity != sum.current_activity
                                });
                                if tr_changed {
                                    transcripts.insert(cid, sum);
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                if changed {
                    let snapshot = card.last_render.borrow().clone();
                    if let Some((saved_items, saved_title, saved_replaying)) = snapshot {
                        card.render_from_caches(
                            &saved_items,
                            saved_title.as_deref(),
                            saved_replaying,
                        );
                    }
                }
            }
            if card.io_dirty.replace(false) {
                card.schedule_background_io(true);
            }
        });
    }

    fn apply_header_state(&self, next: HeaderState) {
        {
            let prev = self.last_header.borrow();
            if prev.as_ref() == Some(&next) {
                return;
            }
        }
        *self.last_header.borrow_mut() = Some(next.clone());

        if self.title_label.label().as_str() != next.title.as_str() {
            self.title_label.set_label(&next.title);
        }
        if let Some(goal) = &next.goal {
            if self.goal_label.label().as_str() != goal.as_str() {
                self.goal_label.set_label(goal);
            }
            self.goal_label.set_visible(true);
        } else {
            self.goal_label.set_visible(false);
        }

        if self.progress_pill.label().as_str() != next.pill_text.as_str() {
            self.progress_pill.set_label(&next.pill_text);
        }
        self.progress_pill.remove_css_class("swarm-pill-done");
        self.progress_pill.remove_css_class("swarm-pill-fail");
        if next.all_done {
            self.progress_pill.add_css_class("swarm-pill-done");
            self.progress_bar.add_css_class("progress-complete");
        } else {
            self.progress_bar.remove_css_class("progress-complete");
            if next.failed_count > 0 {
                self.progress_pill.add_css_class("swarm-pill-fail");
            }
        }
        self.progress_bar
            .set_fraction((next.done_count as f64 / next.total.max(1) as f64).clamp(0.0, 1.0));

        self.spinner.set_visible(next.active_count > 0);
        self.status_icon.set_visible(next.active_count == 0);
        self.status_icon.remove_css_class("tool-status-ok");
        self.status_icon.remove_css_class("tool-status-fail");
        self.status_icon.remove_css_class("swarm-bee-tint");
        if next.active_count == 0 {
            if next.failed_count > 0 {
                self.status_icon.set_icon_name(Some("agy-alert-circle-symbolic"));
                self.status_icon.add_css_class("tool-status-fail");
            } else if next.any_swarm {
                self.status_icon.set_icon_name(Some("agy-bee-symbolic"));
                self.status_icon.add_css_class("swarm-bee-tint");
            } else {
                self.status_icon.set_icon_name(Some("agy-robot-symbolic"));
                self.status_icon.add_css_class("tool-status-ok");
            }
        }
    }

    fn compute_worker_fingerprint(
        &self,
        worker_idx: usize,
        sa: &SubagentItem,
        plan: Option<&SwarmPlan>,
        replaying: bool,
        cids: &HashMap<String, String>,
        transcripts: &HashMap<String, TranscriptSummary>,
    ) -> (WorkerRowFingerprint, Option<TranscriptSummary>) {
        let eff_status = if replaying && sa.status.is_active() {
            SubagentStatus::Completed
        } else {
            sa.status
        };
        let lookup_key = sa.roster_name.as_deref().unwrap_or(&sa.role);
        let resolved_cid = sa
            .child_session_id
            .clone()
            .or_else(|| cids.get(lookup_key).cloned());
        let transcript = resolved_cid
            .as_deref()
            .and_then(|cid| transcripts.get(cid).cloned());
        let calls = transcript
            .as_ref()
            .map(|t| t.total_tool_calls)
            .unwrap_or(0);
        let eff_model = sa
            .model
            .clone()
            .filter(|m| m != "inherit")
            .or_else(|| transcript.as_ref().and_then(|t| t.model.clone()));
        let task_desc = plan
            .and_then(|p| {
                sa.roster_name
                    .as_deref()
                    .and_then(|r| p.tasks.get(r))
                    .or_else(|| p.tasks.get(&sa.role))
            })
            .map(|s| clean_single_line(s, 120))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                sa.prompt_preview
                    .as_deref()
                    .map(|s| clean_single_line(s, 120))
                    .filter(|s| !s.is_empty())
            });
        let fallback_activity = sa
            .output_preview
            .as_deref()
            .map(|s| clean_single_line(s, 84))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| match eff_status {
                SubagentStatus::Running => i18n::t("chat.swarm.activity.running").to_string(),
                SubagentStatus::Waiting => i18n::t("chat.swarm.activity.waiting").to_string(),
                _ => String::new(),
            });
        let activity_text = if eff_status.is_active() {
            format_live_activity(transcript.as_ref(), eff_status, &fallback_activity)
        } else {
            String::new()
        };

        let fp = WorkerRowFingerprint {
            tool_call_id: sa.tool_call_id.clone(),
            worker_idx,
            eff_status,
            role: sa.role.clone(),
            roster_name: sa.roster_name.clone(),
            eff_model,
            type_name: sa.type_name.clone(),
            calls,
            task_desc,
            resolved_cid,
            prompt_preview: sa.prompt_preview.clone(),
            output_preview: sa.output_preview.clone(),
            activity_text,
            fallback_activity,
            is_swarm: sa.is_swarm,
            replaying,
        };
        (fp, transcript)
    }

    fn render_from_caches(
        &self,
        items: &[SubagentItem],
        swarm_title: Option<&str>,
        replaying: bool,
    ) {
        if items.is_empty() {
            while let Some(c) = self.body_box.first_child() {
                self.body_box.remove(&c);
            }
            self.rendered_sections.borrow_mut().clear();
            self.live_targets.borrow_mut().clear();
            *self.last_header.borrow_mut() = None;
            self.has_active.set(false);
            self.stop_polling();
            self.container.set_visible(false);
            return;
        }

        let plan = self.cached_plan.borrow().clone();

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
                    i18n::t("chat.swarm.team_title").to_string()
                } else if items.len() == 1 {
                    i18n::t("chat.dock.subagent_singular").to_string()
                } else {
                    i18n::t("chat.dock.subagents_plural").to_string()
                }
            });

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

        let total = items.len();
        let all_done = active_count == 0 && failed_count == 0 && done_count == total && total > 0;
        let pill_text = if active_count > 0 {
            i18n::tf(
                "chat.swarm.pill_active",
                &[
                    ("done", &done_count.to_string()),
                    ("total", &total.to_string()),
                    ("active", &active_count.to_string()),
                ],
            )
        } else if failed_count > 0 {
            i18n::tf(
                "chat.swarm.pill_failed",
                &[
                    ("done", &done_count.to_string()),
                    ("total", &total.to_string()),
                    ("failed", &failed_count.to_string()),
                ],
            )
        } else {
            i18n::tf(
                "chat.swarm.pill_done",
                &[
                    ("done", &done_count.to_string()),
                    ("total", &total.to_string()),
                ],
            )
        };

        self.apply_header_state(HeaderState {
            title: header_title,
            goal: goal_line,
            pill_text,
            all_done,
            failed_count,
            active_count,
            any_swarm,
            total,
            done_count,
        });

        if !self.user_collapsed.get() {
            if !self.revealer.reveals_child() {
                self.revealer.set_reveal_child(true);
            }
            self.chevron.set_icon_name(Some("agy-chevron-down-symbolic"));
        }

        // Compute desired section/row plan before touching GTK widget children.
        let cids = self.discovered_cids.borrow();
        let transcripts = self.cached_transcripts.borrow();
        let mut desired_sections: Vec<(
            SectionKey,
            Vec<(usize, &SubagentItem, WorkerRowFingerprint)>,
        )> = Vec::new();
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
                        let (fp, _) = self.compute_worker_fingerprint(
                            idx,
                            sa,
                            plan.as_ref(),
                            replaying,
                            &cids,
                            &transcripts,
                        );
                        matched.push((idx, sa, fp));
                    }
                }
                if !matched.is_empty() {
                    let st_title = if thread.title.trim().is_empty() {
                        thread.id.as_str()
                    } else {
                        thread.title.trim()
                    };
                    desired_sections.push((
                        SectionKey {
                            id: thread.id.clone(),
                            title: st_title.to_string(),
                            goal: thread.goal.trim().to_string(),
                        },
                        matched,
                    ));
                }
            }
        }

        let remaining: Vec<(usize, &SubagentItem, WorkerRowFingerprint)> = items
            .iter()
            .enumerate()
            .filter(|(idx, _)| !rendered_indices.contains(idx))
            .map(|(idx, sa)| {
                let (fp, _) = self.compute_worker_fingerprint(
                    idx,
                    sa,
                    plan.as_ref(),
                    replaying,
                    &cids,
                    &transcripts,
                );
                (idx, sa, fp)
            })
            .collect();
        if !remaining.is_empty() {
            desired_sections.push((
                SectionKey {
                    id: if rendered_indices.is_empty() {
                        "__flat".to_string()
                    } else {
                        "__other".to_string()
                    },
                    title: if rendered_indices.is_empty() {
                        String::new()
                    } else {
                        i18n::t("chat.swarm.other_workers").to_string()
                    },
                    goal: String::new(),
                },
                remaining,
            ));
        }

        drop(transcripts);
        drop(cids);

        let mut sections = self.rendered_sections.borrow_mut();
        let can_patch_in_place = sections.len() == desired_sections.len()
            && sections
                .iter()
                .zip(desired_sections.iter())
                .all(|(cur, (d_key, d_rows))| {
                    cur.key == *d_key
                        && cur.rows.len() == d_rows.len()
                        && cur
                            .rows
                            .iter()
                            .zip(d_rows.iter())
                            .all(|(r, (_, _, dfp))| r.fp.same_layout(dfp))
                });

        let mut next_live_targets = Vec::new();
        if can_patch_in_place {
            for (sec, (_, d_rows)) in sections.iter_mut().zip(desired_sections.iter()) {
                for (pos, (existing, (_, sa, desired_fp))) in
                    sec.rows.iter_mut().zip(d_rows.iter()).enumerate()
                {
                    if existing.fp != *desired_fp {
                        if existing.fp.only_activity_changed(desired_fp)
                            && let Some(lbl) = &existing.activity_label
                        {
                            if lbl.label().as_str() != desired_fp.activity_text.as_str() {
                                lbl.set_label(&desired_fp.activity_text);
                            }
                            existing.fp = desired_fp.clone();
                        } else {
                            let built = self.build_worker_row(sa, desired_fp);
                            if pos > 0 {
                                built.widget.add_css_class("swarm-worker-row-sep");
                            }
                            sec.container
                                .insert_child_after(&built.widget, Some(&existing.widget));
                            sec.container.remove(&existing.widget);
                            existing.widget = built.widget;
                            existing.activity_label = built.activity_label;
                            existing.fp = desired_fp.clone();
                        }
                    }

                    if desired_fp.eff_status.is_active()
                        && let Some(lbl) = &existing.activity_label
                    {
                        next_live_targets.push(LiveActivityTarget {
                            parent_session_id: self.parent_session_id.clone(),
                            lookup_key: sa
                                .roster_name
                                .as_deref()
                                .unwrap_or(&sa.role)
                                .to_string(),
                            known_child_id: desired_fp.resolved_cid.clone(),
                            fallback_text: desired_fp.fallback_activity.clone(),
                            label: lbl.clone(),
                        });
                    }
                }
            }
        } else {
            while let Some(c) = self.body_box.first_child() {
                self.body_box.remove(&c);
            }
            sections.clear();

            for (sec_key, d_rows) in desired_sections {
                let sec_container = if sec_key.id == "__flat" || sec_key.id == "__other" {
                    if !sec_key.title.is_empty() {
                        self.body_box.append(
                            &gtk::Label::builder()
                                .label(&sec_key.title)
                                .halign(gtk::Align::Start)
                                .css_classes([
                                    "caption",
                                    "dim-label",
                                    "task-section-kicker",
                                    "swarm-thread-header",
                                ])
                                .build(),
                        );
                    }
                    self.body_box.clone()
                } else {
                    let stage_box = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(0)
                        .css_classes(["swarm-thread-group"])
                        .build();
                    let stage_hdr = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(1)
                        .css_classes(["swarm-thread-header"])
                        .build();
                    let st_title_row = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(5)
                        .valign(gtk::Align::Center)
                        .build();
                    let st_ic = gtk::Image::from_icon_name("agy-hexagons-symbolic");
                    st_ic.set_pixel_size(12);
                    st_ic.add_css_class("dim-label");
                    st_title_row.append(&st_ic);
                    st_title_row.append(
                        &gtk::Label::builder()
                            .label(&sec_key.title)
                            .halign(gtk::Align::Start)
                            .xalign(0.0)
                            .ellipsize(gtk::pango::EllipsizeMode::End)
                            .css_classes(["caption", "dim-label", "task-section-kicker"])
                            .build(),
                    );
                    stage_hdr.append(&st_title_row);
                    if !sec_key.goal.is_empty() {
                        stage_hdr.append(
                            &gtk::Label::builder()
                                .label(&sec_key.goal)
                                .halign(gtk::Align::Fill)
                                .xalign(0.0)
                                .hexpand(true)
                                .width_chars(0)
                                .ellipsize(gtk::pango::EllipsizeMode::End)
                                .css_classes(["caption", "dim-label", "swarm-thread-goal"])
                                .build(),
                        );
                    }
                    stage_box.append(&stage_hdr);
                    self.body_box.append(&stage_box);
                    stage_box
                };

                let mut built_rows = Vec::with_capacity(d_rows.len());
                for (pos, (_, sa, fp)) in d_rows.into_iter().enumerate() {
                    let built = self.build_worker_row(sa, &fp);
                    if pos > 0 {
                        built.widget.add_css_class("swarm-worker-row-sep");
                    }
                    sec_container.append(&built.widget);

                    if fp.eff_status.is_active()
                        && let Some(lbl) = &built.activity_label
                    {
                        next_live_targets.push(LiveActivityTarget {
                            parent_session_id: self.parent_session_id.clone(),
                            lookup_key: sa
                                .roster_name
                                .as_deref()
                                .unwrap_or(&sa.role)
                                .to_string(),
                            known_child_id: fp.resolved_cid.clone(),
                            fallback_text: fp.fallback_activity.clone(),
                            label: lbl.clone(),
                        });
                    }
                    built_rows.push(RenderedWorkerRow {
                        fp,
                        widget: built.widget,
                        activity_label: built.activity_label,
                    });
                }

                sections.push(RenderedSection {
                    key: sec_key,
                    container: sec_container,
                    rows: built_rows,
                });
            }
        }
        drop(sections);

        *self.live_targets.borrow_mut() = next_live_targets;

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
        fp: &WorkerRowFingerprint,
    ) -> BuiltWorkerRow {
        let eff_status = fp.eff_status;
        let color_class = worker_color_class_by_index(fp.worker_idx);
        let role_icon = worker_role_icon(sa);

        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .valign(gtk::Align::Center)
            .css_classes(["swarm-worker-row", color_class])
            .build();

        let avatar = build_worker_avatar(
            role_icon,
            color_class,
            matches!(eff_status, SubagentStatus::Running),
        );
        row.append(&avatar);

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
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "heading", "swarm-worker-name", color_class])
                .build(),
        );

        top.append(&build_status_indicator(eff_status));

        if fp.calls > 0 {
            top.append(&build_calls_badge(fp.calls));
        }

        if let Some(m) = fp.eff_model.as_deref() {
            top.append(&build_model_pill(m));
        } else if let Some(kind) = sa.type_name.as_deref().filter(|t| !sa.is_swarm && !t.is_empty()) {
            top.append(
                &gtk::Label::builder()
                    .label(kind)
                    .tooltip_text(kind)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(18)
                    .css_classes(["caption", "subagent-type-pill"])
                    .build(),
            );
        }
        col.append(&top);

        if let Some(desc) = &fp.task_desc {
            col.append(
                &gtk::Label::builder()
                    .label(desc)
                    .tooltip_text(desc)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "swarm-worker-desc"])
                    .build(),
            );
        }

        // Only show a dedicated 3rd live activity line while the worker is actively running
        // (completed workers already show their tool-call count cleanly on Line 1).
        let activity_label = if eff_status.is_active() {
            let act_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(4)
                .valign(gtk::Align::Center)
                .build();
            let act_ic = gtk::Image::from_icon_name("agy-bolt-symbolic");
            act_ic.set_pixel_size(11);
            act_ic.add_css_class("todo-status-active");
            act_row.append(&act_ic);

            let activity_lbl = gtk::Label::builder()
                .label(&fp.activity_text)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "todo-status-active"])
                .build();
            act_row.append(&activity_lbl);
            col.append(&act_row);
            Some(activity_lbl)
        } else {
            None
        };

        row.append(&col);

        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();

        if let Some(open_prev) = self.on_open_preview.clone() {
            let log_btn = build_icon_action_btn(
                "agy-eye-symbolic",
                i18n::t("chat.swarm.log_btn"),
                i18n::t("chat.swarm.open_transcript_tooltip"),
                &["capsule-mini-btn"],
            );
            let item = PreviewItem {
                id: format!("subagent-transcript:{}", sa.tool_call_id),
                title: sa.role.clone(),
                subtitle: Some(if sa.is_swarm {
                    i18n::t("chat.swarm.worker_label").into()
                } else {
                    i18n::t("chat.dock.subagent_singular").into()
                }),
                icon_name: role_icon,
                badge: fp.eff_model.clone().or_else(|| sa.type_name.clone()),
                kind: PreviewObjectKind::SubagentTranscript {
                    conversation_id: fp.resolved_cid.clone(),
                    parent_session_id: self.parent_session_id.clone(),
                    role: sa.role.clone(),
                    roster_name: sa.roster_name.clone(),
                    type_name: sa.type_name.clone(),
                    model: fp.eff_model.clone(),
                    prompt_preview: sa.prompt_preview.clone(),
                    output_preview: sa.output_preview.clone(),
                    is_swarm: sa.is_swarm,
                    is_active: eff_status.is_active(),
                },
            };
            log_btn.connect_clicked(move |_| open_prev(item.clone()));
            actions.append(&log_btn);
        }

        if let Some(cid) = fp.resolved_cid.clone() {
            let tip = i18n::tf("chat.swarm.open_child_session_tooltip", &[("id", &cid)]);
            let chat_btn = build_icon_action_btn(
                "agy-message-circle-symbolic",
                i18n::t("chat.swarm.chat_btn"),
                &tip,
                &["subagent-open-btn"],
            );
            let cb = Rc::clone(&self.on_open_subagent);
            let role_owned = sa.role.clone();
            chat_btn.connect_clicked(move |_| cb(cid.clone(), role_owned.clone()));
            actions.append(&chat_btn);
        }

        row.append(&actions);
        BuiltWorkerRow {
            widget: row,
            activity_label,
        }
    }

    fn wire_lifecycle(&self) {
        let this_map = self.downgrade();
        self.container.connect_map(move |_| {
            if let Some(card) = this_map.upgrade()
                && card.has_active.get()
            {
                card.start_polling();
            }
        });
        let this_unmap = self.downgrade();
        self.container.connect_unmap(move |_| {
            if let Some(card) = this_unmap.upgrade() {
                card.stop_polling();
            }
        });
        let poll_slot = Rc::clone(&self.poll_source);
        let live_targets = Rc::downgrade(&self.live_targets);
        let rendered_sections = Rc::downgrade(&self.rendered_sections);
        let last_render = Rc::downgrade(&self.last_render);
        let render_gen = Rc::downgrade(&self.render_gen);
        let io_dirty = Rc::downgrade(&self.io_dirty);
        self.container.connect_destroy(move |_| {
            poll_slot.stop();
            if let Some(g) = render_gen.upgrade() {
                g.set(g.get().wrapping_add(1));
            }
            if let Some(d) = io_dirty.upgrade() {
                d.set(false);
            }
            if let Some(lt) = live_targets.upgrade() {
                lt.borrow_mut().clear();
            }
            if let Some(rs) = rendered_sections.upgrade() {
                rs.borrow_mut().clear();
            }
            if let Some(lr) = last_render.upgrade() {
                *lr.borrow_mut() = None;
            }
        });
    }

    fn start_polling(&self) {
        if self.poll_source.is_some() {
            return;
        }
        let weak_card = self.downgrade();
        let poll_slot = Rc::clone(&self.poll_source);

        let sid = glib::timeout_add_local(Duration::from_millis(LIVE_POLL_INTERVAL_MS), move || {
            let Some(card) = weak_card.upgrade() else {
                let _ = poll_slot.take();
                return glib::ControlFlow::Break;
            };
            if !card.container.is_mapped() || !card.has_active.get() {
                let _ = poll_slot.take();
                return glib::ControlFlow::Break;
            }
            if card.poll_in_flight.replace(true) {
                return glib::ControlFlow::Continue;
            }

            let render_seq = card.render_gen.get();
            let snapshots: Vec<(String, String, Option<String>, String)> = card
                .live_targets
                .borrow()
                .iter()
                .map(|t| {
                    (
                        t.parent_session_id.clone(),
                        t.lookup_key.clone(),
                        t.known_child_id.clone(),
                        t.fallback_text.clone(),
                    )
                })
                .collect();

            if snapshots.is_empty() {
                card.poll_in_flight.set(false);
                return glib::ControlFlow::Continue;
            }

            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let mut results = Vec::with_capacity(snapshots.len());
                for (parent_sid, lookup_key, known_cid, fallback_text) in snapshots {
                    let cid = known_cid
                        .or_else(|| discover_child_conversation_id(&parent_sid, &lookup_key));
                    let parsed = cid.as_deref().and_then(read_transcript_summary_cached);
                    results.push((lookup_key, cid, parsed, fallback_text));
                }
                let _ = tx.send_blocking(results);
            });

            let weak_card_rx = card.downgrade();
            let in_flight = Rc::clone(&card.poll_in_flight);
            glib::spawn_future_local(async move {
                let recv_res = rx.recv().await;
                in_flight.set(false);
                let Ok(results) = recv_res else {
                    return;
                };
                let Some(card) = weak_card_rx.upgrade() else {
                    return;
                };
                if card.render_gen.get() != render_seq {
                    return;
                }
                let mut targets = card.live_targets.borrow_mut();
                let mut cids = card.discovered_cids.borrow_mut();
                let mut transcripts = card.cached_transcripts.borrow_mut();
                for (t, (lookup_key, cid_opt, parsed_opt, fallback_text)) in
                    targets.iter_mut().zip(results)
                {
                    if let Some(cid) = cid_opt {
                        if t.known_child_id.is_none() {
                            t.known_child_id = Some(cid.clone());
                        }
                        cids.insert(lookup_key, cid.clone());
                        if let Some(parsed) = parsed_opt {
                            let txt = format_live_activity(
                                Some(&parsed),
                                SubagentStatus::Running,
                                &fallback_text,
                            );
                            if t.label.label() != txt {
                                t.label.set_label(&txt);
                            }
                            transcripts.insert(cid, parsed);
                        }
                    }
                }
            });

            glib::ControlFlow::Continue
        });
        self.poll_source.replace(sid);
    }

    fn stop_polling(&self) {
        self.poll_source.stop();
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
