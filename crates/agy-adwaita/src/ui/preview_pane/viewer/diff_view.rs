use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use similar::TextDiff;

use crate::i18n;
use crate::state::{DiffCommentSide, GitHunkAction, GitReviewComment};

use super::super::{PreviewEvent, PreviewEventHandler, build_empty_placeholder, emit_preview_event};

const MAX_RENDERED_DIFF_LINES: usize = 3000;
const DIFF_FILTER_DEBOUNCE_MS: u64 = 120;
static NEXT_COMMENT_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_comment_id() -> String {
    let seq = NEXT_COMMENT_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("rc-{seq}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Add,
    Del,
    NoNewline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub raw_line: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub header: String,
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDiffFile {
    pub old_path: String,
    pub new_path: String,
    pub display_path: String,
    pub header_lines: Vec<String>,
    pub hunks: Vec<DiffHunk>,
    pub added: usize,
    pub removed: usize,
    pub is_binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDiffDocument {
    pub preamble: Vec<String>,
    pub files: Vec<ParsedDiffFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBySideCell {
    pub line_num: Option<usize>,
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBySideRow {
    pub left: Option<SideBySideCell>,
    pub right: Option<SideBySideCell>,
}

/// Parses a `---` or `+++` path specification (stripping quotes and `a/`/`b/` prefixes).
fn parse_header_path(raw: &str, prefix: &str) -> String {
    let trimmed = raw.trim();
    // Strip optional tab timestamp if present in non-git unified diffs (`--- a/file\t2026-...`)
    let without_ts = trimmed.split('\t').next().unwrap_or(trimmed).trim();
    let unquoted = without_ts.trim_matches('"');
    if unquoted == "/dev/null" {
        return "/dev/null".to_string();
    }
    unquoted
        .strip_prefix(prefix)
        .unwrap_or(unquoted)
        .to_string()
}

/// Extracts `(old_path, new_path)` fallback from a `diff --git a/... b/...` header line.
fn parse_diff_git_paths(line: &str) -> (String, String) {
    let rest = line.strip_prefix("diff --git ").unwrap_or("").trim();
    if let Some((left, right)) = rest.split_once(" b/") {
        let old_p = left
            .trim()
            .trim_matches('"')
            .strip_prefix("a/")
            .unwrap_or(left.trim())
            .to_string();
        let new_p = right.trim().trim_matches('"').to_string();
        return (old_p, new_p);
    }
    let mut parts = rest.split_whitespace();
    let a = parts
        .next()
        .unwrap_or("")
        .trim_matches('"')
        .strip_prefix("a/")
        .unwrap_or("")
        .to_string();
    let b = parts
        .next()
        .unwrap_or("")
        .trim_matches('"')
        .strip_prefix("b/")
        .unwrap_or("")
        .to_string();
    (a, b)
}

fn parse_range_spec(spec: &str, sigil: char) -> Option<(usize, usize)> {
    let body = spec.strip_prefix(sigil)?;
    if let Some((start_s, count_s)) = body.split_once(',') {
        let start = start_s.parse::<usize>().ok()?;
        let count = count_s.parse::<usize>().ok()?;
        Some((start, count))
    } else {
        let start = body.parse::<usize>().ok()?;
        Some((start, 1))
    }
}

pub fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let after_open = line.strip_prefix("@@ ")?;
    let (ranges, _) = after_open.split_once(" @@")?;
    let mut parts = ranges.split_whitespace();
    let (old_start, old_count) = parse_range_spec(parts.next()?, '-')?;
    let (new_start, new_count) = parse_range_spec(parts.next()?, '+')?;
    Some((old_start, old_count, new_start, new_count))
}

fn finalize_file(mut file: ParsedDiffFile) -> ParsedDiffFile {
    if file.display_path.is_empty() {
        file.display_path = if !file.new_path.is_empty() && file.new_path != "/dev/null" {
            file.new_path.clone()
        } else {
            file.old_path.clone()
        };
    }
    file
}

/// Parses a unified diff (or `git show` commit output with preamble) into structured file & hunk data.
pub fn parse_unified_diff_doc(diff_text: &str) -> ParsedDiffDocument {
    let mut preamble: Vec<String> = Vec::new();
    let mut files: Vec<ParsedDiffFile> = Vec::new();
    let mut current_file: Option<ParsedDiffFile> = None;
    let mut current_hunk: Option<DiffHunk> = None;
    let mut cur_old_line: usize = 0;
    let mut cur_new_line: usize = 0;
    let mut rem_old: usize = 0;
    let mut rem_new: usize = 0;

    let flush_hunk = |file: &mut Option<ParsedDiffFile>, hunk: &mut Option<DiffHunk>| {
        if let Some(h) = hunk.take()
            && let Some(f) = file.as_mut()
        {
            f.hunks.push(h);
        }
    };

    let flush_file = |files: &mut Vec<ParsedDiffFile>,
                      file: &mut Option<ParsedDiffFile>,
                      hunk: &mut Option<DiffHunk>| {
        flush_hunk(file, hunk);
        if let Some(f) = file.take() {
            files.push(finalize_file(f));
        }
    };

    let raw_lines: Vec<&str> = diff_text.lines().collect();
    let mut idx = 0;
    while idx < raw_lines.len() {
        let line = raw_lines[idx].trim_end_matches('\r');

        // Active hunk body parsing based on exact remaining line counts from `@@ -a,b +c,d @@`
        if current_hunk.is_some() {
            if line == "\\ No newline at end of file" {
                if let Some(h) = current_hunk.as_mut() {
                    h.lines.push(DiffLine {
                        kind: DiffLineKind::NoNewline,
                        old_line: None,
                        new_line: None,
                        raw_line: line.to_string(),
                        text: line.to_string(),
                    });
                }
                idx += 1;
                continue;
            }
            if rem_old > 0 || rem_new > 0 {
                if let Some(rest) = line.strip_prefix('+') {
                    if let Some(h) = current_hunk.as_mut() {
                        h.lines.push(DiffLine {
                            kind: DiffLineKind::Add,
                            old_line: None,
                            new_line: Some(cur_new_line),
                            raw_line: line.to_string(),
                            text: rest.to_string(),
                        });
                    }
                    if let Some(f) = current_file.as_mut() {
                        f.added += 1;
                    }
                    cur_new_line += 1;
                    rem_new = rem_new.saturating_sub(1);
                    idx += 1;
                    continue;
                } else if let Some(rest) = line.strip_prefix('-') {
                    if let Some(h) = current_hunk.as_mut() {
                        h.lines.push(DiffLine {
                            kind: DiffLineKind::Del,
                            old_line: Some(cur_old_line),
                            new_line: None,
                            raw_line: line.to_string(),
                            text: rest.to_string(),
                        });
                    }
                    if let Some(f) = current_file.as_mut() {
                        f.removed += 1;
                    }
                    cur_old_line += 1;
                    rem_old = rem_old.saturating_sub(1);
                    idx += 1;
                    continue;
                } else if line.starts_with(' ') || line.is_empty() {
                    let rest = line.strip_prefix(' ').unwrap_or("");
                    if let Some(h) = current_hunk.as_mut() {
                        h.lines.push(DiffLine {
                            kind: DiffLineKind::Context,
                            old_line: Some(cur_old_line),
                            new_line: Some(cur_new_line),
                            raw_line: if line.is_empty() {
                                " ".to_string()
                            } else {
                                line.to_string()
                            },
                            text: rest.to_string(),
                        });
                    }
                    cur_old_line += 1;
                    cur_new_line += 1;
                    rem_old = rem_old.saturating_sub(1);
                    rem_new = rem_new.saturating_sub(1);
                    idx += 1;
                    continue;
                }
            }
            // Hunk finished; fall through to parse headers / next hunk
            flush_hunk(&mut current_file, &mut current_hunk);
        }

        if line.starts_with("diff --git ") {
            flush_file(&mut files, &mut current_file, &mut current_hunk);
            let (old_path, new_path) = parse_diff_git_paths(line);
            current_file = Some(ParsedDiffFile {
                old_path,
                new_path,
                display_path: String::new(),
                header_lines: vec![line.to_string()],
                hunks: Vec::new(),
                added: 0,
                removed: 0,
                is_binary: false,
            });
            idx += 1;
            continue;
        }

        // Support standalone unified diff starting with `--- ` / `+++ ` without `diff --git`
        if current_file.is_none()
            && line.starts_with("--- ")
            && raw_lines
                .get(idx + 1)
                .is_some_and(|next| next.trim_end_matches('\r').starts_with("+++ "))
        {
            let old_path = parse_header_path(line.strip_prefix("--- ").unwrap_or(""), "a/");
            current_file = Some(ParsedDiffFile {
                old_path,
                new_path: String::new(),
                display_path: String::new(),
                header_lines: vec![line.to_string()],
                hunks: Vec::new(),
                added: 0,
                removed: 0,
                is_binary: false,
            });
            idx += 1;
            continue;
        }

        if let Some(f) = current_file.as_mut() {
            if let Some((old_start, old_count, new_start, new_count)) = parse_hunk_header(line) {
                flush_hunk(&mut current_file, &mut current_hunk);
                cur_old_line = old_start;
                cur_new_line = new_start;
                rem_old = old_count;
                rem_new = new_count;
                current_hunk = Some(DiffHunk {
                    header: line.to_string(),
                    old_start,
                    old_count,
                    new_start,
                    new_count,
                    lines: Vec::new(),
                });
            } else if let Some(rest) = line.strip_prefix("--- ") {
                f.old_path = parse_header_path(rest, "a/");
                f.header_lines.push(line.to_string());
            } else if let Some(rest) = line.strip_prefix("+++ ") {
                f.new_path = parse_header_path(rest, "b/");
                f.header_lines.push(line.to_string());
            } else if let Some(rest) = line.strip_prefix("rename to ") {
                f.new_path = rest.trim().to_string();
                f.header_lines.push(line.to_string());
            } else if let Some(rest) = line.strip_prefix("rename from ") {
                f.old_path = rest.trim().to_string();
                f.header_lines.push(line.to_string());
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                f.is_binary = true;
                f.header_lines.push(line.to_string());
            } else if !line.trim().is_empty() {
                f.header_lines.push(line.to_string());
            }
        } else if !line.is_empty() || !preamble.is_empty() {
            preamble.push(line.to_string());
        }

        idx += 1;
    }

    flush_file(&mut files, &mut current_file, &mut current_hunk);
    while preamble.last().is_some_and(|l| l.trim().is_empty()) {
        preamble.pop();
    }

    ParsedDiffDocument { preamble, files }
}

#[cfg(test)]
pub fn parse_unified_diff(diff_text: &str) -> Vec<ParsedDiffFile> {
    parse_unified_diff_doc(diff_text).files
}

/// Aligns a single hunk's lines into paired old/new side-by-side rows, matching consecutive `-`
/// and `+` blocks row-for-row with empty filler slots when counts differ.
pub fn align_hunk_side_by_side(hunk: &DiffHunk) -> Vec<SideBySideRow> {
    let mut rows = Vec::new();
    let lines = &hunk.lines;
    let mut i = 0;

    while i < lines.len() {
        let line = &lines[i];
        match line.kind {
            DiffLineKind::Context => {
                rows.push(SideBySideRow {
                    left: Some(SideBySideCell {
                        line_num: line.old_line,
                        kind: DiffLineKind::Context,
                        text: line.text.clone(),
                    }),
                    right: Some(SideBySideCell {
                        line_num: line.new_line,
                        kind: DiffLineKind::Context,
                        text: line.text.clone(),
                    }),
                });
                i += 1;
            }
            DiffLineKind::NoNewline => {
                i += 1;
            }
            DiffLineKind::Del | DiffLineKind::Add => {
                let mut dels: Vec<&DiffLine> = Vec::new();
                let mut adds: Vec<&DiffLine> = Vec::new();

                while i < lines.len() {
                    match lines[i].kind {
                        DiffLineKind::Del if adds.is_empty() => {
                            dels.push(&lines[i]);
                            i += 1;
                        }
                        DiffLineKind::Add => {
                            adds.push(&lines[i]);
                            i += 1;
                        }
                        DiffLineKind::NoNewline => {
                            i += 1;
                        }
                        _ => break,
                    }
                }

                let count = dels.len().max(adds.len());
                for slot in 0..count {
                    let left = dels.get(slot).map(|d| SideBySideCell {
                        line_num: d.old_line,
                        kind: DiffLineKind::Del,
                        text: d.text.clone(),
                    });
                    let right = adds.get(slot).map(|a| SideBySideCell {
                        line_num: a.new_line,
                        kind: DiffLineKind::Add,
                        text: a.text.clone(),
                    });
                    rows.push(SideBySideRow { left, right });
                }
            }
        }
    }

    rows
}

/// Builds a valid single-hunk unified patch string suitable for `git apply`.
pub fn build_single_hunk_patch(file_header: &[String], hunk: &DiffHunk) -> String {
    let mut out = String::new();
    for hdr in file_header {
        out.push_str(hdr);
        out.push('\n');
    }
    out.push_str(&hunk.header);
    out.push('\n');
    for line in &hunk.lines {
        out.push_str(&line.raw_line);
        out.push('\n');
    }
    out
}

pub fn build_structured_diff_text(path: &str, old_text: &str, new_text: &str) -> String {
    let unified = TextDiff::from_lines(old_text, new_text)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string();
    if unified.trim().is_empty() {
        return String::new();
    }
    format!("diff --git a/{path} b/{path}\n{unified}")
}

/// Formats accumulated review comments into a structured Markdown prompt grouped by file.
pub(in crate::ui::preview_pane) fn format_review_comments_prompt(
    comments: &[GitReviewComment],
) -> String {
    if comments.is_empty() {
        return String::new();
    }

    let mut file_order: Vec<String> = Vec::new();
    let mut by_file: HashMap<String, Vec<&GitReviewComment>> = HashMap::new();
    for c in comments {
        let key = if c.rel_path.trim().is_empty() {
            "diff".to_string()
        } else {
            c.rel_path.clone()
        };
        if !by_file.contains_key(&key) {
            file_order.push(key.clone());
        }
        by_file.entry(key).or_default().push(c);
    }

    let mut out = format!("{}\n", i18n::t("preview.diff.review_prompt_intro"));
    for file in file_order {
        out.push_str(&format!("\n### `{file}`\n"));
        if let Some(mut list) = by_file.remove(&file) {
            list.sort_by_key(|c| c.line_number);
            for item in list {
                let side_label = match item.side {
                    DiffCommentSide::Old => "old",
                    DiffCommentSide::New => "new",
                };
                let line_str = item.line_number.to_string();
                let snippet = item.line_text.trim();
                if snippet.is_empty() {
                    out.push_str(&i18n::tf(
                        "preview.diff.review_prompt_line",
                        &[("line", &line_str), ("side", side_label)],
                    ));
                    out.push('\n');
                } else {
                    let safe_snippet = snippet.replace('`', "'");
                    out.push_str(&i18n::tf(
                        "preview.diff.review_prompt_line_snippet",
                        &[
                            ("line", &line_str),
                            ("side", side_label),
                            ("snippet", &safe_snippet),
                        ],
                    ));
                    out.push('\n');
                }
                for note_line in item.comment.trim().lines() {
                    out.push_str(&format!("  > {}\n", note_line.trim_end()));
                }
            }
        }
    }
    out
}

type CommentSlotKey = (String, u8, usize);

fn comment_slot_key(rel_path: &str, side: DiffCommentSide, line_number: usize) -> CommentSlotKey {
    let side_tag = match side {
        DiffCommentSide::Old => 0,
        DiffCommentSide::New => 1,
    };
    (rel_path.to_string(), side_tag, line_number)
}

fn group_comments_by_key(
    comments: &[GitReviewComment],
) -> HashMap<CommentSlotKey, Vec<GitReviewComment>> {
    let mut by_key: HashMap<CommentSlotKey, Vec<GitReviewComment>> = HashMap::new();
    for c in comments {
        by_key
            .entry(comment_slot_key(&c.rel_path, c.side, c.line_number))
            .or_default()
            .push(c.clone());
    }
    by_key
}

#[derive(Clone)]
struct CommentSlot {
    rel_path: String,
    side: DiffCommentSide,
    line_number: usize,
    cards_box: gtk::Box,
}

#[derive(Clone)]
struct FilterLineItem {
    search_text: String,
    widgets: Vec<gtk::Widget>,
}

#[derive(Clone)]
struct FilterHunkItem {
    header_widgets: Vec<gtk::Widget>,
    lines: Vec<FilterLineItem>,
}

#[derive(Clone)]
struct FilterFileItem {
    card_widgets: Vec<gtk::Widget>,
    hunks: Vec<FilterHunkItem>,
}

#[derive(Clone)]
struct DiffViewerState {
    review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    on_comments_changed: Rc<dyn Fn()>,
    send_comments_btn: gtk::Button,
    last_btn_count: Rc<Cell<Option<usize>>>,
    slots: Rc<RefCell<Vec<CommentSlot>>>,
    slot_index: Rc<RefCell<HashMap<CommentSlotKey, Vec<usize>>>>,
    active_slots: Rc<RefCell<Vec<usize>>>,
}

impl DiffViewerState {
    fn sync_comments(&self) {
        let count = self.review_comments.borrow().len();
        if self.last_btn_count.get() != Some(count) {
            self.last_btn_count.set(Some(count));
            if count > 0 {
                self.send_comments_btn
                    .set_label(&i18n::tn("preview.review.send", count));
                self.send_comments_btn.set_visible(true);
            } else {
                self.send_comments_btn.set_visible(false);
            }
        }

        let by_key = {
            let comments = self.review_comments.borrow();
            group_comments_by_key(&comments)
        };

        // Drain previously active slots first without holding RefCell borrows across GTK calls.
        let prev_active = std::mem::take(&mut *self.active_slots.borrow_mut());
        let mut to_clear: Vec<(CommentSlot, bool)> = Vec::with_capacity(prev_active.len());
        {
            let slots = self.slots.borrow();
            for idx in prev_active {
                if let Some(slot) = slots.get(idx) {
                    let key = comment_slot_key(&slot.rel_path, slot.side, slot.line_number);
                    to_clear.push((slot.clone(), !by_key.contains_key(&key)));
                }
            }
        }
        for (slot, hide_box) in to_clear {
            while let Some(child) = slot.cards_box.first_child() {
                slot.cards_box.remove(&child);
            }
            if hide_box && slot.cards_box.is_visible() {
                slot.cards_box.set_visible(false);
            }
        }

        if by_key.is_empty() {
            return;
        }

        // Collect (slot, comments, idx) outside borrows, then populate GTK containers.
        let mut targets: Vec<(usize, CommentSlot, Vec<GitReviewComment>)> = Vec::new();
        {
            let slots = self.slots.borrow();
            let slot_index = self.slot_index.borrow();
            for (key, matching) in &by_key {
                if let Some(indices) = slot_index.get(key) {
                    for &idx in indices {
                        if let Some(slot) = slots.get(idx) {
                            targets.push((idx, slot.clone(), matching.clone()));
                        }
                    }
                }
            }
        }

        let mut new_active = Vec::with_capacity(targets.len());
        for (idx, slot, matching) in targets {
            if !slot.cards_box.is_visible() {
                slot.cards_box.set_visible(true);
            }
            for comment in &matching {
                let card = self.build_comment_card(comment);
                slot.cards_box.append(&card);
            }
            new_active.push(idx);
        }
        *self.active_slots.borrow_mut() = new_active;
    }

    fn build_comment_card(&self, comment: &GitReviewComment) -> gtk::Box {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["diff-comment-card"])
            .build();

        let side_badge = match comment.side {
            DiffCommentSide::Old => "old",
            DiffCommentSide::New => "new",
        };
        let meta = gtk::Label::builder()
            .label(format!("L{} ({side_badge}):", comment.line_number))
            .valign(gtk::Align::Start)
            .css_classes(["caption", "dim-label", "monospace"])
            .build();

        let body = gtk::Label::builder()
            .label(&comment.comment)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .css_classes(["caption"])
            .build();

        let del_btn = gtk::Button::builder()
            .icon_name("agy-x-symbolic")
            .tooltip_text(i18n::t("preview.git.delete_comment_tip"))
            .valign(gtk::Align::Start)
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        let state = self.clone();
        let comment_id = comment.id.clone();
        del_btn.connect_clicked(move |_| {
            state
                .review_comments
                .borrow_mut()
                .retain(|c| c.id != comment_id);
            state.sync_comments();
            (state.on_comments_changed)();
        });

        card.append(&meta);
        card.append(&body);
        card.append(&del_btn);
        card
    }

    fn add_comment(
        &self,
        rel_path: String,
        side: DiffCommentSide,
        line_number: usize,
        line_text: String,
        note: String,
    ) {
        let trimmed = note.trim();
        if trimmed.is_empty() {
            return;
        }
        self.review_comments.borrow_mut().push(GitReviewComment {
            id: next_comment_id(),
            rel_path,
            side,
            line_number,
            line_text,
            comment: trimmed.to_string(),
        });
        self.sync_comments();
        (self.on_comments_changed)();
    }

    fn register_slot(&self, slot: CommentSlot) {
        let key = comment_slot_key(&slot.rel_path, slot.side, slot.line_number);
        let idx = {
            let mut slots = self.slots.borrow_mut();
            let idx = slots.len();
            slots.push(slot);
            idx
        };
        self.slot_index
            .borrow_mut()
            .entry(key)
            .or_default()
            .push(idx);
    }

    fn clear_slots(&self) {
        self.slots.borrow_mut().clear();
        self.slot_index.borrow_mut().clear();
        self.active_slots.borrow_mut().clear();
    }
}

pub(in crate::ui::preview_pane) fn build_structured_diff_view(
    path: &str,
    old_text: &str,
    new_text: &str,
    added: usize,
    removed: usize,
    review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    event_handler: &PreviewEventHandler,
    on_comments_changed: Rc<dyn Fn()>,
) -> gtk::Box {
    let diff_text = build_structured_diff_text(path, old_text, new_text);
    build_interactive_diff_view_inner(
        Some(path),
        &diff_text,
        false,
        Some((added, removed)),
        review_comments,
        event_handler,
        on_comments_changed,
    )
}

pub(in crate::ui::preview_pane) fn build_interactive_diff_view(
    rel_path: Option<&str>,
    diff_text: &str,
    allow_hunk_ops: bool,
    review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    event_handler: &PreviewEventHandler,
    on_comments_changed: Rc<dyn Fn()>,
) -> gtk::Box {
    build_interactive_diff_view_inner(
        rel_path,
        diff_text,
        allow_hunk_ops,
        None,
        review_comments,
        event_handler,
        on_comments_changed,
    )
}

fn build_interactive_diff_view_inner(
    rel_path: Option<&str>,
    diff_text: &str,
    allow_hunk_ops: bool,
    override_stats: Option<(usize, usize)>,
    review_comments: Rc<RefCell<Vec<GitReviewComment>>>,
    event_handler: &PreviewEventHandler,
    on_comments_changed: Rc<dyn Fn()>,
) -> gtk::Box {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    let doc = Rc::new(parse_unified_diff_doc(diff_text));
    let parsed_added: usize = doc.files.iter().map(|f| f.added).sum();
    let parsed_removed: usize = doc.files.iter().map(|f| f.removed).sum();
    let (total_added, total_removed) = match override_stats {
        Some((a, r)) if parsed_added == 0 && parsed_removed == 0 => (a, r),
        _ => (parsed_added, parsed_removed),
    };

    // Top Diff Toolbar: stats (+N -M), Unified <-> Split toggle, Filter SearchEntry, Send comments button
    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "diff-toolbar"])
        .build();

    let stats_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    if total_added > 0 {
        stats_box.append(
            &gtk::Label::builder()
                .label(format!("+{total_added}"))
                .css_classes(["diff-stat-add"])
                .build(),
        );
    }
    if total_removed > 0 {
        stats_box.append(
            &gtk::Label::builder()
                .label(format!("-{total_removed}"))
                .css_classes(["diff-stat-del"])
                .build(),
        );
    }
    if total_added == 0 && total_removed == 0 {
        stats_box.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.diff.zero_edits"))
                .css_classes(["caption", "dim-label"])
                .build(),
        );
    }
    toolbar.append(&stats_box);

    let mode_switch = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-switcher", "preview-mode-switch"])
        .build();
    let unified_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.diff.mode_unified"))
        .active(true)
        .focus_on_click(false)
        .css_classes(["flat", "preview-icon-tab", "preview-mode-btn", "caption"])
        .build();
    let split_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.diff.mode_split"))
        .focus_on_click(false)
        .css_classes(["flat", "preview-icon-tab", "preview-mode-btn", "caption"])
        .build();
    split_btn.set_group(Some(&unified_btn));
    mode_switch.append(&unified_btn);
    mode_switch.append(&split_btn);
    toolbar.append(&mode_switch);

    let filter_entry = gtk::SearchEntry::builder()
        .placeholder_text(i18n::t("preview.diff.filter_placeholder"))
        .hexpand(true)
        .css_classes(["preview-search-entry"])
        .build();
    toolbar.append(&filter_entry);

    let send_comments_btn = gtk::Button::builder()
        .label(i18n::tn("preview.review.send", 0))
        .visible(false)
        .focus_on_click(false)
        .css_classes(["suggested-action", "caption"])
        .build();
    toolbar.append(&send_comments_btn);

    root.append(&toolbar);

    if doc.files.is_empty() && doc.preamble.is_empty() {
        root.append(&build_empty_placeholder(
            "agy-git-diff-symbolic",
            i18n::t("preview.diff.empty_title"),
            i18n::t("preview.diff.empty_desc"),
        ));
        return root;
    }

    let state = DiffViewerState {
        review_comments: Rc::clone(&review_comments),
        on_comments_changed: Rc::clone(&on_comments_changed),
        send_comments_btn: send_comments_btn.clone(),
        last_btn_count: Rc::new(Cell::new(None)),
        slots: Rc::new(RefCell::new(Vec::new())),
        slot_index: Rc::new(RefCell::new(HashMap::new())),
        active_slots: Rc::new(RefCell::new(Vec::new())),
    };

    {
        let rc = Rc::clone(&review_comments);
        let eh = Rc::clone(event_handler);
        send_comments_btn.connect_clicked(move |_| {
            let prompt = format_review_comments_prompt(&rc.borrow());
            if !prompt.is_empty() {
                emit_preview_event(&eh, PreviewEvent::SendReviewComments { prompt });
            }
        });
    }

    let filter_items: Rc<RefCell<Vec<FilterFileItem>>> = Rc::new(RefCell::new(Vec::new()));

    // Unified view body
    let unified_root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(10)
        .margin_end(10)
        .build();

    if !doc.preamble.is_empty() {
        unified_root.append(&build_commit_preamble_card(&doc.preamble));
    }

    let unified_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&unified_root)
        .build();

    // Split (Side-by-Side) view body: populated lazily on first Split toggle so initial
    // Unified opening avoids duplicating widgets or running side-by-side diff alignment.
    let split_left_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(8)
        .margin_end(4)
        .build();
    let split_right_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(4)
        .margin_end(8)
        .build();

    let split_left_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&split_left_box)
        .build();
    let split_right_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&split_right_box)
        .build();

    wire_synchronized_scrolling(&split_left_scroll, &split_right_scroll);

    let split_container = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .homogeneous(true)
        .spacing(2)
        .vexpand(true)
        .hexpand(true)
        .build();
    split_container.append(&split_left_scroll);
    split_container.append(&split_right_scroll);

    let hunk_ops_allowed =
        allow_hunk_ops && rel_path.is_some_and(|rp| !rp.starts_with("commit:"));
    let rel_path_owned = rel_path.map(str::to_string);
    let hunk_rel_path = rel_path
        .filter(|p| !p.starts_with("commit:"))
        .map(str::to_string);

    let mut rendered_lines = 0usize;
    let mut truncated_notice: Option<usize> = None;

    for file in &doc.files {
        let effective_comment_path =
            effective_comment_rel_path(rel_path_owned.as_deref(), file);

        let unified_file = build_unified_file_card(
            file,
            &effective_comment_path,
            hunk_rel_path.as_deref(),
            hunk_ops_allowed,
            &state,
            event_handler,
            &mut rendered_lines,
            &mut truncated_notice,
        );
        unified_root.append(&unified_file.card);

        filter_items.borrow_mut().push(FilterFileItem {
            card_widgets: vec![unified_file.card.upcast()],
            hunks: unified_file.hunks,
        });
    }

    if let Some(total_skipped) = truncated_notice {
        unified_root.append(&build_truncation_notice_label(total_skipped));
    }

    let body_stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::None)
        .vexpand(true)
        .hexpand(true)
        .build();
    body_stack.add_named(&unified_scroller, Some("unified"));
    body_stack.add_named(&split_container, Some("split"));
    body_stack.set_visible_child_name("unified");
    root.append(&body_stack);

    let split_built = Rc::new(Cell::new(false));

    {
        let stack = body_stack.clone();
        let st = state.clone();
        unified_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                stack.set_visible_child_name("unified");
                st.sync_comments();
            }
        });
    }
    {
        let stack = body_stack.clone();
        let st = state.clone();
        let split_built_flag = Rc::clone(&split_built);
        let doc = Rc::clone(&doc);
        let left_box = split_left_box.clone();
        let right_box = split_right_box.clone();
        let rel_path_for_split = rel_path_owned.clone();
        let hunk_rel_for_split = hunk_rel_path.clone();
        let eh = Rc::clone(event_handler);
        let items = Rc::clone(&filter_items);
        let filter_weak = filter_entry.downgrade();
        split_btn.connect_toggled(move |btn| {
            if !btn.is_active() {
                return;
            }
            if !split_built_flag.replace(true) {
                if !doc.preamble.is_empty() {
                    let p_left = build_commit_preamble_card(&doc.preamble);
                    let p_right = build_commit_preamble_card(&doc.preamble);
                    let sg = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
                    sg.add_widget(&p_left);
                    sg.add_widget(&p_right);
                    left_box.append(&p_left);
                    right_box.append(&p_right);
                }
                let mut split_rendered_rows = 0usize;
                let mut split_truncated: Option<usize> = None;
                let mut split_filter_items = Vec::with_capacity(doc.files.len());
                for file in &doc.files {
                    let effective_comment_path =
                        effective_comment_rel_path(rel_path_for_split.as_deref(), file);
                    let split_file = build_split_file_pair(
                        file,
                        &effective_comment_path,
                        hunk_rel_for_split.as_deref(),
                        hunk_ops_allowed,
                        &st,
                        &eh,
                        &mut split_rendered_rows,
                        &mut split_truncated,
                    );
                    left_box.append(&split_file.left_card);
                    right_box.append(&split_file.right_card);
                    if split_file.left_card.is_visible() {
                        split_filter_items.push(FilterFileItem {
                            card_widgets: vec![
                                split_file.left_card.upcast(),
                                split_file.right_card.upcast(),
                            ],
                            hunks: split_file.hunks,
                        });
                    }
                }
                if let Some(total_skipped) = split_truncated {
                    let l_note = build_truncation_notice_label(total_skipped);
                    let r_note = build_truncation_notice_label(total_skipped);
                    let sg = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
                    sg.add_widget(&l_note);
                    sg.add_widget(&r_note);
                    left_box.append(&l_note);
                    right_box.append(&r_note);
                }
                if let Some(q) = filter_weak
                    .upgrade()
                    .map(|e| e.text().trim().to_lowercase())
                    .filter(|q| !q.is_empty())
                {
                    apply_diff_line_filter(&split_filter_items, &q);
                }
                items.borrow_mut().extend(split_filter_items);
            }
            stack.set_visible_child_name("split");
            st.sync_comments();
        });
    }

    // Refresh comment cards when widget maps (e.g. if comments were deleted in GitPanel while tab was inactive)
    {
        let st = state.clone();
        root.connect_map(move |_| {
            st.sync_comments();
        });
    }

    // Debounced live line filtering
    let filter_timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    {
        let items_weak = Rc::downgrade(&filter_items);
        let timer_ref = Rc::clone(&filter_timer);
        filter_entry.connect_search_changed(move |entry| {
            if let Some(id) = timer_ref.borrow_mut().take() {
                id.remove();
            }
            let query = entry.text().trim().to_lowercase();
            let items_weak = items_weak.clone();
            let timer_clear = Rc::downgrade(&timer_ref);
            let id = glib::timeout_add_local_once(
                Duration::from_millis(DIFF_FILTER_DEBOUNCE_MS),
                move || {
                    if let Some(t) = timer_clear.upgrade() {
                        t.borrow_mut().take();
                    }
                    if let Some(items) = items_weak.upgrade() {
                        apply_diff_line_filter(&items.borrow(), &query);
                    }
                },
            );
            *timer_ref.borrow_mut() = Some(id);
        });
    }

    // Cancel pending filter timer and drop slot/widget cycles when tab closes
    {
        let timer_ref = Rc::clone(&filter_timer);
        let items = Rc::clone(&filter_items);
        let st = state.clone();
        root.connect_destroy(move |_| {
            if let Some(id) = timer_ref.borrow_mut().take() {
                id.remove();
            }
            items.borrow_mut().clear();
            st.clear_slots();
        });
    }

    state.sync_comments();
    root
}

