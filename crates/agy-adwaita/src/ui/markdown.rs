use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

use crate::state::{PreviewItem, PreviewObjectKind, folder_display_name};
use crate::ui::code_block::CodeBlockWidget;

/// Shared callbacks passed from `MainWindow` into rendered Markdown widgets.
#[derive(Clone)]
pub struct MarkdownCallbacks {
    pub on_toast: Rc<dyn Fn(&str)>,
    pub on_open_uri: Rc<dyn Fn(&str)>,
    pub on_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    pub session_cwd: Option<PathBuf>,
    pub code_line_numbers: Rc<Cell<bool>>,
}

fn md_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT
}

/// Pure XML/Pango markup escaper (usable in headless unit tests without GTK init).
pub fn escape_pango_markup(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Byte span of a top-level Markdown block within a slice, used for incremental streaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopBlockSpan {
    pub start: usize,
    pub end: usize,
    pub is_code_block: bool,
}

/// Splits `src` into top-level Markdown block byte ranges via `pulldown-cmark`.
pub fn split_top_level_blocks(src: &str) -> Vec<TopBlockSpan> {
    let mut spans = Vec::new();
    let mut depth: usize = 0;
    let mut current_start: usize = 0;
    let mut current_is_code = false;

    for (event, range) in Parser::new_ext(src, md_options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    current_start = range.start;
                    current_is_code = matches!(tag, Tag::CodeBlock(_));
                }
                depth += 1;
            }
            Event::End(_) => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        spans.push(TopBlockSpan {
                            start: current_start,
                            end: range.end,
                            is_code_block: current_is_code,
                        });
                    }
                }
            }
            Event::Rule | Event::Html(_) | Event::InlineHtml(_) | Event::Text(_) if depth == 0 => {
                spans.push(TopBlockSpan {
                    start: range.start,
                    end: range.end,
                    is_code_block: false,
                });
            }
            _ => {}
        }
    }

    spans
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineTag {
    Bold,
    Italic,
    Strike,
    Underline,
    Superscript,
    Subscript,
    Kbd,
    Mark,
    Link,
    Image,
}

/// Builds guaranteed-balanced Pango/GtkLabel markup from inline `pulldown-cmark` events.
#[derive(Default)]
pub struct InlineMarkupBuilder {
    buf: String,
    stack: Vec<InlineTag>,
}

