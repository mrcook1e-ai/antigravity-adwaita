//! Live auto-refreshing read-only Subagent & Swarm Transcript viewer for `Просмотр`.
//! Implemented by the `swarm-transcripts` track.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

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
const IDLE_SPINNER_POLLS: u32 = 20;
const COMPLETION_SPINNER_POLLS: u32 = 2;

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
        .label(if is_active { "● Работает" } else { "✓ Лог" })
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
        .label("Авто")
        .active(is_active)
        .tooltip_text("Автоматически обновлять локальный транскрипт каждые 1.5с")
        .focus_on_click(false)
        .css_classes(["flat", "caption", "web-console-toggle"])
        .build();
    controls_row.append(&auto_toggle);

    let refresh_btn = gtk::Button::builder()
        .icon_name("agy-refresh-symbolic")
        .tooltip_text("Обновить транскрипт")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    controls_row.append(&refresh_btn);

    let copy_md_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text("Копировать полный транскрипт как Markdown")
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    controls_row.append(&copy_md_btn);

    let open_acp_btn = gtk::Button::builder()
        .label("Чат →")
        .tooltip_text("Открыть дочернюю сессию субагента в чате")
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
            format!("Задание · {role}")
        } else {
            "Задание субагента".to_string()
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
        .label("Показать ранние записи")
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
    {
        let mut st = state.borrow_mut();
        update_ui_from_state(&mut st, false, false);
    }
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
                    PreviewEvent::Toast("Транскрипт скопирован (Markdown)".to_string()),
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
            return;
        };
        let Some(st_ref) = weak_st.upgrade() else {
            return;
        };
        let followup = {
            let mut st = st_ref.borrow_mut();
            if st.disposed || st.fetch_gen != my_gen {
                return;
            }
            st.in_flight = false;
            let followup = st.pending_refresh;
            st.pending_refresh = false;
            apply_fetch_outcome(&mut st, outcome);
            followup
        };
        if followup {
            refresh_transcript(&st_ref, false);
        }
    });
}

fn apply_fetch_outcome(st: &mut TranscriptViewerState, outcome: TranscriptFetchOutcome) {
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

    update_ui_from_state(st, changed, reset_feed);
}

fn update_ui_from_state(st: &mut TranscriptViewerState, changed: bool, reset_feed: bool) {
    let cid_opt = st.resolved_cid.clone();
    if let Some(open_acp_btn) = st.open_acp_btn.upgrade() {
        open_acp_btn.set_visible(cid_opt.is_some());
        if let Some(cid) = &cid_opt {
            open_acp_btn.set_tooltip_text(Some(&format!("Открыть дочернюю сессию ACP ({cid})")));
        }
    }

    let has_local = st.parsed.is_some();
    if let Some(copy_md_btn) = st.copy_md_btn.upgrade() {
        copy_md_btn.set_visible(has_local);
    }
    if let Some(fallback_box) = st.fallback_box.upgrade() {
        fallback_box.set_visible(!has_local);
        if has_local && st.last_fallback_key.is_some() {
            while let Some(c) = fallback_box.first_child() {
                fallback_box.remove(&c);
            }
            st.last_fallback_key = None;
        }
    }
    if let Some(feed_box) = st.feed_box.upgrade() {
        feed_box.set_visible(has_local);
    }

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

    if let Some(spinner) = st.status_spinner.upgrade() {
        spinner.set_visible(effective_active);
    }

    if st.parsed.is_some() {
        let model_txt = st
            .initial_model
            .clone()
            .or_else(|| st.parsed.as_ref().and_then(|p| p.model.clone()));
        if let Some(m) = model_txt
            && let Some(model_badge) = st.model_badge.upgrade()
        {
            model_badge.set_label(&m);
            model_badge.set_tooltip_text(Some(&m));
            model_badge.set_visible(true);
        }

        if let Some(status_pill) = st.status_pill.upgrade() {
            status_pill.remove_css_class("tool-status-ok");
            status_pill.remove_css_class("todo-status-active");
            if effective_active {
                status_pill.set_label("● Работает");
                status_pill.add_css_class("todo-status-active");
            } else {
                status_pill.set_label("✓ Лог");
                status_pill.add_css_class("tool-status-ok");
            }
        }

        let summary = st
            .parsed
            .as_ref()
            .and_then(|p| {
                p.live_activity_summary(effective_active)
                    .or_else(|| Some(format!("Записей: {}", p.entries.len())))
            })
            .unwrap_or_default();
        if let Some(activity_lbl) = st.activity_lbl.upgrade() {
            activity_lbl.set_label(&summary);
            activity_lbl.set_tooltip_text((!summary.is_empty()).then_some(summary.as_str()));
            activity_lbl.set_visible(true);
        }

        if changed || st.rendered_entries == 0 {
            let was_at_bottom = st
                .scroller
                .upgrade()
                .is_some_and(|s| is_scrolled_near_bottom(&s));
            let total_entries = st.parsed.as_ref().map_or(0, |p| p.entries.len());
            let new_byte_offset = st.parsed.as_ref().map_or(0, |p| p.byte_offset);
            if let Some(parsed) = st.parsed.as_ref()
                && let Some(steps_box) = st.steps_box.upgrade()
            {
                render_steps_checklist(&steps_box, &parsed.latest_steps);
            }

            if let Some(feed_box) = st.feed_box.upgrade() {
                if reset_feed {
                    while let Some(c) = feed_box.first_child() {
                        feed_box.remove(&c);
                    }
                    let start = total_entries.saturating_sub(MAX_INITIAL_TRANSCRIPT_ENTRIES);
                    st.visible_start_idx = start;
                    st.rendered_entries = start;
                }

                if total_entries > st.rendered_entries {
                    let start = st.rendered_entries;
                    let cwd = st.workspace_cwd.clone();
                    let line_nums = Rc::clone(&st.code_line_numbers);
                    let eh = Rc::clone(&st.event_handler);
                    if let Some(parsed) = st.parsed.as_ref() {
                        for entry in &parsed.entries[start..] {
                            let row = build_entry_widget(entry, cwd.clone(), &line_nums, &eh);
                            feed_box.append(&row);
                        }
                    }
                    st.rendered_entries = total_entries;
                }
            }
            st.last_byte_offset = new_byte_offset;
            update_earlier_button(st);

            if was_at_bottom
                && let Some(scroller) = st.scroller.upgrade()
            {
                let adj_weak = scroller.vadjustment().downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(adj) = adj_weak.upgrade() {
                        let target = (adj.upper() - adj.page_size()).max(0.0);
                        adj.set_value(target);
                    }
                });
            }
        }
    } else {
        if let Some(status_pill) = st.status_pill.upgrade() {
            status_pill.remove_css_class("tool-status-ok");
            status_pill.remove_css_class("todo-status-active");
            status_pill.set_label("Сводка ACP");
        }
        if let Some(activity_lbl) = st.activity_lbl.upgrade() {
            activity_lbl.set_label(if effective_active {
                "Ожидание локального лога…"
            } else {
                "Локальный транскрипт не найден"
            });
            activity_lbl.set_visible(true);
        }
        if let Some(steps_box) = st.steps_box.upgrade() {
            steps_box.set_visible(false);
        }
        if let Some(load_earlier_btn) = st.load_earlier_btn.upgrade() {
            load_earlier_btn.set_visible(false);
        }
        render_acp_fallback(st);
    }
}

