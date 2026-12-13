use std::cell::RefCell;
use std::f64::consts::PI;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use super::StatsDashboardData;
use crate::i18n;
use crate::state::{format_number_spaced, format_tokens};

pub(super) fn render_breakdown(
    breakdown_group: &adw::PreferencesGroup,
    rendered_rows: &RefCell<Vec<gtk::ListBoxRow>>,
    data: &StatsDashboardData,
    show_lifetime: bool,
) {
    for old in rendered_rows.borrow_mut().drain(..) {
        breakdown_group.remove(&old);
    }

    let stats = if show_lifetime {
        &data.lifetime_stats
    } else {
        &data.run_stats
    };

    // Row 1: Calm inline 3-column summary (Cache hit · Total tokens · Active context)
    let summary_grid = gtk::Grid::builder()
        .column_homogeneous(true)
        .column_spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(14)
        .build();

    let (cache_val, cache_sub, cache_warn) = match stats.cache_hit_percent() {
        Some(pct) => (
            format!("{pct:.1}%"),
            i18n::tf(
                "shell.stats.breakdown.from_cache",
                &[("tokens", &format_tokens(stats.cached_read_tokens))],
            ),
            if pct < 25.0 { Some("kpi-warn") } else { None },
        ),
        None => (
            "—".to_string(),
            i18n::t("shell.stats.breakdown.no_data").to_string(),
            None,
        ),
    };

    let total_val = if stats.total_tokens > 0 {
        format_tokens(stats.total_tokens)
    } else {
        "0".to_string()
    };
    let total_sub = i18n::tn(
        "shell.stats.breakdown.turns",
        usize::try_from(stats.turns).unwrap_or(usize::MAX),
    );

    let (ctx_val, ctx_sub, ctx_alert) = match data.active_context {
        Some((used, size)) if size > 0 => {
            let pct = (used as f64 / size as f64 * 100.0).min(100.0);
            let cls = if pct >= 90.0 {
                Some("kpi-bad")
            } else if pct >= 75.0 {
                Some("kpi-warn")
            } else {
                None
            };
            (
                format!("{pct:.0}%"),
                format!("{} / {}", format_tokens(used), format_tokens(size)),
                cls,
            )
        }
        _ => (
            "—".to_string(),
            i18n::t("shell.stats.breakdown.no_active_chat").to_string(),
            None,
        ),
    };

    summary_grid.attach(
        &make_metric_col(
            i18n::t("shell.stats.breakdown.cache_hit"),
            &cache_val,
            &cache_sub,
            cache_warn,
        ),
        0,
        0,
        1,
        1,
    );
    summary_grid.attach(
        &make_metric_col(
            i18n::t("shell.stats.breakdown.total_tokens"),
            &total_val,
            &total_sub,
            None,
        ),
        1,
        0,
        1,
        1,
    );
    summary_grid.attach(
        &make_metric_col(
            i18n::t("shell.stats.breakdown.chat_context"),
            &ctx_val,
            &ctx_sub,
            ctx_alert,
        ),
        2,
        0,
        1,
        1,
    );

    let summary_row = gtk::ListBoxRow::builder()
        .activatable(false)
        .selectable(false)
        .child(&summary_grid)
        .build();
    breakdown_group.add(&summary_row);

    // Row 2: Thin proportional token bar + clean tabular legend
    let cached_read = stats.cached_read_tokens;
    let cached_write = stats.cached_write_tokens;
    let uncached_in = stats.uncached_input_tokens();
    let output = stats.output_tokens;
    let thought = stats.thought_tokens;
    let sum = cached_read + cached_write + uncached_in + output + thought;

    let detail_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(14)
        .build();

    let bar = make_stacked_token_bar(cached_read, cached_write, uncached_in, output, thought);
    detail_box.append(&bar);

    if sum == 0 {
        let empty = gtk::Label::builder()
            .label(i18n::t("shell.stats.breakdown.empty_hint"))
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build();
        detail_box.append(&empty);
    } else {
        let legend = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .build();

        let rows = [
            (
                i18n::t("shell.stats.breakdown.cache_read"),
                cached_read,
                "#2ec27e",
            ),
            (
                i18n::t("shell.stats.breakdown.cache_write"),
                cached_write,
                "#3584e4",
            ),
            (
                i18n::t("shell.stats.breakdown.uncached_input"),
                uncached_in,
                "#9a9996",
            ),
            (i18n::t("shell.stats.breakdown.output"), output, "#9141ac"),
            (
                i18n::t("shell.stats.breakdown.reasoning"),
                thought,
                "#e5a50a",
            ),
        ];

        for (label, count, color_hex) in rows {
            let pct = count as f64 / sum as f64 * 100.0;
            legend.append(&make_legend_row(label, count, pct, color_hex));
        }
        detail_box.append(&legend);
    }

    let detail_row = gtk::ListBoxRow::builder()
        .activatable(false)
        .selectable(false)
        .child(&detail_box)
        .build();
    breakdown_group.add(&detail_row);

    let mut rows = rendered_rows.borrow_mut();
    rows.push(summary_row);
    rows.push(detail_row);
}

