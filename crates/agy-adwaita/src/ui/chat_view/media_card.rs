use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use serde_json::{Map, Value};

use crate::i18n;
use crate::state::{PreviewItem, PreviewObjectKind, folder_display_name};

use super::tool_cards::collapse_single_line;

const INLINE_IMAGE_MAX_HEIGHT: i32 = 360;
const TERMINAL_SCROLL_MAX_HEIGHT: i32 = 260;
const MAX_INLINE_TERMINAL_CHARS: usize = 16 * 1024;
const MAX_COPY_TERMINAL_BYTES: usize = 256 * 1024;
const MEDIA_CACHE_MAX_FILES: usize = 64;
const MEDIA_CACHE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Decodes an ACP `ContentBlock::Image` payload from raw base64, a `data:image/...;base64,...`
/// data URI, or a local `file://` URI, returning `(bytes, mime_type, display_name)`.
pub(super) fn decode_image_content(
    data: &str,
    mime_type: &str,
    uri: Option<&str>,
) -> Option<(Vec<u8>, String, String)> {
    let trimmed_data = data.trim();
    let trimmed_uri = uri.map(str::trim).filter(|u| !u.is_empty());

    let (bytes, uri_mime) = if !trimmed_data.is_empty() {
        decode_base64_or_data_uri(trimmed_data)?
    } else if let Some(u) = trimmed_uri {
        if u.starts_with("data:") {
            decode_base64_or_data_uri(u)?
        } else {
            let local_path = resolve_local_uri_path(u)?;
            let raw = std::fs::read(&local_path).ok()?;
            if raw.is_empty() {
                return None;
            }
            (raw, infer_mime_from_path(&local_path))
        }
    } else {
        return None;
    };

    if bytes.is_empty() {
        return None;
    }

    let resolved_mime = uri_mime
        .or_else(|| {
            let m = mime_type.trim();
            (!m.is_empty()).then(|| m.to_string())
        })
        .or_else(|| infer_image_mime_from_bytes(&bytes))
        .unwrap_or_else(|| "image/png".to_string());

    let display_name = trimmed_uri
        .filter(|u| !u.starts_with("data:"))
        .and_then(|u| {
            let p = resolve_local_uri_path(u).unwrap_or_else(|| PathBuf::from(u));
            let name = folder_display_name(&p);
            (!name.is_empty()).then_some(name)
        })
        .unwrap_or_else(|| format!("image.{}", mime_extension(&resolved_mime, "png")));

    Some((bytes, resolved_mime, display_name))
}

fn decode_base64_or_data_uri(input: &str) -> Option<(Vec<u8>, Option<String>)> {
    let trimmed = input.trim();
    let (payload, data_uri_mime) = if let Some(rest) = trimmed.strip_prefix("data:") {
        let (meta, body) = rest.split_once(',')?;
        let mut mime_opt = None;
        let mut is_base64 = false;
        for part in meta.split(';') {
            let p = part.trim();
            if p.eq_ignore_ascii_case("base64") {
                is_base64 = true;
            } else if !p.is_empty() && p.contains('/') && mime_opt.is_none() {
                mime_opt = Some(p.to_string());
            }
        }
        if !is_base64 {
            return None;
        }
        (body, mime_opt)
    } else {
        (trimmed, None)
    };

    let compact: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return None;
    }
    let decoded = glib::base64_decode(&compact);
    if decoded.is_empty() {
        return None;
    }
    Some((decoded, data_uri_mime))
}

fn resolve_local_uri_path_raw(uri: &str) -> PathBuf {
    if let Some(rest) = uri.strip_prefix("file://") {
        let unescaped = rest.replace("%20", " ");
        return PathBuf::from(unescaped);
    }
    PathBuf::from(uri)
}

fn resolve_local_uri_path(uri: &str) -> Option<PathBuf> {
    let p = resolve_local_uri_path_raw(uri);
    p.is_file().then_some(p)
}

pub(super) fn media_cache_dir() -> PathBuf {
    glib::user_cache_dir().join("agy-adwaita").join("media")
}

