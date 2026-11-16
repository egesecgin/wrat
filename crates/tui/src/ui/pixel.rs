//! The pixel-art skin: chunky quadrant frames, tab-like title chips, and a
//! 3×5 pixel font for headings, the record clock and the "copied" badge.
//!
//! The font is drawn the same way the logo is: each terminal cell holds two
//! vertical pixels through half blocks, so a 5-pixel glyph is 3 cells tall
//! and a character is 3 cells wide plus a 1-cell gap. Body text (settings
//! rows, transcripts) stays in the terminal font on purpose: a pixel font at
//! that size is unreadable, and a transcript is the thing you came for.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};

/// `▛▀▜ ▌▐ ▙▄▟`: every frame in the app. ratatui ships this set, so frames
/// stay plain `Block`s and keep working with `Paragraph::block`.
pub const FRAME: border::Set = border::QUADRANT_OUTSIDE;

/// Near-black ink for text sitting on a lit pixel chip. The same backdrop
/// the app icon uses, so the two read as one palette.
pub const INK: Color = Color::Rgb(0x12, 0x10, 0x1c);

/// Height of the pixel font in terminal rows.
pub const BIG_H: u16 = 3;

/// A frame title drawn as a lit tab on the top edge: `▐ title ▌`.
pub fn chip(text: &str, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled("▐", Style::default().fg(color)),
        Span::styled(
            format!(" {text} "),
            Style::default()
                .fg(chip_ink(color))
                .bg(color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("▌", Style::default().fg(color)),
    ])
}

/// Text colour for a chip: dark ink on bright chips, light on dark ones.
pub fn chip_ink(color: Color) -> Color {
    if super::theme::luminance(color) > 0.2 {
        INK
    } else {
        super::theme::TEXT
    }
}

/// 3×5 glyphs, one row per byte, bit 2 = left pixel. Lowercase draws as
/// uppercase; anything unknown draws as a blank.
fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b011, 0b100, 0b100, 0b100, 0b011],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b011, 0b100, 0b101, 0b101, 0b011],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'J' => [0b001, 0b001, 0b001, 0b101, 0b010],
        'K' => [0b101, 0b101, 0b110, 0b101, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'N' => [0b110, 0b101, 0b101, 0b101, 0b101],
        'O' => [0b010, 0b101, 0b101, 0b101, 0b010],
        'P' => [0b110, 0b101, 0b110, 0b100, 0b100],
        'Q' => [0b010, 0b101, 0b101, 0b110, 0b011],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b011, 0b100, 0b010, 0b001, 0b110],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b111, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b110, 0b001, 0b010, 0b100, 0b111],
        '3' => [0b110, 0b001, 0b010, 0b001, 0b110],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b110, 0b001, 0b110],
        '6' => [0b011, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b110],
        ':' => [0b000, 0b010, 0b000, 0b010, 0b000],
        '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        '!' => [0b010, 0b010, 0b010, 0b000, 0b010],
        '?' => [0b110, 0b001, 0b010, 0b000, 0b010],
        _ => [0; 5],
    }
}

/// Width of `text` in the pixel font, in cells.
pub fn big_width(text: &str) -> u16 {
    let n = text.chars().count() as u16;
    (n * 4).saturating_sub(1)
}

/// Draw `text` in the pixel font with its top-left cell at (x, y). `color`
/// gets the character index, so callers can run a gradient across a word.
/// Clipped to the buffer, never panics on a small terminal.
pub fn draw_big(buf: &mut Buffer, x: u16, y: u16, text: &str, color: impl Fn(usize) -> Color) {
    for (i, ch) in text.chars().enumerate() {
        let rows = glyph(ch);
        let fg = color(i);
        let gx = x.saturating_add(i as u16 * 4);
        for cy in 0..BIG_H {
            for px in 0..3u16 {
                let bit = 0b100 >> px;
                let lit = |r: usize| rows.get(r).map(|row| row & bit != 0).unwrap_or(false);
                let (top, bottom) = (lit(cy as usize * 2), lit(cy as usize * 2 + 1));
                let Some(cell) = buf.cell_mut((gx.saturating_add(px), y.saturating_add(cy))) else {
                    continue;
                };
                match (top, bottom) {
                    (true, true) => cell.set_char('█'),
                    (true, false) => cell.set_char('▀'),
                    (false, true) => cell.set_char('▄'),
                    (false, false) => cell.set_char(' '),
                };
                cell.set_fg(fg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    /// Every glyph must fit its 3-pixel box, and drawing must clip instead of
    /// panicking when text runs off a tiny buffer.
    #[test]
    fn glyphs_fit_and_drawing_clips() {
        for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789:.-+/!? ".chars() {
            assert!(glyph(c).iter().all(|row| *row <= 0b111), "{c} is wider than 3px");
        }
        assert_eq!(big_width("REC"), 11);
        assert_eq!(big_width(""), 0);
        let mut buf = Buffer::empty(Rect::new(0, 0, 5, 2));
        draw_big(&mut buf, 3, 1, "WRAT 12:34", |_| Color::White);
        // The R of "REC" is lit in its top-left pixel, the gap column is not.
        let mut buf = Buffer::empty(Rect::new(0, 0, 12, 3));
        draw_big(&mut buf, 0, 0, "REC", |_| Color::White);
        assert_eq!(buf[(0, 0)].symbol(), "█");
        assert_eq!(buf[(3, 0)].symbol(), " ");
    }
}
