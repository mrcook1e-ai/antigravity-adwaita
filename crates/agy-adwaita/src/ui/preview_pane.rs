use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use similar::TextDiff;

use crate::state::{
    GitFileChange, GitRepoInfo, PreviewItem, PreviewObjectKind, RightModuleId, RightPaneLayout,
    SubagentItem, SubagentStatus, TodoItem, TodoStatus, compact_path, folder_display_name,
    truncate_chars,
};
use crate::ui::code_block::build_source_view;
use crate::ui::markdown::{MarkdownCallbacks, MarkdownView};

const MAX_PREVIEW_FILE_BYTES: u64 = 512 * 1024;

#[derive(Clone)]
struct ModulePanel {
    frame: gtk::Box,
    header: gtk::Box,
    chevron: gtk::Image,
    badge_label: gtk::Label,
    up_btn: gtk::Button,
    down_btn: gtk::Button,
    focus_btn: gtk::Button,
    body: gtk::Widget,
    tab_btn: gtk::ToggleButton,
    tab_badge: gtk::Label,
}

/// Right-hand VS Code-style Modular Auxiliary Sidebar:
/// - Compact icon activity rail with live count badges (no overflowing labels)
/// - Two layout modes:
///   1. **Модульный стек (как в VS Code)**: multiple collapsible panels stacked vertically with
///      draggable `gtk::Paned` splitters, `↑`/`↓` reorder buttons, and per-module hide/focus controls.
///   2. **Вкладки**: single focused module filling the entire height.
/// - Draggable left-edge resize handle for adjusting sidebar width smoothly.
#[derive(Clone)]
pub struct PreviewPane {
    root: gtk::Box,
    modules_host: gtk::Box,
    mode_btn: gtk::Button,
    modules_menu_box: gtk::Box,
    modules: Rc<RefCell<HashMap<RightModuleId, ModulePanel>>>,
    layout: Rc<RefCell<RightPaneLayout>>,
    active_module: Rc<Cell<RightModuleId>>,
    suppress_layout_events: Rc<Cell<bool>>,
    preview_container: gtk::Box,
    objects_list: gtk::ListBox,
    objects_empty: gtk::Box,
    git_branch_label: gtk::Label,
    git_list: gtk::ListBox,
    git_empty: gtk::Box,
    git_changes: Rc<RefCell<Vec<GitFileChange>>>,
    agent_empty: gtk::Box,
    agent_todo_section: gtk::Box,
    agent_todo_hdr: gtk::Label,
    agent_todo_box: gtk::Box,
    agent_subagents_section: gtk::Box,
    agent_subagents_hdr: gtk::Label,
    agent_subagents_list: gtk::ListBox,
    agent_subagents: Rc<RefCell<Vec<SubagentItem>>>,
    term_cwd_label: gtk::Label,
    term_output_view: gtk::TextView,
    term_scroller: gtk::ScrolledWindow,
    term_entry: gtk::Entry,
    term_spinner: adw::Spinner,
    term_last_output: Rc<RefCell<Option<(String, String)>>>,
    term_attach_btn: gtk::Button,
    items: Rc<RefCell<Vec<PreviewItem>>>,
    current_id: Rc<RefCell<Option<String>>>,
    code_line_numbers: Rc<Cell<bool>>,
    on_toast: Rc<dyn Fn(&str)>,
    on_open_file: Rc<dyn Fn(PathBuf)>,
    on_open_uri: Rc<dyn Fn(&str)>,
    on_refresh_git: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_open_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>>,
    on_stage_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>>,
    on_revert_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>>,
    on_attach_git_diff: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_open_subagent: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>>,
    on_run_terminal: Rc<RefCell<Option<Box<dyn Fn(String)>>>>,
    on_attach_terminal_output: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>>,
    on_layout_changed: Rc<RefCell<Option<Box<dyn Fn(RightPaneLayout)>>>>,
    on_resize_drag: Rc<RefCell<Option<Box<dyn Fn(f64, bool)>>>>,
}

impl PreviewPane {
    pub fn new<FClose, FToast, FOpenFile, FOpenUri>(
        on_close: FClose,
        on_toast: FToast,
        on_open_file: FOpenFile,
        on_open_uri: FOpenUri,
        code_line_numbers: Rc<Cell<bool>>,
    ) -> Self
    where
        FClose: Fn() + 'static,
        FToast: Fn(&str) + 'static,
        FOpenFile: Fn(PathBuf) + 'static,
        FOpenUri: Fn(&str) + 'static,
    {
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .show_title(false)
            .css_classes(["flat", "sidebar-headerbar"])
            .build();

        let tabs_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();

        let make_icon_tab = |id: RightModuleId, group: Option<&gtk::ToggleButton>| -> (gtk::ToggleButton, gtk::Label) {
            let inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(3)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(id.icon_name());
            let badge = gtk::Label::builder()
                .label("")
                .visible(false)
                .css_classes(["caption", "vscode-rail-badge"])
                .build();
            inner.append(&ic);
            inner.append(&badge);

            let btn = gtk::ToggleButton::builder()
                .child(&inner)
                .tooltip_text(id.title())
                .focus_on_click(false)
                .css_classes(["flat", "preview-icon-tab"])
                .build();
            if let Some(g) = group {
                btn.set_group(Some(g));
            }
            tabs_box.append(&btn);
            (btn, badge)
        };

        let (tab_preview_btn, badge_preview) = make_icon_tab(RightModuleId::Preview, None);
        tab_preview_btn.set_active(true);
        let (tab_git_btn, badge_git) = make_icon_tab(RightModuleId::Git, Some(&tab_preview_btn));
        let (tab_agent_btn, badge_agent) = make_icon_tab(RightModuleId::Agent, Some(&tab_preview_btn));
        let (tab_objects_btn, badge_objects) = make_icon_tab(RightModuleId::Objects, Some(&tab_preview_btn));
        let (tab_term_btn, badge_term) = make_icon_tab(RightModuleId::Terminal, Some(&tab_preview_btn));

        header.pack_start(&tabs_box);

        let mode_btn = gtk::Button::builder()
            .icon_name("view-paged-symbolic")
            .tooltip_text("Переключить режим: Модульный стек (VS Code) / Вкладки")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();

        let modules_menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .width_request(216)
            .build();
        let modules_popover = gtk::Popover::builder()
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["composer-ac-popover"])
            .child(&modules_menu_box)
            .build();
        let modules_menu_btn = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .popover(&modules_popover)
            .tooltip_text("Настроить модули правой панели")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();

        let close_btn = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Скрыть правую панель (Ctrl+Shift+I)")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();
        close_btn.connect_clicked(move |_| on_close());

        header.pack_end(&close_btn);
        header.pack_end(&modules_menu_btn);
        header.pack_end(&mode_btn);

        // Page 1: Active object preview
        let preview_container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();

        // Page 2: Session objects list
        let objects_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .vexpand(true)
            .build();

        let objects_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar", "preview-objects-list"])
            .build();

        let objects_empty = build_empty_placeholder(
            "view-reveal-symbolic",
            "Объектов пока нет",
            "Изменённые файлы, diff, код и выводы команд этого чата появятся здесь автоматически.",
        );