impl InlineMarkupBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_event(&mut self, event: &Event<'_>) {
        match event {
            Event::Text(text) => self.buf.push_str(&escape_pango_markup(text)),
            Event::Code(code) => {
                self.buf.push_str(
                    "<span font_family=\"monospace\" background=\"#808080\" background_alpha=\"16%\">\u{200A}",
                );
                self.buf.push_str(&escape_pango_markup(code));
                self.buf.push_str("\u{200A}</span>");
            }
            Event::InlineMath(tex) | Event::DisplayMath(tex) => {
                self.buf.push_str(
                    "<span font_family=\"monospace\" background=\"#808080\" background_alpha=\"12%\">\u{200A}",
                );
                self.buf.push_str(&escape_pango_markup(tex.trim()));
                self.buf.push_str("\u{200A}</span>");
            }
            Event::FootnoteReference(name) => {
                self.buf.push_str("<span size=\"smaller\" rise=\"4500\">[");
                self.buf.push_str(&escape_pango_markup(name));
                self.buf.push_str("]</span>");
            }
            Event::SoftBreak | Event::HardBreak => self.buf.push('\n'),
            Event::InlineHtml(html) | Event::Html(html) => {
                let compact = html.trim().to_ascii_lowercase();
                match compact.as_str() {
                    "<br>" | "<br/>" | "<br />" => self.buf.push('\n'),
                    "<kbd>" => {
                        self.buf.push_str(
                            "<span font_family=\"monospace\" size=\"smaller\" weight=\"semibold\" background=\"#808080\" background_alpha=\"22%\">\u{200A}",
                        );
                        self.stack.push(InlineTag::Kbd);
                    }
                    "</kbd>" => {
                        if self.stack.contains(&InlineTag::Kbd) {
                            self.buf.push('\u{200A}');
                            self.close_tag(InlineTag::Kbd);
                        }
                    }
                    "<sup>" => {
                        self.buf.push_str("<span size=\"smaller\" rise=\"4500\">");
                        self.stack.push(InlineTag::Superscript);
                    }
                    "</sup>" => self.close_tag(InlineTag::Superscript),
                    "<sub>" => {
                        self.buf.push_str("<span size=\"smaller\" rise=\"-3000\">");
                        self.stack.push(InlineTag::Subscript);
                    }
                    "</sub>" => self.close_tag(InlineTag::Subscript),
                    "<mark>" => {
                        self.buf.push_str(
                            "<span background=\"#e5a50a\" background_alpha=\"26%\">",
                        );
                        self.stack.push(InlineTag::Mark);
                    }
                    "</mark>" => self.close_tag(InlineTag::Mark),
                    "<u>" => {
                        self.buf.push_str("<u>");
                        self.stack.push(InlineTag::Underline);
                    }
                    "</u>" => self.close_tag(InlineTag::Underline),
                    "</details>" | "</summary>" => {}
                    _ => self.buf.push_str(&escape_pango_markup(html)),
                }
            }
            Event::Start(Tag::Strong) => {
                self.buf.push_str("<b>");
                self.stack.push(InlineTag::Bold);
            }
            Event::End(TagEnd::Strong) => self.close_tag(InlineTag::Bold),
            Event::Start(Tag::Emphasis) => {
                self.buf.push_str("<i>");
                self.stack.push(InlineTag::Italic);
            }
            Event::End(TagEnd::Emphasis) => self.close_tag(InlineTag::Italic),
            Event::Start(Tag::Strikethrough) => {
                self.buf.push_str("<s>");
                self.stack.push(InlineTag::Strike);
            }
            Event::End(TagEnd::Strikethrough) => self.close_tag(InlineTag::Strike),
            Event::Start(Tag::Superscript) => {
                self.buf.push_str("<span size=\"smaller\" rise=\"4500\">");
                self.stack.push(InlineTag::Superscript);
            }
            Event::End(TagEnd::Superscript) => self.close_tag(InlineTag::Superscript),
            Event::Start(Tag::Subscript) => {
                self.buf.push_str("<span size=\"smaller\" rise=\"-3000\">");
                self.stack.push(InlineTag::Subscript);
            }
            Event::End(TagEnd::Subscript) => self.close_tag(InlineTag::Subscript),
            Event::Start(Tag::Link { dest_url, .. }) => {
                let url = dest_url.trim();
                if !url.is_empty() {
                    self.buf.push_str("<a href=\"");
                    self.buf.push_str(&escape_pango_markup(url));
                    self.buf.push_str("\">");
                    self.stack.push(InlineTag::Link);
                }
            }
            Event::End(TagEnd::Link) => self.close_tag(InlineTag::Link),
            Event::Start(Tag::Image { dest_url, .. }) => {
                let url = dest_url.trim();
                if !url.is_empty() {
                    self.buf.push_str("<a href=\"");
                    self.buf.push_str(&escape_pango_markup(url));
                    self.buf.push_str("\">🖼 ");
                    self.stack.push(InlineTag::Image);
                } else {
                    self.buf.push_str("[🖼 ");
                }
            }
            Event::End(TagEnd::Image) => {
                if self.stack.last() == Some(&InlineTag::Image) {
                    self.close_tag(InlineTag::Image);
                } else {
                    self.buf.push(']');
                }
            }
            _ => {}
        }
    }

    pub fn finish(mut self) -> String {
        while let Some(tag) = self.stack.pop() {
            self.buf.push_str(closing_markup(tag));
        }
        self.buf
    }

    fn close_tag(&mut self, expected: InlineTag) {
        if let Some(pos) = self.stack.iter().rposition(|t| *t == expected) {
            while self.stack.len() > pos {
                if let Some(tag) = self.stack.pop() {
                    self.buf.push_str(closing_markup(tag));
                }
            }
        }
    }
}

fn closing_markup(tag: InlineTag) -> &'static str {
    match tag {
        InlineTag::Bold => "</b>",
        InlineTag::Italic => "</i>",
        InlineTag::Strike => "</s>",
        InlineTag::Underline => "</u>",
        InlineTag::Superscript | InlineTag::Subscript | InlineTag::Kbd | InlineTag::Mark => {
            "</span>"
        }
        InlineTag::Link | InlineTag::Image => "</a>",
    }
}

/// Converts a single inline Markdown snippet (paragraph/heading text) into Pango markup.
#[cfg(test)]
pub fn inline_markdown_to_pango(md: &str) -> String {
    let mut builder = InlineMarkupBuilder::new();
    for event in Parser::new_ext(md, md_options()) {
        match event {
            Event::Start(Tag::Paragraph | Tag::Heading { .. })
            | Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => {}
            other => builder.push_event(&other),
        }
    }
    builder.finish()
}

