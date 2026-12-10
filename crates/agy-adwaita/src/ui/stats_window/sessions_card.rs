use gtk4 as gtk;
use gtk::prelude::*;

use super::helpers::clear_box;
use super::StatsDashboardData;
use crate::state::format_tokens;

pub(super) fn render_sessions(sessions_box: &gtk::Box, data: &StatsDashboardData) {
    clear_box(sessions_box);

    if data.sessions.is_empty() {
        let lbl = gtk::Label::builder()
            .label("Нет открытых сессий в текущем запуске.")
            .halign(gtk::Align::Start)
            .css_classes(["dim-label", "caption"])
            .build();
        sessions_box.append(&lbl);
        return;
    }

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["stats-card"])
        .build();

    for s in &data.sessions {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .valign(gtk::Align::Center)
            .build();

        let title = gtk::Label::builder()
            .label(&s.title)
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();

        let cache_str = if s.usage.cumulative_input > 0 {
            let hit = s.usage.cumulative_cached_read as f64 / s.usage.cumulative_input as f64
                * 100.0;
            format!("Кэш {hit:.0}%")
        } else {
            "Кэш —".to_string()
        };

        let ctx_str = if s.usage.context_size > 0 && s.usage.context_used > 0 {
            format!(
                "{}/{}",
                format_tokens(s.usage.context_used),
                format_tokens(s.usage.context_size)
            )
        } else {
            "0".to_string()
        };

        let meta = gtk::Label::builder()
            .label(format!("{cache_str}  ·  контекст {ctx_str}"))
            .css_classes(["dim-label", "caption", "monospace"])
            .build();

        row.append(&title);
        row.append(&meta);
        card.append(&row);
    }

    sessions_box.append(&card);
}
