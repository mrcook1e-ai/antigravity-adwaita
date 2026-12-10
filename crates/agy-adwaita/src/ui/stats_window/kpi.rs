use gtk4 as gtk;
use gtk::prelude::*;

use super::helpers::apply_quota_color_class;
use super::StatsDashboardData;
use crate::state::format_tokens;

/// Hero KPI strip holding the 4 top-level summary cards.
#[derive(Clone)]
pub(super) struct KpiStrip {
    cache_val: gtk::Label,
    cache_sub: gtk::Label,
    tokens_val: gtk::Label,
    tokens_sub: gtk::Label,
    ctx_val: gtk::Label,
    ctx_sub: gtk::Label,
    quota_val: gtk::Label,
    quota_sub: gtk::Label,
}

pub(super) fn build_kpi_strip() -> (gtk::Grid, KpiStrip) {
    let kpi_grid = gtk::Grid::builder()
        .column_homogeneous(true)
        .column_spacing(10)
        .row_spacing(10)
        .build();

    let (c1, cache_val, cache_sub) = make_kpi_card("Попадание в кэш", "—", "нет данных");
    let (c2, tokens_val, tokens_sub) = make_kpi_card("Всего токенов", "0", "0 ходов");
    let (c3, ctx_val, ctx_sub) = make_kpi_card("Контекст чата", "—", "не активен");
    let (c4, quota_val, quota_sub) = make_kpi_card("Лимит 5ч", "—", "загрузка…");

    kpi_grid.attach(&c1, 0, 0, 1, 1);
    kpi_grid.attach(&c2, 1, 0, 1, 1);
    kpi_grid.attach(&c3, 2, 0, 1, 1);
    kpi_grid.attach(&c4, 3, 0, 1, 1);

    let strip = KpiStrip {
        cache_val,
        cache_sub,
        tokens_val,
        tokens_sub,
        ctx_val,
        ctx_sub,
        quota_val,
        quota_sub,
    };

    (kpi_grid, strip)
}

impl KpiStrip {
    pub(super) fn update(&self, data: &StatsDashboardData) {
        // KPI 1: Cache Hit
        let stats_for_kpi = if data.lifetime_stats.input_tokens > 0 {
            &data.lifetime_stats
        } else {
            &data.run_stats
        };
        if let Some(hit) = stats_for_kpi.cache_hit_percent() {
            self.cache_val.set_label(&format!("{hit:.1}%"));
            self.cache_sub.set_label(&format!(
                "из кэша: {}",
                format_tokens(stats_for_kpi.cached_read_tokens)
            ));
            if hit >= 50.0 {
                self.cache_val.add_css_class("kpi-good");
            } else {
                self.cache_val.remove_css_class("kpi-good");
            }
        } else {
            self.cache_val.set_label("—");
            self.cache_sub.set_label("появится после ответа");
            self.cache_val.remove_css_class("kpi-good");
        }

        // KPI 2: Spent tokens
        self.tokens_val
            .set_label(&format_tokens(data.lifetime_stats.total_tokens));
        self.tokens_sub.set_label(&format!(
            "запуск: {} · ходов: {}",
            format_tokens(data.run_stats.total_tokens),
            data.lifetime_stats.turns
        ));

        // KPI 3: Context window
        if let Some((used, size)) = data.active_context {
            if size > 0 {
                let pct = (used as f64 / size as f64 * 100.0).clamp(0.0, 100.0);
                self.ctx_val.set_label(&format!("{pct:.1}%"));
                self.ctx_sub.set_label(&format!(
                    "{} / {}",
                    format_tokens(used),
                    format_tokens(size)
                ));
            } else {
                self.ctx_val.set_label("—");
                self.ctx_sub.set_label("нет активного чата");
            }
        } else {
            self.ctx_val.set_label("—");
            self.ctx_sub.set_label("нет активного чата");
        }

        // KPI 4: 5h Quota summary
        if let Some(q) = &data.quota {
            let min_pct = q.min_five_hour_fraction() * 100.0;
            self.quota_val.set_label(&format!("{min_pct:.0}%"));
            self.quota_sub.set_label(&q.tray_short_label());
            apply_quota_color_class(&self.quota_val, q.min_five_hour_fraction());
        } else if data.quota_loading {
            self.quota_val.set_label("…");
            self.quota_sub.set_label("обновление…");
        } else {
            self.quota_val.set_label("—");
            self.quota_sub.set_label("нет данных");
        }
    }
}

fn make_kpi_card(title: &str, value: &str, subtitle: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .css_classes(["stats-kpi-card"])
        .build();

    let title_lbl = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .css_classes(["dim-label", "caption"])
        .build();

    let val_lbl = gtk::Label::builder()
        .label(value)
        .halign(gtk::Align::Start)
        .css_classes(["stats-kpi-value"])
        .build();

    let sub_lbl = gtk::Label::builder()
        .label(subtitle)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    card.append(&title_lbl);
    card.append(&val_lbl);
    card.append(&sub_lbl);
    (card, val_lbl, sub_lbl)
}
