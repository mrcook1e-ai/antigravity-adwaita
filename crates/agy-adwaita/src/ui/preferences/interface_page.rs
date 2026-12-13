use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::icons::{ICON_RESOURCE_PREFIX, apply_app_icon};
use crate::state::{AppIconPref, AppSettings, ChatWidthPref, ColorSchemePref, SendKeyPref};

use super::apply_color_scheme;
use super::helpers::{PreferencesContext, add_row_icon, build_segmented_toggle};

fn build_mini_window_preview(scheme: ColorSchemePref) -> gtk::Box {
    let preview = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .hexpand(true)
        .overflow(gtk::Overflow::Hidden)
        .css_classes([
            "pref-theme-preview",
            match scheme {
                ColorSchemePref::System => "pref-theme-preview-system",
                ColorSchemePref::Light => "pref-theme-preview-light",
                ColorSchemePref::Dark => "pref-theme-preview-dark",
            },
        ])
        .build();

    let is_dark = matches!(scheme, ColorSchemePref::Dark);
    let is_split = matches!(scheme, ColorSchemePref::System);

    if is_split {
        // Half light / half dark miniature window preview
        let split_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .homogeneous(true)
            .vexpand(true)
            .build();
        split_row.append(&build_mini_half(false));
        split_row.append(&build_mini_half(true));
        preview.append(&split_row);
    } else {
        preview.append(&build_mini_half(is_dark));
    }

    preview
}

fn build_mini_half(dark: bool) -> gtk::Box {
    let col = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .hexpand(true)
        .vexpand(true)
        .build();

    let bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes([if dark {
            "pref-mini-bar-dark"
        } else {
            "pref-mini-bar-light"
        }])
        .build();
    for _ in 0..3 {
        let dot = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .css_classes(["pref-mini-dot"])
            .build();
        bar.append(&dot);
    }
    col.append(&bar);

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(8)
        .margin_bottom(8)
        .margin_start(9)
        .margin_end(9)
        .vexpand(true)
        .build();

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes([if dark {
            "pref-mini-card-dark"
        } else {
            "pref-mini-card-light"
        }])
        .build();
    let card_inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(5)
        .margin_bottom(5)
        .margin_start(6)
        .margin_end(6)
        .build();
    let line1 = gtk::Box::builder()
        .width_request(44)
        .halign(gtk::Align::Start)
        .css_classes([if dark {
            "pref-mini-line-dark"
        } else {
            "pref-mini-line-light"
        }])
        .build();
    let line2 = gtk::Box::builder()
        .width_request(28)
        .halign(gtk::Align::Start)
        .css_classes([if dark {
            "pref-mini-line-dark"
        } else {
            "pref-mini-line-light"
        }])
        .build();
    card_inner.append(&line1);
    card_inner.append(&line2);
    card.append(&card_inner);

    let accent = gtk::Box::builder()
        .width_request(34)
        .halign(gtk::Align::End)
        .css_classes(["pref-mini-accent-bar"])
        .build();

    body.append(&card);
    body.append(&accent);
    col.append(&body);
    col
}

fn build_theme_selector_row(
    initial: ColorSchemePref,
    ctx: &Rc<PreferencesContext>,
) -> gtk::ListBoxRow {
    let grid = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .homogeneous(true)
        .spacing(10)
        .css_classes(["pref-theme-grid"])
        .build();

    let options = [
        (ColorSchemePref::System, "Системная"),
        (ColorSchemePref::Light, "Светлая"),
        (ColorSchemePref::Dark, "Тёмная"),
    ];

    let mut group_head: Option<gtk::ToggleButton> = None;
    for (scheme, label) in options {
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        inner.append(&build_mini_window_preview(scheme));
        inner.append(
            &gtk::Label::builder()
                .label(label)
                .halign(gtk::Align::Center)
                .css_classes(["pref-theme-label"])
                .build(),
        );

        let btn = gtk::ToggleButton::builder()
            .child(&inner)
            .active(scheme == initial)
            .focus_on_click(false)
            .css_classes(["pref-theme-btn"])
            .build();
        if let Some(ref head) = group_head {
            btn.set_group(Some(head));
        } else {
            group_head = Some(btn.clone());
        }

        let ctx_c = Rc::clone(ctx);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                apply_color_scheme(scheme);
                ctx_c.emit_live(|s| s.color_scheme = scheme);
            }
        });

        grid.append(&btn);
    }

    gtk::ListBoxRow::builder()
        .activatable(false)
        .selectable(false)
        .child(&grid)
        .build()
}