fn wire_synchronized_scrolling(left: &gtk::ScrolledWindow, right: &gtk::ScrolledWindow) {
    let syncing = Rc::new(Cell::new(false));
    let left_v = left.vadjustment();
    let right_v = right.vadjustment();

    {
        let guard = Rc::clone(&syncing);
        let peer = right_v.clone();
        left_v.connect_value_changed(move |adj| {
            if guard.get() {
                return;
            }
            guard.set(true);
            peer.set_value(adj.value());
            guard.set(false);
        });
    }
    {
        let guard = Rc::clone(&syncing);
        let peer = left_v;
        right_v.connect_value_changed(move |adj| {
            if guard.get() {
                return;
            }
            guard.set(true);
            peer.set_value(adj.value());
            guard.set(false);
        });
    }
}

fn effective_comment_rel_path(rel_path: Option<&str>, file: &ParsedDiffFile) -> String {
    rel_path
        .filter(|p| !p.starts_with("commit:") && !p.is_empty())
        .unwrap_or_else(|| {
            if file.display_path.is_empty() {
                "diff"
            } else {
                file.display_path.as_str()
            }
        })
        .to_string()
}

fn build_truncation_notice_label(total_skipped: usize) -> gtk::Label {
    let note_text = i18n::tf(
        "preview.diff.truncation_notice",
        &[
            ("shown", &MAX_RENDERED_DIFF_LINES.to_string()),
            ("skipped", &total_skipped.to_string()),
        ],
    );
    gtk::Label::builder()
        .label(&note_text)
        .css_classes(["caption", "dim-label"])
        .build()
}

