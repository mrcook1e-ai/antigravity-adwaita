use std::collections::HashMap;

use agy_acp::{ContentBlock, SessionUpdate, ToolKind};

use super::subagent_parser::{extract_todos_from_tool_call, is_subagent_tool_call};
use super::tool_cards::{
    compact_tool_call_info, compact_tool_call_update_info,
    merge_tool_call_update_into_update_with_mode, merge_tool_call_update_owned,
};

/// Maximum number of most-recent turns rendered immediately when opening a large historical chat.
/// Older turns stay archived and load automatically when scrolling to the top (or via the banner
/// button), so massive sessions open in milliseconds without OOM or UI stalls.
pub(super) const REPLAY_INITIAL_VISIBLE_TURNS: usize = 10;

/// Number of newest visible turns mounted synchronously before chunked idle mounting takes over.
pub(super) const REPLAY_IMMEDIATE_VISIBLE_TURNS: usize = 3;

/// Number of archived turns prepended per scroll-up / button batch.
pub(super) const REPLAY_LOAD_OLDER_BATCH: usize = 15;

/// Target time budget (ms) per idle tick when chunk-mounting replayed/archived turns.
pub(super) const REPLAY_CHUNK_BUDGET_MS: u64 = 8;

/// Indexed O(1) accumulator for coalescing replayed or archived `SessionUpdate`s.
///
/// Coalesces adjacent plain-text chunks, deduplicates back-to-back `Plan` snapshots,
/// collapses repeated `ToolCallUpdate`s per `tool_call_id` (and folds non-subagent updates
/// directly into their same-turn `ToolCall`), and caps oversized tool payloads.
#[derive(Default)]
pub(super) struct ReplayAccumulator {
    updates: Vec<SessionUpdate>,
    tool_call_idx: HashMap<String, usize>,
    tool_update_idx: HashMap<String, usize>,
    current_turn_start: usize,
    last_plan_idx: Option<usize>,
}

impl ReplayAccumulator {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn clear(&mut self) {
        self.updates.clear();
        self.tool_call_idx.clear();
        self.tool_update_idx.clear();
        self.current_turn_start = 0;
        self.last_plan_idx = None;
    }

    pub(super) fn take_updates(&mut self) -> Vec<SessionUpdate> {
        self.tool_call_idx.clear();
        self.tool_update_idx.clear();
        self.current_turn_start = 0;
        self.last_plan_idx = None;
        std::mem::take(&mut self.updates)
    }

    /// Pushes `update` for replay/archive, compacting oversized tool payloads once.
    pub(super) fn push(&mut self, update: SessionUpdate) -> bool {
        self.push_inner(update, true)
    }

    /// Pushes an already-compacted `update` (live turn archive path) without re-traversing payloads.
    pub(super) fn push_compacted(&mut self, update: SessionUpdate) -> bool {
        self.push_inner(update, false)
    }

