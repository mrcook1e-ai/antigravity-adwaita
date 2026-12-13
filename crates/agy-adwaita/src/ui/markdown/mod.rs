mod blocks;
mod cards;
mod inline;
mod pacer;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk::prelude::*;
use pulldown_cmark::{HeadingLevel, Options, Parser};

use crate::state::PreviewItem;
use crate::ui::code_block::CodeBlockWidget;

use blocks::{attach_link_handler, build_markup_label, render_markdown_blocks_with_lookup};
use inline::{
    RefLookup, ReferenceMap, UnresolvedRefTracker, collect_reference_definitions,
    extract_refs_from_parser, try_extract_simple_text_block_with_lookup,
};
use pacer::{
    detect_open_fenced_code, has_potential_closing_fence, split_top_level_blocks_with_refs,
    take_smooth_slice,
};

#[cfg(test)]
#[allow(unused_imports)]
pub use inline::inline_markdown_to_pango;
#[allow(unused_imports)]
pub use inline::{InlineMarkupBuilder, escape_pango_markup};
#[allow(unused_imports)]
pub use pacer::{
    TopBlockSpan, parse_single_code_block, split_top_level_blocks, streaming_commit_count,
    take_smooth_prefix,
};

const COMPLEX_TAIL_THROTTLE: Duration = Duration::from_millis(90);
const PENDING_COMPACT_MIN_BYTES: usize = 8192;

/// Shared callbacks passed from `MainWindow` into rendered Markdown widgets.
#[derive(Clone)]
pub struct MarkdownCallbacks {
    pub on_toast: Rc<dyn Fn(&str)>,
    pub on_open_uri: Rc<dyn Fn(&str)>,
    pub on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    /// Optional inline visual diagram/formula renderer used only inside the right-hand
    /// `Просмотр` Markdown viewer (kept `None` in the chat feed so chat stays 100% WebView-free).
    pub render_inline_diagram: Option<Rc<dyn Fn(&str, &str) -> Option<gtk::Widget>>>,
    pub session_cwd: Option<PathBuf>,
    pub code_line_numbers: Rc<Cell<bool>>,
}

pub(super) fn md_options() -> Options {
    // Deliberately omit ENABLE_SUBSCRIPT (`~`) and ENABLE_SUPERSCRIPT (`^`):
    // agents constantly write `~5–10 люкс`, `~/.config`, and `^1.0` in tables and prose,
    // while explicit HTML `<sub>`/`<sup>` and LaTeX `$x^2$` / `$H_2O$` remain supported.
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
}

enum TailKind {
    None,
    Label {
        label: gtk::Label,
        heading: Option<HeadingLevel>,
        has_link_handler: bool,
    },
    Code {
        start_in_raw: usize,
        code: CodeBlockWidget,
    },
    Widgets(Vec<gtk::Widget>),
}

#[derive(Debug, Clone, Copy)]
struct OpenFenceState {
    start_in_raw: usize,
    fence_char: u8,
    fence_len: usize,
    body_abs_start: usize,
}

trait MarkdownRenderSink {
    fn reset_all(&mut self);
    fn clear_tail(&mut self);
    fn commit_code_in_place(&mut self, abs_start: usize, info: &str, body: &str) -> bool;
    fn commit_block(
        &mut self,
        block_src: &str,
        refs: RefLookup<'_>,
        unresolved_out: Option<&mut UnresolvedRefTracker>,
    );
    fn update_tail_code(&mut self, abs_start: usize, info: &str, body: &str);
    fn append_tail_code_fast(&mut self, abs_start: usize, body: &str) -> bool;
    fn update_tail_label(&mut self, heading: Option<HeadingLevel>, markup: &str);
    fn update_tail_widgets(&mut self, block_src: &str, refs: RefLookup<'_>);
    fn is_tail_code_at(&self, abs_start: usize) -> bool;
    fn is_tail_widgets(&self) -> bool;
}

struct GtkRenderSink<'a> {
    container: &'a gtk::Box,
    callbacks: &'a MarkdownCallbacks,
    tail: &'a mut TailKind,
}

