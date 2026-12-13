use std::rc::Rc;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Tag, TagEnd};

use crate::i18n;
use crate::ui::code_block::{CodeBlockWidget, normalize_language_id};

use super::cards::{
    build_alert_card, build_details_card, build_image_preview_card, build_math_block,
    render_table, try_extract_local_image,
};
use super::inline::{
    InlineMarkupBuilder, RefLookup, UnresolvedRefTracker, collect_events_with_lookup,
    extract_summary_text, is_details_open,
};
use super::pacer::count_details_tag;
use super::MarkdownCallbacks;

pub(super) fn attach_link_handler(label: &gtk::Label, on_open_uri: &Rc<dyn Fn(&str)>) {
    let open_cb = Rc::clone(on_open_uri);
    label.connect_activate_link(move |_lbl, uri| {
        open_cb(uri);
        glib::Propagation::Stop
    });
}

pub(super) fn build_markup_label(
    markup: &str,
    heading: Option<HeadingLevel>,
    on_open_uri: &Rc<dyn Fn(&str)>,
) -> gtk::Label {
    let label = gtk::Label::builder()
        .halign(gtk::Align::Fill)
        .hexpand(true)
        .xalign(0.0)
        .width_chars(0)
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

    if markup.contains("<a ") {
        attach_link_handler(&label, on_open_uri);
    }

    label
}

