//! A ratatui buffer as an SVG: one monospace cell per buffer cell, each with
//! its own colours and weight. Block elements, braille and box drawing are
//! drawn as shapes rather than glyphs, so they tile without seams whatever
//! font the viewer has.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use std::fmt::Write;

pub const CW: f32 = 10.0;
pub const CH: f32 = 21.0;
const FONT: f32 = 16.6;

pub struct Opts<'a> {
    /// Draw a window around it: rounded corners, title bar with three dots.
    pub frame: bool,
    pub title: &'a str,
    /// What `Color::Reset` means here.
    pub bg: [u8; 3],
    pub fg: [u8; 3],
    /// The terminal's sixteen colours.
    pub ansi: [[u8; 3]; 16],
}

/// A dark terminal scheme for the shots of the terminal theme.
pub const ANSI_DARK: [[u8; 3]; 16] = [
    [0x1d, 0x20, 0x26],
    [0xe0, 0x6c, 0x75],
    [0x98, 0xc3, 0x79],
    [0xe5, 0xc0, 0x7b],
    [0x61, 0xaf, 0xef],
    [0xc6, 0x78, 0xdd],
    [0x56, 0xb6, 0xc2],
    [0xab, 0xb2, 0xbf],
    [0x5c, 0x63, 0x70],
    [0xf0, 0x78, 0x82],
    [0xa9, 0xd4, 0x8a],
    [0xf0, 0xcf, 0x8c],
    [0x79, 0xbf, 0xf5],
    [0xd6, 0x90, 0xe8],
    [0x6f, 0xca, 0xd6],
    [0xe6, 0xe9, 0xef],
];

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn resolve(c: Color, default: [u8; 3], o: &Opts) -> [u8; 3] {
    let i = |n: usize| o.ansi[n];
    match c {
        Color::Reset => default,
        Color::Black => i(0),
        Color::Red => i(1),
        Color::Green => i(2),
        Color::Yellow => i(3),
        Color::Blue => i(4),
        Color::Magenta => i(5),
        Color::Cyan => i(6),
        Color::Gray => i(7),
        Color::DarkGray => i(8),
        Color::LightRed => i(9),
        Color::LightGreen => i(10),
        Color::LightYellow => i(11),
        Color::LightBlue => i(12),
        Color::LightMagenta => i(13),
        Color::LightCyan => i(14),
        Color::White => i(15),
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Indexed(n) => match n {
            0..=15 => i(n as usize),
            16..=231 => {
                let n = n - 16;
                let v = |x: u8| if x == 0 { 0 } else { 55 + 40 * x };
                [v(n / 36), v((n / 6) % 6), v(n % 6)]
            }
            _ => {
                let g = 8 + 10 * (n - 232);
                [g, g, g]
            }
        },
    }
}