impl MarkdownRenderSink for GtkRenderSink<'_> {
    fn reset_all(&mut self) {
        clear_tail_widgets(self.container, self.tail);
        while let Some(child) = self.container.first_child() {
            self.container.remove(&child);
        }
    }

    fn clear_tail(&mut self) {
        clear_tail_widgets(self.container, self.tail);
    }

    fn commit_code_in_place(&mut self, abs_start: usize, info: &str, body: &str) -> bool {
        if let TailKind::Code {
            start_in_raw,
            mut code,
        } = std::mem::replace(self.tail, TailKind::None)
        {
            if start_in_raw == abs_start {
                code.update(info, body);
                // Widget stays in `self.container` untouched; dropping `CodeBlockWidget`
                // keeps the GTK widget alive inside `self.container`.
                return true;
            }
            self.container.remove(code.widget());
        }
        false
    }

    fn commit_block(
        &mut self,
        block_src: &str,
        refs: RefLookup<'_>,
        unresolved_out: Option<&mut UnresolvedRefTracker>,
    ) {
        let built =
            render_markdown_blocks_with_lookup(block_src, self.callbacks, 0, refs, unresolved_out);
        for w in built {
            self.container.append(&w);
        }
    }

    fn update_tail_code(&mut self, abs_start: usize, info: &str, body: &str) {
        if let TailKind::Code {
            start_in_raw,
            code,
        } = self.tail
            && *start_in_raw == abs_start
        {
            code.update(info, body);
            return;
        }
        clear_tail_widgets(self.container, self.tail);
        let code_widget = CodeBlockWidget::new(
            info,
            body,
            self.callbacks.code_line_numbers.get(),
            Rc::clone(&self.callbacks.on_toast),
            self.callbacks.on_preview.clone(),
        );
        self.container.append(code_widget.widget());
        *self.tail = TailKind::Code {
            start_in_raw: abs_start,
            code: code_widget,
        };
    }

    fn append_tail_code_fast(&mut self, abs_start: usize, body: &str) -> bool {
        if let TailKind::Code {
            start_in_raw,
            code,
        } = self.tail
            && *start_in_raw == abs_start
        {
            code.append_streaming_body(body);
            return true;
        }
        false
    }

    fn update_tail_label(&mut self, heading: Option<HeadingLevel>, markup: &str) {
        if let TailKind::Label {
            label,
            heading: prev_heading,
            has_link_handler,
        } = self.tail
            && *prev_heading == heading
        {
            label.set_markup(markup);
            if !*has_link_handler && markup.contains("<a ") {
                attach_link_handler(label, &self.callbacks.on_open_uri);
                *has_link_handler = true;
            }
            return;
        }
        clear_tail_widgets(self.container, self.tail);
        let has_link_handler = markup.contains("<a ");
        let label = build_markup_label(markup, heading, &self.callbacks.on_open_uri);
        self.container.append(&label);
        *self.tail = TailKind::Label {
            label,
            heading,
            has_link_handler,
        };
    }

    fn update_tail_widgets(&mut self, block_src: &str, refs: RefLookup<'_>) {
        clear_tail_widgets(self.container, self.tail);
        let built =
            render_markdown_blocks_with_lookup(block_src, self.callbacks, 0, refs, None);
        for w in &built {
            self.container.append(w);
        }
        *self.tail = TailKind::Widgets(built);
    }

    fn is_tail_code_at(&self, abs_start: usize) -> bool {
        matches!(
            *self.tail,
            TailKind::Code { start_in_raw, .. } if start_in_raw == abs_start
        )
    }

    fn is_tail_widgets(&self) -> bool {
        matches!(*self.tail, TailKind::Widgets(_))
    }
}

/// Pure-Rust incremental Markdown streaming planner shared by `MarkdownView` and stress tests.
#[derive(Default)]
struct MarkdownStreamCore {
    raw_markdown: String,
    pending_text: String,
    pending_offset: usize,
    committed_offset: usize,
    committed_refs: ReferenceMap,
    tail_refs: ReferenceMap,
    unresolved_committed_refs: UnresolvedRefTracker,
    ref_scan_line_start: usize,
    in_ref_candidate_block: bool,
    tail_refs_dirty: bool,
    open_fence: Option<OpenFenceState>,
    raw_len_at_last_reconcile: usize,
    last_complex_tail_rebuild: Option<Instant>,
    tail_widgets_dirty: bool,
}

impl MarkdownStreamCore {
    fn new() -> Self {
        Self::default()
    }

    fn push_chunk(&mut self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        if self.pending_offset >= self.pending_text.len() {
            self.pending_text.clear();
            self.pending_offset = 0;
        }
        self.pending_text.push_str(chunk);
    }

    fn has_pending(&self) -> bool {
        self.pending_offset < self.pending_text.len() || self.tail_widgets_dirty
    }

