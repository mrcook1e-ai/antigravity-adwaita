use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::i18n;
use crate::state::{compact_path, normalize_dir_path};

use super::super::{PreviewEvent, PreviewEventHandler, emit_preview_event};

const DEV_SERVER_POLL_SECS: u64 = 4;
const LINUX_SIGTERM: std::ffi::c_int = 15;

unsafe extern "C" {
    fn kill(pid: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::preview_pane) struct DevServerEntry {
    pub pid: u32,
    pub port: u16,
    pub addr: String,
    pub process_name: String,
    pub command_line: String,
    pub cwd: Option<PathBuf>,
    pub matches_workspace: bool,
}

/// Parses Linux `/proc/net/tcp` or `/proc/net/tcp6` content for listening sockets (`st == 0A`).
/// Returns `(port, bind_addr, inode)`.
pub(in crate::ui::preview_pane) fn parse_proc_net_tcp(
    content: &str,
    ipv6: bool,
) -> Vec<(u16, String, u64)> {
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("sl") {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        // State 0A == TCP_LISTEN
        if !cols[3].eq_ignore_ascii_case("0A") {
            continue;
        }
        let Some((hex_ip, hex_port)) = cols[1].split_once(':') else {
            continue;
        };
        let Ok(port) = u16::from_str_radix(hex_port, 16) else {
            continue;
        };
        if port == 0 {
            continue;
        }
        let Ok(inode) = cols[9].parse::<u64>() else {
            continue;
        };
        if inode == 0 {
            continue;
        }
        let Some(addr) = decode_proc_hex_ip(hex_ip, ipv6) else {
            continue;
        };
        out.push((port, addr, inode));
    }
    out
}

fn decode_proc_hex_ip(hex_ip: &str, ipv6: bool) -> Option<String> {
    if !ipv6 {
        if hex_ip.len() != 8 {
            return None;
        }
        let raw = u32::from_str_radix(hex_ip, 16).ok()?;
        let ip = Ipv4Addr::from(raw.to_ne_bytes());
        return Some(ip.to_string());
    }
    if hex_ip.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for i in 0..4 {
        let chunk = &hex_ip[i * 8..(i + 1) * 8];
        let raw = u32::from_str_radix(chunk, 16).ok()?;
        let chunk_bytes = raw.to_ne_bytes();
        bytes[i * 4..i * 4 + 4].copy_from_slice(&chunk_bytes);
    }
    let ip6 = Ipv6Addr::from(bytes);
    Some(ip6.to_string())
}

/// Fallback parser for `ss -tlnp` output.
/// Returns `(port, bind_addr, Option<(pid, process_name)>)`.
pub(in crate::ui::preview_pane) fn parse_ss_tlnp_output(
    output: &str,
) -> Vec<(u16, String, Option<(u32, String)>)> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 4 || !cols[0].eq_ignore_ascii_case("LISTEN") {
            continue;
        }
        let Some((raw_addr, port_str)) = cols[3].rsplit_once(':') else {
            continue;
        };
        let Ok(port) = port_str.parse::<u16>() else {
            continue;
        };
        if port == 0 {
            continue;
        }

        let cleaned_addr = raw_addr
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split('%')
            .next()
            .unwrap_or(raw_addr);
        let addr = if cleaned_addr == "*" {
            "0.0.0.0".to_string()
        } else {
            cleaned_addr.to_string()
        };

        let proc_col = if cols.len() > 5 {
            Some(cols[5..].join(" "))
        } else {
            None
        };
        let proc_info = proc_col.as_deref().and_then(parse_ss_users_process);
        out.push((port, addr, proc_info));
    }
    out
}

fn parse_ss_users_process(col: &str) -> Option<(u32, String)> {
    let pid_pos = col.find("pid=")?;
    let after_pid = &col[pid_pos + 4..];
    let pid_digits: String = after_pid.chars().take_while(|c| c.is_ascii_digit()).collect();
    let pid = pid_digits.parse::<u32>().ok()?;

    let name = if let Some(q_start) = col.find("((\"") {
        let rest = &col[q_start + 3..];
        rest.split('"').next().unwrap_or("").to_string()
    } else {
        String::new()
    };
    Some((pid, name))
}

fn is_dev_server_port(port: u16) -> bool {
    port >= 1024 || matches!(port, 80 | 443 | 3000 | 4000 | 5173 | 8000 | 8080)
}

