use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use agy_acp::{
    AuthMethod, ContentBlock, PermissionRequest, SessionUpdate, StopReason, TokenUsage,
};
use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{PreviewItem, SubagentStatus, format_tokens};
use crate::ui::markdown::MarkdownView;

use super::clarification_card::{build_clarification_card, extract_clarification_questions};
use super::media_card::{build_model_audio_card, build_model_image_card};
use super::permission_card::build_permission_card;
use super::recap::{RecapData, RecapFileStat, build_recap_card};
use super::subagent_parser::{
    SubagentToolRole, apply_subagent_action, apply_subagent_update, extract_subagent_message,
    extract_todos_from_plan, extract_todos_from_tool_call, parse_subagent_tool_call,
};
use super::swarm_card::InlineSwarmCard;
use super::task_card::TaskActivityCard;
use super::thought::ThoughtBlockWidget;
use super::tool_cards::{
    compact_tool_call_info, compact_tool_call_update_info, content_to_display_text,
};
use super::{ChatView, ToolHandle, UserReplayBlock};

fn compact_session_update_for_archive(update: &SessionUpdate) -> SessionUpdate {
    match update {
        SessionUpdate::ToolCall(info) => SessionUpdate::ToolCall(compact_tool_call_info(info)),
        SessionUpdate::ToolCallUpdate(upd) => {
            SessionUpdate::ToolCallUpdate(compact_tool_call_update_info(upd))
        }
        other => other.clone(),
    }
}

