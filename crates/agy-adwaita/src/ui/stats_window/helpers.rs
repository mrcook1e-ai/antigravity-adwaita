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

pub(super) fn apply_quota_bar_class(bar: &gtk::ProgressBar, fraction: f64) {
    for cls in ["quota-level-ok", "quota-level-warn", "quota-level-bad"] {
        bar.remove_css_class(cls);
    }
    if fraction >= 0.50 {
        bar.add_css_class("quota-level-ok");
    } else if fraction >= 0.20 {
        bar.add_css_class("quota-level-warn");
    } else {
        bar.add_css_class("quota-level-bad");
    }
}

/// Applies calm alert coloration to numeric labels only when a threshold warrants attention.
pub(super) fn apply_quota_alert_text_class(label: &gtk::Label, fraction: f64) {
    for cls in ["kpi-warn", "kpi-bad"] {
        label.remove_css_class(cls);
    }
    if fraction < 0.20 {
        label.add_css_class("kpi-bad");
    } else if fraction < 0.50 {
        label.add_css_class("kpi-warn");
    }
}

pub(super) fn clear_box(bx: &gtk::Box) {
    while let Some(c) = bx.first_child() {
        bx.remove(&c);
    }
}
