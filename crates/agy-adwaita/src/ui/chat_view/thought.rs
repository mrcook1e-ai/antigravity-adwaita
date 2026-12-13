use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::truncate_chars;
use crate::ui::markdown::{MarkdownCallbacks, MarkdownView};

use super::recap::format_elapsed_secs;

const THOUGHT_TICK_INTERVAL_MS: u64 = 200;
const SUMMARY_MAX_CHARS: usize = 96;
const SUMMARY_TAIL_SCAN_BYTES: usize = 4096;

/// Sleek collapsible thinking capsule with lightbulb icon (`agy-bulb-symbolic`),
/// live timer, and lazily materialized native GTK4 Markdown body (`MarkdownView`, zero WebView).
///
/// While collapsed (the default state for all replayed and completed thoughts), Markdown widgets
/// are NOT constructed at all; they are built on-demand the first time the user expands the block.
pub(super) struct ThoughtBlockWidget {
    pub(super) container: gtk::Box,
    header_label: gtk::Label,
    spinner: adw::Spinner,
    thought_icon: gtk::Image,
    disclosure_icon: gtk::Image,
    revealer: gtk::Revealer,
    md_view: Rc<RefCell<Option<MarkdownView>>>,
    full_text: Rc<RefCell<String>>,
    started_at: Instant,
    finished: Rc<Cell<bool>>,
    timer_source: Rc<RefCell<Option<glib::SourceId>>>,
    cached_summary: Option<String>,
    summary_cached_len: usize,
}

impl Drop for ThoughtBlockWidget {
    fn drop(&mut self) {
        if let Some(sid) = self.timer_source.borrow_mut().take() {
            sid.remove();
        }
    }
}

