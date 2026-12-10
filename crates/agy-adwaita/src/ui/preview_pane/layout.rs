use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;

use crate::state::{RightModuleId, RightPaneLayout, RightPaneMode};

use super::PreviewPane;

impl PreviewPane {
    fn schedule_layout_persist(&self) {
        if let Some(src) = self.paned_save_timer.borrow_mut().take() {
            src.remove();
        }
        let p = self.clone();
        let src = glib::timeout_add_local_once(Duration::from_millis(280), move || {
            *p.paned_save_timer.borrow_mut() = None;
            let lay = p.layout.borrow().normalized();
            if let Some(cb) = p.on_layout_changed.borrow().as_ref() {
                cb(lay);
            }
        });
        *self.paned_save_timer.borrow_mut() = Some(src);
    }

    fn record_paned_position(&self, id: RightModuleId, pos: i32) {
        if self.layout.borrow_mut().set_paned_position(id, pos) {
            self.schedule_layout_persist();
        }
    }

    fn record_terminal_drawer_position(&self, pos: i32) {
        if self.layout.borrow_mut().set_terminal_drawer_position(pos) {
            self.schedule_layout_persist();
        }
    }

    fn focus_terminal_input(&self) {
        let e = self.term_entry.clone();
        glib::idle_add_local_once(move || {
            e.grab_focus();
        });
    }

    pub(super) fn set_terminal_drawer_open(&self, open: bool) {
        let changed = {
            let mut lay = self.layout.borrow_mut();
            if lay.is_stacked() {
                let mut c = false;
                if open {
                    if let Some(pos) = lay
                        .hidden_modules
                        .iter()
                        .position(|&m| m == RightModuleId::Terminal)
                    {
                        lay.hidden_modules.remove(pos);
                        c = true;
                    }
                    if let Some(pos) = lay
                        .collapsed_modules
                        .iter()
                        .position(|&m| m == RightModuleId::Terminal)
                    {
                        lay.collapsed_modules.remove(pos);
                        c = true;
                    }
                } else if !lay.collapsed_modules.contains(&RightModuleId::Terminal) {
                    lay.collapsed_modules.push(RightModuleId::Terminal);
                    c = true;
                }
                c
            } else if lay.terminal_drawer_open != open {
                lay.terminal_drawer_open = open;
                true
            } else {
                false
            }
        };
        self.rebuild_layout(changed);
        if open {
            self.focus_terminal_input();
        }
    }

    pub(super) fn activate_module(&self, id: RightModuleId) {
        if id.is_terminal() {
            self.set_terminal_drawer_open(true);
            return;
        }
        let mut changed = false;
        {
            let mut lay = self.layout.borrow_mut();
            if let Some(pos) = lay.hidden_modules.iter().position(|&m| m == id) {
                lay.hidden_modules.remove(pos);
                changed = true;
            }
            if lay.is_stacked() {
                if let Some(pos) = lay.collapsed_modules.iter().position(|&m| m == id) {
                    lay.collapsed_modules.remove(pos);
                    changed = true;
                }
            } else if lay.active_module != id {
                lay.active_module = id;
                changed = true;
            }
        }
        self.active_module.set(id);
        self.rebuild_layout(changed);
    }

    pub(super) fn isolate_module_in_workspace(&self, id: RightModuleId) {
        {
            let mut lay = self.layout.borrow_mut();
            lay.mode = RightPaneMode::Workspace;
            lay.hidden_modules.retain(|&m| m != id);
            if id.is_terminal() {
                lay.terminal_drawer_open = true;
            } else {
                lay.active_module = id;
            }
        }
        if !id.is_terminal() {
            self.active_module.set(id);
        }
        self.rebuild_layout(true);
        if id.is_terminal() {
            self.focus_terminal_input();
        }
    }

    pub(super) fn toggle_module_collapsed(&self, id: RightModuleId) {
        let now_collapsed = !self.layout.borrow().collapsed_modules.contains(&id);
        self.set_module_collapsed(id, now_collapsed);
    }