fn apply_diff_line_filter(files: &[FilterFileItem], query: &str) {
    let empty = query.is_empty();
    for file in files {
        let mut any_file_match = empty || file.hunks.is_empty();
        for hunk in &file.hunks {
            let mut any_hunk_match = empty;
            for line in &hunk.lines {
                let matched = empty || line.search_text.contains(query);
                if matched {
                    any_hunk_match = true;
                    any_file_match = true;
                }
                for w in &line.widgets {
                    if w.is_visible() != matched {
                        w.set_visible(matched);
                    }
                }
            }
            for hw in &hunk.header_widgets {
                if hw.is_visible() != any_hunk_match {
                    hw.set_visible(any_hunk_match);
                }
            }
        }
        for cw in &file.card_widgets {
            if cw.is_visible() != any_file_match {
                cw.set_visible(any_file_match);
            }
        }
    }
}

fn build_commit_preamble_card(preamble: &[String]) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes(["step-card"])
        .build();
    let text = preamble.join("\n");
    let lbl = gtk::Label::builder()
        .label(&text)
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["caption", "monospace"])
        .build();
    card.append(&lbl);
    card
}

struct BuiltUnifiedFile {
    card: gtk::Box,
    hunks: Vec<FilterHunkItem>,
}

#[allow(clippy::too_many_arguments)]
fn build_unified_file_card(
    file: &ParsedDiffFile,
    comment_rel_path: &str,
    hunk_rel_path: Option<&str>,
    allow_hunk_ops: bool,
    state: &DiffViewerState,
    event_handler: &PreviewEventHandler,
    rendered_lines: &mut usize,
    truncated_notice: &mut Option<usize>,
) -> BuiltUnifiedFile {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["diff-file-card"])
        .build();

    card.append(&build_file_header_bar(file));

    if file.is_binary {
        card.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.diff.binary_label"))
                .halign(gtk::Align::Start)
                .margin_top(8)
                .margin_bottom(8)
                .margin_start(10)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        return BuiltUnifiedFile {
            card,
            hunks: Vec::new(),
        };
    }

    if file.hunks.is_empty() {
        card.append(
            &gtk::Label::builder()
                .label(i18n::t("preview.diff.metadata_only_label"))
                .halign(gtk::Align::Start)
                .margin_top(8)
                .margin_bottom(8)
                .margin_start(10)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        return BuiltUnifiedFile {
            card,
            hunks: Vec::new(),
        };
    }

    let mut filter_hunks = Vec::new();
    for hunk in &file.hunks {
        if *rendered_lines >= MAX_RENDERED_DIFF_LINES {
            *truncated_notice = Some(truncated_notice.unwrap_or(0) + hunk.lines.len());
            continue;
        }
        let hunk_bar = build_hunk_header_bar(
            hunk,
            &file.header_lines,
            hunk_rel_path,
            allow_hunk_ops,
            event_handler,
        );
        card.append(&hunk_bar);

        let mut filter_lines = Vec::new();
        for line in &hunk.lines {
            if *rendered_lines >= MAX_RENDERED_DIFF_LINES {
                *truncated_notice = Some(truncated_notice.unwrap_or(0) + 1);
                continue;
            }
            *rendered_lines += 1;

            let (slot_box, search_text) =
                build_unified_line_slot(comment_rel_path, line, state);
            card.append(&slot_box);
            filter_lines.push(FilterLineItem {
                search_text,
                widgets: vec![slot_box.upcast()],
            });
        }

        filter_hunks.push(FilterHunkItem {
            header_widgets: vec![hunk_bar.upcast()],
            lines: filter_lines,
        });
    }

    BuiltUnifiedFile {
        card,
        hunks: filter_hunks,
    }
}

