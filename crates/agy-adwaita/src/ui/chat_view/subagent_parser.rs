use agy_acp::{
    PlanEntry, PlanEntryStatus, ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo,
    ToolKind,
};

use crate::i18n;
use crate::state::{SubagentItem, SubagentStatus, TodoItem, TodoStatus, truncate_chars};

#[derive(Clone)]
pub(super) enum SubagentToolRole {
    Spawn {
        spawned_ids: Vec<String>,
        is_swarm: bool,
    },
    SwarmStatus,
    SwarmKill,
    SwarmModel,
    SwarmTitle,
}

pub(super) enum ParsedSubagentAction {
    Spawn {
        items: Vec<SubagentItem>,
        is_swarm: bool,
    },
    SwarmStatus,
    SwarmKill {
        names: Vec<String>,
    },
    SwarmModel {
        name: Option<String>,
        model: String,
    },
    SwarmTitle {
        title: String,
    },
}

pub fn extract_todos_from_plan(entries: &[PlanEntry]) -> Vec<TodoItem> {
    entries
        .iter()
        .map(|e| TodoItem {
            title: e.content.clone(),
            status: match &e.status {
                PlanEntryStatus::Completed => TodoStatus::Done,
                PlanEntryStatus::InProgress => TodoStatus::InProgress,
                PlanEntryStatus::Pending => TodoStatus::Pending,
                PlanEntryStatus::Other(s) => TodoStatus::from_str_value(s),
            },
        })
        .collect()
}

pub fn extract_todos_from_tool_call(
    title: &str,
    raw_input: Option<&serde_json::Value>,
) -> Option<Vec<TodoItem>> {
    let lower = title.to_ascii_lowercase();
    let raw = raw_input?;
    let arr = raw
        .get("steps")
        .or_else(|| raw.get("todos"))
        .or_else(|| raw.get("entries"))
        .and_then(|v| v.as_array())?;

    let title_matches = lower.contains("update_steps")
        || lower.contains("todo")
        || lower.contains("checklist")
        || lower.contains("plan");
    if !title_matches && raw.get("steps").is_none() && raw.get("todos").is_none() {
        return None;
    }

    let items: Vec<TodoItem> = arr
        .iter()
        .filter_map(|v| {
            let text = v
                .get("title")
                .or_else(|| v.get("content"))
                .or_else(|| v.get("task"))
                .and_then(|s| s.as_str())?
                .trim();
            if text.is_empty() {
                return None;
            }
            let status = v
                .get("status")
                .and_then(|s| s.as_str())
                .map(TodoStatus::from_str_value)
                .unwrap_or(TodoStatus::Pending);
            Some(TodoItem {
                title: text.to_string(),
                status,
            })
        })
        .collect();

    if items.is_empty() { None } else { Some(items) }
}

fn is_swarm_tool(title: &str, raw_input: Option<&serde_json::Value>) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    if lower == "swarm" || lower.starts_with("swarm:") || lower.starts_with("swarm ") {
        return true;
    }
    if let Some(raw) = raw_input {
        let action = raw.get("action").and_then(|v| v.as_str());
        if matches!(
            action,
            Some("add" | "status" | "kill" | "model" | "title" | "models")
        ) && (raw.get("brief").is_some()
            || raw.get("name").is_some()
            || raw.get("tasks").is_some()
            || raw.get("title").is_some()
            || lower.contains("swarm"))
        {
            return true;
        }
    }
    false
}

pub fn is_subagent_tool_call(title: &str, raw_input: Option<&serde_json::Value>) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    if lower == "invoke_subagent"
        || lower.starts_with("invoke_subagent:")
        || lower.starts_with("invoke_subagent ")
        || lower == "spawn_agent"
        || lower.starts_with("spawn_agent:")
        || lower == "subagent"
        || lower.starts_with("subagent:")
        || lower == "agent"
        || lower == "task"
        || lower.starts_with("agent:")
        || lower.starts_with("task:")
        || is_swarm_tool(title, raw_input)
    {
        return true;
    }
    if let Some(raw) = raw_input {
        if raw.get("TypeName").is_some() && raw.get("Prompt").is_some() {
            return true;
        }
        if raw.get("subagent_type").is_some() {
            return true;
        }
    }
    false
}

