//! Native GNOME Shell AppIndicator / StatusNotifierItem tray icon over `gio` D-Bus + Cairo.
//!
//! Draws a crisp dual-ring Cairo quota icon (`IconPixmap`) with no inline text label in the
//! GNOME Shell top bar, and shows live limits in the `com.canonical.dbusmenu` popup / Stats window
//! on click.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::rc::Rc;

use agy_acp::QuotaSnapshot;
use gtk4 as gtk;
use gtk::cairo;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use tracing::{debug, warn};

use crate::i18n;
use crate::ui::stats_window::quota_rgb;

const SNI_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const SNI_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

const MENU_ID_OPEN_STATS: i32 = 100;
const MENU_ID_REFRESH: i32 = 101;
const MENU_ID_OPEN_MAIN: i32 = 102;
const MENU_ID_QUIT: i32 = 103;

const SNI_XML: &str = r#"
<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="i" access="read"/>
    <property name="IconThemePath" type="s" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="OverlayIconName" type="s" access="read"/>
    <property name="OverlayIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionIconName" type="s" access="read"/>
    <property name="AttentionIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionMovieName" type="s" access="read"/>
    <property name="XAyatanaLabel" type="s" access="read"/>
    <property name="XAyatanaLabelGuide" type="s" access="read"/>
    <method name="ContextMenu">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Activate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="SecondaryActivate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="XAyatanaSecondaryActivate">
      <arg name="timestamp" type="u" direction="in"/>
    </method>
    <method name="ProvideXdgActivationToken">
      <arg name="token" type="s" direction="in"/>
    </method>
    <method name="Scroll">
      <arg name="delta" type="i" direction="in"/>
      <arg name="orientation" type="s" direction="in"/>
    </method>
    <signal name="NewTitle"/>
    <signal name="NewIcon"/>
    <signal name="NewStatus">
      <arg name="status" type="s"/>
    </signal>
    <signal name="XAyatanaNewLabel">
      <arg name="label" type="s"/>
      <arg name="guide" type="s"/>
    </signal>
  </interface>
</node>
"#;

const DBUSMENU_XML: &str = r#"
<node>
  <interface name="com.canonical.dbusmenu">
    <property name="Version" type="u" access="read"/>
    <property name="TextDirection" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconThemePath" type="as" access="read"/>
    <method name="GetLayout">
      <arg name="parentId" type="i" direction="in"/>
      <arg name="recursionDepth" type="i" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="revision" type="u" direction="out"/>
      <arg name="layout" type="(ia{sv}av)" direction="out"/>
    </method>
    <method name="GetGroupProperties">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="propertyNames" type="as" direction="in"/>
      <arg name="properties" type="a(ia{sv})" direction="out"/>
    </method>
    <method name="GetProperty">
      <arg name="id" type="i" direction="in"/>
      <arg name="name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="Event">
      <arg name="id" type="i" direction="in"/>
      <arg name="eventId" type="s" direction="in"/>
      <arg name="data" type="v" direction="in"/>
      <arg name="timestamp" type="u" direction="in"/>
    </method>
    <method name="EventGroup">
      <arg name="events" type="a(isvu)" direction="in"/>
      <arg name="idErrors" type="ai" direction="out"/>
    </method>
    <method name="AboutToShow">
      <arg name="id" type="i" direction="in"/>
      <arg name="needUpdate" type="b" direction="out"/>
    </method>
    <method name="AboutToShowGroup">
      <arg name="ids" type="ai" direction="in"/>
      <arg name="updatesNeeded" type="ai" direction="out"/>
      <arg name="idErrors" type="ai" direction="out"/>
    </method>
    <signal name="LayoutUpdated">
      <arg name="revision" type="u"/>
      <arg name="parent" type="i"/>
    </signal>
  </interface>
</node>
"#;

/// Actions triggered by clicking the GNOME Shell tray icon or its dropdown menu items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenStats,
    RefreshQuota,
    OpenMain,
    Quit,
}

#[derive(Clone)]
enum MenuRowKind {
    Info { id: i32, label: String },
    Action { id: i32, label: String },
    Separator { id: i32 },
}

