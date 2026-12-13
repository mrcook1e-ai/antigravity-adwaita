use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use agy_acp::{PermissionOptionKind, PermissionRequest, ToolCallContent, ToolCallUpdateInfo, ToolKind};
use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use serde_json::Value;

use crate::i18n;
use crate::state::{AgyCliSettings, compact_path};

use super::tool_cards::{
    build_inline_diff_widget, extract_command_text, format_diff_badge, permission_preview_text,
};

/// Extracts `(optional_path, old_text, new_text)` from a `PermissionRequest`'s
/// `ToolCallContent::Diff` entries or `raw_input` edit payloads.
pub(super) fn extract_permission_diff(
    req: &PermissionRequest,
) -> Option<(Option<String>, String, String)> {
    extract_permission_diff_from_tool_call(&req.params.tool_call)
}

pub(super) fn extract_permission_diff_from_tool_call(
    tool_call: &ToolCallUpdateInfo,
) -> Option<(Option<String>, String, String)> {
    if let Some(items) = &tool_call.content {
        for item in items {
            if let ToolCallContent::Diff {
                path,
                old_text,
                new_text,
            } = item
            {
                let opt_path = (!path.trim().is_empty()).then(|| path.clone());
                return Some((
                    opt_path,
                    old_text.clone().unwrap_or_default(),
                    new_text.clone(),
                ));
            }
        }
    }

    let raw = tool_call.raw_input.as_ref()?;
    let path = extract_raw_path(raw).or_else(|| {
        tool_call
            .locations
            .as_ref()
            .and_then(|locs| locs.first().map(|l| l.path.clone()))
    });

    for (old_key, new_key) in [
        ("Target", "Replacement"),
        ("old_string", "new_string"),
        ("oldText", "newText"),
        ("old_text", "new_text"),
    ] {
        if let (Some(old_val), Some(new_val)) = (
            raw.get(old_key).and_then(Value::as_str),
            raw.get(new_key).and_then(Value::as_str),
        ) {
            return Some((path, old_val.to_string(), new_val.to_string()));
        }
    }

    if let Some(chunks) = raw.get("ReplacementChunks").and_then(Value::as_array) {
        for chunk in chunks {
            let old_val = chunk
                .get("TargetContent")
                .or_else(|| chunk.get("old_string"))
                .and_then(Value::as_str);
            let new_val = chunk
                .get("ReplacementContent")
                .or_else(|| chunk.get("new_string"))
                .and_then(Value::as_str);
            if let (Some(o), Some(n)) = (old_val, new_val) {
                return Some((path, o.to_string(), n.to_string()));
            }
        }
    }

    None
}

fn extract_raw_path(raw: &Value) -> Option<String> {
    for key in ["Path", "path", "file_path", "TargetFile", "target_file"] {
        if let Some(s) = raw.get(key).and_then(Value::as_str)
            && !s.trim().is_empty()
        {
            return Some(s.trim().to_string());
        }
    }
    None
}

/// Derives a safe, non-empty allowlist rule compatible with `AgyCliSettings::permissions_allow`
/// (e.g. `command(cargo test)` for shell commands, or tool name/kind for tool calls).
pub(super) fn derive_allowlist_pattern(req: &PermissionRequest) -> Option<String> {
    derive_allowlist_pattern_from_tool_call(&req.params.tool_call)
}

