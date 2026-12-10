use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::gdk;
use gtk::prelude::*;
use libadwaita as adw;
use vte4::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn to_rgba(self) -> gdk::RGBA {
        gdk::RGBA::new(
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            1.0,
        )
    }
}

/// Complete 16-color ANSI + foreground/background terminal palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalThemePalette {
    pub foreground: RgbColor,
    pub background: RgbColor,
    pub ansi: [RgbColor; 16],
}

const DARK_PALETTE: TerminalThemePalette = TerminalThemePalette {
    foreground: RgbColor::new(0xf6, 0xf5, 0xf4),
    background: RgbColor::new(0x1e, 0x1e, 0x1e),
    ansi: [
        RgbColor::new(0x24, 0x1f, 0x31), // 0: Black
        RgbColor::new(0xed, 0x33, 0x3b), // 1: Red
        RgbColor::new(0x57, 0xe3, 0x89), // 2: Green
        RgbColor::new(0xf8, 0xe4, 0x5c), // 3: Yellow
        RgbColor::new(0x62, 0xa0, 0xea), // 4: Blue
        RgbColor::new(0xc0, 0x61, 0xcb), // 5: Magenta
        RgbColor::new(0x5b, 0xc8, 0xaf), // 6: Cyan
        RgbColor::new(0xde, 0xdd, 0xda), // 7: White
        RgbColor::new(0x5e, 0x5c, 0x64), // 8: Bright Black
        RgbColor::new(0xff, 0x7b, 0x63), // 9: Bright Red
        RgbColor::new(0x8f, 0xf0, 0xa4), // 10: Bright Green
        RgbColor::new(0xf9, 0xf0, 0x6b), // 11: Bright Yellow
        RgbColor::new(0x99, 0xc1, 0xf1), // 12: Bright Blue
        RgbColor::new(0xdc, 0x8a, 0xdd), // 13: Bright Magenta
        RgbColor::new(0x93, 0xdd, 0xc2), // 14: Bright Cyan
        RgbColor::new(0xff, 0xff, 0xff), // 15: Bright White
    ],
};

const LIGHT_PALETTE: TerminalThemePalette = TerminalThemePalette {
    foreground: RgbColor::new(0x24, 0x1f, 0x31),
    background: RgbColor::new(0xff, 0xff, 0xff),
    ansi: [
        RgbColor::new(0x24, 0x1f, 0x31), // 0: Black
        RgbColor::new(0xc0, 0x1c, 0x28), // 1: Red
        RgbColor::new(0x26, 0xa2, 0x69), // 2: Green
        RgbColor::new(0xa2, 0x73, 0x00), // 3: Yellow / Ochre
        RgbColor::new(0x1c, 0x71, 0xd8), // 4: Blue
        RgbColor::new(0x81, 0x3d, 0x9c), // 5: Magenta
        RgbColor::new(0x0d, 0x82, 0x82), // 6: Cyan
        RgbColor::new(0xc0, 0xbf, 0xbc), // 7: White
        RgbColor::new(0x5e, 0x5c, 0x64), // 8: Bright Black
        RgbColor::new(0xe0, 0x1b, 0x24), // 9: Bright Red
        RgbColor::new(0x2e, 0xc2, 0x7e), // 10: Bright Green
        RgbColor::new(0xc6, 0x88, 0x00), // 11: Bright Yellow
        RgbColor::new(0x35, 0x84, 0xe4), // 12: Bright Blue
        RgbColor::new(0xa3, 0x47, 0xba), // 13: Bright Magenta
        RgbColor::new(0x15, 0x98, 0xa6), // 14: Bright Cyan
        RgbColor::new(0xf6, 0xf5, 0xf4), // 15: Bright White
    ],
};

/// Returns the Adwaita Light or Dark 16-color ANSI palette.
pub fn terminal_palette(is_dark: bool) -> TerminalThemePalette {
    if is_dark { DARK_PALETTE } else { LIGHT_PALETTE }
}

/// Applies the Adwaita Light/Dark palette to a `vte4::Terminal`.
pub fn apply_terminal_palette(terminal: &vte4::Terminal, is_dark: bool) {
    let scheme = terminal_palette(is_dark);
    let fg = scheme.foreground.to_rgba();
    let bg = scheme.background.to_rgba();
    let ansi_rgba: [gdk::RGBA; 16] = std::array::from_fn(|i| scheme.ansi[i].to_rgba());
    let ansi_refs: [&gdk::RGBA; 16] = std::array::from_fn(|i| &ansi_rgba[i]);
    terminal.set_colors(Some(&fg), Some(&bg), &ansi_refs);
}

/// Syncs `terminal` palette with `adw::StyleManager::default()` and disconnects on destroy.
pub fn sync_terminal_palette(terminal: &vte4::Terminal) {
    let style_mgr = adw::StyleManager::default();
    apply_terminal_palette(terminal, style_mgr.is_dark());

    let term_weak = terminal.downgrade();
    let handler_id = style_mgr.connect_dark_notify(move |mgr| {
        if let Some(term) = term_weak.upgrade() {
            apply_terminal_palette(&term, mgr.is_dark());
        }
    });
    let handler_slot = Rc::new(RefCell::new(Some(handler_id)));
    terminal.connect_destroy(move |_| {
        if let Some(id) = handler_slot.borrow_mut().take() {
            adw::StyleManager::default().disconnect(id);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{RgbColor, terminal_palette};

    fn relative_luminance(c: RgbColor) -> f64 {
        let linear = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }

    fn contrast_ratio(a: RgbColor, b: RgbColor) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn dark_and_light_palettes_have_16_unique_ansi_colors() {
        for is_dark in [true, false] {
            let p = terminal_palette(is_dark);
            let set: HashSet<(u8, u8, u8)> = p.ansi.iter().map(|c| (c.r, c.g, c.b)).collect();
            assert_eq!(set.len(), 16, "palette is_dark={is_dark} must have 16 distinct ANSI colors");
        }
    }

    #[test]
    fn dark_and_light_palettes_meet_high_fg_bg_contrast() {
        let dark = terminal_palette(true);
        assert!(relative_luminance(dark.background) < 0.05);
        assert!(relative_luminance(dark.foreground) > 0.85);
        assert!(
            contrast_ratio(dark.foreground, dark.background) >= 12.0,
            "dark fg/bg contrast should exceed WCAG AAA"
        );

        let light = terminal_palette(false);
        assert!(relative_luminance(light.background) > 0.95);
        assert!(relative_luminance(light.foreground) < 0.05);
        assert!(
            contrast_ratio(light.foreground, light.background) >= 12.0,
            "light fg/bg contrast should exceed WCAG AAA"
        );
    }

    #[test]
    fn rgba_conversion_maps_channels_in_unit_range() {
        let c = RgbColor::new(0x62, 0xa0, 0xea).to_rgba();
        assert!((c.red() - 0x62 as f32 / 255.0).abs() < 1e-5);
        assert!((c.green() - 0xa0 as f32 / 255.0).abs() < 1e-5);
        assert!((c.blue() - 0xea as f32 / 255.0).abs() < 1e-5);
        assert!((c.alpha() - 1.0).abs() < 1e-5);
    }
}