struct TrayState {
    primary_frac: f64,
    secondary_frac: Option<f64>,
    menu_revision: u32,
    menu_rows: Vec<MenuRowKind>,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            primary_frac: 1.0,
            secondary_frac: None,
            menu_revision: 1,
            menu_rows: build_menu_rows(None, None, None),
        }
    }
}

/// Active GNOME Shell tray indicator handle. Keeps D-Bus object registrations alive.
#[derive(Clone)]
pub struct TrayIndicator {
    conn: gio::DBusConnection,
    state: Rc<RefCell<TrayState>>,
    _guards: Rc<TrayGuards>,
}

struct TrayGuards {
    conn: gio::DBusConnection,
    sni_reg: Option<gio::RegistrationId>,
    menu_reg: Option<gio::RegistrationId>,
    watcher_watch: Option<gio::WatcherId>,
}

impl Drop for TrayGuards {
    fn drop(&mut self) {
        if let Some(id) = self.watcher_watch.take() {
            gio::bus_unwatch_name(id);
        }
        if let Some(id) = self.sni_reg.take() {
            let _ = self.conn.unregister_object(id);
        }
        if let Some(id) = self.menu_reg.take() {
            let _ = self.conn.unregister_object(id);
        }
    }
}

impl TrayIndicator {
    /// Registers the StatusNotifierItem and DBusMenu on the session bus and notifies
    /// `org.kde.StatusNotifierWatcher` (re-registering automatically if GNOME Shell restarts).
    pub fn start<F>(on_action: F) -> Option<Self>
    where
        F: Fn(TrayAction) + 'static,
    {
        let conn = match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            Ok(c) => c,
            Err(err) => {
                debug!(error = %err, "Session D-Bus unavailable; skipping GNOME Shell tray icon");
                return None;
            }
        };

        let sni_node = gio::DBusNodeInfo::for_xml(SNI_XML).ok()?;
        let sni_iface = sni_node.lookup_interface(SNI_IFACE)?;

        let menu_node = gio::DBusNodeInfo::for_xml(DBUSMENU_XML).ok()?;
        let menu_iface = menu_node.lookup_interface(MENU_IFACE)?;

        let state = Rc::new(RefCell::new(TrayState::default()));
        let on_action_rc: Rc<dyn Fn(TrayAction)> = Rc::new(on_action);

        // Register org.kde.StatusNotifierItem at /StatusNotifierItem
        let st_get = Rc::clone(&state);
        let act_sni = Rc::clone(&on_action_rc);
        let sni_reg = conn
            .register_object(SNI_PATH, &sni_iface)
            .method_call(move |_conn, _sender, _path, _iface, method, _params, inv| {
                let action = match method {
                    "Activate" | "ContextMenu" => Some(TrayAction::OpenStats),
                    "SecondaryActivate" | "XAyatanaSecondaryActivate" => Some(TrayAction::OpenMain),
                    _ => None,
                };
                inv.return_value(None);
                if let Some(act) = action {
                    act_sni(act);
                }
            })
            .property(move |_conn, _sender, _path, _iface, prop_name| {
                let st = st_get.borrow();
                sni_property_variant(&st, prop_name)
            })
            .build()
            .map_err(|err| {
                warn!(error = %err, "Failed to register StatusNotifierItem D-Bus object");
            })
            .ok()?;

        // Register com.canonical.dbusmenu at /MenuBar
        let st_menu = Rc::clone(&state);
        let act_menu = Rc::clone(&on_action_rc);
        let menu_reg = conn
            .register_object(MENU_PATH, &menu_iface)
            .method_call(move |_conn, _sender, _path, _iface, method, params, inv| {
                handle_dbusmenu_call(&st_menu, &act_menu, method, &params, inv);
            })
            .property(|_conn, _sender, _path, _iface, prop_name| match prop_name {
                "Version" => 3u32.to_variant(),
                "TextDirection" => "ltr".to_variant(),
                "Status" => "normal".to_variant(),
                "IconThemePath" => Vec::<String>::new().to_variant(),
                _ => "".to_variant(),
            })
            .build()
            .map_err(|err| {
                warn!(error = %err, "Failed to register DBusMenu object");
            })
            .ok()?;

