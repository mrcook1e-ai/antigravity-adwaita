//! Live auto-refreshing read-only Subagent & Swarm Transcript viewer for `Просмотр`.
//! Implemented by the `swarm-transcripts` track.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{TodoItem, TodoStatus, truncate_chars};
use crate::transcript::{
    ParsedTranscript, TranscriptDelta, TranscriptEntry, TranscriptEntryKind,
    discover_child_conversation_id, format_transcript_as_markdown, read_transcript_delta,
};

use super::super::{PreviewEvent, PreviewEventHandler, emit_preview_event};
use super::render::render_markdown_into_pad;

const TRANSCRIPT_POLL_MS: u64 = 1500;
const MAX_TOOL_RESULT_EXPANDED_CHARS: usize = 6000;
const MAX_INITIAL_TRANSCRIPT_ENTRIES: usize = 80;
const MAX_MOUNTED_TRANSCRIPT_ENTRIES: usize = 240;
const IDLE_SPINNER_POLLS: u32 = 20;
const COMPLETION_SPINNER_POLLS: u32 = 2;

fn compute_steps_fingerprint(steps: &[TodoItem]) -> u64 {
    let mut h = DefaultHasher::new();
    steps.len().hash(&mut h);
    for s in steps {
        s.title.hash(&mut h);
        std::mem::discriminant(&s.status).hash(&mut h);
    }
    h.finish()
}

fn compute_earlier_batch_range(visible_start: usize, batch_size: usize) -> Option<(usize, usize)> {
    if visible_start == 0 || batch_size == 0 {
        return None;
    }
    let start = visible_start.saturating_sub(batch_size);
    Some((start, visible_start))
}

fn compute_trim_excess(
    visible_start: usize,
    rendered_end: usize,
    max_mounted: usize,
    was_at_bottom: bool,
) -> usize {
    if !was_at_bottom {
        return 0;
    }
    rendered_end
        .saturating_sub(visible_start)
        .saturating_sub(max_mounted)
}

struct TranscriptViewerState {
    parent_session_id: String,
    lookup_key: String,
    role: String,
    initial_model: Option<String>,
    output_preview: Option<String>,
    is_active: bool,
    workspace_cwd: Option<PathBuf>,
    code_line_numbers: Rc<Cell<bool>>,
    event_handler: PreviewEventHandler,
    resolved_cid: Option<String>,
    parsed: Option<ParsedTranscript>,
    rendered_entries: usize,
    visible_start_idx: usize,
    last_byte_offset: u64,
    last_steps_fp: Option<u64>,
    last_fallback_key: Option<(Option<String>, Option<String>)>,
    unchanged_polls: u32,
    fetch_gen: u64,
    in_flight: bool,
    pending_refresh: bool,
    disposed: bool,
    viewer_root: glib::WeakRef<gtk::Box>,
    scroller: glib::WeakRef<gtk::ScrolledWindow>,
    auto_toggle: glib::WeakRef<gtk::ToggleButton>,
    status_spinner: glib::WeakRef<adw::Spinner>,
    status_pill: glib::WeakRef<gtk::Label>,
    model_badge: glib::WeakRef<gtk::Label>,
    activity_lbl: glib::WeakRef<gtk::Label>,
    copy_md_btn: glib::WeakRef<gtk::Button>,
    open_acp_btn: glib::WeakRef<gtk::Button>,
    load_earlier_btn: glib::WeakRef<gtk::Button>,
    steps_box: glib::WeakRef<gtk::Box>,
    feed_box: glib::WeakRef<gtk::Box>,
    fallback_box: glib::WeakRef<gtk::Box>,
    poll_source: Option<glib::SourceId>,
}

impl TranscriptViewerState {
    fn dispose(&mut self) {
        self.disposed = true;
        self.in_flight = false;
        self.pending_refresh = false;
        self.fetch_gen = self.fetch_gen.wrapping_add(1);
        if let Some(sid) = self.poll_source.take() {
            sid.remove();
        }
        self.parsed = None;
        self.output_preview = None;
        self.last_steps_fp = None;
        self.last_fallback_key = None;
    }
}