        let objects_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&objects_list)
            .build();

        objects_box.append(&objects_empty);
        objects_box.append(&objects_scroll);

        // Page 3: Git repository status & file diffs
        let git_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .vexpand(true)
            .build();

        let git_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["preview-meta-bar"])
            .build();
        let git_branch_label = gtk::Label::builder()
            .label("Нет Git-репозитория")
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "heading"])
            .build();
        let git_attach_btn = gtk::Button::builder()
            .icon_name("mail-attachment-symbolic")
            .tooltip_text("Прикрепить git diff к следующему сообщению")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();
        let git_refresh_btn = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Обновить git status")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();
        git_hdr.append(&git_branch_label);
        git_hdr.append(&git_attach_btn);
        git_hdr.append(&git_refresh_btn);

        let git_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar", "preview-objects-list"])
            .build();

        let git_empty = build_empty_placeholder(
            "folder-symbolic",
            "Нет изменений Git",
            "В текущем рабочем дереве нет изменённых или неотслеживаемых файлов.",
        );

        let git_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&git_list)
            .build();

        git_box.append(&git_hdr);
        git_box.append(&git_empty);
        git_box.append(&git_scroll);

        // Page 4: Agent Todo checklist & spawned subagents
        let agent_content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(10)
            .margin_bottom(14)
            .margin_start(10)
            .margin_end(10)
            .vexpand(true)
            .build();

        let agent_empty = build_empty_placeholder(
            "view-list-symbolic",
            "Нет задач и субагентов",
            "План шагов (Todo) и запущенные субагенты активной сессии появятся здесь.",
        );

        let agent_todo_section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .visible(false)
            .build();
        let agent_todo_hdr = gtk::Label::builder()
            .label("План агента")
            .halign(gtk::Align::Start)
            .css_classes(["caption", "heading", "dim-label"])
            .build();
        let agent_todo_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["plan-box"])
            .build();
        agent_todo_section.append(&agent_todo_hdr);
        agent_todo_section.append(&agent_todo_box);

        let agent_subagents_section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .visible(false)
            .build();
        let agent_subagents_hdr = gtk::Label::builder()
            .label("Субагенты")
            .halign(gtk::Align::Start)
            .css_classes(["caption", "heading", "dim-label"])
            .build();
        let agent_subagents_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["navigation-sidebar", "preview-objects-list"])
            .build();
        agent_subagents_section.append(&agent_subagents_hdr);
        agent_subagents_section.append(&agent_subagents_list);

        agent_content.append(&agent_empty);
        agent_content.append(&agent_todo_section);
        agent_content.append(&agent_subagents_section);

        let agent_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .child(&agent_content)
            .build();

        // Page 5: Embedded Project Terminal (shell runner with history & output attachment)
        let term_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .build();

        let term_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .css_classes(["preview-meta-bar"])
            .build();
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
            .css_classes(["flat", "circular"])
            .build();
        term_hdr.append(&term_cwd_label);
        term_hdr.append(&term_spinner);
        term_hdr.append(&term_attach_btn);
        term_hdr.append(&term_clear_btn);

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

        // Build modular collapsible frames around each of the 5 module bodies
        let build_module_panel = |id: RightModuleId,
                                  body: gtk::Widget,
                                  tab_btn: gtk::ToggleButton,
                                  tab_badge: gtk::Label|
         -> ModulePanel {
            let frame = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(0)
                .vexpand(true)
                .hexpand(true)
                .build();

            let hdr = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(4)
                .valign(gtk::Align::Center)
                .css_classes(["vscode-section-header"])
                .build();

            let chevron = gtk::Image::from_icon_name("pan-down-symbolic");
            chevron.add_css_class("dim-label");
            let icon = gtk::Image::from_icon_name(id.icon_name());
            icon.add_css_class("sidebar-nav-icon");
            let title_lbl = gtk::Label::builder()
                .label(id.title())
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "heading"])
                .build();
            let badge_label = gtk::Label::builder()
                .label("")
                .visible(false)
                .css_classes(["caption", "vscode-section-badge"])
                .build();

            let toggle_inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .valign(gtk::Align::Center)
                .hexpand(true)
                .build();
            toggle_inner.append(&chevron);
            toggle_inner.append(&icon);
            toggle_inner.append(&title_lbl);
            toggle_inner.append(&badge_label);

            let toggle_btn = gtk::Button::builder()
                .child(&toggle_inner)
                .hexpand(true)
                .focus_on_click(false)
                .css_classes(["flat", "vscode-section-toggle"])
                .build();

            let up_btn = gtk::Button::builder()
                .icon_name("go-up-symbolic")
                .tooltip_text("Переместить модуль выше")
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let down_btn = gtk::Button::builder()
                .icon_name("go-down-symbolic")
                .tooltip_text("Переместить модуль ниже")
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let focus_btn = gtk::Button::builder()
                .icon_name("view-fullscreen-symbolic")
                .tooltip_text("Развернуть только этот модуль (режим вкладок)")
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            let hide_btn = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .tooltip_text("Скрыть модуль (можно вернуть в меню ⋮)")
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();

            hdr.append(&toggle_btn);
            hdr.append(&up_btn);
            hdr.append(&down_btn);
            hdr.append(&focus_btn);
            hdr.append(&hide_btn);

            frame.append(&hdr);
            frame.append(&body);

            ModulePanel {
                frame,
                header: hdr,
                chevron,
                badge_label,
                up_btn,
                down_btn,
                focus_btn,
                body,
                tab_btn,
                tab_badge,
            }
        };

        let mut mod_map = HashMap::new();
        mod_map.insert(
            RightModuleId::Preview,
            build_module_panel(
                RightModuleId::Preview,
                preview_container.clone().upcast(),
                tab_preview_btn.clone(),
                badge_preview,
            ),
        );
        mod_map.insert(
            RightModuleId::Objects,
            build_module_panel(
                RightModuleId::Objects,
                objects_box.upcast(),
                tab_objects_btn.clone(),
                badge_objects,
            ),
        );
        mod_map.insert(
            RightModuleId::Git,
            build_module_panel(
                RightModuleId::Git,
                git_box.upcast(),
                tab_git_btn.clone(),
                badge_git,
            ),
        );
        mod_map.insert(
            RightModuleId::Agent,
            build_module_panel(
                RightModuleId::Agent,
                agent_scroll.upcast(),
                tab_agent_btn.clone(),
                badge_agent,
            ),
        );
        mod_map.insert(
            RightModuleId::Terminal,
            build_module_panel(
                RightModuleId::Terminal,
                term_box.upcast(),
                tab_term_btn.clone(),
                badge_term,
            ),
        );

        let modules_host = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .build();

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.set_hexpand(true);
        toolbar_view.set_vexpand(true);
        toolbar_view.add_top_bar(&header);
        toolbar_view.set_content(Some(&modules_host));

        // Left-edge draggable width resize handle (VS Code style)
        let resize_handle = gtk::Box::builder()
            .width_request(5)
            .vexpand(true)
            .tooltip_text("Потяните, чтобы изменить ширину панели")
            .css_classes(["pane-resize-handle"])
            .build();
        if let Some(cursor) = gdk::Cursor::from_name("ew-resize", None) {
            resize_handle.set_cursor(Some(&cursor));
        }

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(0)
            .vexpand(true)
            .hexpand(true)
            .css_classes(["preview-pane"])
            .build();
        root.append(&resize_handle);
        root.append(&toolbar_view);

        let on_refresh_git: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_open_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>> =
            Rc::new(RefCell::new(None));
        let on_stage_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>> =
            Rc::new(RefCell::new(None));
        let on_revert_git_change: Rc<RefCell<Option<Box<dyn Fn(String, bool)>>>> =
            Rc::new(RefCell::new(None));
        let on_attach_git_diff: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_open_subagent: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>> =
            Rc::new(RefCell::new(None));
        let on_run_terminal: Rc<RefCell<Option<Box<dyn Fn(String)>>>> =
            Rc::new(RefCell::new(None));
        let on_attach_terminal_output: Rc<RefCell<Option<Box<dyn Fn(String, String)>>>> =
            Rc::new(RefCell::new(None));
        let on_layout_changed: Rc<RefCell<Option<Box<dyn Fn(RightPaneLayout)>>>> =
            Rc::new(RefCell::new(None));
        let on_resize_drag: Rc<RefCell<Option<Box<dyn Fn(f64, bool)>>>> =
            Rc::new(RefCell::new(None));
        let git_changes: Rc<RefCell<Vec<GitFileChange>>> = Rc::new(RefCell::new(Vec::new()));
        let agent_subagents: Rc<RefCell<Vec<SubagentItem>>> = Rc::new(RefCell::new(Vec::new()));
        let term_last_output: Rc<RefCell<Option<(String, String)>>> = Rc::new(RefCell::new(None));

        let on_toast_rc: Rc<dyn Fn(&str)> = Rc::new(on_toast);
        let modules_rc = Rc::new(RefCell::new(mod_map));
        let layout_rc = Rc::new(RefCell::new(RightPaneLayout::default()));
        let active_module = Rc::new(Cell::new(RightModuleId::Preview));
        let suppress_layout_events = Rc::new(Cell::new(false));

        let pane = Self {
            root,
            modules_host,
            mode_btn: mode_btn.clone(),
            modules_menu_box,
            modules: Rc::clone(&modules_rc),
            layout: Rc::clone(&layout_rc),
            active_module: Rc::clone(&active_module),
            suppress_layout_events: Rc::clone(&suppress_layout_events),
            preview_container,
            objects_list: objects_list.clone(),
            objects_empty,
            git_branch_label,
            git_list: git_list.clone(),
            git_empty,
            git_changes: Rc::clone(&git_changes),
            agent_empty,
            agent_todo_section,
            agent_todo_hdr,
            agent_todo_box,
            agent_subagents_section,
            agent_subagents_hdr,
            agent_subagents_list: agent_subagents_list.clone(),
            agent_subagents: Rc::clone(&agent_subagents),
            term_cwd_label,
            term_output_view: term_output_view.clone(),
            term_scroller: term_scroller.clone(),
            term_entry: term_entry.clone(),
            term_spinner: term_spinner.clone(),
            term_last_output: Rc::clone(&term_last_output),
            term_attach_btn: term_attach_btn.clone(),
            items: Rc::new(RefCell::new(Vec::new())),
            current_id: Rc::new(RefCell::new(None)),
            code_line_numbers,
            on_toast: Rc::clone(&on_toast_rc),
            on_open_file: Rc::new(on_open_file),
            on_open_uri: Rc::new(on_open_uri),
            on_refresh_git: Rc::clone(&on_refresh_git),
            on_open_git_change: Rc::clone(&on_open_git_change),
            on_stage_git_change: Rc::clone(&on_stage_git_change),
            on_revert_git_change: Rc::clone(&on_revert_git_change),
            on_attach_git_diff: Rc::clone(&on_attach_git_diff),
            on_open_subagent: Rc::clone(&on_open_subagent),
            on_run_terminal: Rc::clone(&on_run_terminal),
            on_attach_terminal_output: Rc::clone(&on_attach_terminal_output),
            on_layout_changed: Rc::clone(&on_layout_changed),
            on_resize_drag: Rc::clone(&on_resize_drag),
        };

        // Wire resize drag gesture in root-window coordinates so handle movement never oscillates
        {
            let drag = gtk::GestureDrag::new();
            let cb_slot = Rc::clone(&on_resize_drag);
            let prev_root_x = Rc::new(Cell::new(None::<f64>));
            let handle_start = resize_handle.clone();
            let prev_start = Rc::clone(&prev_root_x);
            drag.connect_drag_begin(move |_, sx, sy| {
                let x = handle_start.root().and_then(|root| {
                    let pt = gtk::graphene::Point::new(sx as f32, sy as f32);
                    handle_start.compute_point(&root, &pt).map(|p| f64::from(p.x()))
                });
                prev_start.set(x);
            });
            let cb_upd = Rc::clone(&cb_slot);
            let handle_upd = resize_handle.clone();
            let prev_upd = Rc::clone(&prev_root_x);
            drag.connect_drag_update(move |g, dx, dy| {
                let Some(root) = handle_upd.root() else {
                    return;
                };
                let (sx, sy) = g.start_point().unwrap_or((0.0, 0.0));
                let pt = gtk::graphene::Point::new((sx + dx) as f32, (sy + dy) as f32);
                let Some(cur_x) = handle_upd.compute_point(&root, &pt).map(|p| f64::from(p.x()))
                else {
                    return;
                };
                if let Some(prev_x) = prev_upd.get() {
                    let delta = cur_x - prev_x;
                    if delta.abs() > 0.5 {
                        prev_upd.set(Some(cur_x));
                        if let Some(cb) = cb_upd.borrow().as_ref() {
                            cb(delta, false);
                        }
                    }
                } else {
                    prev_upd.set(Some(cur_x));
                }
            });
            let prev_end = Rc::clone(&prev_root_x);
            drag.connect_drag_end(move |_, _, _| {
                prev_end.set(None);
                if let Some(cb) = cb_slot.borrow().as_ref() {
                    cb(0.0, true);
                }
            });
            resize_handle.add_controller(drag);
        }

        // Wire icon rail clicks
        for id in RightModuleId::ALL {
            let p = pane.clone();
            let btn = pane.modules.borrow().get(&id).unwrap().tab_btn.clone();
            btn.connect_toggled(move |b| {
                if p.suppress_layout_events.get() || !b.is_active() {
                    return;
                }
                p.activate_module(id);
            });
        }

        // Wire per-module header controls (collapse, up, down, focus, hide)
        for id in RightModuleId::ALL {
            let panel = pane.modules.borrow().get(&id).unwrap().clone();
            // Retrieve toggle/hide buttons from panel.header children or store closures cleanly:
            // Note: `toggle_btn` is first child of `panel.header`, `hide_btn` is last child.
            if let Some(toggle_w) = panel.header.first_child() {
                if let Ok(toggle_btn) = toggle_w.downcast::<gtk::Button>() {
                    let p = pane.clone();
                    toggle_btn.connect_clicked(move |_| {
                        p.toggle_module_collapsed(id);
                    });
                }
            }
            if let Some(hide_w) = panel.header.last_child() {
                if let Ok(hide_btn) = hide_w.downcast::<gtk::Button>() {
                    let p = pane.clone();
                    hide_btn.connect_clicked(move |_| {
                        p.set_module_visible(id, false);
                    });
                }
            }
            {
                let p = pane.clone();
                panel.up_btn.connect_clicked(move |_| p.move_module(id, -1));
            }
            {
                let p = pane.clone();
                panel.down_btn.connect_clicked(move |_| p.move_module(id, 1));
            }
            {
                let p = pane.clone();
                panel.focus_btn.connect_clicked(move |_| {
                    p.isolate_module_in_tabs(id);
                });
            }
        }

        // Wire layout mode toggle (VS Code Modular Stack <-> Single Tab mode)
        {
            let p = pane.clone();
            mode_btn.connect_clicked(move |_| {
                {
                    let mut lay = p.layout.borrow_mut();
                    lay.stacked_mode = !lay.stacked_mode;
                }
                p.rebuild_layout(true);
            });
        }

        let term_history: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let term_hist_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
        let dispatch_term = {
            let entry = term_entry.clone();
            let sp = term_spinner.clone();
            let run_cb = Rc::clone(&on_run_terminal);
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
                if let Some(cb) = run_cb.borrow().as_ref() {
                    cb(cmd);
                }
            })
        };
        {
            let d = Rc::clone(&dispatch_term);
            term_entry.connect_activate(move |_| d());
        }
        {
            let d = Rc::clone(&dispatch_term);
            term_run_btn.connect_clicked(move |_| d());
        }
        {
            let hist = Rc::clone(&term_history);
            let hidx = Rc::clone(&term_hist_idx);
            let entry_c = term_entry.clone();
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
            term_entry.add_controller(key_ctrl);
        }
        {
            let tv = term_output_view.clone();
            let last_ref = Rc::clone(&term_last_output);
            let att_btn = term_attach_btn.clone();
            term_clear_btn.connect_clicked(move |_| {
                tv.buffer().set_text("");
                *last_ref.borrow_mut() = None;
                att_btn.set_visible(false);
            });
        }
        {
            let last_ref = Rc::clone(&term_last_output);
            let att_cb = Rc::clone(&on_attach_terminal_output);
            term_attach_btn.connect_clicked(move |_| {
                if let Some((cmd, out)) = last_ref.borrow().clone() {
                    if let Some(cb) = att_cb.borrow().as_ref() {
                        cb(cmd, out);
                    }
                }
            });
        }

        let subagents_for_sel = Rc::clone(&agent_subagents);
        let open_sub_cb = Rc::clone(&on_open_subagent);
        let toast_for_sub = Rc::clone(&on_toast_rc);
        let pane_weak_sub = Rc::new(RefCell::new(None::<PreviewPane>));
        let pane_weak_sub_cb = Rc::clone(&pane_weak_sub);
        agent_subagents_list.connect_row_activated(move |_lb, row| {
            let idx = row.index();
            if idx >= 0 {
                if let Some(sa) = subagents_for_sel.borrow().get(idx as usize).cloned() {
                    if let Some(child_id) = sa.child_session_id {
                        if let Some(cb) = open_sub_cb.borrow().as_ref() {
                            cb(child_id, sa.role);
                        }
                    } else if let Some(pane) = pane_weak_sub_cb.borrow().as_ref() {
                        let mut md = format!("### {}\n\n", sa.role);
                        if let Some(t) = &sa.type_name {
                            md.push_str(&format!("- **Тип:** `{t}`\n"));
                        }
                        if let Some(m) = &sa.model {
                            md.push_str(&format!("- **Модель:** `{m}`\n"));
                        }
                        if let Some(p) = &sa.prompt_preview {
                            md.push_str(&format!("\n#### Задание\n\n{p}\n"));
                        }
                        if let Some(o) = &sa.output_preview {
                            md.push_str(&format!("\n#### Статус / Вывод\n\n{o}\n"));
                        }
                        pane.show_item(PreviewItem {
                            id: format!("subagent:{}", sa.tool_call_id),
                            title: sa.role,
                            subtitle: Some(if sa.is_swarm { "Swarm-воркер".into() } else { "Субагент".into() }),
                            icon_name: "system-users-symbolic",
                            badge: sa.type_name,
                            kind: PreviewObjectKind::MarkdownText { markdown: md },
                        });
                    } else {
                        toast_for_sub("ID сессии субагента ещё не получен от агента");
                    }
                }
            }
        });
        *pane_weak_sub.borrow_mut() = Some(pane.clone());

        let refresh_cb = Rc::clone(&on_refresh_git);
        git_refresh_btn.connect_clicked(move |_| {
            if let Some(cb) = refresh_cb.borrow().as_ref() {
                cb();
            }
        });

        let attach_diff_cb = Rc::clone(&on_attach_git_diff);
        git_attach_btn.connect_clicked(move |_| {
            if let Some(cb) = attach_diff_cb.borrow().as_ref() {
                cb();
            }
        });

        let changes_for_sel = Rc::clone(&git_changes);
        let open_git_cb = Rc::clone(&on_open_git_change);
        git_list.connect_row_activated(move |_lb, row| {
            let idx = row.index();
            if idx >= 0 {
                if let Some(change) = changes_for_sel.borrow().get(idx as usize).cloned() {
                    if let Some(cb) = open_git_cb.borrow().as_ref() {
                        cb(change.path, change.untracked);
                    }
                }
            }
        });

        let pane_for_sel = pane.clone();
        objects_list.connect_row_activated(move |_lb, row| {
            let idx = row.index();
            if idx >= 0 {
                let maybe_item = pane_for_sel.items.borrow().get(idx as usize).cloned();
                if let Some(item) = maybe_item {
                    pane_for_sel.render_item(&item);
                    pane_for_sel.activate_module(RightModuleId::Preview);
                }
            }
        });

        pane.render_empty_preview();
        pane.rebuild_layout(false);
        pane
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_layout(&self, layout: RightPaneLayout) {
        *self.layout.borrow_mut() = layout.normalized();
        self.rebuild_layout(false);
    }

    pub fn connect_layout_changed<F: Fn(RightPaneLayout) + 'static>(&self, cb: F) {
        *self.on_layout_changed.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_resize_drag<F: Fn(f64, bool) + 'static>(&self, cb: F) {
        *self.on_resize_drag.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_refresh_git<F: Fn() + 'static>(&self, cb: F) {
        *self.on_refresh_git.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_open_git_change<F: Fn(String, bool) + 'static>(&self, cb: F) {
        *self.on_open_git_change.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_stage_git_change<F: Fn(String, bool) + 'static>(&self, cb: F) {
        *self.on_stage_git_change.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_revert_git_change<F: Fn(String, bool) + 'static>(&self, cb: F) {
        *self.on_revert_git_change.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_attach_git_diff<F: Fn() + 'static>(&self, cb: F) {
        *self.on_attach_git_diff.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_open_subagent<F: Fn(String, String) + 'static>(&self, cb: F) {
        *self.on_open_subagent.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_run_terminal<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_run_terminal.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_attach_terminal_output<F: Fn(String, String) + 'static>(&self, cb: F) {
        *self.on_attach_terminal_output.borrow_mut() = Some(Box::new(cb));
    }

    pub fn show_git_tab(&self) {
        self.activate_module(RightModuleId::Git);
    }

    pub fn show_agent_tab(&self) {
        self.activate_module(RightModuleId::Agent);
    }

    pub fn show_terminal_tab(&self) {
        self.activate_module(RightModuleId::Terminal);
        let e = self.term_entry.clone();
        glib::idle_add_local_once(move || {
            e.grab_focus();
        });
    }

    fn activate_module(&self, id: RightModuleId) {
        let mut changed = false;
        {
            let mut lay = self.layout.borrow_mut();
            if let Some(pos) = lay.hidden_modules.iter().position(|&m| m == id) {
                lay.hidden_modules.remove(pos);
                changed = true;
            }
            if lay.stacked_mode {
                if let Some(pos) = lay.collapsed_modules.iter().position(|&m| m == id) {
                    lay.collapsed_modules.remove(pos);
                    changed = true;
                }
            }
        }
        self.active_module.set(id);
        self.rebuild_layout(changed);
    }

    fn isolate_module_in_tabs(&self, id: RightModuleId) {
        {
            let mut lay = self.layout.borrow_mut();
            lay.stacked_mode = false;
            lay.hidden_modules.retain(|&m| m != id);
        }
        self.active_module.set(id);
        self.rebuild_layout(true);
    }

    fn toggle_module_collapsed(&self, id: RightModuleId) {
        {
            let mut lay = self.layout.borrow_mut();
            if let Some(pos) = lay.collapsed_modules.iter().position(|&m| m == id) {
                lay.collapsed_modules.remove(pos);
            } else {
                lay.collapsed_modules.push(id);
            }
        }
        self.rebuild_layout(true);
    }

    fn set_module_visible(&self, id: RightModuleId, visible: bool) {
        {
            let mut lay = self.layout.borrow_mut();
            if visible {
                lay.hidden_modules.retain(|&m| m != id);
            } else {
                // Keep at least one module visible
                let visible_count = lay
                    .module_order
                    .iter()
                    .filter(|m| !lay.hidden_modules.contains(m))
                    .count();
                if visible_count <= 1 {
                    (self.on_toast)("Должен остаться хотя бы один видимый модуль");
                    self.rebuild_modules_menu();
                    return;
                }
                if !lay.hidden_modules.contains(&id) {
                    lay.hidden_modules.push(id);
                }
            }
        }
        self.rebuild_layout(true);
    }

    fn move_module(&self, id: RightModuleId, delta: isize) {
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

    fn rebuild_layout(&self, emit_change: bool) {
        let lay = self.layout.borrow().normalized();
        *self.layout.borrow_mut() = lay.clone();

        // Update header mode icon
        if lay.stacked_mode {
            self.mode_btn.set_icon_name("view-paged-symbolic");
            self.mode_btn
                .set_tooltip_text(Some("Режим вкладок (сейчас: Модульный стек VS Code)"));
        } else {
            self.mode_btn.set_icon_name("view-list-symbolic");
            self.mode_btn
                .set_tooltip_text(Some("Модульный стек как в VS Code (сейчас: Вкладки)"));
        }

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

        let mut active = self.active_module.get();
        if !visible_ids.contains(&active) {
            active = visible_ids.first().copied().unwrap_or(RightModuleId::Preview);
            self.active_module.set(active);
        }

        self.suppress_layout_events.set(true);
        {
            let mods = self.modules.borrow();
            for id in RightModuleId::ALL {
                if let Some(p) = mods.get(&id) {
                    let is_vis = visible_ids.contains(&id);
                    p.tab_btn.set_visible(is_vis);
                    p.tab_btn.set_active(id == active);
                }
            }
        }
        self.suppress_layout_events.set(false);

        if lay.stacked_mode {
            let mods = self.modules.borrow();
            let mut entries: Vec<(gtk::Widget, bool)> = Vec::new();
            let vis_len = visible_ids.len();
            for (idx, id) in visible_ids.iter().enumerate() {
                let Some(panel) = mods.get(id) else {
                    continue;
                };
                let collapsed = lay.collapsed_modules.contains(id);
                panel.header.set_visible(true);
                panel.body.set_visible(!collapsed);
                panel.frame.set_vexpand(!collapsed);
                panel.chevron.set_icon_name(Some(if collapsed {
                    "pan-end-symbolic"
                } else {
                    "pan-down-symbolic"
                }));
                panel.up_btn.set_sensitive(idx > 0);
                panel.down_btn.set_sensitive(idx + 1 < vis_len);
                panel.focus_btn.set_visible(true);
                entries.push((panel.frame.clone().upcast(), collapsed));
            }
            drop(mods);

            if let Some(root_widget) = build_paned_stack(entries) {
                self.modules_host.append(&root_widget);
            }
        } else {
            let mods = self.modules.borrow();
            if let Some(panel) = mods.get(&active) {
                panel.header.set_visible(false);
                panel.body.set_visible(true);
                panel.frame.set_vexpand(true);
                self.modules_host.append(&panel.frame);
            }
        }

        self.rebuild_modules_menu();

        if emit_change {
            if let Some(cb) = self.on_layout_changed.borrow().as_ref() {
                cb(lay);
            }
        }
    }

    fn rebuild_modules_menu(&self) {
        while let Some(c) = self.modules_menu_box.first_child() {
            self.modules_menu_box.remove(&c);
        }

        self.modules_menu_box.append(
            &gtk::Label::builder()
                .label("Модули панели")
                .halign(gtk::Align::Start)
                .css_classes(["caption", "dim-label", "composer-ac-header"])
                .build(),
        );

        let lay = self.layout.borrow().normalized();
        for id in &lay.module_order {
            let is_visible = !lay.hidden_modules.contains(id);
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_start(6)
                .margin_end(6)
                .margin_top(2)
                .margin_bottom(2)
                .valign(gtk::Align::Center)
                .build();
            let ic = gtk::Image::from_icon_name(id.icon_name());
            ic.add_css_class("sidebar-nav-icon");
            let lbl = gtk::Label::builder()
                .label(id.title())
                .halign(gtk::Align::Start)
                .hexpand(true)
                .css_classes(["caption"])
                .build();
            let chk = gtk::CheckButton::builder()
                .active(is_visible)
                .focus_on_click(false)
                .build();
            let p = self.clone();
            let mod_id = *id;
            chk.connect_toggled(move |c| {
                p.set_module_visible(mod_id, c.is_active());
            });
            row.append(&ic);
            row.append(&lbl);
            row.append(&chk);
            self.modules_menu_box.append(&row);
        }

        self.modules_menu_box.append(
            &gtk::Separator::builder()
                .orientation(gtk::Orientation::Horizontal)
                .margin_top(4)
                .margin_bottom(2)
                .build(),
        );

        let reset_btn = gtk::Button::builder()
            .label("Сбросить расположение")
            .focus_on_click(false)
            .css_classes(["flat", "caption"])
            .build();
        let p_reset = self.clone();
        reset_btn.connect_clicked(move |_| {
            *p_reset.layout.borrow_mut() = RightPaneLayout::default();
            p_reset.rebuild_layout(true);
        });
        self.modules_menu_box.append(&reset_btn);
    }

    fn set_module_badge(&self, id: RightModuleId, count: Option<usize>) {
        if let Some(panel) = self.modules.borrow().get(&id) {
            match count.filter(|&c| c > 0) {
                Some(n) => {
                    let s = n.to_string();
                    panel.badge_label.set_label(&s);
                    panel.badge_label.set_visible(true);
                    panel.tab_badge.set_label(&s);
                    panel.tab_badge.set_visible(true);
                }
                None => {
                    panel.badge_label.set_visible(false);
                    panel.tab_badge.set_visible(false);
                }
            }
        }
    }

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

    pub fn set_agent_state(&self, todos: &[TodoItem], subagents: &[SubagentItem]) {
        while let Some(c) = self.agent_todo_box.first_child() {
            self.agent_todo_box.remove(&c);
        }
        while let Some(c) = self.agent_subagents_list.first_child() {
            self.agent_subagents_list.remove(&c);
        }
        *self.agent_subagents.borrow_mut() = subagents.to_vec();

        let total_items = todos.len() + subagents.len();
        self.set_module_badge(RightModuleId::Agent, Some(total_items));

        self.agent_empty.set_visible(total_items == 0);
        self.agent_todo_section.set_visible(!todos.is_empty());
        self.agent_subagents_section.set_visible(!subagents.is_empty());

        if !todos.is_empty() {
            let done_cnt = todos
                .iter()
                .filter(|t| matches!(t.status, TodoStatus::Done))
                .count();
            self.agent_todo_hdr
                .set_label(&format!("План агента ({done_cnt}/{})", todos.len()));
            for item in todos {
                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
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
                let txt = gtk::Label::builder()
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
                    .build();
                row.append(&txt);
                self.agent_todo_box.append(&row);
            }
        }

        if !subagents.is_empty() {
            let active_cnt = subagents.iter().filter(|s| s.status.is_active()).count();
            self.agent_subagents_hdr.set_label(&if active_cnt > 0 {
                format!("Субагенты ({active_cnt} активн. / {})", subagents.len())
            } else {
                format!("Субагенты ({})", subagents.len())
            });
            for sa in subagents {
                let row_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Center)
                    .margin_top(5)
                    .margin_bottom(5)
                    .margin_start(6)
                    .margin_end(6)
                    .build();

                match sa.status {
                    SubagentStatus::Running => {
                        let sp = adw::Spinner::new();
                        row_box.append(&sp);
                    }
                    SubagentStatus::Waiting => {
                        let ic = gtk::Image::from_icon_name("media-playback-pause-symbolic");
                        ic.add_css_class("warning");
                        row_box.append(&ic);
                    }
                    SubagentStatus::Failed => {
                        let ic = gtk::Image::from_icon_name("dialog-error-symbolic");
                        ic.add_css_class("tool-status-fail");
                        row_box.append(&ic);
                    }
                    SubagentStatus::Killed => {
                        let ic = gtk::Image::from_icon_name("process-stop-symbolic");
                        ic.add_css_class("dim-label");
                        row_box.append(&ic);
                    }
                    SubagentStatus::Completed => {
                        let ic = gtk::Image::from_icon_name("system-users-symbolic");
                        ic.add_css_class("tool-status-ok");
                        row_box.append(&ic);
                    }
                }

                let col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(2)
                    .hexpand(true)
                    .build();

                let top = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk::Align::Center)
                    .build();
                top.append(
                    &gtk::Label::builder()
                        .label(&sa.role)
                        .halign(gtk::Align::Start)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["heading", "caption"])
                        .build(),
                );
                let badge_txt = match (&sa.type_name, &sa.model) {
                    (Some(k), Some(m)) if m != "inherit" => Some(format!("{k} · {m}")),
                    (Some(k), _) => Some(k.clone()),
                    (None, Some(m)) if m != "inherit" => Some(m.clone()),
                    (None, _) if sa.is_swarm => Some("swarm".to_string()),
                    _ => None,
                };
                if let Some(badge) = badge_txt {
                    top.append(
                        &gtk::Label::builder()
                            .label(&badge)
                            .css_classes(["caption", "subagent-type-pill"])
                            .build(),
                    );
                }
                col.append(&top);

                if let Some(preview) = sa.output_preview.as_ref().or(sa.prompt_preview.as_ref()) {
                    col.append(
                        &gtk::Label::builder()
                            .label(truncate_chars(preview, 64))
                            .halign(gtk::Align::Start)
                            .ellipsize(gtk::pango::EllipsizeMode::End)
                            .css_classes(["dim-label", "caption"])
                            .build(),
                    );
                }
                row_box.append(&col);

                if sa.child_session_id.is_some() {
                    let arrow = gtk::Image::from_icon_name("go-next-symbolic");
                    arrow.add_css_class("dim-label");
                    row_box.append(&arrow);
                }

                let row = gtk::ListBoxRow::builder()
                    .child(&row_box)
                    .activatable(true)
                    .tooltip_text(if let Some(cid) = &sa.child_session_id {
                        format!("Открыть сессию субагента ({cid})")
                    } else {
                        "Нажмите, чтобы посмотреть задание и статус субагента".to_string()
                    })
                    .build();
                self.agent_subagents_list.append(&row);
            }
        }
    }

    pub fn set_git_info(&self, info: Option<&GitRepoInfo>) {
        while let Some(c) = self.git_list.first_child() {
            self.git_list.remove(&c);
        }
        self.git_changes.borrow_mut().clear();

        let Some(repo) = info else {
            self.set_module_badge(RightModuleId::Git, None);
            self.git_branch_label.set_label("Папка вне Git");
            self.git_empty.set_visible(true);
            return;
        };

        let count = repo.changes.len();
        self.set_module_badge(RightModuleId::Git, (count > 0).then_some(count));

        let mut hdr = format!("⎇ {}", repo.current_branch);
        if repo.is_unborn {
            hdr.push_str(" (без коммитов)");
        }
        if repo.ahead > 0 {
            hdr.push_str(&format!(" ↑{}", repo.ahead));
        }
        if repo.behind > 0 {
            hdr.push_str(&format!(" ↓{}", repo.behind));
        }
        self.git_branch_label.set_label(&hdr);
        self.git_empty.set_visible(count == 0);

        *self.git_changes.borrow_mut() = repo.changes.clone();

        for ch in &repo.changes {
            let row_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(6)
                .margin_end(6)
                .build();

            let status_class = if ch.untracked || ch.status.contains('A') {
                "diff-stat-add"
            } else if ch.status.contains('D') {
                "diff-stat-del"
            } else {
                "git-status-mod"
            };
            let badge = gtk::Label::builder()
                .label(&ch.status)
                .width_chars(2)
                .xalign(0.5)
                .css_classes(["caption", "monospace", status_class])
                .build();

            let p = Path::new(&ch.path);
            let file_name = folder_display_name(p);
            let parent_dir = p
                .parent()
                .and_then(|d| d.to_str())
                .filter(|s| !s.is_empty());

            let col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            col.append(
                &gtk::Label::builder()
                    .label(&file_name)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["heading", "caption"])
                    .build(),
            );
            if let Some(dir) = parent_dir {
                col.append(
                    &gtk::Label::builder()
                        .label(dir)
                        .halign(gtk::Align::Start)
                        .ellipsize(gtk::pango::EllipsizeMode::Middle)
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            }

            row_box.append(&badge);
            row_box.append(&col);

            let stage_btn = gtk::Button::builder()
                .icon_name(if ch.staged {
                    "list-remove-symbolic"
                } else {
                    "list-add-symbolic"
                })
                .tooltip_text(if ch.staged {
                    "Убрать из индекса (git reset)"
                } else {
                    "Добавить в индекс (git add)"
                })
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            {
                let path = ch.path.clone();
                let next_stage = !ch.staged;
                let cb_ref = Rc::clone(&self.on_stage_git_change);
                stage_btn.connect_clicked(move |_| {
                    if let Some(cb) = cb_ref.borrow().as_ref() {
                        cb(path.clone(), next_stage);
                    }
                });
            }

            let revert_btn = gtk::Button::builder()
                .icon_name("edit-undo-symbolic")
                .tooltip_text(if ch.untracked {
                    "Удалить неотслеживаемый файл"
                } else {
                    "Отменить изменения (git checkout --)"
                })
                .focus_on_click(false)
                .css_classes(["flat", "circular", "capsule-mini-btn"])
                .build();
            {
                let path = ch.path.clone();
                let untracked = ch.untracked;
                let cb_ref = Rc::clone(&self.on_revert_git_change);
                revert_btn.connect_clicked(move |_| {
                    if let Some(cb) = cb_ref.borrow().as_ref() {
                        cb(path.clone(), untracked);
                    }
                });
            }

            row_box.append(&stage_btn);
            row_box.append(&revert_btn);

            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(true)
                .tooltip_text(&ch.path)
                .build();
            self.git_list.append(&row);
        }
    }

    /// Shows `item` immediately in the Preview tab (also registers/updates it in the Objects list).
    pub fn show_item(&self, item: PreviewItem) {
        {
            let mut list = self.items.borrow_mut();
            if let Some(existing) = list.iter_mut().find(|it| it.id == item.id) {
                *existing = item.clone();
            } else {
                list.insert(0, item.clone());
            }
        }
        self.rebuild_objects_list();
        self.render_item(&item);
        self.activate_module(RightModuleId::Preview);
    }

    /// Syncs the Objects list for the active chat session.
    pub fn set_session_items(&self, session_items: &[PreviewItem]) {
        *self.items.borrow_mut() = session_items.to_vec();
        self.rebuild_objects_list();

        let curr_still_present = self
            .current_id
            .borrow()
            .as_deref()
            .and_then(|id| session_items.iter().find(|it| it.id == id))
            .cloned();

        if let Some(item) = curr_still_present {
            self.render_item(&item);
        } else if let Some(first) = session_items.first() {
            self.render_item(first);
        } else {
            self.render_empty_preview();
        }
    }

    pub fn clear(&self) {
        self.items.borrow_mut().clear();
        *self.current_id.borrow_mut() = None;
        self.rebuild_objects_list();
        self.render_empty_preview();
        self.set_agent_state(&[], &[]);
    }

    fn rebuild_objects_list(&self) {
        while let Some(child) = self.objects_list.first_child() {
            self.objects_list.remove(&child);
        }

        let items = self.items.borrow();
        let count = items.len();
        self.set_module_badge(RightModuleId::Objects, (count > 0).then_some(count));
        self.objects_empty.set_visible(count == 0);

        for item in items.iter() {
            let row_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .valign(gtk::Align::Center)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(6)
                .margin_end(6)
                .build();

            let icon = gtk::Image::from_icon_name(item.icon_name);
            icon.add_css_class("sidebar-nav-icon");

            let text_col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            let title_lbl = gtk::Label::builder()
                .label(&item.title)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading", "caption"])
                .build();
            text_col.append(&title_lbl);

            if let Some(sub) = &item.subtitle {
                let sub_lbl = gtk::Label::builder()
                    .label(sub)
                    .halign(gtk::Align::Start)
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .css_classes(["dim-label", "caption"])
                    .build();
                text_col.append(&sub_lbl);
            }

            row_box.append(&icon);
            row_box.append(&text_col);

            if let Some(badge) = &item.badge {
                let badge_lbl = gtk::Label::builder()
                    .label(badge)
                    .valign(gtk::Align::Center)
                    .css_classes(["dim-label", "caption", "monospace"])
                    .build();
                row_box.append(&badge_lbl);
            }

            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(true)
                .build();
            self.objects_list.append(&row);
        }
    }

    fn render_empty_preview(&self) {
        self.clear_preview_container();
        *self.current_id.borrow_mut() = None;
        let empty = build_empty_placeholder(
            "view-reveal-symbolic",
            "Предпросмотр объекта",
            "Нажмите на капсулу diff, блок кода, изображение или ссылку на файл в чате, чтобы открыть полный просмотр.",
        );
        self.preview_container.append(&empty);
    }

    fn clear_preview_container(&self) {
        while let Some(child) = self.preview_container.first_child() {
            self.preview_container.remove(&child);
        }
    }

    fn render_item(&self, item: &PreviewItem) {
        self.clear_preview_container();
        *self.current_id.borrow_mut() = Some(item.id.clone());

        // Object meta bar (icon + title + path + Copy / Open external)
        let meta_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .css_classes(["preview-meta-bar"])
            .build();

        let ic = gtk::Image::from_icon_name(item.icon_name);
        ic.add_css_class("sidebar-nav-icon");

        let title_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        let title_lbl = gtk::Label::builder()
            .label(&item.title)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        title_col.append(&title_lbl);

        if let Some(sub) = &item.subtitle {
            let sub_lbl = gtk::Label::builder()
                .label(sub)
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .tooltip_text(sub)
                .css_classes(["dim-label", "caption"])
                .build();
            title_col.append(&sub_lbl);
        }

        meta_bar.append(&ic);
        meta_bar.append(&title_col);

        if let Some(copy_text) = extract_copyable_text(&item.kind) {
            let copy_btn = gtk::Button::builder()
                .icon_name("edit-copy-symbolic")
                .tooltip_text("Копировать содержимое")
                .focus_on_click(false)
                .css_classes(["flat", "circular"])
                .build();
            let toast_cb = Rc::clone(&self.on_toast);
            copy_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&copy_text);
                }
                toast_cb("Содержимое скопировано");
            });
            meta_bar.append(&copy_btn);
        }

        if let Some(path) = extract_file_path(&item.kind) {
            if path.exists() {
                let open_btn = gtk::Button::builder()
                    .icon_name("document-open-symbolic")
                    .tooltip_text("Открыть в системном приложении")
                    .focus_on_click(false)
                    .css_classes(["flat", "circular"])
                    .build();
                let open_cb = Rc::clone(&self.on_open_file);
                open_btn.connect_clicked(move |_| open_cb(path.clone()));
                meta_bar.append(&open_btn);
            }
        }

        self.preview_container.append(&meta_bar);

        // Main scrollable content
        match &item.kind {
            PreviewObjectKind::Diff {
                old_text,
                new_text,
                added,
                removed,
                ..
            } => {
                let body = build_full_diff_view(old_text, new_text, *added, *removed);
                self.preview_container.append(&body);
            }
            PreviewObjectKind::RawDiff { diff_text, .. } => {
                let (view, _buf) = build_source_view("diff", diff_text, true);
                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Automatic)
                    .vscrollbar_policy(gtk::PolicyType::Automatic)
                    .vexpand(true)
                    .hexpand(true)
                    .child(&view)
                    .build();
                self.preview_container.append(&scroller);
            }
            PreviewObjectKind::Code { lang, code } => {
                let (view, _buf) = build_source_view(lang, code, true);
                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Automatic)
                    .vscrollbar_policy(gtk::PolicyType::Automatic)
                    .vexpand(true)
                    .hexpand(true)
                    .child(&view)
                    .build();
                self.preview_container.append(&scroller);
            }
            PreviewObjectKind::CommandOutput {
                command,
                output,
                failed,
            } => {
                let col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(8)
                    .margin_top(10)
                    .margin_bottom(12)
                    .margin_start(12)
                    .margin_end(12)
                    .vexpand(true)
                    .build();

                let cmd_lbl = gtk::Label::builder()
                    .label(format!("$ {command}"))
                    .halign(gtk::Align::Fill)
                    .xalign(0.0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .css_classes(if *failed {
                        vec!["permission-preview", "tool-status-fail"]
                    } else {
                        vec!["permission-preview"]
                    })
                    .build();
                col.append(&cmd_lbl);

                let tv = gtk::TextView::builder()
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
                tv.buffer().set_text(output);

                let scroller = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Automatic)
                    .vscrollbar_policy(gtk::PolicyType::Automatic)
                    .vexpand(true)
                    .hexpand(true)
                    .overflow(gtk::Overflow::Hidden)
                    .css_classes(["diff-box"])
                    .child(&tv)
                    .build();
                col.append(&scroller);
                self.preview_container.append(&col);
            }
            PreviewObjectKind::Image { path } => {
                self.append_image_view(path);
            }
            PreviewObjectKind::File { path } => {
                self.append_file_view(path);
            }
            PreviewObjectKind::MarkdownText { markdown } => {
                self.append_markdown_view(markdown, None);
            }
        }
    }

    fn append_image_view(&self, path: &Path) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "image-missing-symbolic",
                "Файл не найден",
                &compact_path(path),
            );
            self.preview_container.append(&empty);
            return;
        }
        let pic = gtk::Picture::for_filename(path);
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::Contain);
        pic.set_vexpand(true);
        pic.set_hexpand(true);

        let wrap = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .vexpand(true)
            .hexpand(true)
            .build();
        wrap.append(&pic);
        self.preview_container.append(&wrap);
    }

    fn append_file_view(&self, path: &Path) {
        if !path.is_file() {
            let empty = build_empty_placeholder(
                "dialog-warning-symbolic",
                "Файл недоступен",
                &format!("Не найден на диске: {}", compact_path(path)),
            );
            self.preview_container.append(&empty);
            return;
        }

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp"
        ) {
            self.append_image_view(path);
            return;
        }

        let meta_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if meta_size > MAX_PREVIEW_FILE_BYTES {
            let empty = build_empty_placeholder(
                "text-x-generic-symbolic",
                "Слишком большой файл для предпросмотра",
                &format!(
                    "Размер {:.1} КБ (лимит 512 КБ). Используйте кнопку «Открыть» выше.",
                    meta_size as f64 / 1024.0
                ),
            );
            self.preview_container.append(&empty);
            return;
        }

        let Ok(bytes) = std::fs::read(path) else {
            let empty = build_empty_placeholder(
                "dialog-error-symbolic",
                "Ошибка чтения файла",
                &compact_path(path),
            );
            self.preview_container.append(&empty);
            return;
        };

        if bytes.iter().take(4096).any(|&b| b == 0) {
            let empty = build_empty_placeholder(
                "text-x-generic-symbolic",
                "Бинарный файл",
                "Используйте кнопку «Открыть» в шапке панели для запуска в системном приложении.",
            );
            self.preview_container.append(&empty);
            return;
        }

        let content = String::from_utf8_lossy(&bytes).into_owned();
        if ext == "md" || ext == "markdown" {
            self.append_markdown_view(&content, path.parent().map(Path::to_path_buf));
        } else {
            let lang_hint = if ext.is_empty() {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("text")
            } else {
                ext.as_str()
            };
            let (view, _buf) = build_source_view(lang_hint, &content, true);
            let scroller = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .vexpand(true)
                .hexpand(true)
                .child(&view)
                .build();
            self.preview_container.append(&scroller);
        }
    }

    fn append_markdown_view(&self, markdown: &str, cwd: Option<PathBuf>) {
        let callbacks = MarkdownCallbacks {
            on_toast: Rc::clone(&self.on_toast),
            on_open_uri: Rc::clone(&self.on_open_uri),
            on_preview: None,
            session_cwd: cwd,
            code_line_numbers: Rc::clone(&self.code_line_numbers),
        };
        let mut md_view = MarkdownView::new(callbacks);
        md_view.push_chunk(markdown);
        md_view.finish();

        let pad = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(14)
            .margin_end(14)
            .build();
        pad.append(md_view.widget());

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .child(&pad)
            .build();
        self.preview_container.append(&scroller);
    }
}