fn prune_media_cache(dir: &Path, keep_file: Option<&Path>, max_files: usize, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        total_bytes = total_bytes.saturating_add(size);
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        files.push((path, size, modified));
    }

    if files.len() <= max_files && total_bytes <= max_bytes {
        return;
    }

    // Oldest-first eviction
    files.sort_by_key(|(_, _, mtime)| *mtime);
    let mut remaining = files.len();
    for (path, size, _) in files {
        if remaining <= max_files && total_bytes <= max_bytes {
            break;
        }
        if keep_file.is_some_and(|keep| keep == path.as_path()) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            remaining = remaining.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

fn infer_mime_from_path(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        _ => return None,
    };
    Some(mime.to_string())
}

fn infer_image_mime_from_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png".to_string())
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg".to_string())
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif".to_string())
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp".to_string())
    } else {
        None
    }
}

fn mime_extension(mime_type: &str, fallback: &str) -> String {
    let sub = mime_type
        .split(';')
        .next()
        .unwrap_or(mime_type)
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match sub.as_str() {
        "" => fallback.to_string(),
        "jpeg" => "jpg".to_string(),
        "svg+xml" => "svg".to_string(),
        "mpeg" => "mp3".to_string(),
        "x-wav" | "wave" => "wav".to_string(),
        "mp4" | "x-m4a" => "m4a".to_string(),
        other => other.to_string(),
    }
}

/// Builds an inline rounded image card for `ContentBlock::Image`, registering an
/// `InlineImage` `PreviewItem` and opening it in the Preview Pane on click.
pub(super) fn build_model_image_card(
    data: &str,
    mime_type: &str,
    uri: Option<&str>,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    on_register_object: Option<Rc<dyn Fn(PreviewItem)>>,
) -> Option<gtk::Box> {
    let trimmed_data = data.trim();
    let trimmed_uri = uri.map(str::trim).filter(|u| !u.is_empty());

    // Local file URIs without inline base64 payload are loaded off the GTK main thread.
    if trimmed_data.is_empty()
        && let Some(u) = trimmed_uri
        && !u.starts_with("data:")
    {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["media-card", "media-image-card"])
            .build();
        let placeholder = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        placeholder.append(&libadwaita::Spinner::new());
        placeholder.append(
            &gtk::Label::builder()
                .label(i18n::t("chat.media.loading_image"))
                .css_classes(["dim-label", "caption"])
                .build(),
        );
        card.append(&placeholder);

        let local_path = resolve_local_uri_path_raw(u);
        let mime_owned = mime_type.to_string();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let res = if local_path.is_file() {
                std::fs::read(&local_path)
                    .ok()
                    .filter(|b| !b.is_empty())
                    .map(|bytes| {
                        let resolved_mime = infer_mime_from_path(&local_path)
                            .or_else(|| {
                                let m = mime_owned.trim();
                                (!m.is_empty()).then(|| m.to_string())
                            })
                            .or_else(|| infer_image_mime_from_bytes(&bytes))
                            .unwrap_or_else(|| "image/png".to_string());
                        let name = {
                            let n = folder_display_name(&local_path);
                            if n.is_empty() {
                                format!("image.{}", mime_extension(&resolved_mime, "png"))
                            } else {
                                n
                            }
                        };
                        (bytes, resolved_mime, name)
                    })
            } else {
                None
            };
            let _ = tx.send_blocking(res);
        });

        let card_weak = card.downgrade();
        glib::spawn_future_local(async move {
            let Ok(Some((bytes, resolved_mime, name))) = rx.recv().await else {
                if let Some(c) = card_weak.upgrade() {
                    c.set_visible(false);
                }
                return;
            };
            let Some(c) = card_weak.upgrade() else {
                return;
            };
            while let Some(child) = c.first_child() {
                c.remove(&child);
            }
            populate_image_card_from_bytes(
                &c,
                bytes,
                resolved_mime,
                name,
                on_open_preview,
                on_register_object,
            );
        });

        return Some(card);
    }

    let (bytes, resolved_mime, name) = decode_image_content(data, mime_type, uri)?;
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["media-card", "media-image-card"])
        .build();
    if !populate_image_card_from_bytes(
        &card,
        bytes,
        resolved_mime,
        name,
        on_open_preview,
        on_register_object,
    ) {
        return None;
    }
    Some(card)
}

