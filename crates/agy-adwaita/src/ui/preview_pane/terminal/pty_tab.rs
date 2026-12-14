use std::cell::{Cell, RefCell};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::rc::{Rc, Weak};

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;
use vte4::prelude::*;

use crate::i18n;
use crate::state::{compact_path, folder_display_name};
use crate::ui::preview_pane::{PreviewEvent, PreviewEventHandler, emit_preview_event};

use super::links::attach_link_matcher;
use super::palette::sync_terminal_palette;

const TERMINAL_SCROLLBACK_LINES: std::ffi::c_long = 10_000;
const TAIL_LINE_COUNT: usize = 40;
const SCROLLBACK_READ_ROWS: std::ffi::c_long = 400;

#[cfg(unix)]
const POSIX_SIGHUP: std::ffi::c_int = 1;

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
}

/// Sends `SIGHUP` to a spawned terminal shell (process group first, falling back to PID).
///
/// Used on tab close and shell restart so interactive shells exit cleanly without calling
/// `vte_terminal_set_pty(terminal, NULL)` (which crashes with a NULL dereference in
/// `vte291-gtk4` 0.84.x when a PTY is currently attached).
#[cfg(unix)]
fn terminate_shell_pid(pid: glib::Pid) {
    let raw = pid.0 as std::ffi::c_int;
    let self_pid = std::process::id() as std::ffi::c_int;
    if raw > 1 && raw != self_pid {
        // SAFETY: `raw` is a validated child PID (> 1, != self) and `POSIX_SIGHUP` is 1.
        unsafe {
            if kill(-raw, POSIX_SIGHUP) != 0 {
                kill(raw, POSIX_SIGHUP);
            }
        }
    }
}

#[cfg(not(unix))]
fn terminate_shell_pid(_pid: glib::Pid) {}

/// Resolves the user's interactive shell (`$SHELL`, falling back to `/bin/bash` → `/bin/sh`).
pub fn resolve_user_shell() -> String {
    if let Ok(raw) = std::env::var("SHELL") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = Path::new(trimmed);
            if !trimmed.contains('/') || p.is_file() {
                return trimmed.to_string();
            }
        }
    }
    if Path::new("/bin/bash").is_file() {
        "/bin/bash".to_string()
    } else {
        "/bin/sh".to_string()
    }
}

