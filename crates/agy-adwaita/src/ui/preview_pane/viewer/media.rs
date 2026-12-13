use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::gdk::prelude::*;
use gtk::gdk::subclass::prelude::*;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::i18n;
use crate::state::{PreviewItem, compact_path, folder_display_name};

use super::super::{
    PreviewEvent, PreviewEventHandler, build_empty_placeholder, build_empty_placeholder_parts,
    emit_preview_event,
};
use super::editor::{EditableTabHandle, build_editable_file_view};
use super::render::{FileLoadError, MAX_PREVIEW_FILE_BYTES, read_editable_text_file};
use super::search::SearchBarHandle;

const MIN_ZOOM: f64 = 0.1;
const MAX_ZOOM: f64 = 8.0;
const ZOOM_STEP_FACTOR: f64 = 1.25;
const PDF_RENDER_DPI: &str = "150";
const MAX_PDF_PAGE_CACHE: usize = 12;

const RASTER_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "ico", "avif"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "webm", "mkv", "mov", "ogv", "avi"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaBgKind {
    Checker,
    Light,
    Dark,
}

impl MediaBgKind {
    fn css_class(self) -> &'static str {
        match self {
            Self::Checker => "media-bg-checker",
            Self::Light => "media-bg-light",
            Self::Dark => "media-bg-dark",
        }
    }
}

fn extension_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
}

pub(in crate::ui::preview_pane) fn is_svg_extension(path: &Path) -> bool {
    extension_lower(path).is_some_and(|ext| ext == "svg")
}

pub(in crate::ui::preview_pane) fn is_raster_image_extension(path: &Path) -> bool {
    extension_lower(path).is_some_and(|ext| RASTER_IMAGE_EXTENSIONS.contains(&ext.as_str()))
}

pub(in crate::ui::preview_pane) fn is_video_extension(path: &Path) -> bool {
    extension_lower(path).is_some_and(|ext| VIDEO_EXTENSIONS.contains(&ext.as_str()))
}

pub(in crate::ui::preview_pane) fn is_pdf_extension(path: &Path) -> bool {
    extension_lower(path).is_some_and(|ext| ext == "pdf")
}

/// Formats byte size compactly using `B`, `KB`, `MB`, or `GB`.
pub(in crate::ui::preview_pane) fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

/// Computes a human-readable aspect ratio (`16:9`, `1:1`, or `1.78:1` when non-standard).
pub(in crate::ui::preview_pane) fn format_aspect_ratio(width: i32, height: i32) -> String {
    if width <= 0 || height <= 0 {
        return "—".to_string();
    }
    let w = width as u64;
    let h = height as u64;
    let d = gcd_u64(w, h);
    let rw = w / d;
    let rh = h / d;
    if rw <= 32 && rh <= 32 {
        format!("{rw}:{rh}")
    } else {
        format!("{:.2}:1", w as f64 / h as f64)
    }
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

pub(in crate::ui::preview_pane) fn clamp_zoom(scale: f64) -> f64 {
    if !scale.is_finite() {
        return 1.0;
    }
    scale.clamp(MIN_ZOOM, MAX_ZOOM)
}

pub(in crate::ui::preview_pane) fn step_zoom(current: f64, zoom_in: bool) -> f64 {
    let next = if zoom_in {
        current * ZOOM_STEP_FACTOR
    } else {
        current / ZOOM_STEP_FACTOR
    };
    clamp_zoom(next)
}

pub(in crate::ui::preview_pane) fn format_zoom_label(fit_mode: bool, scale: f64) -> String {
    if fit_mode {
        i18n::t("preview.media.zoom_fit").to_string()
    } else {
        format!("{}%", (clamp_zoom(scale) * 100.0).round() as i32)
    }
}

pub(in crate::ui::preview_pane) fn parse_pdfinfo_page_count(output: &str) -> Option<usize> {
    for line in output.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("Pages") {
            let count = val.trim().parse::<usize>().ok()?;
            return (count > 0).then_some(count);
        }
    }
    None
}

mod paintable_imp {
    use super::*;

    #[derive(Default)]
    pub struct ScaledPaintable {
        pub(super) texture: RefCell<Option<gdk::Texture>>,
        pub(super) scale: Cell<Option<f64>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ScaledPaintable {
        const NAME: &'static str = "AgyScaledPaintable";
        type Type = super::ScaledPaintable;
        type ParentType = glib::Object;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for ScaledPaintable {}

    impl PaintableImpl for ScaledPaintable {
        fn flags(&self) -> gdk::PaintableFlags {
            gdk::PaintableFlags::empty()
        }

        fn intrinsic_width(&self) -> i32 {
            let Some(tex) = self.texture.borrow().as_ref().cloned() else {
                return 0;
            };
            let w = tex.width();
            match self.scale.get() {
                Some(s) if w > 0 => ((w as f64) * s).round().max(1.0) as i32,
                _ => w,
            }
        }

        fn intrinsic_height(&self) -> i32 {
            let Some(tex) = self.texture.borrow().as_ref().cloned() else {
                return 0;
            };
            let h = tex.height();
            match self.scale.get() {
                Some(s) if h > 0 => ((h as f64) * s).round().max(1.0) as i32,
                _ => h,
            }
        }

        fn intrinsic_aspect_ratio(&self) -> f64 {
            let Some(tex) = self.texture.borrow().as_ref().cloned() else {
                return 0.0;
            };
            let h = tex.height();
            if h <= 0 {
                0.0
            } else {
                tex.width() as f64 / h as f64
            }
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            if let Some(tex) = self.texture.borrow().as_ref() {
                tex.snapshot(snapshot, width, height);
            }
        }
    }
}

glib::wrapper! {
    pub struct ScaledPaintable(ObjectSubclass<paintable_imp::ScaledPaintable>)
        @implements gdk::Paintable;
}

impl ScaledPaintable {
    fn new() -> Self {
        glib::Object::new()
    }