struct TranscriptFetchOutcome {
    discovered_cid: Option<String>,
    delta: Option<TranscriptDelta>,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::ui::preview_pane) fn build_subagent_transcript_view(
    container: &gtk::Box,
    _meta_bar: &gtk::Box,
    conversation_id: Option<&str>,
    parent_session_id: &str,
    role: &str,
    roster_name: Option<&str>,
    type_name: Option<&str>,
    model: Option<&str>,
    prompt_preview: Option<&str>,
    output_preview: Option<&str>,
    is_swarm: bool,
    is_active: bool,
    workspace_cwd: Option<PathBuf>,
    code_line_numbers: &Rc<Cell<bool>>,
    event_handler: &PreviewEventHandler,
) {
    let viewer_root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .css_classes(["transcript-viewer"])
        .build();

    // Compact narrow-safe 2-row header toolbar (fits inside 280px right sidebar without overflowing)
    let header_wrap = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes(["workspace-sub-bar", "transcript-toolbar"])
        .build();

    let status_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(5)
        .valign(gtk::Align::Center)
        .build();

    let status_spinner = adw::Spinner::new();
    status_spinner.set_visible(is_active);
    status_row.append(&status_spinner);

    let status_pill = gtk::Label::builder()
        .label(if is_active {
            i18n::t("preview.transcript.status_running")
        } else {
            i18n::t("preview.transcript.status_log")
        })
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(14)
        .css_classes(["caption", "subagent-type-pill"])
        .build();
    status_row.append(&status_pill);

    if let Some(kind) = type_name.map(str::trim).filter(|s| !s.is_empty()) {
        status_row.append(
            &gtk::Label::builder()
                .label(kind)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(12)
                .tooltip_text(kind)
                .css_classes(["caption", "structured-count-pill"])
                .build(),
        );
    }

    let clean_model = model
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "inherit")
        .map(str::to_string);
    let model_badge = gtk::Label::builder()
        .label(clean_model.as_deref().unwrap_or(""))
        .tooltip_text(clean_model.as_deref().unwrap_or(""))
        .visible(clean_model.is_some())
        .hexpand(true)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(24)
        .css_classes(["caption", "structured-count-pill", "monospace"])
        .build();
    status_row.append(&model_badge);

    let controls_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();

    let activity_lbl = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .hexpand(true)
        .width_chars(0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .visible(true)
        .css_classes(["dim-label", "caption"])
        .build();
    controls_row.append(&activity_lbl);

    let auto_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.transcript.auto_label"))
        .active(is_active)
        .tooltip_text(i18n::t("preview.transcript.auto_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "caption", "web-console-toggle"])
        .build();
    controls_row.append(&auto_toggle);

    let refresh_btn = gtk::Button::builder()
        .icon_name("agy-refresh-symbolic")
        .tooltip_text(i18n::t("preview.transcript.refresh_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    controls_row.append(&refresh_btn);

    let copy_md_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text(i18n::t("preview.transcript.copy_md_tip"))
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    controls_row.append(&copy_md_btn);

    let open_acp_btn = gtk::Button::builder()
        .label(i18n::t("preview.transcript.chat_btn"))
        .tooltip_text(i18n::t("preview.transcript.chat_btn_tip"))
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "caption", "subagent-open-btn"])
        .build();
    controls_row.append(&open_acp_btn);

    header_wrap.append(&status_row);
    header_wrap.append(&controls_row);
    viewer_root.append(&header_wrap);

    // Body scroller
    let body_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(12)
        .margin_end(12)
        .build();

    if let Some(brief) = prompt_preview.map(str::trim).filter(|s| !s.is_empty()) {
        let brief_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["step-card", "transcript-brief-card"])
            .build();
        let brief_title = if is_swarm {
            i18n::tf("preview.transcript.brief_role", &[("role", role)])
        } else {
            i18n::t("preview.transcript.brief_default").to_string()
        };
        brief_card.append(
            &gtk::Label::builder()
                .label(brief_title)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .css_classes(["caption", "heading", "dim-label"])
                .build(),
        );
        brief_card.append(
            &gtk::Label::builder()
                .label(brief)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .width_chars(0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .css_classes(["caption"])
                .build(),
        );
        body_content.append(&brief_card);
    }

    let steps_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .visible(false)
        .css_classes(["step-card", "plan-box", "transcript-steps-card"])
        .build();
    body_content.append(&steps_box);

    let load_earlier_btn = gtk::Button::builder()
        .label(i18n::t("preview.transcript.load_earlier"))
        .halign(gtk::Align::Center)
        .focus_on_click(false)
        .visible(false)
        .css_classes(["pill", "caption"])
        .build();
    body_content.append(&load_earlier_btn);

    let feed_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["transcript-feed"])
        .build();
    body_content.append(&feed_box);

    let fallback_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .visible(false)
        .build();
    body_content.append(&fallback_box);

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&body_content)
        .build();
    viewer_root.append(&scroller);
    container.append(&viewer_root);

    let lookup_key = roster_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(role)
        .to_string();

    let resolved_cid = conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let state = Rc::new(RefCell::new(TranscriptViewerState {
        parent_session_id: parent_session_id.to_string(),
        lookup_key,
        role: role.to_string(),
        initial_model: clean_model,
        output_preview: output_preview
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        is_active,
        workspace_cwd,
        code_line_numbers: Rc::clone(code_line_numbers),
        event_handler: Rc::clone(event_handler),
        resolved_cid,
        parsed: None,
        rendered_entries: 0,
        visible_start_idx: 0,
        last_byte_offset: 0,
        last_steps_fp: None,
        last_fallback_key: None,
        unchanged_polls: 0,
        fetch_gen: 0,
        in_flight: false,
        pending_refresh: false,
        disposed: false,
        viewer_root: viewer_root.downgrade(),
        scroller: scroller.downgrade(),
        auto_toggle: auto_toggle.downgrade(),
        status_spinner: status_spinner.downgrade(),
        status_pill: status_pill.downgrade(),
        model_badge: model_badge.downgrade(),
        activity_lbl: activity_lbl.downgrade(),
        copy_md_btn: copy_md_btn.downgrade(),
        open_acp_btn: open_acp_btn.downgrade(),
        load_earlier_btn: load_earlier_btn.downgrade(),
        steps_box: steps_box.downgrade(),
        feed_box: feed_box.downgrade(),
        fallback_box: fallback_box.downgrade(),
        poll_source: None,
    }));

    // Render immediate placeholder/ACP fallback and trigger async background load
    sync_transcript_ui(&state, false, false);
    refresh_transcript(&state, false);

    {
        let weak_st = Rc::downgrade(&state);
        load_earlier_btn.connect_clicked(move |_| {
            if let Some(st_ref) = weak_st.upgrade() {
                load_earlier_entries(&st_ref);
            }
        });
    }

    // Wire manual refresh
    {
        let weak_st = Rc::downgrade(&state);
        refresh_btn.connect_clicked(move |_| {
            if let Some(st_ref) = weak_st.upgrade() {
                refresh_transcript(&st_ref, true);
            }
        });
    }

    // Wire Copy Markdown
    {
        let weak_st = Rc::downgrade(&state);
        copy_md_btn.connect_clicked(move |_| {
            let Some(st_ref) = weak_st.upgrade() else {
                return;
            };
            let (md_opt, eh) = {
                let st = st_ref.borrow();
                let md = st
                    .parsed
                    .as_ref()
                    .map(|p| format_transcript_as_markdown(p, &st.role));
                (md, Rc::clone(&st.event_handler))
            };
            if let Some(md) = md_opt {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&md);
                }
                emit_preview_event(
                    &eh,
                    PreviewEvent::Toast(
                        i18n::t("preview.transcript.copied_md_toast").to_string(),
                    ),
                );
            }
        });
    }

    // Wire Open ACP session
    {
        let weak_st = Rc::downgrade(&state);
        open_acp_btn.connect_clicked(move |_| {
            let Some(st_ref) = weak_st.upgrade() else {
                return;
            };
            let (cid_opt, role_owned, eh) = {
                let st = st_ref.borrow();
                (
                    st.resolved_cid.clone(),
                    st.role.clone(),
                    Rc::clone(&st.event_handler),
                )
            };
            if let Some(child_session_id) = cid_opt {
                emit_preview_event(
                    &eh,
                    PreviewEvent::OpenSubagent {
                        child_session_id,
                        role: role_owned,
                    },
                );
            }
        });
    }

    // Wire auto-refresh toggle and widget map/unmap/destroy lifecycle
    {
        let weak_st = Rc::downgrade(&state);
        auto_toggle.connect_toggled(move |btn| {
            let Some(st_ref) = weak_st.upgrade() else {
                return;
            };
            if btn.is_active() {
                refresh_transcript(&st_ref, false);
                start_polling(&st_ref);
            } else {
                stop_polling(&st_ref);
            }
        });
    }

    {
        let weak_st = Rc::downgrade(&state);
        viewer_root.connect_map(move |_| {
            let Some(st_ref) = weak_st.upgrade() else {
                return;
            };
            refresh_transcript(&st_ref, false);
            let should_poll = st_ref
                .borrow()
                .auto_toggle
                .upgrade()
                .is_some_and(|t| t.is_active());
            if should_poll {
                start_polling(&st_ref);
            }
        });
    }

    {
        let weak_st = Rc::downgrade(&state);
        viewer_root.connect_unmap(move |_| {
            if let Some(st_ref) = weak_st.upgrade() {
                stop_polling(&st_ref);
            }
        });
    }

    {
        let state_owner = Rc::clone(&state);
        viewer_root.connect_destroy(move |_| {
            if let Ok(mut st) = state_owner.try_borrow_mut() {
                st.dispose();
            }
        });
    }

    if auto_toggle.is_active() && viewer_root.is_mapped() {
        start_polling(&state);
    }
}

