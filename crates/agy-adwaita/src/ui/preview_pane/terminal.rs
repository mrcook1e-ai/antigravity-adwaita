use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::state::compact_path;

use super::{PreviewEvent, PreviewEventHandler, PreviewPane, emit_preview_event};

pub(super) struct TerminalPanelWidgets {
    pub root: gtk::Box,
    pub drawer_title: gtk::Box,
    pub drawer_close_btn: gtk::Button,
    pub cwd_label: gtk::Label,
    pub output_view: gtk::TextView,
    pub scroller: gtk::ScrolledWindow,
    pub entry: gtk::Entry,
    pub run_btn: gtk::Button,
    pub spinner: adw::Spinner,
    pub attach_btn: gtk::Button,
    pub clear_btn: gtk::Button,
}

pub(super) fn build_terminal_panel() -> TerminalPanelWidgets {
    let term_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .build();

    let term_hdr = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar"])
        .build();

    let drawer_title = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let drawer_icon = gtk::Image::from_icon_name("agy-terminal-symbolic");
    drawer_icon.add_css_class("sidebar-nav-icon");
    let drawer_lbl = gtk::Label::builder()
        .label("Терминал")
        .css_classes(["caption", "heading"])
        .build();
    let drawer_sep = gtk::Label::builder()
        .label("·")
        .css_classes(["caption", "dim-label"])
        .build();
    drawer_title.append(&drawer_icon);
    drawer_title.append(&drawer_lbl);
    drawer_title.append(&drawer_sep);

    let term_cwd_label = gtk::Label::builder()
        .label("~")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["caption", "monospace", "dim-label"])
        .build();
    let term_spinner = adw::Spinner::new();
    term_spinner.set_visible(false);
    let term_attach_btn = gtk::Button::builder()
        .label("В контекст")
        .tooltip_text("Прикрепить последний вывод к сообщению")
        .focus_on_click(false)
        .visible(false)
        .css_classes(["flat", "caption"])
        .build();
    let term_clear_btn = gtk::Button::builder()
        .icon_name("edit-clear-all-symbolic")
        .tooltip_text("Очистить вывод терминала")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let drawer_close_btn = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Скрыть терминал (Ctrl+`)")
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();

    term_hdr.append(&drawer_title);
    term_hdr.append(&term_cwd_label);
    term_hdr.append(&term_spinner);
    term_hdr.append(&term_attach_btn);
    term_hdr.append(&term_clear_btn);
    term_hdr.append(&drawer_close_btn);

    let term_output_view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .css_classes(["preview-output-view"])
        .build();
    term_output_view
        .buffer()
        .set_text("Введите команду ниже (например `cargo test` или `git log -n 5`).\n");

    let term_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&term_output_view)
        .build();

    let term_input_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .margin_top(6)
        .margin_bottom(8)
        .margin_start(8)
        .margin_end(8)
        .build();
    let term_prompt = gtk::Label::builder()
        .label("$")
        .css_classes(["monospace", "heading", "dim-label"])
        .build();
    let term_entry = gtk::Entry::builder()
        .placeholder_text("Команда в папке проекта…")
        .hexpand(true)
        .css_classes(["monospace"])
        .build();
    let term_run_btn = gtk::Button::builder()
        .icon_name("media-playback-start-symbolic")
        .tooltip_text("Выполнить (Enter)")
        .focus_on_click(false)
        .css_classes(["flat", "circular"])
        .build();
    term_input_row.append(&term_prompt);
    term_input_row.append(&term_entry);
    term_input_row.append(&term_run_btn);

    term_box.append(&term_hdr);
    term_box.append(&term_scroller);
    term_box.append(&term_input_row);

    TerminalPanelWidgets {
        root: term_box,
        drawer_title,
        drawer_close_btn,
        cwd_label: term_cwd_label,
        output_view: term_output_view,
        scroller: term_scroller,
        entry: term_entry,
        run_btn: term_run_btn,
        spinner: term_spinner,
        attach_btn: term_attach_btn,
        clear_btn: term_clear_btn,
    }
}

pub(super) fn wire_terminal_panel(
    widgets: &TerminalPanelWidgets,
    term_last_output: &Rc<RefCell<Option<(String, String)>>>,
    event_handler: &PreviewEventHandler,
) {
    let term_history: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let term_hist_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let dispatch_term = {
        let entry = widgets.entry.clone();
        let sp = widgets.spinner.clone();
        let eh_run = Rc::clone(event_handler);
        let hist = Rc::clone(&term_history);
        let hidx = Rc::clone(&term_hist_idx);
        Rc::new(move || {
            let cmd = entry.text().trim().to_string();
            if cmd.is_empty() {
                return;
            }
            entry.set_text("");
            hidx.set(None);
            {
                let mut h = hist.borrow_mut();
                if h.last().map(String::as_str) != Some(cmd.as_str()) {
                    h.push(cmd.clone());
                }
            }
            sp.set_visible(true);
            emit_preview_event(&eh_run, PreviewEvent::RunTerminal(cmd));
        })
    };
    {
        let d = Rc::clone(&dispatch_term);
        widgets.entry.connect_activate(move |_| d());
    }
    {
        let d = Rc::clone(&dispatch_term);
        widgets.run_btn.connect_clicked(move |_| d());
    }
    {
        let hist = Rc::clone(&term_history);
        let hidx = Rc::clone(&term_hist_idx);
        let entry_c = widgets.entry.clone();
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            let h = hist.borrow();
            if h.is_empty() {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Up => {
                    let next = match hidx.get() {
                        None => h.len().saturating_sub(1),
                        Some(i) => i.saturating_sub(1),
                    };
                    hidx.set(Some(next));
                    if let Some(cmd) = h.get(next) {
                        entry_c.set_text(cmd);
                        entry_c.set_position(-1);
                    }
                    glib::Propagation::Stop
                }
                gdk::Key::Down => {
                    if let Some(i) = hidx.get() {
                        if i + 1 < h.len() {
                            hidx.set(Some(i + 1));
                            entry_c.set_text(&h[i + 1]);
                            entry_c.set_position(-1);
                        } else {
                            hidx.set(None);
                            entry_c.set_text("");
                        }
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        widgets.entry.add_controller(key_ctrl);
    }
    {
        let tv = widgets.output_view.clone();
        let last_ref = Rc::clone(term_last_output);
        let att_btn = widgets.attach_btn.clone();
        widgets.clear_btn.connect_clicked(move |_| {
            tv.buffer().set_text("");
            *last_ref.borrow_mut() = None;
            att_btn.set_visible(false);
        });
    }
    {
        let last_ref = Rc::clone(term_last_output);
        let eh_att = Rc::clone(event_handler);
        widgets.attach_btn.connect_clicked(move |_| {
            if let Some((cmd, out)) = last_ref.borrow().clone() {
                emit_preview_event(
                    &eh_att,
                    PreviewEvent::AttachTerminalOutput {
                        command: cmd,
                        output: out,
                    },
                );
            }
        });
    }
}

impl PreviewPane {
    pub fn set_terminal_cwd(&self, cwd: &Path) {
        self.term_cwd_label.set_label(&compact_path(cwd));
    }

    pub fn append_terminal_output(&self, command: &str, output: &str, failed: bool) {
        self.term_spinner.set_visible(false);
        let buf = self.term_output_view.buffer();
        let mut end = buf.end_iter();
        let prefix = if buf.char_count() > 0 { "\n" } else { "" };
        let status_tag = if failed { " [err]" } else { "" };
        buf.insert(&mut end, &format!("{prefix}$ {command}{status_tag}\n{output}\n"));
        *self.term_last_output.borrow_mut() = Some((command.to_string(), output.to_string()));
        self.term_attach_btn.set_visible(true);

        let adj = self.term_scroller.vadjustment();
        glib::idle_add_local_once(move || {
            let target = (adj.upper() - adj.page_size()).max(0.0);
            adj.set_value(target);
        });
    }
}
