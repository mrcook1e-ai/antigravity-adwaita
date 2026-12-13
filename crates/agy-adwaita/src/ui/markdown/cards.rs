use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use pulldown_cmark::{Alignment, BlockQuoteKind, Event, Tag, TagEnd};

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind, folder_display_name};

use super::MarkdownCallbacks;
use super::inline::collect_cell_markup;

const MAX_INLINE_TABLE_COLS: usize = 5;
const COMPACT_COL_MAX_CHARS: usize = 22;
const MIN_HSCROLL_TABLE_TOTAL_CHARS: usize = 60;
const INLINE_TINY_COL_MAX_CHARS: usize = 6;
const INLINE_TINY_COL_MIN_WIDTH: usize = 5;
const HSCROLL_COL_MIN_CHARS: usize = 4;
const HSCROLL_COL_MAX_CHARS: usize = 28;
const INITIAL_VISIBLE_TABLE_ROWS: usize = 40;
const EXPAND_TABLE_ROWS_BATCH: usize = 80;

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
    let total_col_chars: usize = col_max_chars.iter().sum();
    let needs_hscroll = should_use_hscroll_table(col_count, total_col_chars);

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
    let initial_rows = initial_visible_row_count(total_rows);
    let layout_ctx = TableLayoutCtx {
        col_count,
        col_max_chars: &col_max_chars,
        expand_flags: &expand_flags,
        needs_hscroll,
        alignments,
        on_open_uri: &callbacks.on_open_uri,
    };
    let last_row_cells = attach_table_rows(&grid, &rows, 0, initial_rows, initial_rows, &layout_ctx);

    let has_more = total_rows > initial_rows;

    let table_body: gtk::Widget = if needs_hscroll {
        let mut sc_builder = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .propagate_natural_height(true)
            .kinetic_scrolling(false)
            .vexpand(false)
            .valign(gtk::Align::Start)
            .overflow(gtk::Overflow::Hidden)
            .child(&grid);
        if !has_more {
            sc_builder = sc_builder.css_classes(["md-table-wrap"]);
        }
        sc_builder.build().upcast()
    } else if !has_more {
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
        return frame.upcast();
    } else {
        grid.clone().upcast()
    };

    if !has_more {
        return table_body;
    }

    let frame = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .halign(gtk::Align::Fill)
        .vexpand(false)
        .valign(gtk::Align::Start)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["md-table-wrap"])
        .build();
    frame.append(&table_body);

    let more_btn = gtk::Button::builder()
        .label(format_table_more_label(initial_rows, total_rows))
        .focus_on_click(false)
        .hexpand(true)
        .css_classes(["flat", "caption", "md-table-more-btn"])
        .build();

    let state = Rc::new(RefCell::new(TablePaginationState {
        rows,
        shown: initial_rows,
        col_count,
        col_max_chars,
        expand_flags,
        needs_hscroll,
        alignments: alignments.to_vec(),
        last_row_cells,
    }));
    let grid_ref = grid;
    let open_cb = Rc::clone(&callbacks.on_open_uri);
    let btn_weak = more_btn.downgrade();
    more_btn.connect_clicked(move |_| {
        let mut st = state.borrow_mut();
        if st.shown >= st.rows.len() {
            return;
        }
        for cell in st.last_row_cells.drain(..) {
            cell.remove_css_class("md-table-last-row");
        }
        let next_end = next_table_expand_end(st.shown, st.rows.len());
        let ctx = TableLayoutCtx {
            col_count: st.col_count,
            col_max_chars: &st.col_max_chars,
            expand_flags: &st.expand_flags,
            needs_hscroll: st.needs_hscroll,
            alignments: &st.alignments,
            on_open_uri: &open_cb,
        };
        let new_last = attach_table_rows(&grid_ref, &st.rows, st.shown, next_end, next_end, &ctx);
        st.shown = next_end;
        st.last_row_cells = new_last;

        let done = st.shown >= st.rows.len();
        let next_label = if done {
            st.rows.clear();
            st.rows.shrink_to_fit();
            st.last_row_cells.clear();
            None
        } else {
            Some(format_table_more_label(st.shown, st.rows.len()))
        };
        drop(st);

        if let Some(btn) = btn_weak.upgrade() {
            if let Some(lbl) = next_label {
                btn.set_label(&lbl);
            } else if let Some(parent) = btn.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
                parent.remove(&btn);
            } else {
                btn.set_visible(false);
            }
        }
    });
    frame.append(&more_btn);
    frame.upcast()
}