fn blend(a: [u8; 3], b: [u8; 3], f: f32) -> [u8; 3] {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Rectangles (in cell fractions) that draw a block element exactly.
/// x, y, width, height (in cells) and opacity.
type Rects = Vec<(f32, f32, f32, f32, f32)>;

fn block_rects(c: char) -> Option<Rects> {
    // (x, y, w, h, opacity)
    let r = |x, y, w, h| (x, y, w, h, 1.0);
    let v = match c {
        '▀' => vec![r(0.0, 0.0, 1.0, 0.5)],
        '▔' => vec![r(0.0, 0.0, 1.0, 0.125)],
        '▁'..='▇' => {
            let n = (c as u32 - '▁' as u32 + 1) as f32 / 8.0;
            vec![r(0.0, 1.0 - n, 1.0, n)]
        }
        '█' => vec![r(0.0, 0.0, 1.0, 1.0)],
        '▉'..='▏' => {
            let n = (8 - (c as u32 - '▉' as u32 + 1)) as f32 / 8.0;
            vec![r(0.0, 0.0, n, 1.0)]
        }
        '▐' => vec![r(0.5, 0.0, 0.5, 1.0)],
        '▕' => vec![r(0.875, 0.0, 0.125, 1.0)],
        '░' => vec![(0.0, 0.0, 1.0, 1.0, 0.25)],
        '▒' => vec![(0.0, 0.0, 1.0, 1.0, 0.5)],
        '▓' => vec![(0.0, 0.0, 1.0, 1.0, 0.75)],
        '▖' | '▗' | '▘' | '▙' | '▚' | '▛' | '▜' | '▝' | '▞' | '▟' => {
            // upper-left, upper-right, lower-left, lower-right
            let q = match c {
                '▖' => [0, 0, 1, 0],
                '▗' => [0, 0, 0, 1],
                '▘' => [1, 0, 0, 0],
                '▙' => [1, 0, 1, 1],
                '▚' => [1, 0, 0, 1],
                '▛' => [1, 1, 1, 0],
                '▜' => [1, 1, 0, 1],
                '▝' => [0, 1, 0, 0],
                '▞' => [0, 1, 1, 0],
                _ => [0, 1, 1, 1],
            };
            let spots = [(0.0, 0.0), (0.5, 0.0), (0.0, 0.5), (0.5, 0.5)];
            q.iter()
                .zip(spots)
                .filter(|(on, _)| **on == 1)
                .map(|(_, (x, y))| r(x, y, 0.5, 0.5))
                .collect()
        }
        _ => return None,
    };
    Some(v)
}

/// Line weights of a box-drawing character: (up, right, down, left), 1 light,
/// 2 heavy, 3 double; rounded corners report 4.
fn box_arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' => [0, 1, 0, 1],
        '━' => [0, 2, 0, 2],
        '│' => [1, 0, 1, 0],
        '┃' => [2, 0, 2, 0],
        '┌' => [0, 1, 1, 0],
        '┐' => [0, 0, 1, 1],
        '└' => [1, 1, 0, 0],
        '┘' => [1, 0, 0, 1],
        '┏' => [0, 2, 2, 0],
        '┓' => [0, 0, 2, 2],
        '┗' => [2, 2, 0, 0],
        '┛' => [2, 0, 0, 2],
        '├' => [1, 1, 1, 0],
        '┤' => [1, 0, 1, 1],
        '┬' => [0, 1, 1, 1],
        '┴' => [1, 1, 0, 1],
        '┼' => [1, 1, 1, 1],
        '═' => [0, 3, 0, 3],
        '║' => [3, 0, 3, 0],
        '╔' => [0, 3, 3, 0],
        '╗' => [0, 0, 3, 3],
        '╚' => [3, 3, 0, 0],
        '╝' => [3, 0, 0, 3],
        '╭' => [0, 4, 4, 0],
        '╮' => [0, 0, 4, 4],
        '╰' => [4, 4, 0, 0],
        '╯' => [4, 0, 0, 4],
        '╴' => [0, 0, 0, 1],
        '╶' => [0, 1, 0, 0],
        '╵' => [1, 0, 0, 0],
        '╷' => [0, 0, 1, 0],
        _ => return None,
    })
}