    fn push_inner(&mut self, update: SessionUpdate, compact: bool) -> bool {
        match update {
            SessionUpdate::AvailableCommandsUpdate { .. }
            | SessionUpdate::CurrentModeUpdate { .. }
            | SessionUpdate::ConfigOptionUpdate { .. }
            | SessionUpdate::SessionInfoUpdate { .. }
            | SessionUpdate::UsageUpdate { .. }
            | SessionUpdate::Unknown { .. } => false,

            SessionUpdate::UserMessageChunk { content } => {
                let starts_new_turn = !matches!(
                    self.updates.last(),
                    Some(SessionUpdate::UserMessageChunk { .. })
                );
                if starts_new_turn && !self.updates.is_empty() {
                    self.current_turn_start = self.updates.len();
                }
                if let ContentBlock::Text {
                    text,
                    annotations,
                    meta,
                } = content
                {
                    if let Some(SessionUpdate::UserMessageChunk {
                        content: ContentBlock::Text { text: prev, .. },
                    }) = self.updates.last_mut()
                    {
                        prev.push_str(&text);
                        return starts_new_turn;
                    }
                    self.updates.push(SessionUpdate::UserMessageChunk {
                        content: ContentBlock::Text {
                            text,
                            annotations,
                            meta,
                        },
                    });
                } else {
                    self.updates.push(SessionUpdate::UserMessageChunk { content });
                }
                starts_new_turn
            }

            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::Text { text, annotations, meta },
            } => {
                if let Some(SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::Text { text: prev, .. },
                }) = self.updates.last_mut()
                {
                    prev.push_str(&text);
                    return false;
                }
                self.updates.push(SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::Text {
                        text,
                        annotations,
                        meta,
                    },
                });
                false
            }

            SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::Text { text, annotations, meta },
            } => {
                if let Some(SessionUpdate::AgentThoughtChunk {
                    content: ContentBlock::Text { text: prev, .. },
                }) = self.updates.last_mut()
                {
                    prev.push_str(&text);
                    return false;
                }
                self.updates.push(SessionUpdate::AgentThoughtChunk {
                    content: ContentBlock::Text {
                        text,
                        annotations,
                        meta,
                    },
                });
                false
            }

            SessionUpdate::Plan { entries } => {
                if let Some(SessionUpdate::Plan { entries: prev }) = self.updates.last_mut() {
                    *prev = entries;
                    return false;
                }
                let idx = self.updates.len();
                self.updates.push(SessionUpdate::Plan { entries });
                self.last_plan_idx = Some(idx);
                false
            }

            SessionUpdate::ToolCall(info) => {
                let compacted = if compact {
                    compact_tool_call_info(&info)
                } else {
                    info
                };
                if let Some(&prev_idx) = self.tool_call_idx.get(&compacted.tool_call_id)
                    && prev_idx >= self.current_turn_start
                    && let Some(SessionUpdate::ToolCall(existing)) = self.updates.get_mut(prev_idx)
                {
                    *existing = compacted;
                    return false;
                }
                let idx = self.updates.len();
                self.tool_call_idx
                    .insert(compacted.tool_call_id.clone(), idx);
                self.updates.push(SessionUpdate::ToolCall(compacted));
                false
            }

            SessionUpdate::ToolCallUpdate(upd) => {
                let is_todo_upd = upd.raw_input.as_ref().is_some_and(|raw| {
                    extract_todos_from_tool_call(
                        upd.title.as_deref().unwrap_or("update_steps"),
                        Some(raw),
                    )
                    .is_some()
                });

                if let Some(&upd_idx) = self.tool_update_idx.get(&upd.tool_call_id)
                    && upd_idx >= self.current_turn_start
                {
                    let crossed_plan = is_todo_upd
                        && self.last_plan_idx.is_some_and(|p| p > upd_idx);
                    if !crossed_plan
                        && let Some(SessionUpdate::ToolCallUpdate(prev_upd)) =
                            self.updates.get_mut(upd_idx)
                    {
                        merge_tool_call_update_into_update_with_mode(prev_upd, upd, compact);
                        return false;
                    }
                }

                if let Some(&tc_idx) = self.tool_call_idx.get(&upd.tool_call_id)
                    && tc_idx >= self.current_turn_start
                    && let Some(SessionUpdate::ToolCall(info)) = self.updates.get_mut(tc_idx)
                {
                    let is_subagent = !matches!(
                        info.kind,
                        Some(
                            ToolKind::Execute
                                | ToolKind::Read
                                | ToolKind::Edit
                                | ToolKind::Delete
                                | ToolKind::Move
                                | ToolKind::Search
                                | ToolKind::Fetch
                        )
                    ) && is_subagent_tool_call(&info.title, info.raw_input.as_ref());
                    let is_todo_call =
                        extract_todos_from_tool_call(&info.title, info.raw_input.as_ref())
                            .is_some();
                    let crossed_plan = (is_todo_call || is_todo_upd)
                        && self.last_plan_idx.is_some_and(|p| p > tc_idx);
                    if !is_subagent && !crossed_plan {
                        merge_tool_call_update_owned(info, upd, compact);
                        return false;
                    }
                }

                let compacted = if compact {
                    compact_tool_call_update_info(&upd)
                } else {
                    upd
                };
                let idx = self.updates.len();
                self.tool_update_idx
                    .insert(compacted.tool_call_id.clone(), idx);
                self.updates.push(SessionUpdate::ToolCallUpdate(compacted));
                false
            }

            other => {
                self.updates.push(other);
                false
            }
        }
    }
}