/// Extracts `(info_string, code_body)` if `block_src` parses as a single top-level code block.
pub fn parse_single_code_block(block_src: &str) -> Option<(String, String)> {
    let mut info: Option<String> = None;
    let mut code = String::new();
    for event in Parser::new_ext(block_src, md_options()) {
        match event {
            Event::Start(Tag::CodeBlock(kind)) if info.is_none() => {
                info = Some(match kind {
                    CodeBlockKind::Fenced(s) => s.into_string(),
                    CodeBlockKind::Indented => String::new(),
                });
            }
            Event::Text(t) if info.is_some() => code.push_str(&t),
            Event::End(TagEnd::CodeBlock) => return info.map(|i| (i, code)),
            _ => {}
        }
    }
    info.map(|i| (i, code))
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

/// Pops an adaptive smooth chunk from `pending` for ~60 FPS streaming.
///
/// Small tails drain gently (~3 chars/frame) while large bursts accelerate proportionally
/// so the display never falls noticeably behind fast models. Avoids splitting `**` or `` ``` ``
/// syntax delimiters mid-frame to prevent Markdown flicker.
pub fn take_smooth_prefix(pending: &mut String) -> String {
    if pending.is_empty() {
        return String::new();
    }

    let char_count = pending.chars().count();
    let target_chars = match char_count {
        0..=24 => 3,
        25..=120 => (char_count / 7).max(4),
        121..=400 => (char_count / 5).max(18),
        _ => (char_count / 4).max(80),
    };

    if target_chars >= char_count {
        return std::mem::take(pending);
    }

    let mut iter = pending.char_indices().peekable();
    let mut last_char = '\0';
    let mut byte_end = pending.len();

    for _ in 0..target_chars {
        if let Some((_, ch)) = iter.next() {
            last_char = ch;
        }
    }

    if let Some(&(next_idx, next_ch)) = iter.peek() {
        byte_end = next_idx;
        // Avoid splitting `**`, `~~`, or ``` mid-delimiter across frames
        if (last_char == '*' && next_ch == '*') || (last_char == '~' && next_ch == '~') {
            iter.next();
            byte_end = iter.peek().map(|&(i, _)| i).unwrap_or(pending.len());
        } else if last_char == '`' && next_ch == '`' {
            while let Some(&(_, ch)) = iter.peek() {
                if ch != '`' {
                    break;
                }
                iter.next();
            }
            byte_end = iter.peek().map(|&(i, _)| i).unwrap_or(pending.len());
        }
    }

    pending.drain(..byte_end).collect()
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
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.container
    }

    #[allow(dead_code)]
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

        let tail_slice = &self.raw_markdown[self.committed_offset..];
        if tail_slice.is_empty() {
            return;
        }

        let blocks = split_top_level_blocks(tail_slice);
        if blocks.is_empty() {
            return;
        }

        let commit_count = if finished {
            blocks.len()
        } else {
            blocks.len().saturating_sub(1)
        };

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

                let built = render_markdown_blocks(block_src, &self.callbacks, 0);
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

        // 2. Render or update only the single mutable trailing block
        let last_blk = &blocks[blocks.len() - 1];
        let abs_start = base_offset + last_blk.start;
        let last_src = &tail_slice[last_blk.start..last_blk.end];
        update_tail_block(
            &self.container,
            &self.callbacks,
            &mut self.tail,
            abs_start,
            last_blk.is_code_block,
            last_src,
        );
    }
}

