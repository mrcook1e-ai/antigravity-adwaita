use std::path::Path;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::i18n;
use crate::state::{compact_path, folder_display_name};

pub(super) struct HeaderWidgets {
    pub(super) header: adw::HeaderBar,
    pub(super) show_sidebar_btn: gtk::Button,
    pub(super) back_to_parent_btn: gtk::Button,
    pub(super) back_to_parent_label: gtk::Label,
    pub(super) header_title_label: gtk::Label,
    pub(super) preview_toggle_btn: gtk::Button,
    pub(super) usage_pill_btn: gtk::Button,
    pub(super) usage_pill_label: gtk::Label,
}

pub(super) struct StartProjectWidgets {
    pub(super) clamp: adw::Clamp,
    pub(super) btn: gtk::Button,
    pub(super) label: gtk::Label,
    pub(super) popover: gtk::Popover,
    pub(super) list: gtk::Box,
}

pub(super) struct TodoStripWidgets {
    pub(super) clamp: adw::Clamp,
    pub(super) label: gtk::Label,
    pub(super) chevron: gtk::Image,
    pub(super) revealer: gtk::Revealer,
    pub(super) list: gtk::Box,
}

pub(super) fn build_header_bar() -> HeaderWidgets {
    let header = adw::HeaderBar::builder()
        .css_classes(["clean-headerbar"])
        .build();

    let show_sidebar_btn = gtk::Button::builder()
        .icon_name("agy-sidebar-left-symbolic")
        .tooltip_text(i18n::t("shell.window.show_sidebar_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat"])
        .build();
    header.pack_start(&show_sidebar_btn);

    let back_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    back_inner.append(&gtk::Image::from_icon_name("agy-arrow-left-symbolic"));
    let back_to_parent_label = gtk::Label::builder()
        .label(i18n::t("shell.window.parent_chat"))
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(22)
        .css_classes(["caption"])
        .build();
    back_inner.append(&back_to_parent_label);
    let back_to_parent_btn = gtk::Button::builder()
        .child(&back_inner)
        .tooltip_text(i18n::t("shell.window.return_to_parent_tooltip"))
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "parent-back-btn"])
        .build();
    header.pack_start(&back_to_parent_btn);

    let header_title_label = gtk::Label::builder()
        .label("")
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading"])
        .build();
    header.set_title_widget(Some(&header_title_label));

    let preview_toggle_btn = gtk::Button::builder()
        .icon_name("agy-sidebar-right-symbolic")
        .tooltip_text(i18n::t("shell.preview_toggle.tooltip"))
        .focus_on_click(false)
        .css_classes(["flat"])
        .visible(true)
        .build();
    header.pack_end(&preview_toggle_btn);

    let usage_pill_label = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(24)
        .build();
    let usage_pill_btn = gtk::Button::builder()
        .child(&usage_pill_label)
        .focus_on_click(false)
        .css_classes(["flat", "usage-pill"])
        .visible(false)
        .build();
    header.pack_end(&usage_pill_btn);

    HeaderWidgets {
        header,
        show_sidebar_btn,
        back_to_parent_btn,
        back_to_parent_label,
        header_title_label,
        preview_toggle_btn,
        usage_pill_btn,
        usage_pill_label,
    }
}

/// Builds the start-screen clickable project selector (`📁 agy-adwaita ▾`) with saved-projects popover.
pub(super) fn build_start_project_widgets(active_cwd: &Path) -> StartProjectWidgets {
    let proj_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let proj_icon = gtk::Image::from_icon_name("agy-folder-symbolic");
    proj_icon.add_css_class("dim-label");
    let label = gtk::Label::builder()
        .label(folder_display_name(active_cwd))
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(28)
        .build();
    let proj_down = gtk::Image::from_icon_name("agy-chevron-down-symbolic");
    proj_down.add_css_class("dim-label");
    proj_inner.append(&proj_icon);
    proj_inner.append(&label);
    proj_inner.append(&proj_down);

    let btn = gtk::Button::builder()
        .child(&proj_inner)
        .halign(gtk::Align::Start)
        .focus_on_click(false)
        .tooltip_text(compact_path(active_cwd))
        .css_classes(["flat", "start-project-btn"])
        .build();

    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(4)
        .margin_end(4)
        .build();

    let popover = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .child(&list)
        .build();
    popover.set_parent(&btn);
    {
        let pop_weak = popover.downgrade();
        btn.connect_destroy(move |_| {
            if let Some(pop) = pop_weak.upgrade()
                && pop.parent().is_some()
            {
                pop.unparent();
            }
        });
    }

    let clamp = adw::Clamp::builder()
        .maximum_size(740)
        .tightening_threshold(580)
        .margin_start(18)
        .margin_end(18)
        .margin_bottom(2)
        .child(&btn)
        .build();

    StartProjectWidgets {
        clamp,
        btn,
        label,
        popover,
        list,
    }
}

/// Builds the sticky collapsible Todo checklist strip shown above the composer.
pub(super) fn build_todo_strip_widgets() -> TodoStripWidgets {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["todo-strip-card"])
        .build();

    let hdr_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(7)
        .valign(gtk::Align::Center)
        .build();
    let todo_icon = gtk::Image::from_icon_name("agy-checkbox-symbolic");
    todo_icon.add_css_class("dim-label");
    let label = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption"])
        .build();
    let chevron = gtk::Image::from_icon_name("agy-chevron-right-symbolic");
    chevron.add_css_class("dim-label");
    hdr_row.append(&todo_icon);
    hdr_row.append(&label);
    hdr_row.append(&chevron);

    let strip_btn = gtk::Button::builder()
        .child(&hdr_row)
        .focus_on_click(false)
        .css_classes(["flat", "todo-strip-btn"])
        .build();

    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(2)
        .margin_bottom(8)
        .margin_start(12)
        .margin_end(12)
        .build();

    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideDown)
        .transition_duration(140)
        .reveal_child(false)
        .child(&list)
        .build();

    {
        let rev = revealer.clone();
        let chev = chevron.clone();
        strip_btn.connect_clicked(move |_| {
            let next = !rev.reveals_child();
            rev.set_reveal_child(next);
            chev.set_icon_name(Some(if next {
                "agy-chevron-down-symbolic"
            } else {
                "agy-chevron-right-symbolic"
            }));
        });
    }

    card.append(&strip_btn);
    card.append(&revealer);

    let clamp = adw::Clamp::builder()
        .maximum_size(740)
        .tightening_threshold(580)
        .margin_start(18)
        .margin_end(18)
        .margin_bottom(4)
        .visible(false)
        .child(&card)
        .build();

    TodoStripWidgets {
        clamp,
        label,
        chevron,
        revealer,
        list,
    }
}

pub(super) fn configure_window_breakpoints(
    window: &adw::ApplicationWindow,
    split_view: &adw::OverlaySplitView,
    right_split: &adw::OverlaySplitView,
) {
    // Breakpoint 1 (<=1180sp): collapse right Preview Pane into an overlay
    let bp_right_cond = adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        1180.0,
        adw::LengthUnit::Sp,
    );
    let bp_right = adw::Breakpoint::new(bp_right_cond);
    bp_right.add_setter(right_split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(bp_right);

    // Breakpoint 2 (<=850sp): collapse both sidebars into overlays
    let bp_cond = adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        850.0,
        adw::LengthUnit::Sp,
    );
    let breakpoint = adw::Breakpoint::new(bp_cond);
    breakpoint.add_setter(right_split, "collapsed", Some(&true.to_value()));
    breakpoint.add_setter(split_view, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(breakpoint);
}