fn build_file_header_bar(file: &ParsedDiffFile) -> gtk::Box {
    let hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .css_classes(["diff-file-header"])
        .build();

    let name = if file.display_path.is_empty() {
        "diff"
    } else {
        file.display_path.as_str()
    };
    hdr.append(
        &gtk::Label::builder()
            .label(name)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["caption", "heading", "monospace"])
            .build(),
    );
    if file.added > 0 {
        hdr.append(
            &gtk::Label::builder()
                .label(format!("+{}", file.added))
                .css_classes(["diff-stat-add"])
                .build(),
        );
    }
    if file.removed > 0 {
        hdr.append(
            &gtk::Label::builder()
                .label(format!("-{}", file.removed))
                .css_classes(["diff-stat-del"])
                .build(),
        );
    }
    hdr
}

fn build_hunk_header_bar(
    hunk: &DiffHunk,
    file_header: &[String],
    hunk_rel_path: Option<&str>,
    allow_hunk_ops: bool,
    event_handler: &PreviewEventHandler,
) -> gtk::Box {
    let bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["diff-hunk-bar"])
        .build();

    let lbl = gtk::Label::builder()
        .label(&hunk.header)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label", "monospace"])
        .build();
    bar.append(&lbl);

    if allow_hunk_ops && let Some(rp) = hunk_rel_path {
        let patch = build_single_hunk_patch(file_header, hunk);
        let actions = [
            (
                i18n::t("preview.diff.hunk_stage"),
                i18n::t("preview.diff.hunk_stage_tip"),
                GitHunkAction::Stage,
            ),
            (
                i18n::t("preview.diff.hunk_unstage"),
                i18n::t("preview.diff.hunk_unstage_tip"),
                GitHunkAction::Unstage,
            ),
            (
                i18n::t("preview.diff.hunk_revert"),
                i18n::t("preview.diff.hunk_revert_tip"),
                GitHunkAction::Revert,
            ),
        ];
        for (title, tip, action) in actions {
            let btn = gtk::Button::builder()
                .label(title)
                .tooltip_text(tip)
                .focus_on_click(false)
                .css_classes(["flat", "caption", "diff-hunk-btn"])
                .build();
            let eh = Rc::clone(event_handler);
            let rel = rp.to_string();
            let patch_c = patch.clone();
            btn.connect_clicked(move |_| {
                emit_preview_event(
                    &eh,
                    PreviewEvent::ApplyGitHunk {
                        rel_path: rel.clone(),
                        patch: patch_c.clone(),
                        action,
                    },
                );
            });
            bar.append(&btn);
        }
    }

    bar
}

