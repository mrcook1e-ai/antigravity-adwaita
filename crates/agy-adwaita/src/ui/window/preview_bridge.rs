use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{
    PreviewItem, PreviewObjectKind, SessionSummaryItem, TodoStatus, compact_path,
    folder_display_name, truncate_chars,
};
use crate::ui::markdown::MarkdownCallbacks;

use super::MainWindow;

impl MainWindow {
    pub(super) fn open_subagent_session(
        &self,
        child_session_id: String,
        parent_session_id: String,
        role: String,
        cwd: PathBuf,
    ) {
        let clean_id = child_session_id.trim().to_string();
        if clean_id.is_empty() {
            self.show_toast(i18n::t("shell.toast.invalid_subagent_id"));
            return;
        }
        let added_item = {
            let mut st = self.state.borrow_mut();
            if let Some(existing) = st.sessions.get_mut(&clean_id) {
                if existing.parent_session_id.is_none() && !parent_session_id.is_empty() {
                    existing.parent_session_id = Some(parent_session_id.clone());
                }
                None
            } else {
                let item = SessionSummaryItem::from_subagent(
                    clean_id.clone(),
                    parent_session_id,
                    role,
                    cwd,
                );
                st.session_order.insert(0, clean_id.clone());
                st.sessions.insert(clean_id.clone(), item.clone());
                Some(item)
            }
        };
        if let Some(item) = added_item {
            self.sidebar.add_session(&item, true);
        }
        self.switch_to_session(&clean_id);
    }