impl ThoughtBlockWidget {
    pub(super) fn new_with_callbacks(mut callbacks: MarkdownCallbacks, replayed: bool) -> Self {
        // Thoughts inside the chat feed must remain 100% WebView-free.
        callbacks.render_inline_diagram = None;

        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .build();

        let header_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();

        let spinner = adw::Spinner::new();
        spinner.set_visible(!replayed);

        let thought_icon = gtk::Image::from_icon_name("agy-bulb-symbolic");
        thought_icon.add_css_class("capsule-icon");
        thought_icon.set_visible(replayed);

        let header_label = gtk::Label::builder()
            .label(if replayed {
                i18n::t("chat.thought.title")
            } else {
                i18n::t("chat.thought.active")
            })
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption"])
            .build();
        let disclosure_icon = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
        disclosure_icon.set_visible(replayed);

        header_row.append(&spinner);
        header_row.append(&thought_icon);
        header_row.append(&header_label);
        header_row.append(&disclosure_icon);

        let toggle_btn = gtk::Button::builder()
            .child(&header_row)
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .css_classes(["flat", "quiet-disclosure-btn", "thought-capsule"])
            .build();

        let md_host = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(4)
            .css_classes(["thought-body"])
            .build();

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(false)
            .child(&md_host)
            .build();

        let md_view: Rc<RefCell<Option<MarkdownView>>> = Rc::new(RefCell::new(None));
        let full_text: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let started_at = Instant::now();
        let finished = Rc::new(Cell::new(replayed));
        let timer_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

        {
            let rev_weak = revealer.downgrade();
            let icon_weak = disclosure_icon.downgrade();
            let host_weak = md_host.downgrade();
            let md_slot = Rc::clone(&md_view);
            let text_ref = Rc::clone(&full_text);
            let fin_ref = Rc::clone(&finished);
            let cb = callbacks;
            toggle_btn.connect_clicked(move |_| {
                let (Some(rev_w), Some(icon_w), Some(host_w)) =
                    (rev_weak.upgrade(), icon_weak.upgrade(), host_weak.upgrade())
                else {
                    return;
                };
                let next = !rev_w.reveals_child();
                if next && md_slot.borrow().is_none() {
                    let mut view = MarkdownView::new(cb.clone());
                    let raw = text_ref.borrow();
                    if !raw.is_empty() {
                        view.push_chunk(&raw);
                        if fin_ref.get() {
                            view.finish();
                        } else {
                            view.flush();
                        }
                    }
                    host_w.append(view.widget());
                    *md_slot.borrow_mut() = Some(view);
                }
                rev_w.set_reveal_child(next);
                icon_w.set_icon_name(Some(if next {
                    "agy-chevron-down-symbolic"
                } else {
                    "agy-chevron-right-symbolic"
                }));
            });
        }

        container.append(&toggle_btn);
        container.append(&revealer);

        {
            let fin_destroy = Rc::clone(&finished);
            let timer_destroy = Rc::clone(&timer_source);
            container.connect_destroy(move |_| {
                fin_destroy.set(true);
                if let Some(sid) = timer_destroy.borrow_mut().take() {
                    sid.remove();
                }
            });
        }

        if !replayed {
            let finished_ref = Rc::clone(&finished);
            let label_weak = header_label.downgrade();
            let timer_slot = Rc::downgrade(&timer_source);
            let sid =
                glib::timeout_add_local(Duration::from_millis(THOUGHT_TICK_INTERVAL_MS), move || {
                    if finished_ref.get() {
                        if let Some(slot) = timer_slot.upgrade() {
                            *slot.borrow_mut() = None;
                        }
                        return glib::ControlFlow::Break;
                    }
                    let Some(lbl) = label_weak.upgrade() else {
                        if let Some(slot) = timer_slot.upgrade() {
                            *slot.borrow_mut() = None;
                        }
                        return glib::ControlFlow::Break;
                    };
                    if lbl.is_mapped() {
                        let secs = started_at.elapsed().as_secs_f32();
                        if secs >= 0.1 {
                            lbl.set_label(&i18n::tf(
                                "chat.thought.active_elapsed",
                                &[("time", &format_elapsed_secs(secs))],
                            ));
                        }
                    }
                    glib::ControlFlow::Continue
                });
            *timer_source.borrow_mut() = Some(sid);
        }

        Self {
            container,
            header_label,
            spinner,
            thought_icon,
            disclosure_icon,
            revealer,
            md_view,
            full_text,
            started_at,
            finished,
            timer_source,
            cached_summary: None,
            summary_cached_len: 0,
        }
    }

    pub(super) fn push_chunk(&mut self, chunk: &str) {
        self.full_text.borrow_mut().push_str(chunk);
        if let Some(view) = self.md_view.borrow_mut().as_mut() {
            view.push_chunk(chunk);
        }
    }

    pub(super) fn step_smooth(&mut self) -> bool {
        if let Some(view) = self.md_view.borrow_mut().as_mut() {
            view.step_smooth()
        } else {
            false
        }
    }

    pub(super) fn flush(&mut self) {
        if let Some(view) = self.md_view.borrow_mut().as_mut() {
            view.flush();
        }
    }

    pub(super) fn finish(&mut self) {
        if self.finished.get() {
            return;
        }
        if let Some(sid) = self.timer_source.borrow_mut().take() {
            sid.remove();
        }
        if let Some(view) = self.md_view.borrow_mut().as_mut() {
            view.finish();
        }
        self.finished.set(true);
        self.spinner.set_visible(false);
        self.thought_icon.set_visible(true);
        self.disclosure_icon.set_visible(true);
        self.disclosure_icon.set_icon_name(Some("agy-chevron-right-symbolic"));
        self.revealer.set_reveal_child(false);
        let secs = self.started_at.elapsed().as_secs_f32();
        if secs >= 0.1 {
            self.header_label.set_label(&i18n::tf(
                "chat.thought.done_elapsed",
                &[("time", &format_elapsed_secs(secs))],
            ));
        } else {
            self.header_label.set_label(i18n::t("chat.thought.title"));
        }
    }