fn build_unified_line_slot(
    comment_rel_path: &str,
    line: &DiffLine,
    state: &DiffViewerState,
) -> (gtk::Box, String) {
    let slot = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();

    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["diff-row"])
        .build();

    match line.kind {
        DiffLineKind::Add => row.add_css_class("diff-add"),
        DiffLineKind::Del => row.add_css_class("diff-del"),
        DiffLineKind::Context | DiffLineKind::NoNewline => {}
    }

    let old_num = line.old_line.map(|n| n.to_string()).unwrap_or_default();
    let new_num = line.new_line.map(|n| n.to_string()).unwrap_or_default();

    row.append(
        &gtk::Label::builder()
            .label(&old_num)
            .width_chars(4)
            .xalign(1.0)
            .css_classes(["diff-lineno"])
            .build(),
    );
    row.append(
        &gtk::Label::builder()
            .label(&new_num)
            .width_chars(4)
            .xalign(1.0)
            .css_classes(["diff-lineno"])
            .build(),
    );

    let (sign, can_comment, side, target_line) = match line.kind {
        DiffLineKind::Add => ("+", true, DiffCommentSide::New, line.new_line.unwrap_or(0)),
        DiffLineKind::Del => ("-", true, DiffCommentSide::Old, line.old_line.unwrap_or(0)),
        DiffLineKind::Context => (
            " ",
            true,
            DiffCommentSide::New,
            line.new_line.or(line.old_line).unwrap_or(0),
        ),
        DiffLineKind::NoNewline => ("\\", false, DiffCommentSide::New, 0),
    };

    row.append(
        &gtk::Label::builder()
            .label(sign)
            .width_chars(1)
            .xalign(0.5)
            .css_classes(["diff-sign"])
            .build(),
    );

    let comment_btn = gtk::Button::builder()
        .label("+")
        .tooltip_text(i18n::t("preview.diff.add_comment_tip"))
        .focus_on_click(false)
        .visible(can_comment && target_line > 0)
        .css_classes(["flat", "diff-comment-trigger"])
        .build();
    row.append(&comment_btn);

    let code_lbl = gtk::Label::builder()
        .label(&line.text)
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .hexpand(true)
        .selectable(true)
        .css_classes(["diff-line"])
        .build();
    row.append(&code_lbl);

    slot.append(&row);

    let cards_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_start(36)
        .margin_end(8)
        .margin_top(2)
        .margin_bottom(4)
        .visible(false)
        .build();
    slot.append(&cards_box);

    if can_comment && target_line > 0 {
        state.register_slot(CommentSlot {
            rel_path: comment_rel_path.to_string(),
            side,
            line_number: target_line,
            cards_box,
        });

        let composer_host = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .visible(false)
            .build();
        slot.append(&composer_host);

        let st = state.clone();
        let rp = comment_rel_path.to_string();
        let line_txt = line.text.clone();
        comment_btn.connect_clicked(move |_| {
            toggle_inline_composer(&composer_host, &rp, side, target_line, &line_txt, &st);
        });
    }

    (slot, line.text.to_lowercase())
}

