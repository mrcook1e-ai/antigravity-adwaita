use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind, SubagentItem, SubagentStatus, truncate_chars};
use crate::transcript::discover_child_conversation_id;
use crate::ui::swarm_style::{
    build_model_pill, build_status_indicator, build_worker_avatar, clean_single_line,
    worker_color_class_by_index, worker_role_icon,
};

const NEGATIVE_DISCOVERY_COOLDOWN: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq, Eq)]
struct DockHeaderState {
    summary: String,
    active_count: usize,
    failed_count: usize,
    any_swarm: bool,
    reveal_child: Option<bool>,
}

#[derive(Clone, PartialEq, Eq)]
struct DockRowFingerprint {
    tool_call_id: String,
    worker_idx: usize,
    eff_status: SubagentStatus,
    role: String,
    roster_name: Option<String>,
    model: Option<String>,
    type_name: Option<String>,
    sub_text: String,
    resolved_cid: Option<String>,
    prompt_preview: Option<String>,
    output_preview: Option<String>,
    is_swarm: bool,
}

impl DockRowFingerprint {
    fn same_slot(&self, other: &Self) -> bool {
        self.tool_call_id == other.tool_call_id && self.worker_idx == other.worker_idx
    }
}

struct RenderedDockRow {
    fp: DockRowFingerprint,
    widget: gtk::Box,
}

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
    discovered_cids: Rc<RefCell<HashMap<(String, String), String>>>,
    missed_discovery_at: Rc<RefCell<HashMap<(String, String), Instant>>>,
    discovery_in_flight: Rc<Cell<bool>>,
    discovery_dirty: Rc<Cell<bool>>,
    last_render: Rc<RefCell<Option<(Vec<SubagentItem>, Option<String>, bool)>>>,
    last_header: Rc<RefCell<Option<DockHeaderState>>>,
    rendered_rows: Rc<RefCell<Vec<RenderedDockRow>>>,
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
    discovered_cids: Weak<RefCell<HashMap<(String, String), String>>>,
    missed_discovery_at: Weak<RefCell<HashMap<(String, String), Instant>>>,
    discovery_in_flight: Weak<Cell<bool>>,
    discovery_dirty: Weak<Cell<bool>>,
    last_render: Weak<RefCell<Option<(Vec<SubagentItem>, Option<String>, bool)>>>,
    last_header: Weak<RefCell<Option<DockHeaderState>>>,
    rendered_rows: Weak<RefCell<Vec<RenderedDockRow>>>,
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
            discovered_cids: self.discovered_cids.upgrade()?,
            missed_discovery_at: self.missed_discovery_at.upgrade()?,
            discovery_in_flight: self.discovery_in_flight.upgrade()?,
            discovery_dirty: self.discovery_dirty.upgrade()?,
            last_render: self.last_render.upgrade()?,
            last_header: self.last_header.upgrade()?,
            rendered_rows: self.rendered_rows.upgrade()?,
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
        spinner.set_width_request(14);
        spinner.set_height_request(14);
        spinner.set_valign(gtk::Align::Center);
        spinner.set_visible(false);

        let status_icon = gtk::Image::from_icon_name("agy-users-symbolic");
        status_icon.set_pixel_size(14);
        status_icon.add_css_class("capsule-icon");

        let title_label = gtk::Label::builder()
            .label(i18n::t("chat.dock.subagents_plural"))
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();

        let chevron = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
        chevron.set_pixel_size(13);
        chevron.add_css_class("dim-label");

        toggle_inner.append(&spinner);
        toggle_inner.append(&status_icon);
        toggle_inner.append(&title_label);
        toggle_inner.append(&chevron);

        let toggle_btn = gtk::Button::builder()
            .child(&toggle_inner)
            .hexpand(true)
            .focus_on_click(false)
            .tooltip_text(i18n::t("chat.dock.toggle_tooltip"))
            .css_classes(["flat", "subagent-dock-toggle"])
            .build();

        let dismiss_btn = gtk::Button::builder()
            .icon_name("agy-x-symbolic")
            .focus_on_click(false)
            .visible(false)
            .tooltip_text(i18n::t("chat.dock.dismiss_tooltip"))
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

        // Default collapsed to a sleek corner status pill so the dock never covers chat text
        // or InlineSwarmCard; users can click to expand anytime.
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(false)
            .child(&body_wrap)
            .build();

        let user_collapsed = Rc::new(Cell::new(true));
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

        let discovered_cids = Rc::new(RefCell::new(HashMap::new()));
        let missed_discovery_at = Rc::new(RefCell::new(HashMap::new()));
        let discovery_in_flight = Rc::new(Cell::new(false));
        let discovery_dirty = Rc::new(Cell::new(false));
        let last_render = Rc::new(RefCell::new(None));
        let last_header = Rc::new(RefCell::new(None));
        let rendered_rows = Rc::new(RefCell::new(Vec::new()));

        {
            let cids_w = Rc::downgrade(&discovered_cids);
            let missed_w = Rc::downgrade(&missed_discovery_at);
            let last_w = Rc::downgrade(&last_render);
            let rows_w = Rc::downgrade(&rendered_rows);
            let dirty_w = Rc::downgrade(&discovery_dirty);
            container.connect_destroy(move |_| {
                if let Some(d) = dirty_w.upgrade() {
                    d.set(false);
                }
                if let Some(c) = cids_w.upgrade() {
                    c.borrow_mut().clear();
                }
                if let Some(m) = missed_w.upgrade() {
                    m.borrow_mut().clear();
                }
                if let Some(l) = last_w.upgrade() {
                    *l.borrow_mut() = None;
                }
                if let Some(r) = rows_w.upgrade() {
                    r.borrow_mut().clear();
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
            discovered_cids,
            missed_discovery_at,
            discovery_in_flight,
            discovery_dirty,
            last_render,
            last_header,
            rendered_rows,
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
            discovered_cids: Rc::downgrade(&self.discovered_cids),
            missed_discovery_at: Rc::downgrade(&self.missed_discovery_at),
            discovery_in_flight: Rc::downgrade(&self.discovery_in_flight),
            discovery_dirty: Rc::downgrade(&self.discovery_dirty),
            last_render: Rc::downgrade(&self.last_render),
            last_header: Rc::downgrade(&self.last_header),
            rendered_rows: Rc::downgrade(&self.rendered_rows),
        }
    }

    pub(super) fn render(
        &self,
        items: &[SubagentItem],
        swarm_title: Option<&str>,
        replaying: bool,
    ) {
        if items.is_empty() {
            self.hide_and_clear();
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
            self.hide_and_clear();
            return;
        }
        if active_count > 0 {
            self.dismissed.set(false);
        }
        if self.dismissed.get() {
            self.hide_and_clear();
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

        *self.last_render.borrow_mut() = Some((
            items.to_vec(),
            swarm_title.map(str::to_string),
            replaying,
        ));
        self.render_from_caches(items, swarm_title, replaying);
        self.schedule_background_discovery(items);
    }

    fn hide_and_clear(&self) {
        *self.last_render.borrow_mut() = None;
        *self.last_header.borrow_mut() = None;
        self.discovery_dirty.set(false);
        if !self.rendered_rows.borrow().is_empty() {
            while let Some(c) = self.rows_box.first_child() {
                self.rows_box.remove(&c);
            }
            self.rendered_rows.borrow_mut().clear();
        }
        if self.container.is_visible() {
            self.container.set_visible(false);
        }
    }

    fn schedule_background_discovery(&self, items: &[SubagentItem]) {
        if self.discovery_in_flight.get() {
            self.discovery_dirty.set(true);
            return;
        }

        let now = Instant::now();
        let queries: Vec<(String, String)> = {
            let cids = self.discovered_cids.borrow();
            let missed = self.missed_discovery_at.borrow();
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for sa in items {
                if sa.child_session_id.is_some() || sa.parent_session_id.is_empty() {
                    continue;
                }
                let lookup_key = sa.roster_name.as_deref().unwrap_or(&sa.role).to_string();
                let cache_key = (sa.parent_session_id.clone(), lookup_key.clone());
                if cids.contains_key(&cache_key) || !seen.insert(cache_key.clone()) {
                    continue;
                }
                if let Some(t) = missed.get(&cache_key)
                    && now.duration_since(*t) < NEGATIVE_DISCOVERY_COOLDOWN
                {
                    continue;
                }
                out.push(cache_key);
            }
            out
        };

        if queries.is_empty() {
            return;
        }

        self.discovery_in_flight.set(true);
        self.discovery_dirty.set(false);

        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let mut resolved = Vec::with_capacity(queries.len());
            for (parent_sid, lookup_key) in queries {
                let cid = discover_child_conversation_id(&parent_sid, &lookup_key);
                resolved.push((parent_sid, lookup_key, cid));
            }
            let _ = tx.send_blocking(resolved);
        });

        let weak_dock = self.downgrade();
        let in_flight = Rc::clone(&self.discovery_in_flight);
        glib::spawn_future_local(async move {
            let recv_res = rx.recv().await;
            in_flight.set(false);
            let Some(dock) = weak_dock.upgrade() else {
                return;
            };
            if let Ok(resolved) = recv_res {
                let mut any_new = false;
                {
                    let mut cids = dock.discovered_cids.borrow_mut();
                    let mut missed = dock.missed_discovery_at.borrow_mut();
                    let now = Instant::now();
                    for (parent_sid, lookup_key, cid_opt) in resolved {
                        let key = (parent_sid, lookup_key);
                        if let Some(cid) = cid_opt {
                            missed.remove(&key);
                            if cids.get(&key).map(String::as_str) != Some(cid.as_str()) {
                                cids.insert(key, cid);
                                any_new = true;
                            }
                        } else {
                            missed.insert(key, now);
                        }
                    }
                }
                if any_new
                    && !dock.dismissed.get()
                    && let Some((saved_items, saved_title, saved_replaying)) =
                        dock.last_render.borrow().clone()
                {
                    dock.render_from_caches(
                        &saved_items,
                        saved_title.as_deref(),
                        saved_replaying,
                    );
                }
            }
            if dock.discovery_dirty.replace(false)
                && let Some((saved_items, _, _)) = dock.last_render.borrow().clone()
            {
                dock.schedule_background_discovery(&saved_items);
            }
        });
    }

    fn apply_header_state(&self, next: DockHeaderState) {
        {
            let prev = self.last_header.borrow();
            if prev.as_ref() == Some(&next) {
                return;
            }
        }
        *self.last_header.borrow_mut() = Some(next.clone());

        if self.title_label.label().as_str() != next.summary.as_str() {
            self.title_label.set_label(&next.summary);
        }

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
        self.dismiss_btn.set_visible(next.active_count == 0);

        if let Some(reveal) = next.reveal_child {
            self.revealer.set_reveal_child(reveal);
            self.chevron.set_icon_name(Some(if reveal {
                "agy-chevron-down-symbolic"
            } else {
                "agy-chevron-right-symbolic"
            }));
        }
    }

    fn render_from_caches(
        &self,
        items: &[SubagentItem],
        swarm_title: Option<&str>,
        replaying: bool,
    ) {
        let active_count = if replaying {
            0
        } else {
            items.iter().filter(|s| s.status.is_active()).count()
        };
        let failed_count = items
            .iter()
            .filter(|s| matches!(s.status, SubagentStatus::Failed))
            .count();
        let any_swarm = items.iter().any(|s| s.is_swarm);
        let prefix = match swarm_title.filter(|t| !t.trim().is_empty()) {
            Some(t) => truncate_chars(t.trim(), 22),
            None if any_swarm => "Swarm".to_string(),
            None if items.len() == 1 => i18n::t("chat.dock.subagent_singular").to_string(),
            None => i18n::t("chat.dock.subagents_plural").to_string(),
        };

        let summary = if active_count > 0 {
            if items.len() == 1 {
                i18n::tf("chat.dock.summary_working_one", &[("prefix", &prefix)])
            } else {
                i18n::tf(
                    "chat.dock.summary_working_many",
                    &[
                        ("prefix", &prefix),
                        ("active", &active_count.to_string()),
                        ("total", &items.len().to_string()),
                    ],
                )
            }
        } else if failed_count > 0 {
            i18n::tf(
                "chat.dock.summary_failed",
                &[("prefix", &prefix), ("n", &failed_count.to_string())],
            )
        } else if items.len() == 1 {
            i18n::tf("chat.dock.summary_done_one", &[("prefix", &prefix)])
        } else {
            i18n::tf(
                "chat.dock.summary_done_many",
                &[("prefix", &prefix), ("n", &items.len().to_string())],
            )
        };

        let reveal_child = if !self.user_collapsed.get() {
            Some(active_count > 0)
        } else {
            None
        };

        self.apply_header_state(DockHeaderState {
            summary,
            active_count,
            failed_count,
            any_swarm,
            reveal_child,
        });

        let cids = self.discovered_cids.borrow();
        let desired: Vec<(DockRowFingerprint, usize, &SubagentItem)> = items
            .iter()
            .enumerate()
            .map(|(idx, sa)| {
                let eff_status = if replaying && sa.status.is_active() {
                    SubagentStatus::Completed
                } else {
                    sa.status
                };
                let lookup_key = sa.roster_name.as_deref().unwrap_or(&sa.role);
                let resolved_cid = sa.child_session_id.clone().or_else(|| {
                    if sa.parent_session_id.is_empty() {
                        None
                    } else {
                        cids.get(&(sa.parent_session_id.clone(), lookup_key.to_string()))
                            .cloned()
                    }
                });
                let sub_text = match (&sa.output_preview, &sa.prompt_preview) {
                    (Some(out), _) if !out.trim().is_empty() => clean_single_line(out, 56),
                    (_, Some(pr)) if !pr.trim().is_empty() => clean_single_line(pr, 56),
                    _ => match eff_status {
                        SubagentStatus::Running => i18n::t("chat.swarm.activity.running").to_string(),
                        SubagentStatus::Waiting => i18n::t("chat.swarm.activity.waiting").to_string(),
                        SubagentStatus::Completed => i18n::t("chat.swarm.status.done").to_string(),
                        SubagentStatus::Failed => i18n::t("chat.swarm.activity.failed").to_string(),
                        SubagentStatus::Killed => i18n::t("chat.swarm.activity.stopped").to_string(),
                    },
                };
                let model = sa
                    .model
                    .as_deref()
                    .filter(|m| !m.is_empty() && *m != "inherit")
                    .map(str::to_string);
                let fp = DockRowFingerprint {
                    tool_call_id: sa.tool_call_id.clone(),
                    worker_idx: idx,
                    eff_status,
                    role: sa.role.clone(),
                    roster_name: sa.roster_name.clone(),
                    model,
                    type_name: sa.type_name.clone(),
                    sub_text,
                    resolved_cid,
                    prompt_preview: sa.prompt_preview.clone(),
                    output_preview: sa.output_preview.clone(),
                    is_swarm: sa.is_swarm,
                };
                (fp, idx, sa)
            })
            .collect();
        drop(cids);

        let mut rendered = self.rendered_rows.borrow_mut();
        let can_patch = rendered.len() == desired.len()
            && rendered
                .iter()
                .zip(desired.iter())
                .all(|(cur, (dfp, _, _))| cur.fp.same_slot(dfp));

        if can_patch {
            for (existing, (desired_fp, _, sa)) in rendered.iter_mut().zip(desired.into_iter()) {
                if existing.fp != desired_fp {
                    let next_row = self.build_dock_row(sa, &desired_fp);
                    self.rows_box
                        .insert_child_after(&next_row, Some(&existing.widget));
                    self.rows_box.remove(&existing.widget);
                    existing.widget = next_row;
                    existing.fp = desired_fp;
                }
            }
        } else {
            while let Some(c) = self.rows_box.first_child() {
                self.rows_box.remove(&c);
            }
            rendered.clear();
            for (fp, _, sa) in desired {
                let row = self.build_dock_row(sa, &fp);
                self.rows_box.append(&row);
                rendered.push(RenderedDockRow { fp, widget: row });
            }
        }
        drop(rendered);

        self.container.set_visible(true);
    }

    fn build_dock_row(&self, sa: &SubagentItem, fp: &DockRowFingerprint) -> gtk::Box {
        let color_class = worker_color_class_by_index(fp.worker_idx);
        let role_icon = worker_role_icon(sa);

        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .css_classes(["subagent-corner-row", color_class])
            .build();

        let avatar = build_worker_avatar(
            role_icon,
            color_class,
            matches!(fp.eff_status, SubagentStatus::Running),
        );
        row.append(&avatar);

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
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "heading", "swarm-worker-name", color_class])
                .build(),
        );
        top_row.append(&build_status_indicator(fp.eff_status));
        top_row.append(&gtk::Box::builder().hexpand(true).build());

        if let Some(m) = fp.model.as_deref() {
            top_row.append(&build_model_pill(m));
        } else if let Some(kind) = sa.type_name.as_deref().filter(|t| !sa.is_swarm && !t.is_empty()) {
            top_row.append(
                &gtk::Label::builder()
                    .label(kind)
                    .tooltip_text(kind)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(14)
                    .css_classes(["caption", "subagent-type-pill"])
                    .build(),
            );
        }
        text_col.append(&top_row);

        text_col.append(
            &gtk::Label::builder()
                .label(&fp.sub_text)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["dim-label", "caption"])
                .build(),
        );

        row.append(&text_col);

        if let Some(open_prev) = self.on_preview.clone() {
            let eye_btn = gtk::Button::builder()
                .icon_name("agy-eye-symbolic")
                .tooltip_text(i18n::t("chat.dock.open_transcript_tooltip"))
                .valign(gtk::Align::Center)
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let sa_clone = sa.clone();
            let cid_for_log = fp.resolved_cid.clone();
            let model_for_log = fp.model.clone();
            let is_active = fp.eff_status.is_active();
            eye_btn.connect_clicked(move |_| {
                open_prev(PreviewItem {
                    id: format!("subagent-transcript:{}", sa_clone.tool_call_id),
                    title: sa_clone.role.clone(),
                    subtitle: Some(if sa_clone.is_swarm {
                        i18n::t("chat.swarm.worker_label").into()
                    } else {
                        i18n::t("chat.dock.subagent_singular").into()
                    }),
                    icon_name: "agy-subagent-symbolic",
                    badge: model_for_log.clone().or_else(|| sa_clone.type_name.clone()),
                    kind: PreviewObjectKind::SubagentTranscript {
                        conversation_id: cid_for_log.clone(),
                        parent_session_id: sa_clone.parent_session_id.clone(),
                        role: sa_clone.role.clone(),
                        roster_name: sa_clone.roster_name.clone(),
                        type_name: sa_clone.type_name.clone(),
                        model: model_for_log.clone(),
                        prompt_preview: sa_clone.prompt_preview.clone(),
                        output_preview: sa_clone.output_preview.clone(),
                        is_swarm: sa_clone.is_swarm,
                        is_active,
                    },
                });
            });
            row.append(&eye_btn);
        }

        if let Some(child_sid) = fp.resolved_cid.clone() {
            let open_btn = gtk::Button::builder()
                .icon_name("agy-arrow-right-symbolic")
                .tooltip_text(i18n::tf(
                    "chat.swarm.open_acp_session_tooltip",
                    &[("id", &child_sid)],
                ))
                .valign(gtk::Align::Center)
                .focus_on_click(false)
                .css_classes(["flat", "circular", "subagent-open-btn"])
                .build();
            let cb = Rc::clone(&self.on_open_subagent);
            let role_owned = sa.role.clone();
            open_btn.connect_clicked(move |_| cb(child_sid.clone(), role_owned.clone()));
            row.append(&open_btn);
        }

        row
    }
}
