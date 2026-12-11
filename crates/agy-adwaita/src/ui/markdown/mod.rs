mod blocks;
mod cards;
mod inline;
mod pacer;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use pulldown_cmark::{HeadingLevel, Options};

use crate::state::PreviewItem;
use crate::ui::code_block::CodeBlockWidget;

use blocks::{build_markup_label, render_markdown_blocks_with_refs};
use inline::{
    ReferenceMap, collect_reference_definitions, try_extract_simple_text_block_with_refs,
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
    },
    Code {
        start_in_raw: usize,
        code: CodeBlockWidget,
    },
    Widgets(Vec<gtk::Widget>),
}

/// Streaming native GTK4 Markdown container.
///
/// Completed top-level blocks are finalized once and never rebuilt; only the trailing
/// incomplete block updates on each 40ms flush. Streaming fenced code blocks update
/// their `sourceview5::Buffer` in-place and promote cleanly into finalized blocks.
pub struct MarkdownView {
    container: gtk::Box,
    callbacks: MarkdownCallbacks,
    raw_markdown: String,
    pending_text: String,
    committed_offset: usize,
    tail: TailKind,
    ref_defs: ReferenceMap,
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
            raw_markdown: String::new(),
            pending_text: String::new(),
            committed_offset: 0,
            tail: TailKind::None,
            ref_defs: ReferenceMap::new(),
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.container
    }

    pub fn raw_markdown(&self) -> &str {
        &self.raw_markdown
    }

    pub fn push_chunk(&mut self, chunk: &str) {
        self.pending_text.push_str(chunk);
    }

    pub fn has_pending(&self) -> bool {
        !self.pending_text.is_empty()
    }

    /// Advances the smooth 60 FPS stream pacer by one frame.
    /// Returns `true` if more buffered characters remain to be drained.
    pub fn step_smooth(&mut self) -> bool {
        let piece = take_smooth_prefix(&mut self.pending_text);
        if !piece.is_empty() {
            self.raw_markdown.push_str(&piece);
            self.reconcile(false);
        }
        !self.pending_text.is_empty()
    }

    pub fn flush(&mut self) {
        if self.pending_text.is_empty() {
            return;
        }
        self.raw_markdown.push_str(&self.pending_text);
        self.pending_text.clear();
        self.reconcile(false);
    }

    pub fn finish(&mut self) {
        if !self.pending_text.is_empty() {
            self.raw_markdown.push_str(&self.pending_text);
            self.pending_text.clear();
        }
        self.reconcile(true);
    }

    fn reconcile(&mut self, finished: bool) {
        if self.committed_offset > self.raw_markdown.len()
            || !self.raw_markdown.is_char_boundary(self.committed_offset)
        {
            return;
        }

        // Collect document-wide link reference definitions (`[id]: https://...`); if newly
        // arrived definitions affect previously committed blocks, rebuild once cleanly.
        let next_refs = collect_reference_definitions(&self.raw_markdown);
        if next_refs != self.ref_defs {
            self.ref_defs = next_refs;
            if self.committed_offset > 0 {
                clear_tail_widgets(&self.container, &mut self.tail);
                while let Some(child) = self.container.first_child() {
                    self.container.remove(&child);
                }
                self.committed_offset = 0;
            }
        }

        let tail_slice = &self.raw_markdown[self.committed_offset..];
        if tail_slice.is_empty() {
            if finished {
                clear_tail_widgets(&self.container, &mut self.tail);
            }
            return;
        }

        let blocks = split_top_level_blocks(tail_slice);
        if blocks.is_empty() {
            clear_tail_widgets(&self.container, &mut self.tail);
            if finished {
                self.committed_offset = self.raw_markdown.len();
            }
            return;
        }

        let commit_count = streaming_commit_count(tail_slice, &blocks, finished);

        let base_offset = self.committed_offset;

        // 1. Finalize all closed blocks before the mutable tail
        if commit_count > 0 {
            let mut promoted_code_start: Option<usize> = None;

            for blk in &blocks[..commit_count] {
                let abs_start = base_offset + blk.start;
                let block_src = &tail_slice[blk.start..blk.end];

                // If the live streaming tail was this exact code block, update and promote it in-place!
                if blk.is_code_block {
                    if let TailKind::Code {
                        start_in_raw,
                        mut code,
                    } = std::mem::replace(&mut self.tail, TailKind::None)
                    {
                        if start_in_raw == abs_start {
                            if let Some((info, body)) = parse_single_code_block(block_src) {
                                code.update(&info, &body);
                            }
                            // Widget stays in `self.container` untouched; dropping `CodeBlockWidget`
                            // keeps the GTK widget alive inside `self.container`.
                            promoted_code_start = Some(abs_start);
                            continue;
                        } else {
                            self.container.remove(code.widget());
                        }
                    }
                }

                // Clear any leftover live tail widgets before appending newly committed blocks
                clear_tail_widgets(&self.container, &mut self.tail);

                let built =
                    render_markdown_blocks_with_refs(block_src, &self.callbacks, 0, &self.ref_defs);
                for w in built {
                    self.container.append(&w);
                }
            }

            if promoted_code_start.is_some() {
                self.tail = TailKind::None;
            }

            let last_committed_end = base_offset + blocks[commit_count - 1].end;
            if self.raw_markdown.is_char_boundary(last_committed_end) {
                self.committed_offset = last_committed_end;
            }
        }

        if finished {
            clear_tail_widgets(&self.container, &mut self.tail);
            self.committed_offset = self.raw_markdown.len();
            return;
        }

        // 2. Render or update the mutable uncommitted trailing slice
        if commit_count < blocks.len() {
            let first_uncommitted = &blocks[commit_count];
            let abs_start = base_offset + first_uncommitted.start;
            let is_single_code =
                commit_count + 1 == blocks.len() && first_uncommitted.is_code_block;
            let last_src = &tail_slice[first_uncommitted.start..];
            update_tail_block(
                &self.container,
                &self.callbacks,
                &mut self.tail,
                abs_start,
                is_single_code,
                last_src,
                &self.ref_defs,
            );
        }
    }
}