fn build_app_icon_selector_row(
    initial: AppIconPref,
    ctx: &Rc<PreferencesContext>,
) -> gtk::ListBoxRow {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .css_classes(["pref-icon-section"])
        .build();

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .build();
    header.append(
        &gtk::Label::builder()
            .label("Иконка приложения")
            .halign(gtk::Align::Start)
            .css_classes(["heading"])
            .build(),
    );
    header.append(
        &gtk::Label::builder()
            .label("Обновляет значок окна и ярлык в меню приложений GNOME")
            .halign(gtk::Align::Start)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    outer.append(&header);

    let grid = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .homogeneous(true)
        .build();

    let mut group_head: Option<gtk::ToggleButton> = None;
    for variant in AppIconPref::ALL {
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .halign(gtk::Align::Center)
            .build();

        let res_path = format!(
            "{ICON_RESOURCE_PREFIX}/scalable/apps/{}.svg",
            variant.icon_name()
        );
        let img = gtk::Image::from_resource(&res_path);
        img.set_pixel_size(48);
        img.add_css_class("pref-icon-img");
        inner.append(&img);

        inner.append(
            &gtk::Label::builder()
                .label(variant.label())
                .halign(gtk::Align::Center)
                .css_classes(["pref-theme-label"])
                .build(),
        );

        let btn = gtk::ToggleButton::builder()
            .child(&inner)
            .active(variant == initial)
            .tooltip_text(variant.tooltip())
            .focus_on_click(false)
            .css_classes(["pref-theme-btn", "pref-icon-btn"])
            .build();
        if let Some(ref head) = group_head {
            btn.set_group(Some(head));
        } else {
            group_head = Some(btn.clone());
        }

        let ctx_c = Rc::clone(ctx);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                apply_app_icon(variant);
                ctx_c.emit_live(|s| s.app_icon = variant);
            }
        });

        grid.append(&btn);
    }

    outer.append(&grid);

    gtk::ListBoxRow::builder()
        .activatable(false)
        .selectable(false)
        .child(&outer)
        .build()
}

fn chat_width_subtitle(pref: ChatWidthPref) -> &'static str {
    match pref {
        ChatWidthPref::Compact => "Ширина колонки сообщений: 680 px",
        ChatWidthPref::Standard => "Ширина колонки сообщений: 760 px",
        ChatWidthPref::Wide => "Ширина колонки сообщений: 920 px",
    }
}

fn send_key_subtitle(pref: SendKeyPref) -> &'static str {
    match pref {
        SendKeyPref::Enter => "Перенос строки: Shift+Enter",
        SendKeyPref::CtrlEnter => "Перенос строки: Enter",
    }
}