impl ChatView {
    pub fn handle_session_update(&self, update: SessionUpdate) {
        let skel_update = {
            let mut st = self.state.borrow_mut();
            if st.replaying {
                let starts_new_turn = st.pending_replay.push(update);
                let label_update = if starts_new_turn
                    && let Some(skel) = st.loading_skeleton.as_mut()
                {
                    skel.turns_seen += 1;
                    let now = Instant::now();
                    let should_refresh = skel
                        .last_label_update
                        .is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(120));
                    if should_refresh {
                        skel.last_label_update = Some(now);
                        Some((
                            skel.status_label.clone(),
                            i18n::tn("chat.history.loading_messages", skel.turns_seen),
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                };
                drop(st);
                if let Some((lbl, text)) = label_update {
                    lbl.set_label(&text);
                }
                return;
            }
            None::<()>
        };
        let _ = skel_update;

        let target_box = if matches!(update, SessionUpdate::UserMessageChunk { .. })
            && self.state.borrow().active_user_replay.is_none()
        {
            self.finalize_active_turn_blocks();
            self.start_new_live_turn(None)
        } else {
            self.ensure_current_live_turn_box()
        };
        self.record_live_update_in_current_turn(compact_session_update_for_archive(&update));
        self.apply_session_update_into(&target_box, update, false, None);
    }

    pub(super) fn apply_session_update_into(
        &self,
        target_box: &gtk::Box,
        update: SessionUpdate,
        replaying: bool,
        batch_anchors: Option<&mut Vec<(gtk::Widget, String)>>,
    ) {
        match update {
            SessionUpdate::AgentThoughtChunk { content } => {
                if let Some(chunk) = content_to_display_text(&content) {
                    let prev_assistant = {
                        let mut st = self.state.borrow_mut();
                        st.active_user_replay = None;
                        st.active_assistant.take()
                    };
                    if let Some(mut assistant) = prev_assistant {
                        assistant.finish();
                        let md = assistant.raw_markdown().to_string();
                        let mut st = self.state.borrow_mut();
                        append_md(&mut st.last_turn_markdown, &md);
                    }

                    let need_new_thought = self.state.borrow().active_thought.is_none();
                    let mut append_to_target: Option<gtk::Box> = None;
                    let mut newly_created = None;

                    if need_new_thought {
                        let mut thought = ThoughtBlockWidget::new_with_callbacks(
                            self.shared.md_callbacks.clone(),
                            replaying,
                        );
                        thought.container.set_visible(self.shared.show_thinking.get());
                        let container = thought.container.clone();
                        let instant = replaying || !self.shared.smooth_streaming.get();
                        thought.push_chunk(&chunk);
                        if !replaying && instant {
                            thought.flush();
                        }
                        let summary = (!replaying).then(|| thought.latest_summary_line()).flatten();

                        let existing_card = {
                            let mut st = self.state.borrow_mut();
                            st.thought_containers.push(container.downgrade());
                            if st.active_task_card.is_none() {
                                append_to_target = Some(container);
                            } else {
                                newly_created = Some(container);
                            }
                            if st.active_thought.is_none() {
                                st.active_thought = Some(thought);
                            }
                            st.active_task_card.clone()
                        };

                        if let Some(c) = append_to_target {
                            target_box.append(&c);
                        }
                        if let Some(card) = existing_card {
                            let mut card_ref = card.borrow_mut();
                            if let Some(thought_box) = newly_created {
                                card_ref.attach_thought_widget(&thought_box);
                                if !self.shared.show_thinking.get() {
                                    thought_box.set_visible(false);
                                }
                            }
                            if !replaying {
                                card_ref.set_thinking_status(true, summary.as_deref());
                            }
                        }
                        if !instant {
                            self.ensure_pacer_running();
                        }
                    } else {
                        let instant = replaying || !self.shared.smooth_streaming.get();
                        let (mut thought_opt, turn_gen, existing_card) = {
                            let mut st = self.state.borrow_mut();
                            (
                                st.active_thought.take(),
                                st.turn_gen,
                                st.active_task_card.clone(),
                            )
                        };
                        let mut summary = None;
                        if let Some(thought) = thought_opt.as_mut() {
                            thought.push_chunk(&chunk);
                            if !replaying && instant {
                                thought.flush();
                            }
                            if !replaying {
                                summary = thought.latest_summary_line();
                            }
                        }
                        {
                            let mut st = self.state.borrow_mut();
                            if st.turn_gen == turn_gen && st.active_thought.is_none() {
                                st.active_thought = thought_opt.take();
                            }
                        }
                        if let Some(mut displaced) = thought_opt {
                            displaced.finish();
                        }
                        if let Some(card) = existing_card
                            && !replaying
                        {
                            card.borrow_mut().set_thinking_status(true, summary.as_deref());
                        }
                        if !instant {
                            self.ensure_pacer_running();
                        }
                    }
                }
            }
            SessionUpdate::AgentMessageChunk { content } => match content {
                ContentBlock::Image {
                    data,
                    mime_type,
                    uri,
                } => {
                    self.finish_active_work_before_response();
                    let weak_view = self.downgrade();
                    let on_register: Rc<dyn Fn(PreviewItem)> = Rc::new(move |item| {
                        if let Some(view) = weak_view.upgrade() {
                            view.register_preview_item(item);
                        }
                    });
                    if let Some(img_card) = build_model_image_card(
                        &data,
                        &mime_type,
                        uri.as_deref(),
                        self.shared.md_callbacks.on_preview.clone(),
                        Some(on_register),
                    ) {
                        target_box.append(&img_card);
                    }
                }
                ContentBlock::Audio { data, mime_type } => {
                    self.finish_active_work_before_response();
                    if let Some(audio_card) = build_model_audio_card(
                        &data,
                        &mime_type,
                        Rc::clone(&self.shared.md_callbacks.on_toast),
                    ) {
                        target_box.append(&audio_card);
                    }
                }
                other => {
                    if let Some(chunk) = content_to_display_text(&other) {
                        self.finish_active_work_before_response();

                        let need_new = self.state.borrow().active_assistant.is_none();
                        let instant = replaying || !self.shared.smooth_streaming.get();
                        if need_new {
                            let mut assistant = MarkdownView::new(self.shared.md_callbacks.clone());
                            assistant.push_chunk(&chunk);
                            if !replaying && instant {
                                assistant.flush();
                            }
                            target_box.append(assistant.widget());
                            let mut st = self.state.borrow_mut();
                            if st.active_assistant.is_none() {
                                st.active_assistant = Some(assistant);
                            }
                        } else {
                            let (mut assistant_opt, turn_gen) = {
                                let mut st = self.state.borrow_mut();
                                (st.active_assistant.take(), st.turn_gen)
                            };
                            if let Some(assistant) = assistant_opt.as_mut() {
                                assistant.push_chunk(&chunk);
                                // During replay, defer parsing/rendering until the message finishes
                                // so multi-chunk replies parse cleanly in a single pass.
                                if !replaying && instant {
                                    assistant.flush();
                                }
                            }
                            {
                                let mut st = self.state.borrow_mut();
                                if st.turn_gen == turn_gen && st.active_assistant.is_none() {
                                    st.active_assistant = assistant_opt.take();
                                }
                            }
                            if let Some(mut displaced) = assistant_opt {
                                displaced.finish();
                            }
                        }
                        if !instant {
                            self.ensure_pacer_running();
                        }
                    }
                }
            },
            SessionUpdate::ToolCall(info) => {
                // 1. Intercept agent Todo / `update_steps` / `TodoWrite` into the live Task Card
                if let Some(todos) =
                    extract_todos_from_tool_call(&info.title, info.raw_input.as_ref())
                {
                    let card = self.ensure_active_task_card(target_box, replaying);
                    let suppress = {
                        let mut st = self.state.borrow_mut();
                        st.active_user_replay = None;
                        if !st.loading_archived_batch
                            && let Some(turn) = st.mounted_turns.back_mut()
                        {
                            turn.tool_call_ids.push(info.tool_call_id.clone());
                        }
                        st.tool_handles
                            .insert(info.tool_call_id, ToolHandle::TodoCheckpoint);
                        st.latest_todos = todos.clone();
                        if st.suppress_callbacks {
                            st.dirty_todos = true;
                            true
                        } else {
                            false
                        }
                    };
                    card.borrow_mut().set_todos(&todos);
                    if !suppress {
                        (self.shared.on_todos_changed)(todos);
                    }
                    return;
                }

                // 2. Intercept interactive Clarification / Multi-choice questions
                if let Some(questions) =
                    extract_clarification_questions(&info.title, info.raw_input.as_ref())
                {
                    self.finish_active_work_before_response();
                    let card = build_clarification_card(
                        &questions,
                        replaying,
                        Rc::clone(&self.shared.on_send_answer),
                    );
                    target_box.append(&card);
                    let mut st = self.state.borrow_mut();
                    if !st.loading_archived_batch
                        && let Some(turn) = st.mounted_turns.back_mut()
                    {
                        turn.tool_call_ids.push(info.tool_call_id.clone());
                    }
                    st.tool_handles
                        .insert(info.tool_call_id, ToolHandle::Clarification);
                    return;
                }

                // 3. Intercept spawned subagents & swarm control calls (`invoke_subagent`, `swarm`, `Agent`, `Task`)
                if let Some(sub_action) =
                    parse_subagent_tool_call(&info, &self.shared.session_id, replaying)
                {
                    let (updated_list, swarm_title, suppress) = {
                        let mut st_guard = self.state.borrow_mut();
                        let st = &mut *st_guard;
                        st.active_user_replay = None;
                        let role = apply_subagent_action(
                            &mut st.subagents,
                            &mut st.swarm_title,
                            sub_action,
                            &info,
                            replaying,
                        );
                        st.tool_handles.insert(
                            info.tool_call_id.clone(),
                            ToolHandle::SubagentControl(role),
                        );
                        if st.suppress_callbacks {
                            st.dirty_subagents = true;
                            (Vec::new(), None, true)
                        } else {
                            (st.subagents.clone(), st.swarm_title.clone(), false)
                        }
                    };
                    let swarm_card = self.ensure_active_swarm_card(target_box);
                    if !suppress {
                        swarm_card.render(&updated_list, swarm_title.as_deref(), replaying);
                        self.subagent_dock
                            .render(&updated_list, swarm_title.as_deref(), replaying);
                        (self.shared.on_subagents_changed)(updated_list);
                    }
                    return;
                }

                // 3b. Correlate `send_message` calls to known subagents/workers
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
                            if st.suppress_callbacks {
                                st.dirty_subagents = true;
                                None
                            } else {
                                Some((
                                    st.subagents.clone(),
                                    st.swarm_title.clone(),
                                    st.active_swarm_card.clone(),
                                ))
                            }
                        } else {
                            None
                        }
                    };
                    if let Some((list, title, swarm_card)) = updated {
                        if let Some(sc) = swarm_card {
                            sc.render(&list, title.as_deref(), replaying);
                        }
                        self.subagent_dock
                            .render(&list, title.as_deref(), replaying);
                        (self.shared.on_subagents_changed)(list);
                    }
                }

                // 4. All regular tool calls group cleanly into the active inline `TaskActivityCard`!
                {
                    let (thought_opt, assistant_opt) = {
                        let mut st = self.state.borrow_mut();
                        st.active_user_replay = None;
                        (st.active_thought.take(), st.active_assistant.take())
                    };
                    if let Some(mut thought) = thought_opt {
                        thought.finish();
                        let container = thought.container.clone();
                        let summary = thought.latest_summary_line();
                        let card = self.ensure_active_task_card(target_box, replaying);
                        if container.parent().is_some_and(|p| p == *target_box) {
                            let mut card_ref = card.borrow_mut();
                            card_ref.attach_thought_widget(&container);
                            if !self.shared.show_thinking.get() {
                                container.set_visible(false);
                            }
                            if !replaying {
                                card_ref.set_thinking_status(false, summary.as_deref());
                            }
                        } else if !replaying {
                            card.borrow_mut().set_thinking_status(false, None);
                        }
                    } else if let Some(mut assistant) = assistant_opt {
                        assistant.finish();
                        let md = assistant.raw_markdown().to_string();
                        append_md(&mut self.state.borrow_mut().last_turn_markdown, &md);
                    }
                }

                let card = self.ensure_active_task_card(target_box, replaying);
                card.borrow_mut().push_tool_call(&info, replaying);
                {
                    let mut st = self.state.borrow_mut();
                    if !st.loading_archived_batch
                        && let Some(turn) = st.mounted_turns.back_mut()
                    {
                        turn.tool_call_ids.push(info.tool_call_id.clone());
                    }
                    st.tool_handles.insert(
                        info.tool_call_id,
                        ToolHandle::TaskActivity {
                            card: Rc::downgrade(&card),
                        },
                    );
                }
            }
            SessionUpdate::ToolCallUpdate(update_info) => {
                enum Dispatch {
                    TaskActivity(Rc<RefCell<TaskActivityCard>>),
                    Subagent(SubagentToolRole),
                    Todo,
                    Clarification,
                }
                let action = {
                    let st = self.state.borrow();
                    st.tool_handles
                        .get(&update_info.tool_call_id)
                        .and_then(|h| match h {
                            ToolHandle::TaskActivity { card } => {
                                card.upgrade().map(Dispatch::TaskActivity)
                            }
                            ToolHandle::SubagentControl(role) => {
                                Some(Dispatch::Subagent(role.clone()))
                            }
                            ToolHandle::TodoCheckpoint => Some(Dispatch::Todo),
                            ToolHandle::Clarification => Some(Dispatch::Clarification),
                        })
                };
                match action {
                    Some(Dispatch::TaskActivity(card)) => {
                        card.borrow_mut().update_tool_call(&update_info, replaying);
                    }
                    Some(Dispatch::Subagent(role)) => {
                        let maybe_render = {
                            let mut st_guard = self.state.borrow_mut();
                            let st = &mut *st_guard;
                            apply_subagent_update(
                                &mut st.subagents,
                                &mut st.swarm_title,
                                &role,
                                &update_info,
                                replaying,
                            );
                            if st.suppress_callbacks {
                                st.dirty_subagents = true;
                                None
                            } else {
                                Some((
                                    st.subagents.clone(),
                                    st.swarm_title.clone(),
                                    st.active_swarm_card.clone(),
                                ))
                            }
                        };
                        if let Some((updated_list, swarm_title, swarm_card)) = maybe_render {
                            if let Some(sc) = swarm_card {
                                sc.render(&updated_list, swarm_title.as_deref(), replaying);
                            }
                            self.subagent_dock
                                .render(&updated_list, swarm_title.as_deref(), replaying);
                            (self.shared.on_subagents_changed)(updated_list);
                        }
                    }
                    Some(Dispatch::Todo) => {
                        if let Some(todos) = extract_todos_from_tool_call(
                            update_info.title.as_deref().unwrap_or("update_steps"),
                            update_info.raw_input.as_ref(),
                        ) {
                            let card = self.ensure_active_task_card(target_box, replaying);
                            let suppress = {
                                let mut st = self.state.borrow_mut();
                                st.latest_todos = todos.clone();
                                if st.suppress_callbacks {
                                    st.dirty_todos = true;
                                    true
                                } else {
                                    false
                                }
                            };
                            card.borrow_mut().set_todos(&todos);
                            if !suppress {
                                (self.shared.on_todos_changed)(todos);
                            }
                        }
                    }
                    Some(Dispatch::Clarification) | None => {}
                }
            }
            SessionUpdate::Plan { entries } => {
                let todos = extract_todos_from_plan(&entries);
                let card = self.ensure_active_task_card(target_box, replaying);
                let suppress = {
                    let mut st = self.state.borrow_mut();
                    st.active_user_replay = None;
                    st.latest_todos = todos.clone();
                    if st.suppress_callbacks {
                        st.dirty_todos = true;
                        true
                    } else {
                        false
                    }
                };
                card.borrow_mut().set_todos(&todos);
                if !suppress {
                    (self.shared.on_todos_changed)(todos);
                }
            }
            SessionUpdate::UserMessageChunk { content } => {
                enum UserChunkPayload {
                    Text(String),
                    Image {
                        data: String,
                        mime_type: String,
                        uri: Option<String>,
                    },
                    Audio {
                        data: String,
                        mime_type: String,
                    },
                }

                let payload = match content {
                    ContentBlock::Image {
                        data,
                        mime_type,
                        uri,
                    } => Some(UserChunkPayload::Image {
                        data,
                        mime_type,
                        uri,
                    }),
                    ContentBlock::Audio { data, mime_type } => {
                        Some(UserChunkPayload::Audio { data, mime_type })
                    }
                    other => content_to_display_text(&other).map(UserChunkPayload::Text),
                };

                if let Some(payload) = payload {
                    let mut new_turn_widget: Option<(gtk::Widget, String)> = None;
                    let mut updated_turn_text: Option<String> = None;
                    let mut finalized_prev_md: Option<String> = None;
                    let mut started_new_turn = false;
                    let (thought_to_finish, assistant_to_finish) = {
                        let mut st = self.state.borrow_mut();
                        (st.active_thought.take(), st.active_assistant.take())
                    };
                    if let Some(mut thought) = thought_to_finish {
                        thought.finish();
                    }
                    if let Some(mut assistant) = assistant_to_finish {
                        assistant.finish();
                        let md = assistant.raw_markdown().to_string();
                        append_md(&mut self.state.borrow_mut().last_turn_markdown, &md);
                    }
                    let (card_to_finish, swarm_to_flush, existing_card) = {
                        let mut st = self.state.borrow_mut();
                        let card = st.active_task_card.take();
                        let mut swarm_flush = None;
                        let existing_user_card = if let Some(user_blk) =
                            st.active_user_replay.as_mut()
                        {
                            match &payload {
                                UserChunkPayload::Text(text) => {
                                    if let Some((lbl, shared_text)) = &user_blk.text_row {
                                        let mut buf = shared_text.borrow_mut();
                                        if !buf.is_empty()
                                            && !buf.ends_with('\n')
                                            && !text.starts_with('\n')
                                        {
                                            buf.push('\n');
                                        }
                                        buf.push_str(text);
                                        lbl.set_text(&buf);
                                        updated_turn_text = Some(buf.clone());
                                        None
                                    } else {
                                        updated_turn_text = Some(text.clone());
                                        Some(user_blk.card.clone())
                                    }
                                }
                                UserChunkPayload::Image { .. } | UserChunkPayload::Audio { .. } => {
                                    Some(user_blk.card.clone())
                                }
                            }
                        } else {
                            started_new_turn = true;
                            if let Some(prev_swarm) = st.active_swarm_card.take()
                                && st.suppress_callbacks
                                && !st.subagents.is_empty()
                            {
                                swarm_flush = Some((
                                    prev_swarm,
                                    st.subagents.clone(),
                                    st.swarm_title.clone(),
                                ));
                            }
                            if replaying {
                                let prev = std::mem::take(&mut st.last_turn_markdown);
                                if !prev.is_empty() {
                                    finalized_prev_md = Some(prev);
                                }
                            } else {
                                st.last_turn_markdown.clear();
                            }
                            None
                        };
                        (card, swarm_flush, existing_user_card)
                    };

                    if let Some(card) = card_to_finish {
                        card.borrow_mut().finish();
                    }
                    if let Some((sc, subs, title)) = swarm_to_flush {
                        sc.render(&subs, title.as_deref(), true);
                    }

                    if started_new_turn {
                        if replaying {
                            self.append_turn_recap_if_applicable(target_box);
                        } else {
                            self.state.borrow_mut().turn_task_cards.clear();
                        }
                    }

                    if let Some(prev_md) = finalized_prev_md {
                        self.append_turn_meta_row(target_box, prev_md, None);
                    }

                    if let Some(existing_box) = existing_card {
                        match payload {
                            UserChunkPayload::Text(text) => {
                                let (row, label, shared_text) = build_user_text_row(
                                    &text,
                                    Rc::clone(&self.shared.md_callbacks.on_toast),
                                );
                                existing_box.append(&row);
                                if let Some(user_blk) =
                                    self.state.borrow_mut().active_user_replay.as_mut()
                                {
                                    user_blk.text_row = Some((label, shared_text));
                                }
                            }
                            UserChunkPayload::Image {
                                data,
                                mime_type,
                                uri,
                            } => {
                                let weak_view = self.downgrade();
                                let on_register: Rc<dyn Fn(PreviewItem)> = Rc::new(move |item| {
                                    if let Some(view) = weak_view.upgrade() {
                                        view.register_preview_item(item);
                                    }
                                });
                                let media_widget: gtk::Widget = build_model_image_card(
                                    &data,
                                    &mime_type,
                                    uri.as_deref(),
                                    self.shared.md_callbacks.on_preview.clone(),
                                    Some(on_register),
                                )
                                .map(gtk::Widget::from)
                                .unwrap_or_else(|| {
                                    gtk::Label::builder()
                                        .label(i18n::t("chat.msg.image_fallback"))
                                        .halign(gtk::Align::Start)
                                        .css_classes(["dim-label", "caption"])
                                        .build()
                                        .upcast()
                                });
                                existing_box.append(&media_widget);
                            }
                            UserChunkPayload::Audio { data, mime_type } => {
                                let media_widget: gtk::Widget = build_model_audio_card(
                                    &data,
                                    &mime_type,
                                    Rc::clone(&self.shared.md_callbacks.on_toast),
                                )
                                .map(gtk::Widget::from)
                                .unwrap_or_else(|| {
                                    gtk::Label::builder()
                                        .label(i18n::t("chat.msg.audio_fallback"))
                                        .halign(gtk::Align::Start)
                                        .css_classes(["dim-label", "caption"])
                                        .build()
                                        .upcast()
                                });
                                existing_box.append(&media_widget);
                            }
                        }
                    } else if updated_turn_text.is_none() {
                        let card = gtk::Box::builder()
                            .orientation(gtk::Orientation::Vertical)
                            .spacing(8)
                            .halign(gtk::Align::Fill)
                            .css_classes(["user-prompt-card"])
                            .build();
                        let (snippet, text_row) = match payload {
                            UserChunkPayload::Text(text) => {
                                let (row, label, shared_text) = build_user_text_row(
                                    &text,
                                    Rc::clone(&self.shared.md_callbacks.on_toast),
                                );
                                card.append(&row);
                                (text, Some((label, shared_text)))
                            }
                            UserChunkPayload::Image {
                                data,
                                mime_type,
                                uri,
                            } => {
                                let weak_view = self.downgrade();
                                let on_register: Rc<dyn Fn(PreviewItem)> = Rc::new(move |item| {
                                    if let Some(view) = weak_view.upgrade() {
                                        view.register_preview_item(item);
                                    }
                                });
                                let media_widget: gtk::Widget = build_model_image_card(
                                    &data,
                                    &mime_type,
                                    uri.as_deref(),
                                    self.shared.md_callbacks.on_preview.clone(),
                                    Some(on_register),
                                )
                                .map(gtk::Widget::from)
                                .unwrap_or_else(|| {
                                    gtk::Label::builder()
                                        .label(i18n::t("chat.msg.image_fallback"))
                                        .halign(gtk::Align::Start)
                                        .css_classes(["dim-label", "caption"])
                                        .build()
                                        .upcast()
                                });
                                card.append(&media_widget);
                                (i18n::t("chat.msg.image_fallback").to_string(), None)
                            }
                            UserChunkPayload::Audio { data, mime_type } => {
                                let media_widget: gtk::Widget = build_model_audio_card(
                                    &data,
                                    &mime_type,
                                    Rc::clone(&self.shared.md_callbacks.on_toast),
                                )
                                .map(gtk::Widget::from)
                                .unwrap_or_else(|| {
                                    gtk::Label::builder()
                                        .label(i18n::t("chat.msg.audio_fallback"))
                                        .halign(gtk::Align::Start)
                                        .css_classes(["dim-label", "caption"])
                                        .build()
                                        .upcast()
                                });
                                card.append(&media_widget);
                                (i18n::t("chat.msg.audio_fallback").to_string(), None)
                            }
                        };
                        target_box.append(&card);
                        new_turn_widget = Some((card.clone().upcast(), snippet));
                        self.state.borrow_mut().active_user_replay =
                            Some(UserReplayBlock { card, text_row });
                    }

                    if let Some((w, txt)) = new_turn_widget {
                        if let Some(anchors) = batch_anchors {
                            anchors.push((w, txt));
                        } else {
                            if let Some(turn) = self.state.borrow_mut().mounted_turns.back_mut() {
                                turn.anchor_widget = Some(w.downgrade());
                            }
                            self.timeline.push_turn(&w, &txt);
                            self.prune_excess_mounted_turns();
                        }
                    } else if let Some(txt) = updated_turn_text {
                        if let Some(anchors) = batch_anchors {
                            if let Some(last) = anchors.last_mut() {
                                last.1 = txt;
                            }
                        } else {
                            self.timeline.update_last_turn_label(&txt);
                        }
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

    fn ensure_active_task_card(
        &self,
        target_box: &gtk::Box,
        replaying: bool,
    ) -> Rc<RefCell<TaskActivityCard>> {
        if let Some(existing) = self.state.borrow().active_task_card.clone() {
            return existing;
        }
        let weak_view = self.downgrade();
        let on_register: Rc<dyn Fn(PreviewItem)> = Rc::new(move |item| {
            if let Some(view) = weak_view.upgrade() {
                view.register_preview_item(item);
            }
        });
        let on_open_preview = self.shared.md_callbacks.on_preview.clone();
        let session_cwd = self.shared.md_callbacks.session_cwd.clone();

        let (card_box, card) =
            TaskActivityCard::new(replaying, session_cwd, on_register, on_open_preview);
        target_box.append(&card_box);
        {
            let mut st = self.state.borrow_mut();
            st.active_task_card = Some(Rc::clone(&card));
            st.turn_task_cards.push(Rc::clone(&card));
        }
        card
    }

    fn ensure_active_swarm_card(&self, target_box: &gtk::Box) -> InlineSwarmCard {
        if let Some(existing) = self.state.borrow().active_swarm_card.clone() {
            return existing;
        }
        let card = InlineSwarmCard::new(
            self.shared.session_id.clone(),
            Rc::clone(&self.shared.on_open_subagent),
            self.shared.md_callbacks.on_preview.clone(),
        );
        target_box.append(card.widget());
        let mut st = self.state.borrow_mut();
        st.active_swarm_card = Some(card.clone());
        if !st.replaying
            && !st.loading_archived_batch
            && let Some(turn) = st.mounted_turns.back_mut()
        {
            turn.swarm_cards.push(card.clone());
        }
        card
    }

    fn finish_active_work_before_response(&self) {
        let (thought_to_finish, card_to_finish) = {
            let mut st = self.state.borrow_mut();
            st.active_user_replay = None;
            (st.active_thought.take(), st.active_task_card.take())
        };
        if let Some(mut thought) = thought_to_finish {
            thought.finish();
        }
        if let Some(card) = card_to_finish {
            card.borrow_mut().finish();
        }
    }

    pub(super) fn append_turn_recap_if_applicable(&self, target_box: &gtk::Box) {
        let cards = std::mem::take(&mut self.state.borrow_mut().turn_task_cards);
        if cards.is_empty() {
            return;
        }
        let merged = merge_recap_data(&cards);
        if merged.should_display() {
            let recap_card =
                build_recap_card(&merged, self.shared.md_callbacks.on_preview.clone());
            target_box.append(&recap_card);
        }
    }

    pub fn append_permission_request<F>(&self, req: PermissionRequest, on_resolved: F)
    where
        F: Fn() + 'static,
    {
        self.flush_now();
        let toast_cb = Rc::clone(&self.shared.md_callbacks.on_toast);
        let card = build_permission_card(req, on_resolved, move |msg| toast_cb(msg));
        let turn_box = self.ensure_current_live_turn_box();
        turn_box.append(&card);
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
        let turn_box = self.ensure_current_live_turn_box();
        if matches!(stop_reason, StopReason::Cancelled) {
            let lbl = gtk::Label::builder()
                .label(i18n::t("chat.turn.cancelled"))
                .halign(gtk::Align::Start)
                .css_classes(["dim-label", "caption"])
                .build();
            turn_box.append(&lbl);
        }

        self.append_turn_recap_if_applicable(&turn_box);
        let turn_md = {
            let mut st = self.state.borrow_mut();
            if let Some(turn) = st.mounted_turns.back_mut() {
                turn.finalized = true;
            }
            std::mem::take(&mut st.last_turn_markdown)
        };
        self.append_turn_meta_row(&turn_box, turn_md, usage);
        self.prune_excess_mounted_turns();
    }

    pub(super) fn append_turn_meta_row(
        &self,
        target_box: &gtk::Box,
        turn_md: String,
        usage: Option<&TokenUsage>,
    ) {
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
                    .icon_name("agy-copy-symbolic")
                    .tooltip_text(i18n::t("chat.turn.copy_markdown_tooltip"))
                    .focus_on_click(false)
                    .css_classes(["flat", "turn-copy-btn"])
                    .build();
                let toast_cb = Rc::clone(&self.shared.md_callbacks.on_toast);
                copy_btn.connect_clicked(move |_| {
                    if let Some(display) = gdk::Display::default() {
                        display.clipboard().set_text(&turn_md);
                    }
                    toast_cb(i18n::t("chat.turn.copied_markdown_toast"));
                });
                meta_row.append(&copy_btn);
            }

            if let Some((summary, tooltip)) = usage_text {
                let lbl = gtk::Label::builder()
                    .label(&summary)
                    .tooltip_text(&tooltip)
                    .halign(gtk::Align::Start)
                    .hexpand(true)
                    .width_chars(0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build();
                meta_row.append(&lbl);
            }

            target_box.append(&meta_row);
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
        let ic = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
        ic.add_css_class("error");
        let lbl = gtk::Label::builder()
            .label(message)
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .hexpand(true)
            .width_chars(0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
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

        let turn_box = self.ensure_current_live_turn_box();
        turn_box.append(&card);
        self.scroll_to_bottom();
    }

    pub fn mark_disconnected(&self) {
        self.complete_pending_finish_immediately();
        self.finalize_active_turn_blocks();
        self.mark_active_subagents_stopped();
    }

    pub(super) fn finalize_active_turn_blocks(&self) {
        self.flush_now();
        let (thought_opt, assistant_opt, active_card) = {
            let mut st = self.state.borrow_mut();
            st.active_user_replay = None;
            (
                st.active_thought.take(),
                st.active_assistant.take(),
                st.active_task_card.take(),
            )
        };
        if let Some(mut thought) = thought_opt {
            thought.finish();
        }
        if let Some(mut assistant) = assistant_opt {
            assistant.finish();
            let md = assistant.raw_markdown().to_string();
            append_md(&mut self.state.borrow_mut().last_turn_markdown, &md);
        }
        if let Some(card) = active_card {
            card.borrow_mut().finish();
        }
    }

    /// Marks any still-active background subagents/swarm workers as stopped when the
    /// underlying ACP backend process disconnects or crashes.
    pub fn mark_active_subagents_stopped(&self) {
        let (list, title, swarm_card) = {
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
            (
                st.subagents.clone(),
                st.swarm_title.clone(),
                st.active_swarm_card.clone(),
            )
        };
        if let Some(sc) = swarm_card {
            sc.render(&list, title.as_deref(), false);
        }
        self.subagent_dock.render(&list, title.as_deref(), false);
        (self.shared.on_subagents_changed)(list);
    }
}

fn build_user_text_row(
    text: &str,
    toast_cb: Rc<dyn Fn(&str)>,
) -> (gtk::Box, gtk::Label, Rc<RefCell<String>>) {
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
    let shared_text = Rc::new(RefCell::new(text.to_string()));
    let copy_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text(i18n::t("chat.msg.copy_tooltip"))
        .valign(gtk::Align::Start)
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let txt_ref = Rc::clone(&shared_text);
    copy_btn.connect_clicked(move |_| {
        if let Some(display) = gdk::Display::default() {
            display.clipboard().set_text(&txt_ref.borrow());
        }
        toast_cb(i18n::t("chat.msg.copied_toast"));
    });
    row.append(&label);
    row.append(&copy_btn);
    (row, label, shared_text)
}

fn merge_recap_data(cards: &[Rc<RefCell<TaskActivityCard>>]) -> RecapData {
    let mut merged = RecapData::default();
    let mut file_indices: HashMap<String, usize> = HashMap::new();
    let mut elapsed_sum = 0.0f32;
    let mut has_elapsed = false;

    for card in cards {
        let snap = card.borrow().snapshot_recap();
        merged.commands_ok += snap.commands_ok;
        merged.commands_failed += snap.commands_failed;
        merged.total_actions += snap.total_actions;
        if snap.total_steps > 0 {
            merged.completed_steps = snap.completed_steps;
            merged.total_steps = snap.total_steps;
        }
        if let Some(secs) = snap.elapsed_secs {
            elapsed_sum += secs;
            has_elapsed = true;
        }
        for file in snap.files {
            if let Some(&idx) = file_indices.get(&file.path) {
                let existing = &mut merged.files[idx];
                existing.added += file.added;
                existing.removed += file.removed;
                if file.preview.is_some() {
                    existing.preview = file.preview;
                }
            } else {
                let idx = merged.files.len();
                file_indices.insert(file.path.clone(), idx);
                merged.files.push(RecapFileStat {
                    path: file.path,
                    display_name: file.display_name,
                    added: file.added,
                    removed: file.removed,
                    preview: file.preview,
                });
            }
        }
    }

    if has_elapsed {
        merged.elapsed_secs = Some(elapsed_sum);
    }
    merged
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
        parts.push(i18n::tf(
            "chat.usage.cache",
            &[
                ("pct", &format!("{hit:.0}")),
                ("read", &format_tokens(u.cached_read_tokens)),
                ("input", &format_tokens(eff_in)),
            ],
        ));
    } else if eff_in > 0 {
        parts.push(i18n::tf(
            "chat.usage.input",
            &[("tokens", &format_tokens(eff_in))],
        ));
    }

    if u.output_tokens > 0 {
        parts.push(i18n::tf(
            "chat.usage.output",
            &[("tokens", &format_tokens(u.output_tokens))],
        ));
    }
    if u.thought_tokens > 0 {
        parts.push(i18n::tf(
            "chat.usage.thought",
            &[("tokens", &format_tokens(u.thought_tokens))],
        ));
    }

    let cache_hit = u
        .cache_hit_percent()
        .map(|p| format!("{p:.1}%"))
        .unwrap_or_else(|| i18n::t("chat.usage.na").to_string());
    let tooltip = i18n::tf(
        "chat.usage.tooltip",
        &[
            ("cache_hit", &cache_hit),
            ("cached_read", &u.cached_read_tokens.to_string()),
            ("cached_write", &u.cached_write_tokens.to_string()),
            ("input", &u.input_tokens.to_string()),
            ("output", &u.output_tokens.to_string()),
            ("thought", &u.thought_tokens.to_string()),
            ("total", &u.total_tokens.to_string()),
        ],
    );

    Some((parts.join(" · "), tooltip))
}