/// Decodes an OSC 7 `file://[host]/path` URI into a local `PathBuf`.
pub fn decode_file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let slash_idx = rest.find('/')?;
    let encoded_path = &rest[slash_idx..];

    let mut bytes = Vec::with_capacity(encoded_path.len());
    let raw = encoded_path.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(raw[i + 1]), hex_nibble(raw[i + 2]))
        {
            bytes.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        bytes.push(raw[i]);
        i += 1;
    }

    let decoded = String::from_utf8(bytes).ok()?;
    let trimmed = if decoded.len() > 1 {
        decoded.trim_end_matches('/')
    } else {
        decoded.as_str()
    };
    if trimmed.is_empty() || trimmed.contains('\0') {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes a raw `waitpid` status passed by VTE `child-exited` into `(exit_code, display_label)`.
pub fn format_child_exit_status(raw_wait_status: i32) -> (i32, String) {
    let status = ExitStatus::from_raw(raw_wait_status);
    if let Some(code) = status.code() {
        (code, code.to_string())
    } else if let Some(sig) = status.signal() {
        let code = 128 + sig;
        (code, format!("{code} (sig {sig})"))
    } else {
        (raw_wait_status, raw_wait_status.to_string())
    }
}

/// Extracts the last `max_lines` non-empty lines (trailing whitespace trimmed, indentation kept).
pub fn extract_tail_lines(text: &str, max_lines: usize) -> String {
    if max_lines == 0 {
        return String::new();
    }
    let non_empty: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = non_empty.len().saturating_sub(max_lines);
    non_empty[start..].join("\n")
}

/// Formats a concise terminal tab title reflecting folder, optional branch, and exit badge.
pub fn format_terminal_tab_title(
    cwd: &Path,
    branch: Option<&str>,
    exited_code: Option<i32>,
) -> String {
    let folder = folder_display_name(cwd);
    let base = match branch.map(str::trim).filter(|b| !b.is_empty()) {
        Some(b) if b != folder => format!("{folder} · {b}"),
        _ => folder,
    };
    match exited_code {
        Some(code) => format!("{base} [exit {code}]"),
        None => base,
    }
}

#[derive(Clone)]
pub(super) struct PtyTab {
    pub page: adw::TabPage,
    pub terminal: vte4::Terminal,
    pub cwd: Rc<RefCell<PathBuf>>,
    pub initial_cwd: PathBuf,
    pub workspace_cwd: Rc<RefCell<PathBuf>>,
    pub worktree_branch: Option<String>,
    pub exited_code: Rc<Cell<Option<i32>>>,
    exit_bar: gtk::Revealer,
    exit_label: gtk::Label,
    child_pid: Rc<Cell<Option<glib::Pid>>>,
    spawn_cancellable: Rc<RefCell<Option<gio::Cancellable>>>,
    spawn_gen: Rc<Cell<u64>>,
    suppress_exit_signal: Rc<Cell<bool>>,
    event_handler: PreviewEventHandler,
}

#[derive(Clone)]
struct WeakPtyTab {
    page: glib::WeakRef<adw::TabPage>,
    terminal: glib::WeakRef<vte4::Terminal>,
    cwd: Weak<RefCell<PathBuf>>,
    initial_cwd: PathBuf,
    workspace_cwd: Weak<RefCell<PathBuf>>,
    worktree_branch: Option<String>,
    exited_code: Weak<Cell<Option<i32>>>,
    exit_bar: glib::WeakRef<gtk::Revealer>,
    exit_label: glib::WeakRef<gtk::Label>,
    child_pid: Weak<Cell<Option<glib::Pid>>>,
    spawn_cancellable: Weak<RefCell<Option<gio::Cancellable>>>,
    spawn_gen: Weak<Cell<u64>>,
    suppress_exit_signal: Weak<Cell<bool>>,
    event_handler: Weak<RefCell<Option<Rc<dyn Fn(PreviewEvent)>>>>,
}

impl PtyTab {
    fn downgrade(&self) -> WeakPtyTab {
        WeakPtyTab {
            page: self.page.downgrade(),
            terminal: self.terminal.downgrade(),
            cwd: Rc::downgrade(&self.cwd),
            initial_cwd: self.initial_cwd.clone(),
            workspace_cwd: Rc::downgrade(&self.workspace_cwd),
            worktree_branch: self.worktree_branch.clone(),
            exited_code: Rc::downgrade(&self.exited_code),
            exit_bar: self.exit_bar.downgrade(),
            exit_label: self.exit_label.downgrade(),
            child_pid: Rc::downgrade(&self.child_pid),
            spawn_cancellable: Rc::downgrade(&self.spawn_cancellable),
            spawn_gen: Rc::downgrade(&self.spawn_gen),
            suppress_exit_signal: Rc::downgrade(&self.suppress_exit_signal),
            event_handler: Rc::downgrade(&self.event_handler),
        }
    }
}

impl WeakPtyTab {
    fn upgrade(&self) -> Option<PtyTab> {
        Some(PtyTab {
            page: self.page.upgrade()?,
            terminal: self.terminal.upgrade()?,
            cwd: self.cwd.upgrade()?,
            initial_cwd: self.initial_cwd.clone(),
            workspace_cwd: self.workspace_cwd.upgrade()?,
            worktree_branch: self.worktree_branch.clone(),
            exited_code: self.exited_code.upgrade()?,
            exit_bar: self.exit_bar.upgrade()?,
            exit_label: self.exit_label.upgrade()?,
            child_pid: self.child_pid.upgrade()?,
            spawn_cancellable: self.spawn_cancellable.upgrade()?,
            spawn_gen: self.spawn_gen.upgrade()?,
            suppress_exit_signal: self.suppress_exit_signal.upgrade()?,
            event_handler: self.event_handler.upgrade()?,
        })
    }
}

impl PtyTab {
    pub(super) fn new(
        tab_view: &adw::TabView,
        initial_cwd: PathBuf,
        workspace_cwd: Rc<RefCell<PathBuf>>,
        worktree_branch: Option<String>,
        event_handler: PreviewEventHandler,
        on_state_changed: Rc<dyn Fn()>,
        on_find_requested: Rc<dyn Fn()>,
        on_close_tab: Rc<dyn Fn(adw::TabPage)>,
    ) -> Self {
        let effective_cwd = if initial_cwd.as_os_str().is_empty() {
            workspace_cwd.borrow().clone()
        } else {
            initial_cwd
        };
        let cwd_cell = Rc::new(RefCell::new(effective_cwd.clone()));

        let terminal = vte4::Terminal::builder()
            .hexpand(true)
            .vexpand(true)
            .can_focus(true)
            .focusable(true)
            .css_classes(["terminal-vte-view"])
            .build();
        terminal.set_scrollback_lines(TERMINAL_SCROLLBACK_LINES);
        terminal.set_scroll_on_keystroke(true);
        terminal.set_scroll_on_output(false);
        terminal.set_mouse_autohide(true);
        terminal.set_allow_hyperlink(true);
        terminal.set_bold_is_bright(true);
        terminal.set_audible_bell(false);

        sync_terminal_palette(&terminal);
        attach_link_matcher(&terminal, &cwd_cell, &workspace_cwd, &event_handler);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&terminal)
            .build();

        // Quiet inline exit/restart banner shown when child shell exits
        let exit_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .css_classes(["terminal-exit-bar"])
            .build();
        let exit_icon = gtk::Image::from_icon_name("agy-info-circle-symbolic");
        exit_icon.add_css_class("dim-label");
        let exit_label = gtk::Label::builder()
            .label(i18n::t("preview.terminal.shell_exited"))
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        let restart_btn = gtk::Button::builder()
            .label(i18n::t("preview.terminal.restart"))
            .focus_on_click(false)
            .css_classes(["flat", "caption"])
            .build();
        let close_exit_btn = gtk::Button::builder()
            .label(i18n::t("preview.common.close"))
            .focus_on_click(false)
            .css_classes(["flat", "caption"])
            .build();
        exit_row.append(&exit_icon);
        exit_row.append(&exit_label);
        exit_row.append(&restart_btn);
        exit_row.append(&close_exit_btn);

        let exit_bar = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .reveal_child(false)
            .child(&exit_row)
            .build();

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();
        root.append(&scroller);
        root.append(&exit_bar);

        let page = tab_view.append(&root);
        let init_title =
            format_terminal_tab_title(&effective_cwd, worktree_branch.as_deref(), None);
        page.set_title(&init_title);
        page.set_tooltip(&compact_path(&effective_cwd));
        page.set_icon(Some(&gio::ThemedIcon::new("agy-terminal-symbolic")));

        let tab = Self {
            page,
            terminal,
            cwd: cwd_cell,
            initial_cwd: effective_cwd,
            workspace_cwd,
            worktree_branch,
            exited_code: Rc::new(Cell::new(None)),
            exit_bar,
            exit_label,
            child_pid: Rc::new(Cell::new(None)),
            spawn_cancellable: Rc::new(RefCell::new(None)),
            spawn_gen: Rc::new(Cell::new(0)),
            suppress_exit_signal: Rc::new(Cell::new(false)),
            event_handler,
        };

        tab.wire_shortcuts(&on_find_requested);
        tab.wire_context_menu(&on_find_requested);
        tab.wire_signals(&on_state_changed, &restart_btn, &close_exit_btn, &on_close_tab);
        tab.spawn_shell();
        tab
    }

    fn wire_shortcuts(&self, on_find_requested: &Rc<dyn Fn()>) {
        let ctrl = gtk::ShortcutController::new();
        ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        ctrl.set_scope(gtk::ShortcutScope::Local);

        // Ctrl+Shift+C -> copy selection (Ctrl+C passes untouched to PTY!)
        {
            let tab_w = self.downgrade();
            let act = gtk::CallbackAction::new(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.copy_selection();
                }
                glib::Propagation::Stop
            });
            ctrl.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Primary><Shift>c"),
                Some(act),
            ));
        }
        // Ctrl+Shift+V -> paste clipboard
        {
            let tab_w = self.downgrade();
            let act = gtk::CallbackAction::new(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.paste_clipboard();
                }
                glib::Propagation::Stop
            });
            ctrl.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Primary><Shift>v"),
                Some(act),
            ));
        }
        // Ctrl+Shift+F -> open terminal buffer search bar (prevents window sidebar search steal)
        {
            let find_cb = Rc::clone(on_find_requested);
            let act = gtk::CallbackAction::new(move |_, _| {
                find_cb();
                glib::Propagation::Stop
            });
            ctrl.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Primary><Shift>f"),
                Some(act),
            ));
        }
        // Font zoom shortcuts
        {
            let term_w = self.terminal.downgrade();
            let act = gtk::CallbackAction::new(move |_, _| {
                if let Some(term) = term_w.upgrade() {
                    let next = (term.font_scale() + 0.1).min(2.2);
                    term.set_font_scale(next);
                }
                glib::Propagation::Stop
            });
            ctrl.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Primary>plus|<Primary>equal"),
                Some(act),
            ));
        }
        {
            let term_w = self.terminal.downgrade();
            let act = gtk::CallbackAction::new(move |_, _| {
                if let Some(term) = term_w.upgrade() {
                    let next = (term.font_scale() - 0.1).max(0.6);
                    term.set_font_scale(next);
                }
                glib::Propagation::Stop
            });
            ctrl.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Primary>minus"),
                Some(act),
            ));
        }
        {
            let term_w = self.terminal.downgrade();
            let act = gtk::CallbackAction::new(move |_, _| {
                if let Some(term) = term_w.upgrade() {
                    term.set_font_scale(1.0);
                }
                glib::Propagation::Stop
            });
            ctrl.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Primary>0"),
                Some(act),
            ));
        }

        self.terminal.add_controller(ctrl);
    }

    fn wire_context_menu(&self, on_find_requested: &Rc<dyn Fn()>) {
        let group = gio::SimpleActionGroup::new();

        let copy_act = gio::SimpleAction::new("copy", None);
        copy_act.set_enabled(self.terminal.has_selection());
        {
            let tab_w = self.downgrade();
            copy_act.connect_activate(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.copy_selection();
                }
            });
        }

        let paste_act = gio::SimpleAction::new("paste", None);
        {
            let tab_w = self.downgrade();
            paste_act.connect_activate(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.paste_clipboard();
                }
            });
        }

        let send_sel_act = gio::SimpleAction::new("send-selection", None);
        send_sel_act.set_enabled(self.terminal.has_selection());
        {
            let tab_w = self.downgrade();
            send_sel_act.connect_activate(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.send_selection_to_chat();
                }
            });
        }

        let send_tail_act = gio::SimpleAction::new("send-tail", None);
        {
            let tab_w = self.downgrade();
            send_tail_act.connect_activate(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.send_tail_to_chat();
                }
            });
        }

        let find_act = gio::SimpleAction::new("find", None);
        {
            let find_cb = Rc::clone(on_find_requested);
            find_act.connect_activate(move |_, _| find_cb());
        }

        let clear_act = gio::SimpleAction::new("clear", None);
        {
            let tab_w = self.downgrade();
            clear_act.connect_activate(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.clear_buffer();
                }
            });
        }

        let restart_act = gio::SimpleAction::new("restart", None);
        {
            let tab_w = self.downgrade();
            restart_act.connect_activate(move |_, _| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.restart_shell();
                }
            });
        }

        group.add_action(&copy_act);
        group.add_action(&paste_act);
        group.add_action(&send_sel_act);
        group.add_action(&send_tail_act);
        group.add_action(&find_act);
        group.add_action(&clear_act);
        group.add_action(&restart_act);
        self.terminal.insert_action_group("term", Some(&group));

        let copy_sel_sync = copy_act.downgrade();
        let send_sel_sync = send_sel_act.downgrade();
        self.terminal.connect_selection_changed(move |term| {
            let has_sel = term.has_selection();
            if let Some(act) = copy_sel_sync.upgrade() {
                act.set_enabled(has_sel);
            }
            if let Some(act) = send_sel_sync.upgrade() {
                act.set_enabled(has_sel);
            }
        });

        let sec_clip = gio::Menu::new();
        sec_clip.append(Some(i18n::t("preview.terminal.ctx_copy")), Some("term.copy"));
        sec_clip.append(Some(i18n::t("preview.terminal.ctx_paste")), Some("term.paste"));

        let sec_chat = gio::Menu::new();
        sec_chat.append(
            Some(i18n::t("preview.terminal.ctx_send_selection")),
            Some("term.send-selection"),
        );
        sec_chat.append(
            Some(i18n::t("preview.terminal.ctx_send_tail")),
            Some("term.send-tail"),
        );

        let sec_ctrl = gio::Menu::new();
        sec_ctrl.append(Some(i18n::t("preview.terminal.ctx_find")), Some("term.find"));
        sec_ctrl.append(Some(i18n::t("preview.terminal.ctx_clear")), Some("term.clear"));
        sec_ctrl.append(
            Some(i18n::t("preview.terminal.ctx_restart")),
            Some("term.restart"),
        );

        let menu = gio::Menu::new();
        menu.append_section(None, &sec_clip);
        menu.append_section(None, &sec_chat);
        menu.append_section(None, &sec_ctrl);
        self.terminal.set_context_menu_model(Some(&menu));
    }

    fn wire_signals(
        &self,
        on_state_changed: &Rc<dyn Fn()>,
        restart_btn: &gtk::Button,
        close_exit_btn: &gtk::Button,
        on_close_tab: &Rc<dyn Fn(adw::TabPage)>,
    ) {
        {
            let tab_w = self.downgrade();
            let cb = Rc::clone(on_state_changed);
            self.terminal
                .connect_current_directory_uri_changed(move |term| {
                    if let Some(tab) = tab_w.upgrade()
                        && let Some(uri) = term.current_directory_uri()
                        && let Some(path) = decode_file_uri_path(uri.as_str())
                    {
                        *tab.cwd.borrow_mut() = path;
                        tab.sync_page_metadata();
                        cb();
                    }
                });
        }
        {
            let cb = Rc::clone(on_state_changed);
            self.terminal.connect_selection_changed(move |_| cb());
        }
        {
            let tab_w = self.downgrade();
            let cb = Rc::clone(on_state_changed);
            self.terminal.connect_child_exited(move |_term, raw_status| {
                let Some(tab) = tab_w.upgrade() else {
                    return;
                };
                if tab.suppress_exit_signal.get() {
                    return;
                }
                tab.child_pid.set(None);
                let (code, code_label) = format_child_exit_status(raw_status);
                tab.exited_code.set(Some(code));
                tab.exit_label.set_label(&i18n::tf(
                    "preview.terminal.process_exited_code",
                    &[("code", &code_label)],
                ));
                tab.exit_bar.set_reveal_child(true);
                tab.sync_page_metadata();
                cb();
            });
        }
        {
            let tab_w = self.downgrade();
            restart_btn.connect_clicked(move |_| {
                if let Some(tab) = tab_w.upgrade() {
                    tab.restart_shell();
                }
            });
        }
        {
            let page_w = self.page.downgrade();
            let close_cb = Rc::clone(on_close_tab);
            close_exit_btn.connect_clicked(move |_| {
                if let Some(page) = page_w.upgrade() {
                    close_cb(page);
                }
            });
        }
    }

    pub(super) fn sync_page_metadata(&self) {
        let cwd = self.cwd.borrow();
        let branch = if *cwd == self.initial_cwd {
            self.worktree_branch.as_deref()
        } else {
            None
        };
        let title = format_terminal_tab_title(&cwd, branch, self.exited_code.get());
        self.page.set_title(&title);
        self.page.set_tooltip(&compact_path(&cwd));
    }

    pub(super) fn spawn_shell(&self) {
        let next_gen = self.spawn_gen.get().wrapping_add(1);
        self.spawn_gen.set(next_gen);

        if let Some(prev) = self.spawn_cancellable.borrow_mut().take() {
            prev.cancel();
        }
        let cancellable = gio::Cancellable::new();
        *self.spawn_cancellable.borrow_mut() = Some(cancellable.clone());

        self.exited_code.set(None);
        self.exit_bar.set_reveal_child(false);
        self.sync_page_metadata();

        let shell = resolve_user_shell();
        let spawn_dir = self.resolved_spawn_dir();
        let spawn_dir_str = spawn_dir.to_string_lossy().into_owned();
        let envv = ["TERM=xterm-256color", "COLORTERM=truecolor"];
        let argv = [shell.as_str()];
        let shell_for_cb = shell.clone();
        let dir_for_cb = spawn_dir_str.clone();

        let tab_w = self.downgrade();
        self.terminal.spawn_async(
            vte4::PtyFlags::DEFAULT,
            Some(&spawn_dir_str),
            &argv,
            &envv,
            glib::SpawnFlags::SEARCH_PATH,
            || {},
            -1,
            Some(&cancellable),
            move |res| {
                let Some(tab) = tab_w.upgrade() else {
                    if let Ok(pid) = res {
                        terminate_shell_pid(pid);
                    }
                    return;
                };
                if tab.spawn_gen.get() != next_gen {
                    if let Ok(pid) = res {
                        terminate_shell_pid(pid);
                    }
                    return;
                }
                tab.spawn_cancellable.borrow_mut().take();
                tab.suppress_exit_signal.set(false);
                match res {
                    Ok(pid) => {
                        tab.child_pid.set(Some(pid));
                    }
                    Err(err) => {
                        tab.child_pid.set(None);
                        if err.matches(gio::IOErrorEnum::Cancelled) {
                            return;
                        }
                        tracing::warn!(%err, shell = %shell_for_cb, cwd = %dir_for_cb, "Failed to spawn terminal PTY");
                        tab.exited_code.set(Some(1));
                        tab.exit_label.set_label(&i18n::tf(
                            "preview.terminal.spawn_failed_lbl",
                            &[("shell", &shell_for_cb), ("err", &err.to_string())],
                        ));
                        tab.exit_bar.set_reveal_child(true);
                        tab.sync_page_metadata();
                        emit_preview_event(
                            &tab.event_handler,
                            PreviewEvent::Toast(i18n::tf(
                                "preview.terminal.spawn_failed_toast",
                                &[("err", &err.to_string())],
                            )),
                        );
                    }
                }
            },
        );
    }

    fn resolved_spawn_dir(&self) -> PathBuf {
        let tab_dir = self.cwd.borrow().clone();
        if tab_dir.is_dir() {
            return tab_dir;
        }
        let ws_dir = self.workspace_cwd.borrow().clone();
        if ws_dir.is_dir() {
            *self.cwd.borrow_mut() = ws_dir.clone();
            return ws_dir;
        }
        if let Ok(home) = std::env::var("HOME") {
            let p = PathBuf::from(home);
            if p.is_dir() {
                return p;
            }
        }
        PathBuf::from("/")
    }

    pub(super) fn restart_shell(&self) {
        // Keep exit-signal suppressed until the new shell spawns so the departing
        // shell's asynchronous `child-exited` cannot flash the exited banner.
        // Do NOT call `self.terminal.set_pty(None)`: `vte291-gtk4` 0.84.x has a NULL
        // dereference in `vte_terminal_set_pty(term, NULL)`. `spawn_shell()` replaces
        // the PTY atomically with a fresh non-NULL `VtePty`.
        self.suppress_exit_signal.set(true);
        if let Some(prev) = self.spawn_cancellable.borrow_mut().take() {
            prev.cancel();
        }
        if let Some(pid) = self.child_pid.take() {
            terminate_shell_pid(pid);
        }
        self.terminal.reset(true, true);
        self.spawn_shell();
        self.focus();
    }

    pub(super) fn clear_buffer(&self) {
        self.terminal.reset(true, true);
    }

    pub(super) fn copy_selection(&self) {
        if self.terminal.has_selection() {
            self.terminal.copy_clipboard_format(vte4::Format::Text);
        }
    }

    pub(super) fn paste_clipboard(&self) {
        self.terminal.paste_clipboard();
    }

    pub(super) fn has_selection(&self) -> bool {
        self.terminal.has_selection()
    }

    pub(super) fn send_selection_to_chat(&self) {
        if self.terminal.has_selection()
            && let Some(selected) = self.terminal.text_selected(vte4::Format::Text)
        {
            let output = selected.trim_end().to_string();
            if !output.trim().is_empty() {
                emit_preview_event(
                    &self.event_handler,
                    PreviewEvent::AttachTerminalOutput {
                        command: i18n::t("preview.terminal.ctx_source_selection").to_string(),
                        output,
                    },
                );
                return;
            }
        }
        emit_preview_event(
            &self.event_handler,
            PreviewEvent::Toast(i18n::t("preview.terminal.select_text_toast").to_string()),
        );
    }

    pub(super) fn send_tail_to_chat(&self) {
        let raw = self.read_recent_buffer_text();
        let output = extract_tail_lines(&raw, TAIL_LINE_COUNT);
        if output.is_empty() {
            emit_preview_event(
                &self.event_handler,
                PreviewEvent::Toast(i18n::t("preview.terminal.empty_buffer_toast").to_string()),
            );
            return;
        }
        emit_preview_event(
            &self.event_handler,
            PreviewEvent::AttachTerminalOutput {
                command: i18n::tn("preview.terminal.ctx_tail", TAIL_LINE_COUNT),
                output,
            },
        );
    }

    fn read_recent_buffer_text(&self) -> String {
        let (_col, cursor_row) = self.terminal.cursor_position();
        let vadj_bounds = self
            .terminal
            .vadjustment()
            .map(|adj| (adj.lower() as std::ffi::c_long, adj.upper() as std::ffi::c_long));
        let end_row = vadj_bounds
            .map(|(_, upper)| upper.max(cursor_row))
            .unwrap_or_else(|| cursor_row + self.terminal.row_count());
        let start_row = vadj_bounds
            .map(|(lower, _)| lower.max(end_row - SCROLLBACK_READ_ROWS))
            .unwrap_or_else(|| (end_row - SCROLLBACK_READ_ROWS).max(0));
        let end_col = (self.terminal.column_count() - 1).max(0);

        let (range_text, _) = self.terminal.text_range_format(
            vte4::Format::Text,
            start_row,
            0,
            end_row,
            end_col,
        );
        if let Some(txt) = range_text
            && !txt.trim().is_empty()
        {
            return txt.to_string();
        }
        self.terminal
            .text_format(vte4::Format::Text)
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    pub(super) fn apply_search(&self, regex: Option<&vte4::Regex>) {
        self.terminal.search_set_wrap_around(true);
        self.terminal.search_set_regex(regex, 0);
    }

    pub(super) fn search_next(&self) -> bool {
        self.terminal.search_find_next()
    }

    pub(super) fn search_previous(&self) -> bool {
        self.terminal.search_find_previous()
    }

    pub(super) fn focus(&self) {
        let term_w = self.terminal.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(term) = term_w.upgrade() {
                term.grab_focus();
            }
        });
    }

    pub(super) fn shutdown(&self) {
        self.spawn_gen.set(self.spawn_gen.get().wrapping_add(1));
        self.suppress_exit_signal.set(true);
        if let Some(prev) = self.spawn_cancellable.borrow_mut().take() {
            prev.cancel();
        }
        if let Some(pid) = self.child_pid.take() {
            terminate_shell_pid(pid);
        }
        // Do NOT call `self.terminal.set_pty(None)`: `vte291-gtk4` 0.84.x dereferences
        // NULL inside `vte_terminal_set_pty(term, NULL)`. VTE's widget destructor runs
        // `Terminal::terminate_child()` and `Terminal::unset_pty(false)` safely on dispose.
        self.terminal.insert_action_group("term", gio::ActionGroup::NONE);
        self.terminal.set_context_menu_model(gio::MenuModel::NONE);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        decode_file_uri_path, extract_tail_lines, format_child_exit_status,
        format_terminal_tab_title, resolve_user_shell,
    };

    #[test]
    fn resolves_non_empty_user_shell() {
        let shell = resolve_user_shell();
        assert!(!shell.trim().is_empty());
    }

    #[test]
    fn extracts_last_n_non_empty_lines_preserving_indentation() {
        let input = "\n   \nline 1  \n\n    indented 2\nline 3\n  \n\n";
        assert_eq!(extract_tail_lines(input, 40), "line 1\n    indented 2\nline 3");
        assert_eq!(extract_tail_lines(input, 2), "    indented 2\nline 3");
        assert_eq!(extract_tail_lines(input, 0), "");
        assert_eq!(extract_tail_lines("   \n\t\n", 40), "");

        let many: String = (1..=60).map(|i| format!("row {i}\n")).collect();
        let tail = extract_tail_lines(&many, 40);
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), 40);
        assert_eq!(lines[0], "row 21");
        assert_eq!(lines[39], "row 60");
    }

    #[test]
    fn decodes_osc7_file_uris() {
        assert_eq!(
            decode_file_uri_path("file:///home/user/project"),
            Some("/home/user/project".into())
        );
        assert_eq!(
            decode_file_uri_path("file://fedora/home/user/my%20repo/"),
            Some("/home/user/my repo".into())
        );
        assert_eq!(decode_file_uri_path("file:///"), Some("/".into()));
        assert_eq!(decode_file_uri_path("https://example.com/a"), None);
    }

    #[test]
    fn decodes_waitpid_status_and_formats_tab_titles() {
        assert_eq!(format_child_exit_status(0), (0, "0".into()));
        assert_eq!(format_child_exit_status(1 << 8), (1, "1".into()));
        assert_eq!(format_child_exit_status(127 << 8), (127, "127".into()));
        assert_eq!(format_child_exit_status(9), (137, "137 (sig 9)".into()));

        assert_eq!(
            format_terminal_tab_title(Path::new("/tmp/agy"), Some("feat"), None),
            "agy · feat"
        );
        assert_eq!(
            format_terminal_tab_title(Path::new("/tmp/feat"), Some("feat"), None),
            "feat"
        );
        assert_eq!(
            format_terminal_tab_title(Path::new("/tmp/agy"), None, Some(2)),
            "agy [exit 2]"
        );
    }
}
