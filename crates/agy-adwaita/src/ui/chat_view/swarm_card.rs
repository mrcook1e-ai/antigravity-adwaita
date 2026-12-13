//! Inline Swarm Card embedded directly in the chat stream showing roles, stages, and live progress.
//! Implemented by the `swarm-transcripts` track.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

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
    render_gen: Rc<Cell<u64>>,
    poll_in_flight: Rc<Cell<bool>>,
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
    poll_source: Weak<RefCell<Option<glib::SourceId>>>,
    has_active: Weak<Cell<bool>>,
    render_gen: Weak<Cell<u64>>,
    poll_in_flight: Weak<Cell<bool>>,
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
            .tooltip_text("Свернуть или развернуть карточку роя")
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
            poll_source: Rc::new(RefCell::new(None)),
            has_active: Rc::new(Cell::new(false)),
            render_gen: Rc::new(Cell::new(0)),
            poll_in_flight: Rc::new(Cell::new(false)),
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
        let render_seq = self.render_gen.get().wrapping_add(1);
        self.render_gen.set(render_seq);

        if items.is_empty() {
            *self.last_render.borrow_mut() = None;
            self.render_from_caches(items, swarm_title, replaying);
            return;
        }

        *self.last_render.borrow_mut() = Some((
            items.to_vec(),
            swarm_title.map(str::to_string),
            replaying,
        ));
        self.render_from_caches(items, swarm_title, replaying);

        // Offload plan/transcript disk I/O off the GTK main thread.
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
        glib::spawn_future_local(async move {
            let Ok((plan, resolved)) = rx.recv().await else {
                return;
            };
            let Some(card) = weak_card.upgrade() else {
                return;
            };
            if card.render_gen.get() != render_seq {
                return;
            }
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
        });
    }

    fn render_from_caches(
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
        let all_done = active_count == 0 && failed_count == 0 && done_count == total && total > 0;
        let pill_text = if active_count > 0 {
            format!("{done_count}/{total} · {active_count} активн.")
        } else if failed_count > 0 {
            format!("{done_count}/{total} · ошибок: {failed_count}")
        } else {
            format!("{done_count}/{total} готово")
        };
        self.progress_pill.set_label(&pill_text);
        self.progress_pill.remove_css_class("swarm-pill-done");
        self.progress_pill.remove_css_class("swarm-pill-fail");
        if all_done {
            self.progress_pill.add_css_class("swarm-pill-done");
            self.progress_bar.add_css_class("progress-complete");
        } else {
            self.progress_bar.remove_css_class("progress-complete");
            if failed_count > 0 {
                self.progress_pill.add_css_class("swarm-pill-fail");
            }
        }
        self.progress_bar
            .set_fraction((done_count as f64 / total.max(1) as f64).clamp(0.0, 1.0));

        self.spinner.set_visible(active_count > 0);
        self.status_icon.set_visible(active_count == 0);
        self.status_icon.remove_css_class("tool-status-ok");
        self.status_icon.remove_css_class("tool-status-fail");
        self.status_icon.remove_css_class("swarm-bee-tint");
        if active_count == 0 {
            if failed_count > 0 {
                self.status_icon.set_icon_name(Some("agy-alert-circle-symbolic"));
                self.status_icon.add_css_class("tool-status-fail");
            } else if any_swarm {
                self.status_icon.set_icon_name(Some("agy-bee-symbolic"));
                self.status_icon.add_css_class("swarm-bee-tint");
            } else {
                self.status_icon.set_icon_name(Some("agy-robot-symbolic"));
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
                        matched.push((idx, sa));
                    }
                }
                if matched.is_empty() {
                    continue;
                }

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
                let st_title = if thread.title.trim().is_empty() {
                    thread.id.as_str()
                } else {
                    thread.title.trim()
                };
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
                        .label(st_title)
                        .halign(gtk::Align::Start)
                        .xalign(0.0)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["caption", "dim-label", "task-section-kicker"])
                        .build(),
                );
                stage_hdr.append(&st_title_row);
                if !thread.goal.trim().is_empty() {
                    stage_hdr.append(
                        &gtk::Label::builder()
                            .label(thread.goal.trim())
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

                for (pos, (idx, sa)) in matched.into_iter().enumerate() {
                    let row = self.build_worker_row(idx, sa, plan.as_ref(), replaying);
                    if pos > 0 {
                        row.add_css_class("swarm-worker-row-sep");
                    }
                    stage_box.append(&row);
                }
                self.body_box.append(&stage_box);
            }
        }

        let remaining: Vec<(usize, &SubagentItem)> = items
            .iter()
            .enumerate()
            .filter(|(idx, _)| !rendered_indices.contains(idx))
            .collect();
        if !remaining.is_empty() {
            if !rendered_indices.is_empty() {
                self.body_box.append(
                    &gtk::Label::builder()
                        .label("Прочие воркеры")
                        .halign(gtk::Align::Start)
                        .css_classes(["caption", "dim-label", "task-section-kicker", "swarm-thread-header"])
                        .build(),
                );
            }
            for (pos, (idx, sa)) in remaining.into_iter().enumerate() {
                let row = self.build_worker_row(idx, sa, plan.as_ref(), replaying);
                if pos > 0 {
                    row.add_css_class("swarm-worker-row-sep");
                }
                self.body_box.append(&row);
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
        worker_idx: usize,
        sa: &SubagentItem,
        plan: Option<&SwarmPlan>,
        replaying: bool,
    ) -> gtk::Box {
        let eff_status = if replaying && sa.status.is_active() {
            SubagentStatus::Completed
        } else {
            sa.status
        };

        let lookup_key = sa
            .roster_name
            .as_deref()
            .unwrap_or(&sa.role)
            .to_string();
        let color_class = worker_color_class_by_index(worker_idx);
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

        let resolved_cid = sa
            .child_session_id
            .clone()
            .or_else(|| self.discovered_cids.borrow().get(&lookup_key).cloned());

        let transcript = resolved_cid
            .as_deref()
            .and_then(|cid| self.cached_transcripts.borrow().get(cid).cloned());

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

        if let Some(calls) = transcript
            .as_ref()
            .map(|t| t.total_tool_calls)
            .filter(|&c| c > 0)
        {
            top.append(&build_calls_badge(calls));
        }

        let eff_model = sa
            .model
            .clone()
            .filter(|m| m != "inherit")
            .or_else(|| transcript.as_ref().and_then(|t| t.model.clone()));
        if let Some(m) = eff_model.as_deref() {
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

        if let Some(desc) = task_desc {
            col.append(
                &gtk::Label::builder()
                    .label(&desc)
                    .tooltip_text(&desc)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "swarm-worker-desc"])
                    .build(),
            );
        }

        // Only show a dedicated 3rd live activity line while the worker is actively running
        // (completed workers already show their tool-call count cleanly on Line 1).
        if eff_status.is_active() {
            let fallback_activity = sa
                .output_preview
                .as_deref()
                .map(|s| clean_single_line(s, 84))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| match eff_status {
                    SubagentStatus::Running => "Работает в фоне…".to_string(),
                    SubagentStatus::Waiting => "Ожидает ответа…".to_string(),
                    _ => String::new(),
                });

            let activity_text =
                format_live_activity(transcript.as_ref(), eff_status, &fallback_activity);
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
                .label(&activity_text)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "todo-status-active"])
                .build();
            act_row.append(&activity_lbl);
            col.append(&act_row);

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
            let log_btn = build_icon_action_btn(
                "agy-eye-symbolic",
                "Лог",
                "Открыть живой транскрипт в панели предпросмотра",
                &["capsule-mini-btn"],
            );
            let item = PreviewItem {
                id: format!("subagent-transcript:{}", sa.tool_call_id),
                title: sa.role.clone(),
                subtitle: Some(if sa.is_swarm {
                    "Swarm-воркер".into()
                } else {
                    "Субагент".into()
                }),
                icon_name: role_icon,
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
            let chat_btn = build_icon_action_btn(
                "agy-message-circle-symbolic",
                "Чат",
                &format!("Открыть дочернюю сессию ACP ({cid})"),
                &["subagent-open-btn"],
            );
            let cb = Rc::clone(&self.on_open_subagent);
            let role_owned = sa.role.clone();
            chat_btn.connect_clicked(move |_| cb(cid.clone(), role_owned.clone()));
            actions.append(&chat_btn);
        }

        row.append(&actions);
        row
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
    }

    fn start_polling(&self) {
        if self.poll_source.borrow().is_some() {
            return;
        }
        let weak_card = self.downgrade();

        let sid = glib::timeout_add_local(Duration::from_millis(LIVE_POLL_INTERVAL_MS), move || {
            let Some(card) = weak_card.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !card.container.is_mapped() || !card.has_active.get() {
                *card.poll_source.borrow_mut() = None;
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