pub(super) fn derive_allowlist_pattern_from_tool_call(
    tool_call: &ToolCallUpdateInfo,
) -> Option<String> {
    let raw = tool_call.raw_input.as_ref();
    let kind = tool_call.kind.as_ref();
    let title = tool_call.title.as_deref().unwrap_or("");

    let cmd_text = extract_command_text(kind, raw).or_else(|| {
        let lower = title.to_ascii_lowercase();
        if lower.contains("run_command") || lower.contains("bash") || lower.contains("execute") {
            raw.and_then(|v| {
                v.get("command")
                    .or_else(|| v.get("cmd"))
                    .or_else(|| v.get("CommandLine"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        } else {
            None
        }
    });

    if let Some(cmd) = cmd_text
        && let Some(prefix) = extract_safe_command_prefix(&cmd)
    {
        return Some(format!("command({prefix})"));
    }

    if let Some(k) = kind {
        let rule = match k {
            ToolKind::Read => "read",
            ToolKind::Edit => "edit",
            ToolKind::Delete => "delete",
            ToolKind::Move => "move",
            ToolKind::Search => "search",
            ToolKind::Execute => return None,
            ToolKind::Think => "think",
            ToolKind::Fetch => "fetch",
            ToolKind::SwitchMode => "switch_mode",
            ToolKind::Other(name) => name.trim(),
        };
        if !rule.is_empty() {
            return Some(rule.to_string());
        }
    }

    let cleaned_title = title
        .split(|c: char| c.is_whitespace() || c == ':' || c == '(')
        .find(|tok| !tok.is_empty())
        .map(str::trim)
        .unwrap_or("");
    if !cleaned_title.is_empty() {
        return Some(cleaned_title.to_string());
    }

    None
}

fn extract_safe_command_prefix(raw_cmd: &str) -> Option<String> {
    let first_line = raw_cmd.lines().next()?.trim();
    if first_line.is_empty() {
        return None;
    }

    let mut tokens = first_line
        .split_whitespace()
        .skip_while(|tok| is_env_assignment(tok));

    let bin_raw = tokens.next()?;
    let bin = Path::new(bin_raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin_raw)
        .trim_matches(['"', '\'', ';', '&', '|']);

    if bin.is_empty() || bin.contains(['(', ')', '\n', '\r']) {
        return None;
    }

    const SUBCOMMAND_BINS: &[&str] = &[
        "git", "cargo", "npm", "pnpm", "yarn", "bun", "docker", "kubectl", "systemctl", "uv",
        "pip", "pip3", "agy", "gh", "gcloud", "go", "rustup", "flatpak",
    ];

    if SUBCOMMAND_BINS.contains(&bin)
        && let Some(sub) = tokens.next()
    {
        let sub_clean = sub.trim_matches(['"', '\'', ';', '&', '|']);
        if !sub_clean.is_empty()
            && !sub_clean.starts_with('-')
            && !sub_clean.contains(['/', '\\', '=', '(', ')', '*', '$'])
        {
            return Some(format!("{bin} {sub_clean}"));
        }
    }

    Some(bin.to_string())
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((name, _)) = tok.split_once('=') else {
        return false;
    };
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Inserts `pattern` into `AgyCliSettings::permissions_allow` if not already present,
/// saving atomically. Returns `Ok(true)` if newly added, `Ok(false)` if already present.
pub(super) fn append_to_cli_allowlist(pattern: &str) -> Result<bool, String> {
    let mut cli = AgyCliSettings::load();
    let added = insert_allowlist_pattern(&mut cli, pattern)?;
    if added {
        cli.save().map_err(|e| {
            i18n::tf("chat.permission.save_settings_err", &[("err", &e.to_string())])
        })?;
    }
    Ok(added)
}

fn insert_allowlist_pattern(cli: &mut AgyCliSettings, pattern: &str) -> Result<bool, String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return Err(i18n::t("chat.permission.empty_rule_err").to_string());
    }
    if cli
        .permissions_allow
        .iter()
        .any(|existing| existing.trim() == trimmed)
    {
        return Ok(false);
    }
    cli.permissions_allow.push(trimmed.to_string());
    Ok(true)
}

/// Builds an enhanced inline Permission Card with inline diff preview,
/// keycap hints (`1`, `2`, `↵`, `Esc`), keyboard shortcuts, and «Всегда разрешать».
pub(super) fn build_permission_card<F, T>(
    req: PermissionRequest,
    on_resolved: F,
    on_toast: T,
) -> gtk::Box
where
    F: Fn() + 'static,
    T: Fn(&str) + 'static,
{
    let diff_data = extract_permission_diff(&req);
    let allowlist_pattern = derive_allowlist_pattern(&req);
    let cmd_preview = extract_command_text(
        req.params.tool_call.kind.as_ref(),
        req.params.tool_call.raw_input.as_ref(),
    );
    let fallback_preview = if diff_data.is_none() {
        permission_preview_text(&req)
    } else {
        None
    };

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .focusable(true)
        .css_classes(["permission-card"])
        .build();

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let warn_icon = gtk::Image::from_icon_name("agy-alert-triangle-symbolic");
    warn_icon.add_css_class("warning");

    let title_text = req
        .params
        .tool_call
        .title
        .clone()
        .unwrap_or_else(|| i18n::t("chat.permission.confirmation_required").to_string());
    let title_lbl = gtk::Label::builder()
        .label(&title_text)
        .halign(gtk::Align::Fill)
        .xalign(0.0)
        .hexpand(true)
        .width_chars(0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["heading"])
        .build();

    header.append(&warn_icon);
    header.append(&title_lbl);

    let badge_path = diff_data
        .as_ref()
        .and_then(|(p, _, _)| p.as_deref())
        .or_else(|| {
            req.params
                .tool_call
                .locations
                .as_ref()
                .and_then(|locs| locs.first().map(|l| l.path.as_str()))
        });

    if let Some(path_str) = badge_path {
        let compact = compact_path(Path::new(path_str));
        let path_badge = gtk::Label::builder()
            .label(&compact)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .max_width_chars(34)
            .css_classes(["permission-badge", "caption", "monospace"])
            .build();
        header.append(&path_badge);
    } else if cmd_preview.is_some() {
        let cmd_badge = gtk::Label::builder()
            .label("Shell")
            .css_classes(["permission-badge", "caption", "monospace"])
            .build();
        header.append(&cmd_badge);
    }

    let diff_widget_info = diff_data
        .as_ref()
        .map(|(_, old_s, new_s)| build_inline_diff_widget(old_s, new_s));

    if let Some((_, added, removed, _)) = &diff_widget_info {
        if *added > 0 {
            let add_lbl = gtk::Label::builder()
                .label(format!("+{added}"))
                .css_classes(["diff-stat-add"])
                .build();
            header.append(&add_lbl);
        }
        if *removed > 0 {
            let del_lbl = gtk::Label::builder()
                .label(format!("-{removed}"))
                .css_classes(["diff-stat-del"])
                .build();
            header.append(&del_lbl);
        }
        if let Some(badge) = format_diff_badge(*added, *removed) {
            card.set_tooltip_text(Some(&badge));
        }
    }

    card.append(&header);

    if let Some((diff_scroller, _, _, _)) = diff_widget_info {
        card.append(&diff_scroller);
    } else if let Some(preview) = fallback_preview {
        let preview_lbl = gtk::Label::builder()
            .label(&preview)
            .halign(gtk::Align::Fill)
            .xalign(0.0)
            .hexpand(true)
            .width_chars(0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .css_classes(["permission-preview"])
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(200)
            .css_classes(["permission-preview-scroll"])
            .child(&preview_lbl)
            .build();
        card.append(&scroller);
    }

    let action_row = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(false)
        .halign(gtk::Align::End)
        .row_spacing(6)
        .column_spacing(8)
        .max_children_per_line(6)
        .min_children_per_line(1)
        .valign(gtk::Align::Center)
        .build();

    let status_lbl = gtk::Label::builder()
        .halign(gtk::Align::Fill)
        .xalign(0.0)
        .hexpand(true)
        .width_chars(0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["dim-label", "caption"])
        .visible(false)
        .build();

    let options = req.params.options.clone();
    let req_slot = Rc::new(RefCell::new(Some(req)));
    let on_resolved: Rc<dyn Fn()> = Rc::new(on_resolved);
    let on_toast: Rc<dyn Fn(&str)> = Rc::new(on_toast);

    let primary_allow_idx = options
        .iter()
        .position(|o| matches!(o.kind, PermissionOptionKind::AllowOnce))
        .or_else(|| {
            options
                .iter()
                .position(|o| matches!(o.kind, PermissionOptionKind::AllowAlways))
        });

    let allow_always_idx = options
        .iter()
        .position(|o| matches!(o.kind, PermissionOptionKind::AllowAlways))
        .or(primary_allow_idx);

    let primary_reject_idx = options
        .iter()
        .position(|o| matches!(o.kind, PermissionOptionKind::RejectOnce))
        .or_else(|| {
            options
                .iter()
                .position(|o| matches!(o.kind, PermissionOptionKind::RejectAlways))
        });

    let resolve_option = {
        let req_ref = Rc::clone(&req_slot);
        let on_res_ref = Rc::clone(&on_resolved);
        let action_row_ref = action_row.downgrade();
        let status_ref = status_lbl.downgrade();
        Rc::new(move |opt_id: String, summary: String| -> bool {
            let pending = req_ref.borrow_mut().take();
            if let Some(pending) = pending {
                let _ = pending.select_option(opt_id);
                if let Some(row) = action_row_ref.upgrade() {
                    row.set_visible(false);
                }
                if let Some(lbl) = status_ref.upgrade() {
                    lbl.set_label(&summary);
                    lbl.set_visible(true);
                }
                on_res_ref();
                true
            } else {
                false
            }
        })
    };

    if let (Some(pattern), Some(allow_idx)) = (allowlist_pattern, allow_always_idx) {
        let allow_opt_id = options[allow_idx].option_id.clone();
        let always_btn = gtk::Button::builder()
            .label(i18n::t("chat.permission.always_allow"))
            .tooltip_text(i18n::tf(
                "chat.permission.add_allowlist_tooltip",
                &[("pattern", &pattern)],
            ))
            .focus_on_click(false)
            .css_classes(["permission-allowlist-btn"])
            .build();
        let resolve_cb = Rc::clone(&resolve_option);
        let toast_cb = Rc::clone(&on_toast);
        always_btn.connect_clicked(move |_| {
            let summary = match append_to_cli_allowlist(&pattern) {
                Ok(true) => {
                    toast_cb(&i18n::tf(
                        "chat.permission.added_allowlist_toast",
                        &[("pattern", &pattern)],
                    ));
                    i18n::tf(
                        "chat.permission.allowed_and_added",
                        &[("pattern", &pattern)],
                    )
                }
                Ok(false) => {
                    toast_cb(&i18n::tf(
                        "chat.permission.already_allowlist_toast",
                        &[("pattern", &pattern)],
                    ));
                    i18n::tf(
                        "chat.permission.allowed_already_listed",
                        &[("pattern", &pattern)],
                    )
                }
                Err(err) => {
                    toast_cb(&err);
                    i18n::tf(
                        "chat.permission.allowed_add_failed",
                        &[("pattern", &pattern)],
                    )
                }
            };
            resolve_cb(allow_opt_id.clone(), summary);
        });
        action_row.insert(&always_btn, -1);
    }

    for (idx, opt) in options.iter().enumerate() {
        let btn_content = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let name_lbl = gtk::Label::builder()
            .label(&opt.name)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .build();
        btn_content.append(&name_lbl);

        let hint = if idx < 9 {
            let num = idx + 1;
            if primary_allow_idx == Some(idx) {
                Some(format!("{num} · ↵"))
            } else if primary_reject_idx == Some(idx) {
                Some(format!("{num} · Esc"))
            } else {
                Some(num.to_string())
            }
        } else if primary_allow_idx == Some(idx) {
            Some("↵".to_string())
        } else if primary_reject_idx == Some(idx) {
            Some("Esc".to_string())
        } else {
            None
        };

        if let Some(hint_text) = hint {
            let hint_lbl = gtk::Label::builder()
                .label(&hint_text)
                .css_classes(["keycap-hint", "caption", "monospace"])
                .build();
            btn_content.append(&hint_lbl);
        }

        let btn = gtk::Button::builder()
            .child(&btn_content)
            .focus_on_click(false)
            .build();
        match opt.kind {
            PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways => {
                btn.add_css_class("suggested-action");
            }
            PermissionOptionKind::RejectOnce | PermissionOptionKind::RejectAlways => {
                btn.add_css_class("destructive-action");
            }
            PermissionOptionKind::Other(_) => {}
        }

        let resolve_cb = Rc::clone(&resolve_option);
        let opt_id = opt.option_id.clone();
        let opt_name = opt.name.clone();
        btn.connect_clicked(move |_| {
            resolve_cb(
                opt_id.clone(),
                i18n::tf("chat.permission.selected", &[("option", &opt_name)]),
            );
        });
        action_row.insert(&btn, -1);
    }

    card.append(&action_row);
    card.append(&status_lbl);

    // Gentle focus on map/hover while unresolved so keyboard shortcuts work seamlessly
    {
        let req_ref = Rc::clone(&req_slot);
        card.connect_map(move |w| {
            if req_ref.borrow().is_some() {
                w.grab_focus();
            }
        });
    }
    {
        let motion = gtk::EventControllerMotion::new();
        let req_ref = Rc::clone(&req_slot);
        motion.connect_enter(move |ctrl, _, _| {
            if req_ref.borrow().is_some()
                && let Some(w) = ctrl.widget()
            {
                w.grab_focus();
            }
        });
        card.add_controller(motion);
    }

    // Keyboard shortcuts: Return/KP_Enter -> primary allow, Escape -> reject/cancel, 1..=9 -> option
    let key_ctrl = gtk::EventControllerKey::new();
    let options_for_keys = options;
    let req_for_keys = Rc::clone(&req_slot);
    let resolve_for_keys = Rc::clone(&resolve_option);
    let on_res_for_keys = Rc::clone(&on_resolved);
    let action_row_for_keys = action_row.downgrade();
    let status_for_keys = status_lbl.downgrade();
    key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
        if req_for_keys.borrow().is_none() {
            return glib::Propagation::Proceed;
        }

        if matches!(keyval, gdk::Key::Return | gdk::Key::KP_Enter) {
            if let Some(idx) = primary_allow_idx
                && let Some(opt) = options_for_keys.get(idx)
            {
                resolve_for_keys(
                    opt.option_id.clone(),
                    i18n::tf("chat.permission.selected", &[("option", &opt.name)]),
                );
                return glib::Propagation::Stop;
            }
        } else if keyval == gdk::Key::Escape {
            if let Some(idx) = primary_reject_idx
                && let Some(opt) = options_for_keys.get(idx)
            {
                resolve_for_keys(
                    opt.option_id.clone(),
                    i18n::tf("chat.permission.selected", &[("option", &opt.name)]),
                );
                return glib::Propagation::Stop;
            }
            let pending = req_for_keys.borrow_mut().take();
            if let Some(pending) = pending {
                let _ = pending.cancel();
                if let Some(row) = action_row_for_keys.upgrade() {
                    row.set_visible(false);
                }
                if let Some(lbl) = status_for_keys.upgrade() {
                    lbl.set_label(i18n::t("chat.permission.cancelled_esc"));
                    lbl.set_visible(true);
                }
                on_res_for_keys();
                return glib::Propagation::Stop;
            }
        } else if let Some(digit_idx) = keyval_to_option_index(keyval)
            && let Some(opt) = options_for_keys.get(digit_idx)
        {
            resolve_for_keys(
                opt.option_id.clone(),
                i18n::tf("chat.permission.selected", &[("option", &opt.name)]),
            );
            return glib::Propagation::Stop;
        }

        glib::Propagation::Proceed
    });
    card.add_controller(key_ctrl);

    card
}

fn keyval_to_option_index(keyval: gdk::Key) -> Option<usize> {
    match keyval {
        gdk::Key::_1 | gdk::Key::KP_1 => Some(0),
        gdk::Key::_2 | gdk::Key::KP_2 => Some(1),
        gdk::Key::_3 | gdk::Key::KP_3 => Some(2),
        gdk::Key::_4 | gdk::Key::KP_4 => Some(3),
        gdk::Key::_5 | gdk::Key::KP_5 => Some(4),
        gdk::Key::_6 | gdk::Key::KP_6 => Some(5),
        gdk::Key::_7 | gdk::Key::KP_7 => Some(6),
        gdk::Key::_8 | gdk::Key::KP_8 => Some(7),
        gdk::Key::_9 | gdk::Key::KP_9 => Some(8),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use agy_acp::{
        AcpClient, AcpEvent, ToolCallContent, ToolCallLocation, ToolCallUpdateInfo, ToolKind,
        TransportConfig,
    };
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    use crate::state::AgyCliSettings;

    use super::{
        derive_allowlist_pattern, derive_allowlist_pattern_from_tool_call, extract_permission_diff,
        extract_permission_diff_from_tool_call, insert_allowlist_pattern,
    };

    fn base_tool_call() -> ToolCallUpdateInfo {
        ToolCallUpdateInfo {
            tool_call_id: "tc-1".to_string(),
            title: None,
            kind: None,
            status: None,
            content: None,
            locations: None,
            raw_input: None,
            raw_output: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn extracts_diff_from_tool_call_content_and_raw_input_variants() {
        let mut tc = base_tool_call();
        tc.content = Some(vec![ToolCallContent::Diff {
            path: "src/main.rs".to_string(),
            old_text: Some("let a = 1;".to_string()),
            new_text: "let a = 2;".to_string(),
        }]);
        assert_eq!(
            extract_permission_diff_from_tool_call(&tc),
            Some((
                Some("src/main.rs".to_string()),
                "let a = 1;".to_string(),
                "let a = 2;".to_string()
            ))
        );

        let mut tc_target = base_tool_call();
        tc_target.raw_input = Some(json!({
            "Path": "/tmp/foo.rs",
            "Target": "old line",
            "Replacement": "new line"
        }));
        assert_eq!(
            extract_permission_diff_from_tool_call(&tc_target),
            Some((
                Some("/tmp/foo.rs".to_string()),
                "old line".to_string(),
                "new line".to_string()
            ))
        );

        let mut tc_old_string = base_tool_call();
        tc_old_string.locations = Some(vec![ToolCallLocation {
            path: "crates/app/lib.rs".to_string(),
            line: Some(12),
        }]);
        tc_old_string.raw_input = Some(json!({
            "old_string": "fn a() {}",
            "new_string": "fn b() {}"
        }));
        assert_eq!(
            extract_permission_diff_from_tool_call(&tc_old_string),
            Some((
                Some("crates/app/lib.rs".to_string()),
                "fn a() {}".to_string(),
                "fn b() {}".to_string()
            ))
        );

        let mut tc_camel = base_tool_call();
        tc_camel.raw_input = Some(json!({
            "file_path": "README.md",
            "oldText": "v1",
            "newText": "v2"
        }));
        assert_eq!(
            extract_permission_diff_from_tool_call(&tc_camel),
            Some((
                Some("README.md".to_string()),
                "v1".to_string(),
                "v2".to_string()
            ))
        );
    }

    #[test]
    fn derives_allowlist_patterns_for_commands_and_tools() {
        let mut tc_exec = base_tool_call();
        tc_exec.kind = Some(ToolKind::Execute);
        tc_exec.raw_input = Some(json!({
            "command": "RUST_LOG=info cargo test --workspace"
        }));
        assert_eq!(
            derive_allowlist_pattern_from_tool_call(&tc_exec).as_deref(),
            Some("command(cargo test)")
        );

        let mut tc_ls = base_tool_call();
        tc_ls.kind = Some(ToolKind::Execute);
        tc_ls.raw_input = Some(json!({ "cmd": "/bin/ls -la /tmp" }));
        assert_eq!(
            derive_allowlist_pattern_from_tool_call(&tc_ls).as_deref(),
            Some("command(ls)")
        );

        let mut tc_edit = base_tool_call();
        tc_edit.kind = Some(ToolKind::Edit);
        assert_eq!(
            derive_allowlist_pattern_from_tool_call(&tc_edit).as_deref(),
            Some("edit")
        );

        let mut tc_custom = base_tool_call();
        tc_custom.kind = Some(ToolKind::Other("mcp_github_search".to_string()));
        assert_eq!(
            derive_allowlist_pattern_from_tool_call(&tc_custom).as_deref(),
            Some("mcp_github_search")
        );
    }

    #[test]
    fn insert_allowlist_pattern_deduplicates_and_rejects_empty() {
        let mut settings = AgyCliSettings::defaults_with_empty_raw();
        assert_eq!(insert_allowlist_pattern(&mut settings, "command(git status)"), Ok(true));
        assert_eq!(insert_allowlist_pattern(&mut settings, "command(git status)"), Ok(false));
        assert_eq!(settings.permissions_allow, vec!["command(git status)"]);
        assert!(insert_allowlist_pattern(&mut settings, "   ").is_err());
    }

    #[test]
    fn permission_request_helpers_work_on_real_acp_request() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async {
            let (client_read, mut server_write) = tokio::io::duplex(4096);
            let (server_read, client_write) = tokio::io::duplex(4096);
            let (_client, mut events) = AcpClient::from_streams(
                tokio::io::BufReader::new(client_read),
                client_write,
                TransportConfig::default(),
            );

            let req_line = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "s1",
                    "toolCall": {
                        "toolCallId": "call-1",
                        "title": "Run cargo check",
                        "kind": "execute",
                        "rawInput": {
                            "command": "cargo check --workspace",
                            "path": "Cargo.toml",
                            "old_string": "a",
                            "new_string": "b"
                        }
                    },
                    "options": [
                        { "optionId": "allow", "name": "Allow", "kind": "allow_once" }
                    ]
                }
            })
            .to_string();
            server_write
                .write_all(format!("{req_line}\n").as_bytes())
                .await
                .unwrap();

            let ev = events.recv().await.expect("event");
            let AcpEvent::PermissionRequest(req) = ev else {
                panic!("expected PermissionRequest");
            };
            assert_eq!(
                derive_allowlist_pattern(&req).as_deref(),
                Some("command(cargo check)")
            );
            assert_eq!(
                extract_permission_diff(&req),
                Some((Some("Cargo.toml".to_string()), "a".to_string(), "b".to_string()))
            );
            let _ = req.cancel();
            drop(server_read);
        });
    }
}
