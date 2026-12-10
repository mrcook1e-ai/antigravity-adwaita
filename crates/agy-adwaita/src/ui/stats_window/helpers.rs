use gtk4 as gtk;
use gtk::prelude::*;

pub fn quota_rgb(fraction: f64) -> (f64, f64, f64) {
    if fraction >= 0.50 {
        (0.18, 0.76, 0.49) // GNOME green
    } else if fraction >= 0.20 {
        (0.90, 0.65, 0.04) // GNOME amber
    } else {
        (0.88, 0.11, 0.14) // GNOME red
    }
}

pub(super) fn apply_quota_color_class(label: &gtk::Label, fraction: f64) {
    label.remove_css_class("kpi-good");
    label.remove_css_class("kpi-warn");
    label.remove_css_class("kpi-bad");
    if fraction >= 0.50 {
        label.add_css_class("kpi-good");
    } else if fraction >= 0.20 {
        label.add_css_class("kpi-warn");
    } else {
        label.add_css_class("kpi-bad");
    }
}

pub(super) fn clear_box(bx: &gtk::Box) {
    while let Some(c) = bx.first_child() {
        bx.remove(&c);
    }
}
