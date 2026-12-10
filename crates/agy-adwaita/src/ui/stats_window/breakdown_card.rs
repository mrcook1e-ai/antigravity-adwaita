use std::f64::consts::PI;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use super::helpers::clear_box;
use super::StatsDashboardData;
use crate::state::format_number_spaced;

pub(super) fn render_breakdown(
    breakdown_box: &gtk::Box,
    data: &StatsDashboardData,
    show_lifetime: bool,
) {
    clear_box(breakdown_box);

    let stats = if show_lifetime {
        &data.lifetime_stats
    } else {
        &data.run_stats
    };

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .css_classes(["stats-card"])
        .build();

    let cached_read = stats.cached_read_tokens;
    let cached_write = stats.cached_write_tokens;
    let uncached_in = stats.uncached_input_tokens();
    let output = stats.output_tokens;
    let thought = stats.thought_tokens;
    let sum = cached_read + cached_write + uncached_in + output + thought;

    // Cairo stacked proportional bar
    let bar = make_stacked_token_bar(cached_read, cached_write, uncached_in, output, thought);
    card.append(&bar);

    if sum == 0 {
        let empty = gtk::Label::builder()
            .label("Отправьте сообщение в чате, чтобы увидеть распределение токенов и кэша.")
            .halign(gtk::Align::Start)
            .css_classes(["dim-label", "caption"])
            .build();
        card.append(&empty);
    } else {
        let legend = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();

        let rows = [
            ("Кэш (чтение / hit)", cached_read, "#2ec27e"),
            ("Кэш (запись)", cached_write, "#3584e4"),
            ("Вход (без кэша)", uncached_in, "#9a9996"),
            ("Ответы (output)", output, "#9141ac"),
            ("Размышления (thought)", thought, "#e5a50a"),
        ];

        for (label, count, color_hex) in rows {
            let pct = count as f64 / sum as f64 * 100.0;
            legend.append(&make_legend_row(label, count, pct, color_hex));
        }
        card.append(&legend);
    }

    breakdown_box.append(&card);
}

fn make_stacked_token_bar(
    cached_read: u64,
    cached_write: u64,
    uncached_in: u64,
    output: u64,
    thought: u64,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_height(14)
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
            cr.set_source_rgba(cr_r, cr_g, cr_b, 0.92);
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

    let dot = gtk::Label::new(None);
    dot.set_markup(&format!("<span foreground=\"{color_hex}\">●</span>"));

    let name_lbl = gtk::Label::builder()
        .label(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption"])
        .build();

    let val_lbl = gtk::Label::builder()
        .label(format!("{}  ({pct:.1}%)", format_number_spaced(count)))
        .css_classes(["caption", "monospace", "dim-label"])
        .build();

    row.append(&dot);
    row.append(&name_lbl);
    row.append(&val_lbl);
    row
}
