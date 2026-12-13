//! Local Antigravity transcript (`transcript.jsonl`) and Swarm plan (`swarm/plan.json`) reader.
//! Implemented by the `swarm-transcripts` track.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n;
use crate::state::{TodoItem, TodoStatus, truncate_chars};

const MAX_TRANSCRIPT_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TRANSCRIPT_TOOL_RESULT_CHARS: usize = 16 * 1024;
const MAX_TRANSCRIPT_ENTRY_TEXT_BYTES: usize = 64 * 1024;
const MAX_TRANSCRIPT_ENTRIES: usize = 2000;
const TRANSCRIPT_DRAIN_SLOP: usize = 256;
const MAX_PENDING_SPAWNS: usize = 16;
const MAX_PENDING_SPAWN_GENERIC_STEPS: u8 = 16;
const MAX_UNWRAP_JSON_STR_BYTES: usize = 64 * 1024;
const MAX_SUMMARY_CACHE_ENTRIES: usize = 64;
const TRANSCRIPT_BUF_READER_BYTES: usize = 64 * 1024;
const MAX_ARGS_PREVIEW_SERIALIZE_BYTES: usize = 8 * 1024;

/// Returns `~/.gemini/antigravity-cli/brain` if `$HOME` is set.
pub fn brain_root_dir() -> Option<PathBuf> {
    let home = std::env::var("HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    Some(PathBuf::from(home).join(".gemini/antigravity-cli/brain"))
}

fn is_safe_conversation_id(conversation_id: &str) -> bool {
    let trimmed = conversation_id.trim();
    !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !trimmed.contains('\0')
}

/// Returns `~/.gemini/antigravity-cli/brain/<conversation_id>/.system_generated/logs/transcript.jsonl`.
#[cfg(test)]
pub fn transcript_path(conversation_id: &str) -> Option<PathBuf> {
    let root = brain_root_dir()?;
    transcript_path_in(&root, conversation_id)
}

pub fn transcript_path_in(base_dir: &Path, conversation_id: &str) -> Option<PathBuf> {
    if !is_safe_conversation_id(conversation_id) {
        return None;
    }
    Some(
        base_dir
            .join(conversation_id.trim())
            .join(".system_generated/logs/transcript.jsonl"),
    )
}

/// Returns `~/.gemini/antigravity-cli/brain/<conversation_id>/.system_generated/swarm/plan.json`.
#[cfg(test)]
pub fn swarm_plan_path(conversation_id: &str) -> Option<PathBuf> {
    let root = brain_root_dir()?;
    swarm_plan_path_in(&root, conversation_id)
}

pub fn swarm_plan_path_in(base_dir: &Path, conversation_id: &str) -> Option<PathBuf> {
    if !is_safe_conversation_id(conversation_id) {
        return None;
    }
    Some(
        base_dir
            .join(conversation_id.trim())
            .join(".system_generated/swarm/plan.json"),
    )
}

/// Goal block inside `.system_generated/swarm/plan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct SwarmGoal {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub line: String,
}

/// Stage / thread grouping inside `.system_generated/swarm/plan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct SwarmThread {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub tasks: Vec<String>,
}

/// Parsed `.system_generated/swarm/plan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct SwarmPlan {
    #[serde(default)]
    pub goal: Option<SwarmGoal>,
    #[serde(default)]
    pub tasks: HashMap<String, String>,
    #[serde(default)]
    pub threads: Vec<SwarmThread>,
}

pub fn parse_swarm_plan_str(raw: &str) -> Option<SwarmPlan> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    serde_json::from_str::<SwarmPlan>(trimmed).ok()
}

const MAX_SWARM_PLAN_CACHE_ENTRIES: usize = 32;

#[derive(Default)]
struct SwarmPlanCache {
    entries: HashMap<PathBuf, (u64, Option<u128>, Option<SwarmPlan>)>,
    order: VecDeque<PathBuf>,
}

fn swarm_plan_cache() -> &'static Mutex<SwarmPlanCache> {
    static CACHE: OnceLock<Mutex<SwarmPlanCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(SwarmPlanCache::default()))
}

pub fn load_swarm_plan(session_id: &str) -> Option<SwarmPlan> {
    let root = brain_root_dir()?;
    load_swarm_plan_in(&root, session_id)
}

pub fn load_swarm_plan_in(base_dir: &Path, session_id: &str) -> Option<SwarmPlan> {
    let path = swarm_plan_path_in(base_dir, session_id)?;
    let meta = std::fs::metadata(&path).ok()?;
    let file_len = meta.len();
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());

    if let Ok(mut guard) = swarm_plan_cache().lock()
        && let Some((cached_len, cached_mtime, cached_plan)) = guard.entries.get(&path)
        && *cached_len == file_len
        && *cached_mtime == modified_ns
    {
        let out = cached_plan.clone();
        if let Some(pos) = guard.order.iter().position(|p| p == &path) {
            guard.order.remove(pos);
        }
        guard.order.push_back(path);
        return out;
    }

    let raw = std::fs::read_to_string(&path).ok()?;
    let parsed = parse_swarm_plan_str(&raw);

    if let Ok(mut guard) = swarm_plan_cache().lock() {
        guard
            .entries
            .insert(path.clone(), (file_len, modified_ns, parsed.clone()));
        if let Some(pos) = guard.order.iter().position(|p| p == &path) {
            guard.order.remove(pos);
        }
        guard.order.push_back(path);
        while guard.order.len() > MAX_SWARM_PLAN_CACHE_ENTRIES {
            if let Some(oldest) = guard.order.pop_front() {
                guard.entries.remove(&oldest);
            }
        }
    }
    parsed
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEntryKind {
    UserMessage(String),
    Thinking(String),
    ToolCall {
        name: String,
        summary: String,
        args_preview: Option<String>,
    },
    ToolResult {
        preview: String,
        failed: bool,
    },
    AssistantMessage(String),
    StepsUpdate(Vec<TodoItem>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptEntry {
    pub step_index: u64,
    pub created_at: Option<String>,
    pub model: Option<String>,
    pub status: Option<String>,
    pub kind: TranscriptEntryKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedTranscript {
    pub entries: Vec<TranscriptEntry>,
    pub latest_steps: Vec<TodoItem>,
    pub current_activity: Option<String>,
    pub total_tool_calls: usize,
    pub model: Option<String>,
    pub byte_offset: u64,
    pub dropped_entries: usize,
    pub discovered_children: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingSpawn {
    target: String,
    turns_elapsed: u8,
    generic_seen: u8,
}

/// Compact metadata-only projection of a local `transcript.jsonl` used by Swarm cards,
/// corner docks, and the Agent panel without retaining full multi-megabyte entry logs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptSummary {
    pub latest_steps: Vec<TodoItem>,
    pub current_activity: Option<String>,
    pub total_tool_calls: usize,
    pub model: Option<String>,
    pub discovered_children: HashMap<String, String>,
    pub byte_offset: u64,
    last_file_len: u64,
    last_modified_ns: Option<u128>,
    pending_spawns: Vec<PendingSpawn>,
}

impl TranscriptSummary {
    pub fn live_activity_summary(&self, is_active: bool) -> Option<String> {
        format_activity_summary(
            &self.latest_steps,
            self.current_activity.as_deref(),
            self.total_tool_calls,
            is_active,
        )
    }
}

#[derive(Default)]
struct SummaryCache {
    entries: HashMap<PathBuf, Arc<TranscriptSummary>>,
    order: VecDeque<PathBuf>,
    path_locks: HashMap<PathBuf, Weak<Mutex<()>>>,
}

impl SummaryCache {
    fn touch(&mut self, path: &PathBuf) {
        if let Some(pos) = self.order.iter().position(|p| p == path) {
            self.order.remove(pos);
        }
        self.order.push_back(path.clone());
        while self.order.len() > MAX_SUMMARY_CACHE_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
                self.path_locks.remove(&oldest);
            }
        }
    }

    fn path_lock(&mut self, path: &Path) -> Arc<Mutex<()>> {
        if let Some(existing) = self.path_locks.get(path).and_then(Weak::upgrade) {
            return existing;
        }
        let lock = Arc::new(Mutex::new(()));
        self.path_locks
            .insert(path.to_path_buf(), Arc::downgrade(&lock));
        lock
    }
}

fn summary_cache() -> &'static Mutex<SummaryCache> {
    static CACHE: OnceLock<Mutex<SummaryCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(SummaryCache::default()))
}

