use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::util::{app_config_dir, normalize_dir_path, write_json_atomic};

/// Single saved workspace/project folder shown in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    pub path: PathBuf,
    #[serde(default)]
    pub collapsed: bool,
}

/// Persistent multi-project store saved atomically to `~/.config/agy-adwaita/workspaces.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceStore {
    #[serde(default)]
    pub active_workspace: Option<PathBuf>,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceEntry>,
    #[serde(default)]
    pub hidden_sessions: Vec<String>,
    #[serde(default)]
    pub pinned_sessions: Vec<String>,
    #[serde(default)]
    pub custom_titles: HashMap<String, String>,
    #[serde(skip)]
    storage_path: Option<PathBuf>,
}

impl WorkspaceStore {
    pub fn store_path() -> Option<PathBuf> {
        app_config_dir().map(|dir| dir.join("workspaces.json"))
    }

    pub fn load(initial_cwd: &Path, explicit_cwd: bool) -> Self {
        let storage_path = Self::store_path();
        let mut store = storage_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default();
        store.storage_path = storage_path;

        // Normalize and deduplicate existing entries while keeping only existing dirs
        let mut seen = Vec::<PathBuf>::new();
        store.workspaces.retain(|entry| {
            let norm = normalize_dir_path(&entry.path);
            if !norm.is_dir() || seen.iter().any(|p| p == &norm) {
                return false;
            }
            seen.push(norm);
            true
        });
        for entry in &mut store.workspaces {
            entry.path = normalize_dir_path(&entry.path);
        }

        let norm_initial = normalize_dir_path(initial_cwd);
        let is_home_dir = std::env::var("HOME")
            .ok()
            .map(|h| normalize_dir_path(&PathBuf::from(h)) == norm_initial)
            .unwrap_or(false);
        let should_register_initial = norm_initial.is_dir()
            && !store.workspaces.iter().any(|w| w.path == norm_initial)
            && (explicit_cwd || store.workspaces.is_empty() || !is_home_dir);
        if should_register_initial {
            store.workspaces.push(WorkspaceEntry {
                path: norm_initial.clone(),
                collapsed: false,
            });
        }

        if explicit_cwd && norm_initial.is_dir() {
            store.active_workspace = Some(norm_initial);
        } else {
            let valid_active = store
                .active_workspace
                .as_deref()
                .map(normalize_dir_path)
                .filter(|p| store.workspaces.iter().any(|w| w.path == *p));
            store.active_workspace = valid_active.or_else(|| {
                if store.workspaces.iter().any(|w| w.path == norm_initial) {
                    Some(norm_initial)
                } else {
                    store.workspaces.first().map(|w| w.path.clone())
                }
            });
        }

        store.save_logged("load");
        store
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };
        write_json_atomic(path, self)
    }

    pub(crate) fn snapshot_for_persist(&self) -> Option<(PathBuf, Vec<u8>)> {
        let path = self.storage_path.as_ref()?.clone();
        let bytes = serde_json::to_vec_pretty(self).ok()?;
        Some((path, bytes))
    }

    fn save_logged(&self, context: &str) {
        if let Err(err) = self.save() {
            tracing::warn!(
                error = %err,
                context,
                path = ?self.storage_path,
                "Failed to save workspaces.json"
            );
        }
    }

    fn save_logged_err(&self, context: &str) -> Option<String> {
        match self.save() {
            Ok(()) => None,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    context,
                    path = ?self.storage_path,
                    "Failed to save workspaces.json"
                );
                Some(err.to_string())
            }
        }
    }

    pub fn active_path(&self, fallback: &Path) -> PathBuf {
        self.active_workspace
            .clone()
            .or_else(|| self.workspaces.first().map(|w| w.path.clone()))
            .unwrap_or_else(|| normalize_dir_path(fallback))
    }

    /// Adds `path` if not already present and selects it as active in memory (without disk I/O).
    pub(crate) fn add_or_select_in_memory(&mut self, path: PathBuf) -> (PathBuf, bool) {
        let norm = normalize_dir_path(&path);
        let added = if !self.workspaces.iter().any(|w| w.path == norm) {
            self.workspaces.push(WorkspaceEntry {
                path: norm.clone(),
                collapsed: false,
            });
            true
        } else {
            false
        };
        self.active_workspace = Some(norm.clone());
        (norm, added)
    }

    /// Adds `path` if not already present, selects it as active, and persists to disk.
    /// Returns `(normalized_path, was_newly_added)`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn add_or_select(&mut self, path: PathBuf) -> (PathBuf, bool) {
        let (norm, added, _) = self.add_or_select_logged(path);
        (norm, added)
    }

    /// Like `add_or_select`, also returning a user-displayable error message if persistence fails.
    pub(crate) fn add_or_select_logged(&mut self, path: PathBuf) -> (PathBuf, bool, Option<String>) {
        let (norm, added) = self.add_or_select_in_memory(path);
        let save_err = self.save_logged_err("add_or_select");
        (norm, added, save_err)
    }

    /// Removes `path` from the workspace list in memory (without disk I/O).
    pub(crate) fn remove_in_memory(&mut self, path: &Path) -> Option<PathBuf> {
        let norm = normalize_dir_path(path);
        self.workspaces.retain(|w| w.path != norm);
        if self.active_workspace.as_deref() == Some(norm.as_path()) {
            self.active_workspace = self.workspaces.first().map(|w| w.path.clone());
        }
        self.active_workspace.clone()
    }

    /// Removes `path` from the saved list (keeping at least one if another exists).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn remove(&mut self, path: &Path) -> Option<PathBuf> {
        let (next, _) = self.remove_logged(path);
        next
    }

    /// Like `remove`, also returning a user-displayable error message if persistence fails.
    pub(crate) fn remove_logged(&mut self, path: &Path) -> (Option<PathBuf>, Option<String>) {
        let next = self.remove_in_memory(path);
        let save_err = self.save_logged_err("remove");
        (next, save_err)
    }

    pub(crate) fn set_collapsed_in_memory(&mut self, path: &Path, collapsed: bool) -> bool {
        let norm = normalize_dir_path(path);
        if let Some(entry) = self.workspaces.iter_mut().find(|w| w.path == norm) {
            if entry.collapsed == collapsed {
                return false;
            }
            entry.collapsed = collapsed;
            return true;
        }
        false
    }

    #[allow(dead_code)]
    pub fn set_collapsed(&mut self, path: &Path, collapsed: bool) {
        if self.set_collapsed_in_memory(path, collapsed) {
            self.save_logged("set_collapsed");
        }
    }

    pub fn contains(&self, path: &Path) -> bool {
        let norm = normalize_dir_path(path);
        self.workspaces.iter().any(|w| w.path == norm)
    }

    pub fn is_session_hidden(&self, session_id: &str) -> bool {
        self.hidden_sessions.iter().any(|id| id == session_id)
    }

    pub(crate) fn hide_session_in_memory(&mut self, session_id: &str) -> bool {
        if self.is_session_hidden(session_id) {
            return false;
        }
        self.hidden_sessions.push(session_id.to_string());
        if self.hidden_sessions.len() > 256 {
            let overflow = self.hidden_sessions.len() - 256;
            self.hidden_sessions.drain(0..overflow);
        }
        true
    }

    #[allow(dead_code)]
    pub fn hide_session(&mut self, session_id: &str) {
        if self.hide_session_in_memory(session_id) {
            self.save_logged("hide_session");
        }
    }

    pub(crate) fn clear_hidden_sessions_in_memory(&mut self) -> usize {
        let count = self.hidden_sessions.len();
        self.hidden_sessions.clear();
        count
    }

    #[allow(dead_code)]
    pub fn clear_hidden_sessions(&mut self) -> usize {
        let count = self.clear_hidden_sessions_in_memory();
        self.save_logged("clear_hidden_sessions");
        count
    }

    pub fn is_session_pinned(&self, session_id: &str) -> bool {
        self.pinned_sessions.iter().any(|id| id == session_id)
    }

    pub(crate) fn toggle_pin_session_in_memory(&mut self, session_id: &str) -> bool {
        if let Some(pos) = self.pinned_sessions.iter().position(|id| id == session_id) {
            self.pinned_sessions.remove(pos);
            false
        } else {
            self.pinned_sessions.push(session_id.to_string());
            true
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn toggle_pin_session(&mut self, session_id: &str) -> bool {
        let pinned = self.toggle_pin_session_in_memory(session_id);
        self.save_logged("toggle_pin_session");
        pinned
    }

    pub fn custom_title(&self, session_id: &str) -> Option<&str> {
        self.custom_titles.get(session_id).map(String::as_str)
    }

    pub(crate) fn set_custom_title_in_memory(&mut self, session_id: &str, title: String) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            self.custom_titles.remove(session_id);
        } else {
            self.custom_titles
                .insert(session_id.to_string(), trimmed.to_string());
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_custom_title(&mut self, session_id: &str, title: String) {
        self.set_custom_title_in_memory(session_id, title);
        self.save_logged("set_custom_title");
    }
}

/// Finds the best matching workspace for `session_cwd` (exact match first, then deepest parent dir).
/// Never treats `$HOME` itself as a wildcard prefix for unrelated subdirectories.
pub fn match_workspace_for_cwd<'a>(
    session_cwd: &Path,
    workspaces: impl IntoIterator<Item = &'a PathBuf>,
) -> Option<PathBuf> {
    let norm = normalize_dir_path(session_cwd);
    let home_dir = std::env::var("HOME")
        .ok()
        .map(|h| normalize_dir_path(&PathBuf::from(h)));
    let mut best: Option<PathBuf> = None;
    let mut best_len = 0usize;
    for ws in workspaces {
        if norm == *ws {
            return Some(ws.clone());
        }
        if home_dir.as_deref() == Some(ws.as_path()) {
            continue;
        }
        if norm.starts_with(ws) {
            let len = ws.as_os_str().len();
            if len > best_len {
                best_len = len;
                best = Some(ws.clone());
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{WorkspaceEntry, WorkspaceStore, match_workspace_for_cwd};

    #[test]
    fn workspace_store_preserves_old_projects_and_deduplicates() {
        let mut store = WorkspaceStore {
            active_workspace: Some(PathBuf::from("/tmp/proj-a")),
            workspaces: vec![WorkspaceEntry {
                path: PathBuf::from("/tmp/proj-a"),
                collapsed: false,
            }],
            hidden_sessions: Vec::new(),
            pinned_sessions: Vec::new(),
            custom_titles: Default::default(),
            storage_path: None,
        };

        // Adding proj-b preserves proj-a in history
        let (_, added_b) = store.add_or_select(PathBuf::from("/tmp/proj-b"));
        assert!(added_b);
        assert_eq!(store.workspaces.len(), 2);
        assert_eq!(store.active_workspace, Some(PathBuf::from("/tmp/proj-b")));

        // Selecting proj-a again does not duplicate it
        let (_, added_a_again) = store.add_or_select(PathBuf::from("/tmp/proj-a"));
        assert!(!added_a_again);
        assert_eq!(store.workspaces.len(), 2);
        assert_eq!(store.active_workspace, Some(PathBuf::from("/tmp/proj-a")));

        // Removing active proj-a switches cleanly to proj-b
        let next = store.remove(PathBuf::from("/tmp/proj-a").as_path());
        assert_eq!(next, Some(PathBuf::from("/tmp/proj-b")));
        assert_eq!(store.workspaces.len(), 1);
    }

    #[test]
    fn matches_deepest_workspace_prefix() {
        let ws = vec![PathBuf::from("/work"), PathBuf::from("/work/agy-adwaita")];
        assert_eq!(
            match_workspace_for_cwd(&PathBuf::from("/work/agy-adwaita/crates/agy-acp"), &ws),
            Some(PathBuf::from("/work/agy-adwaita"))
        );
        assert_eq!(
            match_workspace_for_cwd(&PathBuf::from("/other/repo"), &ws),
            None
        );

        let cyr_ws = vec![
            PathBuf::from("/work/Проекты/agy-adwaita"),
            PathBuf::from("/work/Проекты/telegram-adwaita"),
        ];
        assert_eq!(
            match_workspace_for_cwd(
                &PathBuf::from("/work/%D0%9F%D1%80%D0%BE%D0%B5%D0%BA%D1%82%D1%8B/telegram-adwaita"),
                &cyr_ws,
            ),
            Some(PathBuf::from("/work/Проекты/telegram-adwaita"))
        );
    }

    #[test]
    fn workspace_store_pin_and_custom_title_roundtrip() {
        let mut store = WorkspaceStore::default();
        assert!(!store.is_session_pinned("s1"));
        assert!(store.toggle_pin_session("s1"));
        assert!(store.is_session_pinned("s1"));
        assert!(!store.toggle_pin_session("s1"));
        assert!(!store.is_session_pinned("s1"));

        store.set_custom_title("s1", "  Мой важный чат  ".to_string());
        assert_eq!(store.custom_title("s1"), Some("Мой важный чат"));
        store.set_custom_title("s1", "   ".to_string());
        assert_eq!(store.custom_title("s1"), None);
    }

    #[test]
    fn save_logged_handles_unwritable_storage_path_without_panicking() {
        let store = WorkspaceStore {
            storage_path: Some(PathBuf::from("/proc/nonexistent-agy-test/workspaces.json")),
            ..Default::default()
        };
        assert!(store.save().is_err());
        store.save_logged("unit-test");
        assert!(store.save_logged_err("unit-test").is_some());
    }
}