fn draw_box(out: &mut String, x: f32, y: f32, arms: [u8; 4], color: &str) {
    let (cx, cy) = (x + CW / 2.0, y + CH / 2.0);
    let width = |w: u8| match w {
        2 => 2.6,
        _ => 1.3,
    };
    if arms.contains(&4) {
        // A rounded corner: a quarter circle joining the two arms.
        let r = CW / 2.0;
        let (sx, sy, ex, ey, sweep) = match arms {
            [0, 4, 4, 0] => (cx, y + CH, cx + r, cy, 1), // ╭ from bottom to right
            [0, 0, 4, 4] => (x, cy, cx, cy + r, 1),      // ╮ from left to bottom
            [4, 4, 0, 0] => (cx, y, cx + r, cy, 0),      // ╰ from top to right
            _ => (cx, y, cx - r, cy, 1),                 // ╯ from top to left
        };
        let (lx, ly) = match arms {
            [0, 4, 4, 0] => (cx, cy + r),
            [0, 0, 4, 4] => (cx - r, cy),
            [4, 4, 0, 0] => (cx, cy - r),
            _ => (cx, cy - r),
        };
        let path = match arms {
            [0, 4, 4, 0] => format!(
                "M{sx},{sy} L{lx},{ly} A{r},{r} 0 0 {sweep} {ex},{ey} L{},{ey}",
                x + CW
            ),
            [0, 0, 4, 4] => format!(
                "M{sx},{sy} L{lx},{ly} A{r},{r} 0 0 {sweep} {ex},{ey} L{ex},{}",
                y + CH
            ),
            [4, 4, 0, 0] => format!(
                "M{sx},{sy} L{lx},{ly} A{r},{r} 0 0 {sweep} {ex},{ey} L{},{ey}",
                x + CW
            ),
            _ => format!("M{sx},{sy} L{lx},{ly} A{r},{r} 0 0 {sweep} {ex},{ey} L{x},{ey}"),
        };
        let _ = write!(
            out,
            r#"<path d="{path}" fill="none" stroke="{color}" stroke-width="1.3"/>"#
        );
        return;
    }
    let seg = |out: &mut String, x1: f32, y1: f32, x2: f32, y2: f32, w: u8| {
        if w == 3 {
            let (dx, dy) = if x1 == x2 { (1.6, 0.0) } else { (0.0, 1.6) };
            for s in [-1.0, 1.0] {
                let _ = write!(
                    out,
                    r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{color}" stroke-width="1"/>"#,
                    x1 + dx * s,
                    y1 + dy * s,
                    x2 + dx * s,
                    y2 + dy * s
                );
            }
        } else {
            let _ = write!(
                out,
                r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{color}" stroke-width="{}"/>"#,
                width(w)
            );
        }
    };
    let [up, right, down, left] = arms;
    // Arms overlap the centre a little so corners close.
    let o = 0.65;
    if up > 0 {
        seg(out, cx, y, cx, cy + o, up);
    }
    if down > 0 {
        seg(out, cx, cy - o, cx, y + CH, down);
    }
    if left > 0 {
        seg(out, x, cy, cx + o, cy, left);
    }
    if right > 0 {
        seg(out, cx - o, cy, x + CW, cy, right);
    }
}

struct Style {
    fg: [u8; 3],
    bold: bool,
    italic: bool,
    underline: bool,
}