fn start_polling(state: &Rc<RefCell<TranscriptViewerState>>) {
    if state.borrow().poll_source.is_some() || state.borrow().disposed {
        return;
    }
    let weak_st: Weak<RefCell<TranscriptViewerState>> = Rc::downgrade(state);

    let sid = glib::timeout_add_local(Duration::from_millis(TRANSCRIPT_POLL_MS), move || {
        let Some(st_ref) = weak_st.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let keep_going = {
            let st = st_ref.borrow();
            if st.disposed {
                false
            } else {
                let mapped = st.viewer_root.upgrade().is_some_and(|r| r.is_mapped());
                let active = st.auto_toggle.upgrade().is_some_and(|t| t.is_active());
                mapped && active
            }
        };
        if !keep_going {
            if let Ok(mut st) = st_ref.try_borrow_mut() {
                st.poll_source = None;
            }
            return glib::ControlFlow::Break;
        }
        refresh_transcript(&st_ref, false);
        glib::ControlFlow::Continue
    });

    state.borrow_mut().poll_source = Some(sid);
}

fn stop_polling(state: &Rc<RefCell<TranscriptViewerState>>) {
    if let Some(sid) = state.borrow_mut().poll_source.take() {
        sid.remove();
    }
}

fn refresh_transcript(state: &Rc<RefCell<TranscriptViewerState>>, force: bool) {
    let (my_gen, parent_session_id, lookup_key, known_cid, from_offset, prev_activity) = {
        let mut st = state.borrow_mut();
        if st.disposed {
            return;
        }
        if st.in_flight && !force {
            st.pending_refresh = true;
            return;
        }
        st.fetch_gen = st.fetch_gen.wrapping_add(1);
        st.in_flight = true;
        st.pending_refresh = false;
        let from_offset = st.parsed.as_ref().map_or(0, |p| p.byte_offset);
        let prev_activity = st
            .parsed
            .as_ref()
            .and_then(|p| p.current_activity.clone());
        (
            st.fetch_gen,
            st.parent_session_id.clone(),
            st.lookup_key.clone(),
            st.resolved_cid.clone(),
            from_offset,
            prev_activity,
        )
    };

    let (tx, rx) = async_channel::bounded::<TranscriptFetchOutcome>(1);
    std::thread::spawn(move || {
        let discovered_cid = known_cid
            .or_else(|| discover_child_conversation_id(&parent_session_id, &lookup_key));
        let delta = discovered_cid
            .as_deref()
            .and_then(|cid| read_transcript_delta(cid, from_offset, prev_activity));
        let _ = tx.send_blocking(TranscriptFetchOutcome {
            discovered_cid,
            delta,
        });
    });

    let weak_st = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        let Ok(outcome) = rx.recv().await else {
            if let Some(st_ref) = weak_st.upgrade() {
                let followup = {
                    let mut st = st_ref.borrow_mut();
                    if st.disposed || st.fetch_gen != my_gen {
                        false
                    } else {
                        st.in_flight = false;
                        let f = st.pending_refresh;
                        st.pending_refresh = false;
                        f
                    }
                };
                if followup {
                    refresh_transcript(&st_ref, false);
                }
            }
            return;
        };
        let Some(st_ref) = weak_st.upgrade() else {
            return;
        };
        let result = {
            let mut st = st_ref.borrow_mut();
            if st.disposed || st.fetch_gen != my_gen {
                None
            } else {
                st.in_flight = false;
                let followup = st.pending_refresh;
                st.pending_refresh = false;
                let (changed, reset_feed) = apply_fetch_outcome_data(&mut st, outcome);
                Some((changed, reset_feed, followup))
            }
        };
        if let Some((changed, reset_feed, followup)) = result {
            sync_transcript_ui(&st_ref, changed, reset_feed);
            if followup {
                refresh_transcript(&st_ref, false);
            }
        }
    });
}