/// Appends a replayed `SessionUpdate` into `buf`, coalescing consecutive plain-text chunks,
/// deduplicating back-to-back `Plan` snapshots, and coalescing repeated `ToolCallUpdate`s
/// within the current turn while dropping non-rendered session metadata.
#[cfg(test)]
pub(super) fn coalesce_replay_update(buf: &mut Vec<SessionUpdate>, update: SessionUpdate) {
    match update {
        SessionUpdate::AvailableCommandsUpdate { .. }
        | SessionUpdate::CurrentModeUpdate { .. }
        | SessionUpdate::ConfigOptionUpdate { .. }
        | SessionUpdate::SessionInfoUpdate { .. }
        | SessionUpdate::UsageUpdate { .. }
        | SessionUpdate::Unknown { .. } => return,
        SessionUpdate::AgentMessageChunk {
            content: ContentBlock::Text { text, annotations, meta },
        } => {
            if let Some(SessionUpdate::AgentMessageChunk {
                content: ContentBlock::Text { text: prev, .. },
            }) = buf.last_mut()
            {
                prev.push_str(&text);
                return;
            }
            buf.push(SessionUpdate::AgentMessageChunk {
                content: ContentBlock::Text {
                    text,
                    annotations,
                    meta,
                },
            });
        }
        SessionUpdate::AgentThoughtChunk {
            content: ContentBlock::Text { text, annotations, meta },
        } => {
            if let Some(SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::Text { text: prev, .. },
            }) = buf.last_mut()
            {
                prev.push_str(&text);
                return;
            }
            buf.push(SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::Text {
                    text,
                    annotations,
                    meta,
                },
            });
        }
        SessionUpdate::UserMessageChunk {
            content: ContentBlock::Text { text, annotations, meta },
        } => {
            if let Some(SessionUpdate::UserMessageChunk {
                content: ContentBlock::Text { text: prev, .. },
            }) = buf.last_mut()
            {
                prev.push_str(&text);
                return;
            }
            buf.push(SessionUpdate::UserMessageChunk {
                content: ContentBlock::Text {
                    text,
                    annotations,
                    meta,
                },
            });
        }
        SessionUpdate::Plan { entries } => {
            if let Some(SessionUpdate::Plan { entries: prev }) = buf.last_mut() {
                *prev = entries;
                return;
            }
            buf.push(SessionUpdate::Plan { entries });
        }
        SessionUpdate::ToolCallUpdate(upd) => {
            let mut saw_plan = false;
            let is_todo_upd = upd.raw_input.as_ref().is_some_and(|raw| {
                extract_todos_from_tool_call(
                    upd.title.as_deref().unwrap_or("update_steps"),
                    Some(raw),
                )
                .is_some()
            });
            for prev in buf.iter_mut().rev().take(64) {
                match prev {
                    SessionUpdate::UserMessageChunk { .. } => break,
                    SessionUpdate::Plan { .. } => saw_plan = true,
                    SessionUpdate::ToolCallUpdate(prev_upd)
                        if prev_upd.tool_call_id == upd.tool_call_id =>
                    {
                        if !(is_todo_upd && saw_plan) {
                            merge_tool_call_update_into_update_with_mode(prev_upd, upd, true);
                            return;
                        }
                        break;
                    }
                    SessionUpdate::ToolCall(info)
                        if info.tool_call_id == upd.tool_call_id =>
                    {
                        let is_subagent = !matches!(
                            info.kind,
                            Some(
                                ToolKind::Execute
                                    | ToolKind::Read
                                    | ToolKind::Edit
                                    | ToolKind::Delete
                                    | ToolKind::Move
                                    | ToolKind::Search
                                    | ToolKind::Fetch
                            )
                        ) && is_subagent_tool_call(&info.title, info.raw_input.as_ref());
                        let is_todo_call =
                            extract_todos_from_tool_call(&info.title, info.raw_input.as_ref())
                                .is_some();
                        if !is_subagent && !((is_todo_call || is_todo_upd) && saw_plan) {
                            merge_tool_call_update_owned(info, upd, true);
                            return;
                        }
                        break;
                    }
                    _ => {}
                }
            }
            buf.push(SessionUpdate::ToolCallUpdate(compact_tool_call_update_info(&upd)));
        }
        other => buf.push(other),
    }
}