fn build_full_diff_view(
    old_text: &str,
    new_text: &str,
    added: usize,
    removed: usize,
) -> gtk::Box {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .vexpand(true)
        .hexpand(true)
        .build();

    let stats_bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    if added > 0 {
        stats_bar.append(
            &gtk::Label::builder()
                .label(format!("+{added} добавлено"))
                .css_classes(["diff-stat-add"])
                .build(),
        );
    }
    if removed > 0 {
        stats_bar.append(
            &gtk::Label::builder()
                .label(format!("-{removed} удалено"))
                .css_classes(["diff-stat-del"])
                .build(),
        );
    }
    outer.append(&stats_bar);

    let unified = TextDiff::from_lines(old_text, new_text)
        .unified_diff()
        .context_radius(3)
        .to_string();
    let (view, _buf) = build_source_view("diff", &unified, true);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&view)
        .build();

    outer.append(&scroller);
    outer
}

fn build_empty_placeholder(icon_name: &str, title: &str, description: &str) -> gtk::Box {
    let box_el = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .vexpand(true)
        .margin_start(24)
        .margin_end(24)
        .build();
    let ic = gtk::Image::builder()
        .icon_name(icon_name)
        .pixel_size(32)
        .css_classes(["dim-label"])
        .build();
    let t = gtk::Label::builder()
        .label(title)
        .css_classes(["heading"])
        .build();
    let d = gtk::Label::builder()
        .label(description)
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label", "caption"])
        .build();
    box_el.append(&ic);
    box_el.append(&t);
    box_el.append(&d);
    box_el
}