struct BuiltSplitFile {
    left_card: gtk::Box,
    right_card: gtk::Box,
    hunks: Vec<FilterHunkItem>,
}

#[allow(clippy::too_many_arguments)]
fn build_split_file_pair(
    file: &ParsedDiffFile,
    comment_rel_path: &str,
    hunk_rel_path: Option<&str>,
    allow_hunk_ops: bool,
    state: &DiffViewerState,
    event_handler: &PreviewEventHandler,
    rendered_rows: &mut usize,
    truncated_notice: &mut Option<usize>,
) -> BuiltSplitFile {
    let left_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["diff-file-card"])
        .build();
    let right_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["diff-file-card"])
        .build();

    if *rendered_rows >= MAX_RENDERED_DIFF_LINES {
        let skipped: usize = file.hunks.iter().map(|h| h.lines.len()).sum();
        if skipped > 0 {
            *truncated_notice = Some(truncated_notice.unwrap_or(0) + skipped);
        }
        left_card.set_visible(false);
        right_card.set_visible(false);
        return BuiltSplitFile {
            left_card,
            right_card,
            hunks: Vec::new(),
        };
    }

    let hdr_sg = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
    let left_fh = build_file_header_bar(file);
    let right_fh = build_file_header_bar(file);
    hdr_sg.add_widget(&left_fh);
    hdr_sg.add_widget(&right_fh);
    left_card.append(&left_fh);
    right_card.append(&right_fh);

    if file.is_binary || file.hunks.is_empty() {
        let msg = if file.is_binary {
            i18n::t("preview.diff.binary_label")
        } else {
            i18n::t("preview.diff.metadata_only_label")
        };
        let l_lbl = gtk::Label::builder()
            .label(msg)
            .halign(gtk::Align::Start)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(10)
            .css_classes(["caption", "dim-label"])
            .build();
        let r_lbl = gtk::Label::builder()
            .label(msg)
            .halign(gtk::Align::Start)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(10)
            .css_classes(["caption", "dim-label"])
            .build();
        left_card.append(&l_lbl);
        right_card.append(&r_lbl);
        return BuiltSplitFile {
            left_card,
            right_card,
            hunks: Vec::new(),
        };
    }

    let mut filter_hunks = Vec::new();

    for hunk in &file.hunks {
        if *rendered_rows >= MAX_RENDERED_DIFF_LINES {
            *truncated_notice = Some(truncated_notice.unwrap_or(0) + hunk.lines.len());
            continue;
        }
        let hunk_sg = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
        let left_hunk_bar = build_hunk_header_bar(hunk, &file.header_lines, None, false, event_handler);
        let right_hunk_bar = build_hunk_header_bar(
            hunk,
            &file.header_lines,
            hunk_rel_path,
            allow_hunk_ops,
            event_handler,
        );
        hunk_sg.add_widget(&left_hunk_bar);
        hunk_sg.add_widget(&right_hunk_bar);
        left_card.append(&left_hunk_bar);
        right_card.append(&right_hunk_bar);

        let aligned = align_hunk_side_by_side(hunk);
        let aligned_len = aligned.len();
        let mut filter_lines = Vec::new();

        for (idx, row_pair) in aligned.into_iter().enumerate() {
            if *rendered_rows >= MAX_RENDERED_DIFF_LINES {
                *truncated_notice = Some(truncated_notice.unwrap_or(0) + (aligned_len - idx));
                break;
            }
            *rendered_rows += 1;

            let row_sg = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
            let left_slot = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(0)
                .build();
            let right_slot = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(0)
                .build();

            build_split_cell_slot(
                &left_slot,
                &row_sg,
                comment_rel_path,
                DiffCommentSide::Old,
                row_pair.left.as_ref(),
                state,
            );
            build_split_cell_slot(
                &right_slot,
                &row_sg,
                comment_rel_path,
                DiffCommentSide::New,
                row_pair.right.as_ref(),
                state,
            );

            left_card.append(&left_slot);
            right_card.append(&right_slot);

            let mut search_text = String::new();
            if let Some(l) = &row_pair.left {
                search_text.push_str(&l.text.to_lowercase());
            }
            if let Some(r) = &row_pair.right {
                if !search_text.is_empty() {
                    search_text.push('\n');
                }
                search_text.push_str(&r.text.to_lowercase());
            }

            filter_lines.push(FilterLineItem {
                search_text,
                widgets: vec![left_slot.upcast(), right_slot.upcast()],
            });
        }

        filter_hunks.push(FilterHunkItem {
            header_widgets: vec![left_hunk_bar.upcast(), right_hunk_bar.upcast()],
            lines: filter_lines,
        });
    }

    BuiltSplitFile {
        left_card,
        right_card,
        hunks: filter_hunks,
    }
}