    pub(super) fn set_module_collapsed(&self, id: RightModuleId, collapsed: bool) {
        let changed = {
            let mut lay = self.layout.borrow_mut();
            if collapsed {
                if !lay.collapsed_modules.contains(&id) {
                    lay.collapsed_modules.push(id);
                    true
                } else {
                    false
                }
            } else {
                let mut c = false;
                if let Some(pos) = lay.hidden_modules.iter().position(|&m| m == id) {
                    lay.hidden_modules.remove(pos);
                    c = true;
                }
                if let Some(pos) = lay.collapsed_modules.iter().position(|&m| m == id) {
                    lay.collapsed_modules.remove(pos);
                    c = true;
                }
                c
            }
        };
        if changed {
            self.rebuild_layout(true);
        }
    }

    pub(super) fn set_module_visible(&self, id: RightModuleId, visible: bool) {
        {
            let mut lay = self.layout.borrow_mut();
            if visible {
                lay.hidden_modules.retain(|&m| m != id);
            } else {
                // Keep at least one primary module visible
                if !id.is_terminal() {
                    let visible_primary = lay
                        .module_order
                        .iter()
                        .filter(|m| !m.is_terminal() && !lay.hidden_modules.contains(m))
                        .count();
                    if visible_primary <= 1 {
                        (self.on_toast)("Должен остаться хотя бы один основной модуль");
                        self.rebuild_modules_menu();
                        return;
                    }
                }
                if !lay.hidden_modules.contains(&id) {
                    lay.hidden_modules.push(id);
                }
            }
        }
        self.rebuild_layout(true);
    }

    pub(super) fn move_module(&self, id: RightModuleId, delta: isize) {
        let moved = {
            let mut lay = self.layout.borrow_mut();
            let visible_ids: Vec<RightModuleId> = lay
                .module_order
                .iter()
                .copied()
                .filter(|m| !lay.hidden_modules.contains(m))
                .collect();
            let Some(vis_pos) = visible_ids.iter().position(|&m| m == id) else {
                return;
            };
            let target_vis = vis_pos as isize + delta;
            if target_vis < 0 || target_vis >= visible_ids.len() as isize {
                return;
            }
            let neighbor = visible_ids[target_vis as usize];
            let p1 = lay.module_order.iter().position(|&m| m == id);
            let p2 = lay.module_order.iter().position(|&m| m == neighbor);
            if let (Some(i1), Some(i2)) = (p1, p2) {
                lay.module_order.swap(i1, i2);
                true
            } else {
                false
            }
        };
        if moved {
            self.rebuild_layout(true);
        }
    }