fn update_tail_block(
    container: &gtk::Box,
    callbacks: &MarkdownCallbacks,
    tail: &mut TailKind,
    abs_start: usize,
    is_code_block: bool,
    block_src: &str,
    ref_defs: &ReferenceMap,
) {
    // Fast path A: streaming code block updated in-place
    if is_code_block {
        if let Some((info, body)) = parse_single_code_block(block_src) {
            if let TailKind::Code {
                start_in_raw,
                code,
            } = tail
            {
                if *start_in_raw == abs_start {
                    code.update(&info, &body);
                    return;
                }
            }
            clear_tail_widgets(container, tail);
            let code_widget = CodeBlockWidget::new(
                &info,
                &body,
                callbacks.code_line_numbers.get(),
                Rc::clone(&callbacks.on_toast),
                callbacks.on_preview.clone(),
            );
            container.append(code_widget.widget());
            *tail = TailKind::Code {
                start_in_raw: abs_start,
                code: code_widget,
            };
            return;
        }
    }

    // Fast path B: simple trailing paragraph or heading updated in-place on the same gtk::Label
    if let Some((heading, markup)) = try_extract_simple_text_block_with_refs(block_src, ref_defs) {
        if let TailKind::Label {
            label,
            heading: prev_heading,
        } = tail
        {
            if *prev_heading == heading {
                label.set_markup(&markup);
                return;
            }
        }
        clear_tail_widgets(container, tail);
        let label = build_markup_label(&markup, heading, &callbacks.on_open_uri);
        container.append(&label);
        *tail = TailKind::Label { label, heading };
        return;
    }

    // General path: list, blockquote, table, rule — rebuild only the trailing block
    clear_tail_widgets(container, tail);
    let built = render_markdown_blocks_with_refs(block_src, callbacks, 0, ref_defs);
    for w in &built {
        container.append(w);
    }
    *tail = TailKind::Widgets(built);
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
