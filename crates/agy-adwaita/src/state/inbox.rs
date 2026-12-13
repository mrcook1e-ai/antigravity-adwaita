use std::collections::{HashMap, HashSet};

use crate::i18n;

use super::session::{SessionStatus, SessionSummaryItem};
use super::util::folder_display_name;

/// Kind of attention item shown in the sidebar Inbox (ordered by priority).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InboxKind {
    AwaitingPermission,
    Error,
    Done,
}

impl InboxKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::AwaitingPermission => i18n::t("common.inbox.awaiting_permission"),
            Self::Error => i18n::t("common.inbox.error"),
            Self::Done => i18n::t("common.inbox.done"),
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::AwaitingPermission => "agy-help-circle-symbolic",
            Self::Error => "agy-alert-circle-symbolic",
            Self::Done => "agy-check-symbolic",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::AwaitingPermission => "inbox-kind-approval",
            Self::Error => "inbox-kind-error",
            Self::Done => "inbox-kind-done",
        }
    }

    /// Approvals cannot be dismissed — they resolve only when the user answers the card.
    pub fn is_dismissable(self) -> bool {
        !matches!(self, Self::AwaitingPermission)
    }
}

/// A single row of the sidebar Inbox (Mission Control attention list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxEntry {
    pub session_id: String,
    pub title: String,
    pub project_label: String,
    pub kind: InboxKind,
    pub time_label: Option<String>,
}

/// Returns the Inbox kind for a session, or `None` if it needs no attention.
/// The currently open session never appears in the Inbox (the user already sees it).
pub fn inbox_kind_for(item: &SessionSummaryItem, is_active: bool) -> Option<InboxKind> {
    if is_active {
        return None;
    }
    match item.status {
        SessionStatus::AwaitingPermission => Some(InboxKind::AwaitingPermission),
        _ if item.unread_error => Some(InboxKind::Error),
        _ if item.unread_done => Some(InboxKind::Done),
        _ => None,
    }
}

/// Builds Inbox entries sorted by priority (approvals → errors → done), then by recency order.
pub fn build_inbox_entries(
    sessions: &HashMap<String, SessionSummaryItem>,
    order: &[String],
    active_session_id: Option<&str>,
) -> Vec<InboxEntry> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut ordered: Vec<&SessionSummaryItem> = Vec::with_capacity(sessions.len());
    for sid in order {
        if let Some(item) = sessions.get(sid)
            && seen.insert(sid.as_str())
        {
            ordered.push(item);
        }
    }
    let mut rest: Vec<&SessionSummaryItem> = sessions
        .values()
        .filter(|it| !seen.contains(it.session_id.as_str()))
        .collect();
    rest.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    ordered.extend(rest);

    let mut entries: Vec<InboxEntry> = ordered
        .into_iter()
        .filter_map(|item| {
            let is_active = active_session_id == Some(item.session_id.as_str());
            let kind = inbox_kind_for(item, is_active)?;
            Some(InboxEntry {
                session_id: item.session_id.clone(),
                title: item.title.clone(),
                project_label: folder_display_name(&item.cwd),
                kind,
                time_label: item.relative_time_label(),
            })
        })
        .collect();
    entries.sort_by_key(|e| e.kind);
    entries
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::{InboxKind, SessionStatus, SessionSummaryItem, build_inbox_entries};

    #[test]
    fn inbox_prioritizes_approvals_errors_then_done_and_skips_active() {
        let mk = |id: &str| {
            let mut it = SessionSummaryItem::new(
                id.into(),
                PathBuf::from("/tmp/proj"),
                None,
                Vec::new(),
            );
            it.title = format!("chat {id}");
            it
        };
        let mut done = mk("done");
        done.unread_done = true;
        let mut err = mk("err");
        err.status = SessionStatus::Error;
        err.unread_error = true;
        let mut seen_err = mk("seen_err");
        seen_err.status = SessionStatus::Error; // already viewed -> not in inbox
        let mut perm = mk("perm");
        perm.status = SessionStatus::AwaitingPermission;
        let mut active_perm = mk("active");
        active_perm.status = SessionStatus::AwaitingPermission;
        let mut busy = mk("busy");
        busy.status = SessionStatus::Streaming;

        let mut map = HashMap::new();
        for it in [done, err, seen_err, perm, active_perm, busy] {
            map.insert(it.session_id.clone(), it);
        }
        let order: Vec<String> = ["done", "err", "seen_err", "perm", "active", "busy"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let entries = build_inbox_entries(&map, &order, Some("active"));
        let ids: Vec<&str> = entries.iter().map(|e| e.session_id.as_str()).collect();
        assert_eq!(ids, vec!["perm", "err", "done"]);
        assert_eq!(entries[0].kind, InboxKind::AwaitingPermission);
        assert!(!entries[0].kind.is_dismissable());
        assert_eq!(entries[1].kind, InboxKind::Error);
        assert_eq!(entries[2].kind, InboxKind::Done);
        assert_eq!(entries[2].project_label, "proj");

        // Nothing needs attention once the user opens everything
        let empty = build_inbox_entries(&HashMap::new(), &[], None);
        assert!(empty.is_empty());
    }
}