    fn compact_pending_if_needed(&mut self) {
        if self.pending_offset >= self.pending_text.len() {
            self.pending_text.clear();
            self.pending_offset = 0;
        } else if self.pending_offset >= PENDING_COMPACT_MIN_BYTES
            && self.pending_offset * 2 >= self.pending_text.len()
        {
            self.pending_text.drain(..self.pending_offset);
            self.pending_offset = 0;
        }
    }

    fn step_smooth(&mut self, sink: &mut impl MarkdownRenderSink) -> bool {
        let piece = take_smooth_slice(&self.pending_text, &mut self.pending_offset);
        if !piece.is_empty() {
            self.raw_markdown.push_str(piece);
            self.compact_pending_if_needed();
            self.reconcile(false, false, sink);
        } else if self.tail_widgets_dirty
            && self
                .last_complex_tail_rebuild
                .is_none_or(|t| t.elapsed() >= COMPLEX_TAIL_THROTTLE)
        {
            self.reconcile(false, true, sink);
        }
        self.has_pending()
    }

    fn flush(&mut self, sink: &mut impl MarkdownRenderSink) {
        let rem = self.pending_text.get(self.pending_offset..).unwrap_or("");
        if rem.is_empty() && !self.tail_widgets_dirty {
            return;
        }
        if !rem.is_empty() {
            self.raw_markdown.push_str(rem);
            self.pending_text.clear();
            self.pending_offset = 0;
        }
        self.reconcile(false, true, sink);
    }

    fn finish(&mut self, sink: &mut impl MarkdownRenderSink) {
        let rem = self.pending_text.get(self.pending_offset..).unwrap_or("");
        if !rem.is_empty() {
            self.raw_markdown.push_str(rem);
            self.pending_text.clear();
            self.pending_offset = 0;
        }
        self.reconcile(true, true, sink);
    }

    fn scan_ref_candidates(&mut self) {
        if self.ref_scan_line_start > self.raw_markdown.len()
            || !self.raw_markdown.is_char_boundary(self.ref_scan_line_start)
        {
            self.ref_scan_line_start = self.raw_markdown.len();
            return;
        }
        let mut cursor = self.ref_scan_line_start;
        while cursor < self.raw_markdown.len() {
            let rem = &self.raw_markdown[cursor..];
            let (line, next_cursor, has_nl) = match rem.find('\n') {
                Some(nl) => (&rem[..nl], cursor + nl + 1, true),
                None => (rem, cursor, false),
            };
            let trimmed_spaces = line.trim_start_matches(' ');
            let leading_spaces = line.len() - trimmed_spaces.len();
            if trimmed_spaces.trim().is_empty() {
                if self.in_ref_candidate_block {
                    self.tail_refs_dirty = true;
                }
                self.in_ref_candidate_block = false;
            } else if leading_spaces <= 3
                && trimmed_spaces.starts_with('[')
                && trimmed_spaces.contains("]:")
            {
                self.in_ref_candidate_block = true;
                self.tail_refs_dirty = true;
            } else if self.in_ref_candidate_block {
                self.tail_refs_dirty = true;
            }

            if has_nl {
                self.ref_scan_line_start = next_cursor;
                cursor = next_cursor;
            } else {
                break;
            }
        }
    }

    fn advance_ref_scan_past_newlines(&mut self) {
        if let Some(last_nl) = self.raw_markdown[self.ref_scan_line_start..].rfind('\n') {
            self.ref_scan_line_start += last_nl + 1;
        }
    }