    pub(super) fn sync_active_agent_widgets(&self) {
        let (session_id, is_busy, swarm_title, todos, subagents, parent_info, subagent_role) = {
            let st = self.state.borrow();
            let active = st
                .active_session_id
                .as_ref()
                .and_then(|sid| st.sessions.get(sid));
            match active {
                Some(item) => {
                    let parent = item.parent_session_id.as_ref().map(|pid| {
                        let title = st
                            .sessions
                            .get(pid)
                            .map(|p| p.title.clone())
                            .unwrap_or_else(|| i18n::t("shell.window.parent_chat").to_string());
                        (pid.clone(), title)
                    });
                    let swarm_t = item.swarm_title.clone().or_else(|| {
                        st.chat_views
                            .get(&item.session_id)
                            .and_then(|v| v.swarm_title())
                    });
                    (
                        Some(item.session_id.clone()),
                        item.status.is_busy(),
                        swarm_t,
                        item.todos.clone(),
                        item.subagents.clone(),
                        parent,
                        item.subagent_role.clone(),
                    )
                }
                None => (None, false, None, Vec::new(), Vec::new(), None, None),
            }
        };

        // Header parent breadcrumb button & subagent role tooltip
        if let Some((_pid, parent_title)) = parent_info {
            self.back_to_parent_label
                .set_label(&truncate_chars(&parent_title, 22));
            self.back_to_parent_btn.set_tooltip_text(Some(&i18n::tf(
                "shell.window.back_to_parent_tooltip",
                &[("title", &parent_title)],
            )));
            self.back_to_parent_btn.set_visible(true);
        } else {
            self.back_to_parent_btn.set_visible(false);
        }
        if let Some(role) = subagent_role {
            self.header_title_label.set_tooltip_text(Some(&i18n::tf(
                "shell.window.subagent_role_tooltip",
                &[("role", &role)],
            )));
        } else {
            self.header_title_label.set_tooltip_text(None);
        }

        // Right Preview Pane Agent tab
        self.preview_pane.set_agent_state(
            session_id.as_deref(),
            swarm_title.as_deref(),
            &todos,
            &subagents,
        );
        if !todos.is_empty() || !subagents.is_empty() {
            self.preview_toggle_btn.set_visible(true);
        }

        // Sticky collapsible Todo strip above composer: only shown while the agent is actively
        // working on a multi-step plan so completed chats never leave a stale duplicate bar.
        let has_active_plan = is_busy
            && todos
                .iter()
                .any(|t| matches!(t.status, TodoStatus::InProgress | TodoStatus::Pending));
        let next_fp = if has_active_plan {
            (true, todos)
        } else {
            (false, Vec::new())
        };
        if self.last_todo_strip_fp.borrow().as_ref() == Some(&next_fp) {
            return;
        }
        *self.last_todo_strip_fp.borrow_mut() = Some(next_fp.clone());

        while let Some(c) = self.todo_strip_list.first_child() {
            self.todo_strip_list.remove(&c);
        }
        if !has_active_plan {
            self.todo_strip_clamp.set_visible(false);
            self.todo_strip_revealer.set_reveal_child(false);
            self.todo_strip_chevron
                .set_icon_name(Some("agy-chevron-right-symbolic"));
            return;
        }
        let todos = next_fp.1;

        let total = todos.len();
        let done = todos
            .iter()
            .filter(|t| matches!(t.status, TodoStatus::Done))
            .count();
        let done_str = done.to_string();
        let total_str = total.to_string();
        let summary = if let Some(curr) = todos
            .iter()
            .find(|t| matches!(t.status, TodoStatus::InProgress))
        {
            i18n::tf(
                "shell.todo_strip.progress_with_task",
                &[
                    ("done", &done_str),
                    ("total", &total_str),
                    ("title", &truncate_chars(&curr.title, 64)),
                ],
            )
        } else if done == total {
            i18n::tf(
                "shell.todo_strip.all_done",
                &[("done", &done_str), ("total", &total_str)],
            )
        } else if let Some(next) = todos
            .iter()
            .find(|t| matches!(t.status, TodoStatus::Pending))
        {
            i18n::tf(
                "shell.todo_strip.progress_with_task",
                &[
                    ("done", &done_str),
                    ("total", &total_str),
                    ("title", &truncate_chars(&next.title, 64)),
                ],
            )
        } else {
            i18n::tf(
                "shell.todo_strip.progress",
                &[("done", &done_str), ("total", &total_str)],
            )
        };
        self.todo_strip_label.set_label(&summary);

        for item in &todos {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(7)
                .valign(gtk::Align::Center)
                .build();
            match item.status {
                TodoStatus::Done => {
                    let ic = gtk::Image::from_icon_name("agy-circle-check-symbolic");
                    ic.set_pixel_size(13);
                    ic.add_css_class("tool-status-ok");
                    row.append(&ic);
                }
                TodoStatus::InProgress => {
                    let ic = gtk::Image::from_icon_name("agy-bolt-symbolic");
                    ic.set_pixel_size(13);
                    ic.add_css_class("todo-status-active");
                    row.append(&ic);
                }
                TodoStatus::Failed => {
                    let ic = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
                    ic.set_pixel_size(13);
                    ic.add_css_class("tool-status-fail");
                    row.append(&ic);
                }
                TodoStatus::Skipped => {
                    let ic = gtk::Image::from_icon_name("agy-minus-symbolic");
                    ic.set_pixel_size(12);
                    ic.add_css_class("dim-label");
                    row.append(&ic);
                }
                TodoStatus::Pending => {
                    let dot = gtk::Box::builder()
                        .halign(gtk::Align::Center)
                        .valign(gtk::Align::Center)
                        .css_classes(["task-step-dot-pending"])
                        .build();
                    row.append(&dot);
                }
            }
            row.append(
                &gtk::Label::builder()
                    .label(&item.title)
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .hexpand(true)
                    .width_chars(0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .css_classes(match item.status {
                        TodoStatus::Done | TodoStatus::Skipped => vec!["caption", "dim-label"],
                        TodoStatus::InProgress => vec!["caption", "heading"],
                        _ => vec!["caption"],
                    })
                    .build(),
            );
            self.todo_strip_list.append(&row);
        }

        self.todo_strip_clamp.set_visible(true);
    }

    pub(super) fn open_local_file_preview(&self, path: PathBuf) {
        self.open_local_file_preview_at_line(path, None);
    }

    pub(super) fn open_local_file_preview_at_line(&self, path: PathBuf, line: Option<usize>) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        let is_raster_img = ext.as_deref().is_some_and(|e| {
            matches!(
                e,
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "avif"
            )
        });
        let icon_name = match ext.as_deref() {
            Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "avif" | "svg") => {
                "agy-photo-symbolic"
            }
            Some("mp4" | "webm" | "mkv" | "mov" | "ogv" | "avi") => "agy-video-symbolic",
            Some("pdf") => "agy-file-pdf-symbolic",
            Some("html" | "htm") => "agy-world-symbolic",
            Some("mmd" | "mermaid") => "agy-eye-symbolic",
            Some("csv" | "tsv") => "agy-table-symbolic",
            _ => "agy-file-text-symbolic",
        };
        let item = PreviewItem {
            id: format!("file:{}", path.display()),
            title: folder_display_name(&path),
            subtitle: Some(compact_path(&path)),
            icon_name,
            badge: ext,
            kind: if is_raster_img {
                PreviewObjectKind::Image { path }
            } else {
                PreviewObjectKind::File { path }
            },
        };
        self.register_preview_item_in_active_chat(&item);
        self.preview_pane.open_file_at_line(item, line);
        self.preview_toggle_btn.set_visible(true);
        self.right_split.set_show_sidebar(true);
    }

    fn register_preview_item_in_active_chat(&self, item: &PreviewItem) {
        let active_view = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.chat_views.get(sid).cloned())
        };
        if let Some(view) = active_view {
            view.register_preview_item(item.clone());
        }
    }

    pub(super) fn open_preview_item(&self, item: PreviewItem) {
        self.register_preview_item_in_active_chat(&item);
        self.preview_pane.show_item(item);
        self.preview_toggle_btn.set_visible(true);
        self.right_split.set_show_sidebar(true);
    }

    pub(super) fn sync_active_preview_pane(&self) {
        if let Some(id) = self.preview_sync_timer.borrow_mut().take() {
            id.remove();
        }
        let (active_view, cwd) = {
            let st = self.state.borrow();
            (
                st.active_session_id
                    .as_ref()
                    .and_then(|sid| st.chat_views.get(sid).cloned()),
                st.cwd.clone(),
            )
        };
        match active_view {
            Some(view) => {
                let items = view.preview_items();
                let count = items.len();
                let tip = if count > 0 {
                    i18n::tn("shell.preview_toggle.tooltip_count", count)
                } else {
                    i18n::t("shell.preview_toggle.tooltip_empty").to_string()
                };
                self.preview_toggle_btn.set_tooltip_text(Some(&tip));
                self.preview_toggle_btn.set_visible(true);
                self.preview_pane.set_session_items(&items);
                let session_edited = extract_session_edited_paths(&items, &cwd);
                self.preview_pane.set_session_edited_paths(&session_edited);
            }
            None => {
                self.preview_toggle_btn
                    .set_tooltip_text(Some(i18n::t("shell.preview_toggle.tooltip")));
                self.preview_toggle_btn.set_visible(true);
                self.preview_pane.clear_session_data();
                self.preview_pane.set_session_edited_paths(&[]);
            }
        }
    }

    pub(super) fn handle_uri_activation(&self, uri: &str, session_cwd: Option<&PathBuf>) {
        // Subagent / conversation links (`conversation://<id>`) jump directly to that session
        if let Some(rest) = uri.strip_prefix("conversation://") {
            let conv_id = rest
                .split(['#', '?'])
                .next()
                .unwrap_or(rest)
                .trim_matches('/')
                .to_string();
            if !conv_id.is_empty() {
                let (parent_sid, cwd) = {
                    let st = self.state.borrow();
                    (
                        st.active_session_id.clone().unwrap_or_default(),
                        session_cwd.cloned().unwrap_or_else(|| st.cwd.clone()),
                    )
                };
                self.open_subagent_session(
                    conv_id,
                    parent_sid,
                    i18n::t("shell.window.subagent_fallback").to_string(),
                    cwd,
                );
                return;
            }
        }

        // Local file links (including `#L12-L34` or `:12`) open directly inside the right Preview Pane
        if let Some((path, line)) = resolve_local_file_and_line(uri, session_cwd.map(PathBuf::as_path))
        {
            self.open_local_file_preview_at_line(path, line);
            return;
        }

        if uri.starts_with("file://") {
            let file = gio::File::for_uri(uri);
            gtk::FileLauncher::new(Some(&file)).launch(
                Some(&self.window),
                gio::Cancellable::NONE,
                |_| {},
            );
        } else if uri.contains("://") || uri.starts_with("mailto:") {
            gtk::UriLauncher::new(uri).launch(
                Some(&self.window),
                gio::Cancellable::NONE,
                |_| {},
            );
        }
    }

    pub(super) fn markdown_callbacks(&self, session_cwd: PathBuf) -> MarkdownCallbacks {
        let w_toast = self.downgrade();
        let on_toast: Rc<dyn Fn(&str)> = Rc::new(move |msg| {
            if let Some(w) = w_toast.upgrade() {
                w.show_toast(msg);
            }
        });

        let w_uri = self.downgrade();
        let cwd_for_uri = session_cwd.clone();
        let on_open_uri: Rc<dyn Fn(&str)> = Rc::new(move |uri| {
            if let Some(w) = w_uri.upgrade() {
                w.handle_uri_activation(uri, Some(&cwd_for_uri));
            }
        });

        let w_prev = self.downgrade();
        let on_preview: Rc<dyn Fn(PreviewItem)> = Rc::new(move |item| {
            if let Some(w) = w_prev.upgrade() {
                w.open_preview_item(item);
            }
        });

        MarkdownCallbacks {
            on_toast,
            on_open_uri,
            on_preview: Some(on_preview),
            render_inline_diagram: None,
            session_cwd: Some(session_cwd),
            code_line_numbers: Rc::clone(&self.code_line_numbers),
        }
    }
}