fn format_activity_summary(
    latest_steps: &[TodoItem],
    current_activity: Option<&str>,
    total_tool_calls: usize,
    is_active: bool,
) -> Option<String> {
    let mut parts = Vec::new();
    if !latest_steps.is_empty() {
        let done = latest_steps
            .iter()
            .filter(|s| matches!(s.status, TodoStatus::Done))
            .count();
        let total = latest_steps.len();
        let done_s = done.to_string();
        let total_s = total.to_string();
        let suffix = i18n::plural_suffix(i18n::current_lang(), total);
        let key = format!("common.transcript.steps_progress.{suffix}");
        parts.push(i18n::tf(&key, &[("done", &done_s), ("total", &total_s)]));
    }
    if is_active {
        if let Some(act) = current_activity {
            parts.push(act.to_string());
        } else if total_tool_calls > 0 {
            let calls_s = total_tool_calls.to_string();
            parts.push(i18n::tf("common.transcript.calls_count", &[("n", &calls_s)]));
        }
    } else if total_tool_calls > 0 {
        let calls_s = total_tool_calls.to_string();
        parts.push(i18n::tf("common.transcript.calls_count", &[("n", &calls_s)]));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

impl ParsedTranscript {
    /// Formats a compact one-line live activity summary for Swarm cards and the Swarm Board.
    pub fn live_activity_summary(&self, is_active: bool) -> Option<String> {
        format_activity_summary(
            &self.latest_steps,
            self.current_activity.as_deref(),
            self.total_tool_calls,
            is_active,
        )
    }

    /// Returns `true` when the latest parsed entry is a completed assistant response
    /// with no active tool execution or thinking in progress.
    pub fn indicates_completion(&self) -> bool {
        if self.current_activity.is_some() {
            return false;
        }
        let Some(last) = self.entries.last() else {
            return false;
        };
        let is_done = last.status.as_deref().is_some_and(|s| {
            let trimmed = s.trim();
            trimmed.eq_ignore_ascii_case("DONE") || trimmed.eq_ignore_ascii_case("COMPLETED")
        });
        is_done && matches!(last.kind, TranscriptEntryKind::AssistantMessage(_))
    }

    /// Applies an incremental [`TranscriptDelta`] onto this transcript in place.
    /// Returns `(changed, reset_feed)`.
    pub fn apply_delta(&mut self, delta: TranscriptDelta) -> (bool, bool) {
        match delta {
            TranscriptDelta::Unchanged => (false, false),
            TranscriptDelta::Reset(fresh) => {
                *self = fresh;
                (true, true)
            }
            TranscriptDelta::Appended {
                new_entries,
                latest_steps,
                current_activity,
                added_tool_calls,
                model,
                byte_offset,
            } => {
                let prev_entries = self.entries.len();
                let prev_dropped = self.dropped_entries;
                let prev_offset = self.byte_offset;
                let prev_activity = self.current_activity.clone();

                for entry in new_entries {
                    push_transcript_entry(self, entry);
                }
                if let Some(steps) = latest_steps {
                    self.latest_steps = steps;
                }
                if let Some(m) = model {
                    self.model = Some(m);
                }
                self.current_activity = current_activity;
                self.total_tool_calls += added_tool_calls;
                self.byte_offset = byte_offset;

                let changed = self.entries.len() != prev_entries
                    || self.dropped_entries != prev_dropped
                    || self.byte_offset != prev_offset
                    || self.current_activity != prev_activity;
                (changed, false)
            }
        }
    }
}

/// Incremental read result from `transcript.jsonl` suitable for background worker threads.
#[derive(Debug, Clone)]
pub enum TranscriptDelta {
    Unchanged,
    Reset(ParsedTranscript),
    Appended {
        new_entries: Vec<TranscriptEntry>,
        latest_steps: Option<Vec<TodoItem>>,
        current_activity: Option<String>,
        added_tool_calls: usize,
        model: Option<String>,
        byte_offset: u64,
    },
}

#[derive(Debug, Deserialize)]
struct RawToolCall {
    #[serde(default)]
    name: String,
    #[serde(default)]
    args: Value,
}

#[derive(Debug, Deserialize)]
struct RawTranscriptLine {
    #[serde(default)]
    step_index: u64,
    #[serde(default)]
    source: Option<String>,
    #[serde(rename = "type", default)]
    line_type: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    response: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<RawToolCall>>,
}

struct ParseCursor {
    pending_spawns: Vec<PendingSpawn>,
    last_planner_step: Option<u64>,
}

impl ParseCursor {
    fn new() -> Self {
        Self {
            pending_spawns: Vec::new(),
            last_planner_step: None,
        }
    }
}

/// Parses an entire `transcript.jsonl` string, safely ignoring any truncated or corrupted
/// trailing line.
#[cfg(test)]
pub fn parse_transcript_jsonl(raw: &str) -> ParsedTranscript {
    let mut parsed = ParsedTranscript::default();
    let mut cursor = ParseCursor::new();

    let mut offset = 0usize;
    for chunk in raw.split_inclusive('\n') {
        let ended_with_newline = chunk.ends_with('\n');
        let line = chunk.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            offset += chunk.len();
            continue;
        }
        match serde_json::from_str::<RawTranscriptLine>(line) {
            Ok(raw_line) => {
                process_raw_line(raw_line, &mut parsed, &mut cursor);
                offset += chunk.len();
            }
            Err(_) => {
                // Only stop advancing when the trailing line has no '\n' (partial write).
                if !ended_with_newline {
                    break;
                }
                offset += chunk.len();
            }
        }
    }
    trim_transcript_entries(&mut parsed);
    parsed.byte_offset = offset as u64;
    parsed
}

/// Reads and parses `transcript.jsonl` for `conversation_id` from `~/.gemini/antigravity-cli/brain`.
pub fn read_transcript(conversation_id: &str) -> Option<ParsedTranscript> {
    let root = brain_root_dir()?;
    read_transcript_in(&root, conversation_id)
}

/// Reads and parses `transcript.jsonl` for `conversation_id` under `base_dir`.
pub fn read_transcript_in(base_dir: &Path, conversation_id: &str) -> Option<ParsedTranscript> {
    let path = transcript_path_in(base_dir, conversation_id)?;
    let mut parsed = ParsedTranscript::default();
    read_transcript_append_file(&path, &mut parsed).ok()?;
    Some(parsed)
}

/// Incrementally tails `transcript.jsonl` from `parsed.byte_offset`.
/// Returns `Some(true)` if new entries or state were appended, `Some(false)` if unchanged.
/// If the file shrank (rotated/rewritten), resets and reads from byte 0.
#[cfg(test)]
pub fn read_transcript_incremental_in(
    base_dir: &Path,
    conversation_id: &str,
    parsed: &mut ParsedTranscript,
) -> Option<bool> {
    let path = transcript_path_in(base_dir, conversation_id)?;
    read_transcript_append_file(&path, parsed).ok()
}

enum BoundedLine {
    Eof,
    Line {
        bytes_read: usize,
        ended_with_newline: bool,
    },
    Oversized {
        bytes_consumed: u64,
        ended_with_newline: bool,
    },
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<BoundedLine> {
    buf.clear();
    let limit = (max_bytes as u64).saturating_add(1);
    let n = reader.by_ref().take(limit).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(BoundedLine::Eof);
    }
    if buf.len() <= max_bytes {
        let ended_with_newline = buf.ends_with(b"\n");
        return Ok(BoundedLine::Line {
            bytes_read: n,
            ended_with_newline,
        });
    }

    // Drain remaining bytes up to '\n' (or EOF) without growing `buf`.
    let mut bytes_consumed = n as u64;
    let mut ended_with_newline = buf.ends_with(b"\n");
    buf.clear();
    if buf.capacity() > 64 * 1024 {
        *buf = Vec::new();
    }
    while !ended_with_newline {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            let take_len = pos + 1;
            bytes_consumed += take_len as u64;
            reader.consume(take_len);
            ended_with_newline = true;
        } else {
            let len = chunk.len();
            bytes_consumed += len as u64;
            reader.consume(len);
        }
    }

    Ok(BoundedLine::Oversized {
        bytes_consumed,
        ended_with_newline,
    })
}

/// Reads an incremental delta from `transcript.jsonl` starting at `from_offset` without cloning
/// previously parsed entries.
pub fn read_transcript_delta(
    conversation_id: &str,
    from_offset: u64,
    prev_activity: Option<String>,
) -> Option<TranscriptDelta> {
    let root = brain_root_dir()?;
    read_transcript_delta_in(&root, conversation_id, from_offset, prev_activity)
}

