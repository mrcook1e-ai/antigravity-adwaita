use crate::state::PreviewItem;

/// State of a single open tab inside `Просмотр`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTabEntry {
    pub id: String,
    pub item: PreviewItem,
    pub dirty: bool,
}

/// Outcome of requesting to open or focus a `PreviewItem` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenTabOutcome {
    /// A brand-new tab was appended at `index` and focused.
    Opened { index: usize },
    /// An existing tab at `index` was focused without replacing its content widget
    /// (either identical content or dirty unsaved edits).
    FocusedUnchanged { index: usize },
    /// An existing clean tab at `index` had updated content and should re-render in place.
    FocusedAndUpdated { index: usize },
}

/// Result of closing a tab from `PreviewTabState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseTabOutcome {
    pub closed: PreviewTabEntry,
    pub closed_index: usize,
    pub next_active_id: Option<String>,
}

/// Formats a tab title with the unsaved-edits `•` marker when dirty.
pub fn format_tab_title(title: &str, dirty: bool) -> String {
    if dirty {
        format!("• {title}")
    } else {
        title.to_string()
    }
}

/// Pure, GTK-independent state machine for multi-tab management inside `Просмотр`.
#[derive(Debug, Clone, Default)]
pub struct PreviewTabState {
    tabs: Vec<PreviewTabEntry>,
    active_id: Option<String>,
}

impl PreviewTabState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_id(&self) -> Option<&str> {
        self.active_id.as_deref()
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn get(&self, id: &str) -> Option<&PreviewTabEntry> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn open_or_focus(&mut self, item: PreviewItem) -> OpenTabOutcome {
        if let Some(index) = self.index_of(&item.id) {
            self.active_id = Some(item.id.clone());
            let entry = &mut self.tabs[index];
            if !entry.dirty && entry.item != item {
                entry.item = item;
                OpenTabOutcome::FocusedAndUpdated { index }
            } else {
                OpenTabOutcome::FocusedUnchanged { index }
            }
        } else {
            let index = self.tabs.len();
            let id = item.id.clone();
            self.tabs.push(PreviewTabEntry {
                id: id.clone(),
                item,
                dirty: false,
            });
            self.active_id = Some(id);
            OpenTabOutcome::Opened { index }
        }
    }

    /// Updates an already-open, clean tab when background session objects refresh.
    /// Never opens new tabs or overwrites dirty unsaved buffers.
    pub fn sync_existing_item(&mut self, item: &PreviewItem) -> Option<usize> {
        let index = self.index_of(&item.id)?;
        let entry = &mut self.tabs[index];
        if entry.dirty || entry.item == *item {
            return None;
        }
        entry.item = item.clone();
        Some(index)
    }

    pub fn select_id(&mut self, id: &str) -> bool {
        if self.index_of(id).is_some() {
            self.active_id = Some(id.to_string());
            true
        } else {
            false
        }
    }

    /// Updates dirty state for tab `id`; returns the newly formatted title if state changed.
    pub fn set_dirty(&mut self, id: &str, dirty: bool) -> Option<String> {
        let entry = self.tabs.iter_mut().find(|t| t.id == id)?;
        if entry.dirty == dirty {
            return None;
        }
        entry.dirty = dirty;
        Some(format_tab_title(&entry.item.title, dirty))
    }

    pub fn is_dirty(&self, id: &str) -> bool {
        self.get(id).is_some_and(|t| t.dirty)
    }

    pub fn has_dirty_tabs(&self) -> bool {
        self.tabs.iter().any(|t| t.dirty)
    }

    pub fn dirty_tab_ids(&self) -> Vec<String> {
        self.tabs
            .iter()
            .filter(|t| t.dirty)
            .map(|t| t.id.clone())
            .collect()
    }

    /// Reorders a tab to `new_index` (matching drag-and-drop in `adw::TabBar`).
    pub fn reorder(&mut self, id: &str, new_index: usize) -> bool {
        let Some(old_index) = self.index_of(id) else {
            return false;
        };
        let target = new_index.min(self.tabs.len().saturating_sub(1));
        if old_index == target {
            return false;
        }
        let entry = self.tabs.remove(old_index);
        self.tabs.insert(target, entry);
        true
    }

    pub fn close_id(&mut self, id: &str) -> Option<CloseTabOutcome> {
        let closed_index = self.index_of(id)?;
        let closed = self.tabs.remove(closed_index);
        if self.active_id.as_deref() == Some(id) {
            self.active_id = if closed_index < self.tabs.len() {
                Some(self.tabs[closed_index].id.clone())
            } else if closed_index > 0 {
                Some(self.tabs[closed_index - 1].id.clone())
            } else {
                None
            };
        }
        Some(CloseTabOutcome {
            closed,
            closed_index,
            next_active_id: self.active_id.clone(),
        })
    }

    pub fn other_tab_ids(&self, keep_id: &str) -> Vec<String> {
        self.tabs
            .iter()
            .filter(|t| t.id != keep_id)
            .map(|t| t.id.clone())
            .collect()
    }