fn update_tail_block(
    container: &gtk::Box,
    callbacks: &MarkdownCallbacks,
    tail: &mut TailKind,
    abs_start: usize,
    is_code_block: bool,
    block_src: &str,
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
    if let Some((heading, markup)) = try_extract_simple_text_block(block_src) {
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
    let built = render_markdown_blocks(block_src, callbacks, 0);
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

fn try_extract_simple_text_block(block_src: &str) -> Option<(Option<HeadingLevel>, String)> {
    let events: Vec<Event<'_>> = Parser::new_ext(block_src, md_options()).collect();
    let first = events.first()?;
    let heading = match first {
        Event::Start(Tag::Paragraph) => None,
        Event::Start(Tag::Heading { level, .. }) => Some(*level),
        _ => return None,
    };

    let mut builder = InlineMarkupBuilder::new();
    for ev in &events[1..] {
        match ev {
            Event::End(TagEnd::Paragraph) if heading.is_none() => {}
            Event::End(TagEnd::Heading(_)) if heading.is_some() => {}
            Event::Start(
                Tag::Paragraph
                | Tag::Heading { .. }
                | Tag::List(_)
                | Tag::BlockQuote(_)
                | Tag::CodeBlock(_)
                | Tag::Table(_)
                | Tag::Image { .. }
                | Tag::FootnoteDefinition(_),
            )
            | Event::DisplayMath(_) => return None,
            other => builder.push_event(other),
        }
    }
    Some((heading, builder.finish()))
}

fn build_markup_label(
    markup: &str,
    heading: Option<HeadingLevel>,
    on_open_uri: &Rc<dyn Fn(&str)>,
) -> gtk::Label {
    let label = gtk::Label::builder()
        .halign(gtk::Align::Fill)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .build();

    if let Some(level) = heading {
        label.add_css_class("md-heading");
        label.add_css_class(match level {
            HeadingLevel::H1 => "md-h1",
            HeadingLevel::H2 => "md-h2",
            HeadingLevel::H3 => "md-h3",
            HeadingLevel::H4 => "md-h4",
            HeadingLevel::H5 => "md-h5",
            HeadingLevel::H6 => "md-h6",
        });
    } else {
        label.add_css_class("assistant-message");
        label.add_css_class("md-paragraph");
    }

    label.set_markup(markup);

    let open_cb = Rc::clone(on_open_uri);
    label.connect_activate_link(move |_lbl, uri| {
        open_cb(uri);
        glib::Propagation::Stop
    });

    label
}

/// Renders an arbitrary Markdown snippet into a list of native GTK4 block widgets.
fn render_markdown_blocks(
    md: &str,
    callbacks: &MarkdownCallbacks,
    list_depth: usize,
) -> Vec<gtk::Widget> {
    let events: Vec<Event<'_>> = Parser::new_ext(md, md_options()).collect();
    let mut idx = 0;
    render_event_slice(&events, &mut idx, callbacks, list_depth)
}

fn render_event_slice(
    events: &[Event<'_>],
    idx: &mut usize,
    callbacks: &MarkdownCallbacks,
    list_depth: usize,
) -> Vec<gtk::Widget> {
    let mut widgets: Vec<gtk::Widget> = Vec::new();
    let mut loose_inline: Option<InlineMarkupBuilder> = None;

    let flush_loose = |loose: &mut Option<InlineMarkupBuilder>, out: &mut Vec<gtk::Widget>| {
        if let Some(builder) = loose.take() {
            let markup = builder.finish();
            if !markup.trim().is_empty() {
                out.push(build_markup_label(&markup, None, &callbacks.on_open_uri).upcast());
            }
        }
    };

    while *idx < events.len() {
        match &events[*idx] {
            Event::Start(Tag::Paragraph) => {
                flush_loose(&mut loose_inline, &mut widgets);
                *idx += 1;
                let mut para_events: Vec<Event<'_>> = Vec::new();
                while *idx < events.len() {
                    if matches!(events[*idx], Event::End(TagEnd::Paragraph)) {
                        *idx += 1;
                        break;
                    }
                    para_events.push(events[*idx].clone());
                    *idx += 1;
                }

                // Check for standalone DisplayMath block (`$$ ... $$`)
                if para_events.len() == 1 {
                    if let Event::DisplayMath(tex) = &para_events[0] {
                        widgets.push(build_math_block(tex).upcast());
                        continue;
                    }
                }

                // Check for standalone local image thumbnail (`![alt](/path/to/image.png)`)
                if let Some((img_path, alt)) =
                    try_extract_local_image(&para_events, callbacks.session_cwd.as_deref())
                {
                    widgets.push(build_image_preview_card(&img_path, &alt, callbacks).upcast());
                    continue;
                }

                let mut builder = InlineMarkupBuilder::new();
                for ev in &para_events {
                    builder.push_event(ev);
                }
                let markup = builder.finish();
                if !markup.is_empty() {
                    widgets
                        .push(build_markup_label(&markup, None, &callbacks.on_open_uri).upcast());
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let lvl = *level;
                *idx += 1;
                let mut builder = InlineMarkupBuilder::new();
                while *idx < events.len() {
                    if matches!(events[*idx], Event::End(TagEnd::Heading(_))) {
                        *idx += 1;
                        break;
                    }
                    builder.push_event(&events[*idx]);
                    *idx += 1;
                }
                let markup = builder.finish();
                widgets.push(
                    build_markup_label(&markup, Some(lvl), &callbacks.on_open_uri).upcast(),
                );
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let info = match kind {
                    CodeBlockKind::Fenced(s) => s.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                *idx += 1;
                let mut code = String::new();
                while *idx < events.len() {
                    match &events[*idx] {
                        Event::End(TagEnd::CodeBlock) => {
                            *idx += 1;
                            break;
                        }
                        Event::Text(t) => {
                            code.push_str(t);
                            *idx += 1;
                        }
                        _ => *idx += 1,
                    }
                }
                let cw = CodeBlockWidget::new(
                    &info,
                    &code,
                    callbacks.code_line_numbers.get(),
                    Rc::clone(&callbacks.on_toast),
                    callbacks.on_preview.clone(),
                );
                widgets.push(cw.widget().clone().upcast());
            }
            Event::Start(Tag::BlockQuote(bq_kind)) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let kind = *bq_kind;
                *idx += 1;
                let inner_events = collect_until_matching_end(
                    events,
                    idx,
                    |e| matches!(e, Event::Start(Tag::BlockQuote(_))),
                    |e| matches!(e, Event::End(TagEnd::BlockQuote(_))),
                );
                let mut sub_idx = 0;
                let children =
                    render_event_slice(&inner_events, &mut sub_idx, callbacks, list_depth);
                if let Some(alert_kind) = kind {
                    widgets.push(build_alert_card(alert_kind, children).upcast());
                } else {
                    let quote_box = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(6)
                        .css_classes(["md-blockquote"])
                        .build();
                    for child in children {
                        quote_box.append(&child);
                    }
                    widgets.push(quote_box.upcast());
                }
            }
            Event::Start(Tag::FootnoteDefinition(label)) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let fn_label = label.to_string();
                *idx += 1;
                let inner_events = collect_until_matching_end(
                    events,
                    idx,
                    |e| matches!(e, Event::Start(Tag::FootnoteDefinition(_))),
                    |e| matches!(e, Event::End(TagEnd::FootnoteDefinition)),
                );
                let mut sub_idx = 0;
                let children =
                    render_event_slice(&inner_events, &mut sub_idx, callbacks, list_depth);
                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .css_classes(["md-footnote"])
                    .build();
                let badge = gtk::Label::builder()
                    .label(format!("[{fn_label}]"))
                    .valign(gtk::Align::Start)
                    .css_classes(["dim-label", "caption", "monospace"])
                    .build();
                let body = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(4)
                    .hexpand(true)
                    .build();
                for child in children {
                    body.append(&child);
                }
                row.append(&badge);
                row.append(&body);
                widgets.push(row.upcast());
            }
            Event::DisplayMath(tex) => {
                flush_loose(&mut loose_inline, &mut widgets);
                widgets.push(build_math_block(tex).upcast());
                *idx += 1;
            }
            Event::Html(html) if is_details_open(html) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let open_html = html.to_string();
                *idx += 1;
                let mut summary_title = extract_summary_text(&open_html);
                let mut inner_events: Vec<Event<'_>> = Vec::new();
                let mut depth = 1usize;
                while *idx < events.len() && depth > 0 {
                    if let Event::Html(h) | Event::InlineHtml(h) = &events[*idx] {
                        let lower = h.to_ascii_lowercase();
                        if lower.contains("<details") {
                            depth += 1;
                        }
                        if summary_title.is_none() {
                            if let Some(s) = extract_summary_text(h) {
                                summary_title = Some(s);
                                *idx += 1;
                                continue;
                            }
                        }
                        if lower.contains("</details>") {
                            depth -= 1;
                            *idx += 1;
                            if depth == 0 {
                                break;
                            }
                            continue;
                        }
                    }
                    inner_events.push(events[*idx].clone());
                    *idx += 1;
                }
                let mut sub_idx = 0;
                let children =
                    render_event_slice(&inner_events, &mut sub_idx, callbacks, list_depth);
                widgets.push(
                    build_details_card(
                        summary_title.as_deref().unwrap_or("Подробности"),
                        children,
                    )
                    .upcast(),
                );
            }
            Event::Start(Tag::List(start_num)) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let ordered_start = *start_num;
                *idx += 1;
                let list_widget = render_list(events, idx, ordered_start, callbacks, list_depth);
                widgets.push(list_widget.upcast());
            }
            Event::Start(Tag::Table(alignments)) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let aligns = alignments.clone();
                *idx += 1;
                let table_widget = render_table(events, idx, &aligns, callbacks);
                widgets.push(table_widget.upcast());
            }
            Event::Rule => {
                flush_loose(&mut loose_inline, &mut widgets);
                *idx += 1;
                let sep = gtk::Separator::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .css_classes(["md-rule"])
                    .build();
                widgets.push(sep.upcast());
            }
            Event::End(TagEnd::Item | TagEnd::BlockQuote(_) | TagEnd::List(_)) => {
                break;
            }
            other => {
                let b = loose_inline.get_or_insert_with(InlineMarkupBuilder::new);
                b.push_event(other);
                *idx += 1;
            }
        }
    }

    flush_loose(&mut loose_inline, &mut widgets);
    widgets
}