/// Groups a coalesced sequence of replayed `SessionUpdate`s into chronological turns,
/// starting a new turn at each `UserMessageChunk`.
pub(super) fn split_replay_into_turns(updates: Vec<SessionUpdate>) -> Vec<Vec<SessionUpdate>> {
    let mut turns: Vec<Vec<SessionUpdate>> = Vec::new();
    let mut current: Vec<SessionUpdate> = Vec::new();

    for upd in updates {
        let starts_new_turn = matches!(upd, SessionUpdate::UserMessageChunk { .. })
            && !current.is_empty()
            && !matches!(current.last(), Some(SessionUpdate::UserMessageChunk { .. }));
        if starts_new_turn {
            turns.push(std::mem::take(&mut current));
        }
        current.push(upd);
    }
    if !current.is_empty() {
        turns.push(current);
    }
    turns
}

/// Partitions `turns` into `(archived_older, visible_recent)` keeping at most `visible_limit`
/// newest turns visible immediately.
pub(super) fn partition_replay_turns(
    mut turns: Vec<Vec<SessionUpdate>>,
    visible_limit: usize,
) -> (Vec<Vec<SessionUpdate>>, Vec<Vec<SessionUpdate>>) {
    if visible_limit == 0 || turns.len() <= visible_limit {
        return (Vec::new(), turns);
    }
    let split_at = turns.len() - visible_limit;
    let visible = turns.split_off(split_at);
    (turns, visible)
}

#[cfg(test)]
mod tests {
    use agy_acp::{ContentBlock, PlanEntry, PlanEntryStatus, SessionUpdate};

    use super::{
        ReplayAccumulator, coalesce_replay_update, partition_replay_turns, split_replay_into_turns,
    };