fn build_split_cell_slot(
    slot: &gtk::Box,
    row_sg: &gtk::SizeGroup,
    comment_rel_path: &str,
    side: DiffCommentSide,
    cell: Option<&SideBySideCell>,
    state: &DiffViewerState,
) {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["diff-row"])
        .build();

    let Some(c) = cell else {
        row.add_css_class("diff-row-empty");
        row.append(
            &gtk::Label::builder()
                .label("")
                .width_chars(4)
                .css_classes(["diff-lineno"])
                .build(),
        );
        row.append(
            &gtk::Label::builder()
                .label(" ")
                .hexpand(true)
                .xalign(0.0)
                .css_classes(["diff-line"])
                .build(),
        );
        slot.append(&row);
        row_sg.add_widget(slot);
        return;
    };

    match c.kind {
        DiffLineKind::Add => row.add_css_class("diff-add"),
        DiffLineKind::Del => row.add_css_class("diff-del"),
        DiffLineKind::Context | DiffLineKind::NoNewline => {}
    }

    let line_num = c.line_num.unwrap_or(0);
    let num_str = c.line_num.map(|n| n.to_string()).unwrap_or_default();
    row.append(
        &gtk::Label::builder()
            .label(&num_str)
            .width_chars(4)
            .xalign(1.0)
            .css_classes(["diff-lineno"])
            .build(),
    );

    let comment_btn = gtk::Button::builder()
        .label("+")
        .tooltip_text(i18n::t("preview.diff.add_comment_tip"))
        .focus_on_click(false)
        .visible(line_num > 0)
        .css_classes(["flat", "diff-comment-trigger"])
        .build();
    row.append(&comment_btn);

    row.append(
        &gtk::Label::builder()
            .label(&c.text)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .hexpand(true)
            .selectable(true)
            .css_classes(["diff-line"])
            .build(),
    );
    slot.append(&row);

    let cards_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_start(18)
        .margin_end(6)
        .margin_top(2)
        .margin_bottom(4)
        .visible(false)
        .build();
    slot.append(&cards_box);
    row_sg.add_widget(slot);

    if line_num > 0 {
        state.register_slot(CommentSlot {
            rel_path: comment_rel_path.to_string(),
            side,
            line_number: line_num,
            cards_box,
        });

        let composer_host = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .visible(false)
            .build();
        slot.append(&composer_host);

        let st = state.clone();
        let rp = comment_rel_path.to_string();
        let line_txt = c.text.clone();
        comment_btn.connect_clicked(move |_| {
            toggle_inline_composer(&composer_host, &rp, side, line_num, &line_txt, &st);
        });
    }
}

