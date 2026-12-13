mod clarification_card;
mod media_card;
mod permission_card;
mod recap;
mod replay;
mod subagent_dock;
mod subagent_parser;
mod swarm_card;
mod task_card;
mod thought;
mod timeline_rail;
mod tool_cards;
mod updates;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use agy_acp::{SessionUpdate, StopReason, TokenUsage};
use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::{
    ComposerAttachment, PreviewItem, PreviewObjectKind, SubagentItem, TodoItem, compact_path,
    folder_display_name, truncate_chars,
};
use crate::ui::markdown::{MarkdownCallbacks, MarkdownView};

use self::replay::{
    REPLAY_INITIAL_VISIBLE_TURNS, REPLAY_LOAD_OLDER_BATCH, partition_replay_turns,
    split_replay_into_turns,
};
use self::subagent_dock::{SubagentCornerDock, WeakSubagentCornerDock};
use self::subagent_parser::SubagentToolRole;
use self::swarm_card::InlineSwarmCard;
use self::task_card::TaskActivityCard;
use self::thought::ThoughtBlockWidget;
use self::timeline_rail::{TimelineRail, WeakTimelineRail};

#[allow(unused_imports)]
pub use self::subagent_parser::{
    extract_conversation_id, extract_todos_from_plan, extract_todos_from_tool_call,
    is_subagent_tool_call,
};

const SMOOTH_STREAM_FRAME_MS: u64 = 16;
const MAX_CACHED_PREVIEW_ITEMS: usize = 160;

enum ToolHandle {
    TaskActivity {
        card: Rc<RefCell<TaskActivityCard>>,
    },
    SubagentControl(SubagentToolRole),
    TodoCheckpoint,
    Clarification,
}

struct UserReplayBlock {
    card: gtk::Box,
    text_row: Option<(gtk::Label, Rc<RefCell<String>>)>,
}

struct LoadingSkeleton {
    root: gtk::Box,
    status_label: gtk::Label,
    turns_seen: usize,
    last_label_update: Option<Instant>,
}

struct ChatState {
    active_user_replay: Option<UserReplayBlock>,
    active_thought: Option<ThoughtBlockWidget>,
    active_assistant: Option<MarkdownView>,
    active_task_card: Option<Rc<RefCell<TaskActivityCard>>>,
    turn_task_cards: Vec<Rc<RefCell<TaskActivityCard>>>,
    active_swarm_card: Option<InlineSwarmCard>,
    swarm_cards: Vec<InlineSwarmCard>,
    thought_containers: Vec<gtk::Box>,
    last_turn_markdown: String,
    tool_handles: HashMap<String, ToolHandle>,
    subagents: Vec<SubagentItem>,
    swarm_title: Option<String>,
    latest_todos: Vec<TodoItem>,
    preview_items: Vec<PreviewItem>,
    loading_skeleton: Option<LoadingSkeleton>,
    replaying: bool,
    suppress_callbacks: bool,
    loading_archived_batch: bool,
    dirty_objects: bool,
    dirty_todos: bool,
    dirty_subagents: bool,
    pending_replay: Vec<SessionUpdate>,
    archived_older_turns: Vec<Vec<SessionUpdate>>,
    pacer_running: bool,
    pending_finish: Option<(StopReason, Option<TokenUsage>)>,
}

struct ChatShared {
    sticky_to_bottom: Rc<Cell<bool>>,
    programmatic_scroll: Rc<Cell<bool>>,
    loading_older: Rc<Cell<bool>>,
    smooth_streaming: Rc<Cell<bool>>,
    show_thinking: Rc<Cell<bool>>,
    md_callbacks: MarkdownCallbacks,
    session_id: String,
    on_objects_changed: Rc<dyn Fn()>,
    on_todos_changed: Rc<dyn Fn(Vec<TodoItem>)>,
    on_subagents_changed: Rc<dyn Fn(Vec<SubagentItem>)>,
    on_open_subagent: Rc<dyn Fn(String, String)>,
    on_send_answer: Rc<dyn Fn(String)>,
}

/// Clean Antigravity App-style chat timeline:
/// - Full-width elevated user prompt cards
/// - Thinking capsules with lightbulb icon & web/code exploration capsules with smart icons
/// - Auto-collapsed 1-line Diff & Command capsules with inline expand + full Preview Pane button
/// - Corner-pinned floating Subagent & Swarm Dock (`gtk::Overlay`)
/// - Native streaming GFM Markdown + `sourceview5` code blocks
/// - Right-edge interactive Timeline Rail + smooth top/bottom fade scrims + sticky auto-scroll
#[derive(Clone)]
pub struct ChatView {
    root: gtk::Overlay,
    clamp: adw::Clamp,
    scrolled: gtk::ScrolledWindow,
    messages_box: gtk::Box,
    earlier_container: gtk::Box,
    load_older_btn: gtk::Button,
    load_older_label: gtk::Label,
    scroll_down_btn: gtk::Button,
    subagent_dock: SubagentCornerDock,
    timeline: TimelineRail,
    shared: Rc<ChatShared>,
    state: Rc<RefCell<ChatState>>,
}

