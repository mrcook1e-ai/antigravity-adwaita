//! Shared visual identity helpers for Swarm / Multi-agent UI surfaces
//! (`InlineSwarmCard`, right-pane `Swarm-доска`, and `SubagentCornerDock`).

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{SubagentItem, SubagentStatus, truncate_chars};

pub const SWARM_COLOR_COUNT: usize = 8;

/// Returns the CSS color class (`swarm-color-0` .. `swarm-color-7`) for a
/// worker's roster slot so every worker in a swarm (up to 8) gets a guaranteed
/// distinct accent color, consistent across chat cards, Swarm Board, and dock.
pub fn worker_color_class_by_index(index: usize) -> &'static str {
    const CLASSES: [&str; SWARM_COLOR_COUNT] = [
        "swarm-color-0", // Honey Amber
        "swarm-color-6", // Sky
        "swarm-color-3", // Violet
        "swarm-color-7", // Emerald
        "swarm-color-4", // Coral
        "swarm-color-1", // Indigo
        "swarm-color-5", // Rose
        "swarm-color-2", // Teal
    ];
    CLASSES[index % SWARM_COLOR_COUNT]
}

/// Deterministic 8-slot CSS color class (`swarm-color-0` .. `swarm-color-7`)
/// derived from the worker's roster name / role via FNV-1a.
#[cfg_attr(not(test), allow(dead_code))]
pub fn worker_color_class(key: &str) -> &'static str {
    const CLASSES: [&str; SWARM_COLOR_COUNT] = [
        "swarm-color-0",
        "swarm-color-1",
        "swarm-color-2",
        "swarm-color-3",
        "swarm-color-4",
        "swarm-color-5",
        "swarm-color-6",
        "swarm-color-7",
    ];
    let normalized = key.trim().to_ascii_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in normalized.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    CLASSES[(hash as usize) % SWARM_COLOR_COUNT]
}

/// Picks an expressive bundled Tabler symbolic icon for a worker based on its
/// role / roster name, falling back to a bee for swarm workers or robot for
/// standalone subagents.
pub fn worker_role_icon(sa: &SubagentItem) -> &'static str {
    let haystack = format!(
        "{} {}",
        sa.roster_name.as_deref().unwrap_or(""),
        sa.role
    )
    .to_ascii_lowercase();

    if haystack.contains("monitor") || haystack.contains("watch") || haystack.contains("stall") {
        "agy-radar-symbolic"
    } else if haystack.contains("review")
        || haystack.contains("audit")
        || haystack.contains("research")
        || haystack.contains("explore")
        || haystack.contains("inspect")
    {
        "agy-eye-search-symbolic"
    } else if haystack.contains("verif")
        || haystack.contains("test")
        || haystack.contains("policy")
        || haystack.contains("guard")
        || haystack.contains("sec")
        || haystack.contains("qa")
    {
        "agy-shield-check-symbolic"
    } else if haystack.contains("doc")
        || haystack.contains("readme")
        || haystack.contains("changelog")
        || haystack.contains("guide")
    {
        "agy-file-description-symbolic"
    } else if haystack.contains("driver")
        || haystack.contains("kernel")
        || haystack.contains("sys")
        || haystack.contains("hw")
        || haystack.contains("perf")
    {
        "agy-cpu-symbolic"
    } else if haystack.contains("merge")
        || haystack.contains("release")
        || haystack.contains("pack")
        || haystack.contains("ci")
        || haystack.contains("deploy")
        || haystack.contains("git")
    {
        "agy-git-merge-symbolic"
    } else if haystack.contains("code")
        || haystack.contains("dev")
        || haystack.contains("impl")
        || haystack.contains("fix")
        || haystack.contains("refactor")
        || haystack.contains("ui")
        || haystack.contains("front")
        || haystack.contains("back")
    {
        "agy-code-dots-symbolic"
    } else if sa.is_swarm {
        "agy-bee-symbolic"
    } else {
        "agy-robot-symbolic"
    }
}