fn toggle_inline_composer(
    composer_host: &gtk::Box,
    rel_path: &str,
    side: DiffCommentSide,
    line_number: usize,
    line_text: &str,
    state: &DiffViewerState,
) {
    if composer_host.is_visible() {
        composer_host.set_visible(false);
        return;
    }

    while let Some(c) = composer_host.first_child() {
        composer_host.remove(&c);
    }

    let box_el = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .margin_start(18)
        .margin_end(8)
        .margin_top(4)
        .margin_bottom(6)
        .css_classes(["diff-comment-composer"])
        .build();

    let entry = gtk::Entry::builder()
        .placeholder_text(i18n::t("preview.diff.comment_placeholder"))
        .hexpand(true)
        .build();
    let save_btn = gtk::Button::builder()
        .label(i18n::t("preview.common.save"))
        .focus_on_click(false)
        .css_classes(["suggested-action", "caption"])
        .build();
    let cancel_btn = gtk::Button::builder()
        .label(i18n::t("preview.common.cancel"))
        .focus_on_click(false)
        .css_classes(["flat", "caption"])
        .build();

    box_el.append(&entry);
    box_el.append(&save_btn);
    box_el.append(&cancel_btn);
    composer_host.append(&box_el);
    composer_host.set_visible(true);

    let do_save = {
        let host = composer_host.clone();
        let ent = entry.clone();
        let st = state.clone();
        let rp = rel_path.to_string();
        let lt = line_text.to_string();
        Rc::new(move || {
            let txt = ent.text().to_string();
            if txt.trim().is_empty() {
                return;
            }
            host.set_visible(false);
            st.add_comment(rp.clone(), side, line_number, lt.clone(), txt);
        })
    };

    {
        let cb = Rc::clone(&do_save);
        save_btn.connect_clicked(move |_| cb());
    }
    {
        let cb = Rc::clone(&do_save);
        entry.connect_activate(move |_| cb());
    }
    {
        let host = composer_host.clone();
        cancel_btn.connect_clicked(move |_| host.set_visible(false));
    }
    {
        let host = composer_host.clone();
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                host.set_visible(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        entry.add_controller(key_ctrl);
    }

    let ent_focus = entry.clone();
    glib::idle_add_local_once(move || {
        ent_focus.grab_focus();
    });
}

#[cfg(test)]
mod tests {
    use crate::state::{DiffCommentSide, GitReviewComment};

    use super::{
        DiffLineKind, align_hunk_side_by_side, build_single_hunk_patch,
        build_structured_diff_text, comment_slot_key, effective_comment_rel_path,
        format_review_comments_prompt, group_comments_by_key, parse_hunk_header,
        parse_unified_diff, parse_unified_diff_doc,
    };

    #[test]
    fn parses_multi_file_unified_diff_and_commit_preamble() {
        let raw = concat!(
            "commit 1234567890\n",
            "Author: Alice <alice@example.com>\n",
            "\n",
            "    feat: improve diff\n",
            "\n",
            " src/a.rs | 3 ++-\n",
            "\n",
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,3 +1,4 @@ fn main()\n",
            " fn main() {\n",
            "-    old();\n",
            "+    new_a();\n",
            "+    new_b();\n",
            " }\n",
            "diff --git a/src/b.rs b/src/b.rs\n",
            "new file mode 100644\n",
            "--- /dev/null\n",
            "+++ b/src/b.rs\n",
            "@@ -0,0 +1 @@\n",
            "+hello\n",
        );

        let doc = parse_unified_diff_doc(raw);
        assert!(doc.preamble.iter().any(|l| l.contains("commit 1234567890")));
        assert_eq!(doc.files.len(), 2);

        let a = &doc.files[0];
        assert_eq!(a.display_path, "src/a.rs");
        assert_eq!(a.added, 2);
        assert_eq!(a.removed, 1);
        assert_eq!(a.hunks.len(), 1);
        assert_eq!(a.hunks[0].lines.len(), 5);
        assert_eq!(a.hunks[0].lines[1].old_line, Some(2));
        assert_eq!(a.hunks[0].lines[1].new_line, None);
        assert_eq!(a.hunks[0].lines[2].new_line, Some(2));

        let b = &doc.files[1];
        assert_eq!(b.display_path, "src/b.rs");
        assert_eq!(b.added, 1);
        assert_eq!(b.removed, 0);
        assert_eq!(b.hunks[0].lines[0].kind, DiffLineKind::Add);
        assert_eq!(b.hunks[0].lines[0].new_line, Some(1));
    }

    #[test]
    fn parses_hunk_header_with_implicit_single_line_counts() {
        assert_eq!(parse_hunk_header("@@ -1 +1,3 @@ fn foo"), Some((1, 1, 1, 3)));
        assert_eq!(parse_hunk_header("@@ -4,2 +8 @@"), Some((4, 2, 8, 1)));
        assert_eq!(parse_hunk_header("not a hunk"), None);
    }

    #[test]
    fn aligns_side_by_side_blocks_with_filler_slots() {
        let raw = concat!(
            "--- a/demo.rs\n",
            "+++ b/demo.rs\n",
            "@@ -1,4 +1,5 @@\n",
            " top\n",
            "-del1\n",
            "-del2\n",
            "+add1\n",
            "+add2\n",
            "+add3\n",
            " bottom\n",
        );
        let files = parse_unified_diff(raw);
        let aligned = align_hunk_side_by_side(&files[0].hunks[0]);
        assert_eq!(aligned.len(), 5);

        // Context top
        assert_eq!(aligned[0].left.as_ref().unwrap().text, "top");
        assert_eq!(aligned[0].right.as_ref().unwrap().text, "top");

        // Paired del1/add1 and del2/add2
        assert_eq!(aligned[1].left.as_ref().unwrap().kind, DiffLineKind::Del);
        assert_eq!(aligned[1].right.as_ref().unwrap().kind, DiffLineKind::Add);
        assert_eq!(aligned[2].left.as_ref().unwrap().text, "del2");
        assert_eq!(aligned[2].right.as_ref().unwrap().text, "add2");

        // Extra add3 has empty filler on left
        assert!(aligned[3].left.is_none());
        assert_eq!(aligned[3].right.as_ref().unwrap().text, "add3");

        // Context bottom
        assert_eq!(aligned[4].left.as_ref().unwrap().line_num, Some(4));
        assert_eq!(aligned[4].right.as_ref().unwrap().line_num, Some(5));
    }

    #[test]
    fn builds_valid_single_hunk_patch_string() {
        let raw = concat!(
            "diff --git a/foo.txt b/foo.txt\n",
            "index 1111111..2222222 100644\n",
            "--- a/foo.txt\n",
            "+++ b/foo.txt\n",
            "@@ -1,2 +1,2 @@\n",
            " keep\n",
            "-old\n",
            "+new\n",
            "@@ -10,2 +10,2 @@\n",
            " keep2\n",
            "-old2\n",
            "+new2\n",
        );
        let files = parse_unified_diff(raw);
        assert_eq!(files[0].hunks.len(), 2);

        let patch = build_single_hunk_patch(&files[0].header_lines, &files[0].hunks[1]);
        assert!(patch.contains("diff --git a/foo.txt b/foo.txt\n"));
        assert!(patch.contains("--- a/foo.txt\n+++ b/foo.txt\n"));
        assert!(patch.contains("@@ -10,2 +10,2 @@\n"));
        assert!(!patch.contains("-old\n"));
        assert!(patch.ends_with('\n'));
    }

    #[test]
    fn builds_structured_diff_text_from_old_and_new() {
        let diff = build_structured_diff_text("src/lib.rs", "a\nb\n", "a\nc\n");
        let parsed = parse_unified_diff(&diff);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].display_path, "src/lib.rs");
        assert_eq!(parsed[0].added, 1);
        assert_eq!(parsed[0].removed, 1);
    }

    #[test]
    fn formats_review_comments_prompt_grouped_by_file() {
        assert_eq!(format_review_comments_prompt(&[]), "");
        let comments = vec![
            GitReviewComment {
                id: "1".into(),
                rel_path: "src/b.rs".into(),
                side: DiffCommentSide::New,
                line_number: 20,
                line_text: "    let v = parse(x);".into(),
                comment: "Проверь пустую строку".into(),
            },
            GitReviewComment {
                id: "2".into(),
                rel_path: "src/a.rs".into(),
                side: DiffCommentSide::Old,
                line_number: 8,
                line_text: "use old::Api;".into(),
                comment: "Не забудь удалить старый импорт".into(),
            },
            GitReviewComment {
                id: "3".into(),
                rel_path: "src/b.rs".into(),
                side: DiffCommentSide::New,
                line_number: 5,
                line_text: "fn init() {".into(),
                comment: "Добавь doc-комментарий".into(),
            },
        ];

        let prompt = format_review_comments_prompt(&comments);
        assert!(prompt.contains("### `src/b.rs`"));
        assert!(prompt.contains("### `src/a.rs`"));
        assert!(prompt.contains("**Line 5 (new)**: `fn init() {`"));
        assert!(prompt.contains("**Line 20 (new)**: `let v = parse(x);`"));
        assert!(prompt.contains("**Line 8 (old)**: `use old::Api;`"));
        assert!(prompt.contains("> Добавь doc-комментарий"));
        // Line 5 in src/b.rs should appear before line 20 in src/b.rs
        let pos5 = prompt.find("Line 5").unwrap();
        let pos20 = prompt.find("Line 20").unwrap();
        assert!(pos5 < pos20);
    }

    #[test]
    fn handles_deleted_files_and_no_newline_marker() {
        let raw = concat!(
            "diff --git a/old_only.txt b/old_only.txt\n",
            "deleted file mode 100644\n",
            "index 1111111..0000000\n",
            "--- a/old_only.txt\n",
            "+++ /dev/null\n",
            "@@ -1,2 +0,0 @@\n",
            "-line one\n",
            "-line two\n",
            "\\ No newline at end of file\n",
        );
        let files = parse_unified_diff(raw);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].display_path, "old_only.txt");
        assert_eq!(files[0].removed, 2);
        assert_eq!(files[0].added, 0);
        assert_eq!(files[0].hunks[0].lines.len(), 3);
        assert_eq!(files[0].hunks[0].lines[2].kind, DiffLineKind::NoNewline);

        let aligned = align_hunk_side_by_side(&files[0].hunks[0]);
        assert_eq!(aligned.len(), 2);
        assert!(aligned[0].left.is_some());
        assert!(aligned[0].right.is_none());
        assert!(aligned[1].left.is_some());
        assert!(aligned[1].right.is_none());
    }

    #[test]
    fn groups_review_comments_by_indexed_slot_key() {
        let c1 = GitReviewComment {
            id: "1".into(),
            rel_path: "src/main.rs".into(),
            side: DiffCommentSide::New,
            line_number: 42,
            line_text: "println!(\"hi\");".into(),
            comment: "first".into(),
        };
        let c2 = GitReviewComment {
            id: "2".into(),
            rel_path: "src/main.rs".into(),
            side: DiffCommentSide::New,
            line_number: 42,
            line_text: "println!(\"hi\");".into(),
            comment: "second".into(),
        };
        let c3 = GitReviewComment {
            id: "3".into(),
            rel_path: "src/main.rs".into(),
            side: DiffCommentSide::Old,
            line_number: 42,
            line_text: "old".into(),
            comment: "old side".into(),
        };
        let grouped = group_comments_by_key(&[c1, c2, c3]);
        assert_eq!(grouped.len(), 2);
        assert_eq!(
            grouped
                .get(&comment_slot_key("src/main.rs", DiffCommentSide::New, 42))
                .map(Vec::len),
            Some(2)
        );
        assert_eq!(
            grouped
                .get(&comment_slot_key("src/main.rs", DiffCommentSide::Old, 42))
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn effective_comment_rel_path_handles_commit_and_empty_paths() {
        let files = parse_unified_diff(
            "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n",
        );
        let file = &files[0];
        assert_eq!(
            effective_comment_rel_path(Some("commit:abc123"), file),
            "src/lib.rs"
        );
        assert_eq!(effective_comment_rel_path(Some(""), file), "src/lib.rs");
        assert_eq!(
            effective_comment_rel_path(Some("override/path.rs"), file),
            "override/path.rs"
        );
    }
}
