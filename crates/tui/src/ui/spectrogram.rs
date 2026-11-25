//! Spectrogram waterfall widget. Each terminal cell is split into two pixels
//! with the upper-half-block '▀' (fg = upper pixel, bg = lower pixel), giving
//! double vertical resolution. Frequency runs bottom→top on a log scale,
//! time scrolls right→left.

use crate::dsp::{Spectro, FFT_SIZE};
use crate::ui::theme::Heat;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;

use super::theme::Palette;

pub struct SpectrogramWidget<'a> {
    pub spectro: &'a Spectro,
    pub palette: &'a Palette,
    /// Render at reduced brightness (used behind overlays).
    pub dim: bool,
}

impl Widget for SpectrogramWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let slots = h * 2; // vertical pixels

        let sr = self.spectro.sample_rate as f32;
        let nyquist = (sr / 2.0).max(1000.0);
        let f_min = 40.0f32;
        let f_max = nyquist.min(12_000.0);
        let bin_hz = sr / FFT_SIZE as f32;

        // slot → inclusive bin range, log-frequency spaced, low freq at slot 0
        let bin_range = |slot: usize| -> (usize, usize) {
            let t0 = slot as f32 / slots as f32;
            let t1 = (slot + 1) as f32 / slots as f32;
            let f0 = f_min * (f_max / f_min).powf(t0);
            let f1 = f_min * (f_max / f_min).powf(t1);
            let b0 = (f0 / bin_hz) as usize;
            let b1 = ((f1 / bin_hz) as usize).max(b0 + 1);
            (b0, b1)
        };

        let cols = &self.spectro.cols;
        let gain = if self.dim { 0.35 } else { 1.0 };

        for x in 0..w {
            // newest column sits at the right edge
            let offset = w - x;
            let col = cols.len().checked_sub(offset).and_then(|i| cols.get(i));
            for y in 0..h {
                let cell_slot = (h - 1 - y) * 2; // lower pixel of this cell
                let (value_lo, value_hi) = match col {
                    Some(col) => (
                        slot_value(col, bin_range(cell_slot)),
                        slot_value(col, bin_range(cell_slot + 1)),
                    ),
                    None => (0.0, 0.0),
                };
                if let Some(cell) = buf.cell_mut((area.x + x as u16, area.y + y as u16)) {
                    cell.set_char('▀');
                    cell.set_fg(self.palette.heat(value_hi * gain));
                    cell.set_bg(self.palette.heat(value_lo * gain));
                }
            }
        }
    }
}

fn slot_value(col: &[f32], (b0, b1): (usize, usize)) -> f32 {
    let end = b1.min(col.len());
    if b0 >= end {
        return 0.0;
    }
    col[b0..end].iter().copied().fold(0.0f32, f32::max)
}