/// Collapses multi-line whitespace (`\n`, `\r`, `\t`, repeated spaces) into a
/// clean single line before truncating so briefs never leave empty line gaps.
pub fn clean_single_line(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_chars + 16));
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    let trimmed = out.trim_end();
    truncate_chars(trimmed, max_chars)
}

/// Formats verbose model identifiers into concise, readable pill labels while
/// keeping the original raw string for tooltips.
pub fn format_model_pill(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let short = trimmed
        .strip_prefix("gemini-4-")
        .or_else(|| trimmed.strip_prefix("gemini-3-"))
        .or_else(|| trimmed.strip_prefix("gemini-2.5-"))
        .or_else(|| trimmed.strip_prefix("gemini-"))
        .or_else(|| trimmed.strip_prefix("claude-"))
        .or_else(|| trimmed.strip_prefix("models/"))
        .unwrap_or(trimmed);
    truncate_chars(short, 20)
}

/// Builds a colored squircle avatar badge holding the worker's centered icon
/// (or a live spinner when actively running).
///
/// Explicitly sets `hexpand(false)` / `vexpand(false)` on the outer badge so
/// child alignment never leaks expand flags upward into parent rows.
pub fn build_worker_avatar(icon_name: &str, color_class: &str, is_running: bool) -> gtk::Box {
    let avatar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .width_request(28)
        .height_request(28)
        .css_classes(["swarm-worker-avatar", color_class])
        .build();

    if is_running {
        let sp = adw::Spinner::new();
        sp.set_margin_top(6);
        sp.set_margin_bottom(6);
        sp.set_margin_start(6);
        sp.set_margin_end(6);
        sp.set_halign(gtk::Align::Center);
        sp.set_valign(gtk::Align::Center);
        sp.set_hexpand(true);
        sp.set_vexpand(true);
        avatar.append(&sp);
    } else {
        let ic = gtk::Image::from_icon_name(icon_name);
        ic.set_pixel_size(14);
        ic.set_halign(gtk::Align::Center);
        ic.set_valign(gtk::Align::Center);
        ic.set_hexpand(true);
        ic.set_vexpand(true);
        avatar.append(&ic);
    }
    avatar
}

/// Builds a quiet status indicator:
/// - Completed workers get a crisp minimal check icon (zero clutter when 6/6 are done).
/// - Active / Waiting / Failed / Killed workers get a compact semantic pill so they stand out.
pub fn build_status_indicator(status: SubagentStatus) -> gtk::Widget {
    if matches!(status, SubagentStatus::Completed) {
        let ic = gtk::Image::from_icon_name("agy-circle-check-symbolic");
        ic.set_pixel_size(13);
        ic.set_valign(gtk::Align::Center);
        ic.set_tooltip_text(Some(i18n::t("chat.swarm.status.done")));
        ic.add_css_class("swarm-status-done-icon");
        return ic.upcast();
    }

    let (icon_name, label, css) = match status {
        SubagentStatus::Running => (
            "agy-bolt-symbolic",
            i18n::t("chat.swarm.status.running"),
            "swarm-status-running",
        ),
        SubagentStatus::Waiting => (
            "agy-player-pause-symbolic",
            i18n::t("chat.swarm.status.waiting"),
            "swarm-status-waiting",
        ),
        SubagentStatus::Failed => (
            "agy-alert-circle-symbolic",
            i18n::t("chat.swarm.status.failed"),
            "swarm-status-fail",
        ),
        SubagentStatus::Killed => (
            "agy-circle-x-symbolic",
            i18n::t("chat.swarm.status.stopped"),
            "swarm-status-killed",
        ),
        SubagentStatus::Completed => unreachable!(),
    };

    let chip = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["swarm-status-chip", css])
        .build();

    let ic = gtk::Image::from_icon_name(icon_name);
    ic.set_pixel_size(11);
    chip.append(&ic);
    chip.append(
        &gtk::Label::builder()
            .label(label)
            .css_classes(["caption"])
            .build(),
    );
    chip.upcast()
}

