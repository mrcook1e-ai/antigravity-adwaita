use std::collections::HashMap;

use pulldown_cmark::{BrokenLink, CowStr, Event, HeadingLevel, Parser, Tag, TagEnd};

use super::md_options;

pub(super) type ReferenceMap = HashMap<String, (String, String)>;

const MAX_TRACKED_UNRESOLVED_REFS: usize = 2048;

/// Tracks reference link labels in committed blocks that were unresolved or depended on
/// uncommitted `tail_refs`, so late/evolving trailing definitions trigger a rebuild if and
/// only if an already-committed block's resolved target actually changes.
#[derive(Default, Debug, Clone)]
pub(super) struct UnresolvedRefTracker {
    deps: HashMap<String, Option<(String, String)>>,
    overflowed: bool,
}

impl UnresolvedRefTracker {
    pub(super) fn record(&mut self, key: String, resolved_from_tail: Option<&(String, String)>) {
        if self.overflowed {
            return;
        }
        let val = resolved_from_tail.cloned();
        if let Some(existing) = self.deps.get(&key) {
            if *existing == val {
                return;
            }
        } else if self.deps.len() >= MAX_TRACKED_UNRESOLVED_REFS {
            self.overflowed = true;
            self.deps.clear();
            return;
        }
        self.deps.insert(key, val);
    }

    pub(super) fn changed_against(
        &self,
        committed: &ReferenceMap,
        next_tail: &ReferenceMap,
    ) -> bool {
        if self.overflowed {
            return !next_tail.is_empty();
        }
        self.deps.iter().any(|(k, prev)| {
            let now = committed.get(k).or_else(|| next_tail.get(k));
            now != prev.as_ref()
        })
    }

    pub(super) fn clear(&mut self) {
        self.deps.clear();
        self.overflowed = false;
    }
}

/// Read-only view across committed and uncommitted reference link maps without merging.
#[derive(Clone, Copy)]
pub(super) struct RefLookup<'a> {
    pub(super) committed: &'a ReferenceMap,
    pub(super) tail: &'a ReferenceMap,
}

impl<'a> RefLookup<'a> {
    pub(super) fn new(committed: &'a ReferenceMap, tail: &'a ReferenceMap) -> Self {
        Self { committed, tail }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.committed.is_empty() && self.tail.is_empty()
    }

    pub(super) fn get(&self, key: &str) -> Option<&'a (String, String)> {
        self.committed.get(key).or_else(|| self.tail.get(key))
    }
}

pub(super) fn normalize_ref_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for word in label.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        for ch in word.chars() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

pub(super) fn extract_refs_from_parser(parser: &Parser<'_>, out: &mut ReferenceMap) {
    for (label, def) in parser.reference_definitions().iter() {
        out.entry(normalize_ref_label(label)).or_insert_with(|| {
            (
                def.dest.to_string(),
                def.title.as_deref().unwrap_or("").to_string(),
            )
        });
    }
}

pub(super) fn collect_reference_definitions(src: &str) -> ReferenceMap {
    let parser = Parser::new_ext(src, md_options());
    let mut map = ReferenceMap::new();
    extract_refs_from_parser(&parser, &mut map);
    map
}

pub(super) fn collect_events_with_lookup<'a>(
    md: &'a str,
    refs: RefLookup<'a>,
    mut unresolved_out: Option<&mut UnresolvedRefTracker>,
) -> Vec<Event<'a>> {
    if refs.is_empty() && unresolved_out.is_none() {
        return Parser::new_ext(md, md_options()).collect();
    }
    let cb = |broken: BrokenLink<'a>| -> Option<(CowStr<'a>, CowStr<'a>)> {
        let key = normalize_ref_label(broken.reference.as_ref());
        if let Some((url, title)) = refs.committed.get(&key) {
            Some((
                CowStr::Borrowed(url.as_str()),
                CowStr::Borrowed(title.as_str()),
            ))
        } else if let Some(pair @ (url, title)) = refs.tail.get(&key) {
            if let Some(tracker) = unresolved_out.as_deref_mut() {
                tracker.record(key, Some(pair));
            }
            Some((
                CowStr::Borrowed(url.as_str()),
                CowStr::Borrowed(title.as_str()),
            ))
        } else {
            if let Some(tracker) = unresolved_out.as_deref_mut() {
                tracker.record(key, None);
            }
            None
        }
    };
    Parser::new_with_broken_link_callback(md, md_options(), Some(cb)).collect()
}