    pub(super) fn rebuild_layout(&self, emit_change: bool) {
        let lay = self.layout.borrow().normalized();
        *self.layout.borrow_mut() = lay.clone();
        let active = lay.resolved_primary_module();
        self.active_module.set(active);

        // Update header mode icon
        if lay.is_stacked() {
            self.mode_btn.set_icon_name("view-paged-symbolic");
            self.mode_btn
                .set_tooltip_text(Some("Режим рабочей области (сейчас: Многопанельный стек)"));
        } else {
            self.mode_btn.set_icon_name("view-list-symbolic");
            self.mode_btn
                .set_tooltip_text(Some("Многопанельный стек (сейчас: Рабочая область)"));
        }

        // Terminal drawer header chrome appears only in Workspace drawer mode
        let show_drawer_chrome = !lay.is_stacked();
        self.term_drawer_title.set_visible(show_drawer_chrome);
        self.term_drawer_close_btn.set_visible(show_drawer_chrome);

        // Detach every module frame cleanly from its previous parent (`modules_host` or ephemeral `Paned`)
        {
            let mods = self.modules.borrow();
            for panel in mods.values() {
                if let Some(parent) = panel.frame.parent() {
                    if let Ok(paned) = parent.clone().downcast::<gtk::Paned>() {
                        if paned.start_child().as_ref() == Some(panel.frame.upcast_ref()) {
                            paned.set_start_child(gtk::Widget::NONE);
                        }
                        if paned.end_child().as_ref() == Some(panel.frame.upcast_ref()) {
                            paned.set_end_child(gtk::Widget::NONE);
                        }
                    } else if let Ok(bx) = parent.downcast::<gtk::Box>() {
                        bx.remove(&panel.frame);
                    }
                }
            }
        }
        while let Some(c) = self.modules_host.first_child() {
            self.modules_host.remove(&c);
        }

        let visible_ids: Vec<RightModuleId> = lay
            .module_order
            .iter()
            .copied()
            .filter(|m| !lay.hidden_modules.contains(m))
            .collect();
        let visible_primary = lay.visible_primary_modules();

        // Sync top bar switcher buttons
        self.suppress_layout_events.set(true);
        {
            let mods = self.modules.borrow();
            for id in RightModuleId::ALL {
                let Some(p) = mods.get(&id) else {
                    continue;
                };
                if lay.is_stacked() {
                    let is_vis = visible_ids.contains(&id);
                    let is_open = is_vis && !lay.collapsed_modules.contains(&id);
                    p.tab_btn.set_visible(is_vis);
                    p.tab_btn.set_active(is_open);
                    p.tab_title.set_visible(false);
                } else if id.is_terminal() {
                    p.tab_btn.set_visible(true);
                    p.tab_btn.set_active(lay.terminal_drawer_open);
                    p.tab_title.set_visible(false);
                } else {
                    let is_vis = visible_primary.contains(&id);
                    let is_cur = id == active;
                    p.tab_btn.set_visible(is_vis);
                    p.tab_btn.set_active(is_cur);
                    p.tab_title.set_visible(is_cur);
                }
            }
        }
        self.suppress_layout_events.set(false);

        if lay.is_stacked() {
            let mods = self.modules.borrow();
            let mut entries: Vec<(RightModuleId, gtk::Widget, bool)> = Vec::new();
            let vis_len = visible_ids.len();
            for (idx, id) in visible_ids.iter().enumerate() {
                let Some(panel) = mods.get(id) else {
                    continue;
                };
                let collapsed = lay.collapsed_modules.contains(id);
                panel.header.set_visible(true);
                panel.body.set_visible(!collapsed);
                panel.frame.set_vexpand(!collapsed);
                if collapsed {
                    panel.frame.add_css_class("workspace-card-collapsed");
                } else {
                    panel.frame.remove_css_class("workspace-card-collapsed");
                }
                panel.chevron.set_icon_name(Some(if collapsed {
                    "pan-end-symbolic"
                } else {
                    "pan-down-symbolic"
                }));
                panel.up_btn.set_sensitive(idx > 0);
                panel.down_btn.set_sensitive(idx + 1 < vis_len);
                panel.focus_btn.set_visible(true);
                entries.push((*id, panel.frame.clone().upcast(), collapsed));
            }
            drop(mods);

            if let Some(root_widget) = self.build_paned_stack(&lay, entries) {
                self.modules_host.append(&root_widget);
            }
        } else {
            let (primary_frame, term_frame) = {
                let mods = self.modules.borrow();
                let primary = mods.get(&active).map(|p| {
                    p.header.set_visible(false);
                    p.body.set_visible(true);
                    p.frame.set_vexpand(true);
                    p.frame.remove_css_class("workspace-card-collapsed");
                    p.frame.clone()
                });
                let term = if lay.terminal_drawer_open {
                    mods.get(&RightModuleId::Terminal).map(|p| {
                        p.header.set_visible(false);
                        p.body.set_visible(true);
                        p.frame.set_vexpand(true);
                        p.frame.remove_css_class("workspace-card-collapsed");
                        p.frame.clone()
                    })
                } else {
                    None
                };
                (primary, term)
            };

            match (primary_frame, term_frame) {
                (Some(primary), Some(term)) => {
                    let split = self.build_workspace_terminal_split(&lay, primary, term);
                    self.modules_host.append(&split);
                }
                (Some(primary), None) => {
                    self.modules_host.append(&primary);
                }
                _ => {}
            }
        }

        self.rebuild_modules_menu();

        if emit_change {
            if let Some(src) = self.paned_save_timer.borrow_mut().take() {
                src.remove();
            }
            if let Some(cb) = self.on_layout_changed.borrow().as_ref() {
                cb(lay);
            }
        }
    }