pub fn read_transcript_delta_in(
    base_dir: &Path,
    conversation_id: &str,
    from_offset: u64,
    prev_activity: Option<String>,
) -> Option<TranscriptDelta> {
    let path = transcript_path_in(base_dir, conversation_id)?;
    let meta = std::fs::metadata(&path).ok()?;
    let file_len = meta.len();

    if from_offset == 0 || file_len < from_offset {
        let mut parsed = ParsedTranscript::default();
        read_transcript_append_file(&path, &mut parsed).ok()?;
        return Some(TranscriptDelta::Reset(parsed));
    }
    if file_len == from_offset {
        return Some(TranscriptDelta::Unchanged);
    }

    let mut delta_parsed = ParsedTranscript {
        current_activity: prev_activity,
        byte_offset: from_offset,
        ..Default::default()
    };
    let changed = read_transcript_append_file(&path, &mut delta_parsed).ok()?;
    if !changed {
        return Some(TranscriptDelta::Unchanged);
    }
    Some(TranscriptDelta::Appended {
        new_entries: delta_parsed.entries,
        latest_steps: (!delta_parsed.latest_steps.is_empty()).then_some(delta_parsed.latest_steps),
        current_activity: delta_parsed.current_activity,
        added_tool_calls: delta_parsed.total_tool_calls,
        model: delta_parsed.model,
        byte_offset: delta_parsed.byte_offset,
    })
}

fn read_transcript_append_file(path: &Path, parsed: &mut ParsedTranscript) -> std::io::Result<bool> {
    let meta = std::fs::metadata(path)?;
    let file_len = meta.len();

    if file_len < parsed.byte_offset {
        *parsed = ParsedTranscript::default();
    } else if file_len == parsed.byte_offset && parsed.byte_offset > 0 {
        return Ok(false);
    }

    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(parsed.byte_offset))?;

    let mut reader = BufReader::with_capacity(TRANSCRIPT_BUF_READER_BYTES, file);
    let mut buf = Vec::new();
    let mut cursor = ParseCursor::new();
    let prev_entries = parsed.entries.len();
    let prev_dropped = parsed.dropped_entries;
    let prev_offset = parsed.byte_offset;
    let prev_activity = parsed.current_activity.clone();
    let mut current_offset = parsed.byte_offset;

    loop {
        let (n, ended_with_newline) = match read_bounded_line(&mut reader, &mut buf, MAX_TRANSCRIPT_LINE_BYTES)? {
            BoundedLine::Eof => break,
            BoundedLine::Oversized {
                bytes_consumed,
                ended_with_newline,
            } => {
                if !ended_with_newline {
                    break;
                }
                current_offset += bytes_consumed;
                continue;
            }
            BoundedLine::Line {
                bytes_read,
                ended_with_newline,
            } => (bytes_read, ended_with_newline),
        };

        let text = String::from_utf8_lossy(&buf);
        let trimmed = text.trim_end_matches(['\r', '\n']);

        if trimmed.trim().is_empty() {
            current_offset += n as u64;
            continue;
        }

        match serde_json::from_str::<RawTranscriptLine>(trimmed) {
            Ok(raw_line) => {
                process_raw_line(raw_line, parsed, &mut cursor);
                current_offset += n as u64;
            }
            Err(_) => {
                if !ended_with_newline {
                    break;
                }
                current_offset += n as u64;
            }
        }
    }

    trim_transcript_entries(parsed);
    parsed.byte_offset = current_offset;
    Ok(parsed.entries.len() != prev_entries
        || parsed.dropped_entries != prev_dropped
        || parsed.byte_offset != prev_offset
        || parsed.current_activity != prev_activity)
}

/// Reads a lightweight cached incremental summary of `transcript.jsonl`.
///
/// Checks `(len, mtime)` first and returns immediately in O(1) when unchanged, or parses only
/// newly appended bytes from `byte_offset` without retaining full `TranscriptEntry` logs.
pub fn read_transcript_summary_cached(conversation_id: &str) -> Option<TranscriptSummary> {
    let root = brain_root_dir()?;
    read_transcript_summary_cached_in(&root, conversation_id)
}

pub fn read_transcript_summary_cached_in(
    base_dir: &Path,
    conversation_id: &str,
) -> Option<TranscriptSummary> {
    read_transcript_summary_arc_cached_in(base_dir, conversation_id).map(|arc| (*arc).clone())
}

fn read_transcript_summary_arc_cached_in(
    base_dir: &Path,
    conversation_id: &str,
) -> Option<Arc<TranscriptSummary>> {
    let path = transcript_path_in(base_dir, conversation_id)?;
    let meta = std::fs::metadata(&path).ok()?;
    let file_len = meta.len();
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());

    let path_lock = {
        let mut guard = summary_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = guard.entries.get(&path)
            && cached.last_file_len == file_len
            && cached.last_modified_ns == modified_ns
        {
            let out = Arc::clone(cached);
            guard.touch(&path);
            return Some(out);
        }
        guard.path_lock(&path)
    };

    let _parse_guard = path_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let mut summary = {
        let mut guard = summary_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = guard.entries.get(&path)
            && cached.last_file_len == file_len
            && cached.last_modified_ns == modified_ns
        {
            let out = Arc::clone(cached);
            guard.touch(&path);
            return Some(out);
        }
        guard
            .entries
            .get(&path)
            .map(|arc| (**arc).clone())
            .unwrap_or_default()
    };

    read_transcript_summary_append_file(&path, file_len, modified_ns, &mut summary).ok()?;

    let out = Arc::new(summary);
    if let Ok(mut guard) = summary_cache().lock() {
        guard.entries.insert(path.clone(), Arc::clone(&out));
        guard.touch(&path);
    }
    Some(out)
}

fn read_transcript_summary_append_file(
    path: &Path,
    file_len: u64,
    modified_ns: Option<u128>,
    summary: &mut TranscriptSummary,
) -> std::io::Result<()> {
    if file_len < summary.byte_offset {
        *summary = TranscriptSummary::default();
    } else if file_len == summary.byte_offset && summary.byte_offset > 0 {
        summary.last_file_len = file_len;
        summary.last_modified_ns = modified_ns;
        return Ok(());
    }

    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(summary.byte_offset))?;

    let mut reader = BufReader::with_capacity(TRANSCRIPT_BUF_READER_BYTES, file);
    let mut buf = Vec::new();
    let mut current_offset = summary.byte_offset;
    let mut parsed_sink = ParsedTranscript {
        entries: Vec::new(),
        latest_steps: std::mem::take(&mut summary.latest_steps),
        current_activity: summary.current_activity.take(),
        total_tool_calls: summary.total_tool_calls,
        model: summary.model.take(),
        byte_offset: summary.byte_offset,
        dropped_entries: 0,
        discovered_children: std::mem::take(&mut summary.discovered_children),
    };
    let mut cursor = ParseCursor {
        pending_spawns: std::mem::take(&mut summary.pending_spawns),
        last_planner_step: None,
    };

    loop {
        let (n, ended_with_newline) =
            match read_bounded_line(&mut reader, &mut buf, MAX_TRANSCRIPT_LINE_BYTES)? {
                BoundedLine::Eof => break,
                BoundedLine::Oversized {
                    bytes_consumed,
                    ended_with_newline,
                } => {
                    if !ended_with_newline {
                        break;
                    }
                    current_offset += bytes_consumed;
                    continue;
                }
                BoundedLine::Line {
                    bytes_read,
                    ended_with_newline,
                } => (bytes_read, ended_with_newline),
            };
        let text = String::from_utf8_lossy(&buf);
        let trimmed = text.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            current_offset += n as u64;
            continue;
        }
        match serde_json::from_str::<RawTranscriptLine>(trimmed) {
            Ok(raw_line) => {
                process_raw_line_inner(raw_line, &mut parsed_sink, &mut cursor, false);
                current_offset += n as u64;
            }
            Err(_) => {
                if !ended_with_newline {
                    break;
                }
                current_offset += n as u64;
            }
        }
    }

    summary.latest_steps = parsed_sink.latest_steps;
    summary.current_activity = parsed_sink.current_activity;
    summary.total_tool_calls = parsed_sink.total_tool_calls;
    summary.model = parsed_sink.model;
    summary.discovered_children = parsed_sink.discovered_children;
    summary.byte_offset = current_offset;
    summary.last_file_len = file_len;
    summary.last_modified_ns = modified_ns;
    summary.pending_spawns = cursor.pending_spawns;
    Ok(())
}

/// Scans the parent session's `transcript.jsonl` (via incremental cached summary) to correlate
/// an `invoke_subagent` or `swarm` worker name/role with its child conversation UUID when ACP
/// omitted `child_session_id`.
pub fn discover_child_conversation_id(
    parent_session_id: &str,
    roster_or_role: &str,
) -> Option<String> {
    let root = brain_root_dir()?;
    discover_child_conversation_id_in(&root, parent_session_id, roster_or_role)
}

pub fn discover_child_conversation_id_in(
    base_dir: &Path,
    parent_session_id: &str,
    roster_or_role: &str,
) -> Option<String> {
    let key = roster_or_role.trim();
    if key.is_empty() {
        return None;
    }
    let summary = read_transcript_summary_arc_cached_in(base_dir, parent_session_id)?;
    if let Some(exact) = summary.discovered_children.get(key) {
        return Some(exact.clone());
    }
    let lower_key = key.to_ascii_lowercase();
    summary
        .discovered_children
        .iter()
        .find(|(k, _)| k.to_ascii_lowercase() == lower_key)
        .map(|(_, v)| v.clone())
}