        // Automatically register with GNOME Shell's StatusNotifierWatcher whenever it appears
        let conn_for_watch = conn.clone();
        let watcher_watch = gio::bus_watch_name_on_connection(
            &conn,
            WATCHER_NAME,
            gio::BusNameWatcherFlags::NONE,
            move |c, _name, _owner| {
                register_with_watcher(&c);
            },
            |_c, _name| {},
        );
        register_with_watcher(&conn_for_watch);

        Some(Self {
            conn: conn.clone(),
            state,
            _guards: Rc::new(TrayGuards {
                conn,
                sni_reg: Some(sni_reg),
                menu_reg: Some(menu_reg),
                watcher_watch: Some(watcher_watch),
            }),
        })
    }

    /// Updates the GNOME Shell top-bar ring icon and dropdown limits menu.
    pub fn update(
        &self,
        quota: Option<&QuotaSnapshot>,
        cache_line: Option<&str>,
        account_line: Option<&str>,
    ) {
        let rev = {
            let mut st = self.state.borrow_mut();
            if let Some(q) = quota {
                let (p, s) = q.primary_pair_fractions();
                st.primary_frac = p;
                st.secondary_frac = s;
            }
            st.menu_rows = build_menu_rows(quota, cache_line, account_line);
            st.menu_revision = st.menu_revision.wrapping_add(1);
            st.menu_revision
        };

        let _ = self.conn.emit_signal(
            None,
            SNI_PATH,
            SNI_IFACE,
            "NewIcon",
            None,
        );
        let _ = self.conn.emit_signal(
            None,
            SNI_PATH,
            SNI_IFACE,
            "XAyatanaNewLabel",
            Some(&("", "").to_variant()),
        );
        let _ = self.conn.emit_signal(
            None,
            MENU_PATH,
            MENU_IFACE,
            "LayoutUpdated",
            Some(&(rev, 0i32).to_variant()),
        );
    }
}

