use std::cell::RefCell;
use std::rc::Rc;

use agy_acp::{
    AuthMethod, PermissionOptionKind, PermissionRequest, SessionUpdate, StopReason, TokenUsage,
    ToolCallUpdateInfo,
};
use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;

use crate::state::{PreviewItem, SubagentStatus, TodoItem, TodoStatus, format_tokens};
use crate::ui::markdown::MarkdownView;

use super::subagent_parser::{
    SubagentToolRole, apply_subagent_action, apply_subagent_update, extract_subagent_message,
    extract_todos_from_plan, extract_todos_from_tool_call, parse_subagent_tool_call,
};
use super::thought::ThoughtBlockWidget;
use super::tool_cards::{
    ExploreGroupWidget, StandaloneToolCard, content_to_display_text, is_groupable_explore_tool,
    permission_preview_text,
};
use super::{ChatView, ToolHandle, UserReplayBlock};

impl ChatView {
    pub fn handle_session_update(&self, update: SessionUpdate) {
        let replaying = self.state.borrow().replaying;
        match update {
            SessionUpdate::AgentThoughtChunk { content } => {
                if let Some(chunk) = content_to_display_text(&content) {
                    let mut st = self.state.borrow_mut();
                    st.active_user_replay = None;
                    st.active_explore_group = None;
                    if let Some(mut assistant) = st.active_assistant.take() {
                        assistant.finish();
                        append_md(&mut st.last_turn_markdown, assistant.raw_markdown());
                    }
                    if st.active_thought.is_none() {
                        let thought = if replaying {
                            ThoughtBlockWidget::new_replayed()
                        } else {
                            ThoughtBlockWidget::new()
                        };
                        thought.container.set_visible(self.show_thinking.get());
                        self.messages_box.append(&thought.container);
                        st.thought_containers.push(thought.container.clone());
                        st.active_thought = Some(thought);
                    }
                    let instant = replaying || !self.smooth_streaming.get();
                    if let Some(thought) = st.active_thought.as_mut() {
                        thought.push_chunk(&chunk);
                        if instant {
                            thought.flush();
                        }
                    }
                    drop(st);
                    if !instant {
                        self.ensure_pacer_running();
                    }
                }
            }
            SessionUpdate::AgentMessageChunk { content } => {
                if let Some(chunk) = content_to_display_text(&content) {
                    let mut st = self.state.borrow_mut();
                    st.active_user_replay = None;
                    st.active_explore_group = None;
                    if let Some(thought) = st.active_thought.as_mut() {
                        thought.finish();
                    }
                    if st.active_assistant.is_none() {
                        let assistant = MarkdownView::new(self.md_callbacks.clone());
                        self.messages_box.append(assistant.widget());
                        st.active_assistant = Some(assistant);
                    }
                    let instant = replaying || !self.smooth_streaming.get();
                    if let Some(assistant) = st.active_assistant.as_mut() {
                        assistant.push_chunk(&chunk);
                        if instant {
                            assistant.flush();
                        }
                    }
                    drop(st);
                    if !instant {
                        self.ensure_pacer_running();
                    }
                }
            }
            SessionUpdate::ToolCall(info) => {
                // 1. Intercept agent Todo / `update_steps` / `TodoWrite` tool calls into live Todo state
                if let Some(todos) =
                    extract_todos_from_tool_call(&info.title, info.raw_input.as_ref())
                {
                    {
                        let mut st = self.state.borrow_mut();
                        st.active_user_replay = None;
                        st.active_explore_group = None;
                        st.tool_handles
                            .insert(info.tool_call_id, ToolHandle::TodoCheckpoint);
                    }
                    self.render_todos(&todos);
                    (self.on_todos_changed)(todos);
                    return;
                }

                // 2. Intercept spawned subagents & swarm control calls (`invoke_subagent`, `swarm`, `Agent`, `Task`)
                // Instead of dropping large cards into the chat stream, pin them to `SubagentCornerDock`!
                if let Some(sub_action) =
                    parse_subagent_tool_call(&info, &self.session_id, replaying)
                {
                    let (updated_list, swarm_title, tool_role) = {
                        let mut st_guard = self.state.borrow_mut();
                        let st = &mut *st_guard;
                        st.active_user_replay = None;
                        st.active_explore_group = None;
                        let role = apply_subagent_action(
                            &mut st.subagents,
                            &mut st.swarm_title,
                            sub_action,
                            &info,
                            replaying,
                        );
                        st.tool_handles.insert(
                            info.tool_call_id.clone(),
                            ToolHandle::SubagentControl(role.clone()),
                        );
                        (st.subagents.clone(), st.swarm_title.clone(), role)
                    };
                    let _ = tool_role;
                    self.subagent_dock
                        .render(&updated_list, swarm_title.as_deref(), replaying);
                    (self.on_subagents_changed)(updated_list);
                    return;
                }

                // 2b. Also correlate `send_message` calls to known subagents/workers
                if let Some((recipient, msg_preview)) =
                    extract_subagent_message(&info.title, info.raw_input.as_ref())
                {
                    let updated = {
                        let mut st = self.state.borrow_mut();
                        let mut changed = false;
                        for sa in &mut st.subagents {
                            if sa.child_session_id.as_deref() == Some(recipient.as_str())
                                || sa.roster_name.as_deref() == Some(recipient.as_str())
                            {
                                sa.output_preview = Some(format!("→ {msg_preview}"));
                                if !matches!(sa.status, SubagentStatus::Killed) && !replaying {
                                    sa.status = SubagentStatus::Running;
                                }
                                changed = true;
                            }
                        }
                        if changed {
                            Some((st.subagents.clone(), st.swarm_title.clone()))
                        } else {
                            None
                        }
                    };
                    if let Some((list, title)) = updated {
                        self.subagent_dock
                            .render(&list, title.as_deref(), replaying);
                        (self.on_subagents_changed)(list);
                    }
                }

                let is_explore = is_groupable_explore_tool(&info);
                let mut st = self.state.borrow_mut();
                st.active_user_replay = None;
                if let Some(thought) = st.active_thought.as_mut() {
                    thought.finish();
                }
                if let Some(mut assistant) = st.active_assistant.take() {
                    assistant.finish();
                    append_md(&mut st.last_turn_markdown, assistant.raw_markdown());
                }

                if is_explore {
                    if let Some(existing_group) = st.active_explore_group.clone() {
                        let index = existing_group.borrow_mut().push_item(&info, replaying);
                        st.tool_handles.insert(
                            info.tool_call_id,
                            ToolHandle::Grouped {
                                group: existing_group,
                                index,
                            },
                        );
                    } else {
                        let (container, group) = ExploreGroupWidget::new(
                            &info,
                            replaying,
                            self.md_callbacks.on_preview.clone(),
                            self.md_callbacks.session_cwd.clone(),
                        );
                        self.messages_box.append(&container);
                        st.active_explore_group = Some(Rc::clone(&group));
                        st.tool_handles.insert(
                            info.tool_call_id,
                            ToolHandle::Grouped { group, index: 0 },
                        );
                    }
                } else {
                    st.active_explore_group = None;
                    let view_for_reg = self.clone();
                    let on_register: Rc<dyn Fn(PreviewItem)> =
                        Rc::new(move |item| view_for_reg.register_preview_item(item));
                    let on_open_preview = self.md_callbacks.on_preview.clone();
                    let session_cwd = self.md_callbacks.session_cwd.clone();
                    drop(st);

                    let (card_box, card_widget) = StandaloneToolCard::new(
                        &info,
                        replaying,
                        session_cwd.as_deref(),
                        on_register,
                        on_open_preview,
                    );
                    self.messages_box.append(&card_box);
                    self.state
                        .borrow_mut()
                        .tool_handles
                        .insert(info.tool_call_id, ToolHandle::Standalone(card_widget));
                }
            }
            SessionUpdate::ToolCallUpdate(update_info) => {
                enum Dispatch {
                    Grouped(Rc<RefCell<ExploreGroupWidget>>, usize),
                    Standalone,
                    Subagent(SubagentToolRole),
                    Todo,
                }
                let action = {
                    let st = self.state.borrow();
                    st.tool_handles
                        .get(&update_info.tool_call_id)
                        .map(|h| match h {
                            ToolHandle::Grouped { group, index } => {
                                Dispatch::Grouped(Rc::clone(group), *index)
                            }
                            ToolHandle::Standalone(_) => Dispatch::Standalone,
                            ToolHandle::SubagentControl(role) => Dispatch::Subagent(role.clone()),
                            ToolHandle::TodoCheckpoint => Dispatch::Todo,
                        })
                };
                match action {
                    Some(Dispatch::Grouped(group, index)) => {
                        group
                            .borrow_mut()
                            .update_item(index, &update_info, replaying);
                    }
                    Some(Dispatch::Standalone) => {
                        self.update_standalone_tool(&update_info, replaying);
                    }
                    Some(Dispatch::Subagent(role)) => {
                        let (updated_list, swarm_title) = {
                            let mut st_guard = self.state.borrow_mut();
                            let st = &mut *st_guard;
                            apply_subagent_update(
                                &mut st.subagents,
                                &mut st.swarm_title,
                                &role,
                                &update_info,
                                replaying,
                            );
                            (st.subagents.clone(), st.swarm_title.clone())
                        };
                        self.subagent_dock
                            .render(&updated_list, swarm_title.as_deref(), replaying);
                        (self.on_subagents_changed)(updated_list);
                    }
                    Some(Dispatch::Todo) => {
                        if let Some(todos) = extract_todos_from_tool_call(
                            update_info.title.as_deref().unwrap_or("update_steps"),
                            update_info.raw_input.as_ref(),
                        ) {
                            self.render_todos(&todos);
                            (self.on_todos_changed)(todos);
                        }
                    }
                    None => {}
                }
            }
            SessionUpdate::Plan { entries } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.active_user_replay = None;
                    st.active_explore_group = None;
                }
                let todos = extract_todos_from_plan(&entries);
                self.render_todos(&todos);
                (self.on_todos_changed)(todos);
            }
            SessionUpdate::UserMessageChunk { content } => {
                if let Some(text) = content_to_display_text(&content) {
                    let mut new_turn_widget: Option<(gtk::Widget, String)> = None;
                    let mut updated_turn_text: Option<String> = None;
                    let mut finalized_prev_md: Option<String> = None;
                    {
                        let mut st = self.state.borrow_mut();
                        st.active_explore_group = None;
                        if let Some(mut thought) = st.active_thought.take() {
                            thought.finish();
                        }
                        if let Some(mut assistant) = st.active_assistant.take() {
                            assistant.finish();
                            append_md(&mut st.last_turn_markdown, assistant.raw_markdown());
                        }
                        if let Some(user_blk) = st.active_user_replay.as_mut() {
                            let mut buf = user_blk.text.borrow_mut();
                            buf.push_str(&text);
                            user_blk.label.set_text(&buf);
                            updated_turn_text = Some(buf.clone());
                        } else {
                            if replaying {
                                let prev = std::mem::take(&mut st.last_turn_markdown);
                                if !prev.is_empty() {
                                    finalized_prev_md = Some(prev);
                                }
                            } else {
                                st.last_turn_markdown.clear();
                            }
                        }
                    }

                    if let Some(prev_md) = finalized_prev_md {
                        self.append_turn_meta_row(prev_md, None);
                    }

                    if updated_turn_text.is_none() {
                        let card = gtk::Box::builder()
                            .orientation(gtk::Orientation::Vertical)
                            .halign(gtk::Align::Fill)
                            .css_classes(["user-prompt-card"])
                            .build();
                        let row = gtk::Box::builder()
                            .orientation(gtk::Orientation::Horizontal)
                            .spacing(8)
                            .valign(gtk::Align::Start)
                            .build();
                        let label = gtk::Label::builder()
                            .label(&text)
                            .halign(gtk::Align::Fill)
                            .xalign(0.0)
                            .hexpand(true)
                            .wrap(true)
                            .wrap_mode(gtk::pango::WrapMode::WordChar)
                            .selectable(true)
                            .build();
                        let shared_text = Rc::new(RefCell::new(text.clone()));
                        let copy_btn = gtk::Button::builder()
                            .icon_name("edit-copy-symbolic")
                            .tooltip_text("Скопировать сообщение")
                            .valign(gtk::Align::Start)
                            .focus_on_click(false)
                            .css_classes(["flat", "circular", "capsule-mini-btn"])
                            .build();
                        let txt_ref = Rc::clone(&shared_text);
                        let toast_cb = Rc::clone(&self.md_callbacks.on_toast);
                        copy_btn.connect_clicked(move |_| {
                            if let Some(display) = gdk::Display::default() {
                                display.clipboard().set_text(&txt_ref.borrow());
                            }
                            toast_cb("Сообщение скопировано");
                        });
                        row.append(&label);
                        row.append(&copy_btn);
                        card.append(&row);
                        self.messages_box.append(&card);
                        new_turn_widget = Some((card.upcast(), text));
                        self.state.borrow_mut().active_user_replay = Some(UserReplayBlock {
                            label,
                            text: shared_text,
                        });
                    }

                    if let Some((w, txt)) = new_turn_widget {
                        self.timeline.push_turn(w, &txt);
                    } else if let Some(txt) = updated_turn_text {
                        self.timeline.update_last_turn_label(&txt);
                    }
                }
            }
            SessionUpdate::AvailableCommandsUpdate { .. }
            | SessionUpdate::CurrentModeUpdate { .. }
            | SessionUpdate::ConfigOptionUpdate { .. }
            | SessionUpdate::SessionInfoUpdate { .. }
            | SessionUpdate::UsageUpdate { .. }
            | SessionUpdate::Unknown { .. } => {}
        }
    }

    fn update_standalone_tool(&self, update_info: &ToolCallUpdateInfo, replaying: bool) {
        // Temporarily take the handle out so `apply_content` can safely call `register_preview_item`
        // without causing a re-entrant `RefCell` borrow on `self.state`.
        let handle = self
            .state
            .borrow_mut()
            .tool_handles
            .remove(&update_info.tool_call_id);
        if let Some(ToolHandle::Standalone(card)) = handle {
            card.update(update_info, replaying);
            self.state
                .borrow_mut()
                .tool_handles
                .insert(update_info.tool_call_id.clone(), ToolHandle::Standalone(card));
        }
    }

    pub fn append_permission_request<F>(&self, req: PermissionRequest, on_resolved: F)
    where
        F: Fn() + 'static,
    {
        self.flush_now();

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["permission-card"])
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();

        let warn_icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
        warn_icon.add_css_class("warning");

        let title_text = req
            .params
            .tool_call
            .title
            .clone()
            .unwrap_or_else(|| "Требуется подтверждение действия".to_string());
        let title_lbl = gtk::Label::builder()
            .label(&title_text)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .wrap(true)
            .css_classes(["heading"])
            .build();

        header.append(&warn_icon);
        header.append(&title_lbl);
        card.append(&header);

        if let Some(preview) = permission_preview_text(&req) {
            let preview_lbl = gtk::Label::builder()
                .label(&preview)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .css_classes(["permission-preview"])
                .build();
            card.append(&preview_lbl);
        }

        let btn_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk::Align::End)
            .build();

        let status_lbl = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .css_classes(["dim-label", "caption"])
            .visible(false)
            .build();

        let req_slot = Rc::new(RefCell::new(Some(req)));
        let on_resolved = Rc::new(on_resolved);

        let options = req_slot
            .borrow()
            .as_ref()
            .map(|r| r.params.options.clone())
            .unwrap_or_default();

        for opt in options {
            let btn = gtk::Button::builder()
                .label(&opt.name)
                .focus_on_click(false)
                .build();
            match opt.kind {
                PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways => {
                    btn.add_css_class("suggested-action");
                }
                PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways => {
                    btn.add_css_class("destructive-action");
                }
                PermissionOptionKind::Other(_) => {}
            }

            let req_ref = Rc::clone(&req_slot);
            let on_res_ref = Rc::clone(&on_resolved);
            let btn_box_clone = btn_box.clone();
            let status_clone = status_lbl.clone();
            let opt_id = opt.option_id.clone();
            let opt_name = opt.name.clone();

            btn.connect_clicked(move |_| {
                if let Some(pending) = req_ref.borrow_mut().take() {
                    let _ = pending.select_option(opt_id.clone());
                    btn_box_clone.set_visible(false);
                    status_clone.set_label(&format!("Выбрано: {opt_name}"));
                    status_clone.set_visible(true);
                    on_res_ref();
                }
            });

            btn_box.append(&btn);
        }

        card.append(&btn_box);
        card.append(&status_lbl);
        self.messages_box.append(&card);
        self.scroll_to_bottom();
    }

    pub fn finish_turn(&self, stop_reason: &StopReason, usage: Option<&TokenUsage>) {
        let has_buffered = {
            let st = self.state.borrow();
            st.active_assistant
                .as_ref()
                .is_some_and(MarkdownView::has_pending)
        };

        if has_buffered && !matches!(stop_reason, StopReason::Cancelled) {
            self.state.borrow_mut().pending_finish = Some((stop_reason.clone(), usage.cloned()));
            self.ensure_pacer_running();
            return;
        }

        self.render_turn_finished(stop_reason, usage);
    }

    pub(super) fn complete_pending_finish_immediately(&self) {
        let pending = self.state.borrow_mut().pending_finish.take();
        if let Some((reason, usage)) = pending {
            self.render_turn_finished(&reason, usage.as_ref());
        }
    }

    pub(super) fn render_turn_finished(
        &self,
        stop_reason: &StopReason,
        usage: Option<&TokenUsage>,
    ) {
        self.finalize_active_turn_blocks();
        if matches!(stop_reason, StopReason::Cancelled) {
            let lbl = gtk::Label::builder()
                .label("Генерация остановлена")
                .halign(gtk::Align::Start)
                .css_classes(["dim-label", "caption"])
                .build();
            self.messages_box.append(&lbl);
        }

        let turn_md = std::mem::take(&mut self.state.borrow_mut().last_turn_markdown);
        self.append_turn_meta_row(turn_md, usage);
    }

    pub(super) fn append_turn_meta_row(&self, turn_md: String, usage: Option<&TokenUsage>) {
        let usage_text = usage.and_then(format_turn_usage_line);

        if !turn_md.is_empty() || usage_text.is_some() {
            let meta_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .css_classes(["turn-meta-row"])
                .build();

            if !turn_md.is_empty() {
                let copy_btn = gtk::Button::builder()
                    .icon_name("edit-copy-symbolic")
                    .tooltip_text("Скопировать ответ (Markdown)")
                    .focus_on_click(false)
                    .css_classes(["flat", "turn-copy-btn"])
                    .build();
                let toast_cb = Rc::clone(&self.md_callbacks.on_toast);
                copy_btn.connect_clicked(move |_| {
                    if let Some(display) = gdk::Display::default() {
                        display.clipboard().set_text(&turn_md);
                    }
                    toast_cb("Ответ скопирован (Markdown)");
                });
                meta_row.append(&copy_btn);
            }

            if let Some((summary, tooltip)) = usage_text {
                let lbl = gtk::Label::builder()
                    .label(&summary)
                    .tooltip_text(&tooltip)
                    .halign(gtk::Align::Start)
                    .css_classes(["dim-label", "caption"])
                    .build();
                meta_row.append(&lbl);
            }

            self.messages_box.append(&meta_row);
        }
    }

    pub fn append_error(&self, message: &str) {
        self.append_auth_error(message, &[], |_| {});
    }

    pub fn append_auth_error<F>(&self, message: &str, auth_methods: &[AuthMethod], on_auth: F)
    where
        F: Fn(String) + 'static,
    {
        self.complete_pending_finish_immediately();
        self.finalize_active_turn_blocks();
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["error-card"])
            .build();
        let top = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();
        let ic = gtk::Image::from_icon_name("dialog-error-symbolic");
        ic.add_css_class("error");
        let lbl = gtk::Label::builder()
            .label(message)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .selectable(true)
            .build();
        top.append(&ic);
        top.append(&lbl);
        card.append(&top);

        if !auth_methods.is_empty() {
            let btn_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .halign(gtk::Align::End)
                .build();
            let cb = Rc::new(on_auth);
            for m in auth_methods {
                let btn = gtk::Button::builder()
                    .label(&m.name)
                    .focus_on_click(false)
                    .css_classes(["suggested-action"])
                    .build();
                let cb_ref = Rc::clone(&cb);
                let mid = m.id.clone();
                btn.connect_clicked(move |_| cb_ref(mid.clone()));
                btn_row.append(&btn);
            }
            card.append(&btn_row);
        }

        self.messages_box.append(&card);
        self.scroll_to_bottom();
    }

    pub fn mark_disconnected(&self) {
        self.complete_pending_finish_immediately();
        self.finalize_active_turn_blocks();
        self.mark_active_subagents_stopped();
    }

    fn render_todos(&self, items: &[TodoItem]) {
        if items.is_empty() {
            return;
        }
        let mut st = self.state.borrow_mut();
        let plan_box = match &st.plan_box {
            Some(existing) => existing.clone(),
            None => {
                let b = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(4)
                    .css_classes(["step-card"])
                    .build();
                self.messages_box.append(&b);
                st.plan_box = Some(b.clone());
                b
            }
        };
        drop(st);

        while let Some(c) = plan_box.first_child() {
            plan_box.remove(&c);
        }

        let done = items.iter().filter(|i| i.status == TodoStatus::Done).count();
        let heading = gtk::Label::builder()
            .label(format!("План и задачи ({done}/{})", items.len()))
            .halign(gtk::Align::Start)
            .css_classes(["heading", "caption"])
            .build();
        plan_box.append(&heading);

        for entry in items {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .build();
            let marker = match entry.status {
                TodoStatus::Done => "✓",
                TodoStatus::InProgress => "▸",
                TodoStatus::Failed => "✕",
                TodoStatus::Skipped => "–",
                TodoStatus::Pending => "○",
            };
            let m_lbl = gtk::Label::new(Some(marker));
            let c_lbl = gtk::Label::builder()
                .label(&entry.title)
                .halign(gtk::Align::Start)
                .wrap(true)
                .css_classes(["caption"])
                .build();
            match entry.status {
                TodoStatus::Done => {
                    m_lbl.add_css_class("tool-status-ok");
                    c_lbl.add_css_class("dim-label");
                }
                TodoStatus::Failed => {
                    m_lbl.add_css_class("tool-status-fail");
                }
                TodoStatus::InProgress => {
                    m_lbl.add_css_class("todo-status-active");
                }
                TodoStatus::Skipped | TodoStatus::Pending => {
                    m_lbl.add_css_class("dim-label");
                }
            }
            row.append(&m_lbl);
            row.append(&c_lbl);
            plan_box.append(&row);
        }
    }

    pub(super) fn finalize_active_turn_blocks(&self) {
        self.flush_now();
        let mut st = self.state.borrow_mut();
        st.active_user_replay = None;
        st.active_explore_group = None;
        if let Some(mut thought) = st.active_thought.take() {
            thought.finish();
        }
        if let Some(mut assistant) = st.active_assistant.take() {
            assistant.finish();
            append_md(&mut st.last_turn_markdown, assistant.raw_markdown());
        }
        let replaying = st.replaying;
        for handle in st.tool_handles.values() {
            match handle {
                ToolHandle::Standalone(card) => card.finalize_spinner(),
                ToolHandle::Grouped { group, .. } => group.borrow_mut().finalize_spinners(),
                // Only finalize background subagent spinners during history replay;
                // live background subagents / swarm workers keep running after the coordinator turn ends!
                ToolHandle::SubagentControl(_) | ToolHandle::TodoCheckpoint => {}
            }
        }
        if replaying {
            let mut changed = false;
            for sa in &mut st.subagents {
                if sa.status.is_active() {
                    sa.status = SubagentStatus::Completed;
                    changed = true;
                }
            }
            if changed {
                let list = st.subagents.clone();
                let title = st.swarm_title.clone();
                drop(st);
                self.subagent_dock.render(&list, title.as_deref(), true);
                (self.on_subagents_changed)(list);
            }
        }
    }

    /// Marks any still-active background subagents/swarm workers as stopped when the
    /// underlying ACP backend process disconnects or crashes.
    pub fn mark_active_subagents_stopped(&self) {
        let (list, title) = {
            let mut st = self.state.borrow_mut();
            let mut changed = false;
            for sa in &mut st.subagents {
                if sa.status.is_active() {
                    sa.status = SubagentStatus::Killed;
                    changed = true;
                }
            }
            if !changed {
                return;
            }
            (st.subagents.clone(), st.swarm_title.clone())
        };
        self.subagent_dock.render(&list, title.as_deref(), false);
        (self.on_subagents_changed)(list);
    }
}