#[derive(Clone)]
pub(super) struct WeakChatView {
    root: glib::WeakRef<gtk::Overlay>,
    clamp: glib::WeakRef<adw::Clamp>,
    scrolled: glib::WeakRef<gtk::ScrolledWindow>,
    messages_box: glib::WeakRef<gtk::Box>,
    earlier_container: glib::WeakRef<gtk::Box>,
    load_older_btn: glib::WeakRef<gtk::Button>,
    load_older_label: glib::WeakRef<gtk::Label>,
    scroll_down_btn: glib::WeakRef<gtk::Button>,
    subagent_dock: WeakSubagentCornerDock,
    timeline: WeakTimelineRail,
    shared: Weak<ChatShared>,
    state: Weak<RefCell<ChatState>>,
}

impl WeakChatView {
    pub(super) fn upgrade(&self) -> Option<ChatView> {
        Some(ChatView {
            root: self.root.upgrade()?,
            clamp: self.clamp.upgrade()?,
            scrolled: self.scrolled.upgrade()?,
            messages_box: self.messages_box.upgrade()?,
            earlier_container: self.earlier_container.upgrade()?,
            load_older_btn: self.load_older_btn.upgrade()?,
            load_older_label: self.load_older_label.upgrade()?,
            scroll_down_btn: self.scroll_down_btn.upgrade()?,
            subagent_dock: self.subagent_dock.upgrade()?,
            timeline: self.timeline.upgrade()?,
            shared: self.shared.upgrade()?,
            state: self.state.upgrade()?,
        })
    }
}

