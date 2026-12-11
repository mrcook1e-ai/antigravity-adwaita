use std::collections::HashMap;

use pulldown_cmark::{BrokenLink, CowStr, Event, HeadingLevel, Parser, Tag, TagEnd};

use super::md_options;

pub(super) type ReferenceMap = HashMap<String, (String, String)>;

pub(super) fn normalize_ref_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) fn collect_reference_definitions(src: &str) -> ReferenceMap {
    let parser = Parser::new_ext(src, md_options());
    let mut map = ReferenceMap::new();
    for (label, def) in parser.reference_definitions().iter() {
        map.insert(
            normalize_ref_label(label),
            (
                def.dest.to_string(),
                def.title.as_deref().unwrap_or("").to_string(),
            ),
        );
    }
    map
}

pub(super) fn collect_events_with_refs<'a>(
    md: &'a str,
    refs: &'a ReferenceMap,
) -> Vec<Event<'a>> {
    if refs.is_empty() {
        return Parser::new_ext(md, md_options()).collect();
    }
    let cb = |broken: BrokenLink<'a>| -> Option<(CowStr<'a>, CowStr<'a>)> {
        let key = normalize_ref_label(broken.reference.as_ref());
        refs.get(&key)
            .map(|(url, title)| (CowStr::from(url.clone()), CowStr::from(title.clone())))
    };
    Parser::new_with_broken_link_callback(md, md_options(), Some(cb)).collect()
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
                if !url.is_empty() && !self.stack.contains(&InlineTag::Link) {
                    self.buf.push_str("<a href=\"");
                    self.buf.push_str(&escape_pango_markup(url));
                    self.buf.push_str("\">");
                    self.stack.push(InlineTag::Link);
                }
            }
            Event::End(TagEnd::Link) => self.close_tag(InlineTag::Link),
            Event::Start(Tag::Image { dest_url, .. }) => {
                let url = dest_url.trim();
                // Pango/GtkLabel forbids nested `<a href="...">` tags, so render linked
                // images (`[![badge](img)](url)`) as plain `[🖼 alt]` inside the outer `<a>`.
                if !url.is_empty() && !self.stack.contains(&InlineTag::Link) {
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

pub(super) fn try_extract_simple_text_block_with_refs(
    block_src: &str,
    refs: &ReferenceMap,
) -> Option<(Option<HeadingLevel>, String)> {
    let events = collect_events_with_refs(block_src, refs);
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

pub(super) fn is_details_open(html: &str) -> bool {
    html.to_ascii_lowercase().contains("<details")
}

pub(super) fn extract_summary_text(html: &str) -> Option<String> {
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
}
