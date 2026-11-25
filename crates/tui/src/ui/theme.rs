//! Colour themes for the terminal UI.
//!
//! The default, `terminal`, uses the terminal's own colours: the ANSI sixteen
//! for every label and frame and the default background, so wrat sits in
//! whatever scheme the terminal already has. The named themes paint their own
//! background and pair a full set of interface colours with a graph gradient.
//! The theme is the config's `theme` value; the named ones share their names
//! with the gradients the app draws, so both front-ends stay in step.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, BorderType, Borders};

pub use wrat_core::palette::{Palette, PALETTES};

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

/// Every colour one screen needs.
pub struct Theme {
    pub name: &'static str,
    /// Window background. `Reset` keeps the terminal's own.
    pub bg: Color,
    pub fg: Color,
    /// Labels, hints and other secondary text.
    pub dim: Color,
    /// Frames of panels without focus.
    pub border: Color,
    /// Focus, keys, the active tab.
    pub accent: Color,
    /// Values and numbers.
    pub value: Color,
    /// The selected row.
    pub sel_bg: Color,
    pub sel_fg: Color,
    /// The top and bottom bars.
    pub bar_bg: Color,
    pub ok: Color,
    pub warn: Color,
    pub err: Color,
    /// Tint of the system-audio graph, set against `accent` on the mic one.
    pub system: Color,
    /// Gradient of every graph, silence to loud.
    pub graph: &'static Palette,
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The graph gradient of the terminal theme: its floor is cut away to the
/// terminal background (see `clear_floor`), the rest reads on dark and light.
const TERMINAL_GRAPH: Palette = Palette {
    name: "terminal",
    stops: [
        (0.00, 0x00, 0x00, 0x00),
        (0.25, 0x1d, 0x4e, 0x6b),
        (0.50, 0x24, 0x86, 0xa8),
        (0.70, 0x3c, 0xbf, 0xae),
        (0.85, 0x9a, 0xde, 0x7b),
        (1.00, 0xf4, 0xf1, 0xbb),
    ],
};

/// Light paper, ink-dark peaks.
const PAPER_GRAPH: Palette = Palette {
    name: "paper",
    stops: [
        (0.00, 0xf4, 0xef, 0xe4),
        (0.25, 0xe8, 0xcf, 0xa9),
        (0.50, 0xd9, 0x8e, 0x5a),
        (0.70, 0xb9, 0x4f, 0x37),
        (0.85, 0x7d, 0x2b, 0x3c),
        (1.00, 0x2a, 0x17, 0x2e),
    ],
};

/// Night forest: moss into lichen.
const MOSS_GRAPH: Palette = Palette {
    name: "moss",
    stops: [
        (0.00, 0x0d, 0x12, 0x0e),
        (0.25, 0x1f, 0x36, 0x24),
        (0.50, 0x3f, 0x6b, 0x3a),
        (0.70, 0x8a, 0xa8, 0x4b),
        (0.85, 0xd6, 0xc8, 0x6a),
        (1.00, 0xf6, 0xf0, 0xc4),
    ],
};

pub const THEMES: [Theme; 8] = [
    Theme {
        name: "terminal",
        bg: Color::Reset,
        fg: Color::Reset,
        dim: Color::DarkGray,
        border: Color::DarkGray,
        accent: Color::Cyan,
        value: Color::Yellow,
        sel_bg: Color::DarkGray,
        sel_fg: Color::White,
        bar_bg: Color::Reset,
        ok: Color::Green,
        warn: Color::Yellow,
        err: Color::Red,
        system: Color::Magenta,
        graph: &TERMINAL_GRAPH,
    },
    Theme {
        name: "magma",
        bg: rgb(0x150f1d),
        fg: rgb(0xece4f0),
        dim: rgb(0xa99cb5),
        border: rgb(0x46385a),
        accent: rgb(0xfe9f6d),
        value: rgb(0xf7768e),
        sel_bg: rgb(0x382a4b),
        sel_fg: rgb(0xfff4ea),
        bar_bg: rgb(0x1f1729),
        ok: rgb(0x9ad4a6),
        warn: rgb(0xf6c177),
        err: rgb(0xff5f7a),
        system: rgb(0xc4a7e7),
        graph: &PALETTES[0],
    },
    Theme {
        name: "aurora",
        bg: rgb(0x08141b),
        fg: rgb(0xdcefe8),
        dim: rgb(0x8fb3a8),
        border: rgb(0x21404a),
        accent: rgb(0x7df2a8),
        value: rgb(0x8ec5ff),
        sel_bg: rgb(0x143039),
        sel_fg: rgb(0xeafff4),
        bar_bg: rgb(0x0d1d26),
        ok: rgb(0x7df2a8),
        warn: rgb(0xf2d479),
        err: rgb(0xff7a85),
        system: rgb(0x8ec5ff),
        graph: &PALETTES[1],
    },
    Theme {
        name: "synthwave",
        bg: rgb(0x150b26),
        fg: rgb(0xf2e9ff),
        dim: rgb(0xb3a1cf),
        border: rgb(0x4a3070),
        accent: rgb(0xff6ec7),
        value: rgb(0x9df0ff),
        sel_bg: rgb(0x36205c),
        sel_fg: rgb(0xffffff),
        bar_bg: rgb(0x1e1035),
        ok: rgb(0x72f1b8),
        warn: rgb(0xfede5d),
        err: rgb(0xfe4450),
        system: rgb(0x9df0ff),
        graph: &PALETTES[2],
    },
    Theme {
        name: "ember",
        bg: rgb(0x18110c),
        fg: rgb(0xf3e6d8),
        dim: rgb(0xb9a38c),
        border: rgb(0x4d3726),
        accent: rgb(0xffa42e),
        value: rgb(0xf0c674),
        sel_bg: rgb(0x3b281a),
        sel_fg: rgb(0xfff3e0),
        bar_bg: rgb(0x221810),
        ok: rgb(0xb8cc52),
        warn: rgb(0xffd36e),
        err: rgb(0xff6b4a),
        system: rgb(0xe6b673),
        graph: &PALETTES[3],
    },
    Theme {
        name: "ice",
        bg: rgb(0x0b1422),
        fg: rgb(0xe3eefb),
        dim: rgb(0x93a9c4),
        border: rgb(0x2a3e5a),
        accent: rgb(0x7cd0f7),
        value: rgb(0xc3a6ff),
        sel_bg: rgb(0x1c3150),
        sel_fg: rgb(0xf4fbff),
        bar_bg: rgb(0x101c2e),
        ok: rgb(0x8fe3c0),
        warn: rgb(0xf5d38a),
        err: rgb(0xff7b8a),
        system: rgb(0xc3a6ff),
        graph: &PALETTES[4],
    },
    Theme {
        name: "moss",
        bg: rgb(0x0f1410),
        fg: rgb(0xe4e8d8),
        dim: rgb(0xa3ad94),
        border: rgb(0x34432f),
        accent: rgb(0xc9d36a),
        value: rgb(0xe8a87c),
        sel_bg: rgb(0x26331f),
        sel_fg: rgb(0xf6f8ea),
        bar_bg: rgb(0x151c15),
        ok: rgb(0x9fd17f),
        warn: rgb(0xe8c66a),
        err: rgb(0xef7d6a),
        system: rgb(0x8fc1c9),
        graph: &MOSS_GRAPH,
    },
    Theme {
        name: "paper",
        bg: rgb(0xf4efe4),
        fg: rgb(0x2e2a24),
        dim: rgb(0x6b6358),
        border: rgb(0xc4b9a6),
        accent: rgb(0xa8401c),
        value: rgb(0x1f6475),
        sel_bg: rgb(0xe4d8c3),
        sel_fg: rgb(0x1d1a16),
        bar_bg: rgb(0xebe3d4),
        ok: rgb(0x3b6e2f),
        warn: rgb(0x8a5a00),
        err: rgb(0xb42318),
        system: rgb(0x1f6475),
        graph: &PAPER_GRAPH,
    },
];

/// The theme the config names; anything unknown (or unset) is `terminal`.
pub fn by_name(name: &str) -> &'static Theme {
    THEMES.iter().find(|t| t.name == name).unwrap_or(&THEMES[0])
}