    fn build_workspace_terminal_split(
        &self,
        lay: &RightPaneLayout,
        primary: gtk::Box,
        term: gtk::Box,
    ) -> gtk::Paned {
        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Vertical)
            .wide_handle(true)
            .start_child(&primary)
            .end_child(&term)
            .resize_start_child(true)
            .resize_end_child(true)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["workspace-paned"])
            .build();

        if let Some(saved) = lay.terminal_drawer_position {
            paned.set_position(saved);
        }

        self.wire_paned_persistence(&paned, None, true);
        paned
    }

    fn build_paned_stack(
        &self,
        lay: &RightPaneLayout,
        entries: Vec<(RightModuleId, gtk::Widget, bool)>,
    ) -> Option<gtk::Widget> {
        if entries.is_empty() {
            return None;
        }
        let meta: Vec<(RightModuleId, bool)> = entries
            .iter()
            .map(|(id, _, collapsed)| (*id, *collapsed))
            .collect();
        let active_keys = RightPaneLayout::active_paned_splitter_keys(&meta);

        let mut iter = entries.into_iter().rev();
        let (_last_id, mut acc_widget, mut acc_collapsed) = iter.next()?;
        for (idx_from_bottom, (_top_id, top_widget, top_collapsed)) in iter.enumerate() {
            let splitter_idx = active_keys.len() - 1 - idx_from_bottom;
            let both_collapsed = top_collapsed && acc_collapsed;
            let paned = gtk::Paned::builder()
                .orientation(gtk::Orientation::Vertical)
                .wide_handle(true)
                .start_child(&top_widget)
                .end_child(&acc_widget)
                .resize_start_child(!top_collapsed)
                .resize_end_child(!acc_collapsed)
                .shrink_start_child(false)
                .shrink_end_child(false)
                .vexpand(!both_collapsed)
                .css_classes(["workspace-paned"])
                .build();

            if let Some(key_id) = active_keys[splitter_idx] {
                if let Some(saved_pos) = lay.paned_position(key_id) {
                    paned.set_position(saved_pos);
                }
                self.wire_paned_persistence(&paned, Some(key_id), false);
            }

            acc_widget = paned.upcast();
            acc_collapsed = both_collapsed;
        }
        Some(acc_widget)
    }

    fn wire_paned_persistence(
        &self,
        paned: &gtk::Paned,
        stack_key: Option<RightModuleId>,
        resolve_terminal_on_idle: bool,
    ) {
        let settled = Rc::new(Cell::new(false));
        {
            let p_map = self.clone();
            let settled_map = Rc::clone(&settled);
            paned.connect_map(move |w| {
                settled_map.set(false);
                let saved = {
                    let lay = p_map.layout.borrow();
                    match stack_key {
                        Some(k) => lay.paned_position(k),
                        None => lay.terminal_drawer_position,
                    }
                };
                if let Some(pos) = saved {
                    w.set_position(pos);
                }
                if resolve_terminal_on_idle {
                    let weak_alloc = w.downgrade();
                    let p_alloc = p_map.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(w_alive) = weak_alloc.upgrade()
                            && w_alive.is_mapped()
                        {
                            let h = w_alive.height();
                            if h >= 200 {
                                let target = p_alloc.layout.borrow().resolved_terminal_split(h);
                                w_alive.set_position(target);
                            }
                        }
                    });
                }
                let weak = w.downgrade();
                let settled_tick = Rc::clone(&settled_map);
                glib::timeout_add_local_once(Duration::from_millis(160), move || {
                    if let Some(w_alive) = weak.upgrade()
                        && w_alive.is_mapped()
                    {
                        settled_tick.set(true);
                    }
                });
            });
        }
        {
            let settled_unmap = Rc::clone(&settled);
            paned.connect_unmap(move |_| {
                settled_unmap.set(false);
            });
        }
        {
            let p_pos = self.clone();
            let settled_pos = Rc::clone(&settled);
            let min_height = if stack_key.is_some() { 120 } else { 160 };
            let min_pos = if stack_key.is_some() {
                40
            } else {
                RightPaneLayout::PANED_MIN_POSITION
            };
            paned.connect_position_notify(move |w| {
                if !settled_pos.get()
                    || p_pos.suppress_layout_events.get()
                    || !w.is_mapped()
                    || w.height() < min_height
                {
                    return;
                }
                let pos = w.position();
                if pos >= min_pos {
                    match stack_key {
                        Some(k) => p_pos.record_paned_position(k, pos),
                        None => p_pos.record_terminal_drawer_position(pos),
                    }
                }
            });
        }
    }
}
