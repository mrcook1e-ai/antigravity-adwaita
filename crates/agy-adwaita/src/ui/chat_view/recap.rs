//! Compact turn Recap / Walkthrough card summarizing modified files and executed commands.
//! Implemented by the `task-cards` track.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind, compact_path};

/// Formats a duration in seconds compactly (`4.2s` / `4.2с` / `4.2 秒`, `1m 05s` / `1м 05с` / `1 分 05 秒`).
pub(super) fn format_elapsed_secs_for(lang: i18n::Lang, secs: f32) -> String {
    let clamped = secs.max(0.0);
    if clamped >= 60.0 {
        let total = clamped.round() as u64;
        let mins = total / 60;
        let rem = total % 60;
        let m_str = mins.to_string();
        let s_str = format!("{rem:02}");
        i18n::tf_for(lang, "chat.time.elapsed_mins", &[("m", &m_str), ("s", &s_str)])
    } else {
        let s_str = format!("{clamped:.1}");
        i18n::tf_for(lang, "chat.time.elapsed_secs", &[("s", &s_str)])
    }
}

pub(super) fn format_elapsed_secs(secs: f32) -> String {
    format_elapsed_secs_for(i18n::current_lang(), secs)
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

    /// Formats a localized compact meta line describing files, commands, steps, and actions.
    pub(super) fn summary_line(&self) -> String {
        self.summary_line_for(i18n::current_lang())
    }

    pub(super) fn summary_line_for(&self, lang: i18n::Lang) -> String {
        let mut parts = Vec::new();
        if !self.files.is_empty() {
            parts.push(i18n::tn_for(lang, "chat.recap.files", self.files.len()));
        }
        let total_cmds = self.commands_ok + self.commands_failed;
        if total_cmds > 0 {
            let cmd_text = if self.commands_failed > 0 {
                let total_str = total_cmds.to_string();
                let failed_str = self.commands_failed.to_string();
                let key = format!(
                    "chat.recap.commands_with_failed.{}",
                    i18n::plural_suffix(lang, total_cmds)
                );
                i18n::tf_for(lang, &key, &[("n", &total_str), ("failed", &failed_str)])
            } else {
                i18n::tn_for(lang, "chat.recap.commands", total_cmds)
            };
            parts.push(cmd_text);
        }
        if self.total_steps > 0 {
            parts.push(i18n::tf_for(
                lang,
                "chat.recap.steps",
                &[
                    ("done", &self.completed_steps.to_string()),
                    ("total", &self.total_steps.to_string()),
                ],
            ));
        }
        if self.total_actions > 0 {
            parts.push(i18n::tn_for(lang, "chat.recap.actions", self.total_actions));
        }
        parts.join(" · ")
    }

    pub(super) fn format_markdown(&self) -> String {
        let mut md = format!("## {}\n\n", i18n::t("chat.recap.title"));
        let summary = self.summary_line();
        if !summary.is_empty() {
            md.push_str(&format!("{summary}\n\n"));
        }
        if !self.files.is_empty() {
            md.push_str(&format!("### {}\n\n", i18n::t("chat.recap.changed_files")));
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
        .label(i18n::t("chat.recap.title"))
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
            title: i18n::t("chat.recap.title").to_string(),
            subtitle: Some(data.summary_line()),
            icon_name: "agy-circle-check-symbolic",
            badge: Some(format!("+{total_added} -{total_removed}")),
            kind: PreviewObjectKind::MarkdownText {
                markdown: md_summary,
            },
        };
        let open_summary_btn = gtk::Button::builder()
            .icon_name("agy-eye-symbolic")
            .tooltip_text(i18n::t("chat.recap.open_summary_tooltip"))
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
            .tooltip_text(i18n::tf("chat.recap.open_file_tooltip", &[("path", &file.path)]))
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
    fn localized_pluralization_covers_en_ru_and_zh_cn() {
        assert_eq!(i18n::tn_for(i18n::Lang::En, "chat.recap.files", 0), "0 files");
        assert_eq!(i18n::tn_for(i18n::Lang::En, "chat.recap.files", 1), "1 file");
        assert_eq!(i18n::tn_for(i18n::Lang::En, "chat.recap.files", 2), "2 files");

        assert_eq!(i18n::tn_for(i18n::Lang::Ru, "chat.recap.files", 0), "0 файлов");
        assert_eq!(i18n::tn_for(i18n::Lang::Ru, "chat.recap.files", 1), "1 файл");
        assert_eq!(i18n::tn_for(i18n::Lang::Ru, "chat.recap.files", 2), "2 файла");
        assert_eq!(i18n::tn_for(i18n::Lang::Ru, "chat.recap.files", 4), "4 файла");
        assert_eq!(i18n::tn_for(i18n::Lang::Ru, "chat.recap.files", 5), "5 файлов");
        assert_eq!(
            i18n::tn_for(i18n::Lang::Ru, "chat.recap.actions", 11),
            "11 действий"
        );
        assert_eq!(
            i18n::tn_for(i18n::Lang::Ru, "chat.recap.commands", 12),
            "12 команд"
        );
        assert_eq!(
            i18n::tn_for(i18n::Lang::Ru, "chat.recap.actions", 21),
            "21 действие"
        );
        assert_eq!(
            i18n::tn_for(i18n::Lang::Ru, "chat.recap.actions", 22),
            "22 действия"
        );
        assert_eq!(
            i18n::tn_for(i18n::Lang::Ru, "chat.recap.actions", 25),
            "25 действий"
        );
        assert_eq!(
            i18n::tn_for(i18n::Lang::ZhCn, "chat.recap.files", 3),
            "3 个文件"
        );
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
            "2 files · 3 commands (1 failed) · steps: 2/3 · 5 actions"
        );
        assert_eq!(
            data.summary_line_for(i18n::Lang::Ru),
            "2 файла · 3 команды (1 с ошибкой) · шагов: 2/3 · 5 действий"
        );
        assert_eq!(
            data.summary_line_for(i18n::Lang::ZhCn),
            "2 个文件 · 3 条命令（1 条失败） · 步骤：2/3 · 5 次操作"
        );
        assert_eq!(format_elapsed_secs(12.1), "12.1s");
        assert_eq!(format_elapsed_secs(75.0), "1m 15s");
        assert_eq!(format_elapsed_secs_for(i18n::Lang::Ru, 12.1), "12.1с");
        assert_eq!(format_elapsed_secs_for(i18n::Lang::Ru, 75.0), "1м 15с");
        assert_eq!(format_elapsed_secs_for(i18n::Lang::ZhCn, 12.1), "12.1 秒");
        assert_eq!(format_elapsed_secs_for(i18n::Lang::ZhCn, 75.0), "1 分 15 秒");
    }
}