fn append_md(target: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if !target.is_empty() {
        target.push_str("\n\n");
    }
    target.push_str(piece);
}

fn format_turn_usage_line(u: &TokenUsage) -> Option<(String, String)> {
    let eff_in = u.effective_input_tokens();
    if eff_in == 0 && u.output_tokens == 0 && u.total_tokens == 0 {
        return None;
    }

    let mut parts = Vec::new();
    if let Some(hit) = u.cache_hit_percent() {
        parts.push(format!(
            "Кэш {hit:.0}% ({}/{})",
            format_tokens(u.cached_read_tokens),
            format_tokens(eff_in),
        ));
    } else if eff_in > 0 {
        parts.push(format!("Вход {}", format_tokens(eff_in)));
    }

    if u.output_tokens > 0 {
        parts.push(format!("Вывод {}", format_tokens(u.output_tokens)));
    }
    if u.thought_tokens > 0 {
        parts.push(format!("Мысли {}", format_tokens(u.thought_tokens)));
    }

    let tooltip = format!(
        "Попадание в кэш: {}\n  cachedReadTokens: {}\n  cachedWriteTokens: {}\n  inputTokens: {}\n  outputTokens: {}\n  thoughtTokens: {}\n  totalTokens: {}",
        u.cache_hit_percent()
            .map(|p| format!("{p:.1}%"))
            .unwrap_or_else(|| "n/a".into()),
        u.cached_read_tokens,
        u.cached_write_tokens,
        u.input_tokens,
        u.output_tokens,
        u.thought_tokens,
        u.total_tokens,
    );

    Some((parts.join(" · "), tooltip))
}