fn extract_session_edited_paths(items: &[PreviewItem], cwd: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut push_path = |raw: &Path| {
        let rel = raw
            .strip_prefix(cwd)
            .unwrap_or(raw)
            .to_string_lossy()
            .trim_start_matches("./")
            .to_string();
        if !rel.is_empty() && seen.insert(rel.clone()) {
            out.push(rel);
        }
    };

    for item in items {
        match &item.kind {
            PreviewObjectKind::Diff { path, .. } => push_path(Path::new(path)),
            PreviewObjectKind::RawDiff {
                rel_path: Some(rel),
                ..
            } => push_path(Path::new(rel)),
            PreviewObjectKind::RawDiff { path, .. } => push_path(path),
            _ => {}
        }
    }
    out
}

fn parse_hash_line_fragment(frag: &str) -> Option<usize> {
    let part = frag.trim().split('-').next()?.trim();
    let digits = part
        .strip_prefix('L')
        .or_else(|| part.strip_prefix('l'))
        .unwrap_or(part);
    let digits_only: String = digits.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits_only.parse::<usize>().ok().filter(|&n| n > 0)
}

fn split_colon_line_suffix(raw: &str) -> Option<(&str, usize)> {
    let (base, tail) = raw.rsplit_once(':')?;
    if base.is_empty() || tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // Check `file:line:col` before `file:line` so column doesn't shadow line number.
    if let Some((file_part, line_str)) = base.rsplit_once(':')
        && !file_part.is_empty()
        && !line_str.is_empty()
        && line_str.chars().all(|c| c.is_ascii_digit())
    {
        return line_str
            .parse::<usize>()
            .ok()
            .filter(|&line| line > 0)
            .map(|line| (file_part, line));
    }
    tail.parse::<usize>()
        .ok()
        .filter(|&line| line > 0)
        .map(|line| (base, line))
}