/// Builds a compact, quiet inline tool-calls counter (`⚡ 171`).
pub fn build_calls_badge(calls: usize) -> gtk::Box {
    let badge = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(3)
        .valign(gtk::Align::Center)
        .tooltip_text(i18n::tf(
            "chat.swarm.tool_calls_tooltip",
            &[("n", &calls.to_string())],
        ))
        .css_classes(["swarm-calls-badge"])
        .build();
    let ic = gtk::Image::from_icon_name("agy-bolt-symbolic");
    ic.set_pixel_size(11);
    badge.append(&ic);
    badge.append(
        &gtk::Label::builder()
            .label(calls.to_string())
            .css_classes(["caption", "numeric"])
            .build(),
    );
    badge
}

/// Builds a subtle inline model tag with a CPU icon and shortened model name.
pub fn build_model_pill(raw_model: &str) -> gtk::Box {
    let pill = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .tooltip_text(raw_model)
        .css_classes(["swarm-model-pill"])
        .build();

    let ic = gtk::Image::from_icon_name("agy-cpu-symbolic");
    ic.set_pixel_size(11);
    pill.append(&ic);
    pill.append(
        &gtk::Label::builder()
            .label(format_model_pill(raw_model))
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(16)
            .css_classes(["caption"])
            .build(),
    );
    pill
}

/// Builds an icon + label button for Swarm worker actions (`Лог`, `Чат`, live controls).
pub fn build_icon_action_btn(
    icon_name: &str,
    label: &str,
    tooltip: &str,
    extra_classes: &[&str],
) -> gtk::Button {
    let inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    let ic = gtk::Image::from_icon_name(icon_name);
    ic.set_pixel_size(13);
    inner.append(&ic);
    inner.append(
        &gtk::Label::builder()
            .label(label)
            .css_classes(["caption"])
            .build(),
    );

    let mut classes = vec!["flat", "swarm-action-btn"];
    classes.extend_from_slice(extra_classes);
    gtk::Button::builder()
        .child(&inner)
        .tooltip_text(tooltip)
        .focus_on_click(false)
        .css_classes(classes)
        .build()
}

/// Builds a sleek compact icon-only button for high-density rows (e.g. Swarm Board).
pub fn build_compact_icon_btn(
    icon_name: &str,
    tooltip: &str,
    extra_classes: &[&str],
) -> gtk::Button {
    let ic = gtk::Image::from_icon_name(icon_name);
    ic.set_pixel_size(14);
    ic.set_halign(gtk::Align::Center);
    ic.set_valign(gtk::Align::Center);

    let mut classes = vec!["flat", "swarm-icon-btn"];
    classes.extend_from_slice(extra_classes);
    gtk::Button::builder()
        .child(&ic)
        .tooltip_text(tooltip)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .width_request(26)
        .height_request(26)
        .focus_on_click(false)
        .css_classes(classes)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_color_is_deterministic_and_case_insensitive() {
        let a = worker_color_class("Policy");
        let b = worker_color_class("  policy ");
        assert_eq!(a, b);
        assert!(a.starts_with("swarm-color-"));
    }

    #[test]
    fn worker_color_by_index_is_unique_for_first_eight() {
        let set: std::collections::HashSet<&str> =
            (0..SWARM_COLOR_COUNT).map(worker_color_class_by_index).collect();
        assert_eq!(set.len(), SWARM_COLOR_COUNT);
    }

    #[test]
    fn clean_single_line_collapses_newlines_and_spaces() {
        let raw = "You are the build & test verifier.\n\n  Your task   is\tgreat.";
        assert_eq!(
            clean_single_line(raw, 100),
            "You are the build & test verifier. Your task is great."
        );
    }

    #[test]
    fn format_model_pill_shortens_known_prefixes() {
        assert_eq!(format_model_pill("gemini-4-hydrogen-xhigh"), "hydrogen-xhigh");
        assert_eq!(format_model_pill("gemini-4-neon-xhigh"), "neon-xhigh");
        assert_eq!(format_model_pill("claude-sonnet-4-5"), "sonnet-4-5");
    }
}