    #[test]
    fn coalesces_adjacent_text_chunks_and_deduplicates_plans() {
        let mut buf = Vec::new();
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::text("При"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::text("вет"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::text("Ду"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::text("маю"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::Plan {
                entries: vec![PlanEntry {
                    content: "Step 1".into(),
                    priority: None,
                    status: PlanEntryStatus::InProgress,
                    extra: Default::default(),
                }],
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::Plan {
                entries: vec![PlanEntry {
                    content: "Step 1".into(),
                    priority: None,
                    status: PlanEntryStatus::Completed,
                    extra: Default::default(),
                }],
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text("От"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text("вет"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::UsageUpdate {
                used: 100,
                size: 1000,
                cost: None,
                raw: serde_json::Value::Null,
            },
        );

        assert_eq!(buf.len(), 4);
        assert!(matches!(
            &buf[0],
            SessionUpdate::UserMessageChunk { content: ContentBlock::Text { text, .. } } if text == "Привет"
        ));
        assert!(matches!(
            &buf[1],
            SessionUpdate::AgentThoughtChunk { content: ContentBlock::Text { text, .. } } if text == "Думаю"
        ));
        assert!(matches!(
            &buf[2],
            SessionUpdate::Plan { entries } if entries.len() == 1 && entries[0].status == PlanEntryStatus::Completed
        ));
        assert!(matches!(
            &buf[3],
            SessionUpdate::AgentMessageChunk { content: ContentBlock::Text { text, .. } } if text == "Ответ"
        ));
    }

    #[test]
    fn splits_and_partitions_large_replay_into_archived_and_visible_turns() {
        let mut buf = Vec::new();
        for i in 0..40 {
            coalesce_replay_update(
                &mut buf,
                SessionUpdate::UserMessageChunk {
                    content: ContentBlock::text(format!("Q{i}")),
                },
            );
            coalesce_replay_update(
                &mut buf,
                SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text(format!("A{i}")),
                },
            );
        }

        let turns = split_replay_into_turns(buf);
        assert_eq!(turns.len(), 40);

        let (archived, visible) = partition_replay_turns(turns, 25);
        assert_eq!(archived.len(), 15);
        assert_eq!(visible.len(), 25);
        assert!(matches!(
            &archived[0][0],
            SessionUpdate::UserMessageChunk { content: ContentBlock::Text { text, .. } } if text == "Q0"
        ));
        assert!(matches!(
            &visible[0][0],
            SessionUpdate::UserMessageChunk { content: ContentBlock::Text { text, .. } } if text == "Q15"
        ));
        assert!(matches!(
            &visible[24][0],
            SessionUpdate::UserMessageChunk { content: ContentBlock::Text { text, .. } } if text == "Q39"
        ));
    }

    #[test]
    fn splits_image_only_user_turns_cleanly() {
        let mut buf = Vec::new();
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::text("First"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text("Reply 1"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::image("iVBORw0KGgo=", "image/png"),
            },
        );
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text("Reply 2"),
            },
        );

        let turns = split_replay_into_turns(buf);
        assert_eq!(turns.len(), 2);
        assert!(matches!(
            &turns[1][0],
            SessionUpdate::UserMessageChunk {
                content: ContentBlock::Image { .. }
            }
        ));
    }

    #[test]
    fn coalesces_1000_interleaved_tool_call_updates_across_200_turns() {
        use agy_acp::{ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo, ToolKind};
        use serde_json::json;

        let mut acc = ReplayAccumulator::new();
        let mut turns_started = 0usize;
        for turn in 0..200 {
            if acc.push(SessionUpdate::UserMessageChunk {
                content: ContentBlock::text(format!("Prompt {turn}")),
            }) {
                turns_started += 1;
            }

            // Regular Execute tool call (title must survive non-empty update on Command)
            let cmd_id = format!("cmd-{turn}");
            acc.push(SessionUpdate::ToolCall(ToolCallInfo {
                tool_call_id: cmd_id.clone(),
                title: format!("cargo test #{turn}"),
                kind: Some(ToolKind::Execute),
                status: Some(ToolCallStatus::InProgress),
                content: Vec::new(),
                locations: Vec::new(),
                raw_input: Some(json!({ "command": format!("cargo test #{turn}") })),
                raw_output: None,
                extra: Default::default(),
            }));

            // Subagent swarm call (its ToolCallUpdate must stay distinct from ToolCall, but multiple updates coalesce to 1)
            let sw_id = format!("sw-{turn}");
            acc.push(SessionUpdate::ToolCall(ToolCallInfo {
                tool_call_id: sw_id.clone(),
                title: "swarm".to_string(),
                kind: None,
                status: Some(ToolCallStatus::InProgress),
                content: Vec::new(),
                locations: Vec::new(),
                raw_input: Some(json!({ "action": "add", "name": "worker", "tasks": ["a", "b"] })),
                raw_output: None,
                extra: Default::default(),
            }));

            // Emit 5 interleaved updates per turn (1000 updates total across 200 turns)
            for step in 0..3 {
                acc.push(SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                    tool_call_id: cmd_id.clone(),
                    title: Some(format!("step {step}")),
                    kind: None,
                    status: Some(if step == 2 {
                        ToolCallStatus::Completed
                    } else {
                        ToolCallStatus::InProgress
                    }),
                    content: Some(vec![ToolCallContent::Content {
                        content: ContentBlock::text(format!("out-{turn}-{step}")),
                    }]),
                    locations: None,
                    raw_input: None,
                    raw_output: Some(json!({ "exitCode": if step == 2 { 0 } else { 1 } })),
                    extra: Default::default(),
                }));
            }
            for step in 0..2 {
                acc.push(SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                    tool_call_id: sw_id.clone(),
                    title: None,
                    kind: None,
                    status: Some(if step == 1 {
                        ToolCallStatus::Completed
                    } else {
                        ToolCallStatus::InProgress
                    }),
                    content: Some(vec![ToolCallContent::Content {
                        content: ContentBlock::text(format!("sw-out-{turn}-{step}")),
                    }]),
                    locations: None,
                    raw_input: None,
                    raw_output: None,
                    extra: Default::default(),
                }));
            }

            acc.push(SessionUpdate::AgentMessageChunk {
                content: ContentBlock::text(format!("Reply {turn}")),
            });
        }

        assert_eq!(turns_started, 200);
        let updates = acc.take_updates();
        // Per turn: User(1) + ToolCall(cmd, 1) + ToolCall(sw, 1) + coalesced ToolCallUpdate(sw, 1) + Agent(1) = 5
        assert_eq!(updates.len(), 200 * 5);

        let turns = split_replay_into_turns(updates);
        assert_eq!(turns.len(), 200);

        // Verify Turn 199 retained final command status/output AND original Execute title
        let SessionUpdate::ToolCall(cmd_info) = &turns[199][1] else {
            panic!("expected coalesced ToolCall");
        };
        assert_eq!(cmd_info.title, "cargo test #199");
        assert_eq!(cmd_info.status, Some(ToolCallStatus::Completed));
        assert_eq!(cmd_info.raw_output, Some(json!({ "exitCode": 0 })));

        // Verify swarm updates coalesced into 1 update with final status
        let SessionUpdate::ToolCallUpdate(sw_upd) = &turns[199][3] else {
            panic!("expected coalesced ToolCallUpdate for swarm");
        };
        assert_eq!(sw_upd.status, Some(ToolCallStatus::Completed));

        let (archived, visible) = partition_replay_turns(turns, 10);
        assert_eq!(archived.len(), 190);
        assert_eq!(visible.len(), 10);
    }