fn apply_fetch_outcome_data(
    st: &mut TranscriptViewerState,
    outcome: TranscriptFetchOutcome,
) -> (bool, bool) {
    if st.resolved_cid.is_none() && outcome.discovered_cid.is_some() {
        st.resolved_cid = outcome.discovered_cid;
    }

    let mut changed = false;
    let mut reset_feed = false;
    let mut dropped_delta = 0usize;

    if let Some(delta) = outcome.delta {
        if let Some(existing) = st.parsed.as_mut() {
            let prev_dropped = existing.dropped_entries;
            let (d_changed, d_reset) = existing.apply_delta(delta);
            changed = d_changed;
            reset_feed = d_reset;
            if !d_reset {
                dropped_delta = existing.dropped_entries.saturating_sub(prev_dropped);
            }
        } else {
            match delta {
                TranscriptDelta::Reset(fresh) => {
                    st.parsed = Some(fresh);
                    changed = true;
                    reset_feed = true;
                }
                TranscriptDelta::Appended {
                    new_entries,
                    latest_steps,
                    current_activity,
                    added_tool_calls,
                    model,
                    byte_offset,
                } => {
                    let mut fresh = ParsedTranscript::default();
                    fresh.apply_delta(TranscriptDelta::Appended {
                        new_entries,
                        latest_steps,
                        current_activity,
                        added_tool_calls,
                        model,
                        byte_offset,
                    });
                    st.parsed = Some(fresh);
                    changed = true;
                    reset_feed = true;
                }
                TranscriptDelta::Unchanged => {}
            }
        }
    }

    if !reset_feed && dropped_delta > 0 {
        if dropped_delta <= st.visible_start_idx {
            st.visible_start_idx -= dropped_delta;
            st.rendered_entries = st.rendered_entries.saturating_sub(dropped_delta);
        } else {
            reset_feed = true;
        }
    }

    if changed {
        st.unchanged_polls = 0;
    } else {
        st.unchanged_polls = st.unchanged_polls.saturating_add(1);
    }

    (changed, reset_feed)
}

