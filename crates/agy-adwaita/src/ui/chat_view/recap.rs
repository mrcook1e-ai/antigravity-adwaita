//! Compact turn Recap / Walkthrough card summarizing modified files and executed commands.
//! Implemented by the `task-cards` track.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::state::{PreviewItem, PreviewObjectKind, compact_path};

/// Russian pluralization helper: picks `one` (1), `few` (2..=4), or `many` (0, 5..=20, ...).
pub(super) fn plural_ru(n: usize, one: &str, few: &str, many: &str) -> String {
    let mod100 = n % 100;
    let mod10 = n % 10;
    let word = if (11..=14).contains(&mod100) {
        many
    } else {
        match mod10 {
            1 => one,
            2..=4 => few,
            _ => many,
        }
    };
    format!("{n} {word}")
}

/// Formats a duration in seconds compactly (`4.2с`, `1м 05с`).
pub(super) fn format_elapsed_secs(secs: f32) -> String {
    let clamped = secs.max(0.0);
    if clamped >= 60.0 {
        let total = clamped.round() as u64;
        let mins = total / 60;
        let rem = total % 60;
        format!("{mins}м {rem:02}с")
    } else {
        format!("{clamped:.1}с")
    }
}

/// Aggregated diff & preview entry for a single modified file in [`RecapData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecapFileStat {
    pub path: String,
    pub display_name: String,
    pub added: usize,
    pub removed: usize,
    pub preview: Option<PreviewItem>,
}

/// Turn-level summary payload feeding [`build_recap_card`].
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct RecapData {
    pub files: Vec<RecapFileStat>,
    pub commands_ok: usize,
    pub commands_failed: usize,
    pub total_actions: usize,
    pub elapsed_secs: Option<f32>,
    pub completed_steps: usize,
    pub total_steps: usize,
}

impl RecapData {
    /// Returns `true` when the turn touched enough files/actions to warrant a recap card.
    pub(super) fn should_display(&self) -> bool {
        self.files.len() >= 2 || (!self.files.is_empty() && self.total_actions >= 3)
    }

    pub(super) fn total_added(&self) -> usize {
        self.files.iter().map(|f| f.added).sum()
    }

    pub(super) fn total_removed(&self) -> usize {
        self.files.iter().map(|f| f.removed).sum()
    }

    /// Formats a compact Russian meta line describing files, commands, steps, and actions.
    pub(super) fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        if !self.files.is_empty() {
            parts.push(plural_ru(self.files.len(), "файл", "файла", "файлов"));
        }
        let total_cmds = self.commands_ok + self.commands_failed;
        if total_cmds > 0 {
            let mut cmd_text = plural_ru(total_cmds, "команда", "команды", "команд");
            if self.commands_failed > 0 {
                cmd_text.push_str(&format!(" ({} с ошибкой)", self.commands_failed));
            }
            parts.push(cmd_text);
        }
        if self.total_steps > 0 {
            parts.push(format!("шагов: {}/{}", self.completed_steps, self.total_steps));
        }
        if self.total_actions > 0 {
            parts.push(plural_ru(
                self.total_actions,
                "действие",
                "действия",
                "действий",
            ));
        }
        parts.join(" · ")
    }

    pub(super) fn format_markdown(&self) -> String {
        let mut md = String::from("## Итоги правок\n\n");
        let summary = self.summary_line();
        if !summary.is_empty() {
            md.push_str(&format!("{summary}\n\n"));
        }
        if !self.files.is_empty() {
            md.push_str("### Изменённые файлы\n\n");
            for f in &self.files {
                md.push_str(&format!(
                    "- `{}` (`+{}` `-{}`)\n",
                    f.path, f.added, f.removed
                ));
            }
        }
        md
    }
}