    #[test]
    fn coalesce_replay_update_collapses_repeated_updates_in_vec() {
        use agy_acp::{ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo, ToolKind};

        let mut buf = Vec::new();
        coalesce_replay_update(
            &mut buf,
            SessionUpdate::ToolCall(ToolCallInfo {
                tool_call_id: "t1".into(),
                title: "Read a.rs".into(),
                kind: Some(ToolKind::Read),
                status: Some(ToolCallStatus::InProgress),
                content: Vec::new(),
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                extra: Default::default(),
            }),
        );
        for i in 0..50 {
            coalesce_replay_update(
                &mut buf,
                SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
                    tool_call_id: "t1".into(),
                    title: None,
                    kind: None,
                    status: Some(if i == 49 {
                        ToolCallStatus::Completed
                    } else {
                        ToolCallStatus::InProgress
                    }),
                    content: Some(vec![ToolCallContent::Content {
                        content: ContentBlock::text(format!("chunk {i}")),
                    }]),
                    locations: None,
                    raw_input: None,
                    raw_output: None,
                    extra: Default::default(),
                }),
            );
        }
        assert_eq!(buf.len(), 1);
        let SessionUpdate::ToolCall(info) = &buf[0] else {
            panic!("expected ToolCall");
        };
        assert_eq!(info.status, Some(ToolCallStatus::Completed));
    }

    #[test]
    fn push_compacted_coalesces_live_tool_updates_in_place() {
        use agy_acp::{ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo, ToolKind};

        let mut acc = ReplayAccumulator::new();
        acc.push_compacted(SessionUpdate::ToolCall(ToolCallInfo {
            tool_call_id: "live-1".into(),
            title: "Run tests".into(),
            kind: Some(ToolKind::Execute),
            status: Some(ToolCallStatus::InProgress),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        }));
        acc.push_compacted(SessionUpdate::ToolCallUpdate(ToolCallUpdateInfo {
            tool_call_id: "live-1".into(),
            title: None,
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Some(vec![ToolCallContent::Content {
                content: ContentBlock::text("ok"),
            }]),
            locations: None,
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        }));

        let updates = acc.take_updates();
        assert_eq!(updates.len(), 1);
        let SessionUpdate::ToolCall(info) = &updates[0] else {
            panic!("expected coalesced ToolCall");
        };
        assert_eq!(info.status, Some(ToolCallStatus::Completed));
        assert_eq!(info.content.len(), 1);
    }
}
