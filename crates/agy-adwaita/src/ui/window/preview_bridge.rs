use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gio;
use gtk::prelude::*;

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
            self.show_toast("Некорректный ID сессии субагента");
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
        let (todos, subagents, parent_info, subagent_role) = {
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
                            .unwrap_or_else(|| "Родительский чат".to_string());
                        (pid.clone(), title)
                    });
                    (
                        item.todos.clone(),
                        item.subagents.clone(),
                        parent,
                        item.subagent_role.clone(),
                    )
                }
                None => (Vec::new(), Vec::new(), None, None),
            }
        };

        // Header parent breadcrumb button & subagent role tooltip
        if let Some((_pid, parent_title)) = parent_info {
            self.back_to_parent_label
                .set_label(&truncate_chars(&parent_title, 22));
            self.back_to_parent_btn.set_tooltip_text(Some(&format!(
                "Вернуться в родительский чат «{parent_title}»"
            )));
            self.back_to_parent_btn.set_visible(true);
        } else {
            self.back_to_parent_btn.set_visible(false);
        }
        if let Some(role) = subagent_role {
            self.header_title_label
                .set_tooltip_text(Some(&format!("Сессия субагента · {role}")));
        } else {
            self.header_title_label.set_tooltip_text(None);
        }

        // Right Preview Pane Agent tab
        self.preview_pane.set_agent_state(&todos, &subagents);
        if !todos.is_empty() || !subagents.is_empty() {
            self.preview_toggle_btn.set_visible(true);
        }

        // Sticky collapsible Todo strip above composer
        while let Some(c) = self.todo_strip_list.first_child() {
            self.todo_strip_list.remove(&c);
        }
        if todos.is_empty() {
            self.todo_strip_clamp.set_visible(false);
            self.todo_strip_revealer.set_reveal_child(false);
            self.todo_strip_chevron
                .set_icon_name(Some("pan-end-symbolic"));
            return;
        }

        let total = todos.len();
        let done = todos
            .iter()
            .filter(|t| matches!(t.status, TodoStatus::Done))
            .count();
        let summary = if let Some(curr) = todos
            .iter()
            .find(|t| matches!(t.status, TodoStatus::InProgress))
        {
            format!("Задачи: {done}/{total} · {}", truncate_chars(&curr.title, 64))
        } else if done == total {
            format!("Все задачи выполнены ({done}/{total})")
        } else if let Some(next) = todos
            .iter()
            .find(|t| matches!(t.status, TodoStatus::Pending))
        {
            format!("Задачи: {done}/{total} · {}", truncate_chars(&next.title, 64))
        } else {
            format!("Задачи: {done}/{total}")
        };
        self.todo_strip_label.set_label(&summary);

        for item in &todos {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(7)
                .valign(gtk::Align::Start)
                .build();
            let (marker, css) = match item.status {
                TodoStatus::Done => ("✓", "tool-status-ok"),
                TodoStatus::InProgress => ("●", "todo-status-active"),
                TodoStatus::Failed => ("✕", "tool-status-fail"),
                TodoStatus::Skipped => ("–", "dim-label"),
                TodoStatus::Pending => ("○", "dim-label"),
            };
            row.append(
                &gtk::Label::builder()
                    .label(marker)
                    .css_classes(["caption", css])
                    .build(),
            );
            row.append(
                &gtk::Label::builder()
                    .label(&item.title)
                    .halign(gtk::Align::Start)
                    .xalign(0.0)
                    .hexpand(true)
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
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        let is_img = ext.as_deref().is_some_and(|e| {
            matches!(e, "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp")
        });
        self.open_preview_item(PreviewItem {
            id: format!("file:{}", path.display()),
            title: folder_display_name(&path),
            subtitle: Some(compact_path(&path)),
            icon_name: if is_img {
                "image-x-generic-symbolic"
            } else {
                "text-x-generic-symbolic"
            },
            badge: ext,
            kind: if is_img {
                PreviewObjectKind::Image { path }
            } else {
                PreviewObjectKind::File { path }
            },
        });
    }

    pub(super) fn open_preview_item(&self, item: PreviewItem) {
        let active_view = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.chat_views.get(sid).cloned())
        };
        if let Some(view) = active_view {
            view.register_preview_item(item.clone());
        }
        self.preview_pane.show_item(item);
        self.preview_toggle_btn.set_visible(true);
        self.right_split.set_show_sidebar(true);
    }

    pub(super) fn sync_active_preview_pane(&self) {
        let active_view = {
            let st = self.state.borrow();
            st.active_session_id
                .as_ref()
                .and_then(|sid| st.chat_views.get(sid).cloned())
        };
        match active_view {
            Some(view) => {
                let items = view.preview_items();
                let count = items.len();
                let tip = if count > 0 {
                    format!("Панель предпросмотра · объектов: {count} (Ctrl+Shift+I)")
                } else {
                    "Панель предпросмотра и объектов (Ctrl+Shift+I)".to_string()
                };
                self.preview_toggle_btn.set_tooltip_text(Some(&tip));
                self.preview_toggle_btn.set_visible(true);
                self.preview_pane.set_session_items(&items);
            }
            None => {
                self.preview_toggle_btn.set_tooltip_text(Some(
                    "Рабочая панель: Просмотр, Файлы, Git, Терминал (Ctrl+Shift+I)",
                ));
                self.preview_toggle_btn.set_visible(true);
                self.preview_pane.clear_session_data();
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
                self.open_subagent_session(conv_id, parent_sid, "Субагент".to_string(), cwd);
                return;
            }
        }

        // Local file links open directly inside the right Preview Pane when readable on disk
        let local_path = if let Some(stripped) = uri.strip_prefix("file://") {
            // Strip optional `#L12-L34` line fragments
            let clean = stripped.split('#').next().unwrap_or(stripped);
            Some(PathBuf::from(clean))
        } else if !uri.contains("://") && !uri.starts_with("mailto:") {
            let clean = uri.split('#').next().unwrap_or(uri);
            let p = PathBuf::from(clean);
            if p.is_absolute() {
                Some(p)
            } else {
                session_cwd.map(|cwd| cwd.join(p))
            }
        } else {
            None
        };

        if let Some(path) = local_path
            && path.is_file()
        {
            self.open_local_file_preview(path);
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
        let w_toast = self.clone();
        let on_toast: Rc<dyn Fn(&str)> = Rc::new(move |msg| w_toast.show_toast(msg));

        let w_uri = self.clone();
        let cwd_for_uri = session_cwd.clone();
        let on_open_uri: Rc<dyn Fn(&str)> =
            Rc::new(move |uri| w_uri.handle_uri_activation(uri, Some(&cwd_for_uri)));

        let w_prev = self.clone();
        let on_preview: Rc<dyn Fn(PreviewItem)> =
            Rc::new(move |item| w_prev.open_preview_item(item));

        MarkdownCallbacks {
            on_toast,
            on_open_uri,
            on_preview: Some(on_preview),
            session_cwd: Some(session_cwd),
            code_line_numbers: Rc::clone(&self.code_line_numbers),
        }
    }
}
