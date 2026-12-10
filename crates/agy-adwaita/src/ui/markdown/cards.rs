use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use pulldown_cmark::{Alignment, BlockQuoteKind, Event, Tag, TagEnd};

use crate::state::{PreviewItem, PreviewObjectKind, folder_display_name};

use super::MarkdownCallbacks;
use super::inline::collect_cell_markup;

const MAX_INLINE_TABLE_COLS: usize = 6;
const COMPACT_COL_MAX_CHARS: usize = 22;

struct ParsedTableRow {
    is_header: bool,
    cells: Vec<(String, usize)>,
}

/// Counts visible characters inside a Pango markup string by stripping XML tags and decoding basic entities.
fn visible_markup_char_len(markup: &str) -> usize {
    let mut len = 0usize;
    let mut in_tag = false;
    let mut chars = markup.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if in_tag => {}
            '&' => {
                for next in chars.by_ref() {
                    if next == ';' {
                        break;
                    }
                }
                len += 1;
            }
            _ => len += 1,
        }
    }
    len
}

/// Decides which columns should receive extra horizontal expansion space so short badge/version
/// columns stay compact while prose columns wrap cleanly inside the available container width.
fn compute_column_expand_flags(col_max_chars: &[usize]) -> Vec<bool> {
    let n = col_max_chars.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![true];
    }
    let threshold = if n <= 2 { 16 } else { COMPACT_COL_MAX_CHARS };
    let mut flags: Vec<bool> = col_max_chars.iter().map(|&c| c > threshold).collect();
    if !flags.iter().any(|&f| f) {
        // Every column is short — let all columns share width evenly rather than bunching left.
        flags.fill(true);
    }
    flags
}

pub(super) fn render_table(
    events: &[Event<'_>],
    idx: &mut usize,
    alignments: &[Alignment],
    callbacks: &MarkdownCallbacks,
) -> gtk::Widget {
    let mut rows: Vec<ParsedTableRow> = Vec::new();

    while *idx < events.len() {
        match &events[*idx] {
            Event::End(TagEnd::Table) => {
                *idx += 1;
                break;
            }
            Event::Start(Tag::TableHead) => {
                *idx += 1;
                let mut cells = Vec::new();
                while *idx < events.len() {
                    match &events[*idx] {
                        Event::End(TagEnd::TableHead) => {
                            *idx += 1;
                            break;
                        }
                        Event::Start(Tag::TableCell) => {
                            *idx += 1;
                            let markup = collect_cell_markup(events, idx);
                            let vis_len = visible_markup_char_len(&markup);
                            cells.push((markup, vis_len));
                        }
                        _ => *idx += 1,
                    }
                }
                if !cells.is_empty() {
                    rows.push(ParsedTableRow {
                        is_header: true,
                        cells,
                    });
                }
            }
            Event::Start(Tag::TableRow) => {
                *idx += 1;
                let mut cells = Vec::new();
                while *idx < events.len() {
                    match &events[*idx] {
                        Event::End(TagEnd::TableRow) => {
                            *idx += 1;
                            break;
                        }
                        Event::Start(Tag::TableCell) => {
                            *idx += 1;
                            let markup = collect_cell_markup(events, idx);
                            let vis_len = visible_markup_char_len(&markup);
                            cells.push((markup, vis_len));
                        }
                        _ => *idx += 1,
                    }
                }
                if !cells.is_empty() {
                    rows.push(ParsedTableRow {
                        is_header: false,
                        cells,
                    });
                }
            }
            _ => *idx += 1,
        }
    }

    let col_count = rows
        .iter()
        .map(|r| r.cells.len())
        .max()
        .unwrap_or(0)
        .max(alignments.len());

    let mut col_max_chars = vec![0usize; col_count];
    for row in &rows {
        for (c, (_, vis_len)) in row.cells.iter().enumerate() {
            if c < col_count {
                col_max_chars[c] = col_max_chars[c].max(*vis_len);
            }
        }
    }
    let expand_flags = compute_column_expand_flags(&col_max_chars);
    let needs_hscroll = col_count > MAX_INLINE_TABLE_COLS;

    let grid = gtk::Grid::builder()
        .row_spacing(0)
        .column_spacing(0)
        .hexpand(true)
        .halign(gtk::Align::Fill)
        .vexpand(false)
        .valign(gtk::Align::Start)
        .css_classes(["md-table"])
        .build();

    let total_rows = rows.len();
    for (r_idx, row) in rows.iter().enumerate() {
        let is_last_row = r_idx + 1 == total_rows;
        for c_idx in 0..col_count {
            let markup = row
                .cells
                .get(c_idx)
                .map(|(m, _)| m.as_str())
                .unwrap_or("");
            let expand = expand_flags.get(c_idx).copied().unwrap_or(true);
            let is_last_col = c_idx + 1 == col_count;
            let cell = build_table_cell(
                markup,
                row.is_header,
                r_idx as i32,
                is_last_row,
                is_last_col,
                expand,
                needs_hscroll,
                alignments.get(c_idx).copied(),
                &callbacks.on_open_uri,
            );
            grid.attach(&cell, c_idx as i32, r_idx as i32, 1, 1);
        }
    }

    if needs_hscroll {
        gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .propagate_natural_height(true)
            .vexpand(false)
            .valign(gtk::Align::Start)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["md-table-wrap"])
            .child(&grid)
            .build()
            .upcast()
    } else {
        // Direct container without ScrolledWindow preserves exact GTK4 height-for-width
        // measurement for wrapped labels: zero trailing empty void and zero runaway columns.
        let frame = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .halign(gtk::Align::Fill)
            .vexpand(false)
            .valign(gtk::Align::Start)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["md-table-wrap"])
            .build();
        frame.append(&grid);
        frame.upcast()
    }
}

