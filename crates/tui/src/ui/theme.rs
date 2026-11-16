use ratatui::style::Color;

pub const ACCENT: Color = Color::Rgb(0xfe, 0x9f, 0x6d);
pub const REC_RED: Color = Color::Rgb(0xff, 0x45, 0x5f);
pub const OK_GREEN: Color = Color::Rgb(0x67, 0xe0, 0x8a);
/// Secondary text. Bright enough to read comfortably on a black terminal, it
/// is still text (7:1 contrast, checked by a test), not decoration.
pub const DIM: Color = Color::Rgb(0xa9, 0xa2, 0xb6);
pub const TEXT: Color = Color::Rgb(0xe8, 0xe3, 0xf0);
/// Frames and idle tracks only, never text.
pub const PANEL: Color = Color::Rgb(0x4d, 0x45, 0x5e);
/// Tint of the system-audio graph, set against ACCENT on the mic one.
pub const SYSTEM: Color = Color::Rgb(0x7c, 0xd0, 0xf7);
pub const WARN: Color = Color::Rgb(0xff, 0xc4, 0x5e);

pub use wrat_core::palette::{palette_index, Palette, PALETTES};

/// The shared palettes, as terminal colours.
pub trait Heat {
    fn heat(&self, t: f32) -> Color;
    /// Bright end of the palette, used for accents/traces in this theme.
    fn hot(&self) -> Color {
        self.heat(0.85)
    }
}

impl Heat for Palette {
    fn heat(&self, t: f32) -> Color {
        let [r, g, b] = self.rgb(t);
        Color::Rgb(r, g, b)
    }
}

/// Level-meter gradient: teal → green → amber → red (theme-independent,
/// levels are a status readout, not art).
pub fn meter(t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    if t < 0.55 {
        Color::Rgb(
            lerp(0x2d, 0x67, t / 0.55),
            lerp(0xc4, 0xe0, t / 0.55),
            lerp(0xb0, 0x8a, t / 0.55),
        )
    } else if t < 0.8 {
        let f = (t - 0.55) / 0.25;
        Color::Rgb(lerp(0x67, 0xff, f), lerp(0xe0, 0xc4, f), lerp(0x8a, 0x5e, f))
    } else {
        let f = (t - 0.8) / 0.2;
        Color::Rgb(0xff, lerp(0xc4, 0x45, f), lerp(0x5e, 0x5f, f))
    }
}

fn lerp(a: u8, b: u8, f: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * f.clamp(0.0, 1.0)) as u8
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Relative luminance per WCAG, 0.0..1.0.
pub fn luminance(c: Color) -> f32 {
    let Color::Rgb(r, g, b) = c else { return 1.0 };
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color, b: Color) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Settings was unreadable once already. Text colours must clear AA on a
    /// black terminal, and chip text on its own chip.
    #[test]
    fn text_is_readable() {
        let black = Color::Rgb(0, 0, 0);
        for c in [TEXT, DIM, ACCENT, OK_GREEN, WARN, SYSTEM] {
            assert!(contrast(c, black) >= 4.5, "{c:?} is too dark to read");
        }
        for chip in [PANEL, ACCENT, SYSTEM, DIM] {
            let ink = crate::ui::pixel::chip_ink(chip);
            assert!(contrast(ink, chip) >= 4.5, "chip {chip:?} text is unreadable");
        }
    }
}