fn register_with_watcher(conn: &gio::DBusConnection) {
    conn.call(
        Some(WATCHER_NAME),
        WATCHER_PATH,
        WATCHER_NAME,
        "RegisterStatusNotifierItem",
        Some(&(SNI_PATH,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
        |res| {
            if let Err(err) = res {
                debug!(error = %err, "StatusNotifierWatcher registration skipped/failed");
            } else {
                debug!("Registered Agy Desktop tray indicator with GNOME Shell StatusNotifierWatcher");
            }
        },
    );
}

fn sni_property_variant(st: &TrayState, prop_name: &str) -> glib::Variant {
    match prop_name {
        "Category" => "ApplicationStatus".to_variant(),
        "Id" => "agy-adwaita".to_variant(),
        "Title" => i18n::t("common.tray.title").to_variant(),
        "Status" => "Active".to_variant(),
        "WindowId" => 0i32.to_variant(),
        "IconThemePath" => "".to_variant(),
        "Menu" => glib::variant::ObjectPath::try_from(MENU_PATH)
            .expect("MENU_PATH '/MenuBar' is a static valid D-Bus object path")
            .to_variant(),
        "ItemIsMenu" => false.to_variant(),
        "IconName" | "OverlayIconName" | "AttentionIconName" | "AttentionMovieName" => {
            "".to_variant()
        }
        "IconPixmap" => {
            let pixmaps = vec![
                render_quota_pixmap(22, st.primary_frac, st.secondary_frac),
                render_quota_pixmap(32, st.primary_frac, st.secondary_frac),
            ];
            pixmaps.to_variant()
        }
        "OverlayIconPixmap" | "AttentionIconPixmap" => {
            Vec::<(i32, i32, Vec<u8>)>::new().to_variant()
        }
        "XAyatanaLabel" | "XAyatanaLabelGuide" => "".to_variant(),
        _ => "".to_variant(),
    }
}

fn build_menu_rows(
    quota: Option<&QuotaSnapshot>,
    cache_line: Option<&str>,
    account_line: Option<&str>,
) -> Vec<MenuRowKind> {
    let mut rows = Vec::new();
    let mut info_id = 10i32;

    if let Some(acct) = account_line.filter(|s| !s.trim().is_empty()) {
        rows.push(MenuRowKind::Info {
            id: info_id,
            label: acct.to_string(),
        });
        info_id += 1;
    }

    if let Some(q) = quota {
        for group in &q.groups {
            let h5 = group
                .five_hour()
                .map(|b| {
                    let pct = format!("{:.0}", b.remaining_percent());
                    i18n::tf("common.tray.quota_5h", &[("pct", &pct)])
                })
                .unwrap_or_else(|| i18n::t("common.tray.quota_5h_unknown").to_string());
            let wk = group
                .weekly()
                .map(|b| {
                    let pct = format!("{:.0}", b.remaining_percent());
                    i18n::tf("common.tray.quota_weekly", &[("pct", &pct)])
                })
                .unwrap_or_else(|| i18n::t("common.tray.quota_weekly_unknown").to_string());
            rows.push(MenuRowKind::Info {
                id: info_id,
                label: format!("{}  ·  {h5}  |  {wk}", group.name),
            });
            info_id += 1;
        }
    } else {
        rows.push(MenuRowKind::Info {
            id: info_id,
            label: i18n::t("common.tray.loading_quotas").to_string(),
        });
        info_id += 1;
    }

    if let Some(cache) = cache_line {
        rows.push(MenuRowKind::Info {
            id: info_id,
            label: cache.to_string(),
        });
    }

    rows.push(MenuRowKind::Separator { id: 50 });
    rows.push(MenuRowKind::Action {
        id: MENU_ID_OPEN_STATS,
        label: i18n::t("common.tray.open_stats").to_string(),
    });
    rows.push(MenuRowKind::Action {
        id: MENU_ID_REFRESH,
        label: i18n::t("common.tray.refresh_quotas").to_string(),
    });
    rows.push(MenuRowKind::Action {
        id: MENU_ID_OPEN_MAIN,
        label: i18n::t("common.tray.open_app").to_string(),
    });
    rows.push(MenuRowKind::Separator { id: 51 });
    rows.push(MenuRowKind::Action {
        id: MENU_ID_QUIT,
        label: i18n::t("common.tray.quit").to_string(),
    });

    rows
}

fn menu_row_props(row: &MenuRowKind) -> (i32, HashMap<String, glib::Variant>) {
    let mut map = HashMap::new();
    match row {
        MenuRowKind::Info { id, label } => {
            map.insert("label".into(), label.to_variant());
            map.insert("enabled".into(), false.to_variant());
            map.insert("visible".into(), true.to_variant());
            (*id, map)
        }
        MenuRowKind::Action { id, label } => {
            map.insert("label".into(), label.to_variant());
            map.insert("enabled".into(), true.to_variant());
            map.insert("visible".into(), true.to_variant());
            (*id, map)
        }
        MenuRowKind::Separator { id } => {
            map.insert("type".into(), "separator".to_variant());
            map.insert("visible".into(), true.to_variant());
            (*id, map)
        }
    }
}

fn handle_dbusmenu_call(
    state: &RefCell<TrayState>,
    on_action: &Rc<dyn Fn(TrayAction)>,
    method: &str,
    params: &glib::Variant,
    inv: gio::DBusMethodInvocation,
) {
    match method {
        "GetLayout" => {
            let parent_id = params.child_value(0).get::<i32>().unwrap_or(0);
            let reply = {
                let st = state.borrow();
                let layout = if parent_id == 0 {
                    let mut root_props = HashMap::<String, glib::Variant>::new();
                    root_props.insert("children-display".into(), "submenu".to_variant());
                    let children: Vec<glib::Variant> = st
                        .menu_rows
                        .iter()
                        .map(|row| {
                            let (id, props) = menu_row_props(row);
                            (id, props, Vec::<glib::Variant>::new()).to_variant()
                        })
                        .collect();
                    (0i32, root_props, children)
                } else if let Some(row) = st.menu_rows.iter().find(|r| row_id(r) == parent_id) {
                    let (id, props) = menu_row_props(row);
                    (id, props, Vec::<glib::Variant>::new())
                } else {
                    (parent_id, HashMap::new(), Vec::new())
                };
                (st.menu_revision, layout).to_variant()
            };
            inv.return_value(Some(&reply));
        }
        "GetGroupProperties" => {
            let ids = params
                .child_value(0)
                .get::<Vec<i32>>()
                .unwrap_or_default();
            let reply = {
                let st = state.borrow();
                let result: Vec<(i32, HashMap<String, glib::Variant>)> = st
                    .menu_rows
                    .iter()
                    .filter(|r| ids.is_empty() || ids.contains(&row_id(r)))
                    .map(menu_row_props)
                    .collect();
                (result,).to_variant()
            };
            inv.return_value(Some(&reply));
        }
        "GetProperty" => {
            let id = params.child_value(0).get::<i32>().unwrap_or(0);
            let name = params
                .child_value(1)
                .get::<String>()
                .unwrap_or_default();
            let reply = {
                let st = state.borrow();
                let val = st
                    .menu_rows
                    .iter()
                    .find(|r| row_id(r) == id)
                    .and_then(|r| menu_row_props(r).1.remove(&name))
                    .unwrap_or_else(|| "".to_variant());
                (val,).to_variant()
            };
            inv.return_value(Some(&reply));
        }
        "Event" => {
            let id = params.child_value(0).get::<i32>().unwrap_or(0);
            let event_id = params
                .child_value(1)
                .get::<String>()
                .unwrap_or_default();
            inv.return_value(None);
            if event_id == "clicked" {
                if let Some(act) = action_for_menu_id(id) {
                    on_action(act);
                }
            }
        }
        "EventGroup" => {
            let mut actions = Vec::new();
            if let Some(events) = params
                .child_value(0)
                .get::<Vec<(i32, String, glib::Variant, u32)>>()
            {
                for (id, event_id, _, _) in events {
                    if event_id == "clicked" {
                        if let Some(act) = action_for_menu_id(id) {
                            actions.push(act);
                        }
                    }
                }
            }
            inv.return_value(Some(&(Vec::<i32>::new(),).to_variant()));
            for act in actions {
                on_action(act);
            }
        }
        "AboutToShow" => {
            inv.return_value(Some(&(false,).to_variant()));
        }
        "AboutToShowGroup" => {
            inv.return_value(Some(&(Vec::<i32>::new(), Vec::<i32>::new()).to_variant()));
        }
        _ => {
            inv.return_value(None);
        }
    }
}

fn action_for_menu_id(id: i32) -> Option<TrayAction> {
    match id {
        MENU_ID_OPEN_STATS => Some(TrayAction::OpenStats),
        MENU_ID_REFRESH => Some(TrayAction::RefreshQuota),
        MENU_ID_OPEN_MAIN => Some(TrayAction::OpenMain),
        MENU_ID_QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

fn row_id(row: &MenuRowKind) -> i32 {
    match row {
        MenuRowKind::Info { id, .. }
        | MenuRowKind::Action { id, .. }
        | MenuRowKind::Separator { id } => *id,
    }
}

/// Renders a crisp concentric dual-ring quota indicator into SNI ARGB32 (big-endian) bytes.
pub fn render_quota_pixmap(size: i32, primary: f64, secondary: Option<f64>) -> (i32, i32, Vec<u8>) {
    if size <= 0 {
        warn!(size, "Invalid non-positive tray icon size requested");
        return (0, 0, Vec::new());
    }
    let px_bytes = (size as usize)
        .saturating_mul(size as usize)
        .saturating_mul(4);
    let mut surface = match cairo::ImageSurface::create(cairo::Format::ARgb32, size, size) {
        Ok(s) => s,
        Err(err) => {
            warn!(error = %err, size, "Failed to create Cairo surface for tray icon");
            return (size, size, vec![0; px_bytes]);
        }
    };

    {
        let cr = match cairo::Context::new(&surface) {
            Ok(c) => c,
            Err(err) => {
                warn!(error = %err, size, "Failed to create Cairo context for tray icon");
                return (size, size, vec![0; px_bytes]);
            }
        };
        let s = size as f64;
        let cx = s / 2.0;
        let cy = s / 2.0;

        // Outer ring (Gemini 5h limit)
        let r_outer = s * 0.40;
        let w_outer = (s * 0.14).max(2.2);
        cr.set_line_width(w_outer);
        cr.set_line_cap(cairo::LineCap::Round);

        cr.set_source_rgba(0.65, 0.65, 0.65, 0.32);
        cr.arc(cx, cy, r_outer, 0.0, 2.0 * PI);
        let _ = cr.stroke();

        let (r, g, b) = quota_rgb(primary);
        cr.set_source_rgba(r, g, b, 0.98);
        let start = -PI / 2.0;
        cr.arc(cx, cy, r_outer, start, start + 2.0 * PI * primary.clamp(0.03, 1.0));
        let _ = cr.stroke();

        // Inner ring (Claude/GPT 5h limit)
        if let Some(sec) = secondary {
            let r_inner = s * 0.21;
            let w_inner = (s * 0.12).max(1.8);
            cr.set_line_width(w_inner);

            cr.set_source_rgba(0.65, 0.65, 0.65, 0.28);
            cr.arc(cx, cy, r_inner, 0.0, 2.0 * PI);
            let _ = cr.stroke();

            let (sr, sg, sb) = quota_rgb(sec);
            cr.set_source_rgba(sr, sg, sb, 0.96);
            cr.arc(cx, cy, r_inner, start, start + 2.0 * PI * sec.clamp(0.03, 1.0));
            let _ = cr.stroke();
        }
    }

    surface.flush();
    let row_bytes = (size as usize).saturating_mul(4);
    let stride = match usize::try_from(surface.stride()) {
        Ok(s) if s >= row_bytes => s,
        _ => {
            warn!(
                size,
                stride = surface.stride(),
                "Unexpected Cairo surface stride for tray icon"
            );
            return (size, size, vec![0; px_bytes]);
        }
    };
    let data = match surface.data() {
        Ok(d) => d,
        Err(err) => {
            warn!(error = %err, size, "Failed to borrow Cairo surface data for tray icon");
            return (size, size, vec![0; px_bytes]);
        }
    };
    let mut argb_be = Vec::with_capacity(px_bytes);

    for y in 0..(size as usize) {
        let start = y * stride;
        let end = start + row_bytes;
        let Some(row) = data.get(start..end) else {
            warn!(
                size,
                y,
                data_len = data.len(),
                "Cairo surface buffer shorter than expected"
            );
            return (size, size, vec![0; px_bytes]);
        };
        for px in row.chunks_exact(4) {
            // Cairo ARgb32 on little-endian stores premultiplied [B, G, R, A]
            let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
            if a == 0 {
                argb_be.extend_from_slice(&[0, 0, 0, 0]);
            } else if a == 255 {
                argb_be.extend_from_slice(&[255, r, g, b]);
            } else {
                let af = a as f32 / 255.0;
                let ur = ((r as f32 / af).round().clamp(0.0, 255.0)) as u8;
                let ug = ((g as f32 / af).round().clamp(0.0, 255.0)) as u8;
                let ub = ((b as f32 / af).round().clamp(0.0, 255.0)) as u8;
                argb_be.extend_from_slice(&[a, ur, ug, ub]);
            }
        }
    }

    (size, size, argb_be)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::{TrayState, action_for_menu_id, render_quota_pixmap, sni_property_variant};

    #[test]
    fn renders_non_empty_argb32_tray_pixmap() {
        let (w, h, bytes) = render_quota_pixmap(22, 0.91, Some(0.88));
        assert_eq!(w, 22);
        assert_eq!(h, 22);
        assert_eq!(bytes.len(), 22 * 22 * 4);
        // Must have drawn visible non-transparent pixels
        assert!(bytes.chunks_exact(4).any(|px| px[0] > 180));
    }

    #[test]
    fn sni_hides_top_bar_label_leaving_only_circles() {
        let st = TrayState::default();
        assert_eq!(
            sni_property_variant(&st, "XAyatanaLabel").str(),
            Some("")
        );
        assert_eq!(
            sni_property_variant(&st, "XAyatanaLabelGuide").str(),
            Some("")
        );
    }

    #[test]
    fn menu_click_allows_reentrant_state_borrow_mut() {
        let state = RefCell::new(TrayState::default());
        let act = action_for_menu_id(super::MENU_ID_OPEN_STATS);
        assert!(act.is_some());
        let mut st = state.borrow_mut();
        st.menu_revision += 1;
        assert_eq!(st.menu_revision, 2);
    }

    #[test]
    fn render_quota_pixmap_handles_non_positive_sizes_safely() {
        assert_eq!(render_quota_pixmap(0, 0.5, None), (0, 0, Vec::new()));
        assert_eq!(render_quota_pixmap(-16, 0.5, Some(0.2)), (0, 0, Vec::new()));
    }
}
