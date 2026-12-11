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
use std::rc::Rc;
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
use self::subagent_dock::SubagentCornerDock;
use self::subagent_parser::SubagentToolRole;
use self::swarm_card::InlineSwarmCard;
use self::task_card::TaskActivityCard;
use self::thought::ThoughtBlockWidget;
use self::timeline_rail::TimelineRail;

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
    label: gtk::Label,
    text: Rc<RefCell<String>>,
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
    dirty_objects: bool,
    dirty_todos: bool,
    dirty_subagents: bool,
    pending_replay: Vec<SessionUpdate>,
    archived_older_turns: Vec<Vec<SessionUpdate>>,
    pacer_running: bool,
    pending_finish: Option<(StopReason, Option<TokenUsage>)>,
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
    state: Rc<RefCell<ChatState>>,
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
            state: Rc::new(RefCell::new(ChatState {
                active_user_replay: None,
                active_thought: None,
                active_assistant: None,
                active_task_card: None,
                turn_task_cards: Vec::new(),
                active_swarm_card: None,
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
            let this = view.clone();
            load_older_btn.connect_clicked(move |_| {
                this.load_next_archived_batch();
            });
        }
        view.wire_scroll();
        view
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
            if let Some(existing) = st.preview_items.iter_mut().find(|it| it.id == item.id) {
                *existing = item;
            } else {
                st.preview_items.insert(0, item);
                if st.preview_items.len() > MAX_CACHED_PREVIEW_ITEMS {
                    st.preview_items.truncate(MAX_CACHED_PREVIEW_ITEMS);
                }
            }
            if st.suppress_callbacks {
                st.dirty_objects = true;
                false
            } else {
                true
            }
        };
        if should_emit {
            (self.on_objects_changed)();
        }
    }

    pub fn apply_ui_prefs(&self, max_width: i32, smooth_streaming: bool, show_thinking: bool) {
        self.clamp.set_maximum_size(max_width);
        self.smooth_streaming.set(smooth_streaming);
        self.show_thinking.set(show_thinking);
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
                (self.on_subagents_changed)(subagents);
            }
            if dirty_todos {
                (self.on_todos_changed)(todos);
            }
            if dirty_objects {
                (self.on_objects_changed)();
            }

            self.sticky_to_bottom.set(true);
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
        let batch: Vec<Vec<SessionUpdate>> = {
            let mut st = self.state.borrow_mut();
            let len = st.archived_older_turns.len();
            if len == 0 {
                self.loading_older.set(false);
                return;
            }
            let start = len.saturating_sub(REPLAY_LOAD_OLDER_BATCH);
            st.archived_older_turns.split_off(start)
        };
        self.loading_older.set(true);

        let vadj = self.scrolled.vadjustment();
        let old_upper = vadj.upper();
        let old_val = vadj.value();

        // Save any active live-turn state so prepending historical turns cannot disturb it.
        let saved = {
            let mut st = self.state.borrow_mut();
            st.suppress_callbacks = true;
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
            st.suppress_callbacks = false;
            std::mem::take(&mut st.dirty_objects)
        };

        self.earlier_container
            .insert_child_after(&batch_box, Some(&self.load_older_btn));
        self.earlier_container.set_visible(true);
        self.timeline.prepend_turns(batch_anchors);
        self.refresh_load_older_banner();

        if dirty_objects {
            (self.on_objects_changed)();
        }

        // Keep viewport anchored to the message the user was viewing before prepending.
        let prog = Rc::clone(&self.programmatic_scroll);
        let loading_flag = Rc::clone(&self.loading_older);
        let vadj_restore = vadj.clone();
        glib::idle_add_local_once(move || {
            let delta = (vadj_restore.upper() - old_upper).max(0.0);
            if delta > 0.0 {
                let max_val = (vadj_restore.upper() - vadj_restore.page_size()).max(0.0);
                prog.set(true);
                vadj_restore.set_value((old_val + delta).min(max_val));
                prog.set(false);
            }
            loading_flag.set(false);
        });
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
                        && let Some(open_cb) = self.md_callbacks.on_preview.clone()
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
            let toast_cb = Rc::clone(&self.md_callbacks.on_toast);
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
        self.sticky_to_bottom.set(true);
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

        if let Some(open_cb) = self.md_callbacks.on_preview.clone() {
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
        self.sticky_to_bottom.set(true);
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

        let this = self.clone();
        glib::timeout_add_local(Duration::from_millis(SMOOTH_STREAM_FRAME_MS), move || {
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

        let sticky = Rc::clone(&self.sticky_to_bottom);
        let prog = Rc::clone(&self.programmatic_scroll);
        let loading_older = Rc::clone(&self.loading_older);
        let btn = self.scroll_down_btn.clone();
        let timeline = self.timeline.clone();
        let msg_box = self.messages_box.clone();
        let this_scroll = self.clone();
        let lv = Rc::clone(&last_value);
        let lu = Rc::clone(&last_upper);
        let lp = Rc::clone(&last_page);
        vadj.connect_value_changed(move |adj| {
            let val = adj.value();
            let prev_val = lv.replace(val);
            let upper = adj.upper();
            let page = adj.page_size();
            let layout_changed =
                (upper - lu.get()).abs() > 0.5 || (page - lp.get()).abs() > 0.5;
            lu.set(upper);
            lp.set(page);

            timeline.sync_active_from_scroll(adj, &msg_box);
            if prog.get() {
                return;
            }
            let overflow = upper - page;
            if overflow <= 48.0 {
                sticky.set(true);
                btn.set_visible(false);
                return;
            }
            // Seamless scroll-to-top auto-pagination for archived earlier turns.
            if val <= 120.0
                && val < prev_val - 1.0
                && !loading_older.get()
                && !this_scroll.state.borrow().archived_older_turns.is_empty()
            {
                loading_older.set(true);
                let view_for_batch = this_scroll.clone();
                glib::idle_add_local_once(move || {
                    view_for_batch.load_next_archived_batch();
                });
            }
            let dist = (overflow - val).max(0.0);
            // Ignore transient gap caused by layout/revealer growth while pinned to bottom:
            // only disengage sticky auto-scroll when the user genuinely scrolled upward.
            if sticky.get() && layout_changed && val >= prev_val - 2.0 {
                return;
            }
            if dist > 48.0 && val < prev_val - 1.0 {
                sticky.set(false);
                btn.set_visible(true);
            } else if dist <= 20.0 {
                sticky.set(true);
                btn.set_visible(false);
            }
        });

        let sticky = Rc::clone(&self.sticky_to_bottom);
        let prog = Rc::clone(&self.programmatic_scroll);
        let btn = self.scroll_down_btn.clone();
        let pend = Rc::clone(&scroll_pending);
        let lv_u = Rc::clone(&last_value);
        vadj.connect_upper_notify(move |adj| {
            let overflow = adj.upper() - adj.page_size();
            if overflow <= 48.0 {
                btn.set_visible(false);
            }
            if sticky.get() && !pend.replace(true) {
                let adj_clone = adj.clone();
                let prog_clone = Rc::clone(&prog);
                let sticky_clone = Rc::clone(&sticky);
                let pend_clone = Rc::clone(&pend);
                let lv_clone = Rc::clone(&lv_u);
                glib::idle_add_local_once(move || {
                    pend_clone.set(false);
                    if !sticky_clone.get() {
                        return;
                    }
                    let target = (adj_clone.upper() - adj_clone.page_size()).max(0.0);
                    prog_clone.set(true);
                    adj_clone.set_value(target);
                    lv_clone.set(target);
                    prog_clone.set(false);
                });
            }
        });

        let this = self.clone();
        self.scroll_down_btn.connect_clicked(move |_| {
            this.sticky_to_bottom.set(true);
            this.scroll_down_btn.set_visible(false);
            this.scroll_to_bottom();
        });
    }

    fn scroll_to_bottom(&self) {
        let vadj = self.scrolled.vadjustment();
        let prog = Rc::clone(&self.programmatic_scroll);
        glib::idle_add_local_once(move || {
            let target = (vadj.upper() - vadj.page_size()).max(0.0);
            prog.set(true);
            vadj.set_value(target);
            prog.set(false);
        });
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