fn cap_transcript_text(text: String) -> String {
    if text.len() <= MAX_TRANSCRIPT_ENTRY_TEXT_BYTES {
        return text;
    }
    let mut end = MAX_TRANSCRIPT_ENTRY_TEXT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let truncated_bytes = text.len() - end;
    let suffix = i18n::tn("common.transcript.truncated_bytes", truncated_bytes);
    format!("{}\n\n{suffix}", text[..end].trim_end())
}

fn trim_transcript_entries(parsed: &mut ParsedTranscript) {
    if parsed.entries.len() > MAX_TRANSCRIPT_ENTRIES {
        let excess = parsed.entries.len() - MAX_TRANSCRIPT_ENTRIES;
        parsed.entries.drain(..excess);
        parsed.dropped_entries += excess;
    }
}

fn push_transcript_entry(parsed: &mut ParsedTranscript, entry: TranscriptEntry) {
    parsed.entries.push(entry);
    trim_transcript_entries(parsed);
}

fn push_transcript_entry_batched(parsed: &mut ParsedTranscript, entry: TranscriptEntry) {
    parsed.entries.push(entry);
    if parsed.entries.len() > MAX_TRANSCRIPT_ENTRIES + TRANSCRIPT_DRAIN_SLOP {
        trim_transcript_entries(parsed);
    }
}

fn process_raw_line(
    raw: RawTranscriptLine,
    parsed: &mut ParsedTranscript,
    cursor: &mut ParseCursor,
) {
    process_raw_line_inner(raw, parsed, cursor, true);
}

fn process_raw_line_inner(
    raw: RawTranscriptLine,
    parsed: &mut ParsedTranscript,
    cursor: &mut ParseCursor,
    collect_entries: bool,
) {
    if let Some(m) = raw
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parsed.model = Some(m.to_string());
    }

    let source = raw.source.as_deref().unwrap_or("");
    let line_type = raw.line_type.as_deref().unwrap_or("");
    let status_upper = raw
        .status
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();

    // Skip internal SYSTEM_MESSAGE wrappers (swarm notifications, prompt headers)
    if line_type == "SYSTEM_MESSAGE" || source == "SYSTEM" {
        return;
    }

    let is_user =
        line_type == "USER_INPUT" || source == "USER_EXPLICIT" || source.eq_ignore_ascii_case("USER");

    if is_user {
        cursor.pending_spawns.clear();
        cursor.last_planner_step = None;
        if let Some(raw_text) = raw.content.as_deref() {
            let clean = unwrap_user_request(raw_text);
            if !clean.is_empty() {
                if collect_entries {
                    push_transcript_entry_batched(
                        parsed,
                        TranscriptEntry {
                            step_index: raw.step_index,
                            created_at: raw.created_at,
                            model: raw.model,
                            status: raw.status,
                            kind: TranscriptEntryKind::UserMessage(cap_transcript_text(clean)),
                        },
                    );
                }
                parsed.current_activity =
                    Some(i18n::t("common.transcript.activity_reading_prompt").to_string());
            }
        }
        return;
    }

    if line_type == "PLANNER_RESPONSE" || raw.thinking.is_some() || raw.tool_calls.is_some() {
        if cursor.last_planner_step != Some(raw.step_index) {
            cursor.last_planner_step = Some(raw.step_index);
            cursor.pending_spawns.retain_mut(|spawn| {
                spawn.turns_elapsed = spawn.turns_elapsed.saturating_add(1);
                spawn.turns_elapsed < 1
            });
        }

        let mut emitted_thinking = false;
        if let Some(thinking) = raw
            .thinking
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if collect_entries {
                push_transcript_entry_batched(
                    parsed,
                    TranscriptEntry {
                        step_index: raw.step_index,
                        created_at: raw.created_at.clone(),
                        model: raw.model.clone(),
                        status: raw.status.clone(),
                        kind: TranscriptEntryKind::Thinking(cap_transcript_text(
                            thinking.to_string(),
                        )),
                    },
                );
            }
            emitted_thinking = true;
        }

        let mut last_tool_activity: Option<String> = None;
        if let Some(tool_calls) = raw.tool_calls {
            let tool_count = tool_calls.len();
            for (idx, tc) in tool_calls.into_iter().enumerate() {
                parsed.total_tool_calls += 1;
                let steps_tool = is_steps_tool(&tc.name);
                let spawn_tool = is_spawn_tool_name(&tc.name);
                let is_last = idx + 1 == tool_count;
                let needs_unwrap = collect_entries || steps_tool || spawn_tool || is_last;
                if !needs_unwrap {
                    continue;
                }
                let unwrapped_args = unwrap_json_value(&tc.args, 0);

                if steps_tool
                    && let Some(steps) = extract_steps_from_args(&unwrapped_args)
                {
                    parsed.latest_steps = steps.clone();
                    if collect_entries {
                        push_transcript_entry_batched(
                            parsed,
                            TranscriptEntry {
                                step_index: raw.step_index,
                                created_at: raw.created_at.clone(),
                                model: raw.model.clone(),
                                status: raw.status.clone(),
                                kind: TranscriptEntryKind::StepsUpdate(steps),
                            },
                        );
                    }
                    last_tool_activity =
                        Some(i18n::t("common.transcript.activity_updating_plan").to_string());
                    continue;
                }

                if spawn_tool
                    && let Some(spawn_target) = extract_spawn_target(&tc.name, &unwrapped_args)
                {
                    if cursor.pending_spawns.len() >= MAX_PENDING_SPAWNS {
                        cursor.pending_spawns.remove(0);
                    }
                    cursor.pending_spawns.push(PendingSpawn {
                        target: spawn_target,
                        turns_elapsed: 0,
                        generic_seen: 0,
                    });
                }

                if collect_entries || is_last {
                    let (summary, activity) =
                        format_tool_summary_and_activity(&tc.name, &unwrapped_args);
                    last_tool_activity = Some(activity);
                    if collect_entries {
                        let args_preview = format_args_preview(&unwrapped_args);
                        push_transcript_entry_batched(
                            parsed,
                            TranscriptEntry {
                                step_index: raw.step_index,
                                created_at: raw.created_at.clone(),
                                model: raw.model.clone(),
                                status: raw.status.clone(),
                                kind: TranscriptEntryKind::ToolCall {
                                    name: tc.name,
                                    summary,
                                    args_preview,
                                },
                            },
                        );
                    }
                }
            }
        }

        let assistant_text = raw
            .response
            .as_deref()
            .or_else(|| {
                if line_type == "PLANNER_RESPONSE" {
                    raw.content.as_deref()
                } else {
                    None
                }
            })
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(text) = assistant_text {
            if collect_entries {
                push_transcript_entry_batched(
                    parsed,
                    TranscriptEntry {
                        step_index: raw.step_index,
                        created_at: raw.created_at.clone(),
                        model: raw.model.clone(),
                        status: raw.status.clone(),
                        kind: TranscriptEntryKind::AssistantMessage(cap_transcript_text(
                            text.to_string(),
                        )),
                    },
                );
            }
            if last_tool_activity.is_none() && status_upper != "RUNNING" {
                parsed.current_activity = None;
            }
        }

        if let Some(act) = last_tool_activity {
            parsed.current_activity = Some(act);
        } else if emitted_thinking && assistant_text.is_none() {
            parsed.current_activity =
                Some(i18n::t("common.transcript.activity_thinking").to_string());
        }
        return;
    }

    // GENERIC / tool output / error step
    let failed = status_upper == "ERROR" || status_upper == "FAILED" || raw.error.is_some();
    let raw_body = raw
        .content
        .as_deref()
        .or(raw.error.as_deref())
        .unwrap_or("");
    let might_have_child = !cursor.pending_spawns.is_empty()
        || raw_body.contains("conversation_id")
        || raw_body.contains("conversationId")
        || raw_body.contains("sessionId")
        || raw_body.contains("session_id");
    if !collect_entries && !might_have_child {
        return;
    }
    let cleaned = strip_tool_timestamps_cow(raw_body);

    if might_have_child {
        correlate_child_conversation(&cleaned, failed, parsed, cursor);
    }
    if !cursor.pending_spawns.is_empty() {
        cursor.pending_spawns.retain_mut(|spawn| {
            spawn.generic_seen = spawn.generic_seen.saturating_add(1);
            spawn.generic_seen < MAX_PENDING_SPAWN_GENERIC_STEPS
        });
    }

    if collect_entries && !cleaned.is_empty() {
        let preview = if cleaned.len() > MAX_TRANSCRIPT_TOOL_RESULT_CHARS {
            truncate_chars(&cleaned, MAX_TRANSCRIPT_TOOL_RESULT_CHARS)
        } else {
            cleaned.into_owned()
        };
        push_transcript_entry_batched(
            parsed,
            TranscriptEntry {
                step_index: raw.step_index,
                created_at: raw.created_at,
                model: raw.model,
                status: raw.status,
                kind: TranscriptEntryKind::ToolResult { preview, failed },
            },
        );
    }
}