fn parse_local_file_target(uri: &str) -> Option<(String, Option<usize>, bool)> {
    if let Some(stripped) = uri.strip_prefix("file://") {
        let (path_str, line) = match stripped.split_once('#') {
            Some((clean, frag)) => (clean, parse_hash_line_fragment(frag)),
            None => (stripped, None),
        };
        return Some((path_str.to_string(), line, true));
    }
    if !uri.contains("://") && !uri.starts_with("mailto:") {
        let (path_str, line) = match uri.split_once('#') {
            Some((clean, frag)) => (clean, parse_hash_line_fragment(frag)),
            None => (uri, None),
        };
        return Some((path_str.to_string(), line, false));
    }
    None
}

fn resolve_local_file_and_line(uri: &str, session_cwd: Option<&Path>) -> Option<(PathBuf, Option<usize>)> {
    let (raw_path, line, is_file_uri) = parse_local_file_target(uri)?;
    let resolve_candidate = |p_str: &str| -> Option<PathBuf> {
        let p = PathBuf::from(p_str);
        if p.is_absolute() {
            if p.is_file() {
                return Some(p);
            }
            if is_file_uri {
                let decoded = gio::File::for_uri(&format!("file://{p_str}")).path();
                if let Some(dp) = decoded
                    && dp.is_file()
                {
                    return Some(dp);
                }
            }
            None
        } else {
            session_cwd
                .map(|cwd| cwd.join(&p))
                .filter(|joined| joined.is_file())
        }
    };

    if let Some(existing) = resolve_candidate(&raw_path) {
        return Some((existing, line));
    }
    if line.is_none()
        && let Some((stripped, colon_line)) = split_colon_line_suffix(&raw_path)
        && let Some(existing) = resolve_candidate(stripped)
    {
        return Some((existing, Some(colon_line)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        parse_hash_line_fragment, parse_local_file_target, resolve_local_file_and_line,
        split_colon_line_suffix,
    };

    #[test]
    fn parses_file_uris_and_line_fragments() {
        assert_eq!(
            parse_local_file_target("file:///tmp/main.rs#L42-L50"),
            Some(("/tmp/main.rs".into(), Some(42), true))
        );
        assert_eq!(
            parse_local_file_target("src/lib.rs#l17"),
            Some(("src/lib.rs".into(), Some(17), false))
        );
        assert_eq!(parse_local_file_target("https://example.com"), None);
        assert_eq!(parse_local_file_target("mailto:test@example.com"), None);
        assert_eq!(parse_hash_line_fragment("L0"), None);
        assert_eq!(
            split_colon_line_suffix("src/main.rs:88"),
            Some(("src/main.rs", 88))
        );
        assert_eq!(
            split_colon_line_suffix("src/main.rs:88:12"),
            Some(("src/main.rs", 88))
        );
        assert_eq!(split_colon_line_suffix("src/main.rs:0"), None);
        assert_eq!(split_colon_line_suffix("src/main.rs:0:5"), None);
    }

    #[test]
    fn resolves_local_file_with_colon_and_hash_line() {
        let dir = std::env::temp_dir().join(format!("agy_bridge_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();

        let colon_ref = "sample.rs:12";
        assert_eq!(
            resolve_local_file_and_line(colon_ref, Some(&dir)),
            Some((file.clone(), Some(12)))
        );

        let uri_ref = format!("file://{}#L7-L9", file.display());
        assert_eq!(
            resolve_local_file_and_line(&uri_ref, None),
            Some((file.clone(), Some(7)))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