    fn reconcile(
        &mut self,
        finished: bool,
        force_immediate: bool,
        sink: &mut impl MarkdownRenderSink,
    ) {
        if self.committed_offset > self.raw_markdown.len()
            || !self.raw_markdown.is_char_boundary(self.committed_offset)
        {
            return;
        }

        let prev_raw_len = self
            .raw_len_at_last_reconcile
            .min(self.raw_markdown.len());
        self.raw_len_at_last_reconcile = self.raw_markdown.len();

        // Fast path for streaming inside an already-open top-level fenced code block:
        // avoid O(B²) pulldown-cmark reparsing while no closing fence can exist.
        if !finished
            && let Some(fence) = self.open_fence
            && sink.is_tail_code_at(fence.start_in_raw)
        {
            let delta_since_prev = &self.raw_markdown[prev_raw_len..];
            let scan_from = last_line_start(&self.raw_markdown, prev_raw_len, fence.body_abs_start);
            if !delta_since_prev.contains('\r')
                && !has_potential_closing_fence(
                    &self.raw_markdown[scan_from..],
                    fence.fence_char,
                    fence.fence_len,
                )
                && sink.append_tail_code_fast(
                    fence.start_in_raw,
                    &self.raw_markdown[fence.body_abs_start..],
                )
            {
                self.advance_ref_scan_past_newlines();
                self.tail_widgets_dirty = false;
                return;
            }
        }

        self.scan_ref_candidates();
        self.open_fence = None;

        let tail_slice = &self.raw_markdown[self.committed_offset..];
        if tail_slice.is_empty() {
            if finished {
                sink.clear_tail();
                self.tail_widgets_dirty = false;
            }
            return;
        }

        if !finished
            && !force_immediate
            && !self.tail_refs_dirty
            && sink.is_tail_widgets()
            && tail_slice.len() > 2048
            && !self.raw_markdown[prev_raw_len..].contains('\n')
            && !self.raw_markdown[prev_raw_len..].contains('>')
            && self
                .last_complex_tail_rebuild
                .is_some_and(|t| t.elapsed() < COMPLEX_TAIL_THROTTLE)
        {
            self.tail_widgets_dirty = true;
            return;
        }

        let check_refs = self.tail_refs_dirty || (finished && self.in_ref_candidate_block);
        let mut tail_refs_changed = false;
        let blocks = if check_refs {
            let mut next_tail_refs = ReferenceMap::new();
            let parsed_blocks =
                split_top_level_blocks_with_refs(tail_slice, Some(&mut next_tail_refs));
            let ref_line_ready =
                finished || !self.in_ref_candidate_block || tail_slice.ends_with('\n');
            if self.committed_offset > 0
                && ref_line_ready
                && self
                    .unresolved_committed_refs
                    .changed_against(&self.committed_refs, &next_tail_refs)
            {
                sink.reset_all();
                self.committed_offset = 0;
                self.committed_refs.clear();
                self.tail_refs.clear();
                self.unresolved_committed_refs.clear();
                self.tail_widgets_dirty = false;
                self.last_complex_tail_rebuild = None;
                self.tail_refs_dirty = true;
                return self.reconcile(finished, force_immediate, sink);
            }
            tail_refs_changed = next_tail_refs != self.tail_refs;
            self.tail_refs = next_tail_refs;
            self.tail_refs_dirty =
                !finished && self.in_ref_candidate_block && !tail_slice.ends_with('\n');
            parsed_blocks
        } else {
            split_top_level_blocks(tail_slice)
        };

        if blocks.is_empty() {
            sink.clear_tail();
            self.tail_widgets_dirty = false;
            if finished {
                self.committed_offset = self.raw_markdown.len();
            }
            return;
        }

        let commit_count = streaming_commit_count(tail_slice, &blocks, finished);
        let base_offset = self.committed_offset;

        // 1. Finalize all closed blocks before the mutable tail
        if commit_count > 0 {
            for blk in &blocks[..commit_count] {
                let abs_start = base_offset + blk.start;
                let block_src = &tail_slice[blk.start..blk.end];

                // If the live streaming tail was this exact code block, update and promote it in-place!
                if blk.is_code_block
                    && let Some((info, body)) = parse_single_code_block(block_src)
                    && sink.commit_code_in_place(abs_start, &info, &body)
                {
                    continue;
                }

                sink.clear_tail();
                let refs = RefLookup::new(&self.committed_refs, &self.tail_refs);
                sink.commit_block(block_src, refs, Some(&mut self.unresolved_committed_refs));
            }
            self.tail_widgets_dirty = false;

            let last_committed_end = base_offset + blocks[commit_count - 1].end;
            if self.raw_markdown.is_char_boundary(last_committed_end) {
                self.committed_offset = last_committed_end;
            }

            if !self.tail_refs.is_empty() {
                let committed_part = &tail_slice[..blocks[commit_count - 1].end];
                extract_refs_from_parser(
                    &Parser::new_ext(committed_part, md_options()),
                    &mut self.committed_refs,
                );
                let remaining_tail = &self.raw_markdown[self.committed_offset..];
                self.tail_refs = collect_reference_definitions(remaining_tail);
            }
        }

        if finished {
            sink.clear_tail();
            self.tail_widgets_dirty = false;
            self.open_fence = None;
            self.committed_offset = self.raw_markdown.len();
            return;
        }

        // 2. Render or update the mutable uncommitted trailing slice
        if commit_count < blocks.len() {
            let first_uncommitted = &blocks[commit_count];
            let abs_start = base_offset + first_uncommitted.start;
            let is_single_code =
                commit_count + 1 == blocks.len() && first_uncommitted.is_code_block;
            let last_src = &self.raw_markdown[abs_start..];
            let refs = RefLookup::new(&self.committed_refs, &self.tail_refs);

            // Fast path A: streaming code block updated in-place
            if is_single_code && let Some((info, body)) = parse_single_code_block(last_src) {
                sink.update_tail_code(abs_start, &info, &body);
                if commit_count == 0
                    && blocks.len() == 1
                    && self.raw_markdown[self.committed_offset..abs_start]
                        .trim()
                        .is_empty()
                    && let Some(hdr) = detect_open_fenced_code(last_src)
                {
                    self.open_fence = Some(OpenFenceState {
                        start_in_raw: abs_start,
                        fence_char: hdr.fence_char,
                        fence_len: hdr.fence_len,
                        body_abs_start: abs_start + hdr.body_rel_start,
                    });
                }
                self.tail_widgets_dirty = false;
                return;
            }

            // Fast path B: simple trailing paragraph or heading updated in-place on the same gtk::Label
            if let Some((heading, markup)) =
                try_extract_simple_text_block_with_lookup(last_src, refs)
            {
                sink.update_tail_label(heading, &markup);
                self.tail_widgets_dirty = false;
                return;
            }

            // General path: list, blockquote, table, rule — throttle complex widget rebuilds during streaming
            if !force_immediate
                && !tail_refs_changed
                && sink.is_tail_widgets()
                && self
                    .last_complex_tail_rebuild
                    .is_some_and(|t| t.elapsed() < COMPLEX_TAIL_THROTTLE)
            {
                self.tail_widgets_dirty = true;
                return;
            }

            sink.update_tail_widgets(last_src, refs);
            self.last_complex_tail_rebuild = Some(Instant::now());
            self.tail_widgets_dirty = false;
        }
    }
}