/// Synchronizes GTK widgets from `TranscriptViewerState` without holding `RefCell` borrows across GTK calls.
fn sync_transcript_ui(
    state: &Rc<RefCell<TranscriptViewerState>>,
    changed: bool,
    reset_feed: bool,
) {
    struct SyncSnapshot {
        disposed: bool,
        cid_opt: Option<String>,
        has_local: bool,
        effective_active: bool,
        model_txt: Option<String>,
        summary: String,
        clear_fallback: bool,
        fallback_render_key: Option<(Option<String>, Option<String>)>,
        output_preview: Option<String>,
        role: String,
        steps_update: Option<(u64, Vec<TodoItem>)>,
        should_update_feed: bool,
        feed_append: Vec<TranscriptEntry>,
        initial_visible_start: usize,
        total_entries: usize,
        new_byte_offset: u64,
        cwd: Option<PathBuf>,
        line_nums: Rc<Cell<bool>>,
        eh: PreviewEventHandler,
        open_acp_btn: Option<gtk::Button>,
        copy_md_btn: Option<gtk::Button>,
        fallback_box: Option<gtk::Box>,
        feed_box: Option<gtk::Box>,
        status_spinner: Option<adw::Spinner>,
        model_badge: Option<gtk::Label>,
        status_pill: Option<gtk::Label>,
        activity_lbl: Option<gtk::Label>,
        steps_box: Option<gtk::Box>,
        load_earlier_btn: Option<gtk::Button>,
        scroller: Option<gtk::ScrolledWindow>,
    }

    let snap = {
        let st = state.borrow();
        if st.disposed {
            return;
        }
        let has_local = st.parsed.is_some();
        let effective_active = if !st.is_active {
            false
        } else if let Some(parsed) = st.parsed.as_ref() {
            if parsed.indicates_completion() && st.unchanged_polls >= COMPLETION_SPINNER_POLLS {
                false
            } else if parsed.current_activity.is_none() && st.unchanged_polls >= 10 {
                false
            } else {
                st.unchanged_polls < IDLE_SPINNER_POLLS
            }
        } else {
            st.unchanged_polls < IDLE_SPINNER_POLLS
        };

        let model_txt = st
            .initial_model
            .clone()
            .or_else(|| st.parsed.as_ref().and_then(|p| p.model.clone()));
        let summary = if has_local {
            st.parsed
                .as_ref()
                .and_then(|p| {
                    p.live_activity_summary(effective_active).or_else(|| {
                        Some(i18n::tf(
                            "preview.transcript.entries_count",
                            &[("n", &p.entries.len().to_string())],
                        ))
                    })
                })
                .unwrap_or_default()
        } else if effective_active {
            i18n::t("preview.transcript.waiting_log").to_string()
        } else {
            i18n::t("preview.transcript.log_not_found").to_string()
        };

        let should_update_feed = has_local && (changed || st.rendered_entries == 0);
        let total_entries = st.parsed.as_ref().map_or(0, |p| p.entries.len());
        let new_byte_offset = st.parsed.as_ref().map_or(0, |p| p.byte_offset);
        let initial_visible_start = if reset_feed {
            total_entries.saturating_sub(MAX_INITIAL_TRANSCRIPT_ENTRIES)
        } else {
            st.visible_start_idx
        };
        let append_from = if reset_feed {
            initial_visible_start
        } else {
            st.rendered_entries
        };
        let feed_append = if should_update_feed && total_entries > append_from {
            st.parsed
                .as_ref()
                .map(|p| p.entries[append_from..].to_vec())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let steps_update = if should_update_feed {
            st.parsed.as_ref().and_then(|p| {
                let fp = compute_steps_fingerprint(&p.latest_steps);
                (st.last_steps_fp != Some(fp)).then(|| (fp, p.latest_steps.clone()))
            })
        } else {
            None
        };

        let fallback_key = (st.resolved_cid.clone(), st.output_preview.clone());
        let fallback_render_key = if !has_local && st.last_fallback_key.as_ref() != Some(&fallback_key)
        {
            Some(fallback_key)
        } else {
            None
        };

        SyncSnapshot {
            disposed: st.disposed,
            cid_opt: st.resolved_cid.clone(),
            has_local,
            effective_active,
            model_txt,
            summary,
            clear_fallback: has_local && st.last_fallback_key.is_some(),
            fallback_render_key,
            output_preview: st.output_preview.clone(),
            role: st.role.clone(),
            steps_update,
            should_update_feed,
            feed_append,
            initial_visible_start,
            total_entries,
            new_byte_offset,
            cwd: st.workspace_cwd.clone(),
            line_nums: Rc::clone(&st.code_line_numbers),
            eh: Rc::clone(&st.event_handler),
            open_acp_btn: st.open_acp_btn.upgrade(),
            copy_md_btn: st.copy_md_btn.upgrade(),
            fallback_box: st.fallback_box.upgrade(),
            feed_box: st.feed_box.upgrade(),
            status_spinner: st.status_spinner.upgrade(),
            model_badge: st.model_badge.upgrade(),
            status_pill: st.status_pill.upgrade(),
            activity_lbl: st.activity_lbl.upgrade(),
            steps_box: st.steps_box.upgrade(),
            load_earlier_btn: st.load_earlier_btn.upgrade(),
            scroller: st.scroller.upgrade(),
        }
    };

    if snap.disposed {
        return;
    }

    if let Some(open_acp_btn) = &snap.open_acp_btn {
        open_acp_btn.set_visible(snap.cid_opt.is_some());
        if let Some(cid) = &snap.cid_opt {
            open_acp_btn.set_tooltip_text(Some(&i18n::tf(
                "preview.agent.open_acp_session_tip",
                &[("cid", cid)],
            )));
        }
    }
    if let Some(copy_md_btn) = &snap.copy_md_btn {
        copy_md_btn.set_visible(snap.has_local);
    }
    if let Some(fallback_box) = &snap.fallback_box {
        fallback_box.set_visible(!snap.has_local);
        if snap.clear_fallback {
            while let Some(c) = fallback_box.first_child() {
                fallback_box.remove(&c);
            }
        }
    }
    if let Some(feed_box) = &snap.feed_box {
        feed_box.set_visible(snap.has_local);
    }
    if let Some(spinner) = &snap.status_spinner {
        spinner.set_visible(snap.effective_active);
    }

    if snap.has_local {
        if let Some(m) = &snap.model_txt
            && let Some(model_badge) = &snap.model_badge
        {
            model_badge.set_label(m);
            model_badge.set_tooltip_text(Some(m));
            model_badge.set_visible(true);
        }
        if let Some(status_pill) = &snap.status_pill {
            status_pill.remove_css_class("tool-status-ok");
            status_pill.remove_css_class("todo-status-active");
            if snap.effective_active {
                status_pill.set_label(i18n::t("preview.transcript.status_running"));
                status_pill.add_css_class("todo-status-active");
            } else {
                status_pill.set_label(i18n::t("preview.transcript.status_log"));
                status_pill.add_css_class("tool-status-ok");
            }
        }
        if let Some(activity_lbl) = &snap.activity_lbl {
            activity_lbl.set_label(&snap.summary);
            activity_lbl.set_tooltip_text((!snap.summary.is_empty()).then_some(snap.summary.as_str()));
            activity_lbl.set_visible(true);
        }

        if snap.should_update_feed {
            let was_at_bottom = snap
                .scroller
                .as_ref()
                .is_some_and(is_scrolled_near_bottom);
            if let Some((_, steps)) = &snap.steps_update
                && let Some(steps_box) = &snap.steps_box
            {
                render_steps_checklist(steps_box, steps);
            }

            let mut final_visible_start = snap.initial_visible_start;
            let final_rendered = if !snap.feed_append.is_empty() || reset_feed {
                snap.total_entries
            } else {
                snap.initial_visible_start
            };

            if let Some(feed_box) = &snap.feed_box {
                if reset_feed {
                    while let Some(c) = feed_box.first_child() {
                        feed_box.remove(&c);
                    }
                }
                for entry in &snap.feed_append {
                    let row = build_entry_widget(
                        entry,
                        snap.cwd.clone(),
                        &snap.line_nums,
                        &snap.eh,
                    );
                    feed_box.append(&row);
                }
                let trim_n = compute_trim_excess(
                    final_visible_start,
                    final_rendered,
                    MAX_MOUNTED_TRANSCRIPT_ENTRIES,
                    was_at_bottom,
                );
                if trim_n > 0 {
                    let mut trimmed = 0usize;
                    while trimmed < trim_n {
                        if let Some(first) = feed_box.first_child() {
                            feed_box.remove(&first);
                            trimmed += 1;
                        } else {
                            break;
                        }
                    }
                    final_visible_start += trimmed;
                }
            }

            {
                let mut st = state.borrow_mut();
                if let Some((fp, _)) = snap.steps_update {
                    st.last_steps_fp = Some(fp);
                }
                if reset_feed || !snap.feed_append.is_empty() {
                    st.visible_start_idx = final_visible_start;
                    st.rendered_entries = snap.total_entries;
                } else {
                    st.visible_start_idx = final_visible_start;
                }
                st.last_byte_offset = snap.new_byte_offset;
                if snap.clear_fallback {
                    st.last_fallback_key = None;
                }
            }

            update_earlier_button_widget(snap.load_earlier_btn.as_ref(), final_visible_start);

            if was_at_bottom && let Some(scroller) = &snap.scroller {
                let adj_weak = scroller.vadjustment().downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(adj) = adj_weak.upgrade() {
                        let target = (adj.upper() - adj.page_size()).max(0.0);
                        adj.set_value(target);
                    }
                });
            }
        } else if snap.clear_fallback {
            state.borrow_mut().last_fallback_key = None;
        }
    } else {
        if let Some(status_pill) = &snap.status_pill {
            status_pill.remove_css_class("tool-status-ok");
            status_pill.remove_css_class("todo-status-active");
            status_pill.set_label(i18n::t("preview.transcript.acp_summary_pill"));
        }
        if let Some(activity_lbl) = &snap.activity_lbl {
            activity_lbl.set_label(&snap.summary);
            activity_lbl.set_visible(true);
        }
        if let Some(steps_box) = &snap.steps_box {
            steps_box.set_visible(false);
        }
        if let Some(load_earlier_btn) = &snap.load_earlier_btn {
            load_earlier_btn.set_visible(false);
        }
        if let Some(new_key) = snap.fallback_render_key
            && let Some(fallback_box) = &snap.fallback_box
        {
            render_acp_fallback_widgets(
                fallback_box,
                snap.cid_opt.as_deref(),
                snap.output_preview.as_deref(),
                &snap.role,
                &snap.eh,
            );
            state.borrow_mut().last_fallback_key = Some(new_key);
        }
    }
}