/// Builds a compact Libadwaita card summarizing edited files, diff line totals, and commands.
pub(super) fn build_recap_card(
    data: &RecapData,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["recap-card"])
        .build();

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .css_classes(["recap-card-header"])
        .build();

    let status_icon = gtk::Image::from_icon_name(if data.commands_failed > 0 {
        "agy-alert-triangle-symbolic"
    } else {
        "agy-circle-check-symbolic"
    });
    status_icon.add_css_class(if data.commands_failed > 0 {
        "tool-status-fail"
    } else {
        "tool-status-ok"
    });

    let title_lbl = gtk::Label::builder()
        .label("Итоги правок")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["heading", "recap-card-title"])
        .build();

    header.append(&status_icon);
    header.append(&title_lbl);

    let total_added = data.total_added();
    let total_removed = data.total_removed();
    if total_added > 0 {
        header.append(
            &gtk::Label::builder()
                .label(format!("+{total_added}"))
                .css_classes(["diff-stat-add"])
                .build(),
        );
    }
    if total_removed > 0 {
        header.append(
            &gtk::Label::builder()
                .label(format!("-{total_removed}"))
                .css_classes(["diff-stat-del"])
                .build(),
        );
    }

    if let Some(secs) = data.elapsed_secs.filter(|&s| s >= 0.1) {
        header.append(
            &gtk::Label::builder()
                .label(format_elapsed_secs(secs))
                .css_classes(["recap-meta-pill", "caption", "dim-label"])
                .build(),
        );
    }

    if let Some(open_cb) = on_open_preview.as_ref() {
        let md_summary = data.format_markdown();
        let recap_item = PreviewItem {
            id: format!("recap:{}:{}:{}", data.files.len(), total_added, total_removed),
            title: "Итоги правок".to_string(),
            subtitle: Some(data.summary_line()),
            icon_name: "agy-circle-check-symbolic",
            badge: Some(format!("+{total_added} -{total_removed}")),
            kind: PreviewObjectKind::MarkdownText {
                markdown: md_summary,
            },
        };
        let open_summary_btn = gtk::Button::builder()
            .icon_name("agy-eye-symbolic")
            .tooltip_text("Открыть сводку в панели предпросмотра")
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        let cb = Rc::clone(open_cb);
        open_summary_btn.connect_clicked(move |_| cb(recap_item.clone()));
        header.append(&open_summary_btn);
    }

    card.append(&header);

    let summary_text = data.summary_line();
    if !summary_text.is_empty() {
        let summary_lbl = gtk::Label::builder()
            .label(&summary_text)
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .hexpand(true)
            .width_chars(0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["recap-summary", "caption", "dim-label"])
            .build();
        card.append(&summary_lbl);
    }

    if !data.files.is_empty() {
        let files_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .css_classes(["recap-files-list"])
            .build();

        for file in &data.files {
            files_box.append(&build_recap_file_row(file, on_open_preview.as_ref()));
        }

        if data.files.len() > 8 {
            let scroller = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .propagate_natural_height(true)
                .max_content_height(220)
                .child(&files_box)
                .build();
            card.append(&scroller);
        } else {
            card.append(&files_box);
        }
    }

    card
}