fn render_list(
    events: &[Event<'_>],
    idx: &mut usize,
    ordered_start: Option<u64>,
    callbacks: &MarkdownCallbacks,
    list_depth: usize,
) -> gtk::Box {
    let list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes(["md-list"])
        .build();
    if list_depth > 0 {
        list_box.set_margin_start(16);
    }

    let mut item_num = ordered_start.unwrap_or(1);

    while *idx < events.len() {
        match &events[*idx] {
            Event::End(TagEnd::List(_)) => {
                *idx += 1;
                break;
            }
            Event::Start(Tag::Item) => {
                *idx += 1;
                let mut task_marker: Option<bool> = None;
                if *idx < events.len() {
                    if let Event::TaskListMarker(checked) = events[*idx] {
                        task_marker = Some(checked);
                        *idx += 1;
                    }
                }

                let item_events = collect_until_matching_end(
                    events,
                    idx,
                    |e| matches!(e, Event::Start(Tag::Item)),
                    |e| matches!(e, Event::End(TagEnd::Item)),
                );

                // Also inspect task marker if wrapped inside first Paragraph
                let mut sub_idx = 0;
                if task_marker.is_none()
                    && item_events.len() >= 2
                    && matches!(item_events[0], Event::Start(Tag::Paragraph))
                {
                    if let Event::TaskListMarker(checked) = item_events[1] {
                        task_marker = Some(checked);
                    }
                }

                let marker_str = if let Some(checked) = task_marker {
                    if checked { "☑" } else { "☐" }.to_string()
                } else if ordered_start.is_some() {
                    let s = format!("{item_num}.");
                    item_num += 1;
                    s
                } else {
                    match list_depth % 3 {
                        0 => "•",
                        1 => "◦",
                        _ => "▪",
                    }
                    .to_string()
                };

                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Start)
                    .build();

                let marker_lbl = gtk::Label::builder()
                    .label(&marker_str)
                    .valign(gtk::Align::Start)
                    .css_classes(["md-list-marker"])
                    .build();

                let content_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(4)
                    .hexpand(true)
                    .build();

                let children =
                    render_event_slice(&item_events, &mut sub_idx, callbacks, list_depth + 1);
                for child in children {
                    content_box.append(&child);
                }

                row.append(&marker_lbl);
                row.append(&content_box);
                list_box.append(&row);
            }
            _ => {
                *idx += 1;
            }
        }
    }

    list_box
}