fn last_line_start(text: &str, pos: usize, min_bound: usize) -> usize {
    let clamped = pos.min(text.len()).max(min_bound.min(text.len()));
    if clamped <= min_bound {
        return min_bound;
    }
    text[min_bound..clamped]
        .rfind('\n')
        .map_or(min_bound, |rel| min_bound + rel + 1)
}

/// Streaming native GTK4 Markdown container.
///
/// Completed top-level blocks are finalized once and never rebuilt; only the trailing
/// incomplete block updates smoothly. Streaming fenced code blocks update their
/// `sourceview5::Buffer` in-place and promote cleanly into finalized blocks.
pub struct MarkdownView {
    container: gtk::Box,
    callbacks: MarkdownCallbacks,
    tail: TailKind,
    core: MarkdownStreamCore,
}

impl MarkdownView {
    pub fn new(callbacks: MarkdownCallbacks) -> Self {
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .css_classes(["md-root"])
            .build();

        Self {
            container,
            callbacks,
            tail: TailKind::None,
            core: MarkdownStreamCore::new(),
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.container
    }

    pub fn raw_markdown(&self) -> &str {
        &self.core.raw_markdown
    }

    pub fn push_chunk(&mut self, chunk: &str) {
        self.core.push_chunk(chunk);
    }

    pub fn has_pending(&self) -> bool {
        self.core.has_pending()
    }

    /// Advances the smooth 60 FPS stream pacer by one frame.
    /// Returns `true` if more buffered characters or deferred tail flushes remain.
    pub fn step_smooth(&mut self) -> bool {
        let mut sink = GtkRenderSink {
            container: &self.container,
            callbacks: &self.callbacks,
            tail: &mut self.tail,
        };
        self.core.step_smooth(&mut sink)
    }

    pub fn flush(&mut self) {
        let mut sink = GtkRenderSink {
            container: &self.container,
            callbacks: &self.callbacks,
            tail: &mut self.tail,
        };
        self.core.flush(&mut sink);
    }

    pub fn finish(&mut self) {
        let mut sink = GtkRenderSink {
            container: &self.container,
            callbacks: &self.callbacks,
            tail: &mut self.tail,
        };
        self.core.finish(&mut sink);
    }
}

fn clear_tail_widgets(container: &gtk::Box, tail: &mut TailKind) {
    match std::mem::replace(tail, TailKind::None) {
        TailKind::None => {}
        TailKind::Label { label, .. } => container.remove(&label),
        TailKind::Code { code, .. } => container.remove(code.widget()),
        TailKind::Widgets(widgets) => {
            for w in widgets {
                container.remove(&w);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Instant;

    use pulldown_cmark::{Event, HeadingLevel, Tag, TagEnd};

    use super::blocks::render_markdown_blocks_with_lookup;
    use super::inline::{InlineMarkupBuilder, RefLookup, UnresolvedRefTracker, collect_events_with_lookup};
    use super::{MarkdownCallbacks, MarkdownRenderSink, MarkdownStreamCore, MarkdownView};

    #[derive(Default)]
    struct MockSink {
        committed_blocks: Vec<String>,
        committed_markups: Vec<String>,
        tail: MockTail,
        reset_calls: usize,
        fast_code_appends: usize,
        tail_code_updates: usize,
        tail_widget_rebuilds: usize,
    }

    #[derive(Default)]
    enum MockTail {
        #[default]
        None,
        Label(Option<HeadingLevel>, String),
        Code {
            start: usize,
            info: String,
            body: String,
        },
        Widgets(String),
    }

    impl MarkdownRenderSink for MockSink {
        fn reset_all(&mut self) {
            self.reset_calls += 1;
            self.committed_blocks.clear();
            self.committed_markups.clear();
            self.tail = MockTail::None;
        }

        fn clear_tail(&mut self) {
            self.tail = MockTail::None;
        }

        fn commit_code_in_place(&mut self, abs_start: usize, info: &str, body: &str) -> bool {
            let prev = std::mem::take(&mut self.tail);
            if let MockTail::Code { start, .. } = prev
                && start == abs_start
            {
                self.committed_blocks.push(format!("CODE:{info}:{body}"));
                return true;
            }
            false
        }

        fn commit_block(
            &mut self,
            block_src: &str,
            refs: RefLookup<'_>,
            unresolved_out: Option<&mut UnresolvedRefTracker>,
        ) {
            let events = collect_events_with_lookup(block_src, refs, unresolved_out);
            let mut builder = InlineMarkupBuilder::new();
            for ev in &events {
                match ev {
                    Event::Start(Tag::Paragraph | Tag::Heading { .. })
                    | Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => {}
                    other => builder.push_event(other),
                }
            }
            self.committed_markups.push(builder.finish());
            self.committed_blocks.push(block_src.to_string());
        }

        fn update_tail_code(&mut self, abs_start: usize, info: &str, body: &str) {
            self.tail_code_updates += 1;
            self.tail = MockTail::Code {
                start: abs_start,
                info: info.to_string(),
                body: body.to_string(),
            };
        }

        fn append_tail_code_fast(&mut self, abs_start: usize, body: &str) -> bool {
            if let MockTail::Code {
                start,
                body: cur_body,
                ..
            } = &mut self.tail
                && *start == abs_start
            {
                self.fast_code_appends += 1;
                if body.len() >= cur_body.len() {
                    cur_body.push_str(&body[cur_body.len()..]);
                } else {
                    cur_body.clear();
                    cur_body.push_str(body);
                }
                return true;
            }
            false
        }

        fn update_tail_label(&mut self, heading: Option<HeadingLevel>, markup: &str) {
            self.tail = MockTail::Label(heading, markup.to_string());
        }

        fn update_tail_widgets(&mut self, block_src: &str, _refs: RefLookup<'_>) {
            self.tail_widget_rebuilds += 1;
            self.tail = MockTail::Widgets(block_src.to_string());
        }

        fn is_tail_code_at(&self, abs_start: usize) -> bool {
            matches!(self.tail, MockTail::Code { start, .. } if start == abs_start)
        }

        fn is_tail_widgets(&self) -> bool {
            matches!(self.tail, MockTail::Widgets(_))
        }
    }

    #[test]
    fn streams_100kb_markdown_with_refs_code_and_table_linearly() {
        let mut doc = String::with_capacity(110_000);
        doc.push_str("[docs]: https://docs.example.org\n[repo]: https://repo.example.org\n\n");
        doc.push_str("# Performance Audit Report\n\n");
        for i in 0..320 {
            doc.push_str(&format!(
                "Paragraph {i}: see [documentation][docs] and [repository][repo] for details on incremental rendering.\n\n"
            ));
        }

        // 50KB fenced Rust code block containing fake `[fake]:` lines that must stay fast-pathed
        doc.push_str("```rust\n");
        for i in 0..950 {
            doc.push_str(&format!(
                "fn handler_{i}(x: usize) -> usize {{ /* [fake_{i}]: ignored */ x + {i} }}\n"
            ));
        }
        doc.push_str("```\n\n");

        // 200-row GFM table
        doc.push_str("| Row | Status | Metric |\n| --- | --- | ---: |\n");
        for r in 0..200 {
            doc.push_str(&format!("| row_{r} | ok | {}ms |\n", r % 50));
        }
        doc.push_str("\nDone streaming.\n");
        assert!(doc.len() > 100_000, "doc len was {}", doc.len());

        let mut core = MarkdownStreamCore::new();
        let mut sink = MockSink::default();

        let t0 = Instant::now();
        for chunk in doc.as_bytes().chunks(64) {
            let text = std::str::from_utf8(chunk).expect("ASCII stress doc");
            core.push_chunk(text);
            while core.pending_offset < core.pending_text.len() {
                core.step_smooth(&mut sink);
            }
        }
        core.finish(&mut sink);
        let elapsed = t0.elapsed();
        eprintln!(
            "100KB stream: len={} elapsed={elapsed:?} fast_code_appends={} tail_code_updates={} tail_widget_rebuilds={} resets={}",
            doc.len(),
            sink.fast_code_appends,
            sink.tail_code_updates,
            sink.tail_widget_rebuilds,
            sink.reset_calls
        );

        assert_eq!(core.raw_markdown, doc);
        assert!(!core.has_pending());
        assert_eq!(sink.reset_calls, 0, "no late unresolved refs existed");
        assert!(
            sink.fast_code_appends > 20,
            "expected open-fence fast-path appends, got {}",
            sink.fast_code_appends
        );
        assert!(
            sink.committed_markups
                .iter()
                .any(|m| m.contains("<a href=\"https://docs.example.org\">documentation</a>")),
            "reference link from top definition must resolve"
        );
        assert!(
            sink.committed_blocks
                .iter()
                .any(|b| b.starts_with("CODE:rust:") && b.contains("fn handler_949")),
            "finalized code block must retain full body"
        );
        assert!(
            sink.committed_blocks
                .iter()
                .any(|b| b.contains("| row_199 | ok |")),
            "200-row table must commit intact"
        );
        assert!(
            elapsed.as_millis() < 1000,
            "100KB stream took unexpectedly long: {elapsed:?}"
        );
    }

    #[test]
    fn late_reference_definition_rebuilds_only_when_committed_block_referenced_it() {
        let mut doc = String::new();
        doc.push_str("Read [late target][target] first.\n\n");
        for i in 0..80 {
            doc.push_str(&format!("Filler paragraph {i} with plain prose.\n\n"));
        }
        let late_def = "[target]: https://resolved.example.org\n";

        let mut core = MarkdownStreamCore::new();
        let mut sink = MockSink::default();
        core.push_chunk(&doc);
        core.flush(&mut sink);
        assert_eq!(sink.reset_calls, 0);
        assert!(
            !sink.committed_markups[0].contains("https://resolved.example.org"),
            "link shouldn't resolve before definition arrives"
        );

        // Stream the late definition URL char-by-char; must only rebuild once completed
        for ch in late_def.chars() {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            core.push_chunk(s);
            core.flush(&mut sink);
        }
        core.finish(&mut sink);

        assert_eq!(sink.reset_calls, 1, "expected exactly 1 clean rebuild");
        assert!(
            sink.committed_markups[0]
                .contains("<a href=\"https://resolved.example.org\">late target</a>")
        );
    }

    #[test]
    fn late_unused_reference_definition_never_rebuilds_committed_blocks() {
        let mut doc = String::new();
        for i in 0..40 {
            doc.push_str(&format!("Plain paragraph {i} with no brackets.\n\n"));
        }
        doc.push_str("[unused]: https://unused.example.org\n");

        let mut core = MarkdownStreamCore::new();
        let mut sink = MockSink::default();
        for chunk in doc.as_bytes().chunks(32) {
            core.push_chunk(std::str::from_utf8(chunk).expect("ascii"));
            while core.step_smooth(&mut sink) {}
        }
        core.finish(&mut sink);
        assert_eq!(sink.reset_calls, 0);
    }

    #[test]
    fn throttles_complex_table_rebuilds_and_flushes_dirty_tail_cleanly() {
        let mut core = MarkdownStreamCore::new();
        let mut sink = MockSink::default();

        core.push_chunk("| ColA | ColB |\n| --- | --- |\n");
        core.flush(&mut sink);
        let initial_rebuilds = sink.tail_widget_rebuilds;
        assert_eq!(initial_rebuilds, 1);

        // Rapidly stream 40 table rows inside the 90ms throttle window
        for r in 0..40 {
            core.push_chunk(&format!("| a{r} | b{r} |\n"));
            while core.step_smooth(&mut sink) {
                if core.pending_offset >= core.pending_text.len() {
                    break;
                }
            }
        }
        assert!(
            sink.tail_widget_rebuilds <= 2,
            "expected throttled rebuilds, got {}",
            sink.tail_widget_rebuilds
        );
        assert!(
            core.has_pending(),
            "dirty throttled tail must report pending until flushed"
        );

        core.flush(&mut sink);
        assert!(!core.has_pending());
        assert_eq!(sink.tail_widget_rebuilds, initial_rebuilds + 1);
        if let MockTail::Widgets(src) = &sink.tail {
            assert!(src.contains("| a39 | b39 |"));
        } else {
            panic!("expected TailKind::Widgets");
        }

        // Verify tail label & tail code fast paths update cleanly before finish
        core.push_chunk("\n\n## Trailing Heading\n\n```python\nprint(1)");
        core.flush(&mut sink);
        assert!(matches!(&sink.tail, MockTail::Code { info, .. } if info == "python"));
        core.push_chunk("\n```\n\nFinal **tail**");
        core.flush(&mut sink);
        assert!(matches!(
            &sink.tail,
            MockTail::Label(None, markup) if markup == "Final <b>tail</b>"
        ));
        core.finish(&mut sink);
        assert!(matches!(sink.tail, MockTail::None));
    }

    #[test]
    #[ignore = "Requires GTK main thread initialization (--test-threads=1)"]
    fn gtk_css_code_blocks_and_large_markdown_view_verify_cleanly() {
        libadwaita::init().expect("adw init");

        let css_errors = Rc::new(Cell::new(0usize));
        let err_c = Rc::clone(&css_errors);
        let provider = gtk4::CssProvider::new();
        provider.connect_parsing_error(move |_prov, _sec, err| {
            eprintln!("CSS parsing error: {err}");
            err_c.set(err_c.get() + 1);
        });
        provider.load_from_string(include_str!("../../style.css"));
        assert_eq!(css_errors.get(), 0, "style.css must load with 0 CSS errors");

        let cb = MarkdownCallbacks {
            on_toast: Rc::new(|_| {}),
            on_open_uri: Rc::new(|_| {}),
            on_preview: None,
            render_inline_diagram: None,
            session_cwd: None,
            code_line_numbers: Rc::new(Cell::new(false)),
        };

        let mut md = String::new();
        for i in 0..40 {
            md.push_str(&format!(
                "Section {i}: ![badge](https://img.example/{i}.svg)\n\n```rust\nfn f_{i}() {{ println!(\"{i}\"); }}\n```\n\n"
            ));
        }
        md.push_str("| A | B | C |\n| --- | --- | --- |\n");
        for r in 0..120 {
            md.push_str(&format!("| r{r} | v{r} | ok |\n"));
        }

        let t0 = Instant::now();
        let mut view = MarkdownView::new(cb.clone());
        view.push_chunk(&md);
        view.finish();
        let elapsed = t0.elapsed();
        assert!(elapsed.as_millis() < 2000, "GTK MarkdownView took {elapsed:?}");

        let _unused = render_markdown_blocks_with_lookup;
        // Verify huge -> small CodeBlockWidget highlight recovery and editable buffer cap
        let huge = "let x = 1;\n".repeat(16_000);
        let mut cw = crate::ui::code_block::CodeBlockWidget::new(
            "rust",
            &huge,
            false,
            Rc::clone(&cb.on_toast),
            None,
        );
        assert!(!cw.is_syntax_highlighted(), "huge code disables highlight");
        cw.update("rust", "fn ok() {}");
        assert!(cw.is_syntax_highlighted(), "small update re-enables highlight");

        let (_ev, eb) = crate::ui::code_block::build_editable_source_view("rust", &huge, true);
        assert!(
            !sourceview5::prelude::BufferExt::is_highlight_syntax(&eb),
            "editable buffer >128KB must disable syntax highlighting"
        );

        // Toggle Adwaita dark/light scheme to verify shared DarkNotifyRegistry with dropped & live buffers
        let style_mgr = libadwaita::StyleManager::default();
        style_mgr.set_color_scheme(libadwaita::ColorScheme::ForceDark);
        style_mgr.set_color_scheme(libadwaita::ColorScheme::ForceLight);
        drop(view);
        drop(cw);
        style_mgr.set_color_scheme(libadwaita::ColorScheme::ForceDark);
    }
}
