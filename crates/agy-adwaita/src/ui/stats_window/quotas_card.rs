use std::f64::consts::PI;

use agy_acp::QuotaBucket;
use gtk4 as gtk;
use gtk::cairo;
use gtk::prelude::*;
use libadwaita as adw;

use super::helpers::{clear_box, quota_rgb};
use super::StatsDashboardData;

pub(super) fn render_quotas(quotas_box: &gtk::Box, data: &StatsDashboardData) {
    clear_box(quotas_box);

    if let Some(err) = &data.quota_error {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["error-card"])
            .build();
        let ic = gtk::Image::from_icon_name("agy-alert-triangle-symbolic");
        let lbl = gtk::Label::builder()
            .label(format!("Не удалось загрузить лимиты: {err}"))
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .build();
        card.append(&ic);
        card.append(&lbl);
        quotas_box.append(&card);
    }

    let Some(quota) = &data.quota else {
        if data.quota_loading {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .css_classes(["stats-card"])
                .build();
            row.append(&adw::Spinner::new());
            row.append(&gtk::Label::new(Some(
                "Загрузка лимитов через `agy usage --json`…",
            )));
            quotas_box.append(&row);
        } else if data.quota_error.is_none() {
            let lbl = gtk::Label::builder()
                .label("Нажмите «Обновить» для загрузки лимитов аккаунта.")
                .halign(gtk::Align::Start)
                .css_classes(["dim-label"])
                .build();
            quotas_box.append(&lbl);
        }
        return;
    };

    for group in &quota.groups {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["stats-card"])
            .build();

        let hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .build();
        let name_lbl = gtk::Label::builder()
            .label(&group.name)
            .halign(gtk::Align::Start)
            .css_classes(["heading"])
            .build();
        hdr.append(&name_lbl);
        if !group.description.is_empty() {
            let clean_desc = group
                .description
                .strip_prefix("Models within this group:")
                .unwrap_or(&group.description)
                .trim();
            let desc_lbl = gtk::Label::builder()
                .label(clean_desc)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .css_classes(["dim-label", "caption"])
                .build();
            hdr.append(&desc_lbl);
        }
        card.append(&hdr);

        let buckets_grid = gtk::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(14)
            .row_spacing(10)
            .build();

        // Display 5h first, then weekly
        let mut ordered: Vec<&QuotaBucket> = group.buckets.iter().collect();
        ordered.sort_by_key(|b| if b.is_five_hour() { 0 } else { 1 });

        for (idx, bucket) in ordered.into_iter().enumerate() {
            let bucket_widget = make_quota_bucket_widget(bucket);
            buckets_grid.attach(&bucket_widget, idx as i32, 0, 1, 1);
        }

        card.append(&buckets_grid);
        quotas_box.append(&card);
    }
}

fn make_quota_bucket_widget(bucket: &QuotaBucket) -> gtk::Box {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .valign(gtk::Align::Center)
        .css_classes(["quota-bucket-box"])
        .build();

    let frac = bucket.remaining_fraction.clamp(0.0, 1.0);
    let ring = gtk::DrawingArea::builder()
        .content_width(72)
        .content_height(72)
        .valign(gtk::Align::Center)
        .build();

    ring.set_draw_func(move |_area, cr, w, h| {
        draw_quota_ring(cr, w as f64, h as f64, frac);
    });

    let text_col = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();

    let heading = if bucket.is_five_hour() {
        "5-часовой лимит"
    } else if bucket.is_weekly() {
        "Недельный лимит"
    } else {
        bucket.name.as_str()
    };

    let title_lbl = gtk::Label::builder()
        .label(heading)
        .halign(gtk::Align::Start)
        .css_classes(["heading"])
        .build();

    let pct_lbl = gtk::Label::builder()
        .label(format!(
            "Осталось {:.1}% (использовано {:.1}%)",
            bucket.remaining_percent(),
            bucket.used_percent()
        ))
        .halign(gtk::Align::Start)
        .css_classes(["caption"])
        .build();

    let reset_text = format_reset_hint(bucket);
    let reset_lbl = gtk::Label::builder()
        .label(&reset_text)
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build();

    text_col.append(&title_lbl);
    text_col.append(&pct_lbl);
    text_col.append(&reset_lbl);

    row.append(&ring);
    row.append(&text_col);
    row
}

fn draw_quota_ring(cr: &cairo::Context, w: f64, h: f64, fraction: f64) {
    let cx = w / 2.0;
    let cy = h / 2.0;
    let radius = (w.min(h) / 2.0) - 6.0;
    let line_width = 6.5;

    let is_dark = adw::StyleManager::default().is_dark();

    // Subtle track ring
    cr.set_line_width(line_width);
    if is_dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
    } else {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.09);
    }
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    // Active progress arc starting at 12 o'clock (-PI / 2)
    let (r, g, b) = quota_rgb(fraction);
    cr.set_source_rgba(r, g, b, 0.95);
    cr.set_line_cap(cairo::LineCap::Round);
    let start = -PI / 2.0;
    let end = start + (2.0 * PI * fraction.clamp(0.0, 1.0));
    cr.arc(cx, cy, radius, start, end);
    let _ = cr.stroke();

    // Centered bold percentage label
    let text = format!("{:.0}%", fraction * 100.0);
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(14.5);
    if is_dark {
        cr.set_source_rgba(0.95, 0.95, 0.95, 0.95);
    } else {
        cr.set_source_rgba(0.12, 0.12, 0.12, 0.92);
    }
    if let Ok(ext) = cr.text_extents(&text) {
        let tx = cx - (ext.width() / 2.0 + ext.x_bearing());
        let ty = cy - (ext.height() / 2.0 + ext.y_bearing());
        cr.move_to(tx, ty);
        let _ = cr.show_text(&text);
    }
}

fn format_reset_hint(bucket: &QuotaBucket) -> String {
    let lower = bucket.description.to_ascii_lowercase();
    let rest_opt = lower
        .find("refreshes in ")
        .map(|pos| &bucket.description[pos + "refreshes in ".len()..])
        .or_else(|| {
            lower
                .find("refresh in ")
                .map(|pos| &bucket.description[pos + "refresh in ".len()..])
        });
    if let Some(rest_raw) = rest_opt {
        let rest = rest_raw.trim_end_matches('.');
        let ru = rest
            .replace("days", "дн.")
            .replace("day", "д.")
            .replace("hours", "ч.")
            .replace("hour", "ч.")
            .replace("minutes", "мин.")
            .replace("minute", "мин.");
        return format!("Обновится через {ru}");
    }
    if let Some(ts) = &bucket.reset_time {
        return format!("Сброс: {ts}");
    }
    bucket.description.clone()
}
