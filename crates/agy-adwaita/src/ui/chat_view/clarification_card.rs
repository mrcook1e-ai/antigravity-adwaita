use std::cell::Cell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use serde_json::Value;

use crate::i18n;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClarificationQuestion {
    pub question: String,
    pub options: Vec<String>,
    pub is_multi_select: bool,
}

/// Recognizes interactive clarification / question tool calls (`ask_question`, `ask_user`,
/// `clarification`, `question`) and extracts normalized questions + choices.
pub(super) fn extract_clarification_questions(
    title: &str,
    raw_input: Option<&Value>,
) -> Option<Vec<ClarificationQuestion>> {
    let raw = raw_input?;
    let lower = title.trim().to_ascii_lowercase();
    let title_matches = lower.contains("ask_question")
        || lower.contains("ask_user")
        || lower.contains("askuser")
        || lower.contains("clarification")
        || lower == "question"
        || lower.starts_with("question ")
        || lower.starts_with("question:")
        || lower.contains("уточнен"); // non-UI ACP title match

    let has_questions_shape = raw
        .get("questions")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|item| parse_single_question(item).is_some()));

    if !title_matches && !has_questions_shape {
        return None;
    }

    let mut out = Vec::new();
    if let Some(arr) = raw.get("questions").and_then(Value::as_array) {
        for item in arr {
            if let Some(q) = parse_single_question(item) {
                out.push(q);
            }
        }
    } else if let Some(q) = parse_single_question(raw) {
        out.push(q);
    }

    if out.is_empty() { None } else { Some(out) }
}