fn populate_image_card_from_bytes(
    card: &gtk::Box,
    bytes: Vec<u8>,
    resolved_mime: String,
    name: String,
    on_open_preview: Option<Rc<dyn Fn(PreviewItem)>>,
    on_register_object: Option<Rc<dyn Fn(PreviewItem)>>,
) -> bool {
    let gbytes = glib::Bytes::from(&bytes);
    let Ok(texture) = gdk::Texture::from_bytes(&gbytes) else {
        return false;
    };

    let width = texture.width();
    let height = texture.height();
    let fmt = mime_extension(&resolved_mime, "img").to_ascii_uppercase();
    let size_text = format_byte_size(bytes.len() as u64);

    let preview_item = PreviewItem {
        id: format!("inline-img:{:016x}", fnv1a_64(&bytes)),
        title: name,
        subtitle: Some(format!("{width}×{height} · {size_text}")),
        icon_name: "agy-photo-symbolic",
        badge: Some(fmt.clone()),
        kind: PreviewObjectKind::InlineImage {
            name: format!("image.{}", mime_extension(&resolved_mime, "png")),
            mime_type: resolved_mime,
            bytes,
        },
    };

    if let Some(reg_cb) = on_register_object {
        reg_cb(preview_item.clone());
    }

    let pic = gtk::Picture::for_paintable(&texture);
    pic.set_can_shrink(true);
    pic.set_content_fit(gtk::ContentFit::Contain);
    if height > 0 {
        pic.set_height_request(height.clamp(80, INLINE_IMAGE_MAX_HEIGHT));
    }

    let pic_btn = gtk::Button::builder()
        .child(&pic)
        .tooltip_text(i18n::t("chat.media.open_image_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat", "media-image-btn"])
        .build();

    let caption_row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .css_classes(["media-caption-bar"])
        .build();

    let icon = gtk::Image::from_icon_name("agy-photo-symbolic");
    icon.add_css_class("dim-label");

    let caption_lbl = gtk::Label::builder()
        .label(format!("{width}×{height} · {fmt} · {size_text}"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();

    caption_row.append(&icon);
    caption_row.append(&caption_lbl);

    if let Some(open_cb) = on_open_preview {
        let shared_item = Rc::new(preview_item);
        let item_for_pic = Rc::clone(&shared_item);
        let cb_for_pic = Rc::clone(&open_cb);
        pic_btn.connect_clicked(move |_| cb_for_pic((*item_for_pic).clone()));

        let open_btn = gtk::Button::builder()
            .label(i18n::t("chat.media.open"))
            .focus_on_click(false)
            .css_classes(["flat", "caption", "capsule-more-link"])
            .build();
        open_btn.connect_clicked(move |_| open_cb((*shared_item).clone()));
        caption_row.append(&open_btn);
    }

    card.append(&pic_btn);
    card.append(&caption_row);
    true
}

/// Decodes an ACP `ContentBlock::Audio` payload from raw base64 or a `data:audio/...;base64,...`
/// data URI, returning `(bytes, mime_type, extension)`.
pub(super) fn decode_audio_content(data: &str, mime_type: &str) -> Option<(Vec<u8>, String, String)> {
    let (bytes, data_uri_mime) = decode_base64_or_data_uri(data)?;
    let resolved_mime = data_uri_mime
        .or_else(|| {
            let m = mime_type.trim();
            (!m.is_empty()).then(|| m.to_string())
        })
        .unwrap_or_else(|| "audio/mpeg".to_string());
    let ext = mime_extension(&resolved_mime, "audio");
    Some((bytes, resolved_mime, ext))
}

/// Builds a native `gtk::MediaControls` audio player card backed by a per-user XDG cache file
/// written off the GTK main thread.
pub(super) fn build_model_audio_card(
    data: &str,
    mime_type: &str,
    on_toast: Rc<dyn Fn(&str)>,
) -> Option<gtk::Box> {
    let (bytes, _resolved_mime, ext) = decode_audio_content(data, mime_type)?;
    let size_label = format_byte_size(bytes.len() as u64);
    let media_dir = media_cache_dir();
    let file_path = media_dir.join(format!("audio-{:016x}.{ext}", fnv1a_64(&bytes)));

    let media_file = gtk::MediaFile::new();
    let controls = gtk::MediaControls::new(Some(&media_file));

    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let res = (|| -> Result<PathBuf, String> {
            std::fs::create_dir_all(&media_dir).map_err(|err| {
                i18n::tf("chat.media.audio_prepare_err", &[("err", &err.to_string())])
            })?;
            if !file_path.exists() {
                std::fs::write(&file_path, &bytes).map_err(|err| {
                    i18n::tf("chat.media.audio_write_err", &[("err", &err.to_string())])
                })?;
            }
            prune_media_cache(
                &media_dir,
                Some(&file_path),
                MEDIA_CACHE_MAX_FILES,
                MEDIA_CACHE_MAX_BYTES,
            );
            Ok(file_path)
        })();
        let _ = tx.send_blocking(res);
    });

    let mf_weak = media_file.downgrade();
    glib::spawn_future_local(async move {
        let Ok(res) = rx.recv().await else {
            return;
        };
        match res {
            Ok(path) => {
                if let Some(mf) = mf_weak.upgrade() {
                    mf.set_file(Some(&gio::File::for_path(&path)));
                }
            }
            Err(err) => {
                on_toast(&err);
            }
        }
    });

    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["media-card", "media-audio-card"])
        .build();

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let icon = gtk::Image::from_icon_name("agy-music-symbolic");
    icon.add_css_class("dim-label");

    let title_lbl = gtk::Label::builder()
        .label(i18n::t("chat.media.audio_title"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .css_classes(["caption", "heading"])
        .build();

    let pill = gtk::Label::builder()
        .label(format!("{} · {}", ext.to_ascii_uppercase(), size_label))
        .css_classes(["media-pill", "caption", "monospace"])
        .build();

    header.append(&icon);
    header.append(&title_lbl);
    header.append(&pill);

    card.append(&header);
    card.append(&controls);
    Some(card)
}

/// Extracts real terminal output text (`output`, `stdout`, `stderr`, `combined`, `text`)
/// and optional exit code (`exitCode` / `exit_code`) from `raw_output` or `extra` metadata.
pub(super) fn extract_terminal_output(
    terminal_id: &str,
    raw_output: Option<&Value>,
    extra: &Map<String, Value>,
) -> (Option<String>, Option<i64>) {
    let mut exit_code = raw_output
        .and_then(extract_exit_code_from_value)
        .or_else(|| extract_exit_code_from_map(extra));

    let mut text = raw_output.and_then(extract_text_from_value);
    if text.is_none() {
        text = extract_text_from_map(extra);
    }

    if (text.is_none() || exit_code.is_none())
        && !terminal_id.trim().is_empty()
        && let Some(term_obj) = extra
            .get("terminals")
            .and_then(Value::as_object)
            .and_then(|m| m.get(terminal_id))
            .or_else(|| extra.get("terminal"))
    {
        if text.is_none() {
            text = extract_text_from_value(term_obj);
        }
        if exit_code.is_none() {
            exit_code = extract_exit_code_from_value(term_obj);
        }
    }

    (text, exit_code)
}

fn extract_exit_code_from_value(val: &Value) -> Option<i64> {
    val.as_object().and_then(extract_exit_code_from_map)
}

fn extract_exit_code_from_map(map: &Map<String, Value>) -> Option<i64> {
    for key in ["exitCode", "exit_code", "code", "statusCode", "status_code"] {
        if let Some(code) = map.get(key).and_then(Value::as_i64) {
            return Some(code);
        }
    }
    None
}

fn extract_text_from_value(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return (!s.trim().is_empty()).then(|| s.to_string());
    }
    val.as_object().and_then(extract_text_from_map)
}