fn update_earlier_button_widget(btn: Option<&gtk::Button>, visible_start_idx: usize) {
    let Some(load_earlier_btn) = btn else {
        return;
    };
    if visible_start_idx > 0 {
        let batch = visible_start_idx.min(MAX_INITIAL_TRANSCRIPT_ENTRIES);
        load_earlier_btn.set_label(&i18n::tf(
            "preview.transcript.load_earlier_count",
            &[
                ("batch", &batch.to_string()),
                ("hidden", &visible_start_idx.to_string()),
            ],
        ));
        load_earlier_btn.set_visible(true);
    } else {
        load_earlier_btn.set_visible(false);
    }
}

fn load_earlier_entries(state: &Rc<RefCell<TranscriptViewerState>>) {
    let prep = {
        let st = state.borrow();
        if st.disposed {
            return;
        }
        let Some((start, end)) =
            compute_earlier_batch_range(st.visible_start_idx, MAX_INITIAL_TRANSCRIPT_ENTRIES)
        else {
            return;
        };
        let Some(feed_box) = st.feed_box.upgrade() else {
            return;
        };
        let entries_slice = st
            .parsed
            .as_ref()
            .and_then(|p| p.entries.get(start..end))
            .map(|s| s.to_vec())
            .unwrap_or_default();
        (
            start,
            entries_slice,
            st.workspace_cwd.clone(),
            Rc::clone(&st.code_line_numbers),
            Rc::clone(&st.event_handler),
            feed_box,
            st.scroller.upgrade(),
            st.load_earlier_btn.upgrade(),
        )
    };

    let (start, entries_slice, cwd, line_nums, eh, feed_box, scroller, load_earlier_btn) = prep;
    let dist_from_bottom = scroller.as_ref().map(|s| {
        let adj = s.vadjustment();
        (adj.upper() - adj.value()).max(0.0)
    });

    let mut rows = Vec::with_capacity(entries_slice.len());
    for entry in &entries_slice {
        rows.push(build_entry_widget(entry, cwd.clone(), &line_nums, &eh));
    }
    for row in rows.into_iter().rev() {
        feed_box.prepend(&row);
    }

    state.borrow_mut().visible_start_idx = start;
    update_earlier_button_widget(load_earlier_btn.as_ref(), start);

    // Anchor viewport relative to bottom so prepending earlier items does not jump the scroll position.
    if let (Some(scroller), Some(dist)) = (scroller, dist_from_bottom) {
        let adj_weak = scroller.vadjustment().downgrade();
        glib::idle_add_local_once(move || {
            if let Some(adj) = adj_weak.upgrade() {
                let max_val = (adj.upper() - adj.page_size()).max(0.0);
                let target = (adj.upper() - dist).clamp(0.0, max_val);
                adj.set_value(target);
            }
        });
    }
}

fn is_scrolled_near_bottom(scroller: &gtk::ScrolledWindow) -> bool {
    let adj = scroller.vadjustment();
    let overflow = adj.upper() - adj.page_size();
    overflow <= 24.0 || (overflow - adj.value()) <= 48.0
}