fn is_local_or_wildcard_addr(addr: &str) -> bool {
    let lower = addr.to_ascii_lowercase();
    if lower == "0.0.0.0" || lower == "::" || lower == "::1" || lower == "*" {
        return true;
    }
    if lower.starts_with("127.") {
        return true;
    }
    if let Some(v4) = lower.strip_prefix("::ffff:") {
        return v4 == "0.0.0.0" || v4.starts_with("127.");
    }
    false
}

fn current_process_uid() -> Option<u32> {
    std::fs::metadata("/proc/self").ok().map(|m| m.uid())
}

fn read_pid_metadata(
    pid: u32,
    expected_uid: u32,
    workspace_norm: &Path,
) -> Option<(String, String, Option<PathBuf>, bool)> {
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    let meta = std::fs::metadata(&proc_dir).ok()?;
    if meta.uid() != expected_uid {
        return None;
    }

    let comm = std::fs::read_to_string(proc_dir.join("comm"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("pid:{pid}"));

    let cmdline = std::fs::read(proc_dir.join("cmdline"))
        .ok()
        .map(|bytes| {
            let parts: Vec<String> = bytes
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect();
            parts.join(" ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| comm.clone());

    let cwd = std::fs::read_link(proc_dir.join("cwd")).ok();
    let matches_workspace = if workspace_norm.as_os_str().is_empty() {
        false
    } else if let Some(ref c) = cwd {
        let cwd_norm = normalize_dir_path(c);
        cwd_norm.starts_with(workspace_norm)
    } else {
        false
    };

    Some((comm, cmdline, cwd, matches_workspace))
}

fn map_inodes_to_owned_pids(wanted_inodes: &HashSet<u64>, expected_uid: u32) -> HashMap<u64, u32> {
    let mut map = HashMap::new();
    if wanted_inodes.is_empty() {
        return map;
    }
    let Ok(proc_entries) = std::fs::read_dir("/proc") else {
        return map;
    };

    for entry in proc_entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.uid() != expected_uid {
            continue;
        }
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = std::fs::read_dir(&fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let Some(target_str) = target.to_str() else {
                continue;
            };
            if let Some(inner) = target_str
                .strip_prefix("socket:[")
                .and_then(|s| s.strip_suffix(']'))
                && let Ok(inode) = inner.parse::<u64>()
                && wanted_inodes.contains(&inode)
            {
                map.entry(inode).or_insert(pid);
            }
        }
    }
    map
}

/// Scans Linux listening TCP sockets owned by the current user that look like local dev servers.
pub(in crate::ui::preview_pane) fn scan_listening_dev_servers(
    workspace_cwd: &Path,
) -> Vec<DevServerEntry> {
    let Some(uid) = current_process_uid() else {
        return Vec::new();
    };
    let workspace_norm = if workspace_cwd.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        normalize_dir_path(workspace_cwd)
    };

    let mut listeners: Vec<(u16, String, u64)> = Vec::new();
    let mut proc_net_ok = false;

    if let Ok(v4) = std::fs::read_to_string("/proc/net/tcp") {
        proc_net_ok = true;
        listeners.extend(parse_proc_net_tcp(&v4, false));
    }
    if let Ok(v6) = std::fs::read_to_string("/proc/net/tcp6") {
        proc_net_ok = true;
        listeners.extend(parse_proc_net_tcp(&v6, true));
    }

    let mut raw_entries: Vec<DevServerEntry> = Vec::new();

    if proc_net_ok {
        let filtered: Vec<(u16, String, u64)> = listeners
            .into_iter()
            .filter(|(port, addr, _)| is_dev_server_port(*port) && is_local_or_wildcard_addr(addr))
            .collect();
        let wanted_inodes: HashSet<u64> = filtered.iter().map(|(_, _, ino)| *ino).collect();
        let inode_pids = map_inodes_to_owned_pids(&wanted_inodes, uid);

        let mut pid_cache: HashMap<u32, Option<(String, String, Option<PathBuf>, bool)>> =
            HashMap::new();

        for (port, addr, inode) in filtered {
            let Some(&pid) = inode_pids.get(&inode) else {
                continue;
            };
            let meta = pid_cache
                .entry(pid)
                .or_insert_with(|| read_pid_metadata(pid, uid, &workspace_norm));
            let Some((process_name, command_line, cwd, matches_workspace)) = meta.clone() else {
                continue;
            };
            raw_entries.push(DevServerEntry {
                pid,
                port,
                addr,
                process_name,
                command_line,
                cwd,
                matches_workspace,
            });
        }
    } else if let Ok(out) = Command::new("ss").args(["-tlnp"]).output()
        && out.status.success()
    {
        let stdout = String::from_utf8_lossy(&out.stdout);
        for (port, addr, proc_info) in parse_ss_tlnp_output(&stdout) {
            if !is_dev_server_port(port) || !is_local_or_wildcard_addr(&addr) {
                continue;
            }
            let Some((pid, ss_name)) = proc_info else {
                continue;
            };
            let Some((comm, command_line, cwd, matches_workspace)) =
                read_pid_metadata(pid, uid, &workspace_norm)
            else {
                continue;
            };
            let process_name = if ss_name.is_empty() { comm } else { ss_name };
            raw_entries.push(DevServerEntry {
                pid,
                port,
                addr,
                process_name,
                command_line,
                cwd,
                matches_workspace,
            });
        }
    }

    // Deduplicate dual-stack bindings (same pid + port) keeping cleaner address (IPv4 preferred)
    let mut deduped: HashMap<(u32, u16), DevServerEntry> = HashMap::new();
    for entry in raw_entries {
        let key = (entry.pid, entry.port);
        match deduped.get(&key) {
            Some(existing) if !existing.addr.contains(':') => {}
            _ => {
                deduped.insert(key, entry);
            }
        }
    }

    let mut result: Vec<DevServerEntry> = deduped.into_values().collect();
    result.sort_by(|a, b| {
        b.matches_workspace
            .cmp(&a.matches_workspace)
            .then_with(|| a.port.cmp(&b.port))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    result
}

/// Safely sends `SIGTERM` to `pid` ONLY if it is not self/PID 1, fits `c_int`, and belongs to the current UID.
pub(in crate::ui::preview_pane) fn terminate_owned_dev_server(pid: u32) -> Result<(), String> {
    if pid <= 1 {
        return Err(i18n::t("preview.servers.err_invalid_pid").to_string());
    }
    let Ok(pid_c) = std::ffi::c_int::try_from(pid) else {
        return Err(i18n::t("preview.servers.err_invalid_pid").to_string());
    };
    if pid == std::process::id() {
        return Err(i18n::t("preview.servers.err_self_pid").to_string());
    }
    let Some(my_uid) = current_process_uid() else {
        return Err(i18n::t("preview.servers.err_uid").to_string());
    };
    let proc_meta = std::fs::metadata(format!("/proc/{pid}"))
        .map_err(|_| i18n::tf("preview.servers.err_exited", &[("pid", &pid.to_string())]))?;
    if proc_meta.uid() != my_uid {
        return Err(i18n::t("preview.servers.err_other_uid").to_string());
    }

    // SAFETY: `pid_c` is positive (> 1, fits `c_int`), != self, owned by current UID, and `LINUX_SIGTERM` is 15.
    let rc = unsafe { kill(pid_c, LINUX_SIGTERM) };
    if rc == 0 {
        Ok(())
    } else {
        Err(i18n::tf(
            "preview.servers.err_sigterm",
            &[
                ("pid", &pid.to_string()),
                ("err", &std::io::Error::last_os_error().to_string()),
            ],
        ))
    }
}

#[derive(Clone)]
pub(in crate::ui::preview_pane) struct DevServersPanel {
    pub root: gtk::Box,
    workspace_cwd: Rc<RefCell<PathBuf>>,
    list_box: gtk::ListBox,
    content_stack: gtk::Stack,
    count_badge: gtk::Label,
    scan_gen: Rc<Cell<u64>>,
    poll_source: Rc<RefCell<Option<glib::SourceId>>>,
    count_callbacks: Rc<RefCell<Vec<Rc<dyn Fn(usize)>>>>,
    last_count: Rc<Cell<Option<usize>>>,
    last_entries: Rc<RefCell<Option<Vec<DevServerEntry>>>>,
    event_handler: PreviewEventHandler,
}

impl DevServersPanel {
    pub fn new(event_handler: PreviewEventHandler) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-sub-bar", "dev-servers-header"])
            .build();

        let icon = gtk::Image::from_icon_name("agy-server-symbolic");
        icon.add_css_class("sidebar-nav-icon");
        let title_lbl = gtk::Label::builder()
            .label(i18n::t("preview.servers.heading"))
            .halign(gtk::Align::Start)
            .css_classes(["caption", "heading"])
            .build();
        let count_badge = gtk::Label::builder()
            .label("0")
            .visible(false)
            .css_classes(["caption", "vscode-section-badge"])
            .build();
        let spacer = gtk::Box::builder().hexpand(true).build();
        let refresh_btn = gtk::Button::builder()
            .icon_name("agy-refresh-symbolic")
            .tooltip_text(i18n::t("preview.servers.refresh_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();

        header.append(&icon);
        header.append(&title_lbl);
        header.append(&count_badge);
        header.append(&spacer);
        header.append(&refresh_btn);

        let list_box = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["navigation-sidebar", "dev-servers-list"])
            .build();

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&list_box)
            .build();

        let empty_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .margin_top(16)
            .margin_bottom(16)
            .margin_start(18)
            .margin_end(18)
            .build();
        let empty_ic = gtk::Image::builder()
            .icon_name("agy-server-symbolic")
            .pixel_size(24)
            .css_classes(["dim-label"])
            .build();
        let empty_title = gtk::Label::builder()
            .label(i18n::t("preview.servers.empty_title"))
            .css_classes(["heading", "caption"])
            .build();
        let empty_desc = gtk::Label::builder()
            .label(i18n::t("preview.servers.empty_desc"))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["dim-label", "caption"])
            .build();
        empty_box.append(&empty_ic);
        empty_box.append(&empty_title);
        empty_box.append(&empty_desc);

        let content_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::None)
            .vexpand(true)
            .hexpand(true)
            .build();
        content_stack.add_named(&empty_box, Some("empty"));
        content_stack.add_named(&scroller, Some("list"));
        content_stack.set_visible_child_name("empty");

        root.append(&header);
        root.append(&content_stack);

        let panel = Self {
            root,
            workspace_cwd: Rc::new(RefCell::new(PathBuf::new())),
            list_box,
            content_stack,
            count_badge,
            scan_gen: Rc::new(Cell::new(0)),
            poll_source: Rc::new(RefCell::new(None)),
            count_callbacks: Rc::new(RefCell::new(Vec::new())),
            last_count: Rc::new(Cell::new(None)),
            last_entries: Rc::new(RefCell::new(None)),
            event_handler,
        };

        {
            let p = panel.clone();
            refresh_btn.connect_clicked(move |_| p.refresh());
        }

        panel.wire_lifecycle();
        panel
    }

    fn wire_lifecycle(&self) {
        {
            let p = self.clone();
            self.root.connect_map(move |_| {
                p.refresh();
                p.start_polling();
            });
        }
        {
            let p = self.clone();
            self.root.connect_unmap(move |_| {
                p.stop_polling();
            });
        }
        {
            let poll_slot = Rc::clone(&self.poll_source);
            self.root.connect_destroy(move |_| {
                if let Some(src) = poll_slot.borrow_mut().take() {
                    src.remove();
                }
            });
        }
    }

    fn start_polling(&self) {
        if self.poll_source.borrow().is_some() {
            return;
        }
        let p = self.clone();
        let root_weak = self.root.downgrade();
        let poll_slot = Rc::clone(&self.poll_source);
        let id = glib::timeout_add_local(Duration::from_secs(DEV_SERVER_POLL_SECS), move || {
            let Some(root_ref) = root_weak.upgrade() else {
                *poll_slot.borrow_mut() = None;
                return glib::ControlFlow::Break;
            };
            if !root_ref.is_mapped() {
                *poll_slot.borrow_mut() = None;
                return glib::ControlFlow::Break;
            }
            p.refresh();
            glib::ControlFlow::Continue
        });
        *self.poll_source.borrow_mut() = Some(id);
    }

    fn stop_polling(&self) {
        if let Some(src) = self.poll_source.borrow_mut().take() {
            src.remove();
        }
    }

    pub fn set_cwd(&self, cwd: &Path) {
        *self.workspace_cwd.borrow_mut() = cwd.to_path_buf();
        if self.root.is_mapped() {
            self.refresh();
        }
    }

    pub fn connect_count_changed<F: Fn(usize) + 'static>(&self, cb: F) {
        self.count_callbacks.borrow_mut().push(Rc::new(cb));
    }

    pub fn refresh(&self) {
        let scan_id = self.scan_gen.get().wrapping_add(1);
        self.scan_gen.set(scan_id);
        let cwd = self.workspace_cwd.borrow().clone();

        let (tx, rx) = async_channel::bounded::<Vec<DevServerEntry>>(1);
        std::thread::spawn(move || {
            let servers = scan_listening_dev_servers(&cwd);
            let _ = tx.send_blocking(servers);
        });

        let p = self.clone();
        let root_weak = self.root.downgrade();
        glib::spawn_future_local(async move {
            let Ok(servers) = rx.recv().await else {
                return;
            };
            if root_weak.upgrade().is_none() || p.scan_gen.get() != scan_id {
                return;
            }
            p.apply_entries(&servers);
        });
    }

    fn apply_entries(&self, servers: &[DevServerEntry]) {
        if self.last_entries.borrow().as_deref() == Some(servers) {
            return;
        }
        *self.last_entries.borrow_mut() = Some(servers.to_vec());

        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }

        let count = servers.len();
        self.count_badge.set_label(&count.to_string());
        self.count_badge.set_visible(count > 0);
        self.content_stack
            .set_visible_child_name(if count > 0 { "list" } else { "empty" });

        for entry in servers {
            self.list_box.append(&self.build_server_row(entry));
        }

        if self.last_count.get() != Some(count) {
            self.last_count.set(Some(count));
            let cbs = self.count_callbacks.borrow().clone();
            for cb in cbs {
                cb(count);
            }
        }
    }

    fn build_server_row(&self, entry: &DevServerEntry) -> gtk::ListBoxRow {
        let row_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .css_classes(["dev-server-row"])
            .build();

        let port_pill = gtk::Label::builder()
            .label(format!(":{}", entry.port))
            .valign(gtk::Align::Center)
            .css_classes(["caption", "monospace", "dev-server-port-pill"])
            .build();
        row_box.append(&port_pill);

        let info_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();

        let top_line = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let proc_lbl = gtk::Label::builder()
            .label(&entry.process_name)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();
        top_line.append(&proc_lbl);

        if entry.matches_workspace {
            let ws_pill = gtk::Label::builder()
                .label(i18n::t("preview.servers.project_badge"))
                .valign(gtk::Align::Center)
                .css_classes(["caption", "dev-server-ws-pill"])
                .build();
            top_line.append(&ws_pill);
        }
        info_col.append(&top_line);

        let sub_text = entry
            .cwd
            .as_deref()
            .map(compact_path)
            .unwrap_or_else(|| entry.addr.clone());
        let sub_lbl = gtk::Label::builder()
            .label(&sub_text)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["caption", "dim-label", "monospace"])
            .build();
        info_col.append(&sub_lbl);

        row_box.append(&info_col);

        let url = format!("http://localhost:{}", entry.port);

        let preview_btn = gtk::Button::builder()
            .icon_name("agy-world-symbolic")
            .tooltip_text(i18n::tf("preview.servers.preview_url_tip", &[("url", &url)]))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        {
            let eh = Rc::clone(&self.event_handler);
            let url_preview = url.clone();
            preview_btn.connect_clicked(move |_| {
                emit_preview_event(&eh, PreviewEvent::OpenWebPreviewUrl(url_preview.clone()));
            });
        }

        let browser_btn = gtk::Button::builder()
            .icon_name("agy-external-link-symbolic")
            .tooltip_text(i18n::tf("preview.servers.open_browser_url_tip", &[("url", &url)]))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        {
            let eh = Rc::clone(&self.event_handler);
            let url_browser = url.clone();
            browser_btn.connect_clicked(move |_| {
                emit_preview_event(&eh, PreviewEvent::OpenUri(url_browser.clone()));
            });
        }

        let copy_btn = gtk::Button::builder()
            .icon_name("agy-copy-symbolic")
            .tooltip_text(i18n::tf("preview.servers.copy_url_tip", &[("url", &url)]))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        {
            let eh = Rc::clone(&self.event_handler);
            let url_copy = url.clone();
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&url_copy);
                }
                emit_preview_event(
                    &eh,
                    PreviewEvent::Toast(i18n::tf(
                        "preview.servers.copied_url_toast",
                        &[("url", &url_copy)],
                    )),
                );
            });
        }

        let stop_btn = gtk::Button::builder()
            .icon_name("agy-circle-x-symbolic")
            .tooltip_text(i18n::tf(
                "preview.servers.stop_pid_tip",
                &[("pid", &entry.pid.to_string())],
            ))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn", "dev-server-stop-btn"])
            .build();
        {
            let p = self.clone();
            let pid = entry.pid;
            let port = entry.port;
            let name = entry.process_name.clone();
            let eh = Rc::clone(&self.event_handler);
            stop_btn.connect_clicked(move |_| {
                match terminate_owned_dev_server(pid) {
                    Ok(()) => {
                        emit_preview_event(
                            &eh,
                            PreviewEvent::Toast(i18n::tf(
                                "preview.servers.stopped_toast",
                                &[("name", &name), ("port", &port.to_string())],
                            )),
                        );
                        p.refresh();
                        let p_delayed = p.clone();
                        glib::timeout_add_local_once(Duration::from_millis(260), move || {
                            p_delayed.refresh();
                        });
                    }
                    Err(err) => {
                        emit_preview_event(&eh, PreviewEvent::Toast(err));
                        p.refresh();
                    }
                }
            });
        }

        row_box.append(&preview_btn);
        row_box.append(&browser_btn);
        row_box.append(&copy_btn);
        row_box.append(&stop_btn);

        let tooltip = format!(
            "{} (PID {})\n{}:{}\n{}",
            entry.process_name, entry.pid, entry.addr, entry.port, entry.command_line
        );
        gtk::ListBoxRow::builder()
            .child(&row_box)
            .activatable(false)
            .tooltip_text(tooltip)
            .build()
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::{
        parse_proc_net_tcp, parse_ss_tlnp_output, scan_listening_dev_servers,
        terminate_owned_dev_server,
    };

    #[test]
    fn parses_proc_net_tcp_v4_and_v6_listen_sockets() {
        let tcp4 = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1435 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555001 1 00000000 100 0 0 10 0
   1: 00000000:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555002 1 00000000 100 0 0 10 0
   2: 0100007F:1435 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 555003 1 00000000 100 0 0 10 0
";
        let parsed4 = parse_proc_net_tcp(tcp4, false);
        assert_eq!(
            parsed4,
            vec![
                (5173, "127.0.0.1".to_string(), 555001),
                (3000, "0.0.0.0".to_string(), 555002),
            ]
        );

        let tcp6 = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 777001 1 00000000 100 0 0 10 0
   1: 00000000000000000000000000000000:1F40 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 777002 1 00000000 100 0 0 10 0
";
        let parsed6 = parse_proc_net_tcp(tcp6, true);
        assert_eq!(
            parsed6,
            vec![
                (8080, "::1".to_string(), 777001),
                (8000, "::".to_string(), 777002),
            ]
        );
    }

    #[test]
    fn parses_ss_tlnp_output_variants() {
        let ss = "\
State   Recv-Q Send-Q Local Address:Port  Peer Address:Port Process
LISTEN  0      511        127.0.0.1:5173       0.0.0.0:*    users:((\"vite\",pid=12345,fd=21))
LISTEN  0      128            [::1]:3000          [::]:*    users:((\"node\",pid=9876,fd=18))
LISTEN  0      128                *:8080             *:*
ESTAB   0      0          127.0.0.1:5173     127.0.0.1:44444
";
        let parsed = parse_ss_tlnp_output(ss);
        assert_eq!(
            parsed,
            vec![
                (5173, "127.0.0.1".into(), Some((12345, "vite".into()))),
                (3000, "::1".into(), Some((9876, "node".into()))),
                (8080, "0.0.0.0".into(), None),
            ]
        );
    }

    #[test]
    fn safely_validates_and_terminates_only_owned_non_self_processes() {
        assert!(terminate_owned_dev_server(0).is_err());
        assert!(terminate_owned_dev_server(1).is_err());
        assert!(terminate_owned_dev_server(std::process::id()).is_err());

        // Spawn a benign sleep child owned by current UID and verify SIGTERM terminates it.
        if let Ok(mut child) = Command::new("sleep").arg("20").spawn() {
            let pid = child.id();
            assert!(terminate_owned_dev_server(pid).is_ok());
            let status = child.wait().unwrap();
            assert!(!status.success());
        }
    }

    #[test]
    fn scan_listening_dev_servers_runs_without_panicking() {
        let cwd = std::env::current_dir().unwrap();
        let servers = scan_listening_dev_servers(&cwd);
        // Workspace-matching servers must appear before non-matching ones, sorted by port.
        let mut saw_non_match = false;
        for s in &servers {
            if !s.matches_workspace {
                saw_non_match = true;
            } else {
                assert!(!saw_non_match);
            }
        }
    }

    #[test]
    fn terminate_rejects_pid_overflow_and_special_pids() {
        assert!(terminate_owned_dev_server(0).is_err());
        assert!(terminate_owned_dev_server(1).is_err());
        assert!(terminate_owned_dev_server(std::process::id()).is_err());
        assert!(terminate_owned_dev_server((i32::MAX as u32) + 1).is_err());
        assert!(terminate_owned_dev_server(u32::MAX).is_err());
    }
}