#[cfg(test)]
pub(super) fn collect_events_with_refs<'a>(
    md: &'a str,
    refs: &'a ReferenceMap,
) -> Vec<Event<'a>> {
    static EMPTY: std::sync::LazyLock<ReferenceMap> = std::sync::LazyLock::new(ReferenceMap::new);
    collect_events_with_lookup(md, RefLookup::new(refs, &EMPTY), None)
}

/// Appends XML/Pango-escaped text directly into `out` without allocating an intermediate `String`.
pub(super) fn push_escaped_pango(out: &mut String, input: &str) {
    let bytes = input.as_bytes();
    let mut last = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let repl = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#39;",
            _ => continue,
        };
        if last < i {
            out.push_str(&input[last..i]);
        }
        out.push_str(repl);
        last = i + 1;
    }
    if last < input.len() {
        out.push_str(&input[last..]);
    }
}

/// Pure XML/Pango markup escaper (usable in headless unit tests without GTK init).
#[allow(dead_code)]
pub fn escape_pango_markup(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    push_escaped_pango(&mut out, input);
    out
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

    fn has_open_anchor(&self) -> bool {
        self.stack
            .iter()
            .any(|t| matches!(t, InlineTag::Link | InlineTag::Image))
    }

    pub fn push_event(&mut self, event: &Event<'_>) {
        match event {
            Event::Text(text) => push_escaped_pango(&mut self.buf, text),
            Event::Code(code) => {
                self.buf.push_str(
                    "<span font_family=\"monospace\" background=\"#808080\" background_alpha=\"16%\">\u{200A}",
                );
                push_escaped_pango(&mut self.buf, code);
                self.buf.push_str("\u{200A}</span>");
            }
            Event::InlineMath(tex) | Event::DisplayMath(tex) => {
                self.buf.push_str(
                    "<span font_family=\"monospace\" background=\"#808080\" background_alpha=\"12%\">\u{200A}",
                );
                push_escaped_pango(&mut self.buf, tex.trim());
                self.buf.push_str("\u{200A}</span>");
            }
            Event::FootnoteReference(name) => {
                self.buf.push_str("<span size=\"smaller\" rise=\"4500\">[");
                push_escaped_pango(&mut self.buf, name);
                self.buf.push_str("]</span>");
            }
            Event::SoftBreak | Event::HardBreak => self.buf.push('\n'),
            Event::InlineHtml(html) | Event::Html(html) => {
                let trimmed = html.trim();
                if trimmed.eq_ignore_ascii_case("<br>")
                    || trimmed.eq_ignore_ascii_case("<br/>")
                    || trimmed.eq_ignore_ascii_case("<br />")
                {
                    self.buf.push('\n');
                } else if trimmed.eq_ignore_ascii_case("<kbd>") {
                    self.buf.push_str(
                        "<span font_family=\"monospace\" size=\"smaller\" weight=\"semibold\" background=\"#808080\" background_alpha=\"22%\">\u{200A}",
                    );
                    self.stack.push(InlineTag::Kbd);
                } else if trimmed.eq_ignore_ascii_case("</kbd>") {
                    if self.stack.contains(&InlineTag::Kbd) {
                        self.buf.push('\u{200A}');
                        self.close_tag(InlineTag::Kbd);
                    }
                } else if trimmed.eq_ignore_ascii_case("<sup>") {
                    self.buf.push_str("<span size=\"smaller\" rise=\"4500\">");
                    self.stack.push(InlineTag::Superscript);
                } else if trimmed.eq_ignore_ascii_case("</sup>") {
                    self.close_tag(InlineTag::Superscript);
                } else if trimmed.eq_ignore_ascii_case("<sub>") {
                    self.buf.push_str("<span size=\"smaller\" rise=\"-3000\">");
                    self.stack.push(InlineTag::Subscript);
                } else if trimmed.eq_ignore_ascii_case("</sub>") {
                    self.close_tag(InlineTag::Subscript);
                } else if trimmed.eq_ignore_ascii_case("<mark>") {
                    self.buf.push_str(
                        "<span background=\"#e5a50a\" background_alpha=\"26%\">",
                    );
                    self.stack.push(InlineTag::Mark);
                } else if trimmed.eq_ignore_ascii_case("</mark>") {
                    self.close_tag(InlineTag::Mark);
                } else if trimmed.eq_ignore_ascii_case("<u>") {
                    self.buf.push_str("<u>");
                    self.stack.push(InlineTag::Underline);
                } else if trimmed.eq_ignore_ascii_case("</u>") {
                    self.close_tag(InlineTag::Underline);
                } else if trimmed.eq_ignore_ascii_case("</details>")
                    || trimmed.eq_ignore_ascii_case("</summary>")
                {
                    // Handled by block details wrapper
                } else {
                    push_escaped_pango(&mut self.buf, html);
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
                if !url.is_empty() && !self.has_open_anchor() {
                    self.buf.push_str("<a href=\"");
                    push_escaped_pango(&mut self.buf, url);
                    self.buf.push_str("\">");
                    self.stack.push(InlineTag::Link);
                }
            }
            Event::End(TagEnd::Link) => self.close_tag(InlineTag::Link),
            Event::Start(Tag::Image { dest_url, .. }) => {
                let url = dest_url.trim();
                // Pango/GtkLabel forbids nested `<a href="...">` tags, so render linked
                // images (`[![badge](img)](url)`) as plain `[🖼 alt]` inside the outer `<a>`.
                if !url.is_empty() && !self.has_open_anchor() {
                    self.buf.push_str("<a href=\"");
                    push_escaped_pango(&mut self.buf, url);
                    self.buf.push_str("\">🖼 ");
                    self.stack.push(InlineTag::Image);
                } else {
                    self.buf.push_str("[🖼 ");
                }
            }
            Event::End(TagEnd::Image) => {
                if self.stack.contains(&InlineTag::Image) {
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

pub(super) fn try_extract_simple_text_block_with_lookup(
    block_src: &str,
    refs: RefLookup<'_>,
) -> Option<(Option<HeadingLevel>, String)> {
    if refs.is_empty() {
        extract_simple_text_from_iter(Parser::new_ext(block_src, md_options()))
    } else {
        let cb = |broken: BrokenLink<'_>| -> Option<(CowStr<'_>, CowStr<'_>)> {
            let key = normalize_ref_label(broken.reference.as_ref());
            refs.get(&key).map(|(url, title)| {
                (
                    CowStr::Borrowed(url.as_str()),
                    CowStr::Borrowed(title.as_str()),
                )
            })
        };
        extract_simple_text_from_iter(Parser::new_with_broken_link_callback(
            block_src,
            md_options(),
            Some(cb),
        ))
    }
}

fn extract_simple_text_from_iter<'a>(
    mut parser: impl Iterator<Item = Event<'a>>,
) -> Option<(Option<HeadingLevel>, String)> {
    let first = parser.next()?;
    let heading = match first {
        Event::Start(Tag::Paragraph) => None,
        Event::Start(Tag::Heading { level, .. }) => Some(level),
        _ => return None,
    };

    let mut builder = InlineMarkupBuilder::new();
    for ev in parser {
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
            Event::Html(ref html) | Event::InlineHtml(ref html) if is_details_open(html) => {
                return None;
            }
            other => builder.push_event(&other),
        }
    }
    Some((heading, builder.finish()))
}

pub(super) fn collect_cell_markup(events: &[Event<'_>], idx: &mut usize) -> String {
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

pub(super) fn find_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    if needle_lower.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle_lower.len())
        .position(|w| w.eq_ignore_ascii_case(needle_lower))
}

pub(super) fn is_details_open(html: &str) -> bool {
    find_ascii_ci(html.as_bytes(), b"<details").is_some()
}

pub(super) fn extract_summary_text(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let start_tag = find_ascii_ci(bytes, b"<summary")?;
    let after_open = html[start_tag..].find('>')? + start_tag + 1;
    let end_rel = find_ascii_ci(&bytes[after_open..], b"</summary>")?;
    let end_tag = after_open + end_rel;
    let inner = html[after_open..end_tag].trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

#[cfg(test)]
mod tests {
    use pulldown_cmark::{BlockQuoteKind, Event, Parser, Tag};

    use super::{
        super::md_options, collect_events_with_refs, collect_reference_definitions,
        escape_pango_markup, extract_summary_text, inline_markdown_to_pango, InlineMarkupBuilder,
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

    #[test]
    fn preserves_tildes_and_carets_in_technical_prose_while_keeping_strikethrough() {
        let md = "~5–10 люкс (а не ~0.6), пути ~/.config и ~/.cache, SemVer ^1.0 / ^2.0, ~~старое~~";
        let markup = inline_markdown_to_pango(md);
        assert!(markup.contains("~5–10 люкс"));
        assert!(markup.contains("~0.6"));
        assert!(markup.contains("~/.config"));
        assert!(markup.contains("~/.cache"));
        assert!(markup.contains("^1.0"));
        assert!(markup.contains("<s>старое</s>"));
        assert!(!markup.contains("rise=\"-3000\""));
        assert!(!markup.contains("rise=\"4500\""));
        assert_valid_pango_markup(&markup);
    }

    #[test]
    fn linked_image_badge_never_emits_nested_anchor_tags() {
        let md = "[![CI Status](https://img.shields.io/badge/build-ok-green.svg)](https://example.com/ci)";
        let markup = inline_markdown_to_pango(md);
        assert_eq!(markup.matches("<a ").count(), 1, "markup: {markup}");
        assert_eq!(markup.matches("</a>").count(), 1, "markup: {markup}");
        assert!(markup.contains("<a href=\"https://example.com/ci\">"));
        assert!(markup.contains("CI Status"));
        assert_valid_pango_markup(&markup);
    }

    #[test]
    fn reference_style_links_resolve_across_split_block_slices() {
        let full = "Смотрите [документацию][1] и [исходник][src].\n\nЕщё абзац.\n\n[1]: https://example.com/docs\n[src]: https://example.com/src";
        let refs = collect_reference_definitions(full);
        let first_block = "Смотрите [документацию][1] и [исходник][src].";
        let events = collect_events_with_refs(first_block, &refs);
        let mut builder = InlineMarkupBuilder::new();
        for ev in &events {
            match ev {
                Event::Start(Tag::Paragraph) | Event::End(pulldown_cmark::TagEnd::Paragraph) => {}
                other => builder.push_event(other),
            }
        }
        let markup = builder.finish();
        assert!(markup.contains("<a href=\"https://example.com/docs\">документацию</a>"));
        assert!(markup.contains("<a href=\"https://example.com/src\">исходник</a>"));
        assert_valid_pango_markup(&markup);
    }

    #[test]
    fn image_with_nested_link_and_unclosed_html_emits_valid_single_anchor_pango() {
        let md1 = "![[inner](https://inner.example)](https://outer.example)";
        let m1 = inline_markdown_to_pango(md1);
        assert_eq!(m1.matches("<a ").count(), 1, "m1: {m1}");
        assert_eq!(m1.matches("</a>").count(), 1, "m1: {m1}");
        assert!(m1.contains("https://outer.example"));
        assert!(!m1.contains("https://inner.example"));
        assert_valid_pango_markup(&m1);

        let md2 = "![<u>unclosed](https://img.example) trailing";
        let m2 = inline_markdown_to_pango(md2);
        assert_eq!(m2.matches("<a ").count(), 1, "m2: {m2}");
        assert_eq!(m2.matches("</a>").count(), 1, "m2: {m2}");
        assert_valid_pango_markup(&m2);

        let md3 = "[outer ![<u>badge](https://img.example) text](https://link.example)";
        let m3 = inline_markdown_to_pango(md3);
        assert_eq!(m3.matches("<a ").count(), 1, "m3: {m3}");
        assert_eq!(m3.matches("</a>").count(), 1, "m3: {m3}");
        assert_valid_pango_markup(&m3);
    }
}
