use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::truncate_chars;

/// Interactive right-edge vertical timeline rail drawing compact horizontal ticks for each user
/// turn in the conversation: highlights the currently visible turn, previews prompt text on hover,
/// and jumps smoothly on click.
#[derive(Clone)]
pub(super) struct TimelineRail {
    pub(super) area: gtk::DrawingArea,
    anchors: Rc<RefCell<Vec<(gtk::Widget, String)>>>,
    active_idx: Rc<Cell<usize>>,
}

#[derive(Clone)]
pub(super) struct WeakTimelineRail {
    area: glib::WeakRef<gtk::DrawingArea>,
    anchors: Weak<RefCell<Vec<(gtk::Widget, String)>>>,
    active_idx: Weak<Cell<usize>>,
}

impl WeakTimelineRail {
    pub(super) fn upgrade(&self) -> Option<TimelineRail> {
        Some(TimelineRail {
            area: self.area.upgrade()?,
            anchors: self.anchors.upgrade()?,
            active_idx: self.active_idx.upgrade()?,
        })
    }
}

impl TimelineRail {
    pub(super) fn new(
        scrolled: &gtk::ScrolledWindow,
        messages_box: &gtk::Box,
        sticky_to_bottom: Rc<Cell<bool>>,
        programmatic_scroll: Rc<Cell<bool>>,
    ) -> Self {
        let anchors: Rc<RefCell<Vec<(gtk::Widget, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let active_idx = Rc::new(Cell::new(0usize));
        let hover_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));

        let area = gtk::DrawingArea::builder()
            .width_request(24)
            .height_request(40)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .margin_end(8)
            .visible(false)
            .css_classes(["chat-timeline-rail"])
            .build();

        // Draw crisp rounded horizontal ticks
        let anc_draw = Rc::clone(&anchors);
        let act_draw = Rc::clone(&active_idx);
        let hov_draw = Rc::clone(&hover_idx);
        area.set_draw_func(move |_da, cr, width, height| {
            let count = anc_draw.borrow().len();
            if count < 2 {
                return;
            }
            let is_dark = adw::StyleManager::default().is_dark();
            let (fg_r, fg_g, fg_b) = if is_dark {
                (0.95, 0.95, 0.97)
            } else {
                (0.14, 0.14, 0.16)
            };
            let (acc_r, acc_g, acc_b) = if is_dark {
                (0.47, 0.68, 0.93)
            } else {
                (0.21, 0.52, 0.89)
            };

            let pad_y = 8.0;
            let usable_h = (height as f64 - pad_y * 2.0).max(1.0);
            let step = if count > 1 {
                usable_h / (count - 1) as f64
            } else {
                0.0
            };

            let active = act_draw.get();
            let hovered = hov_draw.get();
            let right_edge = width as f64 - 4.0;

            for i in 0..count {
                let cy = pad_y + step * i as f64;
                let is_active = i == active;
                let is_hover = hovered == Some(i);

                let (bar_w, bar_h) = if is_active {
                    (15.0, 3.0)
                } else if is_hover {
                    (14.0, 2.5)
                } else {
                    (8.0, 2.0)
                };

                let x = right_edge - bar_w;
                let y = cy - bar_h / 2.0;

                if is_active {
                    cr.set_source_rgba(acc_r, acc_g, acc_b, 0.95);
                } else if is_hover {
                    cr.set_source_rgba(fg_r, fg_g, fg_b, 0.72);
                } else {
                    cr.set_source_rgba(fg_r, fg_g, fg_b, 0.28);
                }

                draw_pill(cr, x, y, bar_w, bar_h);
                let _ = cr.fill();
            }
        });

        // Hover tracking + dynamic tooltip with turn prompt snippet
        let motion = gtk::EventControllerMotion::new();
        let anc_m = Rc::clone(&anchors);
        let hov_m = Rc::clone(&hover_idx);
        let area_m = area.downgrade();
        motion.connect_motion(move |_ctrl, _x, y| {
            let Some(area_w) = area_m.upgrade() else {
                return;
            };
            let list = anc_m.borrow();
            let idx = y_to_tick_index(y, area_w.height() as f64, list.len());
            if hov_m.get() != idx {
                hov_m.set(idx);
                if let Some(i) = idx {
                    if let Some((_, snippet)) = list.get(i) {
                        area_w.set_tooltip_text(Some(snippet));
                    }
                } else {
                    area_w.set_tooltip_text(None);
                }
                area_w.queue_draw();
            }
        });
        let hov_leave = Rc::clone(&hover_idx);
        let area_leave = area.downgrade();
        motion.connect_leave(move |_| {
            if hov_leave.get().is_some() {
                hov_leave.set(None);
                if let Some(area_w) = area_leave.upgrade() {
                    area_w.set_tooltip_text(None);
                    area_w.queue_draw();
                }
            }
        });
        area.add_controller(motion);