fn update_earlier_button(st: &TranscriptViewerState) {
    let Some(load_earlier_btn) = st.load_earlier_btn.upgrade() else {
        return;
    };
    if st.visible_start_idx > 0 {
        let batch = st.visible_start_idx.min(MAX_INITIAL_TRANSCRIPT_ENTRIES);
        load_earlier_btn.set_label(&format!(
            "Показать ранние записи (+{batch}, скрыто: {})",
            st.visible_start_idx
        ));
        load_earlier_btn.set_visible(true);
    } else {
        load_earlier_btn.set_visible(false);
    }
}

fn load_earlier_entries(state: &Rc<RefCell<TranscriptViewerState>>) {
    let mut st = state.borrow_mut();
    if st.disposed || st.visible_start_idx == 0 {
        return;
    }
    let Some(feed_box) = st.feed_box.upgrade() else {
        return;
    };
    let end = st.visible_start_idx;
    let start = end.saturating_sub(MAX_INITIAL_TRANSCRIPT_ENTRIES);
    let cwd = st.workspace_cwd.clone();
    let line_nums = Rc::clone(&st.code_line_numbers);
    let eh = Rc::clone(&st.event_handler);

    let mut rows = Vec::with_capacity(end - start);
    if let Some(parsed) = st.parsed.as_ref() {
        for entry in &parsed.entries[start..end] {
            rows.push(build_entry_widget(entry, cwd.clone(), &line_nums, &eh));
        }
    }
    for row in rows.into_iter().rev() {
        feed_box.prepend(&row);
    }
    st.visible_start_idx = start;
    update_earlier_button(&st);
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
            .label(format!("План шагов ({done}/{})", steps.len()))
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
                    .label("Запрос")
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
                    .label(format!("Размышления · шаг {}", entry.step_index))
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
                    .tooltip_text("Показать параметры вызова")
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
                    .tooltip_text("Показать полный вывод шага")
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
                    .label(format!("Обновлён план: {done}/{} выполнено", steps.len()))
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            row.upcast()
        }
    }
}

fn render_acp_fallback(st: &mut TranscriptViewerState) {
    let key = (st.resolved_cid.clone(), st.output_preview.clone());
    if st.last_fallback_key.as_ref() == Some(&key) {
        return;
    }
    let Some(fallback_box) = st.fallback_box.upgrade() else {
        return;
    };
    st.last_fallback_key = Some(key);

    while let Some(c) = fallback_box.first_child() {
        fallback_box.remove(&c);
    }

    if let Some(out) = &st.output_preview {
        let out_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["step-card"])
            .build();
        out_card.append(
            &gtk::Label::builder()
                .label("Последний вывод ACP")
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
            .label("Локальный транскрипт Agy не найден")
            .halign(gtk::Align::Start)
            .css_classes(["heading", "caption"])
            .build(),
    );
    note_card.append(&hdr);

    let desc = match &st.resolved_cid {
        Some(cid) => format!(
            "Файл ~/.gemini/antigravity-cli/brain/{cid}/.system_generated/logs/transcript.jsonl ещё не создан или используется другой ACP-бэкенд / mock-режим."
        ),
        None => "ID дочерней сессии ещё не передан ACP-сервером, либо используется mock-режим / сторонний ACP-бэкенд без локального журнала brain.".to_string(),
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

    if let Some(cid) = st.resolved_cid.clone() {
        let btn = gtk::Button::builder()
            .label("Открыть чат (ACP)")
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .css_classes(["suggested-action", "caption"])
            .build();
        let eh = Rc::clone(&st.event_handler);
        let role_owned = st.role.clone();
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