struct TableLayoutCtx<'a> {
    col_count: usize,
    col_max_chars: &'a [usize],
    expand_flags: &'a [bool],
    needs_hscroll: bool,
    alignments: &'a [Alignment],
    on_open_uri: &'a Rc<dyn Fn(&str)>,
}

struct TablePaginationState {
    rows: Vec<ParsedTableRow>,
    shown: usize,
    col_count: usize,
    col_max_chars: Vec<usize>,
    expand_flags: Vec<bool>,
    needs_hscroll: bool,
    alignments: Vec<Alignment>,
    last_row_cells: Vec<gtk::Label>,
}

fn initial_visible_row_count(total_rows: usize) -> usize {
    total_rows.min(INITIAL_VISIBLE_TABLE_ROWS)
}

fn next_table_expand_end(shown: usize, total_rows: usize) -> usize {
    shown.saturating_add(EXPAND_TABLE_ROWS_BATCH).min(total_rows)
}

fn format_table_more_label_for(lang: i18n::Lang, shown: usize, total_rows: usize) -> String {
    let remaining = total_rows.saturating_sub(shown);
    if remaining <= EXPAND_TABLE_ROWS_BATCH {
        i18n::tn_for(lang, "chat.md.table_show_more", remaining)
    } else {
        let batch_str = EXPAND_TABLE_ROWS_BATCH.to_string();
        let rem_str = remaining.to_string();
        let key = format!(
            "chat.md.table_show_more_batch.{}",
            i18n::plural_suffix(lang, remaining)
        );
        i18n::tf_for(lang, &key, &[("batch", &batch_str), ("n", &rem_str)])
    }
}

fn format_table_more_label(shown: usize, total_rows: usize) -> String {
    format_table_more_label_for(i18n::current_lang(), shown, total_rows)
}

fn attach_table_rows(
    grid: &gtk::Grid,
    rows: &[ParsedTableRow],
    start_row: usize,
    end_row: usize,
    visible_total_rows: usize,
    ctx: &TableLayoutCtx<'_>,
) -> Vec<gtk::Label> {
    let mut last_row_cells = Vec::new();
    for (r_idx, row) in rows
        .iter()
        .enumerate()
        .take(end_row)
        .skip(start_row)
    {
        let is_last_row = r_idx + 1 == visible_total_rows;
        for c_idx in 0..ctx.col_count {
            let markup = row
                .cells
                .get(c_idx)
                .map(|(m, _)| m.as_str())
                .unwrap_or("");
            let expand = ctx.expand_flags.get(c_idx).copied().unwrap_or(true);
            let col_chars = ctx.col_max_chars.get(c_idx).copied().unwrap_or(0);
            let is_last_col = c_idx + 1 == ctx.col_count;
            let cell = build_table_cell(
                markup,
                row.is_header,
                r_idx as i32,
                is_last_row,
                is_last_col,
                expand,
                col_chars,
                ctx.needs_hscroll,
                ctx.alignments.get(c_idx).copied(),
                ctx.on_open_uri,
            );
            grid.attach(&cell, c_idx as i32, r_idx as i32, 1, 1);
            if is_last_row {
                last_row_cells.push(cell);
            }
        }
    }
    last_row_cells
}