        // Click to jump directly to the corresponding user turn
        let click = gtk::GestureClick::new();
        let anc_c = Rc::clone(&anchors);
        let act_c = Rc::clone(&active_idx);
        let area_c = area.downgrade();
        let sc_c = scrolled.downgrade();
        let msg_c = messages_box.downgrade();
        let sticky_c = Rc::clone(&sticky_to_bottom);
        let prog_c = Rc::clone(&programmatic_scroll);
        click.connect_released(move |_g, _n, _x, y| {
            let (Some(area_w), Some(sc_w), Some(msg_w)) =
                (area_c.upgrade(), sc_c.upgrade(), msg_c.upgrade())
            else {
                return;
            };
            let list = anc_c.borrow();
            let Some(idx) = y_to_tick_index(y, area_w.height() as f64, list.len()) else {
                return;
            };
            let Some((widget, _)) = list.get(idx) else {
                return;
            };
            if let Some(bounds) = widget.compute_bounds(&msg_w) {
                let target_y = (bounds.y() as f64 - 16.0).max(0.0);
                let vadj = sc_w.vadjustment();
                let max_val = (vadj.upper() - vadj.page_size()).max(0.0);
                let clamped = target_y.min(max_val);
                sticky_c.set(clamped >= max_val - 20.0);
                prog_c.set(true);
                vadj.set_value(clamped);
                prog_c.set(false);
                act_c.set(idx);
                area_w.queue_draw();
            }
        });
        area.add_controller(click);

        Self {
            area,
            anchors,
            active_idx,
        }
    }

    pub(super) fn downgrade(&self) -> WeakTimelineRail {
        WeakTimelineRail {
            area: self.area.downgrade(),
            anchors: Rc::downgrade(&self.anchors),
            active_idx: Rc::downgrade(&self.active_idx),
        }
    }

    pub(super) fn push_turn(&self, widget: gtk::Widget, prompt_text: &str) {
        let collapsed: String = prompt_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = truncate_chars(&collapsed, 72);
        let mut list = self.anchors.borrow_mut();
        list.push((widget, snippet));
        let count = list.len();
        drop(list);

        self.active_idx.set(count.saturating_sub(1));
        self.area.set_visible(count >= 2);
        let desired_h = ((count as i32) * 12 + 16).clamp(32, 260);
        self.area.set_height_request(desired_h);
        self.area.queue_draw();
    }

    pub(super) fn prepend_turns(&self, turns: Vec<(gtk::Widget, String)>) {
        if turns.is_empty() {
            return;
        }
        let added = turns.len();
        let mut formatted: Vec<(gtk::Widget, String)> = turns
            .into_iter()
            .map(|(w, txt)| {
                let collapsed: String = txt.split_whitespace().collect::<Vec<_>>().join(" ");
                (w, truncate_chars(&collapsed, 72))
            })
            .collect();
        let count = {
            let mut list = self.anchors.borrow_mut();
            formatted.append(&mut *list);
            *list = formatted;
            list.len()
        };
        self.active_idx.set(self.active_idx.get().saturating_add(added));
        self.area.set_visible(count >= 2);
        let desired_h = ((count as i32) * 12 + 16).clamp(32, 260);
        self.area.set_height_request(desired_h);
        self.area.queue_draw();
    }

    pub(super) fn update_last_turn_label(&self, prompt_text: &str) {
        let collapsed: String = prompt_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = truncate_chars(&collapsed, 72);
        if let Some(last) = self.anchors.borrow_mut().last_mut() {
            last.1 = snippet;
        }
    }

    pub(super) fn sync_active_from_scroll(&self, vadj: &gtk::Adjustment, messages_box: &gtk::Box) {
        let list = self.anchors.borrow();
        if list.len() < 2 {
            return;
        }
        let view_top = vadj.value() + 60.0;
        let mut best_idx = 0usize;
        for (i, (w, _)) in list.iter().enumerate() {
            if let Some(bounds) = w.compute_bounds(messages_box) {
                if (bounds.y() as f64) <= view_top {
                    best_idx = i;
                } else {
                    break;
                }
            }
        }
        if self.active_idx.get() != best_idx {
            self.active_idx.set(best_idx);
            self.area.queue_draw();
        }
    }
}

fn y_to_tick_index(y: f64, height: f64, count: usize) -> Option<usize> {
    if count < 2 {
        return None;
    }
    let pad_y = 8.0;
    let usable_h = (height - pad_y * 2.0).max(1.0);
    let frac = ((y - pad_y) / usable_h).clamp(0.0, 1.0);
    let idx = (frac * (count - 1) as f64).round() as usize;
    Some(idx.min(count - 1))
}

fn draw_pill(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let r = (h / 2.0).min(w / 2.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi / 2.0, pi / 2.0);
    cr.arc(x + r, y + r, r, pi / 2.0, 3.0 * pi / 2.0);
    cr.close_path();
}