/// Recursively unwraps JSON-encoded string values inside `args`
/// (e.g. `"\"find .\""` -> `Value::String("find .")`, or `"[{\"title\":\"...\"}]"` -> `Value::Array(...)`).
pub fn unwrap_json_value(val: &Value, depth: u8) -> Value {
    if depth >= 4 {
        return val.clone();
    }
    match val {
        Value::String(s) => {
            if s.len() > MAX_UNWRAP_JSON_STR_BYTES {
                return val.clone();
            }
            let trimmed = s.trim();
            let looks_encoded = (trimmed.starts_with('"') && trimmed.ends_with('"'))
                || (trimmed.starts_with('{') && trimmed.ends_with('}'))
                || (trimmed.starts_with('[') && trimmed.ends_with(']'))
                || trimmed == "true"
                || trimmed == "false"
                || trimmed == "null";
            if looks_encoded && let Ok(inner) = serde_json::from_str::<Value>(trimmed) {
                return unwrap_json_value(&inner, depth + 1);
            }
            val.clone()
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| unwrap_json_value(item, depth + 1))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), unwrap_json_value(v, depth + 1));
            }
            Value::Object(out)
        }
        _ => val.clone(),
    }
}

/// Extracts clean user prompt text from `<USER_REQUEST>...</USER_REQUEST>` wrappers
/// and removes trailing `<ADDITIONAL_METADATA>` / `<USER_SETTINGS_CHANGE>` tags.
pub fn unwrap_user_request(raw: &str) -> String {
    if let Some(start) = raw.find("<USER_REQUEST>") {
        let after = &raw[start + "<USER_REQUEST>".len()..];
        let inner = if let Some(end) = after.find("</USER_REQUEST>") {
            &after[..end]
        } else {
            after
        };
        return inner.trim().to_string();
    }
    let mut cleaned = raw;
    for tag in ["<ADDITIONAL_METADATA>", "<USER_SETTINGS_CHANGE>"] {
        if let Some(pos) = cleaned.find(tag) {
            cleaned = &cleaned[..pos];
        }
    }
    cleaned.trim().to_string()
}

fn strip_tool_timestamps_cow(raw: &str) -> Cow<'_, str> {
    let mut start = 0usize;
    while start < raw.len() {
        let rest = &raw[start..];
        let (line, next_start) = match rest.find('\n') {
            Some(pos) => {
                let line = rest[..pos].strip_suffix('\r').unwrap_or(&rest[..pos]);
                (line, start + pos + 1)
            }
            None => (rest, raw.len()),
        };
        let t = line.trim();
        if t.starts_with("Created At:") || t.starts_with("Completed At:") {
            start = next_start;
        } else {
            break;
        }
    }
    let rest = &raw[start..];
    if !rest.contains('\r') {
        Cow::Borrowed(rest.trim())
    } else {
        Cow::Owned(rest.lines().collect::<Vec<_>>().join("\n").trim().to_string())
    }
}

fn is_steps_tool(name: &str) -> bool {
    let trimmed = name.trim();
    let suffix = ":update_steps";
    trimmed.eq_ignore_ascii_case("update_steps")
        || trimmed.eq_ignore_ascii_case("todowrite")
        || trimmed.eq_ignore_ascii_case("todo_write")
        || trimmed
            .get(trimmed.len().saturating_sub(suffix.len())..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn is_spawn_tool_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.eq_ignore_ascii_case("swarm")
        || trimmed.eq_ignore_ascii_case("invoke_subagent")
        || trimmed.eq_ignore_ascii_case("spawn_agent")
        || trimmed.eq_ignore_ascii_case("agent")
        || trimmed.eq_ignore_ascii_case("task")
}

fn extract_steps_from_args(args: &Value) -> Option<Vec<TodoItem>> {
    let arr = args
        .get("steps")
        .or_else(|| args.get("todos"))
        .or_else(|| args.get("entries"))
        .and_then(|v| v.as_array())?;

    let items: Vec<TodoItem> = arr
        .iter()
        .filter_map(|v| {
            let title = v
                .get("title")
                .or_else(|| v.get("content"))
                .or_else(|| v.get("task"))
                .and_then(|s| s.as_str())?
                .trim();
            if title.is_empty() {
                return None;
            }
            let status = v
                .get("status")
                .and_then(|s| s.as_str())
                .map(TodoStatus::from_str_value)
                .unwrap_or(TodoStatus::Pending);
            Some(TodoItem {
                title: title.to_string(),
                status,
            })
        })
        .collect();

    if items.is_empty() { None } else { Some(items) }
}

fn extract_spawn_target(name: &str, args: &Value) -> Option<String> {
    let lower = name.trim().to_ascii_lowercase();
    let is_spawn = lower == "swarm"
        || lower == "invoke_subagent"
        || lower == "spawn_agent"
        || lower == "agent"
        || lower == "task";
    if !is_spawn {
        return None;
    }
    if lower == "swarm" {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("add");
        if action != "add" {
            return None;
        }
    }
    let obj = args.as_object()?;
    for key in ["name", "worker", "Role", "role", "TypeName", "subagent_type"] {
        if let Some(s) = obj.get(key).and_then(|v| v.as_str()).map(str::trim)
            && !s.is_empty()
        {
            return Some(s.to_string());
        }
    }
    None
}

fn correlate_child_conversation(
    cleaned: &str,
    failed: bool,
    parsed: &mut ParsedTranscript,
    cursor: &mut ParseCursor,
) {
    // 1. JSON payload from `swarm{action:"add"}` or subagent result: `{"name": "...", "conversation_id": "..."}`
    if let Some(json_start) = cleaned.find('{') {
        let slice = cleaned[json_start..].trim_end();
        if slice.ends_with('}')
            && (slice.contains("conversation_id")
                || slice.contains("conversationId")
                || slice.contains("sessionId")
                || slice.contains("session_id"))
            && let Ok(val) = serde_json::from_str::<Value>(slice)
        {
            let cid = val
                .get("conversation_id")
                .or_else(|| val.get("conversationId"))
                .or_else(|| val.get("sessionId"))
                .or_else(|| val.get("session_id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let name = val
                .get("name")
                .or_else(|| val.get("worker"))
                .or_else(|| val.get("role"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if let Some(cid) = cid {
                if let Some(name) = name {
                    parsed
                        .discovered_children
                        .insert(name.to_string(), cid.to_string());
                    if let Some(pos) = cursor
                        .pending_spawns
                        .iter()
                        .position(|p| p.target == name)
                    {
                        cursor.pending_spawns.remove(pos);
                    }
                    return;
                } else if !cursor.pending_spawns.is_empty() {
                    let target = cursor.pending_spawns.remove(0).target;
                    parsed.discovered_children.insert(target, cid.to_string());
                    return;
                }
            }
        }
    }

    // 2. Plain-text correlation (`conversation://<uuid>` or raw UUID) paired with pending spawn
    if !failed
        && !cursor.pending_spawns.is_empty()
        && let Some(cid) = find_conversation_id_in_text(cleaned)
    {
        let target = cursor.pending_spawns.remove(0).target;
        parsed.discovered_children.insert(target, cid);
    }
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

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let obj = args.as_object()?;
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(|v| v.as_str()).map(str::trim)
            && !s.is_empty()
        {
            return Some(s);
        }
    }
    None
}

fn short_basename(path_str: &str) -> String {
    Path::new(path_str.trim())
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| truncate_chars(path_str.trim(), 36))
}

fn format_tool_summary_and_activity(name: &str, args: &Value) -> (String, String) {
    let lower = name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" => {
            if let Some(p) = arg_str(args, &["Path", "AbsolutePath", "file_path", "path"]) {
                let base = short_basename(p);
                return (
                    i18n::tf("common.transcript.tool.read_summary", &[("target", &base)]),
                    i18n::tf("common.transcript.tool.read_activity", &[("target", &base)]),
                );
            }
            (
                i18n::t("common.transcript.tool.read_fallback_summary").into(),
                i18n::t("common.transcript.tool.read_fallback_activity").into(),
            )
        }
        "edit_file"
        | "write_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "write_to_file" => {
            if let Some(p) = arg_str(args, &["Path", "TargetFile", "file_path", "path"]) {
                let base = short_basename(p);
                let summary_key = if lower.contains("write") {
                    "common.transcript.tool.write_summary"
                } else {
                    "common.transcript.tool.edit_summary"
                };
                return (
                    i18n::tf(summary_key, &[("target", &base)]),
                    i18n::tf("common.transcript.tool.edit_activity", &[("target", &base)]),
                );
            }
            (
                i18n::t("common.transcript.tool.edit_fallback_summary").into(),
                i18n::t("common.transcript.tool.edit_fallback_activity").into(),
            )
        }
        "run_command" | "bash" | "execute" | "command" => {
            if let Some(cmd) = arg_str(args, &["CommandLine", "command", "cmd"]) {
                let short = truncate_chars(cmd, 46);
                return (
                    format!("$ {short}"),
                    i18n::tf("common.transcript.tool.exec_activity", &[("target", &short)]),
                );
            }
            if let Some(sum) = arg_str(args, &["toolSummary"]) {
                let short = truncate_chars(sum, 46);
                return (
                    short.clone(),
                    i18n::tf("common.transcript.tool.exec_activity", &[("target", &short)]),
                );
            }
            (
                i18n::t("common.transcript.tool.exec_fallback_summary").into(),
                i18n::t("common.transcript.tool.exec_fallback_activity").into(),
            )
        }
        "grep_search" | "find_by_name" | "list_dir" | "search_files" => {
            if let Some(q) = arg_str(
                args,
                &["Query", "Pattern", "query", "pattern", "SearchDirectory", "DirectoryPath"],
            ) {
                let short = truncate_chars(q, 42);
                return (
                    i18n::tf("common.transcript.tool.search_summary", &[("target", &short)]),
                    i18n::tf("common.transcript.tool.search_activity", &[("target", &short)]),
                );
            }
            (
                i18n::t("common.transcript.tool.search_fallback_summary").into(),
                i18n::t("common.transcript.tool.search_fallback_activity").into(),
            )
        }
        "search_web" | "read_url_content" | "fetch" => {
            if let Some(q) = arg_str(args, &["query", "Query", "Url", "url"]) {
                let short = truncate_chars(q, 42);
                return (
                    i18n::tf("common.transcript.tool.web_summary", &[("target", &short)]),
                    i18n::tf("common.transcript.tool.web_activity", &[("target", &short)]),
                );
            }
            (
                i18n::t("common.transcript.tool.web_fallback_summary").into(),
                i18n::t("common.transcript.tool.web_fallback_activity").into(),
            )
        }
        "swarm" | "invoke_subagent" | "spawn_agent" | "post_message" | "read_board" | "swarm_wait" => {
            if let Some(target) = arg_str(args, &["name", "Role", "role", "action"]) {
                let short = truncate_chars(target, 32);
                return (format!("{name}: {short}"), format!("Swarm: {short}"));
            }
            (name.to_string(), format!("Swarm: {name}"))
        }
        _ => {
            let detail = arg_str(
                args,
                &["Path", "path", "CommandLine", "query", "title", "name", "Action"],
            )
            .map(|s| truncate_chars(s, 38));
            match detail {
                Some(d) => (format!("{name}: {d}"), format!("{name}: {d}")),
                None => (
                    name.to_string(),
                    i18n::tf("common.transcript.tool.exec_activity", &[("target", name)]),
                ),
            }
        }
    }
}