    fn set_texture(&self, texture: Option<gdk::Texture>) {
        *self.imp().texture.borrow_mut() = texture;
        self.invalidate_size();
        self.invalidate_contents();
    }

    fn texture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    fn set_scale(&self, scale: Option<f64>) {
        self.imp().scale.set(scale);
        self.invalidate_size();
    }
}

#[derive(Clone)]
struct MediaCanvas {
    toolbar: gtk::Box,
    scroller: gtk::ScrolledWindow,
    viewport_box: gtk::Box,
    picture: gtk::Picture,
    paintable: ScaledPaintable,
    zoom_label: gtk::Label,
    fit_btn: gtk::ToggleButton,
    zoom_scale: Rc<Cell<Option<f64>>>,
    suppress_fit_toggle: Rc<Cell<bool>>,
}

impl MediaCanvas {
    fn new(show_bg_switcher: bool, show_one_to_one: bool) -> Self {
        let toolbar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["workspace-sub-bar", "media-toolbar"])
            .build();

        let zoom_out_btn = gtk::Button::builder()
            .label("−")
            .tooltip_text(i18n::t("preview.media.zoom_out_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "caption", "capsule-mini-btn"])
            .build();

        let zoom_label = gtk::Label::builder()
            .label(i18n::t("preview.media.zoom_fit"))
            .width_chars(7)
            .xalign(0.5)
            .css_classes(["caption", "monospace", "dim-label", "media-zoom-label"])
            .build();

        let zoom_in_btn = gtk::Button::builder()
            .label("+")
            .tooltip_text(i18n::t("preview.media.zoom_in_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "caption", "capsule-mini-btn"])
            .build();

        let one_to_one_btn = gtk::Button::builder()
            .label("1:1")
            .tooltip_text(i18n::t("preview.media.zoom_100_tip"))
            .focus_on_click(false)
            .css_classes(["flat", "caption", "preview-mode-btn"])
            .build();

        let fit_btn = gtk::ToggleButton::builder()
            .label(i18n::t("preview.media.zoom_fit"))
            .active(true)
            .tooltip_text(i18n::t("preview.media.zoom_fit_tip"))
            .focus_on_click(false)
            .css_classes(["caption", "preview-mode-btn"])
            .build();

        let zoom_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();
        zoom_group.append(&zoom_out_btn);
        zoom_group.append(&zoom_label);
        zoom_group.append(&zoom_in_btn);
        if show_one_to_one {
            zoom_group.append(&one_to_one_btn);
        }
        zoom_group.append(&fit_btn);

        let spacer = gtk::Box::builder().hexpand(true).build();
        toolbar.append(&zoom_group);
        toolbar.append(&spacer);

        let paintable = ScaledPaintable::new();
        let picture = gtk::Picture::for_paintable(&paintable);
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_hexpand(true);
        picture.set_vexpand(true);

        let viewport_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .hexpand(true)
            .vexpand(true)
            .build();
        if show_bg_switcher {
            viewport_box.add_css_class(MediaBgKind::Checker.css_class());
            append_bg_switcher(&toolbar, &viewport_box);
        }
        viewport_box.append(&picture);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&viewport_box)
            .build();

        let canvas = Self {
            toolbar,
            scroller,
            viewport_box,
            picture,
            paintable,
            zoom_label,
            fit_btn,
            zoom_scale: Rc::new(Cell::new(None)),
            suppress_fit_toggle: Rc::new(Cell::new(false)),
        };

        canvas.wire_zoom_and_pan(&zoom_out_btn, &zoom_in_btn, &one_to_one_btn);
        canvas
    }

    fn set_texture(&self, texture: Option<gdk::Texture>) {
        self.paintable.set_texture(texture);
        self.apply_zoom_mode(self.zoom_scale.get());
    }

    fn apply_zoom_mode(&self, next_scale: Option<f64>) {
        let normalized = next_scale.map(clamp_zoom);
        self.zoom_scale.set(normalized);
        self.paintable.set_scale(normalized);

        match normalized {
            None => {
                self.scroller
                    .set_policy(gtk::PolicyType::Never, gtk::PolicyType::Never);
                self.picture.set_can_shrink(true);
                self.picture.set_content_fit(gtk::ContentFit::Contain);
                self.picture.set_halign(gtk::Align::Fill);
                self.picture.set_valign(gtk::Align::Fill);
                self.picture.set_hexpand(true);
                self.picture.set_vexpand(true);
                self.viewport_box.set_cursor_from_name(None);
                self.zoom_label.set_label(&format_zoom_label(true, 1.0));
            }
            Some(scale) => {
                self.scroller
                    .set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
                self.picture.set_can_shrink(false);
                self.picture.set_content_fit(gtk::ContentFit::Fill);
                self.picture.set_halign(gtk::Align::Center);
                self.picture.set_valign(gtk::Align::Center);
                self.picture.set_hexpand(true);
                self.picture.set_vexpand(true);
                self.viewport_box.set_cursor_from_name(Some("grab"));
                self.zoom_label.set_label(&format_zoom_label(false, scale));
            }
        }

        self.suppress_fit_toggle.set(true);
        self.fit_btn.set_active(normalized.is_none());
        self.suppress_fit_toggle.set(false);
    }

    fn effective_current_scale(&self) -> f64 {
        if let Some(scale) = self.zoom_scale.get() {
            return scale;
        }
        if let Some(tex) = self.paintable.texture() {
            let tw = tex.width() as f64;
            let th = tex.height() as f64;
            let vw = self.scroller.width() as f64;
            let vh = self.scroller.height() as f64;
            if tw > 0.0 && th > 0.0 && vw > 16.0 && vh > 16.0 {
                return clamp_zoom((vw / tw).min(vh / th));
            }
        }
        1.0
    }

    fn zoom_by(&self, zoom_in: bool) {
        let base = self.effective_current_scale();
        self.apply_zoom_mode(Some(step_zoom(base, zoom_in)));
    }

    fn wire_zoom_and_pan(
        &self,
        zoom_out_btn: &gtk::Button,
        zoom_in_btn: &gtk::Button,
        one_to_one_btn: &gtk::Button,
    ) {
        {
            let c = self.clone();
            zoom_out_btn.connect_clicked(move |_| c.zoom_by(false));
        }
        {
            let c = self.clone();
            zoom_in_btn.connect_clicked(move |_| c.zoom_by(true));
        }
        {
            let c = self.clone();
            one_to_one_btn.connect_clicked(move |_| c.apply_zoom_mode(Some(1.0)));
        }
        {
            let c = self.clone();
            self.fit_btn.connect_toggled(move |btn| {
                if c.suppress_fit_toggle.get() {
                    return;
                }
                if btn.is_active() {
                    c.apply_zoom_mode(None);
                } else {
                    c.apply_zoom_mode(Some(1.0));
                }
            });
        }

        // Ctrl + Scroll wheel zoom
        {
            let c = self.clone();
            let scroll_ctrl =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            scroll_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            scroll_ctrl.connect_scroll(move |ctrl, _dx, dy| {
                if !ctrl
                    .current_event_state()
                    .contains(gdk::ModifierType::CONTROL_MASK)
                {
                    return glib::Propagation::Proceed;
                }
                if dy < 0.0 {
                    c.zoom_by(true);
                } else if dy > 0.0 {
                    c.zoom_by(false);
                }
                glib::Propagation::Stop
            });
            self.scroller.add_controller(scroll_ctrl);
        }

        // Drag gesture for smooth panning when zoomed in
        {
            let drag = gtk::GestureDrag::new();
            let start_pos = Rc::new(Cell::new((0.0_f64, 0.0_f64)));

            let c_begin = self.clone();
            let sp_begin = Rc::clone(&start_pos);
            drag.connect_drag_begin(move |_, _, _| {
                if c_begin.zoom_scale.get().is_none() {
                    return;
                }
                let h = c_begin.scroller.hadjustment().value();
                let v = c_begin.scroller.vadjustment().value();
                sp_begin.set((h, v));
                c_begin.viewport_box.set_cursor_from_name(Some("grabbing"));
            });

            let c_upd = self.clone();
            let sp_upd = Rc::clone(&start_pos);
            drag.connect_drag_update(move |_, dx, dy| {
                if c_upd.zoom_scale.get().is_none() {
                    return;
                }
                let (sh, sv) = sp_upd.get();
                let hadj = c_upd.scroller.hadjustment();
                let vadj = c_upd.scroller.vadjustment();
                let h_max = (hadj.upper() - hadj.page_size()).max(hadj.lower());
                let v_max = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                hadj.set_value((sh - dx).clamp(hadj.lower(), h_max));
                vadj.set_value((sv - dy).clamp(vadj.lower(), v_max));
            });

            let c_end = self.clone();
            drag.connect_drag_end(move |_, _, _| {
                if c_end.zoom_scale.get().is_some() {
                    c_end.viewport_box.set_cursor_from_name(Some("grab"));
                } else {
                    c_end.viewport_box.set_cursor_from_name(None);
                }
            });

            self.viewport_box.add_controller(drag);
        }
    }
}

fn append_bg_switcher(toolbar: &gtk::Box, target: &gtk::Box) {
    let switcher = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch"])
        .build();

    let checker_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.media.bg_checker"))
        .active(true)
        .tooltip_text(i18n::t("preview.media.bg_checker_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();

    let light_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.media.bg_light"))
        .tooltip_text(i18n::t("preview.media.bg_light_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    light_btn.set_group(Some(&checker_btn));

    let dark_btn = gtk::ToggleButton::builder()
        .label(i18n::t("preview.media.bg_dark"))
        .tooltip_text(i18n::t("preview.media.bg_dark_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    dark_btn.set_group(Some(&checker_btn));

    let apply_bg = |tgt: &gtk::Box, kind: MediaBgKind| {
        tgt.remove_css_class(MediaBgKind::Checker.css_class());
        tgt.remove_css_class(MediaBgKind::Light.css_class());
        tgt.remove_css_class(MediaBgKind::Dark.css_class());
        tgt.add_css_class(kind.css_class());
    };

    {
        let tgt = target.clone();
        checker_btn.connect_toggled(move |b| {
            if b.is_active() {
                apply_bg(&tgt, MediaBgKind::Checker);
            }
        });
    }
    {
        let tgt = target.clone();
        light_btn.connect_toggled(move |b| {
            if b.is_active() {
                apply_bg(&tgt, MediaBgKind::Light);
            }
        });
    }
    {
        let tgt = target.clone();
        dark_btn.connect_toggled(move |b| {
            if b.is_active() {
                apply_bg(&tgt, MediaBgKind::Dark);
            }
        });
    }

    switcher.append(&checker_btn);
    switcher.append(&light_btn);
    switcher.append(&dark_btn);
    toolbar.append(&switcher);
}

fn build_meta_footer() -> (gtk::Box, gtk::Label) {
    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "media-meta-footer"])
        .build();
    let label = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label", "monospace"])
        .build();
    footer.append(&label);
    (footer, label)
}

fn format_image_footer_text(
    width: i32,
    height: i32,
    bytes: Option<u64>,
    ext_label: &str,
) -> String {
    let mut parts = Vec::with_capacity(4);
    if width > 0 && height > 0 {
        parts.push(format!("{width} × {height} px"));
        parts.push(i18n::tf(
            "preview.media.aspect_ratio",
            &[("ratio", &format_aspect_ratio(width, height))],
        ));
    }
    if let Some(size) = bytes {
        parts.push(format_file_size(size));
    }
    if !ext_label.is_empty() {
        parts.push(ext_label.to_ascii_uppercase());
    }
    parts.join("  ·  ")
}

pub(in crate::ui::preview_pane) fn build_image_viewer(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    path: &Path,
    event_handler: &PreviewEventHandler,
) {
    if !path.is_file() {
        container.append(&build_empty_placeholder(
            "agy-photo-off-symbolic",
            i18n::t("preview.common.file_not_found"),
            &compact_path(path),
        ));
        return;
    }

    let file = gio::File::for_path(path);
    let texture = match gdk::Texture::from_file(&file) {
        Ok(tex) => tex,
        Err(err) => {
            emit_preview_event(
                event_handler,
                PreviewEvent::Toast(i18n::tf(
                    "preview.media.open_image_err_toast",
                    &[("err", &err.to_string())],
                )),
            );
            container.append(&build_empty_placeholder(
                "agy-photo-off-symbolic",
                i18n::t("preview.media.decode_image_err_title"),
                &format!("{err}"),
            ));
            return;
        }
    };

    let width = texture.width();
    let height = texture.height();
    let file_bytes = std::fs::metadata(path).ok().map(|m| m.len());
    let ext = extension_lower(path).unwrap_or_else(|| "IMG".to_string());

    let dim_badge = gtk::Label::builder()
        .label(format!("{width} × {height}"))
        .valign(gtk::Align::Center)
        .css_classes(["caption", "dim-label", "monospace"])
        .build();
    meta_bar.append(&dim_badge);

    let copy_img_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text(i18n::t("preview.media.copy_image_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    {
        let tex_copy = texture.clone();
        let eh = Rc::clone(event_handler);
        copy_img_btn.connect_clicked(move |_| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_texture(&tex_copy);
            }
            emit_preview_event(
                &eh,
                PreviewEvent::Toast(i18n::t("preview.media.image_copied_toast").to_string()),
            );
        });
    }
    meta_bar.append(&copy_img_btn);

    let canvas = MediaCanvas::new(true, true);
    canvas.set_texture(Some(texture));

    let (footer, footer_label) = build_meta_footer();
    footer_label.set_label(&format_image_footer_text(width, height, file_bytes, &ext));

    container.append(&canvas.toolbar);
    container.append(&canvas.scroller);
    container.append(&footer);
}

pub(in crate::ui::preview_pane) fn build_inline_image_viewer(
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    bytes: &[u8],
    mime_type: &str,
    event_handler: &PreviewEventHandler,
) {
    let gbytes = glib::Bytes::from(bytes);
    let texture = match gdk::Texture::from_bytes(&gbytes) {
        Ok(tex) => tex,
        Err(err) => {
            emit_preview_event(
                event_handler,
                PreviewEvent::Toast(i18n::tf(
                    "preview.media.decode_image_err_toast",
                    &[("err", &err.to_string())],
                )),
            );
            container.append(&build_empty_placeholder(
                "agy-photo-off-symbolic",
                i18n::t("preview.media.decode_image_err_title"),
                &format!("{err}"),
            ));
            return;
        }
    };

    let width = texture.width();
    let height = texture.height();
    let fmt = mime_type
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("IMG");

    let dim_badge = gtk::Label::builder()
        .label(format!("{width} × {height}"))
        .valign(gtk::Align::Center)
        .css_classes(["caption", "dim-label", "monospace"])
        .build();
    meta_bar.append(&dim_badge);

    let copy_img_btn = gtk::Button::builder()
        .icon_name("agy-copy-symbolic")
        .tooltip_text(i18n::t("preview.media.copy_image_tip"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    {
        let tex_copy = texture.clone();
        let eh = Rc::clone(event_handler);
        copy_img_btn.connect_clicked(move |_| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_texture(&tex_copy);
            }
            emit_preview_event(
                &eh,
                PreviewEvent::Toast(i18n::t("preview.media.image_copied_toast").to_string()),
            );
        });
    }
    meta_bar.append(&copy_img_btn);

    let canvas = MediaCanvas::new(true, true);
    canvas.set_texture(Some(texture));

    let (footer, footer_label) = build_meta_footer();
    footer_label.set_label(&format_image_footer_text(
        width,
        height,
        Some(bytes.len() as u64),
        fmt,
    ));

    container.append(&canvas.toolbar);
    container.append(&canvas.scroller);
    container.append(&footer);
}

pub(in crate::ui::preview_pane) fn validate_svg_xml(xml: &str) -> Result<(), String> {
    let trimmed = xml.trim();
    if trimmed.is_empty() {
        return Err(i18n::t("preview.media.svg_empty_err").to_string());
    }
    if !trimmed.contains("<svg") {
        return Err(i18n::t("preview.media.svg_no_root_err").to_string());
    }
    Ok(())
}

fn load_svg_texture_from_str(xml: &str) -> Result<gdk::Texture, String> {
    validate_svg_xml(xml)?;

    let bytes = glib::Bytes::from(xml.as_bytes());
    if let Ok(tex) = gdk::Texture::from_bytes(&bytes) {
        return Ok(tex);
    }

    let loader = gdk::gdk_pixbuf::PixbufLoader::with_mime_type("image/svg+xml")
        .map_err(|e| e.to_string())?;
    loader.write(xml.as_bytes()).map_err(|e| e.to_string())?;
    loader.close().map_err(|e| e.to_string())?;
    let pixbuf = loader
        .pixbuf()
        .ok_or_else(|| i18n::t("preview.media.svg_rasterize_err").to_string())?;
    #[allow(deprecated)]
    Ok(gdk::Texture::for_pixbuf(&pixbuf))
}

pub(in crate::ui::preview_pane) fn build_svg_viewer(
    pane: &super::super::PreviewPane,
    container: &gtk::Box,
    meta_bar: &gtk::Box,
    page: &adw::TabPage,
    item: &PreviewItem,
    path: &Path,
) -> (Option<EditableTabHandle>, Option<SearchBarHandle>) {
    let content = match read_editable_text_file(path) {
        Ok(c) => c,
        Err(FileLoadError::Missing) => {
            container.append(&build_empty_placeholder(
                "agy-alert-triangle-symbolic",
                i18n::t("preview.common.file_unavailable"),
                &i18n::tf("preview.common.not_found_on_disk", &[("path", &compact_path(path))]),
            ));
            return (None, None);
        }
        Err(FileLoadError::TooLarge(meta_size)) => {
            let limit_kb = MAX_PREVIEW_FILE_BYTES / 1024;
            container.append(&build_empty_placeholder(
                "agy-photo-symbolic",
                i18n::t("preview.media.svg_too_large_title"),
                &i18n::tf(
                    "preview.media.svg_too_large_desc",
                    &[
                        ("size", &format!("{:.1}", meta_size as f64 / 1024.0)),
                        ("limit", &limit_kb.to_string()),
                    ],
                ),
            ));
            return (None, None);
        }
        Err(FileLoadError::ReadFailed) => {
            container.append(&build_empty_placeholder(
                "agy-alert-circle-symbolic",
                i18n::t("preview.common.file_read_error"),
                &compact_path(path),
            ));
            return (None, None);
        }
        Err(FileLoadError::Binary) => {
            container.append(&build_empty_placeholder(
                "agy-photo-symbolic",
                i18n::t("preview.media.svg_invalid_title"),
                i18n::t("preview.media.svg_binary_desc"),
            ));
            return (None, None);
        }
    };

    // Segmented mode toggle in meta_bar: Visual <-> XML
    let mode_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(0)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "preview-mode-switch"])
        .build();
    let visual_toggle = gtk::ToggleButton::builder()
        .label(i18n::t("preview.media.svg_visual"))
        .active(true)
        .tooltip_text(i18n::t("preview.media.svg_visual_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    let xml_toggle = gtk::ToggleButton::builder()
        .label("XML")
        .tooltip_text(i18n::t("preview.media.svg_xml_tip"))
        .focus_on_click(false)
        .css_classes(["caption", "preview-mode-btn"])
        .build();
    xml_toggle.set_group(Some(&visual_toggle));
    mode_box.append(&visual_toggle);
    mode_box.append(&xml_toggle);
    meta_bar.append(&mode_box);

    // Visual page
    let visual_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();

    let error_banner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(8)
        .margin_start(10)
        .margin_end(10)
        .visible(false)
        .css_classes(["error-card", "media-error-banner"])
        .build();
    let err_icon = gtk::Image::from_icon_name("agy-alert-circle-symbolic");
    err_icon.add_css_class("tool-status-fail");
    let err_label = gtk::Label::builder()
        .label("")
        .halign(gtk::Align::Start)
        .hexpand(true)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    error_banner.append(&err_icon);
    error_banner.append(&err_label);

    let canvas = MediaCanvas::new(true, true);
    let (footer, footer_label) = build_meta_footer();

    visual_box.append(&canvas.toolbar);
    visual_box.append(&error_banner);
    visual_box.append(&canvas.scroller);
    visual_box.append(&footer);

    // XML Editor page with clean dedicated sub-toolbar so meta_bar stays uncluttered
    let xml_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();
    let xml_toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["workspace-sub-bar", "media-xml-toolbar"])
        .build();
    let xml_hint = gtk::Label::builder()
        .label(i18n::t("preview.media.svg_xml_hint"))
        .halign(gtk::Align::Start)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();
    xml_toolbar.append(&xml_hint);
    xml_host.append(&xml_toolbar);

    let built = build_editable_file_view(pane, &xml_host, &xml_toolbar, page, item, path, &content);

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(120)
        .vexpand(true)
        .hexpand(true)
        .build();
    stack.add_named(&visual_box, Some("visual"));
    stack.add_named(&xml_host, Some("xml"));
    stack.set_visible_child_name("visual");
    container.append(&stack);

    let render_svg = Rc::new({
        let canvas = canvas.clone();
        let error_banner = error_banner.clone();
        let err_label = err_label.clone();
        let footer_label = footer_label.clone();
        move |xml: &str| match load_svg_texture_from_str(xml) {
            Ok(tex) => {
                error_banner.set_visible(false);
                let w = tex.width();
                let h = tex.height();
                canvas.set_texture(Some(tex));
                footer_label.set_label(&format_image_footer_text(
                    w,
                    h,
                    Some(xml.len() as u64),
                    "SVG",
                ));
            }
            Err(err_msg) => {
                err_label.set_label(&i18n::tf(
                    "preview.media.svg_parse_err",
                    &[("err", &err_msg)],
                ));
                error_banner.set_visible(true);
                footer_label.set_label(&i18n::tf(
                    "preview.media.svg_xml_err_footer",
                    &[("err", &format_file_size(xml.len() as u64))],
                ));
            }
        }
    });

    render_svg(&content);

    // Automatically flip to XML tab if Ctrl+F opens the search bar
    {
        let xml_btn = xml_toggle.clone();
        built
            .search
            .revealer
            .connect_reveal_child_notify(move |rev| {
                if rev.reveals_child() && !xml_btn.is_active() {
                    xml_btn.set_active(true);
                }
            });
    }

    {
        let stack = stack.clone();
        let ed = built.editor.clone();
        let render_svg = Rc::clone(&render_svg);
        let search = built.search.clone();
        xml_toggle.connect_toggled(move |btn| {
            if btn.is_active() {
                stack.set_visible_child_name("xml");
            } else {
                search.hide_quietly();
                let live_xml = ed.current_text();
                render_svg(&live_xml);
                stack.set_visible_child_name("visual");
            }
        });
    }

    (Some(built.editor), Some(built.search))
}

pub(in crate::ui::preview_pane) fn build_video_viewer(container: &gtk::Box, path: &Path) {
    if !path.is_file() {
        container.append(&build_empty_placeholder(
            "agy-video-symbolic",
            i18n::t("preview.common.file_not_found"),
            &compact_path(path),
        ));
        return;
    }

    let video = gtk::Video::for_filename(Some(path));
    video.set_autoplay(false);
    video.set_vexpand(true);
    video.set_hexpand(true);
    video.connect_destroy(|v| {
        v.set_media_stream(gtk::MediaStream::NONE);
        v.set_file(gtk::gio::File::NONE);
    });

    let (footer, footer_label) = build_meta_footer();
    let size_txt = std::fs::metadata(path)
        .ok()
        .map(|m| format_file_size(m.len()))
        .unwrap_or_else(|| "—".to_string());
    let ext = extension_lower(path)
        .unwrap_or_else(|| "VIDEO".to_string())
        .to_ascii_uppercase();
    footer_label.set_label(&format!(
        "{}  ·  {size_txt}  ·  {ext}",
        folder_display_name(path)
    ));

    container.append(&video);
    container.append(&footer);
}

#[derive(Debug)]
enum PdfWorkerMsg {
    Info(Result<usize, String>),
    Page {
        render_id: u64,
        page: usize,
        png_bytes: Result<Vec<u8>, String>,
    },
}

pub(in crate::ui::preview_pane) fn build_pdf_viewer(
    container: &gtk::Box,
    path: &Path,
    event_handler: &PreviewEventHandler,
) {
    if !path.is_file() {
        container.append(&build_empty_placeholder(
            "agy-file-pdf-symbolic",
            i18n::t("preview.common.file_not_found"),
            &compact_path(path),
        ));
        return;
    }

    let file_size = std::fs::metadata(path).ok().map(|m| m.len());
    let canvas = MediaCanvas::new(false, false);

    // Prepend PDF navigation controls to canvas.toolbar
    let nav_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .build();
    let prev_btn = gtk::Button::builder()
        .icon_name("agy-arrow-left-symbolic")
        .tooltip_text(i18n::t("preview.media.pdf_prev_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let page_label = gtk::Label::builder()
        .label("… / …")
        .width_chars(8)
        .xalign(0.5)
        .css_classes(["caption", "monospace", "media-pdf-page-label"])
        .build();
    let next_btn = gtk::Button::builder()
        .icon_name("agy-arrow-right-symbolic")
        .tooltip_text(i18n::t("preview.media.pdf_next_tip"))
        .focus_on_click(false)
        .sensitive(false)
        .css_classes(["flat", "circular", "capsule-mini-btn"])
        .build();
    let spinner = gtk::Spinner::builder()
        .spinning(true)
        .visible(true)
        .build();
    nav_box.append(&prev_btn);
    nav_box.append(&page_label);
    nav_box.append(&next_btn);
    nav_box.append(&spinner);
    canvas.toolbar.prepend(&nav_box);

    let (footer, footer_label) = build_meta_footer();
    footer_label.set_label(i18n::t("preview.media.pdf_loading"));

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::None)
        .vexpand(true)
        .hexpand(true)
        .build();

    let viewer_col = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .vexpand(true)
        .hexpand(true)
        .build();
    viewer_col.append(&canvas.toolbar);
    viewer_col.append(&canvas.scroller);
    viewer_col.append(&footer);

    let fallback_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .vexpand(true)
        .hexpand(true)
        .build();
    let (ph_box, _, ph_desc) = build_empty_placeholder_parts(
        "agy-file-pdf-symbolic",
        i18n::t("preview.media.pdf_unavailable_title"),
        i18n::t("preview.media.pdf_unavailable_desc"),
    );
    let open_ext_btn = gtk::Button::builder()
        .label(i18n::t("preview.media.open_external_app"))
        .halign(gtk::Align::Center)
        .focus_on_click(false)
        .css_classes(["suggested-action", "pill"])
        .build();
    {
        let eh = Rc::clone(event_handler);
        let p = path.to_path_buf();
        open_ext_btn.connect_clicked(move |_| {
            emit_preview_event(&eh, PreviewEvent::OpenExternalFile(p.clone()));
        });
    }
    fallback_box.append(&ph_box);
    fallback_box.append(&open_ext_btn);

    stack.add_named(&viewer_col, Some("viewer"));
    stack.add_named(&fallback_box, Some("fallback"));
    stack.set_visible_child_name("viewer");
    container.append(&stack);

    let (tx, rx) = async_channel::unbounded::<PdfWorkerMsg>();
    let current_page = Rc::new(Cell::new(1_usize));
    let total_pages = Rc::new(Cell::new(0_usize));
    let render_gen = Rc::new(Cell::new(0_u64));
    let page_cache: Rc<RefCell<HashMap<usize, gdk::Texture>>> =
        Rc::new(RefCell::new(HashMap::new()));

    let request_page: Rc<dyn Fn(usize)> = {
        let tx = tx.clone();
        let path_buf = path.to_path_buf();
        let current_page = Rc::clone(&current_page);
        let total_pages = Rc::clone(&total_pages);
        let render_gen = Rc::clone(&render_gen);
        let page_cache = Rc::clone(&page_cache);
        let canvas = canvas.clone();
        let page_label = page_label.clone();
        let prev_btn = prev_btn.clone();
        let next_btn = next_btn.clone();
        let spinner = spinner.clone();
        let footer_label = footer_label.clone();
        Rc::new(move |target_page: usize| {
            let total = total_pages.get();
            if total == 0 {
                return;
            }
            let clamped = target_page.clamp(1, total);
            current_page.set(clamped);
            page_label.set_label(&format!("{clamped} / {total}"));
            prev_btn.set_sensitive(clamped > 1);
            next_btn.set_sensitive(clamped < total);

            let next_gen = render_gen.get().wrapping_add(1);
            render_gen.set(next_gen);

            if let Some(cached) = page_cache.borrow().get(&clamped).cloned() {
                let w = cached.width();
                let h = cached.height();
                canvas.set_texture(Some(cached));
                spinner.set_spinning(false);
                spinner.set_visible(false);
                footer_label.set_label(&i18n::tf(
                    "preview.media.pdf_page_info",
                    &[
                        ("page", &clamped.to_string()),
                        ("total", &total.to_string()),
                        ("size", &format_image_footer_text(w, h, file_size, "PDF")),
                    ],
                ));
                return;
            }

            spinner.set_visible(true);
            spinner.set_spinning(true);
            let tx_worker = tx.clone();
            let pdf_path = path_buf.clone();
            std::thread::spawn(move || {
                let res = render_pdf_page_png(&pdf_path, clamped);
                let _ = tx_worker.send_blocking(PdfWorkerMsg::Page {
                    render_id: next_gen,
                    page: clamped,
                    png_bytes: res,
                });
            });
        })
    };

    {
        let req = Rc::clone(&request_page);
        let cp = Rc::clone(&current_page);
        prev_btn.connect_clicked(move |_| {
            let cur = cp.get();
            if cur > 1 {
                req(cur - 1);
            }
        });
    }
    {
        let req = Rc::clone(&request_page);
        let cp = Rc::clone(&current_page);
        let tp = Rc::clone(&total_pages);
        next_btn.connect_clicked(move |_| {
            let cur = cp.get();
            let total = tp.get();
            if cur < total {
                req(cur + 1);
            }
        });
    }

    // Spawn initial pdfinfo worker
    {
        let tx_info = tx.clone();
        let pdf_path = path.to_path_buf();
        std::thread::spawn(move || {
            let res = query_pdf_page_count(&pdf_path);
            let _ = tx_info.send_blocking(PdfWorkerMsg::Info(res));
        });
    }

    // Main-thread receiver tied weakly to stack lifetime
    let stack_weak = stack.downgrade();
    let eh = Rc::clone(event_handler);
    glib::spawn_future_local(async move {
        while let Ok(msg) = rx.recv().await {
            let Some(stack_ref) = stack_weak.upgrade() else {
                break;
            };
            match msg {
                PdfWorkerMsg::Info(Ok(total)) => {
                    total_pages.set(total);
                    request_page(1);
                }
                PdfWorkerMsg::Info(Err(err)) => {
                    spinner.set_spinning(false);
                    spinner.set_visible(false);
                    ph_desc.set_label(&err);
                    stack_ref.set_visible_child_name("fallback");
                }
                PdfWorkerMsg::Page {
                    render_id,
                    page,
                    png_bytes,
                } => {
                    if render_id != render_gen.get() {
                        continue;
                    }
                    spinner.set_spinning(false);
                    spinner.set_visible(false);
                    match png_bytes {
                        Ok(bytes) => {
                            let gbytes = glib::Bytes::from_owned(bytes);
                            match gdk::Texture::from_bytes(&gbytes) {
                                Ok(tex) => {
                                    let w = tex.width();
                                    let h = tex.height();
                                    {
                                        let mut cache = page_cache.borrow_mut();
                                        if cache.len() >= MAX_PDF_PAGE_CACHE {
                                            if let Some(evict_key) = cache
                                                .keys()
                                                .copied()
                                                .max_by_key(|k| k.abs_diff(page))
                                            {
                                                cache.remove(&evict_key);
                                            }
                                        }
                                        cache.insert(page, tex.clone());
                                    }
                                    canvas.set_texture(Some(tex));
                                    let total = total_pages.get();
                                    footer_label.set_label(&i18n::tf(
                                        "preview.media.pdf_page_info",
                                        &[
                                            ("page", &page.to_string()),
                                            ("total", &total.to_string()),
                                            ("size", &format_image_footer_text(w, h, file_size, "PDF")),
                                        ],
                                    ));
                                }
                                Err(err) => {
                                    emit_preview_event(
                                        &eh,
                                        PreviewEvent::Toast(i18n::tf(
                                            "preview.media.pdf_decode_err",
                                            &[("err", &err.to_string())],
                                        )),
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            ph_desc.set_label(&err);
                            stack_ref.set_visible_child_name("fallback");
                        }
                    }
                }
            }
        }
    });
}

fn query_pdf_page_count(path: &Path) -> Result<usize, String> {
    let out = Command::new("pdfinfo")
        .arg(path)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                i18n::t("preview.media.pdfinfo_missing").to_string()
            } else {
                i18n::tf(
                    "preview.media.pdfinfo_spawn_err",
                    &[("err", &e.to_string())],
                )
            }
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            i18n::t("preview.media.pdfinfo_read_err").to_string()
        } else {
            stderr
        });
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_pdfinfo_page_count(&stdout)
        .ok_or_else(|| i18n::t("preview.media.pdf_page_count_err").to_string())
}

fn render_pdf_page_png(path: &Path, page: usize) -> Result<Vec<u8>, String> {
    let p_str = page.to_string();
    let out = Command::new("pdftoppm")
        .args(["-png", "-r", PDF_RENDER_DPI, "-f", &p_str, "-l", &p_str])
        .arg(path)
        .arg("-")
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                i18n::t("preview.media.pdftoppm_missing").to_string()
            } else {
                i18n::tf(
                    "preview.media.pdftoppm_spawn_err",
                    &[("err", &e.to_string())],
                )
            }
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            i18n::tf(
                "preview.media.pdftoppm_render_err",
                &[("page", &page.to_string())],
            )
        } else {
            stderr
        });
    }
    if out.stdout.is_empty() {
        return Err(i18n::tf(
            "preview.media.pdftoppm_empty_err",
            &[("page", &page.to_string())],
        ));
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::i18n;

    use super::{
        clamp_zoom, format_aspect_ratio, format_file_size, format_zoom_label,
        is_pdf_extension, is_raster_image_extension, is_svg_extension, is_video_extension,
        parse_pdfinfo_page_count, step_zoom, validate_svg_xml,
    };

    #[test]
    fn detects_media_extensions_case_insensitively() {
        assert!(is_svg_extension(Path::new("logo.svg")));
        assert!(is_svg_extension(Path::new("icons/ARROW.SVG")));
        assert!(!is_svg_extension(Path::new("logo.png")));

        for ext in ["png", "JPG", "jpeg", "webp", "gif", "bmp", "ico", "AVIF"] {
            let name = format!("file.{ext}");
            assert!(is_raster_image_extension(Path::new(&name)), "{name}");
        }
        assert!(!is_raster_image_extension(Path::new("icon.svg")));
        assert!(!is_raster_image_extension(Path::new("clip.mp4")));

        for ext in ["mp4", "WEBM", "mkv", "mov", "ogv", "avi"] {
            let name = format!("movie.{ext}");
            assert!(is_video_extension(Path::new(&name)), "{name}");
        }
        assert!(!is_video_extension(Path::new("doc.pdf")));

        assert!(is_pdf_extension(Path::new("manual.pdf")));
        assert!(is_pdf_extension(Path::new("SPEC.PDF")));
        assert!(!is_pdf_extension(Path::new("readme.md")));
    }

    #[test]
    fn formats_file_sizes_and_aspect_ratios() {
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(1536), "1.5 KB");
        assert_eq!(format_file_size(2 * 1024 * 1024 + 512 * 1024), "2.5 MB");
        assert_eq!(format_file_size(2 * 1024 * 1024 * 1024), "2.00 GB");

        assert_eq!(format_aspect_ratio(1920, 1080), "16:9");
        assert_eq!(format_aspect_ratio(1024, 1024), "1:1");
        assert_eq!(format_aspect_ratio(1600, 1200), "4:3");
        assert_eq!(format_aspect_ratio(1920, 1081), "1.78:1");
        assert_eq!(format_aspect_ratio(0, 100), "—");
    }

    #[test]
    fn clamps_and_formats_zoom_levels() {
        assert_eq!(clamp_zoom(0.01), 0.1);
        assert_eq!(clamp_zoom(25.0), 8.0);
        assert_eq!(clamp_zoom(f64::NAN), 1.0);
        assert!((step_zoom(1.0, true) - 1.25).abs() < 1e-6);
        assert!((step_zoom(1.0, false) - 0.8).abs() < 1e-6);
        assert_eq!(format_zoom_label(true, 1.0), i18n::t("preview.media.zoom_fit"));
        assert_eq!(format_zoom_label(false, 1.5), "150%");
    }

    #[test]
    fn parses_pdfinfo_page_counts() {
        let out = "\
Title:          Sample
Creator:        TeX
Pages:          42
Encrypted:      no
Page size:      612 x 792 pts (letter)
";
        assert_eq!(parse_pdfinfo_page_count(out), Some(42));
        assert_eq!(parse_pdfinfo_page_count("Pages:          0\n"), None);
        assert_eq!(parse_pdfinfo_page_count("No pages field"), None);
    }

    #[test]
    fn validates_svg_xml_preconditions() {
        assert!(validate_svg_xml("").is_err());
        assert!(validate_svg_xml("<div>not svg</div>").is_err());
        assert!(validate_svg_xml("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").is_ok());
    }
}