pub fn index(name: &str) -> usize {
    THEMES.iter().position(|t| t.name == name).unwrap_or(0)
}

impl Theme {
    pub fn text(&self) -> Style {
        Style::default().fg(self.fg)
    }

    pub fn muted(&self) -> Style {
        Style::default().fg(self.dim)
    }

    pub fn value(&self) -> Style {
        Style::default().fg(self.value)
    }

    pub fn key(&self) -> Style {
        Style::default().fg(self.accent).add_modifier(Modifier::BOLD)
    }

    pub fn selected(&self) -> Style {
        Style::default().bg(self.sel_bg).fg(self.sel_fg)
    }

    /// A panel: rounded frame, title on the top edge, accent when focused.
    pub fn block<'a>(&self, title: &'a str, focused: bool) -> Block<'a> {
        let edge = if focused { self.accent } else { self.border };
        let title_style = if focused {
            Style::default().fg(self.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.fg).add_modifier(Modifier::BOLD)
        };
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(edge))
            .title(ratatui::text::Span::styled(format!(" {title} "), title_style))
    }

    /// The graph's silence, replaced by the window background so graphs sit
    /// on the terminal (or theme) background instead of a painted slab.
    pub fn clear_floor(&self, buf: &mut Buffer, area: Rect) {
        let floor = self.graph.rgb(0.0);
        let near = |c: Color| match c {
            Color::Rgb(r, g, b) => {
                let d = |x: u8, y: u8| (x as i32 - y as i32).abs();
                d(r, floor[0]) + d(g, floor[1]) + d(b, floor[2]) < 30
            }
            _ => false,
        };
        let area = area.intersection(buf.area);
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let cell = &mut buf[(x, y)];
                let (fg_low, bg_low) = (near(cell.fg), near(cell.bg));
                if cell.symbol() == "▀" {
                    match (fg_low, bg_low) {
                        (true, true) => {
                            cell.set_char(' ');
                            cell.set_fg(self.fg);
                            cell.set_bg(self.bg);
                        }
                        (true, false) => {
                            let lower = cell.bg;
                            cell.set_char('▄');
                            cell.set_fg(lower);
                            cell.set_bg(self.bg);
                        }
                        (false, true) => {
                            cell.set_bg(self.bg);
                        }
                        _ => {}
                    }
                    continue;
                }
                if bg_low {
                    cell.set_bg(self.bg);
                }
                if fg_low {
                    cell.set_char(' ');
                    cell.set_fg(self.fg);
                }
            }
        }
    }
}

