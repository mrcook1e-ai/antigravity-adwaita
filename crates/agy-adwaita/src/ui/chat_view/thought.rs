use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::ui::markdown::take_smooth_prefix;

const THOUGHT_TICK_INTERVAL_MS: u64 = 200;

/// Sleek collapsible thinking capsule with lightbulb icon (`emoji-objects-symbolic`) and live timer.
pub(super) struct ThoughtBlockWidget {
    pub(super) container: gtk::Box,
    header_label: gtk::Label,
    spinner: adw::Spinner,
    thought_icon: gtk::Image,
    disclosure_icon: gtk::Image,
    revealer: gtk::Revealer,
    body_label: gtk::Label,
    started_at: Instant,
    finished: Rc<Cell<bool>>,
    raw_text: String,
    pending_text: String,
}

impl ThoughtBlockWidget {
    pub(super) fn new() -> Self {
        Self::build_inner(false)
    }

    pub(super) fn new_replayed() -> Self {
        Self::build_inner(true)
    }

    fn build_inner(replayed: bool) -> Self {
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .build();

        let header_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();

        let spinner = adw::Spinner::new();
        spinner.set_visible(!replayed);

        let thought_icon = gtk::Image::from_icon_name("emoji-objects-symbolic");
        thought_icon.add_css_class("capsule-icon");
        thought_icon.set_visible(replayed);

        let header_label = gtk::Label::builder()
            .label(if replayed {
                "Размышления"
            } else {
                "Размышляет… 0.0с"
            })
            .halign(gtk::Align::Start)
            .css_classes(["caption"])
            .build();
        let disclosure_icon = gtk::Image::from_icon_name("pan-end-symbolic");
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

        let body_label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .css_classes(["thought-body"])
            .build();

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(140)
            .reveal_child(false)
            .child(&body_label)
            .build();

        let rev_clone = revealer.clone();
        let icon_clone = disclosure_icon.clone();
        toggle_btn.connect_clicked(move |_| {
            let next = !rev_clone.reveals_child();
            rev_clone.set_reveal_child(next);
            icon_clone.set_icon_name(Some(if next {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
        });

        container.append(&toggle_btn);
        container.append(&revealer);

        let started_at = Instant::now();
        let finished = Rc::new(Cell::new(replayed));

        if !replayed {
            let finished_ref = Rc::clone(&finished);
            let label_weak = header_label.downgrade();
            glib::timeout_add_local(Duration::from_millis(THOUGHT_TICK_INTERVAL_MS), move || {
                if finished_ref.get() {
                    return glib::ControlFlow::Break;
                }
                let Some(lbl) = label_weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let secs = started_at.elapsed().as_secs_f32();
                lbl.set_label(&format!("Размышляет… {secs:.1}с"));
                glib::ControlFlow::Continue
            });
        }

        Self {
            container,
            header_label,
            spinner,
            thought_icon,
            disclosure_icon,
            revealer,
            body_label,
            started_at,
            finished,
            raw_text: String::new(),
            pending_text: String::new(),
        }
    }

    pub(super) fn push_chunk(&mut self, chunk: &str) {
        self.pending_text.push_str(chunk);
    }

    pub(super) fn step_smooth(&mut self) -> bool {
        let piece = take_smooth_prefix(&mut self.pending_text);
        if !piece.is_empty() {
            self.raw_text.push_str(&piece);
            self.body_label.set_text(&self.raw_text);
        }
        !self.pending_text.is_empty()
    }

    pub(super) fn flush(&mut self) {
        if !self.pending_text.is_empty() {
            self.raw_text.push_str(&self.pending_text);
            self.pending_text.clear();
            self.body_label.set_text(&self.raw_text);
        }
    }

    pub(super) fn finish(&mut self) {
        if self.finished.get() {
            return;
        }
        self.flush();
        self.finished.set(true);
        self.spinner.set_visible(false);
        self.thought_icon.set_visible(true);
        self.disclosure_icon.set_visible(true);
        self.disclosure_icon.set_icon_name(Some("pan-end-symbolic"));
        self.revealer.set_reveal_child(false);
        let secs = self.started_at.elapsed().as_secs_f32();
        self.header_label.set_label(&format!("Думал {secs:.1}с"));
    }
}