pub(super) fn build_alert_card(kind: BlockQuoteKind, children: Vec<gtk::Widget>) -> gtk::Box {
    let (icon_name, title, style_class) = match kind {
        BlockQuoteKind::Note => (
            "agy-info-circle-symbolic",
            i18n::t("chat.md.alert.note"),
            "md-alert-note",
        ),
        BlockQuoteKind::Tip => (
            "agy-bulb-symbolic",
            i18n::t("chat.md.alert.tip"),
            "md-alert-tip",
        ),
        BlockQuoteKind::Important => (
            "agy-alert-circle-symbolic",
            i18n::t("chat.md.alert.important"),
            "md-alert-important",
        ),
        BlockQuoteKind::Warning => (
            "agy-alert-triangle-symbolic",
            i18n::t("chat.md.alert.warning"),
            "md-alert-warning",
        ),
        BlockQuoteKind::Caution => (
            "agy-alert-circle-symbolic",
            i18n::t("chat.md.alert.caution"),
            "md-alert-caution",
        ),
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
            .icon_name("agy-eye-symbolic")
            .tooltip_text(i18n::t("chat.md.open_latex_tooltip"))
            .focus_on_click(false)
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        btn.connect_clicked(move |_| {
            let line_cnt = trimmed.lines().count().max(1);
            preview_cb(PreviewItem {
                id: format!("latex:{}:{}", trimmed.len(), line_cnt),
                title: i18n::t("chat.code.latex_title").to_string(),
                subtitle: Some(i18n::tn("chat.code.lines", line_cnt)),
                icon_name: "agy-math-symbolic",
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
        .spacing(0)
        .css_classes(["md-details-card"])
        .build();

    let btn_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let chev = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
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
            "agy-chevron-down-symbolic"
        } else {
            "agy-chevron-right-symbolic"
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
    if trimmed.is_empty()
        || trimmed.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || trimmed.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        || trimmed.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"))
    {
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

    if is_image_extension(&candidate) && candidate.is_file() {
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
    let ic = gtk::Image::from_icon_name("agy-photo-symbolic");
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
        .tooltip_text(i18n::t("chat.media.open_image_tooltip"))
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
                icon_name: "agy-photo-symbolic",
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

fn should_use_hscroll_table(col_count: usize, total_col_chars: usize) -> bool {
    col_count > MAX_INLINE_TABLE_COLS && total_col_chars > MIN_HSCROLL_TABLE_TOTAL_CHARS
}

/// Computes `(width_chars, max_width_chars)` for a table cell.
///
/// - For inline tables (no `ScrolledWindow`), GTK4 performs exact height-for-width measurement:
///   prose columns use `width_chars = 0` so narrow windows never overflow, while tiny badge/number
///   columns (`<= 6` chars) retain a small minimum width so headers like `raw` never split vertically.
/// - For horizontally scrollable wide tables (`in_hscroll == true`), GTK4 `ScrolledWindow` uses
///   constant-size measurement and measures vertical height at `min_child_width`. Setting
///   `width_chars == max_width_chars` to a readable per-column width ensures `min_width == nat_width`
///   and completely prevents GTK4 from computing a giant empty vertical void.
fn table_cell_char_bounds(col_max_chars: usize, in_hscroll: bool) -> (i32, Option<i32>) {
    if in_hscroll {
        let w = col_max_chars.clamp(HSCROLL_COL_MIN_CHARS, HSCROLL_COL_MAX_CHARS) as i32;
        (w, Some(w))
    } else if col_max_chars > 0 && col_max_chars <= INLINE_TINY_COL_MAX_CHARS {
        (col_max_chars.min(INLINE_TINY_COL_MIN_WIDTH) as i32, None)
    } else {
        (0, None)
    }
}

#[allow(clippy::too_many_arguments)]
fn build_table_cell(
    markup: &str,
    is_header: bool,
    row_idx: i32,
    is_last_row: bool,
    is_last_col: bool,
    expand: bool,
    col_max_chars: usize,
    in_hscroll: bool,
    alignment: Option<Alignment>,
    on_open_uri: &Rc<dyn Fn(&str)>,
) -> gtk::Label {
    let xalign = match alignment {
        Some(Alignment::Center) => 0.5,
        Some(Alignment::Right) => 1.0,
        _ => 0.0,
    };
    let (width_chars, max_width_chars) = table_cell_char_bounds(col_max_chars, in_hscroll);

    let lbl = gtk::Label::builder()
        .halign(gtk::Align::Fill)
        .valign(gtk::Align::Fill)
        .hexpand(expand)
        .vexpand(false)
        .xalign(xalign)
        .yalign(0.0)
        .width_chars(width_chars)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["md-table-cell"])
        .build();

    if let Some(max_w) = max_width_chars {
        lbl.set_max_width_chars(max_w);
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

    if markup.contains("<a ") {
        let open_cb = Rc::clone(on_open_uri);
        lbl.connect_activate_link(move |_, uri| {
            open_cb(uri);
            glib::Propagation::Stop
        });
    }

    lbl
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use pulldown_cmark::{Event, Tag};

    use crate::i18n::Lang;

    use super::{
        compute_column_expand_flags, format_table_more_label, format_table_more_label_for,
        initial_visible_row_count, next_table_expand_end, should_use_hscroll_table,
        table_cell_char_bounds, try_extract_local_image, visible_markup_char_len,
    };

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

    #[test]
    fn four_and_five_col_tables_stay_inline_and_hscroll_cells_never_collapse_to_zero() {
        // 4-column table stays inline (exact GTK4 height-for-width, zero vertical void)
        assert!(!should_use_hscroll_table(4, 120));
        assert!(!should_use_hscroll_table(5, 160));
        // Tiny 6-column matrix stays inline; wide 6+ column tables scroll horizontally
        assert!(!should_use_hscroll_table(6, 24));
        assert!(should_use_hscroll_table(6, 120));

        // Inline cells: tiny columns keep readable width, prose columns shrink freely
        assert_eq!(table_cell_char_bounds(3, false), (3, None));
        assert_eq!(table_cell_char_bounds(56, false), (0, None));

        // Hscroll cells: width_chars == max_width_chars >= 4 so ScrolledWindow never explodes vertically
        assert_eq!(table_cell_char_bounds(3, true), (4, Some(4)));
        assert_eq!(table_cell_char_bounds(14, true), (14, Some(14)));
        assert_eq!(table_cell_char_bounds(56, true), (28, Some(28)));
    }

    #[test]
    fn paginates_huge_tables_above_40_rows_in_bounded_batches() {
        assert_eq!(initial_visible_row_count(12), 12);
        assert_eq!(initial_visible_row_count(40), 40);
        assert_eq!(initial_visible_row_count(200), 40);

        assert_eq!(format_table_more_label(40, 75), "Show 35 more rows…");
        assert_eq!(
            format_table_more_label(40, 200),
            "Show 80 of 160 more rows…"
        );

        let step1 = next_table_expand_end(40, 200);
        assert_eq!(step1, 120);
        assert_eq!(
            format_table_more_label(step1, 200),
            "Show 80 more rows…"
        );
        assert_eq!(next_table_expand_end(step1, 200), 200);

        // Multi-language plural checks
        assert_eq!(
            format_table_more_label_for(Lang::Ru, 40, 41),
            "Показать ещё 1 строку…"
        );
        assert_eq!(
            format_table_more_label_for(Lang::Ru, 40, 42),
            "Показать ещё 2 строки…"
        );
        assert_eq!(
            format_table_more_label_for(Lang::Ru, 40, 75),
            "Показать ещё 35 строк…"
        );
        assert_eq!(
            format_table_more_label_for(Lang::Ru, 40, 200),
            "Показать ещё 80 из 160 строк…"
        );
        assert_eq!(
            format_table_more_label_for(Lang::Ru, 40, 141),
            "Показать ещё 80 из 101 строки…"
        );
        assert_eq!(
            format_table_more_label_for(Lang::ZhCn, 40, 75),
            "再显示 35 行…"
        );
        assert_eq!(
            format_table_more_label_for(Lang::ZhCn, 40, 200),
            "再显示 80 行（剩余 160 行）…"
        );
    }

    #[test]
    fn non_image_extensions_short_circuit_without_disk_stat() {
        let events = vec![
            Event::Start(Tag::Image {
                link_type: pulldown_cmark::LinkType::Inline,
                dest_url: "/definitely/nonexistent/file.rs".into(),
                title: "".into(),
                id: "".into(),
            }),
            Event::Text("src".into()),
            Event::End(pulldown_cmark::TagEnd::Image),
        ];
        assert!(try_extract_local_image(&events, Some(Path::new("/tmp"))).is_none());
    }
}