    /// Returns the last non-empty meaningful line or heading from the thought stream,
    /// useful for live status indicators such as `TaskActivityCard`.
    pub(super) fn latest_summary_line(&mut self) -> Option<String> {
        let text = self.full_text.borrow();
        let len = text.len();
        if len == self.summary_cached_len {
            return self.cached_summary.clone();
        }
        let src = if len > SUMMARY_TAIL_SCAN_BYTES {
            let mut start = len - SUMMARY_TAIL_SCAN_BYTES;
            while start < len && !text.is_char_boundary(start) {
                start += 1;
            }
            &text[start..]
        } else {
            text.as_str()
        };
        let next = extract_latest_summary_line(src);
        self.summary_cached_len = len;
        self.cached_summary = next.clone();
        next
    }
}

/// Extracts the last meaningful non-empty prose or heading line from Markdown thoughts,
/// ignoring fenced code blocks, horizontal rules, and empty lines.
pub(super) fn extract_latest_summary_line(markdown: &str) -> Option<String> {
    let mut in_fence = false;
    let mut latest: Option<String> = None;

    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            continue;
        }
        if is_decorative_markdown_line(trimmed) {
            continue;
        }

        let cleaned = clean_markdown_summary_line(trimmed);
        if !cleaned.is_empty() {
            latest = Some(truncate_chars(&cleaned, SUMMARY_MAX_CHARS));
        }
    }

    latest
}

fn is_decorative_markdown_line(trimmed: &str) -> bool {
    if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
        return true;
    }
    let is_rule = trimmed.len() >= 3
        && (trimmed.chars().all(|c| c == '-' || c == ' ')
            || trimmed.chars().all(|c| c == '*' || c == ' ')
            || trimmed.chars().all(|c| c == '_' || c == ' '));
    if is_rule {
        return true;
    }
    // Table separator rows like `| --- | :---: |`
    if trimmed.starts_with('|')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' '))
    {
        return true;
    }
    false
}

fn clean_markdown_summary_line(line: &str) -> String {
    let mut s = line.trim();

    // Strip blockquote prefixes
    while let Some(rest) = s.strip_prefix('>') {
        s = rest.trim_start();
    }

    // Strip ATX heading markers (`### Title`)
    let stripped_heading = s.trim_start_matches('#');
    if stripped_heading.len() < s.len() && stripped_heading.starts_with(char::is_whitespace) {
        s = stripped_heading.trim_start();
    }

    // Strip task list checkboxes and bullet prefixes
    for prefix in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
            break;
        }
    }

    // Strip ordered list prefix like `1. ` or `12) `
    if let Some(after_digits) = s
        .find(['.', ')'])
        .filter(|&idx| idx > 0 && idx <= 4 && s[..idx].chars().all(|c| c.is_ascii_digit()))
    {
        let rest = &s[after_digits + 1..];
        if rest.starts_with(' ') {
            s = rest.trim_start();
        }
    }

    // Strip common inline Markdown emphasis/code markers cleanly
    let plain = s
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "");

    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::extract_latest_summary_line;

    #[test]
    fn extracts_last_heading_or_prose_line_ignoring_code_blocks() {
        let md = "\
### Inspecting parser
Let's check `thought.rs` first.

```rust
# comment inside code should be ignored
let x = 1;
```

- **Step 2:** Wire `MarkdownView` into `ThoughtBlockWidget`
---
";
        assert_eq!(
            extract_latest_summary_line(md).as_deref(),
            Some("Step 2: Wire MarkdownView into ThoughtBlockWidget")
        );
    }

    #[test]
    fn returns_none_when_only_whitespace_or_code_fences() {
        let md = "\n```sh\necho hi\n```\n---\n";
        assert_eq!(extract_latest_summary_line(md), None);
    }

    #[test]
    fn strips_numbered_list_and_blockquote_prefixes() {
        let md = "> 12. Checking `AgyCliSettings` roundtrip";
        assert_eq!(
            extract_latest_summary_line(md).as_deref(),
            Some("Checking AgyCliSettings roundtrip")
        );
    }
}
