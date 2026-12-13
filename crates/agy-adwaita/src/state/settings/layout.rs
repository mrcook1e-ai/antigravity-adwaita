use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::i18n;

/// Modular sections available inside the right auxiliary workspace sidebar.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum RightModuleId {
    #[default]
    Preview,
    Files,
    Objects,
    Git,
    Agent,
    Terminal,
}

impl RightModuleId {
    pub const ALL: [Self; 6] = [
        Self::Preview,
        Self::Files,
        Self::Git,
        Self::Agent,
        Self::Objects,
        Self::Terminal,
    ];

    /// Primary workspace tabs shown in the top switcher bar (Terminal lives in its own drawer).
    pub const PRIMARY: [Self; 5] = [
        Self::Preview,
        Self::Files,
        Self::Git,
        Self::Agent,
        Self::Objects,
    ];

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Terminal)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Preview => i18n::t("common.module.preview"),
            Self::Files => i18n::t("common.module.files"),
            Self::Objects => i18n::t("common.module.objects"),
            Self::Git => i18n::t("common.module.git"),
            Self::Agent => i18n::t("common.module.agent"),
            Self::Terminal => i18n::t("common.module.terminal"),
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Preview => "agy-preview-symbolic",
            Self::Files => "agy-files-symbolic",
            Self::Objects => "agy-objects-symbolic",
            Self::Git => "agy-git-branch-symbolic",
            Self::Agent => "agy-subagent-symbolic",
            Self::Terminal => "agy-terminal-symbolic",
        }
    }
}

/// Top-level layout mode for the right workspace sidebar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightPaneMode {
    /// IDE workspace: single focused primary module on top + independent Terminal drawer at bottom.
    #[default]
    Workspace,
    /// Multi-panel vertical stack with collapsible cards and draggable `gtk::Paned` splitters.
    Stacked,
}

/// Persisted layout configuration for the right workspace sidebar (`PreviewPane`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RightPaneLayout {
    #[serde(default)]
    pub mode: RightPaneMode,
    #[serde(default)]
    pub active_module: RightModuleId,
    #[serde(default)]
    pub terminal_drawer_open: bool,
    /// Saved vertical `gtk::Paned` position (height of primary zone above Terminal drawer).
    #[serde(default)]
    pub terminal_drawer_position: Option<i32>,
    #[serde(default = "default_module_order")]
    pub module_order: Vec<RightModuleId>,
    #[serde(default)]
    pub hidden_modules: Vec<RightModuleId>,
    #[serde(default = "default_collapsed_modules")]
    pub collapsed_modules: Vec<RightModuleId>,
    #[serde(default = "default_width_fraction")]
    pub width_fraction_x1000: u16,
    /// Saved vertical `gtk::Paned` positions (pixels) in `Stacked` mode, keyed by the top module.
    #[serde(default)]
    pub paned_positions: BTreeMap<RightModuleId, i32>,
}

fn default_module_order() -> Vec<RightModuleId> {
    RightModuleId::ALL.to_vec()
}

fn default_collapsed_modules() -> Vec<RightModuleId> {
    vec![
        RightModuleId::Files,
        RightModuleId::Git,
        RightModuleId::Objects,
        RightModuleId::Terminal,
    ]
}

fn default_width_fraction() -> u16 {
    380
}

impl Default for RightPaneLayout {
    fn default() -> Self {
        Self {
            mode: RightPaneMode::Workspace,
            active_module: RightModuleId::Preview,
            terminal_drawer_open: false,
            terminal_drawer_position: None,
            module_order: default_module_order(),
            hidden_modules: Vec::new(),
            collapsed_modules: default_collapsed_modules(),
            width_fraction_x1000: default_width_fraction(),
            paned_positions: BTreeMap::new(),
        }
    }
}

impl RightPaneLayout {
    pub const PANED_MIN_POSITION: i32 = 80;
    pub const PANED_MAX_POSITION: i32 = 2400;
    pub const TERMINAL_MIN_HEIGHT: i32 = 140;

    pub fn is_stacked(&self) -> bool {
        self.mode == RightPaneMode::Stacked
    }

    /// Ensures `module_order` contains every module exactly once, clamps persisted geometry,
    /// and keeps at least one primary module visible.
    pub fn normalized(&self) -> Self {
        let mut order = Vec::with_capacity(RightModuleId::ALL.len());
        for m in &self.module_order {
            if !order.contains(m) {
                order.push(*m);
            }
        }
        for m in RightModuleId::ALL {
            if !order.contains(&m) {
                order.push(m);
            }
        }

        let mut hidden = self.hidden_modules.clone();
        let has_visible_primary = order
            .iter()
            .any(|m| !m.is_terminal() && !hidden.contains(m));
        if !has_visible_primary {
            hidden.retain(|m| *m != RightModuleId::Preview);
        }

        let paned_positions = self
            .paned_positions
            .iter()
            .filter_map(|(&id, &pos)| {
                (pos > 0).then_some((
                    id,
                    pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION),
                ))
            })
            .collect();