struct LimitedUtf8Writer {
    buf: Vec<u8>,
    limit: usize,
    hit_limit: bool,
}

impl Write for LimitedUtf8Writer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let remaining = self.limit.saturating_sub(self.buf.len());
        if remaining == 0 {
            self.hit_limit = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "preview limit reached",
            ));
        }
        let take = data.len().min(remaining);
        self.buf.extend_from_slice(&data[..take]);
        if take < data.len() {
            self.hit_limit = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "preview limit reached",
            ));
        }
        Ok(take)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn format_args_preview(args: &Value) -> Option<String> {
    match args {
        Value::Null => None,
        Value::Object(m) if m.is_empty() => None,
        _ => {
            let mut writer = LimitedUtf8Writer {
                buf: Vec::with_capacity(2048),
                limit: MAX_ARGS_PREVIEW_SERIALIZE_BYTES,
                hit_limit: false,
            };
            let res = serde_json::to_writer_pretty(&mut writer, args);
            if res.is_err() && !writer.hit_limit {
                return None;
            }
            let valid_len = match std::str::from_utf8(&writer.buf) {
                Ok(_) => writer.buf.len(),
                Err(e) => e.valid_up_to(),
            };
            writer.buf.truncate(valid_len);
            let s = String::from_utf8(writer.buf).ok()?;
            Some(truncate_chars(&s, 1800))
        }
    }
}

