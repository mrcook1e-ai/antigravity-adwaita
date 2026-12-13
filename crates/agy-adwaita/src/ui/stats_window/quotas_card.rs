use agy_acp::QuotaBucket;
use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;

use super::helpers::{apply_quota_alert_text_class, apply_quota_bar_class, clear_box};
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
            .label(i18n::tf("shell.stats.quotas.load_err", &[("err", err)]))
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
        if data.quota_loading || data.quota_error.is_none() {
            let group_title = gtk::glib::markup_escape_text(i18n::t("shell.stats.quotas.title"));
            let group = adw::PreferencesGroup::builder()
                .title(group_title.as_str())
                .build();
            let row_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .margin_top(14)
                .margin_bottom(14)
                .margin_start(14)
                .margin_end(14)
                .valign(gtk::Align::Center)
                .build();
            if data.quota_loading {
                row_box.append(&adw::Spinner::new());
                row_box.append(
                    &gtk::Label::builder()
                        .label(i18n::t("shell.stats.quotas.loading"))
                        .css_classes(["dim-label"])
                        .build(),
                );
            } else {
                row_box.append(
                    &gtk::Label::builder()
                        .label(i18n::t("shell.stats.quotas.placeholder"))
                        .halign(gtk::Align::Start)
                        .xalign(0.0)
                        .wrap(true)
                        .css_classes(["dim-label"])
                        .build(),
                );
            }
            let row = gtk::ListBoxRow::builder()
                .activatable(false)
                .selectable(false)
                .child(&row_box)
                .build();
            group.add(&row);
            quotas_box.append(&group);
        }
        return;
    };

    for group in &quota.groups {
        let escaped_title = gtk::glib::markup_escape_text(&group.name);
        let pref_group = adw::PreferencesGroup::builder()
            .title(escaped_title.as_str())
            .build();

        if !group.description.is_empty() {
            let clean_desc = group
                .description
                .strip_prefix("Models within this group:")
                .unwrap_or(&group.description)
                .trim();
            if !clean_desc.is_empty() {
                let escaped_desc = gtk::glib::markup_escape_text(clean_desc);
                pref_group.set_description(Some(escaped_desc.as_str()));
            }
        }

        // Display 5h first, then weekly
        let mut ordered: Vec<&QuotaBucket> = group.buckets.iter().collect();
        ordered.sort_by_key(|b| if b.is_five_hour() { 0 } else { 1 });

        for bucket in ordered {
            pref_group.add(&make_quota_bucket_row(bucket));
        }

        quotas_box.append(&pref_group);
    }
}

fn make_quota_bucket_row(bucket: &QuotaBucket) -> gtk::ListBoxRow {
    let frac = bucket.remaining_fraction.clamp(0.0, 1.0);

    let box_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(7)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(14)
        .build();

    // Top line: bucket name + remaining percentage
    let top = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::BaselineCenter)
        .build();

    let heading = if bucket.is_five_hour() {
        i18n::t("shell.stats.quotas.five_hour")
    } else if bucket.is_weekly() {
        i18n::t("shell.stats.quotas.weekly")
    } else {
        bucket.name.as_str()
    };

    let title_lbl = gtk::Label::builder()
        .label(heading)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["quota-bucket-title"])
        .build();

    let pct_lbl = gtk::Label::builder()
        .label(format!("{:.0}%", bucket.remaining_percent()))
        .halign(gtk::Align::End)
        .css_classes(["quota-bucket-pct"])
        .build();
    apply_quota_alert_text_class(&pct_lbl, frac);

    top.append(&title_lbl);
    top.append(&pct_lbl);

    // Middle: clean native linear progress bar
    let bar = gtk::ProgressBar::builder()
        .fraction(frac)
        .hexpand(true)
        .css_classes(["quota-progress-bar"])
        .build();
    apply_quota_bar_class(&bar, frac);

    // Bottom line: reset countdown + used percentage
    let bottom = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();

    let reset_text = format_reset_hint(bucket);
    let reset_lbl = gtk::Label::builder()
        .label(&reset_text)
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    let used_pct = format!("{:.1}", bucket.used_percent());
    let used_lbl = gtk::Label::builder()
        .label(i18n::tf("shell.stats.quotas.used_pct", &[("pct", &used_pct)]))
        .halign(gtk::Align::End)
        .css_classes(["dim-label", "caption", "numeric"])
        .build();

    bottom.append(&reset_lbl);
    bottom.append(&used_lbl);

    box_inner.append(&top);
    box_inner.append(&bar);
    box_inner.append(&bottom);

    gtk::ListBoxRow::builder()
        .activatable(false)
        .selectable(false)
        .child(&box_inner)
        .build()
}

fn format_reset_hint(bucket: &QuotaBucket) -> String {
    format_reset_hint_for(bucket, i18n::current_lang())
}

fn format_reset_hint_for(bucket: &QuotaBucket, lang: i18n::Lang) -> String {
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
        let localized = rest
            .replace("days", i18n::t_for(lang, "shell.stats.unit.days"))
            .replace("day", i18n::t_for(lang, "shell.stats.unit.day"))
            .replace("hours", i18n::t_for(lang, "shell.stats.unit.hours"))
            .replace("hour", i18n::t_for(lang, "shell.stats.unit.hour"))
            .replace("minutes", i18n::t_for(lang, "shell.stats.unit.minutes"))
            .replace("minute", i18n::t_for(lang, "shell.stats.unit.minute"));
        return i18n::tf_for(
            lang,
            "shell.stats.quotas.refreshes_in",
            &[("duration", &localized)],
        );
    }
    if let Some(ts) = &bucket.reset_time {
        return i18n::tf_for(lang, "shell.stats.quotas.reset_at", &[("time", ts)]);
    }
    bucket.description.clone()
}

#[cfg(test)]
mod tests {
    use agy_acp::QuotaBucket;

    use crate::i18n::Lang;

    use super::format_reset_hint_for;

    #[test]
    fn formats_reset_hint_across_en_ru_and_zh_cn() {
        let bucket = QuotaBucket {
            id: "5h".into(),
            name: "5h".into(),
            description: "Refreshes in 2 hours 15 minutes.".into(),
            window: "5h".into(),
            remaining_fraction: 0.75,
            reset_time: None,
        };
        assert_eq!(
            format_reset_hint_for(&bucket, Lang::En),
            "Refreshes in 2 hours 15 minutes"
        );
        assert_eq!(
            format_reset_hint_for(&bucket, Lang::Ru),
            "Обновится через 2 ч. 15 мин."
        );
        assert_eq!(
            format_reset_hint_for(&bucket, Lang::ZhCn),
            "刷新倒计时：2 小时 15 分钟"
        );

        let fallback = QuotaBucket {
            description: String::new(),
            reset_time: Some("18:00".into()),
            ..bucket
        };
        assert_eq!(format_reset_hint_for(&fallback, Lang::En), "Resets: 18:00");
        assert_eq!(format_reset_hint_for(&fallback, Lang::Ru), "Сброс: 18:00");
        assert_eq!(
            format_reset_hint_for(&fallback, Lang::ZhCn),
            "重置时间：18:00"
        );
    }
}