fn render_steps_checklist(steps_box: &gtk::Box, steps: &[TodoItem]) {
    while let Some(c) = steps_box.first_child() {
        steps_box.remove(&c);
    }
    if steps.is_empty() {
        steps_box.set_visible(false);
        return;
    }
    let done = steps
        .iter()
        .filter(|s| matches!(s.status, TodoStatus::Done))
        .count();
    steps_box.append(
        &gtk::Label::builder()
            .label(i18n::tf(
                "preview.transcript.steps_plan",
                &[
                    ("done", &done.to_string()),
                    ("total", &steps.len().to_string()),
                ],
            ))
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .css_classes(["caption", "heading", "dim-label"])
            .build(),
    );

    for item in steps {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        match item.status {
            TodoStatus::Done => {
                let ic = gtk::Image::from_icon_name("agy-circle-check-symbolic");
                ic.set_pixel_size(13);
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
                ic.set_pixel_size(13);
                ic.add_css_class("tool-status-fail");
                row.append(&ic);
            }
            TodoStatus::Skipped => {
                let ic = gtk::Image::from_icon_name("agy-minus-symbolic");
                ic.set_pixel_size(12);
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
        row.append(
            &gtk::Label::builder()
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
                .build(),
        );
        steps_box.append(&row);
    }
    steps_box.set_visible(true);
}

fn build_entry_widget(
    entry: &TranscriptEntry,
    workspace_cwd: Option<PathBuf>,
    code_line_numbers: &Rc<Cell<bool>>,
    event_handler: &PreviewEventHandler,
) -> gtk::Widget {
    match &entry.kind {
        TranscriptEntryKind::UserMessage(text) => {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .css_classes(["user-prompt-card", "transcript-user-card"])
                .build();
            card.append(
                &gtk::Label::builder()
                    .label(i18n::t("preview.transcript.prompt_label"))
                    .halign(gtk::Align::Start)
                    .css_classes(["caption", "heading", "dim-label"])
                    .build(),
            );
            card.append(
                &gtk::Label::builder()
                    .label(text)
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .width_chars(0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .build(),
            );
            card.upcast()
        }
        TranscriptEntryKind::Thinking(thought) => {
            let wrap = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .build();

            let inner_hdr = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .build();
            let bulb = gtk::Image::from_icon_name("agy-info-circle-symbolic");
            bulb.add_css_class("capsule-icon");
            inner_hdr.append(&bulb);
            inner_hdr.append(
                &gtk::Label::builder()
                    .label(i18n::tf(
                        "preview.transcript.reasoning_step",
                        &[("n", &entry.step_index.to_string())],
                    ))
                    .halign(gtk::Align::Start)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            let chev = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
            chev.add_css_class("dim-label");
            inner_hdr.append(&chev);

            let btn = gtk::Button::builder()
                .child(&inner_hdr)
                .halign(gtk::Align::Start)
                .focus_on_click(false)
                .css_classes(["flat", "quiet-disclosure-btn", "thought-capsule"])
                .build();

            let body_lbl = gtk::Label::builder()
                .label(thought)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .width_chars(0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .css_classes(["thought-body"])
                .build();

            let rev = gtk::Revealer::builder()
                .transition_type(gtk::RevealerTransitionType::SlideDown)
                .transition_duration(120)
                .reveal_child(false)
                .child(&body_lbl)
                .build();

            let rev_c = rev.downgrade();
            let chev_c = chev.downgrade();
            btn.connect_clicked(move |_| {
                let Some(rev_obj) = rev_c.upgrade() else {
                    return;
                };
                let next = !rev_obj.reveals_child();
                rev_obj.set_reveal_child(next);
                if let Some(chev_obj) = chev_c.upgrade() {
                    chev_obj.set_icon_name(Some(if next {
                        "agy-chevron-down-symbolic"
                    } else {
                        "agy-chevron-right-symbolic"
                    }));
                }
            });

            wrap.append(&btn);
            wrap.append(&rev);
            wrap.upcast()
        }
        TranscriptEntryKind::ToolCall {
            name,
            summary,
            args_preview,
        } => {
            let pill = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(0)
                .css_classes(["step-capsule", "transcript-tool-pill"])
                .build();

            let hdr = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(7)
                .valign(gtk::Align::Center)
                .margin_top(5)
                .margin_bottom(5)
                .margin_start(9)
                .margin_end(8)
                .build();

            let ic = gtk::Image::from_icon_name(tool_icon_for_name(name));
            ic.add_css_class("tool-kind-icon");
            hdr.append(&ic);

            hdr.append(
                &gtk::Label::builder()
                    .label(summary)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "capsule-title"])
                    .build(),
            );

            if let Some(args) = args_preview {
                let chev = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
                chev.add_css_class("dim-label");
                let toggle = gtk::Button::builder()
                    .child(&chev)
                    .tooltip_text(i18n::t("preview.transcript.show_tool_args_tip"))
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "capsule-mini-btn"])
                    .build();
                hdr.append(&toggle);

                let args_lbl = gtk::Label::builder()
                    .label(args)
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .width_chars(0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .margin_start(9)
                    .margin_end(9)
                    .margin_bottom(8)
                    .css_classes(["permission-preview", "caption"])
                    .build();
                let rev = gtk::Revealer::builder()
                    .transition_type(gtk::RevealerTransitionType::SlideDown)
                    .reveal_child(false)
                    .child(&args_lbl)
                    .build();
                let rev_c = rev.downgrade();
                let chev_c = chev.downgrade();
                toggle.connect_clicked(move |_| {
                    let Some(rev_obj) = rev_c.upgrade() else {
                        return;
                    };
                    let next = !rev_obj.reveals_child();
                    rev_obj.set_reveal_child(next);
                    if let Some(chev_obj) = chev_c.upgrade() {
                        chev_obj.set_icon_name(Some(if next {
                            "agy-chevron-down-symbolic"
                        } else {
                            "agy-chevron-right-symbolic"
                        }));
                    }
                });

                pill.append(&hdr);
                pill.append(&rev);
            } else {
                pill.append(&hdr);
            }

            pill.upcast()
        }
        TranscriptEntryKind::ToolResult { preview, failed } => {
            let pill = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(0)
                .css_classes(["explore-capsule", "transcript-result-pill"])
                .build();

            let first_line = preview.lines().next().unwrap_or(preview.as_str()).trim();
            let short_line = truncate_chars(first_line, 86);
            let is_expandable = preview.len() > short_line.len() || preview.contains('\n');

            let hdr = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(7)
                .valign(gtk::Align::Center)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(9)
                .margin_end(8)
                .build();

            let ic = gtk::Image::from_icon_name(if *failed {
                "agy-alert-circle-symbolic"
            } else {
                "agy-circle-check-symbolic"
            });
            ic.add_css_class(if *failed {
                "tool-status-fail"
            } else {
                "tool-status-ok"
            });
            hdr.append(&ic);

            hdr.append(
                &gtk::Label::builder()
                    .label(short_line)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "dim-label", "monospace"])
                    .build(),
            );

            if is_expandable {
                let chev = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
                chev.add_css_class("dim-label");
                let toggle = gtk::Button::builder()
                    .child(&chev)
                    .tooltip_text(i18n::t("preview.transcript.show_full_output_tip"))
                    .focus_on_click(false)
                    .css_classes(["flat", "circular", "capsule-mini-btn"])
                    .build();
                hdr.append(&toggle);

                let out_lbl = gtk::Label::builder()
                    .label(truncate_chars(preview, MAX_TOOL_RESULT_EXPANDED_CHARS))
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .width_chars(0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .margin_start(9)
                    .margin_end(9)
                    .margin_bottom(8)
                    .css_classes(["permission-preview", "caption"])
                    .build();
                let rev = gtk::Revealer::builder()
                    .transition_type(gtk::RevealerTransitionType::SlideDown)
                    .reveal_child(false)
                    .child(&out_lbl)
                    .build();
                let rev_c = rev.downgrade();
                let chev_c = chev.downgrade();
                toggle.connect_clicked(move |_| {
                    let Some(rev_obj) = rev_c.upgrade() else {
                        return;
                    };
                    let next = !rev_obj.reveals_child();
                    rev_obj.set_reveal_child(next);
                    if let Some(chev_obj) = chev_c.upgrade() {
                        chev_obj.set_icon_name(Some(if next {
                            "agy-chevron-down-symbolic"
                        } else {
                            "agy-chevron-right-symbolic"
                        }));
                    }
                });

                pill.append(&hdr);
                pill.append(&rev);
            } else {
                pill.append(&hdr);
            }

            pill.upcast()
        }
        TranscriptEntryKind::AssistantMessage(md) => {
            let pad = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .margin_top(2)
                .margin_bottom(2)
                .css_classes(["assistant-message", "transcript-assistant-msg"])
                .build();
            render_markdown_into_pad(&pad, md, workspace_cwd, code_line_numbers, event_handler);
            pad.upcast()
        }
        TranscriptEntryKind::StepsUpdate(steps) => {
            let done = steps
                .iter()
                .filter(|s| matches!(s.status, TodoStatus::Done))
                .count();
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .halign(gtk::Align::Start)
                .css_classes(["quiet-disclosure-btn"])
                .build();
            row.append(&gtk::Image::from_icon_name("agy-layout-rows-symbolic"));
            row.append(
                &gtk::Label::builder()
                    .label(i18n::tf(
                        "preview.transcript.plan_updated",
                        &[
                            ("done", &done.to_string()),
                            ("total", &steps.len().to_string()),
                        ],
                    ))
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            row.upcast()
        }
    }
}

fn render_acp_fallback_widgets(
    fallback_box: &gtk::Box,
    resolved_cid: Option<&str>,
    output_preview: Option<&str>,
    role: &str,
    event_handler: &PreviewEventHandler,
) {
    while let Some(c) = fallback_box.first_child() {
        fallback_box.remove(&c);
    }

    if let Some(out) = output_preview {
        let out_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["step-card"])
            .build();
        out_card.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.transcript.last_acp_output"))
                .halign(gtk::Align::Start)
                .css_classes(["caption", "heading", "dim-label"])
                .build(),
        );
        out_card.append(
            &gtk::Label::builder()
                .label(out)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .css_classes(["caption"])
                .build(),
        );
        fallback_box.append(&out_card);
    }

    let note_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["step-card"])
        .build();

    let hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    let ic = gtk::Image::from_icon_name("agy-subagent-symbolic");
    ic.add_css_class("dim-label");
    hdr.append(&ic);
    hdr.append(
        &gtk::Label::builder()
            .label(i18n::t("preview.transcript.missing_agy_title"))
            .halign(gtk::Align::Start)
            .css_classes(["heading", "caption"])
            .build(),
    );
    note_card.append(&hdr);

    let desc = match resolved_cid {
        Some(cid) => i18n::tf("preview.transcript.missing_agy_with_cid", &[("cid", cid)]),
        None => i18n::t("preview.transcript.missing_agy_no_cid").to_string(),
    };
    note_card.append(
        &gtk::Label::builder()
            .label(desc)
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["dim-label", "caption"])
            .build(),
    );

    if let Some(cid) = resolved_cid.map(str::to_string) {
        let btn = gtk::Button::builder()
            .label(i18n::t("preview.transcript.open_chat_acp"))
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .css_classes(["suggested-action", "caption"])
            .build();
        let eh = Rc::clone(event_handler);
        let role_owned = role.to_string();
        btn.connect_clicked(move |_| {
            emit_preview_event(
                &eh,
                PreviewEvent::OpenSubagent {
                    child_session_id: cid.clone(),
                    role: role_owned.clone(),
                },
            );
        });
        note_card.append(&btn);
    }

    fallback_box.append(&note_card);
}