fn json_str_field(
    obj: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<String> {
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

pub(super) fn parse_subagent_tool_call(
    info: &ToolCallInfo,
    parent_session_id: &str,
    replaying: bool,
) -> Option<ParsedSubagentAction> {
    if matches!(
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
    ) {
        return None;
    }
    if !is_subagent_tool_call(&info.title, info.raw_input.as_ref()) {
        return None;
    }

    let raw = info.raw_input.as_ref();
    let obj = raw.and_then(|v| v.as_object());
    let swarm = is_swarm_tool(&info.title, raw);

    if swarm {
        let action = obj
            .and_then(|o| o.get("action").and_then(|v| v.as_str()))
            .unwrap_or("add");
        match action {
            "status" | "models" => return Some(ParsedSubagentAction::SwarmStatus),
            "kill" => {
                let mut names = Vec::new();
                if let Some(o) = obj {
                    if let Some(n) = json_str_field(o, &["name", "worker"]) {
                        names.push(n);
                    }
                    if let Some(arr) = o.get("names").and_then(|v| v.as_array()) {
                        for v in arr {
                            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                                names.push(s.to_string());
                            }
                        }
                    }
                }
                return Some(ParsedSubagentAction::SwarmKill { names });
            }
            "model" => {
                let model = obj
                    .and_then(|o| json_str_field(o, &["model", "Model"]))
                    .unwrap_or_default();
                let name = obj.and_then(|o| json_str_field(o, &["name", "worker"]));
                return Some(ParsedSubagentAction::SwarmModel { name, model });
            }
            "title" => {
                let title = obj
                    .and_then(|o| json_str_field(o, &["title", "Title"]))
                    .unwrap_or_default();
                return Some(ParsedSubagentAction::SwarmTitle { title });
            }
            _ => {}
        }
    }

    let type_name =
        obj.and_then(|o| json_str_field(o, &["TypeName", "type_name", "subagent_type"]));
    let base_name = obj
        .and_then(|o| json_str_field(o, &["name", "Role", "role", "description"]))
        .or_else(|| type_name.clone())
        .unwrap_or_else(|| truncate_chars(&info.title, 48));
    let model = obj.and_then(|o| json_str_field(o, &["Model", "model"]));
    let prompt_preview =
        obj.and_then(|o| json_str_field(o, &["Prompt", "prompt", "brief", "task"]));
    let child_session_id =
        extract_conversation_id(info.raw_output.as_ref(), &info.content, &info.extra);
    let output_preview = collect_tool_output_text(info.raw_output.as_ref(), &info.content);

    let status = resolve_spawn_status(
        info.status.as_ref(),
        info.raw_output.as_ref(),
        &info.content,
        swarm,
        replaying,
    );

    if swarm {
        let tasks: Vec<String> = obj
            .and_then(|o| o.get("tasks").and_then(|v| v.as_array()))
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        if !tasks.is_empty() {
            let items = tasks
                .into_iter()
                .enumerate()
                .map(|(idx, task)| {
                    let worker_name = format!("{base_name}-{}", idx + 1);
                    let combined_prompt = match &prompt_preview {
                        Some(b) if !b.is_empty() => format!("{task} — {b}"),
                        _ => task,
                    };
                    SubagentItem {
                        tool_call_id: format!("{}:{}", info.tool_call_id, idx + 1),
                        child_session_id: None,
                        parent_session_id: parent_session_id.to_string(),
                        role: worker_name.clone(),
                        roster_name: Some(worker_name),
                        type_name: type_name.clone(),
                        model: model.clone(),
                        prompt_preview: Some(combined_prompt),
                        output_preview: output_preview.clone(),
                        is_swarm: true,
                        status,
                    }
                })
                .collect();
            return Some(ParsedSubagentAction::Spawn {
                items,
                is_swarm: true,
            });
        }

        let n = obj
            .and_then(|o| o.get("n").and_then(|v| v.as_u64()))
            .unwrap_or(1)
            .clamp(1, 32);
        if n > 1 {
            let items = (1..=n)
                .map(|idx| {
                    let worker_name = format!("{base_name}-{idx}");
                    SubagentItem {
                        tool_call_id: format!("{}:{idx}", info.tool_call_id),
                        child_session_id: None,
                        parent_session_id: parent_session_id.to_string(),
                        role: worker_name.clone(),
                        roster_name: Some(worker_name),
                        type_name: type_name.clone(),
                        model: model.clone(),
                        prompt_preview: prompt_preview.clone(),
                        output_preview: output_preview.clone(),
                        is_swarm: true,
                        status,
                    }
                })
                .collect();
            return Some(ParsedSubagentAction::Spawn {
                items,
                is_swarm: true,
            });
        }
    }

    let roster_name = if swarm {
        obj.and_then(|o| json_str_field(o, &["name", "worker"]))
            .or_else(|| Some(base_name.clone()))
    } else {
        obj.and_then(|o| json_str_field(o, &["name", "Role", "role"]))
    };

    Some(ParsedSubagentAction::Spawn {
        items: vec![SubagentItem {
            tool_call_id: info.tool_call_id.clone(),
            child_session_id,
            parent_session_id: parent_session_id.to_string(),
            role: base_name,
            roster_name,
            type_name,
            model,
            prompt_preview,
            output_preview,
            is_swarm: swarm,
            status,
        }],
        is_swarm: swarm,
    })
}

fn collect_tool_output_text(
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
) -> Option<String> {
    let mut parts = Vec::new();
    for item in content {
        if let ToolCallContent::Content { content } = item
            && let Some(t) = content.as_text()
        {
            let tr = t.trim();
            if !tr.is_empty() {
                parts.push(tr.to_string());
            }
        }
    }
    if parts.is_empty()
        && let Some(out) = raw_output
    {
        if let Some(s) = out.as_str() {
            let tr = s.trim();
            if !tr.is_empty() {
                parts.push(tr.to_string());
            }
        } else if let Some(s) = out
            .get("message")
            .or_else(|| out.get("output"))
            .or_else(|| out.get("summary"))
            .and_then(|v| v.as_str())
        {
            let tr = s.trim();
            if !tr.is_empty() {
                parts.push(tr.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn is_background_launch_output(
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    is_swarm: bool,
) -> Option<SubagentStatus> {
    if let Some(out) = raw_output {
        if let Some(st_str) = out.get("status").and_then(|v| v.as_str())
            && let Some(parsed) = SubagentStatus::from_status_str(st_str)
        {
            return Some(parsed);
        }
        if out.get("background").and_then(|v| v.as_bool()) == Some(true) {
            return Some(SubagentStatus::Running);
        }
    }

    let text = collect_tool_output_text(raw_output, content)?;
    let lower = text.to_ascii_lowercase();

    if lower.contains("killed") || lower.contains("terminated") {
        return Some(SubagentStatus::Killed);
    }
    if lower.contains("failed") || lower.contains("error:") {
        return Some(SubagentStatus::Failed);
    }
    if lower.contains("finished") || lower.contains("subagent completed") {
        return Some(SubagentStatus::Completed);
    }
    if lower.contains("waiting") || lower.contains("asleep") {
        return Some(SubagentStatus::Waiting);
    }
    if lower.contains("launched")
        || lower.contains("started in background")
        || lower.contains("running in background")
        || lower.contains("spawned")
        || lower.contains("added worker")
        || (lower.starts_with("started ") && !lower.contains("finished"))
    {
        return Some(SubagentStatus::Running);
    }

    if is_swarm {
        return Some(SubagentStatus::Running);
    }
    None
}

fn resolve_spawn_status(
    tool_status: Option<&ToolCallStatus>,
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    is_swarm: bool,
    replaying: bool,
) -> SubagentStatus {
    if replaying {
        return match tool_status {
            Some(ToolCallStatus::Failed) => SubagentStatus::Failed,
            _ => SubagentStatus::Completed,
        };
    }
    match tool_status {
        Some(ToolCallStatus::Failed) => SubagentStatus::Failed,
        Some(ToolCallStatus::Completed) => {
            if let Some(inferred) = is_background_launch_output(raw_output, content, is_swarm) {
                inferred
            } else if is_swarm {
                SubagentStatus::Running
            } else {
                SubagentStatus::Completed
            }
        }
        _ => SubagentStatus::Running,
    }
}

pub(super) fn apply_subagent_action(
    subagents: &mut Vec<SubagentItem>,
    swarm_title: &mut Option<String>,
    action: ParsedSubagentAction,
    info: &ToolCallInfo,
    replaying: bool,
) -> SubagentToolRole {
    match action {
        ParsedSubagentAction::Spawn { items, is_swarm } => {
            let mut spawned_ids = Vec::with_capacity(items.len());
            for item in items {
                spawned_ids.push(item.tool_call_id.clone());
                if let Some(existing) = subagents
                    .iter_mut()
                    .find(|s| s.tool_call_id == item.tool_call_id)
                {
                    *existing = item;
                } else {
                    subagents.push(item);
                }
            }
            SubagentToolRole::Spawn {
                spawned_ids,
                is_swarm,
            }
        }
        ParsedSubagentAction::SwarmKill { names } => {
            for sa in subagents.iter_mut() {
                let matches = names.is_empty()
                    || sa
                        .roster_name
                        .as_ref()
                        .is_some_and(|r| names.iter().any(|n| n == r));
                if matches && sa.is_swarm {
                    // In Swarm, coordinators call `swarm kill` after workers finish to clean up
                    // shared workspaces. Never downgrade an already-completed or replayed finished
                    // worker to `Killed`.
                    if replaying && !matches!(sa.status, SubagentStatus::Failed) {
                        sa.status = SubagentStatus::Completed;
                    } else if !matches!(sa.status, SubagentStatus::Completed | SubagentStatus::Failed)
                    {
                        sa.status = SubagentStatus::Killed;
                    }
                }
            }
            SubagentToolRole::SwarmKill
        }
        ParsedSubagentAction::SwarmModel { name, model } => {
            if !model.is_empty() {
                for sa in subagents.iter_mut() {
                    let matches = name
                        .as_ref()
                        .is_some_and(|n| sa.roster_name.as_deref() == Some(n.as_str()));
                    if matches || (name.is_none() && sa.is_swarm) {
                        sa.model = Some(model.clone());
                    }
                }
            }
            SubagentToolRole::SwarmModel
        }
        ParsedSubagentAction::SwarmTitle { title } => {
            if !title.is_empty() {
                *swarm_title = Some(title);
            }
            SubagentToolRole::SwarmTitle
        }
        ParsedSubagentAction::SwarmStatus => {
            apply_swarm_status_payload(
                subagents,
                swarm_title,
                info.raw_output.as_ref(),
                &info.content,
                replaying,
            );
            SubagentToolRole::SwarmStatus
        }
    }
}

pub(super) fn apply_subagent_update(
    subagents: &mut Vec<SubagentItem>,
    swarm_title: &mut Option<String>,
    role: &SubagentToolRole,
    upd: &ToolCallUpdateInfo,
    replaying: bool,
) {
    match role {
        SubagentToolRole::Spawn {
            spawned_ids,
            is_swarm,
        } => {
            let content_slice = upd.content.as_deref().unwrap_or(&[]);
            let new_cid =
                extract_conversation_id(upd.raw_output.as_ref(), content_slice, &upd.extra);
            let new_out = collect_tool_output_text(upd.raw_output.as_ref(), content_slice);
            let resolved_status = upd.status.as_ref().map(|st| {
                resolve_spawn_status(
                    Some(st),
                    upd.raw_output.as_ref(),
                    content_slice,
                    *is_swarm,
                    replaying,
                )
            });

            for sa in subagents.iter_mut() {
                if !spawned_ids.iter().any(|id| id == &sa.tool_call_id) {
                    continue;
                }
                if let Some(st) = resolved_status {
                    sa.status = st;
                }
                if sa.child_session_id.is_none() {
                    if spawned_ids.len() == 1 {
                        sa.child_session_id = new_cid.clone();
                    } else if let (Some(roster), Some(text)) = (&sa.roster_name, &new_out) {
                        for line in text.lines() {
                            if line_matches_worker_key(line, roster.as_str())
                                && let Some(cid) = find_conversation_id_in_text(line)
                            {
                                sa.child_session_id = Some(cid);
                                break;
                            }
                        }
                    }
                }
                if let Some(out) = &new_out {
                    sa.output_preview = Some(out.clone());
                }
            }
        }
        SubagentToolRole::SwarmStatus => {
            let content_slice = upd.content.as_deref().unwrap_or(&[]);
            apply_swarm_status_payload(
                subagents,
                swarm_title,
                upd.raw_output.as_ref(),
                content_slice,
                replaying,
            );
        }
        SubagentToolRole::SwarmKill
        | SubagentToolRole::SwarmModel
        | SubagentToolRole::SwarmTitle => {}
    }
}

fn apply_swarm_status_payload(
    subagents: &mut Vec<SubagentItem>,
    swarm_title: &mut Option<String>,
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    replaying: bool,
) {
    if let Some(out) = raw_output {
        if let Some(t) = out.get("title").and_then(|v| v.as_str()).map(str::trim)
            && !t.is_empty()
        {
            *swarm_title = Some(t.to_string());
        }
        if let Some(workers) = out
            .get("workers")
            .or_else(|| out.get("members"))
            .and_then(|v| v.as_array())
        {
            for w in workers {
                let Some(name) = w.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                if let Some(sa) = subagents
                    .iter_mut()
                    .find(|s| s.roster_name.as_deref() == Some(name) || s.role == name)
                {
                    if let Some(st_str) = w
                        .get("status")
                        .or_else(|| w.get("state"))
                        .and_then(|v| v.as_str())
                        && let Some(mut st) = SubagentStatus::from_status_str(st_str)
                    {
                        if replaying && (st.is_active() || matches!(st, SubagentStatus::Killed)) {
                            st = SubagentStatus::Completed;
                        }
                        if matches!(st, SubagentStatus::Killed)
                            && matches!(sa.status, SubagentStatus::Completed)
                        {
                            continue;
                        }
                        sa.status = st;
                    }
                    if let Some(cid) = w
                        .get("conversationId")
                        .or_else(|| w.get("conversation_id"))
                        .and_then(|v| v.as_str())
                    {
                        sa.child_session_id = Some(cid.to_string());
                    }
                }
            }
        }
    }

    if let Some(text) = collect_tool_output_text(raw_output, content) {
        for line in text.lines() {
            let lower = line.to_ascii_lowercase();
            for sa in subagents.iter_mut() {
                let key = sa.roster_name.as_deref().unwrap_or(sa.role.as_str());
                if !line_matches_worker_key(line, key) {
                    continue;
                }
                if let Some(cid) = find_conversation_id_in_text(line) {
                    sa.child_session_id = Some(cid);
                }
                let next = if lower.contains("killed") {
                    Some(SubagentStatus::Killed)
                } else if lower.contains("failed") || lower.contains("error") {
                    Some(SubagentStatus::Failed)
                } else if lower.contains("working") || lower.contains("running") {
                    Some(SubagentStatus::Running)
                } else if lower.contains("waiting") || lower.contains("asleep") {
                    Some(SubagentStatus::Waiting)
                } else if lower.contains("stopped")
                    || lower.contains("completed")
                    || lower.contains("done")
                {
                    Some(SubagentStatus::Completed)
                } else {
                    None
                };
                if let Some(mut st) = next {
                    if replaying && (st.is_active() || matches!(st, SubagentStatus::Killed)) {
                        st = SubagentStatus::Completed;
                    }
                    if matches!(st, SubagentStatus::Killed)
                        && matches!(sa.status, SubagentStatus::Completed)
                    {
                        continue;
                    }
                    sa.status = st;
                }
            }
        }
    }
}

pub(super) fn extract_subagent_message(
    title: &str,
    raw_input: Option<&serde_json::Value>,
) -> Option<(String, String)> {
    let lower = title.trim().to_ascii_lowercase();
    if !lower.contains("send_message") {
        return None;
    }
    let obj = raw_input?.as_object()?;
    let recipient = json_str_field(obj, &["Recipient", "recipient", "to"])?;
    let msg = json_str_field(obj, &["Message", "message", "body"])
        .unwrap_or_else(|| i18n::t("chat.swarm.message_fallback").to_string());
    Some((recipient, truncate_chars(&msg, 48)))
}

fn is_worker_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

fn line_matches_worker_key(line: &str, key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let check_left = key.chars().next().is_some_and(is_worker_ident_char);
    let check_right = key.chars().next_back().is_some_and(is_worker_ident_char);
    for (idx, _) in line.match_indices(key) {
        let left_ok = !check_left
            || line[..idx]
                .chars()
                .next_back()
                .is_none_or(|c| !is_worker_ident_char(c));
        let end = idx + key.len();
        let right_ok = !check_right
            || line[end..]
                .chars()
                .next()
                .is_none_or(|c| !is_worker_ident_char(c));
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

pub fn extract_conversation_id(
    raw_output: Option<&serde_json::Value>,
    content: &[ToolCallContent],
    extra: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    const PTRS: &[&str] = &[
        "/conversationId",
        "/conversation_id",
        "/sessionId",
        "/session_id",
        "/childSessionId",
        "/child_session_id",
        "/subagentConversationId",
        "/subagent_conversation_id",
        "/worker/conversationId",
        "/result/conversationId",
        "/_meta/conversationId",
        "/_meta/sessionId",
        "/_meta/antigravity/conversationId",
    ];

    if let Some(out) = raw_output {
        for ptr in PTRS {
            if let Some(s) = out.pointer(ptr).and_then(|v| v.as_str()) {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
        if let Some(s) = out.as_str()
            && let Some(id) = find_conversation_id_in_text(s)
        {
            return Some(id);
        }
    }

    let extra_val = serde_json::Value::Object(extra.clone());
    for ptr in PTRS {
        if let Some(s) = extra_val.pointer(ptr).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }

    for item in content {
        if let ToolCallContent::Content { content } = item
            && let Some(t) = content.as_text()
            && let Some(id) = find_conversation_id_in_text(t)
        {
            return Some(id);
        }
    }
    None
}

fn find_conversation_id_in_text(text: &str) -> Option<String> {
    if let Some(pos) = text.find("conversation://") {
        let rest = &text[pos + "conversation://".len()..];
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if id.len() >= 8 {
            return Some(id);
        }
    }
    // Look for a standard UUID (8-4-4-4-12 hex)
    let bytes = text.as_bytes();
    if bytes.len() >= 36 {
        for i in 0..=bytes.len() - 36 {
            let slice = &bytes[i..i + 36];
            if slice[8] == b'-'
                && slice[13] == b'-'
                && slice[18] == b'-'
                && slice[23] == b'-'
                && slice
                    .iter()
                    .enumerate()
                    .all(|(idx, b)| matches!(idx, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
            {
                return Some(String::from_utf8_lossy(slice).into_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use agy_acp::{ContentBlock, ToolCallContent, ToolCallInfo, ToolCallStatus, ToolCallUpdateInfo};
    use serde_json::{Map, json};

    use super::{
        ParsedSubagentAction, SubagentToolRole, apply_subagent_action, apply_subagent_update,
        extract_conversation_id, extract_todos_from_tool_call, is_subagent_tool_call,
        parse_subagent_tool_call,
    };
    use crate::state::{SubagentItem, SubagentStatus, TodoStatus};

    #[test]
    fn extracts_todos_from_update_steps_tool_call() {
        let raw = json!({
            "steps": [
                { "title": "Parse git repo", "status": "done" },
                { "title": "Build UI", "status": "in_progress" },
                { "title": "Run tests", "status": "pending" }
            ]
        });
        let todos = extract_todos_from_tool_call("update_steps", Some(&raw)).unwrap();
        assert_eq!(todos.len(), 3);
        assert_eq!(todos[0].status, TodoStatus::Done);
        assert_eq!(todos[1].status, TodoStatus::InProgress);
        assert_eq!(todos[2].status, TodoStatus::Pending);
    }

    #[test]
    fn detects_subagent_calls_and_extracts_conversation_id() {
        let raw_in = json!({
            "TypeName": "research",
            "Role": "Codebase Researcher",
            "Prompt": "Find all ACP handlers"
        });
        assert!(is_subagent_tool_call("invoke_subagent", Some(&raw_in)));
        assert!(is_subagent_tool_call("Agent", None));
        assert!(is_subagent_tool_call("Task", None));

        let raw_out = json!({
            "conversationId": "62710d0a-e432-4516-90af-e22c4f2a8939"
        });
        let id = extract_conversation_id(Some(&raw_out), &[], &Map::new());
        assert_eq!(
            id.as_deref(),
            Some("62710d0a-e432-4516-90af-e22c4f2a8939")
        );

        let text_out = json!(
            "Started subagent [research](conversation://11111111-2222-3333-4444-555555555555)"
        );
        let id2 = extract_conversation_id(Some(&text_out), &[], &Map::new());
        assert_eq!(
            id2.as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
    }

    #[test]
    fn keeps_background_subagent_and_swarm_workers_running_until_status_or_kill() {
        let mut subagents: Vec<SubagentItem> = Vec::new();
        let mut swarm_title: Option<String> = None;

        // 1. Swarm sharded `tasks` spawn -> creates worker-1 and worker-2, both Running
        let add_info = ToolCallInfo {
            tool_call_id: "tc-swarm-add".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Content {
                content: ContentBlock::text("Added workers worker-1, worker-2"),
            }],
            locations: Vec::new(),
            raw_input: Some(json!({
                "action": "add",
                "name": "worker",
                "brief": "Audit modules",
                "tasks": ["crates/agy-acp", "crates/agy-adwaita"]
            })),
            raw_output: None,
            extra: Map::new(),
        };
        let action = parse_subagent_tool_call(&add_info, "parent-1", false).unwrap();
        assert!(matches!(
            action,
            ParsedSubagentAction::Spawn { is_swarm: true, .. }
        ));
        apply_subagent_action(&mut subagents, &mut swarm_title, action, &add_info, false);
        assert_eq!(subagents.len(), 2);
        assert_eq!(subagents[0].roster_name.as_deref(), Some("worker-1"));
        assert_eq!(subagents[1].roster_name.as_deref(), Some("worker-2"));
        assert_eq!(subagents[0].status, SubagentStatus::Running);
        assert_eq!(subagents[1].status, SubagentStatus::Running);

        // 2. Swarm status update transitions worker-1 to Waiting and worker-2 to Completed
        let status_info = ToolCallInfo {
            tool_call_id: "tc-swarm-status".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::InProgress),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "action": "status" })),
            raw_output: None,
            extra: Map::new(),
        };
        let status_action = parse_subagent_tool_call(&status_info, "parent-1", false).unwrap();
        let role = apply_subagent_action(
            &mut subagents,
            &mut swarm_title,
            status_action,
            &status_info,
            false,
        );
        let status_upd = ToolCallUpdateInfo {
            tool_call_id: "tc-swarm-status".into(),
            title: None,
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Some(vec![ToolCallContent::Content {
                content: ContentBlock::text("- worker-1: waiting\n- worker-2: completed"),
            }]),
            locations: None,
            raw_input: None,
            raw_output: None,
            extra: Map::new(),
        };
        apply_subagent_update(&mut subagents, &mut swarm_title, &role, &status_upd, false);
        assert_eq!(subagents[0].status, SubagentStatus::Waiting);
        assert_eq!(subagents[1].status, SubagentStatus::Completed);

        // 3. Swarm kill transitions worker-1 to Killed
        let kill_info = ToolCallInfo {
            tool_call_id: "tc-swarm-kill".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "action": "kill", "name": "worker-1" })),
            raw_output: None,
            extra: Map::new(),
        };
        let kill_action = parse_subagent_tool_call(&kill_info, "parent-1", false).unwrap();
        apply_subagent_action(
            &mut subagents,
            &mut swarm_title,
            kill_action,
            &kill_info,
            false,
        );
        assert_eq!(subagents[0].status, SubagentStatus::Killed);

        // 4. Background invoke_subagent ack keeps Running
        let bg_info = ToolCallInfo {
            tool_call_id: "tc-bg-sub".into(),
            title: "invoke_subagent".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: vec![ToolCallContent::Content {
                content: ContentBlock::text(
                    "Started in background: conversation://aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
                ),
            }],
            locations: Vec::new(),
            raw_input: Some(json!({
                "TypeName": "research",
                "Role": "Background Scout",
                "Prompt": "Scan repo"
            })),
            raw_output: None,
            extra: Map::new(),
        };
        let bg_action = parse_subagent_tool_call(&bg_info, "parent-1", false).unwrap();
        apply_subagent_action(&mut subagents, &mut swarm_title, bg_action, &bg_info, false);
        assert_eq!(subagents.len(), 3);
        assert_eq!(subagents[2].status, SubagentStatus::Running);
        assert_eq!(
            subagents[2].child_session_id.as_deref(),
            Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
    }

    #[test]
    fn ignores_shell_and_search_commands_mentioning_subagent_or_swarm() {
        let rg_exec = ToolCallInfo {
            tool_call_id: "tc-rg".into(),
            title: r#"rg -n "swarm|subagent|invoke_subagent" crates/"#.into(),
            kind: Some(agy_acp::ToolKind::Execute),
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "command": r#"rg -n "swarm|subagent" crates/"# })),
            raw_output: None,
            extra: Map::new(),
        };
        assert!(parse_subagent_tool_call(&rg_exec, "parent-1", false).is_none());

        let rg_none_kind = ToolCallInfo {
            kind: None,
            ..rg_exec
        };
        assert!(parse_subagent_tool_call(&rg_none_kind, "parent-1", false).is_none());
    }

    #[test]
    fn replayed_swarm_kill_cleanup_preserves_completed_status() {
        let mut subagents: Vec<SubagentItem> = Vec::new();
        let mut swarm_title: Option<String> = None;

        let add_info = ToolCallInfo {
            tool_call_id: "tc-replay-add".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({
                "action": "add",
                "name": "task-cards",
                "brief": "Build inline task cards"
            })),
            raw_output: None,
            extra: Map::new(),
        };
        let add_action = parse_subagent_tool_call(&add_info, "parent-1", true).unwrap();
        apply_subagent_action(&mut subagents, &mut swarm_title, add_action, &add_info, true);
        assert_eq!(subagents.len(), 1);
        assert_eq!(subagents[0].status, SubagentStatus::Completed);

        let kill_info = ToolCallInfo {
            tool_call_id: "tc-replay-kill".into(),
            title: "swarm".into(),
            kind: None,
            status: Some(ToolCallStatus::Completed),
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: Some(json!({ "action": "kill", "name": "task-cards" })),
            raw_output: None,
            extra: Map::new(),
        };
        let kill_action = parse_subagent_tool_call(&kill_info, "parent-1", true).unwrap();
        apply_subagent_action(&mut subagents, &mut swarm_title, kill_action, &kill_info, true);
        assert_eq!(subagents[0].status, SubagentStatus::Completed);
    }

    #[test]
    fn worker_roster_matching_respects_boundaries_for_numbered_names() {
        let mut subagents = vec![
            SubagentItem {
                tool_call_id: "tc-1".into(),
                parent_session_id: "parent".into(),
                child_session_id: None,
                role: "worker-1".into(),
                roster_name: Some("worker-1".into()),
                type_name: None,
                model: None,
                prompt_preview: None,
                output_preview: None,
                is_swarm: true,
                status: SubagentStatus::Running,
            },
            SubagentItem {
                tool_call_id: "tc-10".into(),
                parent_session_id: "parent".into(),
                child_session_id: None,
                role: "worker-10".into(),
                roster_name: Some("worker-10".into()),
                type_name: None,
                model: None,
                prompt_preview: None,
                output_preview: None,
                is_swarm: true,
                status: SubagentStatus::Running,
            },
        ];
        let mut swarm_title = None;

        // Spawn update mentioning only worker-10 must NOT assign worker-10's cid to worker-1
        let spawn_upd = ToolCallUpdateInfo {
            tool_call_id: "tc-spawn".into(),
            title: None,
            kind: None,
            status: None,
            content: None,
            locations: None,
            raw_input: None,
            raw_output: Some(json!({
                "output": "worker-10: conversationId=11111111-1111-1111-1111-111111111111"
            })),
            extra: Map::new(),
        };
        let role = SubagentToolRole::Spawn {
            spawned_ids: vec!["tc-1".into(), "tc-10".into()],
            is_swarm: true,
        };
        apply_subagent_update(&mut subagents, &mut swarm_title, &role, &spawn_upd, false);
        assert_eq!(subagents[0].child_session_id, None);
        assert_eq!(
            subagents[1].child_session_id.as_deref(),
            Some("11111111-1111-1111-1111-111111111111")
        );

        // SwarmStatus text mentioning only worker-10 failed must NOT mark worker-1 failed
        let status_upd = ToolCallUpdateInfo {
            tool_call_id: "tc-status".into(),
            title: None,
            kind: None,
            status: None,
            content: None,
            locations: None,
            raw_input: None,
            raw_output: Some(json!({
                "output": "worker-10: failed\n@worker-1: completed (conversationId=22222222-2222-2222-2222-222222222222)"
            })),
            extra: Map::new(),
        };
        apply_subagent_update(
            &mut subagents,
            &mut swarm_title,
            &SubagentToolRole::SwarmStatus,
            &status_upd,
            false,
        );
        assert_eq!(subagents[0].status, SubagentStatus::Completed);
        assert_eq!(
            subagents[0].child_session_id.as_deref(),
            Some("22222222-2222-2222-2222-222222222222")
        );
        assert_eq!(subagents[1].status, SubagentStatus::Failed);
    }
}