fn extract_text_from_map(map: &Map<String, Value>) -> Option<String> {
    for key in ["combined", "output", "text", "content"] {
        if let Some(s) = map.get(key).and_then(Value::as_str)
            && !s.trim().is_empty()
        {
            return Some(s.to_string());
        }
    }

    let stdout = map
        .get("stdout")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let stderr = map
        .get("stderr")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());

    match (stdout, stderr) {
        (Some(out), Some(err)) => Some(format!(
            "{}\n{}",
            out.trim_end_matches('\n'),
            err.trim_end_matches('\n')
        )),
        (Some(out), None) => Some(out.to_string()),
        (None, Some(err)) => Some(err.to_string()),
        (None, None) => None,
    }
}

/// Builds a height-capped scrollable monospace terminal/stdout viewer (`max_content_height = 220`)
/// with top micro-bar (label, exit code badge, Copy, and `[👁]` Full Output button).
pub(super) fn build_scrollable_terminal_output(
    label: &str,
    output: &str,
    exit_code: Option<i64>,
    failed: bool,
    on_toast: Option<Rc<dyn Fn(&str)>>,
    on_open_full: Option<Rc<dyn Fn()>>,
) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["terminal-output-card"])
        .build();

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk::Align::Center)
        .css_classes(["terminal-output-header"])
        .build();

    let term_icon = gtk::Image::from_icon_name("agy-terminal-symbolic");
    term_icon.add_css_class("dim-label");

    let header_cmd = collapse_single_line(label, 96);
    let lbl = gtk::Label::builder()
        .label(&header_cmd)
        .tooltip_text(label)
        .halign(gtk::Align::Start)
        .hexpand(true)
        .width_chars(0)
        .single_line_mode(true)
        .lines(1)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["caption", "monospace", "dim-label"])
        .build();

    header.append(&term_icon);
    header.append(&lbl);

    if exit_code.is_some() || failed {
        let code = exit_code.unwrap_or(1);
        let is_ok = code == 0 && !failed;
        let badge = gtk::Label::builder()
            .label(format!("exit {code}"))
            .css_classes([
                "terminal-exit-badge",
                "caption",
                "monospace",
                if is_ok { "exit-ok" } else { "exit-fail" },
            ])
            .build();
        header.append(&badge);
    }

    let copy_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text(i18n::t("chat.media.copy_output_tooltip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let output_for_copy = if output.len() > MAX_COPY_TERMINAL_BYTES {
        let mut cut = MAX_COPY_TERMINAL_BYTES;
        while cut > 0 && !output.is_char_boundary(cut) {
            cut -= 1;
        }
        output[..cut].to_string()
    } else {
        output.to_string()
    };
    copy_btn.connect_clicked(move |_| {
        if let Some(display) = gdk::Display::default() {
            display.clipboard().set_text(&output_for_copy);
        }
        if let Some(toast_cb) = &on_toast {
            toast_cb(i18n::t("chat.media.output_copied_toast"));
        }
    });
    header.append(&copy_btn);

    if let Some(open_cb) = on_open_full {
        let full_btn = gtk::Button::builder()
            .icon_name("agy-eye-symbolic")
            .tooltip_text(i18n::t("chat.output.open_full_tooltip"))
            .focus_on_click(false)
            .css_classes(["flat", "circular", "capsule-mini-btn"])
            .build();
        full_btn.connect_clicked(move |_| open_cb());
        header.append(&full_btn);
    }

    let buffer = gtk::TextBuffer::new(None);
    let inline_text = tail_capped_terminal_text(output, MAX_INLINE_TERMINAL_CHARS);
    buffer.set_text(&inline_text);

    let text_view = gtk::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .hexpand(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .css_classes(["terminal-output-view"])
        .build();

    // Estimate wrapped visual lines (~64 chars/row) so short/medium outputs never collapse
    // into a tiny 2-line slit inside GtkRevealer before the TextView finishes its first layout pass.
    let est_visual_lines: usize = inline_text
        .lines()
        .map(|line| (line.chars().count().max(1)).div_ceil(64))
        .sum::<usize>()
        .max(1);
    let min_height = ((est_visual_lines as i32) * 19 + 22).clamp(56, TERMINAL_SCROLL_MAX_HEIGHT);

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .propagate_natural_width(false)
        .propagate_natural_height(true)
        .min_content_height(min_height)
        .max_content_height(TERMINAL_SCROLL_MAX_HEIGHT)
        .child(&text_view)
        .build();

    // For long multi-page outputs, keep the tail visible only while already near bottom
    // (never yank the scroll position on window resize if the user scrolled up to read).
    if est_visual_lines > 13 {
        let vadj = scroller.vadjustment();
        let near_bottom = Rc::new(Cell::new(true));
        let programmatic = Rc::new(Cell::new(false));
        let last_val = Rc::new(Cell::new(0.0f64));

        {
            let nb = Rc::clone(&near_bottom);
            let prog = Rc::clone(&programmatic);
            let lv = Rc::clone(&last_val);
            vadj.connect_value_changed(move |adj| {
                if prog.get() {
                    return;
                }
                let val = adj.value();
                let prev_val = lv.replace(val);
                let overflow = (adj.upper() - adj.page_size()).max(0.0);
                if overflow <= 1.0 {
                    nb.set(true);
                    return;
                }
                let dist = (overflow - val).max(0.0);
                if dist > 24.0 && val < prev_val - 1.0 {
                    nb.set(false);
                } else if dist <= 16.0 {
                    nb.set(true);
                }
            });
        }

        {
            let nb = Rc::clone(&near_bottom);
            let prog = Rc::clone(&programmatic);
            let lv = Rc::clone(&last_val);
            vadj.connect_upper_notify(move |adj| {
                if !nb.get() {
                    return;
                }
                let target = (adj.upper() - adj.page_size()).max(0.0);
                prog.set(true);
                adj.set_value(target);
                lv.set(target);
                prog.set(false);
            });
        }

        let vadj_init = scroller.vadjustment().downgrade();
        let nb_init = Rc::clone(&near_bottom);
        let prog_init = Rc::clone(&programmatic);
        let lv_init = Rc::clone(&last_val);
        glib::idle_add_local_once(move || {
            if !nb_init.get() {
                return;
            }
            if let Some(adj) = vadj_init.upgrade() {
                let target = (adj.upper() - adj.page_size()).max(0.0);
                prog_init.set(true);
                adj.set_value(target);
                lv_init.set(target);
                prog_init.set(false);
            }
        });
    }

    card.append(&header);
    card.append(&scroller);
    card
}

fn tail_capped_terminal_text(output: &str, max_bytes: usize) -> String {
    if output.len() <= max_bytes {
        return output.to_string();
    }
    let mut start = output.len() - max_bytes;
    while start < output.len() && !output.is_char_boundary(start) {
        start += 1;
    }
    if let Some(nl) = output[start..].find('\n') {
        start += nl + 1;
    }
    i18n::tf(
        "chat.media.output_truncated",
        &[
            ("kb", &(max_bytes / 1024).to_string()),
            ("tail", &output[start..]),
        ],
    )
}

fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        i18n::tf("chat.media.bytes", &[("n", &bytes.to_string())])
    } else if bytes < 1024 * 1024 {
        i18n::tf(
            "chat.media.kilobytes",
            &[("n", &format!("{:.1}", bytes as f64 / 1024.0))],
        )
    } else {
        i18n::tf(
            "chat.media.megabytes",
            &[("n", &format!("{:.1}", bytes as f64 / (1024.0 * 1024.0)))],
        )
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, json};

    use super::{
        decode_audio_content, decode_image_content, extract_terminal_output, media_cache_dir,
        prune_media_cache,
    };

    #[test]
    fn decodes_raw_base64_data_uri_and_local_file_image_payloads() {
        // "\x89PNG\r\n\x1a\n" base64-encoded
        let png_b64 = "iVBORw0KGgo=";
        let (bytes, mime, name) =
            decode_image_content(png_b64, "image/png", None).expect("raw base64");
        assert_eq!(bytes, b"\x89PNG\r\n\x1a\n");
        assert_eq!(mime, "image/png");
        assert_eq!(name, "image.png");

        let data_uri = "data:image/jpeg;base64,/9j/4AAQ";
        let (jpg_bytes, jpg_mime, jpg_name) =
            decode_image_content(data_uri, "", Some("/tmp/photo.jpg")).expect("data uri");
        assert_eq!(jpg_bytes, vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]);
        assert_eq!(jpg_mime, "image/jpeg");
        assert_eq!(jpg_name, "photo.jpg");

        let temp_img = std::env::temp_dir().join("agy-adwaita-test-image.png");
        std::fs::write(&temp_img, b"\x89PNG\r\n\x1a\nTEST").unwrap();
        let file_uri = format!("file://{}", temp_img.display());
        let (file_bytes, file_mime, file_name) =
            decode_image_content("", "", Some(&file_uri)).expect("local file uri");
        let _ = std::fs::remove_file(&temp_img);
        assert_eq!(file_bytes, b"\x89PNG\r\n\x1a\nTEST");
        assert_eq!(file_mime, "image/png");
        assert_eq!(file_name, "agy-adwaita-test-image.png");

        assert!(decode_image_content("", "", None).is_none());
    }

    #[test]
    fn decodes_audio_base64_and_data_uri() {
        let (bytes, mime, ext) =
            decode_audio_content("data:audio/ogg;base64,T2dnUw==", "audio/mpeg")
                .expect("audio data uri");
        assert_eq!(bytes, b"OggS");
        assert_eq!(mime, "audio/ogg");
        assert_eq!(ext, "ogg");
    }

    #[test]
    fn extracts_terminal_output_and_exit_code_from_raw_output_and_extra() {
        let extra = Map::new();
        let raw = json!({
            "output": "running tests...\nall ok\n",
            "exitCode": 0
        });
        assert_eq!(
            extract_terminal_output("term-1", Some(&raw), &extra),
            (Some("running tests...\nall ok\n".to_string()), Some(0))
        );

        let raw_streams = json!({
            "stdout": "line 1\n",
            "stderr": "warning: unused\n",
            "exit_code": 2
        });
        assert_eq!(
            extract_terminal_output("term-2", Some(&raw_streams), &extra),
            (Some("line 1\nwarning: unused".to_string()), Some(2))
        );

        let mut extra_only = Map::new();
        extra_only.insert(
            "terminals".to_string(),
            json!({
                "term-3": {
                    "combined": "fallback output",
                    "code": 1
                }
            }),
        );
        assert_eq!(
            extract_terminal_output("term-3", None, &extra_only),
            (Some("fallback output".to_string()), Some(1))
        );
    }

    #[test]
    fn media_cache_uses_user_cache_dir_and_prunes_oldest_files() {
        let cache = media_cache_dir();
        assert!(cache.ends_with("agy-adwaita/media"));
        assert!(!cache.starts_with("/tmp/agy-adwaita-media"));

        let test_dir = std::env::temp_dir().join(format!(
            "agy-adwaita-media-prune-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&test_dir);
        std::fs::create_dir_all(&test_dir).expect("create test dir");

        let f1 = test_dir.join("a.bin");
        let f2 = test_dir.join("b.bin");
        let f3 = test_dir.join("c.bin");
        std::fs::write(&f1, vec![1u8; 10]).expect("write f1");
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f2, vec![2u8; 10]).expect("write f2");
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(&f3, vec![3u8; 10]).expect("write f3");

        prune_media_cache(&test_dir, Some(&f3), 2, 1024);
        assert!(!f1.exists(), "oldest file should be pruned");
        assert!(f2.exists());
        assert!(f3.exists());

        let _ = std::fs::remove_dir_all(&test_dir);
    }
}