fn parse_single_question(val: &Value) -> Option<ClarificationQuestion> {
    let obj = val.as_object()?;
    let question = obj
        .get("question")
        .or_else(|| obj.get("prompt"))
        .or_else(|| obj.get("text"))
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if question.is_empty() {
        return None;
    }

    let options = obj
        .get("options")
        .or_else(|| obj.get("choices"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(extract_option_label)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let is_multi_select = obj
        .get("is_multi_select")
        .or_else(|| obj.get("isMultiSelect"))
        .or_else(|| obj.get("multiSelect"))
        .or_else(|| obj.get("multi_select"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Some(ClarificationQuestion {
        question,
        options,
        is_multi_select,
    })
}

fn extract_option_label(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let obj = val.as_object()?;
    for key in ["label", "title", "text", "name", "value"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Formats selected answers concisely for sending back to the agent.
pub(super) fn format_clarification_answers(
    questions: &[ClarificationQuestion],
    answers: &[Vec<String>],
) -> String {
    if questions.len() == 1 {
        return answers
            .first()
            .map(|items| join_non_empty(items))
            .unwrap_or_default();
    }

    let mut blocks = Vec::new();
    for (idx, q) in questions.iter().enumerate() {
        let joined = answers
            .get(idx)
            .map(|items| join_non_empty(items))
            .unwrap_or_default();
        let ans = if joined.is_empty() {
            i18n::t("chat.clarification.skipped").to_string()
        } else {
            joined
        };
        let n = idx + 1;
        blocks.push(format!("Q{n}: {}\nA{n}: {ans}", q.question));
    }
    blocks.join("\n\n")
}

fn join_non_empty(items: &[String]) -> String {
    items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

struct QuestionControls {
    is_multi_select: bool,
    checks: Vec<(String, gtk::CheckButton)>,
    custom_entry: gtk::Entry,
}

struct WeakQuestionControls {
    is_multi_select: bool,
    checks: Vec<(String, gtk::glib::WeakRef<gtk::CheckButton>)>,
    custom_entry: gtk::glib::WeakRef<gtk::Entry>,
}

impl QuestionControls {
    fn downgrade(&self) -> WeakQuestionControls {
        WeakQuestionControls {
            is_multi_select: self.is_multi_select,
            checks: self
                .checks
                .iter()
                .map(|(opt, btn)| (opt.clone(), btn.downgrade()))
                .collect(),
            custom_entry: self.custom_entry.downgrade(),
        }
    }

    fn set_locked(&self, locked: bool) {
        for (_, btn) in &self.checks {
            btn.set_sensitive(!locked);
        }
        self.custom_entry.set_sensitive(!locked);
    }
}

impl WeakQuestionControls {
    fn selected_answers(&self) -> Vec<String> {
        let custom = self
            .custom_entry
            .upgrade()
            .map(|e| e.text().trim().to_string())
            .unwrap_or_default();
        let mut chosen = Vec::new();

        if self.is_multi_select {
            for (opt, btn_weak) in &self.checks {
                if btn_weak.upgrade().is_some_and(|btn| btn.is_active()) {
                    chosen.push(opt.clone());
                }
            }
            if !custom.is_empty() {
                chosen.push(custom);
            }
        } else if !custom.is_empty() {
            chosen.push(custom);
        } else if let Some((opt, _)) = self
            .checks
            .iter()
            .find(|(_, btn_weak)| btn_weak.upgrade().is_some_and(|btn| btn.is_active()))
        {
            chosen.push(opt.clone());
        }

        chosen
    }

    fn set_locked(&self, locked: bool) {
        for (_, btn_weak) in &self.checks {
            if let Some(btn) = btn_weak.upgrade() {
                btn.set_sensitive(!locked);
            }
        }
        if let Some(entry) = self.custom_entry.upgrade() {
            entry.set_sensitive(!locked);
        }
    }
}

/// Builds a native Libadwaita interactive clarification card (`.clarification-card`).
pub(super) fn build_clarification_card(
    questions: &[ClarificationQuestion],
    replaying: bool,
    on_submit: Rc<dyn Fn(String)>,
) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .css_classes(["clarification-card"])
        .build();

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    let icon = gtk::Image::from_icon_name("agy-help-circle-symbolic");
    icon.add_css_class("accent");
    let title = gtk::Label::builder()
        .label(if questions.len() > 1 {
            i18n::t("chat.clarification.title_many")
        } else {
            i18n::t("chat.clarification.title_one")
        })
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    header.append(&icon);
    header.append(&title);
    card.append(&header);

    let controls_list: Rc<Vec<QuestionControls>> = Rc::new(
        questions
            .iter()
            .enumerate()
            .map(|(idx, q)| build_question_block(&card, questions.len(), idx, q))
            .collect(),
    );

    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let status_lbl = gtk::Label::builder()
        .label(i18n::t("chat.clarification.answered"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["dim-label", "caption"])
        .visible(replaying)
        .build();

    let submit_btn = gtk::Button::builder()
        .label(i18n::t("chat.clarification.submit"))
        .halign(gtk::Align::End)
        .focus_on_click(false)
        .sensitive(false)
        .visible(!replaying)
        .css_classes(["suggested-action"])
        .build();

    footer.append(&status_lbl);
    footer.append(&submit_btn);
    card.append(&footer);

    if replaying {
        for q_ctrl in controls_list.iter() {
            q_ctrl.set_locked(true);
        }
        return card;
    }

    let weak_controls_list: Rc<Vec<WeakQuestionControls>> =
        Rc::new(controls_list.iter().map(QuestionControls::downgrade).collect());

    let submitted = Rc::new(Cell::new(false));
    let sync_submit_sensitivity = {
        let ctrls = Rc::clone(&weak_controls_list);
        let btn = submit_btn.downgrade();
        let done = Rc::clone(&submitted);
        Rc::new(move || {
            let Some(btn_w) = btn.upgrade() else {
                return;
            };
            if done.get() {
                btn_w.set_sensitive(false);
                return;
            }
            let any_answer = ctrls
                .iter()
                .any(|c| !c.selected_answers().is_empty());
            btn_w.set_sensitive(any_answer);
        })
    };

    let trigger_submit: Rc<dyn Fn()> = {
        let ctrls = Rc::clone(&weak_controls_list);
        let questions_owned = questions.to_vec();
        let done = Rc::clone(&submitted);
        let btn = submit_btn.downgrade();
        let status = status_lbl.downgrade();
        let submit_cb = Rc::clone(&on_submit);
        Rc::new(move || {
            if done.get() {
                return;
            }
            let collected: Vec<Vec<String>> = ctrls
                .iter()
                .map(WeakQuestionControls::selected_answers)
                .collect();
            let formatted = format_clarification_answers(&questions_owned, &collected);
            if formatted.trim().is_empty() {
                return;
            }
            done.set(true);
            for q_ctrl in ctrls.iter() {
                q_ctrl.set_locked(true);
            }
            if let Some(btn_w) = btn.upgrade() {
                btn_w.set_visible(false);
            }
            if let Some(status_w) = status.upgrade() {
                status_w.set_visible(true);
            }
            submit_cb(formatted);
        })
    };

    for q_ctrl in controls_list.iter() {
        for (_, chk) in &q_ctrl.checks {
            let sync_cb = Rc::clone(&sync_submit_sensitivity);
            chk.connect_toggled(move |_| sync_cb());
        }
        let sync_cb = Rc::clone(&sync_submit_sensitivity);
        q_ctrl.custom_entry.connect_changed(move |_| sync_cb());

        let submit_on_enter = Rc::clone(&trigger_submit);
        q_ctrl.custom_entry.connect_activate(move |_| {
            submit_on_enter();
        });
    }

    let submit_on_click = Rc::clone(&trigger_submit);
    submit_btn.connect_clicked(move |_| {
        submit_on_click();
    });

    card
}

fn build_question_block(
    parent: &gtk::Box,
    total_questions: usize,
    idx: usize,
    q: &ClarificationQuestion,
) -> QuestionControls {
    let q_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["clarification-question-block"])
        .build();

    let heading_text = if total_questions > 1 {
        format!("{}. {}", idx + 1, q.question)
    } else {
        q.question.clone()
    };
    let q_lbl = gtk::Label::builder()
        .label(&heading_text)
        .halign(gtk::Align::Fill)
        .xalign(0.0)
        .hexpand(true)
        .width_chars(0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["clarification-question"])
        .build();
    q_box.append(&q_lbl);

    let mut checks: Vec<(String, gtk::CheckButton)> = Vec::with_capacity(q.options.len());
    // Hidden radio anchor lets single-select clear all visible radio options when user types a custom answer.
    let single_select_anchor = (!q.is_multi_select).then(gtk::CheckButton::new);

    let custom_entry = gtk::Entry::builder()
        .placeholder_text(i18n::t("chat.clarification.custom_placeholder"))
        .hexpand(true)
        .css_classes(["clarification-custom-entry"])
        .build();

    if !q.options.is_empty() {
        let options_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["clarification-options"])
            .build();

        let suppress_entry_clear = Rc::new(Cell::new(false));

        for opt in &q.options {
            let opt_lbl = gtk::Label::builder()
                .label(opt)
                .halign(gtk::Align::Fill)
                .xalign(0.0)
                .hexpand(true)
                .width_chars(0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .build();
            let chk = gtk::CheckButton::new();
            chk.set_child(Some(&opt_lbl));
            chk.set_focus_on_click(false);
            if let Some(anchor) = &single_select_anchor {
                chk.set_group(Some(anchor));
                let entry_weak = custom_entry.downgrade();
                let suppress_ref = Rc::clone(&suppress_entry_clear);
                chk.connect_toggled(move |btn| {
                    if btn.is_active()
                        && !suppress_ref.get()
                        && let Some(entry) = entry_weak.upgrade()
                        && !entry.text().is_empty()
                    {
                        entry.set_text("");
                    }
                });
            }
            options_box.append(&chk);
            checks.push((opt.clone(), chk));
        }

        if let Some(anchor) = single_select_anchor {
            let suppress_ref = Rc::clone(&suppress_entry_clear);
            custom_entry.connect_changed(move |entry| {
                if !entry.text().trim().is_empty() {
                    suppress_ref.set(true);
                    anchor.set_active(true);
                    suppress_ref.set(false);
                }
            });
        }

        q_box.append(&options_box);
    }

    q_box.append(&custom_entry);
    parent.append(&q_box);

    QuestionControls {
        is_multi_select: q.is_multi_select,
        checks,
        custom_entry,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        ClarificationQuestion, extract_clarification_questions, format_clarification_answers,
    };

    #[test]
    fn parses_multi_question_payload_with_mixed_option_shapes() {
        let raw = json!({
            "questions": [
                {
                    "question": "Which database?",
                    "options": [
                        { "label": "PostgreSQL", "description": "Relational" },
                        { "label": "SQLite" }
                    ],
                    "is_multi_select": false
                },
                {
                    "question": "Extra features?",
                    "options": ["Metrics", "Tracing"],
                    "isMultiSelect": true
                }
            ]
        });

        let parsed = extract_clarification_questions("ask_question", Some(&raw))
            .expect("should parse clarification questions");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].question, "Which database?");
        assert_eq!(parsed[0].options, vec!["PostgreSQL", "SQLite"]);
        assert!(!parsed[0].is_multi_select);
        assert_eq!(parsed[1].options, vec!["Metrics", "Tracing"]);
        assert!(parsed[1].is_multi_select);
    }

    #[test]
    fn parses_single_question_payload_and_ignores_unrelated_tools() {
        let raw = json!({
            "question": "Target environment?",
            "options": ["staging", "production"]
        });
        let single = extract_clarification_questions("ask_user", Some(&raw)).expect("single");
        assert_eq!(
            single,
            vec![ClarificationQuestion {
                question: "Target environment?".to_string(),
                options: vec!["staging".to_string(), "production".to_string()],
                is_multi_select: false,
            }]
        );

        let unrelated = json!({ "command": "ls -la" });
        assert_eq!(
            extract_clarification_questions("run_command", Some(&unrelated)),
            None
        );
    }

    #[test]
    fn formats_single_and_multi_question_answers_cleanly() {
        let q1 = ClarificationQuestion {
            question: "Which DB?".to_string(),
            options: vec!["Postgres".to_string(), "SQLite".to_string()],
            is_multi_select: false,
        };
        assert_eq!(
            format_clarification_answers(&[q1.clone()], &[vec!["Postgres".to_string()]]),
            "Postgres"
        );

        let q2 = ClarificationQuestion {
            question: "Enable telemetry?".to_string(),
            options: vec!["Metrics".to_string(), "Logs".to_string()],
            is_multi_select: true,
        };
        let formatted = format_clarification_answers(
            &[q1, q2],
            &[
                vec!["SQLite".to_string()],
                vec!["Metrics".to_string(), "Logs".to_string()],
            ],
        );
        assert_eq!(
            formatted,
            "Q1: Which DB?\nA1: SQLite\n\nQ2: Enable telemetry?\nA2: Metrics, Logs"
        );
    }
}
