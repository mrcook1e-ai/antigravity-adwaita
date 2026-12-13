use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::truncate_chars;

const MAX_DRAWN_BG_TICKS: usize = 64;

/// Interactive right-edge vertical timeline rail drawing compact horizontal ticks for each user
/// turn in the conversation: highlights the currently visible turn, previews prompt text on hover,
/// and jumps smoothly on click.
#[derive(Clone)]
pub(super) struct TimelineRail {
    pub(super) area: gtk::DrawingArea,
    anchors: Rc<RefCell<Vec<(glib::WeakRef<gtk::Widget>, String)>>>,
    active_idx: Rc<Cell<usize>>,
    sticky_to_bottom: Rc<Cell<bool>>,
}

#[derive(Clone)]
pub(super) struct WeakTimelineRail {
    area: glib::WeakRef<gtk::DrawingArea>,
    anchors: Weak<RefCell<Vec<(glib::WeakRef<gtk::Widget>, String)>>>,
    active_idx: Weak<Cell<usize>>,
    sticky_to_bottom: Weak<Cell<bool>>,
}

impl WeakTimelineRail {
    pub(super) fn upgrade(&self) -> Option<TimelineRail> {
        Some(TimelineRail {
            area: self.area.upgrade()?,
            anchors: self.anchors.upgrade()?,
            active_idx: self.active_idx.upgrade()?,
            sticky_to_bottom: self.sticky_to_bottom.upgrade()?,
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
        let anchors: Rc<RefCell<Vec<(glib::WeakRef<gtk::Widget>, String)>>> =
            Rc::new(RefCell::new(Vec::new()));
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

            let active = act_draw.get().min(count - 1);
            let hovered = hov_draw.get().filter(|&i| i < count);
            let right_edge = width as f64 - 4.0;
            let stride = (count / MAX_DRAWN_BG_TICKS).max(1);

            for i in (0..count).step_by(stride) {
                if i == active || hovered == Some(i) {
                    continue;
                }
                let cy = pad_y + step * i as f64;
                let bar_w = 8.0;
                let bar_h = 2.0;
                cr.set_source_rgba(fg_r, fg_g, fg_b, 0.28);
                draw_pill(cr, right_edge - bar_w, cy - bar_h / 2.0, bar_w, bar_h);
                let _ = cr.fill();
            }

            if let Some(i) = hovered
                && i != active
            {
                let cy = pad_y + step * i as f64;
                let bar_w = 14.0;
                let bar_h = 2.5;
                cr.set_source_rgba(fg_r, fg_g, fg_b, 0.72);
                draw_pill(cr, right_edge - bar_w, cy - bar_h / 2.0, bar_w, bar_h);
                let _ = cr.fill();
            }

            let cy = pad_y + step * active as f64;
            let bar_w = 15.0;
            let bar_h = 3.0;
            cr.set_source_rgba(acc_r, acc_g, acc_b, 0.95);
            draw_pill(cr, right_edge - bar_w, cy - bar_h / 2.0, bar_w, bar_h);
            let _ = cr.fill();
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
            let (idx, snippet) = {
                let list = anc_m.borrow();
                let idx = y_to_tick_index(y, area_w.height() as f64, list.len());
                let snippet = idx.and_then(|i| list.get(i).map(|(_, s)| s.clone()));
                (idx, snippet)
            };
            if hov_m.get() != idx {
                hov_m.set(idx);
                area_w.set_tooltip_text(snippet.as_deref());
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
            let target = {
                let list = anc_c.borrow();
                y_to_tick_index(y, area_w.height() as f64, list.len())
                    .and_then(|idx| list.get(idx).and_then(|(w, _)| w.upgrade().map(|wg| (idx, wg))))
            };
            let Some((idx, widget)) = target else {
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
            sticky_to_bottom,
        }
    }

    pub(super) fn downgrade(&self) -> WeakTimelineRail {
        WeakTimelineRail {
            area: self.area.downgrade(),
            anchors: Rc::downgrade(&self.anchors),
            active_idx: Rc::downgrade(&self.active_idx),
            sticky_to_bottom: Rc::downgrade(&self.sticky_to_bottom),
        }
    }

    pub(super) fn clear(&self) {
        self.anchors.borrow_mut().clear();
        self.active_idx.set(0);
    }

    pub(super) fn push_turn(&self, widget: &gtk::Widget, prompt_text: &str) {
        let collapsed: String = prompt_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = truncate_chars(&collapsed, 72);
        let count = {
            let mut list = self.anchors.borrow_mut();
            list.push((widget.downgrade(), snippet));
            list.len()
        };

        self.active_idx.set(count.saturating_sub(1));
        self.refresh_geometry(count);
    }

    pub(super) fn prepend_turns(&self, turns: Vec<(gtk::Widget, String)>) {
        if turns.is_empty() {
            return;
        }
        let added = turns.len();
        let mut formatted: Vec<(glib::WeakRef<gtk::Widget>, String)> = turns
            .into_iter()
            .map(|(w, txt)| {
                let collapsed: String = txt.split_whitespace().collect::<Vec<_>>().join(" ");
                (w.downgrade(), truncate_chars(&collapsed, 72))
            })
            .collect();
        let count = {
            let mut list = self.anchors.borrow_mut();
            formatted.append(&mut *list);
            *list = formatted;
            list.len()
        };
        self.active_idx.set(self.active_idx.get().saturating_add(added));
        self.refresh_geometry(count);
    }

    pub(super) fn remove_widgets(&self, targets: &[gtk::Widget]) {
        if targets.is_empty() {
            return;
        }
        let (count, next_active) = {
            let mut list = self.anchors.borrow_mut();
            let cur_active = self.active_idx.get();
            let mut adjusted_active = cur_active;
            let mut idx = 0usize;
            list.retain(|(w_weak, _)| {
                let keep = w_weak
                    .upgrade()
                    .is_some_and(|w| !targets.iter().any(|t| t == &w));
                if !keep && idx < cur_active {
                    adjusted_active = adjusted_active.saturating_sub(1);
                }
                idx += 1;
                keep
            });
            let count = list.len();
            (count, adjusted_active.min(count.saturating_sub(1)))
        };
        self.active_idx.set(next_active);
        self.refresh_geometry(count);
    }

    pub(super) fn update_last_turn_label(&self, prompt_text: &str) {
        let collapsed: String = prompt_text.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = truncate_chars(&collapsed, 72);
        if let Some(last) = self.anchors.borrow_mut().last_mut() {
            last.1 = snippet;
        }
    }

    pub(super) fn sync_active_from_scroll(&self, vadj: &gtk::Adjustment, messages_box: &gtk::Box) {
        let has_dead = {
            let list = self.anchors.borrow();
            let count = list.len();
            if count < 2 {
                return;
            }
            if self.sticky_to_bottom.get() {
                let best_idx = count - 1;
                drop(list);
                if self.active_idx.get() != best_idx {
                    self.active_idx.set(best_idx);
                    self.area.queue_draw();
                }
                return;
            }
            list.iter().any(|(w, _)| w.upgrade().is_none())
        };

        if has_dead {
            let new_count = {
                let mut list = self.anchors.borrow_mut();
                list.retain(|(w, _)| w.upgrade().is_some());
                list.len()
            };
            self.refresh_geometry(new_count);
            if new_count < 2 {
                self.active_idx.set(0);
                return;
            }
        }

        let list = self.anchors.borrow();
        let first_ready = list
            .first()
            .and_then(|(w, _)| w.upgrade())
            .and_then(|w| w.compute_bounds(messages_box))
            .is_some();
        let last_ready = list
            .last()
            .and_then(|(w, _)| w.upgrade())
            .and_then(|w| w.compute_bounds(messages_box))
            .is_some();
        if !first_ready || !last_ready {
            return;
        }
        let view_top = vadj.value() + 60.0;
        let pos = list.partition_point(|(w_weak, _)| {
            w_weak
                .upgrade()
                .and_then(|w| w.compute_bounds(messages_box))
                .is_some_and(|b| (b.y() as f64) <= view_top)
        });
        let best_idx = pos.saturating_sub(1);
        drop(list);

        if self.active_idx.get() != best_idx {
            self.active_idx.set(best_idx);
            self.area.queue_draw();
        }
    }

    fn refresh_geometry(&self, count: usize) {
        self.area.set_visible(count >= 2);
        let desired_h = ((count as i32) * 12 + 16).clamp(32, 260);
        self.area.set_height_request(desired_h);
        self.area.queue_draw();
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

#[cfg(test)]
mod tests {
    use super::y_to_tick_index;

    #[test]
    fn maps_y_coordinate_to_clamped_tick_index() {
        assert_eq!(y_to_tick_index(10.0, 100.0, 0), None);
        assert_eq!(y_to_tick_index(10.0, 100.0, 1), None);
        assert_eq!(y_to_tick_index(0.0, 100.0, 10), Some(0));
        assert_eq!(y_to_tick_index(8.0, 100.0, 10), Some(0));
        assert_eq!(y_to_tick_index(92.0, 100.0, 10), Some(9));
        assert_eq!(y_to_tick_index(150.0, 100.0, 10), Some(9));
    }
}