impl ChatView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: String,
        md_callbacks: MarkdownCallbacks,
        max_width: i32,
        smooth_streaming: bool,
        show_thinking: bool,
        on_objects_changed: Rc<dyn Fn()>,
        on_todos_changed: Rc<dyn Fn(Vec<TodoItem>)>,
        on_subagents_changed: Rc<dyn Fn(Vec<SubagentItem>)>,
        on_open_subagent: Rc<dyn Fn(String, String)>,
        on_send_answer: Rc<dyn Fn(String)>,
    ) -> Self {
        let messages_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(20)
            .margin_bottom(42)
            .margin_start(18)
            .margin_end(26)
            .build();

        let earlier_container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .visible(false)
            .build();
        let load_older_label = gtk::Label::builder()
            .label("Показать более ранние сообщения")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(44)
            .build();
        let load_older_btn = gtk::Button::builder()
            .child(&load_older_label)
            .halign(gtk::Align::Center)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["pill", "caption"])
            .build();
        earlier_container.append(&load_older_btn);
        messages_box.append(&earlier_container);

        let clamp = adw::Clamp::builder()
            .maximum_size(max_width)
            .tightening_threshold(580)
            .child(&messages_box)
            .build();

        let viewport = gtk::Viewport::builder()
            .hscroll_policy(gtk::ScrollablePolicy::Minimum)
            .vscroll_policy(gtk::ScrollablePolicy::Minimum)
            .child(&clamp)
            .build();

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_width(false)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["chat-scrolled"])
            .child(&viewport)
            .build();

        // Soft top & bottom fade scrims so scrolling messages dissolve smoothly instead of hard-clipping
        let top_fade = gtk::Box::builder()
            .height_request(22)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .can_target(false)
            .css_classes(["chat-fade-top"])
            .build();

        let bottom_fade = gtk::Box::builder()
            .height_request(44)
            .hexpand(true)
            .valign(gtk::Align::End)
            .can_target(false)
            .css_classes(["chat-fade-bottom"])
            .build();

        let scroll_down_btn = gtk::Button::builder()
            .icon_name("agy-arrow-down-symbolic")
            .tooltip_text("Прокрутить вниз")
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(10)
            .focus_on_click(false)
            .visible(false)
            .css_classes(["circular", "scroll-bottom-btn"])
            .build();

        let sticky_to_bottom = Rc::new(Cell::new(true));
        let programmatic_scroll = Rc::new(Cell::new(false));
        let timeline = TimelineRail::new(
            &scrolled,
            &messages_box,
            Rc::clone(&sticky_to_bottom),
            Rc::clone(&programmatic_scroll),
        );

        let subagent_dock = SubagentCornerDock::new(
            Rc::clone(&on_open_subagent),
            md_callbacks.on_preview.clone(),
        );

        let root = gtk::Overlay::new();
        root.set_child(Some(&scrolled));
        root.add_overlay(&top_fade);
        root.add_overlay(&bottom_fade);
        root.add_overlay(&timeline.area);
        root.add_overlay(&scroll_down_btn);
        root.add_overlay(&subagent_dock.container);

        let shared = Rc::new(ChatShared {
            sticky_to_bottom,
            programmatic_scroll,
            loading_older: Rc::new(Cell::new(false)),
            smooth_streaming: Rc::new(Cell::new(smooth_streaming)),
            show_thinking: Rc::new(Cell::new(show_thinking)),
            md_callbacks,
            session_id,
            on_objects_changed,
            on_todos_changed,
            on_subagents_changed,
            on_open_subagent,
            on_send_answer,
        });

        let view = Self {
            root,
            clamp,
            scrolled,
            messages_box,
            earlier_container,
            load_older_btn: load_older_btn.clone(),
            load_older_label,
            scroll_down_btn,
            subagent_dock,
            timeline,
            shared,
            state: Rc::new(RefCell::new(ChatState {
                active_user_replay: None,
                active_thought: None,
                active_assistant: None,
                active_task_card: None,
                turn_task_cards: Vec::new(),
                active_swarm_card: None,
                swarm_cards: Vec::new(),
                thought_containers: Vec::new(),
                last_turn_markdown: String::new(),
                tool_handles: HashMap::new(),
                subagents: Vec::new(),
                swarm_title: None,
                latest_todos: Vec::new(),
                preview_items: Vec::new(),
                loading_skeleton: None,
                replaying: false,
                suppress_callbacks: false,
                loading_archived_batch: false,
                dirty_objects: false,
                dirty_todos: false,
                dirty_subagents: false,
                pending_replay: Vec::new(),
                archived_older_turns: Vec::new(),
                pacer_running: false,
                pending_finish: None,
            })),
        };
        {
            let weak_view = view.downgrade();
            load_older_btn.connect_clicked(move |_| {
                if let Some(v) = weak_view.upgrade() {
                    v.load_next_archived_batch();
                }
            });
        }
        view.wire_scroll();
        view
    }

    pub(super) fn downgrade(&self) -> WeakChatView {
        WeakChatView {
            root: self.root.downgrade(),
            clamp: self.clamp.downgrade(),
            scrolled: self.scrolled.downgrade(),
            messages_box: self.messages_box.downgrade(),
            earlier_container: self.earlier_container.downgrade(),
            load_older_btn: self.load_older_btn.downgrade(),
            load_older_label: self.load_older_label.downgrade(),
            scroll_down_btn: self.scroll_down_btn.downgrade(),
            subagent_dock: self.subagent_dock.downgrade(),
            timeline: self.timeline.downgrade(),
            shared: Rc::downgrade(&self.shared),
            state: Rc::downgrade(&self.state),
        }
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.root
    }

    pub fn preview_items(&self) -> Vec<PreviewItem> {
        self.state.borrow().preview_items.clone()
    }

    pub fn swarm_title(&self) -> Option<String> {
        self.state.borrow().swarm_title.clone()
    }

    pub fn register_preview_item(&self, item: PreviewItem) {
        let should_emit = {
            let mut st = self.state.borrow_mut();
            let archived = st.loading_archived_batch;
            insert_preview_item(
                &mut st.preview_items,
                item,
                archived,
                MAX_CACHED_PREVIEW_ITEMS,
            );
            if st.suppress_callbacks {
                st.dirty_objects = true;
                false
            } else {
                true
            }
        };
        if should_emit {
            (self.shared.on_objects_changed)();
        }
    }

    pub fn apply_ui_prefs(&self, max_width: i32, smooth_streaming: bool, show_thinking: bool) {
        self.clamp.set_maximum_size(max_width);
        self.shared.smooth_streaming.set(smooth_streaming);
        self.shared.show_thinking.set(show_thinking);
        let st = self.state.borrow();
        for box_widget in &st.thought_containers {
            box_widget.set_visible(show_thinking);
        }
        if !smooth_streaming {
            drop(st);
            self.flush_now();
        }
    }

    /// Aborts an active history replay (e.g. on `SessionLoadError`), discarding buffered
    /// partial updates and removing the loading skeleton cleanly.
    pub fn abort_replay(&self) {
        let loading_root = {
            let mut st = self.state.borrow_mut();
            st.replaying = false;
            st.suppress_callbacks = false;
            st.pending_replay.clear();
            st.archived_older_turns.clear();
            st.loading_skeleton.take().map(|s| s.root)
        };
        if let Some(row) = loading_root {
            self.messages_box.remove(&row);
        }
    }

    /// Enables or disables non-animated history replay mode (used while `session/load` streams past messages).
    pub fn set_replaying(&self, replaying: bool) {
        if replaying {
            let mut st = self.state.borrow_mut();
            st.replaying = true;
            if st.loading_skeleton.is_none() {
                let skeleton = build_chat_loading_skeleton();
                self.messages_box.append(&skeleton.root);
                st.loading_skeleton = Some(skeleton);
            }
        } else {
            let (was_replaying, loading_root, buffered) = {
                let mut st = self.state.borrow_mut();
                let was = st.replaying;
                st.replaying = false;
                (
                    was,
                    st.loading_skeleton.take().map(|s| s.root),
                    std::mem::take(&mut st.pending_replay),
                )
            };
            if let Some(row) = loading_root {
                self.messages_box.remove(&row);
            }

            if was_replaying && !buffered.is_empty() {
                let turns = split_replay_into_turns(buffered);
                let (archived, visible) =
                    partition_replay_turns(turns, REPLAY_INITIAL_VISIBLE_TURNS);
                {
                    let mut st = self.state.borrow_mut();
                    st.archived_older_turns = archived;
                    st.suppress_callbacks = true;
                }
                self.refresh_load_older_banner();

                for turn in visible {
                    for upd in turn {
                        self.apply_session_update_into(&self.messages_box, upd, true, None);
                    }
                }
            }

            self.finalize_active_turn_blocks();

            let (tail_md, dirty_objects, dirty_todos, dirty_subagents, todos, subagents, swarm_title, swarm_card) = {
                let mut st = self.state.borrow_mut();
                st.suppress_callbacks = false;
                st.active_user_replay = None;
                if was_replaying {
                    for sa in &mut st.subagents {
                        if sa.status.is_active() {
                            sa.status = crate::state::SubagentStatus::Completed;
                        }
                    }
                }
                (
                    std::mem::take(&mut st.last_turn_markdown),
                    std::mem::take(&mut st.dirty_objects),
                    std::mem::take(&mut st.dirty_todos),
                    std::mem::take(&mut st.dirty_subagents),
                    st.latest_todos.clone(),
                    st.subagents.clone(),
                    st.swarm_title.clone(),
                    st.active_swarm_card.clone(),
                )
            };

            if was_replaying {
                self.append_turn_recap_if_applicable(&self.messages_box);
                if !tail_md.is_empty() {
                    self.append_turn_meta_row(&self.messages_box, tail_md, None);
                }
            }

            if dirty_subagents {
                if let Some(sc) = swarm_card {
                    sc.render(&subagents, swarm_title.as_deref(), true);
                }
                self.subagent_dock
                    .render(&subagents, swarm_title.as_deref(), true);
                (self.shared.on_subagents_changed)(subagents);
            }
            if dirty_todos {
                (self.shared.on_todos_changed)(todos);
            }
            if dirty_objects {
                (self.shared.on_objects_changed)();
            }

            self.shared.sticky_to_bottom.set(true);
            self.scroll_to_bottom();
        }
    }

    fn refresh_load_older_banner(&self) {
        let remaining = self.state.borrow().archived_older_turns.len();
        if remaining > 0 {
            let next_batch = remaining.min(REPLAY_LOAD_OLDER_BATCH);
            self.load_older_label.set_label(&format!(
                "Показать более ранние (+{next_batch} из {remaining})"
            ));
            self.load_older_btn.set_visible(true);
            self.earlier_container.set_visible(true);
        } else {
            self.load_older_btn.set_visible(false);
        }
    }

    fn load_next_archived_batch(&self) {
        if self.shared.loading_older.replace(true) {
            return;
        }
        let batch: Vec<Vec<SessionUpdate>> = {
            let mut st = self.state.borrow_mut();
            let len = st.archived_older_turns.len();
            if len == 0 {
                self.shared.loading_older.set(false);
                return;
            }
            let start = len.saturating_sub(REPLAY_LOAD_OLDER_BATCH);
            st.archived_older_turns.split_off(start)
        };

        // Disengage sticky bottom before prepending so `connect_upper_notify` never yanks to bottom.
        self.shared.sticky_to_bottom.set(false);

        let vadj = self.scrolled.vadjustment();
        let old_upper = vadj.upper();
        let old_val = vadj.value();

        // Save any active live-turn state (including `tool_handles` and dirty flags)
        // so prepending historical turns cannot disturb or collide with live state.
        let saved = {
            let mut st = self.state.borrow_mut();
            st.suppress_callbacks = true;
            st.loading_archived_batch = true;
            (
                st.active_user_replay.take(),
                st.active_thought.take(),
                st.active_assistant.take(),
                st.active_task_card.take(),
                std::mem::take(&mut st.turn_task_cards),
                st.active_swarm_card.take(),
                std::mem::take(&mut st.last_turn_markdown),
                std::mem::take(&mut st.latest_todos),
                std::mem::take(&mut st.subagents),
                st.swarm_title.take(),
                std::mem::take(&mut st.tool_handles),
                std::mem::take(&mut st.dirty_todos),
                std::mem::take(&mut st.dirty_subagents),
            )
        };

        let batch_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        let mut batch_anchors: Vec<(gtk::Widget, String)> = Vec::new();

        for turn in batch {
            for upd in turn {
                self.apply_session_update_into(&batch_box, upd, true, Some(&mut batch_anchors));
            }
        }
        self.finalize_active_turn_blocks();
        self.append_turn_recap_if_applicable(&batch_box);
        let (batch_tail_md, batch_swarm) = {
            let mut st = self.state.borrow_mut();
            let swarm_flush = st.active_swarm_card.take().map(|sc| {
                (
                    sc,
                    std::mem::take(&mut st.subagents),
                    st.swarm_title.take(),
                )
            });
            (std::mem::take(&mut st.last_turn_markdown), swarm_flush)
        };
        if let Some((sc, mut subs, title)) = batch_swarm {
            for sa in &mut subs {
                if sa.status.is_active() {
                    sa.status = crate::state::SubagentStatus::Completed;
                }
            }
            if !subs.is_empty() {
                sc.render(&subs, title.as_deref(), true);
            }
        }
        if !batch_tail_md.is_empty() {
            self.append_turn_meta_row(&batch_box, batch_tail_md, None);
        }

        // Restore live-turn state and check if any preview objects were added.
        let dirty_objects = {
            let mut st = self.state.borrow_mut();
            st.active_user_replay = saved.0;
            st.active_thought = saved.1;
            st.active_assistant = saved.2;
            st.active_task_card = saved.3;
            st.turn_task_cards = saved.4;
            st.active_swarm_card = saved.5;
            st.last_turn_markdown = saved.6;
            st.latest_todos = saved.7;
            st.subagents = saved.8;
            st.swarm_title = saved.9;
            st.tool_handles = saved.10;
            st.dirty_todos = saved.11;
            st.dirty_subagents = saved.12;
            st.loading_archived_batch = false;
            st.suppress_callbacks = false;
            std::mem::take(&mut st.dirty_objects)
        };

        // Keep viewport anchored to the message the user was viewing once GTK4's frame clock
        // measures the newly prepended widgets (`vadj.upper()` grows).
        let handler_slot: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
        let done_flag = Rc::new(Cell::new(false));
        {
            let prog = Rc::clone(&self.shared.programmatic_scroll);
            let loading_flag = Rc::clone(&self.shared.loading_older);
            let slot_ref = Rc::clone(&handler_slot);
            let done_ref = Rc::clone(&done_flag);
            let hid = vadj.connect_upper_notify(move |adj| {
                if done_ref.get() {
                    return;
                }
                let new_upper = adj.upper();
                if new_upper > old_upper + 0.5 {
                    done_ref.set(true);
                    let delta = new_upper - old_upper;
                    let max_val = (new_upper - adj.page_size()).max(0.0);
                    prog.set(true);
                    adj.set_value((old_val + delta).min(max_val));
                    prog.set(false);
                    loading_flag.set(false);
                    let id_opt = slot_ref.borrow_mut().take();
                    if let Some(id) = id_opt {
                        adj.disconnect(id);
                    }
                }
            });
            if done_flag.get() {
                vadj.disconnect(hid);
            } else {
                *handler_slot.borrow_mut() = Some(hid);
            }
        }
        {
            let vadj_weak = vadj.downgrade();
            let prog = Rc::clone(&self.shared.programmatic_scroll);
            let loading_flag = Rc::clone(&self.shared.loading_older);
            let slot_ref = Rc::clone(&handler_slot);
            let done_ref = Rc::clone(&done_flag);
            glib::timeout_add_local_once(Duration::from_millis(250), move || {
                if !done_ref.replace(true) {
                    if let Some(adj) = vadj_weak.upgrade() {
                        let new_upper = adj.upper();
                        if new_upper > old_upper + 0.5 {
                            let delta = new_upper - old_upper;
                            let max_val = (new_upper - adj.page_size()).max(0.0);
                            prog.set(true);
                            adj.set_value((old_val + delta).min(max_val));
                            prog.set(false);
                        }
                        let id_opt = slot_ref.borrow_mut().take();
                        if let Some(id) = id_opt {
                            adj.disconnect(id);
                        }
                    }
                    loading_flag.set(false);
                }
            });
        }

        self.earlier_container
            .insert_child_after(&batch_box, Some(&self.load_older_btn));
        self.earlier_container.set_visible(true);
        self.timeline.prepend_turns(batch_anchors);
        self.refresh_load_older_banner();

        if dirty_objects {
            (self.shared.on_objects_changed)();
        }
    }

    pub fn append_user_message_with_attachments(
        &self,
        text: &str,
        attachments: &[ComposerAttachment],
    ) {
        self.complete_pending_finish_immediately();
        self.finalize_active_turn_blocks();
        {
            let mut st = self.state.borrow_mut();
            st.last_turn_markdown.clear();
            st.turn_task_cards.clear();
            st.active_swarm_card = None;
        }

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .halign(gtk::Align::Fill)
            .css_classes(["user-prompt-card"])
            .build();

        if !attachments.is_empty() {
            let strip = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .build();
            for att in attachments {
                let chip = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk::Align::Center)
                    .css_classes(["composer-attach-chip"])
                    .build();

                if let ComposerAttachment::Image {
                    bytes,
                    name,
                    source_path,
                    ..
                } = att
                {
                    let gbytes = glib::Bytes::from(bytes);
                    if let Ok(tex) = gdk::Texture::from_bytes(&gbytes) {
                        let pic = gtk::Picture::for_paintable(&tex);
                        pic.set_size_request(44, 44);
                        pic.set_can_shrink(true);
                        pic.set_content_fit(gtk::ContentFit::Cover);
                        pic.add_css_class("composer-thumb");
                        chip.append(&pic);
                    }
                    chip.append(
                        &gtk::Label::builder()
                            .label(truncate_chars(name, 26))
                            .css_classes(["caption"])
                            .build(),
                    );
                    if let Some(p) = source_path {
                        let p_item = PreviewItem {
                            id: format!("img:{}", p.display()),
                            title: name.clone(),
                            subtitle: Some(compact_path(p)),
                            icon_name: "agy-photo-plus-symbolic",
                            badge: Some("img".into()),
                            kind: PreviewObjectKind::Image { path: p.clone() },
                        };
                        self.register_preview_item(p_item);
                    }
                } else {
                    chip.append(&gtk::Image::from_icon_name(att.icon_name()));
                    chip.append(
                        &gtk::Label::builder()
                            .label(truncate_chars(&att.chip_label(), 32))
                            .css_classes(["caption"])
                            .build(),
                    );
                    if let ComposerAttachment::File { path, .. }
                    | ComposerAttachment::Skill { path, .. } = att
                        && let Some(open_cb) = self.shared.md_callbacks.on_preview.clone()
                    {
                        let item = PreviewItem {
                            id: format!("file:{}", path.display()),
                            title: folder_display_name(path),
                            subtitle: Some(compact_path(path)),
                            icon_name: "agy-file-text-symbolic",
                            badge: path
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(|s| s.to_ascii_lowercase()),
                            kind: PreviewObjectKind::File { path: path.clone() },
                        };
                        let btn = gtk::Button::builder()
                            .child(&chip)
                            .focus_on_click(false)
                            .css_classes(["flat"])
                            .build();
                        btn.connect_clicked(move |_| open_cb(item.clone()));
                        strip.append(&btn);
                        continue;
                    }
                }
                strip.append(&chip);
            }
            let sc = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .child(&strip)
                .build();
            card.append(&sc);
        }

        if !text.trim().is_empty() {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Start)
                .build();
            let label = gtk::Label::builder()
                .label(text)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .hexpand(true)
                .width_chars(0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .build();
            let copy_btn = gtk::Button::builder()
                .icon_name("agy-copy-symbolic")
                .tooltip_text("Скопировать сообщение")
                .valign(gtk::Align::Start)
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let txt_owned = text.to_string();
            let toast_cb = Rc::clone(&self.shared.md_callbacks.on_toast);
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&txt_owned);
                }
                toast_cb("Сообщение скопировано");
            });
            row.append(&label);
            row.append(&copy_btn);
            card.append(&row);
        }

        let turn_snippet = if text.trim().is_empty() {
            attachments
                .first()
                .map(ComposerAttachment::chip_label)
                .unwrap_or_else(|| "Вложение".to_string())
        } else {
            text.to_string()
        };

        self.messages_box.append(&card);
        self.timeline.push_turn(card.upcast(), &turn_snippet);
        self.shared.sticky_to_bottom.set(true);
        self.scroll_to_bottom();
    }

    /// Appends the result of a local `!cmd` shell execution directly into the chat stream,
    /// with an «Добавить в контекст» button and full Preview Pane registration.
    pub fn append_local_shell_output<F>(&self, command: &str, output: &str, failed: bool, on_attach: F)
    where
        F: Fn(ComposerAttachment) + 'static,
    {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["step-capsule"])
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(10)
            .margin_end(8)
            .build();

        let ic = gtk::Image::from_icon_name(if failed {
            "agy-alert-circle-symbolic"
        } else {
            "agy-terminal-symbolic"
        });
        ic.add_css_class(if failed {
            "tool-status-fail"
        } else {
            "tool-status-ok"
        });

        let one_line_cmd = tool_cards::collapse_single_line(command, 96);
        let title = gtk::Label::builder()
            .label(format!("$ {one_line_cmd}"))
            .halign(gtk::Align::Start)
            .hexpand(true)
            .width_chars(0)
            .single_line_mode(true)
            .lines(1)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["capsule-title", "monospace"])
            .build();

        let attach_btn = gtk::Button::builder()
            .label("В контекст")
            .tooltip_text("Прикрепить вывод команды к следующему сообщению агенту")
            .focus_on_click(false)
            .css_classes(["flat", "caption"])
            .build();
        let cmd_owned = command.to_string();
        let out_owned = output.to_string();
        attach_btn.connect_clicked(move |_| {
            on_attach(ComposerAttachment::ShellOutput {
                command: cmd_owned.clone(),
                output: out_owned.clone(),
            });
        });

        let lines = output.lines().count();
        let preview_item = PreviewItem {
            id: format!("shell:{}:{}", command, output.len()),
            title: format!("$ {}", truncate_chars(command, 42)),
            subtitle: Some(format!("{lines} строк вывода")),
            icon_name: "agy-terminal-symbolic",
            badge: Some(format!("{lines}L")),
            kind: PreviewObjectKind::CommandOutput {
                command: command.to_string(),
                output: output.to_string(),
                failed,
            },
        };
        self.register_preview_item(preview_item.clone());

        header.append(&ic);
        header.append(&title);
        header.append(&attach_btn);

        if let Some(open_cb) = self.shared.md_callbacks.on_preview.clone() {
            let eye = gtk::Button::builder()
                .icon_name("agy-eye-symbolic")
                .tooltip_text("Открыть полный вывод в панели предпросмотра")
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            eye.connect_clicked(move |_| open_cb(preview_item.clone()));
            header.append(&eye);
        }

        let body = gtk::Label::builder()
            .label(truncate_chars(output, 1200))
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .hexpand(true)
            .width_chars(0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .margin_start(10)
            .margin_end(10)
            .margin_bottom(10)
            .css_classes(["permission-preview"])
            .build();

        card.append(&header);
        card.append(&body);
        self.messages_box.append(&card);
        self.shared.sticky_to_bottom.set(true);
        self.scroll_to_bottom();
    }

    fn ensure_pacer_running(&self) {
        {
            let mut st = self.state.borrow_mut();
            if st.pacer_running {
                return;
            }
            st.pacer_running = true;
        }

        let weak_view = self.downgrade();
        glib::timeout_add_local(Duration::from_millis(SMOOTH_STREAM_FRAME_MS), move || {
            let Some(this) = weak_view.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let (more_work, pending_finish, thought_status_update) = {
                let mut st_guard = this.state.borrow_mut();
                let st = &mut *st_guard;
                let mut more = false;
                let mut thought_update = None;
                if let Some(thought) = st.active_thought.as_mut() {
                    more |= thought.step_smooth();
                    if let Some(card) = st.active_task_card.clone() {
                        thought_update = Some((card, thought.latest_summary_line()));
                    }
                }
                if let Some(assistant) = st.active_assistant.as_mut() {
                    more |= assistant.step_smooth();
                }
                if !more {
                    st.pacer_running = false;
                    (false, st.pending_finish.take(), thought_update)
                } else {
                    (true, None, thought_update)
                }
            };

            if let Some((card, summary)) = thought_status_update {
                card.borrow_mut()
                    .set_thinking_status(true, summary.as_deref());
            }

            if let Some((reason, usage)) = pending_finish {
                this.render_turn_finished(&reason, usage.as_ref());
            }

            if more_work {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    fn flush_now(&self) {
        let mut st = self.state.borrow_mut();
        if let Some(thought) = st.active_thought.as_mut() {
            thought.flush();
        }
        if let Some(assistant) = st.active_assistant.as_mut() {
            assistant.flush();
        }
    }

    fn wire_scroll(&self) {
        let vadj = self.scrolled.vadjustment();
        let last_value = Rc::new(Cell::new(0.0f64));
        let last_upper = Rc::new(Cell::new(0.0f64));
        let last_page = Rc::new(Cell::new(0.0f64));
        let scroll_pending = Rc::new(Cell::new(false));
        let scroll_batch_queued = Rc::new(Cell::new(false));

        let weak_view = self.downgrade();
        let lv = Rc::clone(&last_value);
        let lu = Rc::clone(&last_upper);
        let lp = Rc::clone(&last_page);
        let batch_queued = Rc::clone(&scroll_batch_queued);
        vadj.connect_value_changed(move |adj| {
            let Some(view) = weak_view.upgrade() else {
                return;
            };
            let val = adj.value();
            let prev_val = lv.replace(val);
            let upper = adj.upper();
            let page = adj.page_size();
            let layout_changed =
                (upper - lu.get()).abs() > 0.5 || (page - lp.get()).abs() > 0.5;
            lu.set(upper);
            lp.set(page);

            view.timeline.sync_active_from_scroll(adj, &view.messages_box);
            if view.shared.programmatic_scroll.get() {
                return;
            }
            let overflow = upper - page;
            if overflow <= 48.0 {
                view.shared.sticky_to_bottom.set(true);
                view.scroll_down_btn.set_visible(false);
                return;
            }
            // Seamless scroll-to-top auto-pagination for archived earlier turns.
            if val <= 120.0
                && val < prev_val - 1.0
                && !view.shared.loading_older.get()
                && !view.state.borrow().archived_older_turns.is_empty()
                && !batch_queued.replace(true)
            {
                let view_weak_idle = view.downgrade();
                let queued_flag = Rc::clone(&batch_queued);
                glib::idle_add_local_once(move || {
                    queued_flag.set(false);
                    if let Some(v) = view_weak_idle.upgrade() {
                        v.load_next_archived_batch();
                    }
                });
            }
            let dist = (overflow - val).max(0.0);
            // Ignore transient gap caused by layout/revealer growth while pinned to bottom:
            // only disengage sticky auto-scroll when the user genuinely scrolled upward.
            if view.shared.sticky_to_bottom.get() && layout_changed && val >= prev_val - 2.0 {
                return;
            }
            if dist > 48.0 && val < prev_val - 1.0 {
                view.shared.sticky_to_bottom.set(false);
                view.scroll_down_btn.set_visible(true);
            } else if dist <= 20.0 {
                view.shared.sticky_to_bottom.set(true);
                view.scroll_down_btn.set_visible(false);
            }
        });

        let sticky = Rc::clone(&self.shared.sticky_to_bottom);
        let prog = Rc::clone(&self.shared.programmatic_scroll);
        let btn_weak = self.scroll_down_btn.downgrade();
        let pend = Rc::clone(&scroll_pending);
        let lv_u = Rc::clone(&last_value);
        vadj.connect_upper_notify(move |adj| {
            let overflow = adj.upper() - adj.page_size();
            if overflow <= 48.0
                && let Some(btn) = btn_weak.upgrade()
            {
                btn.set_visible(false);
            }
            if sticky.get() && !pend.replace(true) {
                let adj_weak = adj.downgrade();
                let prog_clone = Rc::clone(&prog);
                let sticky_clone = Rc::clone(&sticky);
                let pend_clone = Rc::clone(&pend);
                let lv_clone = Rc::clone(&lv_u);
                glib::idle_add_local_once(move || {
                    pend_clone.set(false);
                    if !sticky_clone.get() {
                        return;
                    }
                    let Some(adj_u) = adj_weak.upgrade() else {
                        return;
                    };
                    let target = (adj_u.upper() - adj_u.page_size()).max(0.0);
                    prog_clone.set(true);
                    adj_u.set_value(target);
                    lv_clone.set(target);
                    prog_clone.set(false);
                });
            }
        });

        let weak_down = self.downgrade();
        self.scroll_down_btn.connect_clicked(move |_| {
            if let Some(view) = weak_down.upgrade() {
                view.shared.sticky_to_bottom.set(true);
                view.scroll_down_btn.set_visible(false);
                view.scroll_to_bottom();
            }
        });
    }

    fn scroll_to_bottom(&self) {
        let vadj = self.scrolled.vadjustment().downgrade();
        let prog = Rc::clone(&self.shared.programmatic_scroll);
        glib::idle_add_local_once(move || {
            let Some(adj) = vadj.upgrade() else {
                return;
            };
            let target = (adj.upper() - adj.page_size()).max(0.0);
            prog.set(true);
            adj.set_value(target);
            prog.set(false);
        });
    }
}

fn insert_preview_item(
    items: &mut Vec<PreviewItem>,
    item: PreviewItem,
    archived: bool,
    max_items: usize,
) {
    if archived {
        if items.iter().any(|it| it.id == item.id) {
            return;
        }
        if items.len() < max_items {
            items.push(item);
        }
        return;
    }

    if let Some(existing) = items.iter_mut().find(|it| it.id == item.id) {
        *existing = item;
    } else {
        items.insert(0, item);
        if items.len() > max_items {
            items.truncate(max_items);
        }
    }
}

fn build_skeleton_bar(extra_classes: &[&str], margin_end: i32) -> gtk::Box {
    let mut classes = vec!["chat-skeleton-bar"];
    classes.extend_from_slice(extra_classes);
    gtk::Box::builder()
        .hexpand(true)
        .margin_end(margin_end)
        .css_classes(classes)
        .build()
}

fn build_chat_loading_skeleton() -> LoadingSkeleton {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .hexpand(true)
        .css_classes(["chat-skeleton-root"])
        .build();

    // Compact centered status pill with live replay counter
    let status_pill = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .margin_bottom(4)
        .css_classes(["chat-skeleton-status-pill"])
        .build();
    let spinner = adw::Spinner::new();
    let status_label = gtk::Label::builder()
        .label("Загрузка истории…")
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();
    status_pill.append(&spinner);
    status_pill.append(&status_label);
    root.append(&status_pill);

    // Skeleton Turn 1: user bubble + activity capsule + assistant response + code card
    let user_card_1 = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["chat-skeleton-card"])
        .build();
    user_card_1.append(&build_skeleton_bar(&["chat-skeleton-bar-lg"], 28));
    user_card_1.append(&build_skeleton_bar(&["chat-skeleton-delay-1"], 96));
    root.append(&user_card_1);

    let capsule = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .valign(gtk::Align::Center)
        .css_classes(["chat-skeleton-capsule"])
        .build();
    capsule.append(&gtk::Box::builder().css_classes(["chat-skeleton-dot"]).build());
    capsule.append(&build_skeleton_bar(&["chat-skeleton-delay-1"], 96));
    root.append(&capsule);

    let reply_1 = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(9)
        .margin_start(4)
        .margin_end(4)
        .build();
    reply_1.append(&build_skeleton_bar(&[], 0));
    reply_1.append(&build_skeleton_bar(&["chat-skeleton-delay-1"], 24));
    reply_1.append(&build_skeleton_bar(&["chat-skeleton-delay-2"], 58));
    root.append(&reply_1);

    let code_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["chat-skeleton-code"])
        .build();
    code_card.append(&build_skeleton_bar(&["chat-skeleton-bar-sm"], 110));
    code_card.append(&build_skeleton_bar(&["chat-skeleton-delay-1"], 34));
    code_card.append(&build_skeleton_bar(&["chat-skeleton-delay-2"], 72));
    root.append(&code_card);

    // Skeleton Turn 2 (subtly faded for visual rhythm)
    let turn_2 = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(6)
        .css_classes(["chat-skeleton-faded"])
        .build();
    let user_card_2 = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(7)
        .css_classes(["chat-skeleton-card"])
        .build();
    user_card_2.append(&build_skeleton_bar(&["chat-skeleton-bar-lg", "chat-skeleton-delay-1"], 64));
    turn_2.append(&user_card_2);

    let reply_2 = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(9)
        .margin_start(4)
        .margin_end(4)
        .build();
    reply_2.append(&build_skeleton_bar(&["chat-skeleton-delay-1"], 14));
    reply_2.append(&build_skeleton_bar(&["chat-skeleton-delay-2"], 88));
    turn_2.append(&reply_2);
    root.append(&turn_2);

    LoadingSkeleton {
        root,
        status_label,
        turns_seen: 0,
        last_label_update: None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::state::{PreviewItem, PreviewObjectKind};

    use super::insert_preview_item;

    fn dummy_item(id: &str) -> PreviewItem {
        PreviewItem {
            id: id.to_string(),
            title: id.to_string(),
            subtitle: None,
            icon_name: "agy-file-text-symbolic",
            badge: None,
            kind: PreviewObjectKind::File {
                path: PathBuf::from(format!("/tmp/{id}")),
            },
        }
    }

    #[test]
    fn archived_preview_items_append_to_back_without_evicting_live_items() {
        let mut items = Vec::new();
        insert_preview_item(&mut items, dummy_item("live-1"), false, 3);
        insert_preview_item(&mut items, dummy_item("live-2"), false, 3);
        assert_eq!(
            items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["live-2", "live-1"]
        );

        // Archived items append to the tail and stop at max_items without displacing live items
        insert_preview_item(&mut items, dummy_item("arch-1"), true, 3);
        insert_preview_item(&mut items, dummy_item("arch-2"), true, 3);
        assert_eq!(
            items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["live-2", "live-1", "arch-1"]
        );

        // Existing live item is not overwritten by archived item with the same id
        let mut updated_arch = dummy_item("live-2");
        updated_arch.title = "stale".to_string();
        insert_preview_item(&mut items, updated_arch, true, 3);
        assert_eq!(items[0].title, "live-2");
    }
}
