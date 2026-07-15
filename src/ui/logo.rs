//! The WRAT monogram: W, R, A, T drawn as one interlocked pixel figure —
//! each letter shares its left stroke with the previous letter's right
//! stroke. Rendered with half-blocks (two pixels per terminal row), colored
//! by a gradient that is re-randomized every launch, and the A is drawn as
//! an outline (its counter stays hollow), per the original sketch.
//!
//! Grid legend: '.' empty · 'w' 'r' 'a' 't' letter pixels.
//! The map is the single source of truth — edit it, everything follows.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::Widget;

/// W's right stroke IS R's left stroke, R's top bar runs into A's left leg,
/// A's right leg IS T's stem, and T's crossbar rides over A's top (the
/// purple cross in the original sketch). A stays hollow — outline only.
/// Grid lives in `crate::branding` — the macOS app icon rasterizes the same
/// shape, so there is exactly one source of truth for it.
use crate::branding::LOGO_GRID as GRID;

/// Two random anchor colors for this run's gradient (top-left → bottom-right).
pub struct LogoColors {
    pub from: (u8, u8, u8),
    pub to: (u8, u8, u8),
}

impl LogoColors {
    /// Random-but-tasteful: pick two hues at a pleasant distance, high
    /// saturation, terminal-friendly lightness. Seeded once per launch.
    pub fn random() -> LogoColors {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64 ^ d.as_secs())
            .unwrap_or(42);
        let h1 = (seed % 360) as f32;
        let h2 = (h1 + 80.0 + ((seed >> 8) % 140) as f32) % 360.0;
        LogoColors {
            from: hsl(h1, 0.85, 0.62),
            to: hsl(h2, 0.85, 0.58),
        }
    }

    fn at(&self, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
        Color::Rgb(
            mix(self.from.0, self.to.0),
            mix(self.from.1, self.to.1),
            mix(self.from.2, self.to.2),
        )
    }
}

fn hsl(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    (
        ((r + m) * 255.0) as u8,
        ((g + m) * 255.0) as u8,
        ((b + m) * 255.0) as u8,
    )
}

/// Pixel rows actually used by the glyph (trailing empty rows trimmed).
fn used_rows() -> usize {
    GRID.iter()
        .rposition(|row| row.contains(|c| c != '.'))
        .map(|i| i + 1)
        .unwrap_or(0)
}

pub fn cell_height() -> u16 {
    (used_rows() as u16).div_ceil(2)
}

pub struct LogoWidget<'a> {
    pub colors: &'a LogoColors,
    /// 0.0..=1.0 — pixels assemble in random order during the intro.
    pub reveal: f32,
}

impl Widget for LogoWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let rows = used_rows();
        let width = GRID[0].len() as u16;
        if area.width < width || area.height < cell_height() {
            return;
        }
        let x0 = area.x + (area.width - width) / 2;
        let y0 = area.y;

        let pixel = |px: usize, py: usize| -> Option<Color> {
            let ch = GRID.get(py)?.as_bytes().get(px).copied()? as char;
            if ch == '.' {
                return None;
            }
            // assemble effect: each pixel appears at its own noise threshold
            let n = crate::ui::viz_noise(px as u16, py as u16, 5);
            if self.reveal < n {
                return None;
            }
            // Each letter takes a band of the gradient, so the four letters
            // read as separate colors while shared strokes mark the seams —
            // plus a slight per-row drift so bands aren't flat.
            let base = match ch {
                'w' => 0.0,
                'r' => 0.32,
                'a' => 0.64,
                _ => 0.95,
            };
            let drift = (py as f32 / rows as f32) * 0.12;
            let _ = width;
            Some(self.colors.at(base + drift))
        };

        for cy in 0..cell_height() {
            for cx in 0..width {
                let top = pixel(cx as usize, (cy * 2) as usize);
                let bottom = pixel(cx as usize, (cy * 2 + 1) as usize);
                let Some(cell) = buf.cell_mut((x0 + cx, y0 + cy)) else {
                    continue;
                };
                match (top, bottom) {
                    (Some(t), Some(b)) => {
                        cell.set_char('▀');
                        cell.set_fg(t);
                        cell.set_bg(b);
                    }
                    (Some(t), None) => {
                        cell.set_char('▀');
                        cell.set_fg(t);
                    }
                    (None, Some(b)) => {
                        cell.set_char('▄');
                        cell.set_fg(b);
                    }
                    (None, None) => {}
                }
            }
        }
    }
}