fn make_metric_col(title: &str, value: &str, sub: &str, alert_class: Option<&str>) -> gtk::Box {
    let col = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .build();

    let title_lbl = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    let val_lbl = gtk::Label::builder()
        .label(value)
        .halign(gtk::Align::Start)
        .css_classes(["stats-metric-value"])
        .build();
    if let Some(cls) = alert_class {
        val_lbl.add_css_class(cls);
    }

    let sub_lbl = gtk::Label::builder()
        .label(sub)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    col.append(&title_lbl);
    col.append(&val_lbl);
    col.append(&sub_lbl);
    col
}

fn make_stacked_token_bar(
    cached_read: u64,
    cached_write: u64,
    uncached_in: u64,
    output: u64,
    thought: u64,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_height(8)
        .hexpand(true)
        .build();

    area.set_draw_func(move |_area, cr, w, h| {
        let wf = w as f64;
        let hf = h as f64;
        let r = hf / 2.0;

        // Pill clip path
        cr.new_sub_path();
        cr.arc(wf - r, r, r, -PI / 2.0, PI / 2.0);
        cr.arc(r, r, r, PI / 2.0, 3.0 * PI / 2.0);
        cr.close_path();
        cr.clip();

        let is_dark = adw::StyleManager::default().is_dark();
        if is_dark {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.07);
        }
        let _ = cr.paint();

        let total = (cached_read + cached_write + uncached_in + output + thought) as f64;
        if total <= 0.0 {
            return;
        }

        let segs = [
            (cached_read as f64, (0.18, 0.76, 0.49)),  // green: cache read
            (cached_write as f64, (0.21, 0.52, 0.89)), // blue: cache write
            (uncached_in as f64, (0.60, 0.60, 0.59)),  // neutral: uncached input
            (output as f64, (0.57, 0.25, 0.67)),       // purple: output
            (thought as f64, (0.90, 0.65, 0.04)),      // amber: thought
        ];

        let mut x = 0.0;
        for (val, (cr_r, cr_g, cr_b)) in segs {
            if val <= 0.0 {
                continue;
            }
            let seg_w = (val / total) * wf;
            cr.set_source_rgba(cr_r, cr_g, cr_b, 0.86);
            cr.rectangle(x, 0.0, seg_w, hf);
            let _ = cr.fill();
            x += seg_w;
        }
    });

    area
}

fn make_legend_row(label: &str, count: u64, pct: f64, color_hex: &str) -> gtk::Box {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    if count == 0 {
        row.set_opacity(0.55);
    }

    let dot = gtk::Label::new(None);
    dot.set_markup(&format!("<span foreground=\"{color_hex}\">●</span>"));
    dot.add_css_class("stats-legend-dot");

    let name_lbl = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption"])
        .build();

    let count_lbl = gtk::Label::builder()
        .label(format_number_spaced(count))
        .halign(gtk::Align::End)
        .css_classes(["caption", "monospace", "dim-label"])
        .build();

    let pct_lbl = gtk::Label::builder()
        .label(format!("{pct:>5.1}%"))
        .halign(gtk::Align::End)
        .width_chars(6)
        .xalign(1.0)
        .css_classes(["caption", "monospace", "dim-label"])
        .build();

    row.append(&dot);
    row.append(&name_lbl);
    row.append(&count_lbl);
    row.append(&pct_lbl);
    row
}