        let terminal_drawer_position = self
            .terminal_drawer_position
            .filter(|&pos| pos > 0)
            .map(|pos| pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION));

        let mut out = Self {
            mode: self.mode,
            active_module: self.active_module,
            terminal_drawer_open: self.terminal_drawer_open,
            terminal_drawer_position,
            module_order: order,
            hidden_modules: hidden,
            collapsed_modules: self.collapsed_modules.clone(),
            width_fraction_x1000: self.width_fraction_x1000.clamp(200, 720),
            paned_positions,
        };
        out.active_module = out.resolved_primary_module();
        out
    }

    /// Visible non-terminal modules in configured order.
    pub fn visible_primary_modules(&self) -> Vec<RightModuleId> {
        let vis: Vec<RightModuleId> = self
            .module_order
            .iter()
            .copied()
            .filter(|m| !m.is_terminal() && !self.hidden_modules.contains(m))
            .collect();
        if vis.is_empty() {
            vec![RightModuleId::Preview]
        } else {
            vis
        }
    }

    /// Resolves the active primary module (never `Terminal`, always visible).
    pub fn resolved_primary_module(&self) -> RightModuleId {
        let visible = self.visible_primary_modules();
        if !self.active_module.is_terminal() && visible.contains(&self.active_module) {
            self.active_module
        } else {
            visible[0]
        }
    }

    pub fn paned_position(&self, id: RightModuleId) -> Option<i32> {
        self.paned_positions
            .get(&id)
            .copied()
            .filter(|&pos| pos > 0)
            .map(|pos| pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION))
    }

    /// Updates a `Stacked`-mode splitter position in pixels; returns `true` if changed.
    pub fn set_paned_position(&mut self, id: RightModuleId, pos: i32) -> bool {
        if pos <= 0 {
            return false;
        }
        let clamped = pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION);
        match self.paned_positions.get(&id).copied() {
            Some(prev) if prev == clamped => false,
            _ => {
                self.paned_positions.insert(id, clamped);
                true
            }
        }
    }

    /// Updates the `Workspace`-mode Primary ↔ Terminal splitter position; returns `true` if changed.
    pub fn set_terminal_drawer_position(&mut self, pos: i32) -> bool {
        if pos <= 0 {
            return false;
        }
        let clamped = pos.clamp(Self::PANED_MIN_POSITION, Self::PANED_MAX_POSITION);
        if self.terminal_drawer_position == Some(clamped) {
            return false;
        }
        self.terminal_drawer_position = Some(clamped);
        true
    }

    /// Computes the vertical split position for Primary ↔ Terminal Drawer given `total_height`.
    pub fn resolved_terminal_split(&self, total_height: i32) -> i32 {
        let min_top = Self::PANED_MIN_POSITION.max(120);
        let max_top = (total_height - Self::TERMINAL_MIN_HEIGHT).max(min_top);
        let raw = self
            .terminal_drawer_position
            .unwrap_or_else(|| ((total_height as f64) * 0.64).round() as i32);
        raw.clamp(min_top, max_top)
    }

    /// For each splitter between `entries[i]` and `entries[i+1..]` (in top-to-bottom order),
    /// returns `Some(entries[i].0)` iff the splitter separates two expanded regions (top is
    /// expanded AND at least one module below is expanded), otherwise `None`.
    pub fn active_paned_splitter_keys(
        entries: &[(RightModuleId, bool)],
    ) -> Vec<Option<RightModuleId>> {
        if entries.len() < 2 {
            return Vec::new();
        }
        let mut keys = Vec::with_capacity(entries.len() - 1);
        for i in 0..entries.len() - 1 {
            let (top_id, top_collapsed) = entries[i];
            let has_expanded_below = entries[i + 1..].iter().any(|&(_, collapsed)| !collapsed);
            if !top_collapsed && has_expanded_below {
                keys.push(Some(top_id));
            } else {
                keys.push(None);
            }
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{RightModuleId, RightPaneLayout, RightPaneMode};

    #[test]
    fn right_pane_layout_normalizes_and_deserializes() {
        let mut raw_paned = BTreeMap::new();
        raw_paned.insert(RightModuleId::Preview, 340);
        raw_paned.insert(RightModuleId::Git, 20);
        raw_paned.insert(RightModuleId::Agent, 9999);
        raw_paned.insert(RightModuleId::Terminal, -5);

        let raw = RightPaneLayout {
            mode: RightPaneMode::Stacked,
            active_module: RightModuleId::Terminal,
            terminal_drawer_open: true,
            terminal_drawer_position: Some(12),
            module_order: vec![RightModuleId::Git, RightModuleId::Git, RightModuleId::Terminal],
            hidden_modules: vec![RightModuleId::Objects],
            collapsed_modules: vec![RightModuleId::Terminal],
            width_fraction_x1000: 999,
            paned_positions: raw_paned,
        };
        let norm = raw.normalized();
        // Deduplicated and filled with remaining modules; Terminal cannot be active primary
        assert_eq!(norm.mode, RightPaneMode::Stacked);
        assert_eq!(norm.active_module, RightModuleId::Git);
        assert!(norm.terminal_drawer_open);
        assert_eq!(
            norm.terminal_drawer_position,
            Some(RightPaneLayout::PANED_MIN_POSITION)
        );
        assert_eq!(norm.module_order.len(), RightModuleId::ALL.len());
        assert!(norm.module_order.contains(&RightModuleId::Files));
        assert_eq!(norm.module_order[0], RightModuleId::Git);
        assert_eq!(norm.module_order[1], RightModuleId::Terminal);
        assert_eq!(norm.hidden_modules, vec![RightModuleId::Objects]);
        assert_eq!(norm.collapsed_modules, vec![RightModuleId::Terminal]);
        assert_eq!(norm.width_fraction_x1000, 720);
        assert_eq!(norm.paned_position(RightModuleId::Preview), Some(340));
        assert_eq!(
            norm.paned_position(RightModuleId::Git),
            Some(RightPaneLayout::PANED_MIN_POSITION)
        );
        assert_eq!(
            norm.paned_position(RightModuleId::Agent),
            Some(RightPaneLayout::PANED_MAX_POSITION)
        );
        assert_eq!(norm.paned_position(RightModuleId::Terminal), None);

        // Hiding every primary module restores Preview automatically
        let all_hidden = RightPaneLayout {
            hidden_modules: RightModuleId::PRIMARY.to_vec(),
            ..Default::default()
        }
        .normalized();
        assert_eq!(all_hidden.visible_primary_modules(), vec![RightModuleId::Preview]);
        assert_eq!(all_hidden.active_module, RightModuleId::Preview);

        // Legacy v0.1 JSON with `"stacked_mode":true` upgrades smoothly to clean Workspace mode
        let legacy: RightPaneLayout =
            serde_json::from_str(r#"{"stacked_mode":true,"width_fraction_x1000":420}"#).unwrap();
        assert_eq!(legacy.mode, RightPaneMode::Workspace);
        assert!(!legacy.terminal_drawer_open);
        assert!(legacy.paned_positions.is_empty());
        assert_eq!(legacy.width_fraction_x1000, 420);

        // Default and saved terminal drawer splits respect container bounds
        assert_eq!(legacy.resolved_terminal_split(800), 512);
        let mut updated = legacy.normalized();
        assert!(updated.set_terminal_drawer_position(460));
        assert!(!updated.set_terminal_drawer_position(460));
        assert!(!updated.set_terminal_drawer_position(0));
        assert_eq!(updated.resolved_terminal_split(800), 460);
        assert_eq!(updated.resolved_terminal_split(400), 260); // 400 - TERMINAL_MIN_HEIGHT(140)

        // Round-trip preserves persisted paned & terminal drawer positions
        assert!(updated.set_paned_position(RightModuleId::Preview, 310));
        assert!(!updated.set_paned_position(RightModuleId::Preview, 310));
        assert!(!updated.set_paned_position(RightModuleId::Git, 0));
        let json = serde_json::to_string(&updated).unwrap();
        let back: RightPaneLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(back.paned_position(RightModuleId::Preview), Some(310));
        assert_eq!(back.terminal_drawer_position, Some(460));
    }

    #[test]
    fn right_pane_active_paned_splitter_keys_skip_collapsed_boundaries() {
        // Preview (open), Git (collapsed), Agent (open), Objects (collapsed), Terminal (collapsed)
        let entries = [
            (RightModuleId::Preview, false),
            (RightModuleId::Git, true),
            (RightModuleId::Agent, false),
            (RightModuleId::Objects, true),
            (RightModuleId::Terminal, true),
        ];
        let keys = RightPaneLayout::active_paned_splitter_keys(&entries);
        assert_eq!(
            keys,
            vec![
                Some(RightModuleId::Preview), // Preview open + Agent open below
                None,                         // Git itself is collapsed
                None,                         // Agent open, but Objects & Terminal below are collapsed
                None,                         // Objects collapsed
            ]
        );
    }
}