fn extract_copyable_text(kind: &PreviewObjectKind) -> Option<String> {
    match kind {
        PreviewObjectKind::Code { code, .. } => Some(code.clone()),
        PreviewObjectKind::CommandOutput { output, .. } => Some(output.clone()),
        PreviewObjectKind::MarkdownText { markdown } => Some(markdown.clone()),
        PreviewObjectKind::Diff { new_text, .. } => Some(new_text.clone()),
        PreviewObjectKind::RawDiff { diff_text, .. } => Some(diff_text.clone()),
        PreviewObjectKind::File { path } => std::fs::read_to_string(path).ok(),
        PreviewObjectKind::Image { .. } => None,
    }
}

fn build_paned_stack(entries: Vec<(gtk::Widget, bool)>) -> Option<gtk::Widget> {
    let mut iter = entries.into_iter().rev();
    let (mut acc_widget, mut acc_collapsed) = iter.next()?;
    for (top_widget, top_collapsed) in iter {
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
            .build();
        paned.add_css_class("vscode-paned");
        acc_widget = paned.upcast();
        acc_collapsed = both_collapsed;
    }
    Some(acc_widget)
}

fn extract_file_path(kind: &PreviewObjectKind) -> Option<PathBuf> {
    match kind {
        PreviewObjectKind::Diff { path, .. } => Some(PathBuf::from(path)),
        PreviewObjectKind::RawDiff { path, .. }
        | PreviewObjectKind::File { path }
        | PreviewObjectKind::Image { path } => Some(path.clone()),
        _ => None,
    }
}
