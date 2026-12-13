use std::cell::RefCell;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use super::StatsDashboardData;
use crate::i18n;
use crate::state::format_tokens;

pub(super) fn render_sessions(
    sessions_group: &adw::PreferencesGroup,
    rendered_rows: &RefCell<Vec<adw::ActionRow>>,
    data: &StatsDashboardData,
) {
    for old in rendered_rows.borrow_mut().drain(..) {
        sessions_group.remove(&old);
    }

    if data.sessions.is_empty() {
        sessions_group.set_visible(false);
        return;
    }

    sessions_group.set_visible(true);

    let mut rows = rendered_rows.borrow_mut();
    for s in &data.sessions {
        let cache_str = if s.usage.cumulative_input > 0 {
            let hit = s.usage.cumulative_cached_read as f64 / s.usage.cumulative_input as f64
                * 100.0;
            i18n::tf(
                "shell.stats.sessions.cache_hit",
                &[("pct", &format!("{hit:.0}"))],
            )
        } else {
            i18n::t("shell.stats.sessions.no_cache").to_string()
        };

        let ctx_str = if s.usage.context_size > 0 && s.usage.context_used > 0 {
            format!(
                "{} / {}",
                format_tokens(s.usage.context_used),
                format_tokens(s.usage.context_size)
            )
        } else {
            "—".to_string()
        };

        let row = adw::ActionRow::builder()
            .title(&s.title)
            .subtitle(&cache_str)
            .use_markup(false)
            .title_lines(1)
            .subtitle_lines(1)
            .activatable(false)
            .selectable(false)
            .build();

        let ctx_lbl = gtk::Label::builder()
            .label(&ctx_str)
            .valign(gtk::Align::Center)
            .css_classes(["dim-label", "caption", "monospace"])
            .build();
        row.add_suffix(&ctx_lbl);

        sessions_group.add(&row);
        rows.push(row);
    }
}