/// Builds Page 4 ("Интерфейс"), where every visual & typing control applies live in 1 click.
pub(super) fn build_interface_page(
    current: &AppSettings,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesPage {
    let ui_page = adw::PreferencesPage::builder()
        .name("interface")
        .title("Интерфейс")
        .icon_name("agy-palette-symbolic")
        .build();

    // 1. Appearance: GNOME Settings-style visual theme cards + 1-click width toggle
    let theme_group = adw::PreferencesGroup::builder()
        .title("Оформление")
        .build();

    theme_group.add(&build_theme_selector_row(current.color_scheme, ctx));
    theme_group.add(&build_app_icon_selector_row(current.app_icon, ctx));

    let width_row = adw::ActionRow::builder()
        .title("Ширина ленты чата")
        .subtitle(chat_width_subtitle(current.chat_width))
        .build();
    add_row_icon(&width_row, "agy-layout-columns-symbolic");

    let width_row_weak = width_row.downgrade();
    let ctx_w = Rc::clone(ctx);
    let width_seg = build_segmented_toggle(
        &[
            ("Узкая", "Компактная колонка (680 px)"),
            ("Средняя", "Стандартная колонка (760 px)"),
            ("Широкая", "Широкая колонка (920 px)"),
        ],
        current.chat_width.to_index() as usize,
        move |idx| {
            let pref = ChatWidthPref::from_index(idx as u32);
            if let Some(r) = width_row_weak.upgrade() {
                r.set_subtitle(chat_width_subtitle(pref));
            }
            ctx_w.emit_live(|s| s.chat_width = pref);
        },
    );
    width_row.add_suffix(&width_seg);
    theme_group.add(&width_row);
    ui_page.add(&theme_group);

    // 2. Chat & response rendering
    let render_group = adw::PreferencesGroup::builder()
        .title("Чат и отображение")
        .build();

    let smooth_row = adw::SwitchRow::builder()
        .title("Плавный вывод текста")
        .subtitle("Сглаживать появление чанков при стриминге (60 FPS)")
        .active(current.smooth_streaming)
        .build();
    add_row_icon(&smooth_row, "agy-sparkles-symbolic");

    let thinking_row = adw::SwitchRow::builder()
        .title("Блоки рассуждений")
        .subtitle("Показывать сворачиваемые размышления модели")
        .active(current.show_thinking)
        .build();
    add_row_icon(&thinking_row, "agy-bulb-symbolic");

    let line_nums_row = adw::SwitchRow::builder()
        .title("Номера строк в коде")
        .subtitle("Отображать нумерацию строк в новых блоках кода")
        .active(current.code_line_numbers)
        .build();
    add_row_icon(&line_nums_row, "agy-code-dots-symbolic");

    render_group.add(&smooth_row);
    render_group.add(&thinking_row);
    render_group.add(&line_nums_row);
    ui_page.add(&render_group);

    // 3. Keyboard / Send key (1-click segmented toggle, zero truncation)
    let input_group = adw::PreferencesGroup::builder()
        .title("Клавиатура")
        .build();

    let send_row = adw::ActionRow::builder()
        .title("Отправка сообщения")
        .subtitle(send_key_subtitle(current.send_key))
        .build();
    add_row_icon(&send_row, "agy-send-symbolic");

    let send_row_weak = send_row.downgrade();
    let ctx_k = Rc::clone(ctx);
    let send_seg = build_segmented_toggle(
        &[
            ("Enter", "Отправка по Enter, перенос по Shift+Enter"),
            ("Ctrl+Enter", "Отправка по Ctrl+Enter, перенос по Enter"),
        ],
        current.send_key.to_index() as usize,
        move |idx| {
            let pref = SendKeyPref::from_index(idx as u32);
            if let Some(r) = send_row_weak.upgrade() {
                r.set_subtitle(send_key_subtitle(pref));
            }
            ctx_k.emit_live(|s| s.send_key = pref);
        },
    );
    send_row.add_suffix(&send_seg);
    input_group.add(&send_row);
    ui_page.add(&input_group);

    {
        let ctx_c = Rc::clone(ctx);
        smooth_row.connect_active_notify(move |row| {
            let val = row.is_active();
            ctx_c.emit_live(|s| s.smooth_streaming = val);
        });
    }
    {
        let ctx_c = Rc::clone(ctx);
        thinking_row.connect_active_notify(move |row| {
            let val = row.is_active();
            ctx_c.save_cli_setting("showThinking", |cli| cli.show_thinking = val);
            ctx_c.emit_live(|s| s.show_thinking = val);
        });
    }
    {
        let ctx_c = Rc::clone(ctx);
        line_nums_row.connect_active_notify(move |row| {
            let val = row.is_active();
            ctx_c.emit_live(|s| s.code_line_numbers = val);
        });
    }

    ui_page
}