fn render_table(
    events: &[Event<'_>],
    idx: &mut usize,
    alignments: &[Alignment],
    callbacks: &MarkdownCallbacks,
) -> gtk::ScrolledWindow {
    let grid = gtk::Grid::builder()
        .row_spacing(0)
        .column_spacing(0)
        .css_classes(["md-table"])
        .build();

    let mut row_idx: i32 = 0;

    while *idx < events.len() {
        match &events[*idx] {
            Event::End(TagEnd::Table) => {
                *idx += 1;
                break;
            }
            Event::Start(Tag::TableHead) => {
                *idx += 1;
                let mut col_idx: i32 = 0;
                while *idx < events.len() {
                    match &events[*idx] {
                        Event::End(TagEnd::TableHead) => {
                            *idx += 1;
                            break;
                        }
                        Event::Start(Tag::TableCell) => {
                            *idx += 1;
                            let markup = collect_cell_markup(events, idx);
                            let cell = build_table_cell(
                                &markup,
                                true,
                                row_idx,
                                alignments.get(col_idx as usize).copied(),
                                &callbacks.on_open_uri,
                            );
                            grid.attach(&cell, col_idx, row_idx, 1, 1);
                            col_idx += 1;
                        }
                        _ => *idx += 1,
                    }
                }
                row_idx += 1;
            }
            Event::Start(Tag::TableRow) => {
                *idx += 1;
                let mut col_idx: i32 = 0;
                while *idx < events.len() {
                    match &events[*idx] {
                        Event::End(TagEnd::TableRow) => {
                            *idx += 1;
                            break;
                        }
                        Event::Start(Tag::TableCell) => {
                            *idx += 1;
                            let markup = collect_cell_markup(events, idx);
                            let cell = build_table_cell(
                                &markup,
                                false,
                                row_idx,
                                alignments.get(col_idx as usize).copied(),
                                &callbacks.on_open_uri,
                            );
                            grid.attach(&cell, col_idx, row_idx, 1, 1);
                            col_idx += 1;
                        }
                        _ => *idx += 1,
                    }
                }
                row_idx += 1;
            }
            _ => *idx += 1,
        }
    }

    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false)
        .propagate_natural_height(true)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["md-table-wrap"])
        .child(&grid)
        .build()
}

fn build_alert_card(kind: BlockQuoteKind, children: Vec<gtk::Widget>) -> gtk::Box {
    let (icon_name, title, style_class) = match kind {
        BlockQuoteKind::Note => ("dialog-information-symbolic", "Примечание", "md-alert-note"),
        BlockQuoteKind::Tip => ("emoji-objects-symbolic", "Совет", "md-alert-tip"),
        BlockQuoteKind::Important => ("emblem-important-symbolic", "Важно", "md-alert-important"),
        BlockQuoteKind::Warning => ("dialog-warning-symbolic", "Внимание", "md-alert-warning"),
        BlockQuoteKind::Caution => ("dialog-error-symbolic", "Осторожно", "md-alert-caution"),
    };

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["md-alert", style_class])
        .build();

    let hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.add_css_class("md-alert-icon");
    let lbl = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .css_classes(["heading", "caption", "md-alert-title"])
        .build();
    hdr.append(&icon);
    hdr.append(&lbl);
    card.append(&hdr);

    for child in children {
        card.append(&child);
    }
    card
}

fn build_math_block(tex: &str) -> gtk::ScrolledWindow {
    let lbl = gtk::Label::builder()
        .label(tex.trim())
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .selectable(true)
        .css_classes(["monospace", "md-math-text"])
        .build();
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false)
        .propagate_natural_height(true)
        .css_classes(["md-math-block"])
        .child(&lbl)
        .build()
}

fn build_details_card(summary: &str, children: Vec<gtk::Widget>) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes(["md-details-card"])
        .build();

    let btn_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let chev = gtk::Image::from_icon_name("pan-end-symbolic");
    chev.add_css_class("dim-label");
    let lbl = gtk::Label::builder()
        .label(summary)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading", "caption"])
        .build();
    btn_row.append(&chev);
    btn_row.append(&lbl);

    let toggle = gtk::Button::builder()
        .child(&btn_row)
        .focus_on_click(false)
        .css_classes(["flat", "quiet-disclosure-btn"])
        .build();

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(14)
        .margin_top(4)
        .build();
    for child in children {
        body.append(&child);
    }

    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(140)
        .reveal_child(false)
        .child(&body)
        .build();

    let rev_clone = revealer.clone();
    let chev_clone = chev.clone();
    toggle.connect_clicked(move |_| {
        let next = !rev_clone.reveals_child();
        rev_clone.set_reveal_child(next);
        chev_clone.set_icon_name(Some(if next {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        }));
    });

    card.append(&toggle);
    card.append(&revealer);
    card
}

fn try_extract_local_image(
    para_events: &[Event<'_>],
    session_cwd: Option<&Path>,
) -> Option<(PathBuf, String)> {
    let mut url: Option<String> = None;
    let mut alt = String::new();
    let mut in_image = false;

    for ev in para_events {
        match ev {
            Event::Start(Tag::Image { dest_url, .. }) if url.is_none() => {
                url = Some(dest_url.to_string());
                in_image = true;
            }
            Event::End(TagEnd::Image) if in_image => {
                in_image = false;
            }
            Event::Text(t) if in_image => alt.push_str(t),
            Event::SoftBreak | Event::HardBreak => {}
            _ => return None,
        }
    }

    let raw = url?;
    let trimmed = raw.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return None;
    }
    let candidate = if let Some(stripped) = trimmed.strip_prefix("file://") {
        PathBuf::from(stripped)
    } else {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            p
        } else if let Some(cwd) = session_cwd {
            cwd.join(p)
        } else {
            p
        }
    };

    if candidate.is_file() && is_image_extension(&candidate) {
        Some((candidate, alt))
    } else {
        None
    }
}