    pub fn all_tab_ids(&self) -> Vec<String> {
        self.tabs.iter().map(|t| t.id.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::PreviewObjectKind;

    fn code_item(id: &str, title: &str, code: &str) -> PreviewItem {
        PreviewItem {
            id: id.to_string(),
            title: title.to_string(),
            subtitle: None,
            icon_name: "text-x-generic-symbolic",
            badge: Some("rs".to_string()),
            kind: PreviewObjectKind::Code {
                lang: "rust".to_string(),
                code: code.to_string(),
            },
        }
    }

    #[test]
    fn opens_focuses_updates_and_preserves_dirty_tabs() {
        let mut st = PreviewTabState::new();
        assert!(st.is_empty());

        let a = code_item("file:a.rs", "a.rs", "fn a() {}");
        let b = code_item("file:b.rs", "b.rs", "fn b() {}");

        assert_eq!(st.open_or_focus(a.clone()), OpenTabOutcome::Opened { index: 0 });
        assert_eq!(st.active_id(), Some("file:a.rs"));
        assert_eq!(st.open_or_focus(b.clone()), OpenTabOutcome::Opened { index: 1 });
        assert_eq!(st.active_id(), Some("file:b.rs"));
        assert_eq!(st.len(), 2);

        // Focusing identical item does not trigger rebuild
        assert_eq!(
            st.open_or_focus(a.clone()),
            OpenTabOutcome::FocusedUnchanged { index: 0 }
        );
        assert_eq!(st.active_id(), Some("file:a.rs"));

        // Focusing updated clean item refreshes in place
        let a_v2 = code_item("file:a.rs", "a.rs", "fn a() { println!(\"v2\"); }");
        assert_eq!(
            st.open_or_focus(a_v2.clone()),
            OpenTabOutcome::FocusedAndUpdated { index: 0 }
        );
        assert_eq!(st.get("file:a.rs").unwrap().item, a_v2);

        // Marking dirty protects unsaved edits from being overwritten
        assert_eq!(st.set_dirty("file:a.rs", true).as_deref(), Some("• a.rs"));
        assert_eq!(st.set_dirty("file:a.rs", true), None);
        let a_v3 = code_item("file:a.rs", "a.rs", "fn a() { /* disk */ }");
        assert_eq!(
            st.open_or_focus(a_v3.clone()),
            OpenTabOutcome::FocusedUnchanged { index: 0 }
        );
        assert_eq!(st.sync_existing_item(&a_v3), None);
        assert_eq!(st.get("file:a.rs").unwrap().item, a_v2);

        // Clearing dirty restores plain title
        assert_eq!(st.set_dirty("file:a.rs", false).as_deref(), Some("a.rs"));
        assert_eq!(st.sync_existing_item(&a_v3), Some(0));
        assert_eq!(st.get("file:a.rs").unwrap().item, a_v3);
    }

    #[test]
    fn closes_tabs_selects_neighbor_and_supports_reorder_and_close_others() {
        let mut st = PreviewTabState::new();
        st.open_or_focus(code_item("t1", "one.rs", "1"));
        st.open_or_focus(code_item("t2", "two.rs", "2"));
        st.open_or_focus(code_item("t3", "three.rs", "3"));

        // Drag t3 to index 0 -> [t3, t1, t2]
        assert!(st.reorder("t3", 0));
        assert_eq!(st.all_tab_ids(), vec!["t3", "t1", "t2"]);
        assert_eq!(st.other_tab_ids("t1"), vec!["t3", "t2"]);

        // Select middle tab t1 and close it -> selects right neighbor t2
        assert!(st.select_id("t1"));
        let res = st.close_id("t1").unwrap();
        assert_eq!(res.closed.id, "t1");
        assert_eq!(res.closed_index, 1);
        assert_eq!(res.next_active_id.as_deref(), Some("t2"));

        // Close rightmost active tab t2 -> selects left neighbor t3
        let res2 = st.close_id("t2").unwrap();
        assert_eq!(res2.next_active_id.as_deref(), Some("t3"));

        // Close last tab -> empty
        let res3 = st.close_id("t3").unwrap();
        assert_eq!(res3.next_active_id, None);
        assert!(st.is_empty());
    }

    #[test]
    fn tracks_dirty_queries_across_tabs_and_closes() {
        let mut st = PreviewTabState::new();
        st.open_or_focus(code_item("t1", "one.rs", "1"));
        st.open_or_focus(code_item("t2", "two.rs", "2"));
        st.open_or_focus(code_item("t3", "three.rs", "3"));

        assert!(!st.has_dirty_tabs());
        assert!(!st.is_dirty("t1"));
        assert!(!st.is_dirty("missing"));
        assert!(st.dirty_tab_ids().is_empty());

        assert_eq!(st.set_dirty("t1", true).as_deref(), Some("• one.rs"));
        assert_eq!(st.set_dirty("t3", true).as_deref(), Some("• three.rs"));
        assert!(st.has_dirty_tabs());
        assert!(st.is_dirty("t1"));
        assert!(!st.is_dirty("t2"));
        assert!(st.is_dirty("t3"));
        assert_eq!(st.dirty_tab_ids(), vec!["t1", "t3"]);

        assert_eq!(st.set_dirty("t1", false).as_deref(), Some("one.rs"));
        assert!(!st.is_dirty("t1"));
        assert!(st.has_dirty_tabs());
        assert_eq!(st.dirty_tab_ids(), vec!["t3"]);

        st.close_id("t3");
        assert!(!st.has_dirty_tabs());
        assert!(st.dirty_tab_ids().is_empty());
    }
}