/// Renders an arbitrary Markdown snippet into a list of native GTK4 block widgets,
/// resolving document-wide reference link definitions via `refs`.
pub(super) fn render_markdown_blocks_with_lookup(
    md: &str,
    callbacks: &MarkdownCallbacks,
    list_depth: usize,
    refs: RefLookup<'_>,
    unresolved_out: Option<&mut UnresolvedRefTracker>,
) -> Vec<gtk::Widget> {
    let events = collect_events_with_lookup(md, refs, unresolved_out);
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
                let para_start = *idx;
                let mut para_end = events.len();
                while *idx < events.len() {
                    if matches!(events[*idx], Event::End(TagEnd::Paragraph)) {
                        para_end = *idx;
                        *idx += 1;
                        break;
                    }
                    *idx += 1;
                }
                let para_events = &events[para_start..para_end];

                // Check for standalone DisplayMath block (`$$ ... $$`)
                if para_events.len() == 1 {
                    if let Event::DisplayMath(tex) = &para_events[0] {
                        if let Some(inline_widget) = callbacks
                            .render_inline_diagram
                            .as_ref()
                            .and_then(|f| f("latex", tex.trim()))
                        {
                            widgets.push(inline_widget);
                        } else {
                            widgets.push(build_math_block(tex, callbacks).upcast());
                        }
                        continue;
                    }
                }

                // Check for standalone local image thumbnail (`![alt](/path/to/image.png)`)
                if let Some((img_path, alt)) =
                    try_extract_local_image(para_events, callbacks.session_cwd.as_deref())
                {
                    widgets.push(build_image_preview_card(&img_path, &alt, callbacks).upcast());
                    continue;
                }

                let mut builder = InlineMarkupBuilder::new();
                for ev in para_events {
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
                let (disp_lang, _) = normalize_language_id(&info);
                let lower_lang = disp_lang.to_ascii_lowercase();
                if matches!(lower_lang.as_str(), "mermaid" | "latex" | "tex" | "math")
                    && let Some(inline_widget) = callbacks
                        .render_inline_diagram
                        .as_ref()
                        .and_then(|f| {
                            let kind = if lower_lang == "mermaid" {
                                "mermaid"
                            } else {
                                "latex"
                            };
                            f(kind, &code)
                        })
                {
                    widgets.push(inline_widget);
                    continue;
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
                let inner_events = slice_until_matching_end(
                    events,
                    idx,
                    |e| matches!(e, Event::Start(Tag::BlockQuote(_))),
                    |e| matches!(e, Event::End(TagEnd::BlockQuote(_))),
                );
                let mut sub_idx = 0;
                let children =
                    render_event_slice(inner_events, &mut sub_idx, callbacks, list_depth);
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
                let inner_events = slice_until_matching_end(
                    events,
                    idx,
                    |e| matches!(e, Event::Start(Tag::FootnoteDefinition(_))),
                    |e| matches!(e, Event::End(TagEnd::FootnoteDefinition)),
                );
                let mut sub_idx = 0;
                let children =
                    render_event_slice(inner_events, &mut sub_idx, callbacks, list_depth);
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
                if let Some(inline_widget) = callbacks
                    .render_inline_diagram
                    .as_ref()
                    .and_then(|f| f("latex", tex.trim()))
                {
                    widgets.push(inline_widget);
                } else {
                    widgets.push(build_math_block(tex, callbacks).upcast());
                }
                *idx += 1;
            }
            Event::Html(html) | Event::InlineHtml(html) if is_details_open(html) => {
                flush_loose(&mut loose_inline, &mut widgets);
                let open_html = html.to_string();
                *idx += 1;
                let mut summary_title = extract_summary_text(&open_html);
                let mut inner_events: Vec<Event<'_>> = Vec::new();
                let opens0 = count_details_tag(&open_html, "<details");
                let closes0 = count_details_tag(&open_html, "</details>");
                let mut depth = opens0.saturating_sub(closes0);
                while *idx < events.len() && depth > 0 {
                    if let Event::Html(h) | Event::InlineHtml(h) = &events[*idx] {
                        let opens = count_details_tag(h, "<details");
                        let closes = count_details_tag(h, "</details>");
                        if summary_title.is_none()
                            && let Some(s) = extract_summary_text(h)
                        {
                            summary_title = Some(s);
                            if opens == 0 && closes == 0 {
                                *idx += 1;
                                continue;
                            }
                        }
                        if opens > 0 || closes > 0 {
                            depth = (depth + opens).saturating_sub(closes);
                            if depth == 0 {
                                *idx += 1;
                                break;
                            }
                            if opens == 0 {
                                *idx += 1;
                                continue;
                            }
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
                        summary_title
                            .as_deref()
                            .unwrap_or_else(|| i18n::t("chat.md.details_default")),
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
                widgets.push(table_widget);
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

                let item_events = slice_until_matching_end(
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

                let ordered_str: String;
                let marker_str: &str = if let Some(checked) = task_marker {
                    if checked { "☑" } else { "☐" }
                } else if ordered_start.is_some() {
                    ordered_str = format!("{item_num}.");
                    item_num += 1;
                    &ordered_str
                } else {
                    match list_depth % 3 {
                        0 => "•",
                        1 => "◦",
                        _ => "▪",
                    }
                };

                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Start)
                    .build();

                let marker_lbl = gtk::Label::builder()
                    .label(marker_str)
                    .valign(gtk::Align::Start)
                    .css_classes(["md-list-marker"])
                    .build();

                let mut children =
                    render_event_slice(item_events, &mut sub_idx, callbacks, list_depth + 1);
                row.append(&marker_lbl);
                if children.len() == 1 {
                    let single = children.pop().expect("len == 1");
                    single.set_hexpand(true);
                    row.append(&single);
                } else {
                    let content_box = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(4)
                        .hexpand(true)
                        .build();
                    for child in children {
                        content_box.append(&child);
                    }
                    row.append(&content_box);
                }
                list_box.append(&row);
            }
            _ => {
                *idx += 1;
            }
        }
    }

    list_box
}

fn slice_until_matching_end<'s, 'e, FStart, FEnd>(
    events: &'s [Event<'e>],
    idx: &mut usize,
    is_start: FStart,
    is_end: FEnd,
) -> &'s [Event<'e>]
where
    FStart: Fn(&Event<'e>) -> bool,
    FEnd: Fn(&Event<'e>) -> bool,
{
    let start = *idx;
    let mut end = events.len();
    let mut depth: usize = 1;
    while *idx < events.len() {
        let ev = &events[*idx];
        *idx += 1;
        if is_start(ev) {
            depth += 1;
        } else if is_end(ev) {
            depth -= 1;
            if depth == 0 {
                end = *idx - 1;
                break;
            }
        }
    }
    &events[start..end]
}