fn is_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp"
            )
        })
        .unwrap_or(false)
}

fn build_image_preview_card(
    path: &Path,
    alt: &str,
    callbacks: &MarkdownCallbacks,
) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["md-image-card"])
        .build();

    let pic = gtk::Picture::for_filename(path);
    pic.set_can_shrink(true);
    pic.set_content_fit(gtk::ContentFit::Contain);
    pic.set_height_request(180);

    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .margin_start(10)
        .margin_end(8)
        .margin_bottom(6)
        .build();
    let ic = gtk::Image::from_icon_name("image-x-generic-symbolic");
    ic.add_css_class("dim-label");
    let caption = if alt.trim().is_empty() {
        folder_display_name(path)
    } else {
        alt.trim().to_string()
    };
    let lbl = gtk::Label::builder()
        .label(&caption)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();
    footer.append(&ic);
    footer.append(&lbl);

    let click_btn = gtk::Button::builder()
        .child(&pic)
        .tooltip_text("Открыть изображение в панели предпросмотра")
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();

    if let Some(preview_cb) = callbacks.on_preview.clone() {
        let path_owned = path.to_path_buf();
        let title_owned = caption.clone();
        click_btn.connect_clicked(move |_| {
            preview_cb(PreviewItem {
                id: format!("img:{}", path_owned.display()),
                title: title_owned.clone(),
                subtitle: Some(path_owned.display().to_string()),
                icon_name: "image-x-generic-symbolic",
                badge: Some("IMG".to_string()),
                kind: PreviewObjectKind::Image {
                    path: path_owned.clone(),
                },
            });
        });
    } else {
        let open_cb = Rc::clone(&callbacks.on_open_uri);
        let uri = format!("file://{}", path.display());
        click_btn.connect_clicked(move |_| open_cb(&uri));
    }

    card.append(&click_btn);
    card.append(&footer);
    card
}

fn is_details_open(html: &str) -> bool {
    html.to_ascii_lowercase().contains("<details")
}