fn build_recap_file_row(
    file: &RecapFileStat,
    on_open_preview: Option<&Rc<dyn Fn(PreviewItem)>>,
) -> gtk::Widget {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let icon = gtk::Image::from_icon_name("agy-edit-symbolic");
    icon.add_css_class("capsule-icon");

    let name_lbl = gtk::Label::builder()
        .label(&file.display_name)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(28)
        .css_classes(["recap-file-name"])
        .build();

    let compact = compact_path(Path::new(&file.path));
    let path_lbl = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .hexpand(true)
        .width_chars(0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["dim-label", "caption"])
        .build();
    if compact != file.display_name {
        path_lbl.set_label(&compact);
    }

    row.append(&icon);
    row.append(&name_lbl);
    row.append(&path_lbl);

    if file.added > 0 {
        row.append(
            &gtk::Label::builder()
                .label(format!("+{0}", file.added))
                .css_classes(["diff-stat-add"])
                .build(),
        );
    }
    if file.removed > 0 {
        row.append(
            &gtk::Label::builder()
                .label(format!("-{0}", file.removed))
                .css_classes(["diff-stat-del"])
                .build(),
        );
    }

    let preview_target = file.preview.clone().or_else(|| {
        let trimmed = file.path.trim();
        if trimmed.is_empty() || trimmed.ends_with('/') {
            return None;
        }
        let p = PathBuf::from(trimmed);
        Some(PreviewItem {
            id: format!("file:{}", file.path),
            title: file.display_name.clone(),
            subtitle: Some(compact.clone()),
            icon_name: "agy-file-text-symbolic",
            badge: None,
            kind: PreviewObjectKind::File { path: p },
        })
    });

    if let (Some(item), Some(cb)) = (preview_target, on_open_preview) {
        let open_ic = gtk::Image::from_icon_name("agy-eye-symbolic");
        open_ic.add_css_class("dim-label");
        row.append(&open_ic);

        let btn = gtk::Button::builder()
            .child(&row)
            .focus_on_click(false)
            .tooltip_text(format!("Открыть в панели предпросмотра: {}", file.path))
            .css_classes(["flat", "recap-file-btn", "recap-file-row"])
            .build();
        let cb_clone = Rc::clone(cb);
        btn.connect_clicked(move |_| cb_clone(item.clone()));
        btn.upcast()
    } else {
        row.add_css_class("recap-file-row");
        row.upcast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_file(name: &str, added: usize, removed: usize) -> RecapFileStat {
        RecapFileStat {
            path: format!("src/{name}"),
            display_name: name.to_string(),
            added,
            removed,
            preview: None,
        }
    }

    #[test]
    fn russian_pluralization_covers_all_grammatical_forms() {
        assert_eq!(plural_ru(0, "файл", "файла", "файлов"), "0 файлов");
        assert_eq!(plural_ru(1, "файл", "файла", "файлов"), "1 файл");
        assert_eq!(plural_ru(2, "файл", "файла", "файлов"), "2 файла");
        assert_eq!(plural_ru(4, "файл", "файла", "файлов"), "4 файла");
        assert_eq!(plural_ru(5, "файл", "файла", "файлов"), "5 файлов");
        assert_eq!(plural_ru(11, "действие", "действия", "действий"), "11 действий");
        assert_eq!(plural_ru(12, "команда", "команды", "команд"), "12 команд");
        assert_eq!(plural_ru(21, "действие", "действия", "действий"), "21 действие");
        assert_eq!(plural_ru(22, "действие", "действия", "действий"), "22 действия");
        assert_eq!(plural_ru(25, "действие", "действия", "действий"), "25 действий");
    }

    #[test]
    fn recap_should_display_follows_threshold_rules() {
        let empty = RecapData::default();
        assert!(!empty.should_display());

        let one_file_two_actions = RecapData {
            files: vec![sample_file("a.rs", 5, 1)],
            total_actions: 2,
            ..Default::default()
        };
        assert!(!one_file_two_actions.should_display());

        let one_file_three_actions = RecapData {
            files: vec![sample_file("a.rs", 5, 1)],
            total_actions: 3,
            ..Default::default()
        };
        assert!(one_file_three_actions.should_display());

        let two_files_two_actions = RecapData {
            files: vec![sample_file("a.rs", 5, 1), sample_file("b.rs", 2, 0)],
            total_actions: 2,
            ..Default::default()
        };
        assert!(two_files_two_actions.should_display());

        let zero_files_many_actions = RecapData {
            files: vec![],
            commands_ok: 10,
            total_actions: 10,
            ..Default::default()
        };
        assert!(!zero_files_many_actions.should_display());
    }

    #[test]
    fn recap_aggregates_line_totals_and_formats_summary() {
        let data = RecapData {
            files: vec![sample_file("a.rs", 12, 3), sample_file("b.rs", 8, 2)],
            commands_ok: 2,
            commands_failed: 1,
            total_actions: 5,
            elapsed_secs: Some(12.1),
            completed_steps: 2,
            total_steps: 3,
        };

        assert_eq!(data.total_added(), 20);
        assert_eq!(data.total_removed(), 5);
        assert_eq!(
            data.summary_line(),
            "2 файла · 3 команды (1 с ошибкой) · шагов: 2/3 · 5 действий"
        );
        assert_eq!(format_elapsed_secs(12.1), "12.1с");
        assert_eq!(format_elapsed_secs(75.0), "1м 15с");
    }
}