/// Level colour: calm until it gets loud.
pub fn level_color(t: &Theme, level: f32) -> Color {
    if level > 0.9 {
        t.err
    } else if level > 0.7 {
        t.warn
    } else {
        t.ok
    }
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Relative luminance per WCAG, 0.0..1.0.
#[cfg(test)]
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

    /// Settings was unreadable once already. Every text colour of a painted
    /// theme clears AA on its own background, and on the selection bar.
    #[test]
    fn text_is_readable() {
        for t in THEMES.iter().filter(|t| t.bg != Color::Reset) {
            for (what, c) in [("fg", t.fg), ("dim", t.dim), ("accent", t.accent), ("value", t.value)] {
                assert!(contrast(c, t.bg) >= 4.5, "{} {what} is too faint", t.name);
            }
            assert!(contrast(t.sel_fg, t.sel_bg) >= 4.5, "{} selection is unreadable", t.name);
            for (what, c) in [("ok", t.ok), ("warn", t.warn), ("err", t.err)] {
                assert!(contrast(c, t.bg) >= 4.0, "{} {what} is too faint", t.name);
            }
        }
    }

    #[test]
    fn unknown_names_fall_back_to_the_terminal() {
        assert_eq!(by_name("").name, "terminal");
        assert_eq!(by_name("no such theme").name, "terminal");
        assert_eq!(by_name("ice").name, "ice");
        // `theme` used to hold one of the first five palette names; those
        // settings keep their look. Palettes added since are the app's only.
        let names: Vec<_> = THEMES.iter().map(|t| t.name).collect();
        for p in PALETTES.iter().take(5) {
            assert!(names.contains(&p.name), "{} has no theme", p.name);
        }
    }
}