pub(super) fn build_alert_card(kind: BlockQuoteKind, children: Vec<gtk::Widget>) -> gtk::Box {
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

pub(super) fn build_math_block(tex: &str, callbacks: &MarkdownCallbacks) -> gtk::Box {
    let trimmed = tex.trim().to_string();
    let wrap = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes(["md-math-block"])
        .build();

    let lbl = gtk::Label::builder()
        .label(&trimmed)
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .selectable(true)
        .css_classes(["monospace", "md-math-text"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false)
        .propagate_natural_height(true)
        .hexpand(true)
        .child(&lbl)
        .build();
    wrap.append(&scroller);

    if let Some(preview_cb) = callbacks.on_preview.clone() {
        let btn = gtk::Button::builder()
            .icon_name("view-reveal-symbolic")
            .tooltip_text("Открыть рендер формулы LaTeX/KaTeX в панели предпросмотра")
            .focus_on_click(false)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        btn.connect_clicked(move |_| {
            let line_cnt = trimmed.lines().count().max(1);
            preview_cb(PreviewItem {
                id: format!("latex:{}:{}", trimmed.len(), line_cnt),
                title: "Формула LaTeX".to_string(),
                subtitle: Some(format!("{line_cnt} строк")),
                icon_name: "accessories-calculator-symbolic",
                badge: Some("LaTeX".to_string()),
                kind: PreviewObjectKind::Latex {
                    source: trimmed.clone(),
                },
            });
        });
        wrap.append(&btn);
    }

    wrap
}

pub(super) fn build_details_card(summary: &str, children: Vec<gtk::Widget>) -> gtk::Box {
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

pub(super) fn try_extract_local_image(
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

pub(super) fn build_image_preview_card(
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

#[allow(clippy::too_many_arguments)]
fn build_table_cell(
    markup: &str,
    is_header: bool,
    row_idx: i32,
    is_last_row: bool,
    is_last_col: bool,
    expand: bool,
    in_hscroll: bool,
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
        .valign(gtk::Align::Fill)
        .hexpand(expand)
        .vexpand(false)
        .xalign(xalign)
        .yalign(0.0)
        .wrap(expand || in_hscroll)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["md-table-cell"])
        .build();

    if expand {
        lbl.set_width_chars(0);
        if in_hscroll {
            lbl.set_max_width_chars(28);
        }
    }
    if is_header {
        lbl.add_css_class("md-table-header");
    } else if row_idx % 2 == 0 {
        lbl.add_css_class("md-table-row-alt");
    }
    if is_last_row {
        lbl.add_css_class("md-table-last-row");
    }
    if is_last_col {
        lbl.add_css_class("md-table-last-col");
    }

    lbl.set_markup(markup);

    let open_cb = Rc::clone(on_open_uri);
    lbl.connect_activate_link(move |_, uri| {
        open_cb(uri);
        glib::Propagation::Stop
    });

    lbl
}

#[cfg(test)]
mod tests {
    use super::{compute_column_expand_flags, visible_markup_char_len};

    #[test]
    fn computes_visible_length_ignoring_pango_markup_tags() {
        assert_eq!(visible_markup_char_len("<b>Phase 0</b>"), 7);
        assert_eq!(
            visible_markup_char_len("<tt>v0.3.0</tt> &amp; ok"),
            11
        );
        assert_eq!(visible_markup_char_len(""), 0);
    }

    #[test]
    fn keeps_compact_columns_tight_and_expands_prose_columns() {
        // Phase | Version | Main result | System deps
        assert_eq!(
            compute_column_expand_flags(&[7, 10, 140, 85]),
            vec![false, false, true, true]
        );
        // All short columns share width evenly
        assert_eq!(
            compute_column_expand_flags(&[6, 8, 5]),
            vec![true, true, true]
        );
        // Single column always expands
        assert_eq!(compute_column_expand_flags(&[5]), vec![true]);
    }
}
