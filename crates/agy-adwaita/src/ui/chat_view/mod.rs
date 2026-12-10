mod clarification_card;
mod media_card;
mod permission_card;
mod recap;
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
use std::time::Duration;

use agy_acp::{StopReason, TokenUsage};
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
    preview_items: Vec<PreviewItem>,
    loading_row: Option<gtk::Box>,
    replaying: bool,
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
    scroll_down_btn: gtk::Button,
    subagent_dock: SubagentCornerDock,
    timeline: TimelineRail,
    sticky_to_bottom: Rc<Cell<bool>>,
    programmatic_scroll: Rc<Cell<bool>>,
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

        let clamp = adw::Clamp::builder()
            .maximum_size(max_width)
            .tightening_threshold(580)
            .child(&messages_box)
            .build();

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&clamp)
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
            .icon_name("go-down-symbolic")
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
            scroll_down_btn,
            subagent_dock,
            timeline,
            sticky_to_bottom,
            programmatic_scroll,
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
                preview_items: Vec::new(),
                loading_row: None,
                replaying: false,
                pacer_running: false,
                pending_finish: None,
            })),
        };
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
        {
            let mut st = self.state.borrow_mut();
            if let Some(existing) = st.preview_items.iter_mut().find(|it| it.id == item.id) {
                *existing = item;
            } else {
                st.preview_items.insert(0, item);
            }
        }
        (self.on_objects_changed)();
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

    /// Enables or disables non-animated history replay mode (used while `session/load` streams past messages).
    pub fn set_replaying(&self, replaying: bool) {
        if replaying {
            let mut st = self.state.borrow_mut();
            st.replaying = true;
            if st.loading_row.is_none() {
                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .halign(gtk::Align::Center)
                    .margin_top(16)
                    .build();
                row.append(&adw::Spinner::new());
                row.append(
                    &gtk::Label::builder()
                        .label("Загрузка истории чата…")
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
                self.messages_box.append(&row);
                st.loading_row = Some(row);
            }
        } else {
            let was_replaying = self.state.borrow().replaying;
            self.finalize_active_turn_blocks();
            let (loading_row, tail_md) = {
                let mut st = self.state.borrow_mut();
                st.replaying = false;
                st.active_user_replay = None;
                (
                    st.loading_row.take(),
                    std::mem::take(&mut st.last_turn_markdown),
                )
            };
            if let Some(row) = loading_row {
                self.messages_box.remove(&row);
            }
            if was_replaying {
                self.append_turn_recap_if_applicable();
                if !tail_md.is_empty() {
                    self.append_turn_meta_row(tail_md, None);
                }
            }
            self.sticky_to_bottom.set(true);
            self.scroll_to_bottom();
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
                            icon_name: "insert-image-symbolic",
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
                            icon_name: "text-x-generic-symbolic",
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
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .build();
            let copy_btn = gtk::Button::builder()
                .icon_name("edit-copy-symbolic")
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
            "dialog-error-symbolic"
        } else {
            "utilities-terminal-symbolic"
        });
        ic.add_css_class(if failed {
            "tool-status-fail"
        } else {
            "tool-status-ok"
        });

        let title = gtk::Label::builder()
            .label(format!("$ {command}"))
            .halign(gtk::Align::Start)
            .hexpand(true)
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
            icon_name: "utilities-terminal-symbolic",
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
                .icon_name("view-reveal-symbolic")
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

        let sticky = Rc::clone(&self.sticky_to_bottom);
        let prog = Rc::clone(&self.programmatic_scroll);
        let btn = self.scroll_down_btn.clone();
        let timeline = self.timeline.clone();
        let msg_box = self.messages_box.clone();
        vadj.connect_value_changed(move |adj| {
            timeline.sync_active_from_scroll(adj, &msg_box);
            if prog.get() {
                return;
            }
            let overflow = adj.upper() - adj.page_size();
            if overflow <= 48.0 {
                sticky.set(true);
                btn.set_visible(false);
                return;
            }
            let dist = (overflow - adj.value()).max(0.0);
            if dist > 36.0 {
                sticky.set(false);
                btn.set_visible(true);
            } else if dist <= 16.0 {
                sticky.set(true);
                btn.set_visible(false);
            }
        });

        let sticky = Rc::clone(&self.sticky_to_bottom);
        let prog = Rc::clone(&self.programmatic_scroll);
        let btn = self.scroll_down_btn.clone();
        vadj.connect_upper_notify(move |adj| {
            let overflow = adj.upper() - adj.page_size();
            if overflow <= 48.0 {
                btn.set_visible(false);
            }
            if sticky.get() {
                let adj_clone = adj.clone();
                let prog_clone = Rc::clone(&prog);
                let sticky_clone = Rc::clone(&sticky);
                glib::idle_add_local_once(move || {
                    if !sticky_clone.get() {
                        return;
                    }
                    let target = (adj_clone.upper() - adj_clone.page_size()).max(0.0);
                    prog_clone.set(true);
                    adj_clone.set_value(target);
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