pub fn render(buf: &Buffer, o: &Opts) -> String {
    let (w, h) = (buf.area.width as usize, buf.area.height as usize);
    let (tw, th) = (w as f32 * CW, h as f32 * CH);
    let (pad, bar, margin) = if o.frame {
        (14.0, 34.0, 36.0)
    } else {
        (0.0, 0.0, 0.0)
    };
    let win_w = tw + pad * 2.0;
    let win_h = th + pad * 2.0 + bar;
    let (total_w, total_h) = (win_w + margin * 2.0, win_h + margin * 2.0);
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" xml:space="preserve" width="{total_w}" height="{total_h}" viewBox="0 0 {total_w} {total_h}">"#
    );
    let _ = write!(
        s,
        r#"<style>text{{font-family:"JetBrains Mono","SF Mono",Menlo,Consolas,"DejaVu Sans Mono",monospace;font-size:{FONT}px;white-space:pre}}.b{{font-weight:700}}.i{{font-style:italic}}.u{{text-decoration:underline}}</style>"#
    );
    let bg = hex(o.bg);
    if o.frame {
        let _ = write!(
            s,
            r##"<defs><filter id="shadow" x="-10%" y="-10%" width="120%" height="130%"><feDropShadow dx="0" dy="10" stdDeviation="14" flood-color="#000" flood-opacity="0.45"/></filter></defs>"##
        );
        let _ = write!(
            s,
            r#"<rect x="{margin}" y="{margin}" width="{win_w}" height="{win_h}" rx="11" fill="{bg}" filter="url(#shadow)"/>"#
        );
        let title_bg = hex(blend(o.bg, o.fg, 0.06));
        let _ = write!(
            s,
            r#"<path d="M{x0},{y1} v-{r2} a11,11 0 0 1 11,-11 h{wi} a11,11 0 0 1 11,11 v{r2} z" fill="{title_bg}"/>"#,
            x0 = margin,
            y1 = margin + bar,
            r2 = bar - 11.0,
            wi = win_w - 22.0
        );
        let line = hex(blend(o.bg, o.fg, 0.12));
        let _ = write!(
            s,
            r#"<line x1="{margin}" y1="{y}" x2="{x2}" y2="{y}" stroke="{line}" stroke-width="1"/>"#,
            y = margin + bar,
            x2 = margin + win_w
        );
        for (i, c) in ["#ff5f57", "#febc2e", "#28c840"].iter().enumerate() {
            let _ = write!(
                s,
                r##"<circle cx="{}" cy="{}" r="6.5" fill="{c}"/>"##,
                margin + 22.0 + i as f32 * 21.0,
                margin + bar / 2.0
            );
        }
        let _ = write!(
            s,
            r#"<text x="{}" y="{}" text-anchor="middle" fill="{}" style="font-size:13.5px">{}</text>"#,
            margin + win_w / 2.0,
            margin + bar / 2.0 + 4.5,
            hex(blend(o.bg, o.fg, 0.55)),
            esc(o.title)
        );
    } else {
        let _ = write!(s, r#"<rect width="{tw}" height="{th}" fill="{bg}"/>"#);
    }
    let ox = margin + pad;
    let oy = margin + bar + pad;
    let _ = write!(s, r#"<g transform="translate({ox},{oy})">"#);

    // Backgrounds, merged into runs per row.
    for y in 0..h {
        let mut x = 0;
        while x < w {
            let cell = &buf[(x as u16, y as u16)];
            let reversed = cell.modifier.contains(Modifier::REVERSED);
            let c = if reversed { cell.fg } else { cell.bg };
            let col = resolve(c, if reversed { o.fg } else { o.bg }, o);
            let start = x;
            x += 1;
            while x < w {
                let next = &buf[(x as u16, y as u16)];
                let nr = next.modifier.contains(Modifier::REVERSED);
                let nc = resolve(
                    if nr { next.fg } else { next.bg },
                    if nr { o.fg } else { o.bg },
                    o,
                );
                if nc != col {
                    break;
                }
                x += 1;
            }
            if col != o.bg {
                let _ = write!(
                    s,
                    r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}"/>"#,
                    start as f32 * CW,
                    y as f32 * CH,
                    (x - start) as f32 * CW + 0.4,
                    CH + 0.4,
                    hex(col)
                );
            }
        }
    }

    // Foregrounds: shapes for the drawing characters, text runs for the rest.
    for y in 0..h {
        let py = y as f32 * CH;
        let mut run: Option<(usize, String, Style)> = None;
        let flush = |s: &mut String, run: &mut Option<(usize, String, Style)>| {
            if let Some((start, text, st)) = run.take() {
                let trimmed = text.trim_end();
                // One element per stretch of words: a gap of two or more
                // spaces starts a new one, so no renderer can collapse it.
                let chars: Vec<char> = trimmed.chars().collect();
                let mut pieces: Vec<(usize, String)> = Vec::new();
                let mut i = 0;
                while i < chars.len() {
                    while i < chars.len() && chars[i] == ' ' {
                        i += 1;
                    }
                    let from = i;
                    while i < chars.len()
                        && !(chars[i] == ' ' && chars.get(i + 1).is_none_or(|c| *c == ' '))
                    {
                        i += 1;
                    }
                    if i > from {
                        pieces.push((from, chars[from..i].iter().collect()));
                    }
                }
                let mut class = Vec::new();
                if st.bold {
                    class.push("b");
                }
                if st.italic {
                    class.push("i");
                }
                if st.underline {
                    class.push("u");
                }
                let class = if class.is_empty() {
                    String::new()
                } else {
                    format!(r#" class="{}""#, class.join(" "))
                };
                for (lead, body) in pieces {
                    let n = body.chars().count();
                    let _ = write!(
                        s,
                        r#"<text x="{}" y="{}" fill="{}" textLength="{}" lengthAdjust="spacingAndGlyphs"{class}>{}</text>"#,
                        (start + lead) as f32 * CW,
                        py + CH * 0.74,
                        hex(st.fg),
                        n as f32 * CW,
                        esc(&body)
                    );
                }
            }
        };
        for x in 0..w {
            let cell = &buf[(x as u16, y as u16)];
            let sym = cell.symbol();
            let reversed = cell.modifier.contains(Modifier::REVERSED);
            let mut fg = resolve(
                if reversed { cell.bg } else { cell.fg },
                if reversed { o.bg } else { o.fg },
                o,
            );
            let bgc = resolve(
                if reversed { cell.fg } else { cell.bg },
                if reversed { o.fg } else { o.bg },
                o,
            );
            if cell.modifier.contains(Modifier::DIM) {
                fg = blend(fg, bgc, 0.45);
            }
            let ch = sym.chars().next().unwrap_or(' ');
            let px = x as f32 * CW;
            let shape = sym.chars().count() == 1
                && (block_rects(ch).is_some()
                    || box_arms(ch).is_some()
                    || ('\u{2800}'..='\u{28ff}').contains(&ch));
            if shape {
                flush(&mut s, &mut run);
                let color = hex(fg);
                if let Some(rects) = block_rects(ch) {
                    for (rx, ry, rw, rh, op) in rects {
                        let opacity = if op < 1.0 {
                            format!(r#" fill-opacity="{op}""#)
                        } else {
                            String::new()
                        };
                        let _ = write!(
                            s,
                            r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{color}"{opacity}/>"#,
                            px + rx * CW,
                            py + ry * CH,
                            rw * CW + 0.3,
                            rh * CH + 0.3
                        );
                    }
                } else if let Some(arms) = box_arms(ch) {
                    draw_box(&mut s, px, py, arms, &color);
                } else {
                    let bits = ch as u32 - 0x2800;
                    let dots = [
                        (0, 0, 0x1),
                        (0, 1, 0x2),
                        (0, 2, 0x4),
                        (1, 0, 0x8),
                        (1, 1, 0x10),
                        (1, 2, 0x20),
                        (0, 3, 0x40),
                        (1, 3, 0x80),
                    ];
                    for (dx, dy, bit) in dots {
                        if bits & bit != 0 {
                            let _ = write!(
                                s,
                                r#"<circle cx="{}" cy="{}" r="1.45" fill="{color}"/>"#,
                                px + CW * (0.3 + 0.4 * dx as f32),
                                py + CH * (0.14 + 0.24 * dy as f32)
                            );
                        }
                    }
                }
                continue;
            }
            let st = Style {
                fg,
                bold: cell.modifier.contains(Modifier::BOLD),
                italic: cell.modifier.contains(Modifier::ITALIC),
                underline: cell.modifier.contains(Modifier::UNDERLINED),
            };
            let sym = if sym.is_empty() { " " } else { sym };
            match &mut run {
                Some((_, text, cur))
                    if cur.fg == st.fg
                        && cur.bold == st.bold
                        && cur.italic == st.italic
                        && cur.underline == st.underline =>
                {
                    text.push_str(sym)
                }
                // Spaces take on any style: they only matter as distance.
                Some((_, text, _)) if sym == " " => text.push(' '),
                _ => {
                    flush(&mut s, &mut run);
                    run = Some((x, sym.to_string(), st));
                }
            }
        }
        flush(&mut s, &mut run);
    }
    s.push_str("</g></svg>\n");
    s
}