fn tool_icon_for_name(name: &str) -> &'static str {
    let lower = name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" => {
            "agy-file-text-symbolic"
        }
        "edit_file"
        | "write_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "write_to_file" => "agy-edit-symbolic",
        "run_command" | "bash" | "execute" | "command" => "agy-terminal-symbolic",
        "grep_search" | "find_by_name" | "list_dir" | "search_files" => "agy-search-symbolic",
        "search_web" | "read_url_content" | "fetch" => "agy-world-symbolic",
        "swarm" | "invoke_subagent" | "spawn_agent" | "post_message" | "read_board" | "swarm_wait" => {
            "agy-subagent-symbolic"
        }
        _ => "agy-tool-symbolic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_fingerprint_matches_for_identical_steps_and_changes_on_status_change() {
        let a = vec![TodoItem {
            title: "Read code".into(),
            status: TodoStatus::InProgress,
        }];
        let b = vec![TodoItem {
            title: "Read code".into(),
            status: TodoStatus::InProgress,
        }];
        let c = vec![TodoItem {
            title: "Read code".into(),
            status: TodoStatus::Done,
        }];
        assert_eq!(compute_steps_fingerprint(&a), compute_steps_fingerprint(&b));
        assert_ne!(compute_steps_fingerprint(&a), compute_steps_fingerprint(&c));
    }

    #[test]
    fn compute_trim_excess_caps_mounted_widgets_only_when_following_bottom() {
        assert_eq!(compute_trim_excess(0, 300, 240, true), 60);
        assert_eq!(compute_trim_excess(60, 300, 240, true), 0);
        assert_eq!(compute_trim_excess(0, 300, 240, false), 0);
        assert_eq!(compute_earlier_batch_range(120, 80), Some((40, 120)));
        assert_eq!(compute_earlier_batch_range(30, 80), Some((0, 30)));
        assert_eq!(compute_earlier_batch_range(0, 80), None);
    }
}
