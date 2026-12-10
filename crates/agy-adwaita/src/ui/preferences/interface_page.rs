use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{AppSettings, ChatWidthPref, ColorSchemePref, SendKeyPref};

use super::apply_color_scheme;
use super::helpers::PreferencesContext;

/// Builds Page 4 ("Чат и интерфейс"), where all controls apply and persist live.
pub(super) fn build_interface_page(
    current: &AppSettings,
    ctx: &Rc<PreferencesContext>,
) -> adw::PreferencesPage {
    let ui_page = adw::PreferencesPage::builder()
        .name("interface")
        .title("Чат и интерфейс")
        .icon_name("preferences-desktop-appearance-symbolic")
        .build();

    let theme_group = adw::PreferencesGroup::builder()
        .title("Оформление")
        .description("Изменения применяются мгновенно без переподключения")
        .build();

    let theme_model = gtk::StringList::new(&["Системная", "Светлая", "Тёмная"]);
    let theme_row = adw::ComboRow::builder()
        .title("Цветовая схема")
        .model(&theme_model)
        .selected(current.color_scheme.to_index())
        .build();

    let width_model = gtk::StringList::new(&[
        "Компактная (680 px)",
        "Стандартная (760 px)",
        "Широкая (920 px)",
    ]);
    let width_row = adw::ComboRow::builder()
        .title("Ширина ленты чата")
        .model(&width_model)
        .selected(current.chat_width.to_index())
        .build();

    theme_group.add(&theme_row);
    theme_group.add(&width_row);
    ui_page.add(&theme_group);

    let render_group = adw::PreferencesGroup::builder()
        .title("Отображение ответов")
        .build();

    let smooth_row = adw::SwitchRow::builder()
        .title("Плавный вывод текста (60 FPS)")
        .subtitle("Сглаживать появление чанков при стриминге ответа")
        .active(current.smooth_streaming)
        .build();

    let thinking_row = adw::SwitchRow::builder()
        .title("Показывать рассуждения (Thinking)")
        .subtitle("Отображать сворачиваемые блоки размышлений модели")
        .active(current.show_thinking)
        .build();

    let line_nums_row = adw::SwitchRow::builder()
        .title("Номера строк в блоках кода")
        .subtitle("Применяется ко всем новым блокам кода")
        .active(current.code_line_numbers)
        .build();

    render_group.add(&smooth_row);
    render_group.add(&thinking_row);
    render_group.add(&line_nums_row);
    ui_page.add(&render_group);

    let input_group = adw::PreferencesGroup::builder()
        .title("Ввод сообщений")
        .build();

    let send_key_model = gtk::StringList::new(&[
        "Enter (Shift+Enter — перенос строки)",
        "Ctrl+Enter (Enter — перенос строки)",
    ]);
    let send_key_row = adw::ComboRow::builder()
        .title("Отправка сообщения")
        .model(&send_key_model)
        .selected(current.send_key.to_index())
        .build();

    input_group.add(&send_key_row);
    ui_page.add(&input_group);

    {
        let ctx_c = Rc::clone(ctx);
        theme_row.connect_selected_notify(move |row| {
            let pref = ColorSchemePref::from_index(row.selected());
            apply_color_scheme(pref);
            ctx_c.emit_live(|s| s.color_scheme = pref);
        });
    }
    {
        let ctx_c = Rc::clone(ctx);
        width_row.connect_selected_notify(move |row| {
            let pref = ChatWidthPref::from_index(row.selected());
            ctx_c.emit_live(|s| s.chat_width = pref);
        });
    }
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
    {
        let ctx_c = Rc::clone(ctx);
        send_key_row.connect_selected_notify(move |row| {
            let pref = SendKeyPref::from_index(row.selected());
            ctx_c.emit_live(|s| s.send_key = pref);
        });
    }

    ui_page
}