fn extract_summary_text(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start_tag = lower.find("<summary")?;
    let after_open = html[start_tag..].find('>')? + start_tag + 1;
    let end_tag = lower[after_open..].find("</summary>")? + after_open;
    let inner = html[after_open..end_tag].trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

fn collect_cell_markup(events: &[Event<'_>], idx: &mut usize) -> String {
    let mut builder = InlineMarkupBuilder::new();
    while *idx < events.len() {
        if matches!(events[*idx], Event::End(TagEnd::TableCell)) {
            *idx += 1;
            break;
        }
        builder.push_event(&events[*idx]);
        *idx += 1;
    }
    builder.finish()
}

fn build_table_cell(
    markup: &str,
    is_header: bool,
    row_idx: i32,
    alignment: Option<Alignment>,
    on_open_uri: &Rc<dyn Fn(&str)>,
) -> gtk::Label {
    let xalign = match alignment {
        Some(Alignment::Center) => 0.5,
        Some(Alignment::Right) => 1.0,
        _ => 0.0,
    };

    let lbl = gtk::Label::builder()
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .xalign(xalign)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["md-table-cell"])
        .build();
    if is_header {
        lbl.add_css_class("md-table-header");
    } else if row_idx % 2 == 0 {
        lbl.add_css_class("md-table-row-alt");
    }

    lbl.set_markup(markup);

    let open_cb = Rc::clone(on_open_uri);
    lbl.connect_activate_link(move |_, uri| {
        open_cb(uri);
        glib::Propagation::Stop
    });

    lbl
}

fn collect_until_matching_end<'a, FStart, FEnd>(
    events: &[Event<'a>],
    idx: &mut usize,
    is_start: FStart,
    is_end: FEnd,
) -> Vec<Event<'a>>
where
    FStart: Fn(&Event<'a>) -> bool,
    FEnd: Fn(&Event<'a>) -> bool,
{
    let mut out = Vec::new();
    let mut depth: usize = 1;
    while *idx < events.len() {
        let ev = &events[*idx];
        *idx += 1;
        if is_start(ev) {
            depth += 1;
            out.push(ev.clone());
        } else if is_end(ev) {
            depth -= 1;
            if depth == 0 {
                break;
            }
            out.push(ev.clone());
        } else {
            out.push(ev.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use pulldown_cmark::{BlockQuoteKind, Event, Parser, Tag};

    use super::{
        escape_pango_markup, extract_summary_text, inline_markdown_to_pango, md_options,
        parse_single_code_block, split_top_level_blocks, take_smooth_prefix,
    };

    fn assert_valid_pango_markup(markup: &str) {
        // GtkLabel interprets `<a href="...">` before handing off to Pango,
        // so swap `<a href="...">` -> `<u>` to validate strict XML well-formedness via Pango.
        let mut normalized = String::new();
        let mut rest = markup;
        while let Some(pos) = rest.find("<a ") {
            normalized.push_str(&rest[..pos]);
            let after = &rest[pos..];
            let end_gt = after.find('>').expect("unclosed <a tag");
            normalized.push_str("<u>");
            rest = &after[end_gt + 1..];
        }
        normalized.push_str(rest);
        let normalized = normalized.replace("</a>", "</u>");

        gtk4::pango::parse_markup(&normalized, '\0')
            .unwrap_or_else(|e| panic!("Invalid Pango markup: {e}\nMarkup: {normalized}"));
    }

    #[test]
    fn escapes_xml_and_raw_html_safely() {
        assert_eq!(
            escape_pango_markup("Vec<String> & \"quotes\" 'ok'"),
            "Vec&lt;String&gt; &amp; &quot;quotes&quot; &#39;ok&#39;"
        );

        let md = "Type `Vec<T>` and raw <script>alert(1)</script> line1<br/>line2";
        let markup = inline_markdown_to_pango(md);
        assert!(!markup.contains("<script>"));
        assert!(markup.contains("&lt;script&gt;"));
        assert!(markup.contains("line1\nline2"));
        assert_valid_pango_markup(&markup);
    }

    #[test]
    fn renders_nested_inline_formatting_and_links() {
        let md = "**bold *italic* ~~strike~~** and [file](file:///home/u/a.rs?x=1&y=2) and `code`";
        let markup = inline_markdown_to_pango(md);
        assert!(markup.contains("<b>bold <i>italic</i> <s>strike</s></b>"));
        assert!(markup.contains("<a href=\"file:///home/u/a.rs?x=1&amp;y=2\">file</a>"));
        assert!(markup.contains("font_family=\"monospace\""));
        assert_valid_pango_markup(&markup);
    }

    #[test]
    fn splits_top_level_blocks_with_utf8_and_unclosed_code_fence() {
        let md = "Привет мир!\n\n```rust\nfn main() {\n    println!(\"ок\");";
        let spans = split_top_level_blocks(md);
        assert_eq!(spans.len(), 2);
        assert!(!spans[0].is_code_block);
        assert!(spans[1].is_code_block);
        assert!(md.is_char_boundary(spans[0].end));

        let code_slice = &md[spans[1].start..spans[1].end];
        let (info, body) = parse_single_code_block(code_slice).expect("unclosed fence parses");
        assert_eq!(info, "rust");
        assert!(body.contains("println!(\"ок\");"));
    }

    #[test]
    fn streaming_code_fence_info_evolves_cleanly() {
        for partial in ["```", "```r", "```rust\nlet x = 1;", "```rust\nlet x = 1;\n```"] {
            let spans = split_top_level_blocks(partial);
            assert_eq!(spans.len(), 1);
            assert!(spans[0].is_code_block);
            let parsed = parse_single_code_block(partial);
            assert!(parsed.is_some());
        }
    }

    #[test]
    fn smooth_pacer_drains_utf8_cleanly_and_avoids_splitting_markdown_delimiters() {
        // Short buffer (<=24 chars -> target 3 chars) where char 3 splits `**`: must emit `ab**` together
        let mut short = "ab**жирный**".to_string();
        let first = take_smooth_prefix(&mut short);
        assert_eq!(first, "ab**");

        // Full UTF-8 string with Cyrillic, emoji, and fenced code block reassembles losslessly
        let original = "ab**жирный** 🚀 и ```rust\nfn x() {}\n```";
        let mut buf = original.to_string();
        let mut reassembled = String::new();
        while !buf.is_empty() {
            let piece = take_smooth_prefix(&mut buf);
            assert!(!piece.is_empty());
            reassembled.push_str(&piece);
        }
        assert_eq!(reassembled, original);

        // Large burst drains faster proportionally so UI never lags behind fast models
        let mut huge = "а".repeat(600);
        let burst_step = take_smooth_prefix(&mut huge);
        assert!(burst_step.chars().count() >= 100);
    }

    #[test]
    fn renders_kbd_math_footnotes_and_gfm_alerts() {
        let md = "Нажмите <kbd>Ctrl</kbd>+<kbd>K</kbd>, формула $E = mc^2$, сноска[^1], x<sup>2</sup> и H<sub>2</sub>O.\n\n[^1]: Сноска.";
        let markup = inline_markdown_to_pango(md);
        assert!(markup.contains("Ctrl"));
        assert!(markup.contains("E = mc^2"));
        assert!(markup.contains("[1]"));
        assert!(markup.contains("rise=\"4500\""));
        assert!(markup.contains("rise=\"-3000\""));
        assert_valid_pango_markup(&markup);

        let alert_md = "> [!WARNING]\n> Осторожно: проверьте конфиг.";
        let events: Vec<_> = Parser::new_ext(alert_md, md_options()).collect();
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Start(Tag::BlockQuote(Some(BlockQuoteKind::Warning)))
        )));

        assert_eq!(
            extract_summary_text("<details><summary>Показать лог</summary>"),
            Some("Показать лог".to_string())
        );
    }
}
