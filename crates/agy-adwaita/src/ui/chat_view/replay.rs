use agy_acp::{ContentBlock, SessionUpdate};

/// Maximum number of most-recent turns rendered immediately when opening a large historical chat.
/// Older turns stay archived and load automatically when scrolling to the top (or via the banner
/// button), so massive sessions open in milliseconds without OOM or UI stalls.
pub(super) const REPLAY_INITIAL_VISIBLE_TURNS: usize = 10;

/// Number of archived turns prepended per scroll-up / button batch.
pub(super) const REPLAY_LOAD_OLDER_BATCH: usize = 15;

/// Appends a replayed `SessionUpdate` into `buf`, coalescing consecutive plain-text chunks and
/// deduplicating back-to-back `Plan` snapshots while dropping non-rendered session metadata.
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

    use super::{coalesce_replay_update, partition_replay_turns, split_replay_into_turns};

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
}