/// Renders a parsed local transcript as clean Markdown for export / clipboard copy.
pub fn format_transcript_as_markdown(transcript: &ParsedTranscript, role: &str) -> String {
    let mut md = format!("{}\n\n", i18n::tf("common.transcript.md.title", &[("role", role)]));
    if let Some(m) = &transcript.model {
        md.push_str(&format!("{}\n", i18n::tf("common.transcript.md.model", &[("model", m)])));
    }
    let entries_s = transcript.entries.len().to_string();
    let calls_s = transcript.total_tool_calls.to_string();
    md.push_str(&format!(
        "{}\n\n",
        i18n::tf(
            "common.transcript.md.stats",
            &[("entries", &entries_s), ("calls", &calls_s)],
        )
    ));

    if !transcript.latest_steps.is_empty() {
        md.push_str(&format!("{}\n\n", i18n::t("common.transcript.md.current_plan")));
        for step in &transcript.latest_steps {
            let box_mark = match step.status {
                TodoStatus::Done => "x",
                TodoStatus::InProgress => "-",
                TodoStatus::Skipped => "~",
                TodoStatus::Failed => "!",
                TodoStatus::Pending => " ",
            };
            md.push_str(&format!("- [{box_mark}] {}\n", step.title));
        }
        md.push('\n');
    }

    for entry in &transcript.entries {
        match &entry.kind {
            TranscriptEntryKind::UserMessage(txt) => {
                md.push_str(&format!("{}\n\n{txt}\n\n", i18n::t("common.transcript.md.prompt")));
            }
            TranscriptEntryKind::Thinking(txt) => {
                let step_s = entry.step_index.to_string();
                let summary_hdr = i18n::tf(
                    "common.transcript.md.reasoning_summary",
                    &[("step", &step_s)],
                );
                md.push_str(&format!(
                    "<details>\n<summary>{summary_hdr}</summary>\n\n{txt}\n\n</details>\n\n"
                ));
            }
            TranscriptEntryKind::ToolCall {
                summary,
                args_preview,
                ..
            } => {
                md.push_str(&format!(
                    "{}\n",
                    i18n::tf("common.transcript.md.tool", &[("summary", summary)])
                ));
                if let Some(ap) = args_preview {
                    md.push_str(&format!("```json\n{ap}\n```\n"));
                }
            }
            TranscriptEntryKind::ToolResult { preview, failed } => {
                let label = if *failed {
                    i18n::t("common.transcript.md.result_error")
                } else {
                    i18n::t("common.transcript.md.result_ok")
                };
                let snippet = truncate_chars(preview, 800);
                md.push_str(&format!("\n> **{label}:** {snippet}\n\n"));
            }
            TranscriptEntryKind::AssistantMessage(txt) => {
                md.push_str(&format!("{txt}\n\n"));
            }
            TranscriptEntryKind::StepsUpdate(steps) => {
                let done = steps.iter().filter(|s| s.status == TodoStatus::Done).count();
                let done_s = done.to_string();
                let total_s = steps.len().to_string();
                md.push_str(&format!(
                    "{}\n",
                    i18n::tf(
                        "common.transcript.md.plan_updated",
                        &[("done", &done_s), ("total", &total_s)],
                    )
                ));
            }
        }
    }

    md
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_brain_dir(suffix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "agy_transcript_test_{}_{}",
            std::process::id(),
            suffix
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_real_ndjson_user_request_stringified_args_and_steps() {
        let ndjson = concat!(
            r#"{"step_index":0,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE","created_at":"2026-12-10T05:36:28Z","content":"<SYSTEM_MESSAGE>noise</SYSTEM_MESSAGE>"}"#,
            "\n",
            r#"{"step_index":1,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-10T05:23:48Z","content":"<USER_REQUEST>\nПочини сборку и тесты\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime: now\n</ADDITIONAL_METADATA>"}"#,
            "\n",
            r#"{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-10T05:24:00Z","model":"gemini-4-hydrogen-high","thinking":"Analyzing workspace layout","tool_calls":[{"name":"update_steps","args":{"steps":"[{\"title\":\"Прочитать код\",\"status\":\"done\"},{\"title\":\"Прогнать тесты\",\"status\":\"in_progress\"}]"}},{"name":"read_file","args":{"Path":"\"crates/agy-adwaita/src/updates.rs\""}},{"name":"run_command","args":{"CommandLine":"\"cargo test --workspace\"","WaitMsBeforeAsync":"5000"}}]}"#,
            "\n",
            r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-10T05:24:02Z","content":"Created At: 2026-12-10T08:24:02+03:00\nCompleted At: 2026-12-10T08:24:03+03:00\nCommand exited with code 0.\nok"}"#,
            "\n",
            r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-10T05:24:05Z","model":"gemini-4-hydrogen-high","response":"Все тесты прошли успешно."}"#,
            "\n"
        );

        let parsed = parse_transcript_jsonl(ndjson);
        assert_eq!(parsed.model.as_deref(), Some("gemini-4-hydrogen-high"));
        assert_eq!(parsed.total_tool_calls, 3);
        assert_eq!(parsed.latest_steps.len(), 2);
        assert_eq!(parsed.latest_steps[0].title, "Прочитать код");
        assert_eq!(parsed.latest_steps[0].status, TodoStatus::Done);
        assert_eq!(parsed.latest_steps[1].status, TodoStatus::InProgress);
        assert!(parsed.current_activity.is_none());

        assert!(matches!(
            &parsed.entries[0].kind,
            TranscriptEntryKind::UserMessage(msg) if msg == "Почини сборку и тесты"
        ));
        assert!(matches!(
            &parsed.entries[1].kind,
            TranscriptEntryKind::Thinking(t) if t == "Analyzing workspace layout"
        ));
        assert!(matches!(
            &parsed.entries[2].kind,
            TranscriptEntryKind::StepsUpdate(steps) if steps.len() == 2
        ));
        assert!(matches!(
            &parsed.entries[3].kind,
            TranscriptEntryKind::ToolCall { name, summary, .. }
                if name == "read_file" && summary == "Read: updates.rs"
        ));
        assert!(matches!(
            &parsed.entries[4].kind,
            TranscriptEntryKind::ToolCall { name, summary, .. }
                if name == "run_command" && summary == "$ cargo test --workspace"
        ));
        assert!(matches!(
            &parsed.entries[5].kind,
            TranscriptEntryKind::ToolResult { preview, failed }
                if !failed && preview.starts_with("Command exited with code 0.")
        ));
        assert!(matches!(
            &parsed.entries[6].kind,
            TranscriptEntryKind::AssistantMessage(msg) if msg == "Все тесты прошли успешно."
        ));
    }

    #[test]
    fn handles_truncated_trailing_line_and_incremental_tailing() {
        let dir = temp_brain_dir("incremental");
        let cid = "worker-conv-1";
        let path = transcript_path_in(&dir, cid).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let line1 = r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>Start</USER_REQUEST>"}"#;
        let partial = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","thinking":"Half writt"#;
        std::fs::write(&path, format!("{line1}\n{partial}")).unwrap();

        let mut parsed = read_transcript_in(&dir, cid).unwrap();
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.byte_offset, (line1.len() + 1) as u64);

        // Complete the second line
        let line2 = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"RUNNING","thinking":"Half written thought","tool_calls":[{"name":"read_file","args":{"Path":"\"src/lib.rs\""}}]}"#;
        std::fs::write(&path, format!("{line1}\n{line2}\n")).unwrap();

        let changed = read_transcript_incremental_in(&dir, cid, &mut parsed).unwrap();
        assert!(changed);
        assert_eq!(parsed.entries.len(), 3);
        assert_eq!(parsed.current_activity.as_deref(), Some("Reading: lib.rs"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_child_conversation_ids_from_swarm_and_subagent_calls() {
        let dir = temp_brain_dir("discover");
        let parent_id = "parent-uuid-1234";
        let path = transcript_path_in(&dir, parent_id).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let content = concat!(
            r#"{"step_index":10,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"swarm","args":{"action":"\"add\"","name":"\"swarm-transcripts\""}},{"name":"invoke_subagent","args":{"Role":"\"SecurityAudit\"","Prompt":"\"Check auth\""}}]}"#,
            "\n",
            r#"{"step_index":11,"source":"MODEL","type":"GENERIC","status":"DONE","content":"Created At: 2026-12-10T08:36:11+03:00\n{\"status\":\"added\",\"name\":\"swarm-transcripts\",\"conversation_id\":\"edd32d7a-5a6b-4e26-b6d6-67682bf71759\"}"}"#,
            "\n",
            r#"{"step_index":12,"source":"MODEL","type":"GENERIC","status":"DONE","content":"Spawned subagent conversation://11112222-3333-4444-5555-666677778888"}"#,
            "\n"
        );
        std::fs::write(&path, content).unwrap();

        assert_eq!(
            discover_child_conversation_id_in(&dir, parent_id, "swarm-transcripts").as_deref(),
            Some("edd32d7a-5a6b-4e26-b6d6-67682bf71759")
        );
        assert_eq!(
            discover_child_conversation_id_in(&dir, parent_id, "securityaudit").as_deref(),
            Some("11112222-3333-4444-5555-666677778888")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_swarm_plan_json_and_formats_markdown() {
        let dir = temp_brain_dir("plan");
        let sid = "55868286-934c-4df2-9b4e-a561d7069cac";
        let plan_path = swarm_plan_path_in(&dir, sid).unwrap();
        std::fs::create_dir_all(plan_path.parent().unwrap()).unwrap();

        let raw_plan = r#"{
            "goal": {
                "title": "Build Output 2.0",
                "line": "Group tool streams and inspect Swarm live."
            },
            "tasks": {
                "swarm-transcripts": "Build local transcript tailer and Swarm UI"
            },
            "threads": [
                {
                    "id": "t-swarm",
                    "title": "Swarm & Transcripts",
                    "goal": "Live worker inspection",
                    "tasks": ["swarm-transcripts"]
                }
            ]
        }"#;
        std::fs::write(&plan_path, raw_plan).unwrap();

        let plan = load_swarm_plan_in(&dir, sid).unwrap();
        assert_eq!(plan.goal.as_ref().unwrap().title, "Build Output 2.0");
        assert_eq!(
            plan.tasks.get("swarm-transcripts").map(String::as_str),
            Some("Build local transcript tailer and Swarm UI")
        );
        assert_eq!(plan.threads.len(), 1);
        assert_eq!(plan.threads[0].tasks, vec!["swarm-transcripts"]);

        let parsed = parse_transcript_jsonl(
            r#"{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4","response":"Готово"}"#,
        );
        let md = format_transcript_as_markdown(&parsed, "swarm-transcripts");
        assert!(md.contains("# Transcript: swarm-transcripts"));
        assert!(md.contains("Готово"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_unsafe_conversation_ids_in_path_helpers() {
        assert!(transcript_path("../escape").is_none());
        assert!(swarm_plan_path("a/b").is_none());
        assert!(transcript_path(".").is_none());
        assert!(swarm_plan_path("").is_none());
    }

    #[test]
    fn cached_summary_tails_incrementally_and_discovers_children() {
        let dir = temp_brain_dir("cached_summary");
        let cid = "cached-worker-1";
        let path = transcript_path_in(&dir, cid).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let line1 = r#"{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","status":"RUNNING","model":"gemini-4-hydrogen-high","tool_calls":[{"name":"swarm","args":{"action":"\"add\"","name":"\"inspector\""}}]}"#;
        std::fs::write(&path, format!("{line1}\n")).unwrap();

        let s1 = read_transcript_summary_cached_in(&dir, cid).expect("first summary");
        assert_eq!(s1.model.as_deref(), Some("gemini-4-hydrogen-high"));
        assert_eq!(s1.total_tool_calls, 1);
        assert!(s1.discovered_children.is_empty());

        // Cached hit on unchanged file
        let s1_again = read_transcript_summary_cached_in(&dir, cid).expect("cached summary");
        assert_eq!(s1_again, s1);

        // Append correlation result and verify incremental read resolves child without rescanning
        let line2 = r#"{"step_index":1,"source":"MODEL","type":"GENERIC","status":"DONE","content":"{\"name\":\"inspector\",\"conversation_id\":\"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee\"}"}"#;
        std::fs::write(&path, format!("{line1}\n{line2}\n")).unwrap();

        let s2 = read_transcript_summary_cached_in(&dir, cid).expect("updated summary");
        assert_eq!(
            s2.discovered_children.get("inspector").map(String::as_str),
            Some("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
        );
        assert!(s2.byte_offset > s1.byte_offset);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_oversized_line_with_bounded_reader_and_parses_following_line() {
        let dir = temp_brain_dir("oversized_line");
        let cid = "oversized-worker-1";
        let path = transcript_path_in(&dir, cid).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let big_payload = "x".repeat(MAX_TRANSCRIPT_LINE_BYTES + 4096);
        let huge_line = format!(
            r#"{{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","response":"{big_payload}"}}"#
        );
        assert!(huge_line.len() > MAX_TRANSCRIPT_LINE_BYTES);
        let valid_line = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","response":"После гигантской строки"}"#;
        std::fs::write(&path, format!("{huge_line}\n{valid_line}\n")).unwrap();

        let parsed = read_transcript_in(&dir, cid).expect("parsed after oversized line");
        assert_eq!(parsed.entries.len(), 1);
        assert!(matches!(
            &parsed.entries[0].kind,
            TranscriptEntryKind::AssistantMessage(msg) if msg == "После гигантской строки"
        ));
        assert_eq!(
            parsed.byte_offset,
            (huge_line.len() + 1 + valid_line.len() + 1) as u64
        );

        let summary = read_transcript_summary_cached_in(&dir, cid).expect("summary after oversized");
        assert_eq!(summary.byte_offset, parsed.byte_offset);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn advances_byte_offset_past_corrupt_newline_terminated_last_line() {
        let dir = temp_brain_dir("corrupt_last_nl");
        let cid = "corrupt-last-worker";
        let path = transcript_path_in(&dir, cid).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let line1 = r#"{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","response":"OK"}"#;
        let corrupt = r#"{"step_index":1,"broken":not-valid-json"#;
        let full = format!("{line1}\n{corrupt}\n");
        std::fs::write(&path, &full).unwrap();

        let mut parsed = read_transcript_in(&dir, cid).expect("parsed with corrupt line");
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.byte_offset, full.len() as u64);

        // Subsequent incremental poll must report unchanged without re-reading corrupt line
        let changed = read_transcript_incremental_in(&dir, cid, &mut parsed).unwrap();
        assert!(!changed);

        // Summary cache must also advance past the corrupt newline-terminated line
        let summary = read_transcript_summary_cached_in(&dir, cid).expect("summary");
        assert_eq!(summary.byte_offset, full.len() as u64);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_entry_text_and_total_entries_and_expires_stale_pending_spawns() {
        let huge = "a".repeat(MAX_TRANSCRIPT_ENTRY_TEXT_BYTES + 1024);
        let raw_huge = format!(
            r#"{{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","response":"{huge}"}}"#
        );
        let parsed_huge = parse_transcript_jsonl(&format!("{raw_huge}\n"));
        assert_eq!(parsed_huge.entries.len(), 1);
        match &parsed_huge.entries[0].kind {
            TranscriptEntryKind::AssistantMessage(msg) => {
                assert!(msg.len() <= MAX_TRANSCRIPT_ENTRY_TEXT_BYTES + 128);
                assert!(msg.contains("truncated"));
            }
            other => panic!("unexpected kind: {other:?}"),
        }

        // Test entry cap at MAX_TRANSCRIPT_ENTRIES
        let mut many = String::new();
        for i in 0..(MAX_TRANSCRIPT_ENTRIES + 50) {
            many.push_str(&format!(
                r#"{{"step_index":{i},"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","response":"msg {i}"}}"#
            ));
            many.push('\n');
        }
        let parsed_many = parse_transcript_jsonl(&many);
        assert_eq!(parsed_many.entries.len(), MAX_TRANSCRIPT_ENTRIES);
        assert_eq!(parsed_many.dropped_entries, 50);
        assert!(matches!(
            &parsed_many.entries[0].kind,
            TranscriptEntryKind::AssistantMessage(msg) if msg == "msg 50"
        ));

        // Stale pending_spawn from turn 1 must NOT bind to random UUID in turn 2
        let stale_test = concat!(
            r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"invoke_subagent","args":{"Role":"StaleWorker"}}]}"#,
            "\n",
            r#"{"step_index":2,"source":"MODEL","type":"GENERIC","status":"ERROR","error":"failed without id"}"#,
            "\n",
            r#"{"step_index":3,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"run_command","args":{"CommandLine":"echo uuid"}}]}"#,
            "\n",
            r#"{"step_index":4,"source":"MODEL","type":"GENERIC","status":"DONE","content":"log line 99999999-8888-7777-6666-555555555555"}"#,
            "\n"
        );
        let parsed_stale = parse_transcript_jsonl(stale_test);
        assert!(
            !parsed_stale.discovered_children.contains_key("StaleWorker"),
            "stale pending spawn must expire before later unrelated tool output"
        );
    }

    #[test]
    fn incremental_delta_and_completion_detection_work_cleanly() {
        let dir = temp_brain_dir("delta_completion");
        let cid = "delta-worker-1";
        let path = transcript_path_in(&dir, cid).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let line1 = r#"{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","status":"RUNNING","thinking":"Checking","tool_calls":[{"name":"read_file","args":{"Path":"src/lib.rs"}}]}"#;
        std::fs::write(&path, format!("{line1}\n")).unwrap();

        let delta1 = read_transcript_delta_in(&dir, cid, 0, None).unwrap();
        let mut parsed = ParsedTranscript::default();
        let (changed, reset) = parsed.apply_delta(delta1);
        assert!(changed && reset);
        assert!(!parsed.indicates_completion());

        let unchanged = read_transcript_delta_in(
            &dir,
            cid,
            parsed.byte_offset,
            parsed.current_activity.clone(),
        )
        .unwrap();
        assert!(matches!(unchanged, TranscriptDelta::Unchanged));

        let line2 = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","response":"Все готово."}"#;
        std::fs::write(&path, format!("{line1}\n{line2}\n")).unwrap();
        let delta2 = read_transcript_delta_in(
            &dir,
            cid,
            parsed.byte_offset,
            parsed.current_activity.clone(),
        )
        .unwrap();
        let (changed2, reset2) = parsed.apply_delta(delta2);
        assert!(changed2 && !reset2);
        assert!(parsed.indicates_completion());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_multi_mb_transcript_stays_bounded_and_summary_cache_handles_appends() {
        use std::fmt::Write as _;
        use std::io::Write as _;

        let dir = temp_brain_dir("large_stress");
        let cid = "huge-transcript-stress-1";
        let path = transcript_path_in(&dir, cid).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        // Build a 10,000-line multi-MB transcript with large tool arguments and spawn correlation.
        let big_payload = "A".repeat(1536);
        let mut content = String::with_capacity(16 * 1024 * 1024);
        let total_lines = 10_000usize;
        for i in 0..total_lines {
            if i == 50 {
                content.push_str(
                    r#"{"step_index":50,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"invoke_subagent","args":{"Role":"stress-child"}}]}"#,
                );
                content.push('\n');
                content.push_str(
                    r#"{"step_index":51,"source":"MODEL","type":"GENERIC","status":"DONE","content":"Created At: 2026-12-13\nCompleted At: 2026-12-13\n{\"name\":\"stress-child\",\"conversation_id\":\"child-uuid-5050\"}"}"#,
                );
                content.push('\n');
            } else {
                let _ = writeln!(
                    content,
                    r#"{{"step_index":{i},"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{{"name":"write_file","args":{{"Path":"src/f{i}.rs","Content":"{big_payload}"}}}}],"response":"step {i} ok"}}"#
                );
            }
        }
        assert!(content.len() > 15 * 1024 * 1024);
        std::fs::write(&path, &content).unwrap();

        let parsed = read_transcript_in(&dir, cid).unwrap();
        assert_eq!(parsed.entries.len(), MAX_TRANSCRIPT_ENTRIES);
        assert!(parsed.dropped_entries > total_lines);
        assert_eq!(
            parsed.discovered_children.get("stress-child").map(String::as_str),
            Some("child-uuid-5050")
        );

        let summary1 = read_transcript_summary_cached_in(&dir, cid).unwrap();
        assert_eq!(summary1.total_tool_calls, total_lines);
        assert_eq!(
            discover_child_conversation_id_in(&dir, cid, "STRESS-CHILD").as_deref(),
            Some("child-uuid-5050")
        );

        // Append one incremental update with update_steps and confirm summary cache advances incrementally.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(
            f,
            r#"{{"step_index":99999,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{{"name":"update_steps","args":{{"steps":[{{"title":"Finish stress test","status":"done"}}]}}}}],"response":"Done"}}"#
        )
        .unwrap();
        drop(f);

        let summary2 = read_transcript_summary_cached_in(&dir, cid).unwrap();
        assert!(summary2.byte_offset > summary1.byte_offset);
        assert_eq!(summary2.total_tool_calls, summary1.total_tool_calls + 1);
        assert_eq!(summary2.latest_steps.len(), 1);
        assert_eq!(summary2.latest_steps[0].title, "Finish stress test");

        // Huge JSON argument preview must remain bounded without full multi-hundred-KB stringification.
        let huge_val = serde_json::json!({ "blob": "Z".repeat(256 * 1024) });
        let preview = format_args_preview(&huge_val).unwrap();
        assert!(preview.chars().count() <= 1805);

        // Verify zero-alloc timestamp stripper matches expected whitespace & header stripping.
        assert_eq!(
            strip_tool_timestamps_cow("Created At: 1\nCompleted At: 2\n  body text  \n").as_ref(),
            "body text"
        );
        assert_eq!(
            strip_tool_timestamps_cow("\nCreated At: 1\nkeep").as_ref(),
            "Created At: 1\nkeep"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
