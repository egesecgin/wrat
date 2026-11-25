//! Colour palettes, shared by every front-end. Plain RGB: the terminal turns
//! it into ratatui colours, the native app into pixels.

/// A color palette: six gradient stops from silence (0.0) to loud (1.0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub name: &'static str,
    pub stops: [(f32, u8, u8, u8); 6],
}

pub const PALETTES: [Palette; 9] = [
    Palette {
        name: "magma",
        stops: [
            (0.00, 0x08, 0x02, 0x18),
            (0.25, 0x3b, 0x0f, 0x70),
            (0.50, 0x8c, 0x29, 0x81),
            (0.70, 0xde, 0x49, 0x68),
            (0.85, 0xfe, 0x9f, 0x6d),
            (1.00, 0xfc, 0xfd, 0xbf),
        ],
    },
    Palette {
        name: "aurora",
        stops: [
            (0.00, 0x02, 0x0a, 0x12),
            (0.25, 0x04, 0x2f, 0x3c),
            (0.50, 0x0a, 0x66, 0x5a),
            (0.70, 0x2d, 0xc4, 0x8a),
            (0.85, 0x7d, 0xf2, 0xa8),
            (1.00, 0xe8, 0xff, 0xd8),
        ],
    },
    Palette {
        name: "synthwave",
        stops: [
            (0.00, 0x0d, 0x02, 0x1a),
            (0.25, 0x2b, 0x0a, 0x5e),
            (0.50, 0x7a, 0x1f, 0xa2),
            (0.70, 0xe3, 0x36, 0xb0),
            (0.85, 0xff, 0x6e, 0xc7),
            (1.00, 0x9d, 0xf0, 0xff),
        ],
    },
    Palette {
        name: "ember",
        stops: [
            (0.00, 0x10, 0x05, 0x00),
            (0.25, 0x3d, 0x12, 0x02),
            (0.50, 0x8a, 0x2b, 0x02),
            (0.70, 0xe0, 0x5d, 0x0a),
            (0.85, 0xff, 0xa4, 0x2e),
            (1.00, 0xff, 0xe8, 0xa0),
        ],
    },
    Palette {
        name: "ice",
        stops: [
            (0.00, 0x03, 0x06, 0x14),
            (0.25, 0x0a, 0x1e, 0x45),
            (0.50, 0x14, 0x46, 0x8c),
            (0.70, 0x2f, 0x8a, 0xd6),
            (0.85, 0x7c, 0xd0, 0xf7),
            (1.00, 0xe6, 0xfb, 0xff),
        ],
    },
    // The app icon's four colours: pink, amber, green, blue.
    Palette {
        name: "spectrum",
        stops: [
            (0.00, 0x0a, 0x07, 0x12),
            (0.25, 0x4a, 0x12, 0x36),
            (0.50, 0xff, 0x4f, 0x8b),
            (0.70, 0xff, 0xb0, 0x2e),
            (0.85, 0x3d, 0xdc, 0x84),
            (1.00, 0x4d, 0x9d, 0xff),
        ],
    },
    Palette {
        name: "rose",
        stops: [
            (0.00, 0x12, 0x03, 0x08),
            (0.25, 0x4a, 0x08, 0x1e),
            (0.50, 0xa8, 0x14, 0x3c),
            (0.70, 0xf0, 0x3e, 0x5e),
            (0.85, 0xff, 0x8f, 0xa3),
            (1.00, 0xff, 0xe4, 0xea),
        ],
    },
    Palette {
        name: "citrus",
        stops: [
            (0.00, 0x07, 0x0c, 0x02),
            (0.25, 0x1f, 0x3a, 0x06),
            (0.50, 0x4f, 0x8a, 0x0b),
            (0.70, 0x9b, 0xd4, 0x1c),
            (0.85, 0xe4, 0xf0, 0x3a),
            (1.00, 0xff, 0xfb, 0xc4),
        ],
    },
    // No colour at all: greys up to white.
    Palette {
        name: "graphite",
        stops: [
            (0.00, 0x08, 0x08, 0x0a),
            (0.25, 0x2a, 0x2a, 0x30),
            (0.50, 0x5c, 0x5c, 0x66),
            (0.70, 0x9a, 0x9a, 0xa4),
            (0.85, 0xcf, 0xcf, 0xd6),
            (1.00, 0xff, 0xff, 0xff),
        ],
    },
];

pub fn palette_index(name: &str) -> usize {
    PALETTES.iter().position(|p| p.name == name).unwrap_or(0)
}

impl Palette {
    /// The colour at `t`, from silence (0.0) to loud (1.0).
    pub fn rgb(&self, t: f32) -> [u8; 3] {
        let t = t.clamp(0.0, 1.0);
        let mut prev = self.stops[0];
        for &stop in &self.stops[1..] {
            if t <= stop.0 {
                let span = stop.0 - prev.0;
                let f = if span > 0.0 { (t - prev.0) / span } else { 0.0 };
                return [
                    lerp(prev.1, stop.1, f),
                    lerp(prev.2, stop.2, f),
                    lerp(prev.3, stop.3, f),
                ];
            }
            prev = stop;
        }
        [prev.1, prev.2, prev.3]
    }
}

pub fn by_name(name: &str) -> &'static Palette {
    &PALETTES[palette_index(name)]
}

fn lerp(a: u8, b: u8, f: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * f.clamp(0.0, 1.0)) as u8
}

/// The theme name that means "the colours in `Desk::colors`".
pub const CUSTOM: &str = "custom";

/// What a custom palette starts from: the app icon's colours.
pub const CUSTOM_START: [&str; 4] = ["#ff4f8b", "#ffb02e", "#3ddc84", "#4d9dff"];

/// A custom palette has two to four colours.
pub const CUSTOM_MIN: usize = 2;
pub const CUSTOM_MAX: usize = 4;

/// Where a palette's own colours sit, from its quietest to its loudest: the
/// stops above silence. The four bars of the logo show these.
pub const MARKS: [f32; 4] = [0.5, 0.7, 0.85, 1.0];

/// The palette a front-end should draw with: a built-in one by name, or, for
/// `CUSTOM`, one made from `colors` (hex strings such as "#ff4f8b"). Unknown
/// names and unreadable colours fall back the way `by_name` does.
pub fn resolve(theme: &str, colors: &[String]) -> Palette {
    if theme == CUSTOM {
        let picked: Vec<[u8; 3]> = colors
            .iter()
            .filter_map(|c| parse_hex(c))
            .take(CUSTOM_MAX)
            .collect();
        if !picked.is_empty() {
            return custom(&picked);
        }
    }
    *by_name(theme)
}

/// The palette the settings ask for (`theme`, and `desk.colors` for a custom one).
pub fn of(cfg: &crate::config::Config) -> Palette {
    resolve(&cfg.theme, &cfg.desk.colors)
}

/// A palette from one to four colours. They take the places of a built-in
/// palette's bright stops (see `MARKS`), in order; below them it fades
/// through a dim shade of the first colour to near black, as every palette
/// starts from silence.
pub fn custom(colors: &[[u8; 3]]) -> Palette {
    let colors: Vec<[u8; 3]> = match colors.len() {
        0 => return PALETTES[0],
        // One colour: it, and a lighter one above it.
        1 => vec![colors[0], blend(colors[0], [255, 255, 255], 0.55)],
        n => colors[..n.min(CUSTOM_MAX)].to_vec(),
    };
    let first = colors[0];
    // Where each colour sits: four land on the marks, fewer spread between
    // the first mark and the last.
    let knots: Vec<f32> = match colors.len() {
        4 => MARKS.to_vec(),
        3 => vec![MARKS[0], 0.75, MARKS[3]],
        _ => vec![MARKS[0], MARKS[3]],
    };
    let (dark, dim) = (blend([0, 0, 0], first, 0.07), blend([0, 0, 0], first, 0.34));
    let at = |t: f32| -> [u8; 3] {
        if t <= 0.25 {
            return blend(dark, dim, t / 0.25);
        }
        if t <= knots[0] {
            return blend(dim, first, (t - 0.25) / (knots[0] - 0.25));
        }
        let i = knots
            .windows(2)
            .position(|w| t <= w[1])
            .unwrap_or(knots.len() - 2);
        blend(
            colors[i],
            colors[i + 1],
            (t - knots[i]) / (knots[i + 1] - knots[i]),
        )
    };
    let mut stops = [(0.0, 0, 0, 0); 6];
    for (stop, t) in stops
        .iter_mut()
        .zip([0.0, 0.25, MARKS[0], MARKS[1], MARKS[2], MARKS[3]])
    {
        let c = at(t);
        *stop = (t, c[0], c[1], c[2]);
    }
    Palette {
        name: CUSTOM,
        stops,
    }
}

impl Palette {
    /// The four colours of the logo's bars, quiet to loud.
    pub fn marks(&self) -> [[u8; 3]; 4] {
        MARKS.map(|t| self.rgb(t))
    }

    /// The colour buttons, switches and selections take on: a custom
    /// palette's first colour, a built-in one's middle (brighter on a dark
    /// window, where the deeper shades would sink in).
    pub fn accent(&self, dark: bool) -> [u8; 3] {
        if self.name == CUSTOM {
            return [self.stops[2].1, self.stops[2].2, self.stops[2].3];
        }
        self.rgb(if dark { 0.72 } else { 0.62 })
    }
}

/// "#ff4f8b" or "ff4f8b" (or the short "#f48"), any case.
pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    let digits: Vec<u8> = h
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()?;
    match digits.len() {
        6 => Some([
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
        ]),
        3 => Some([digits[0] * 17, digits[1] * 17, digits[2] * 17]),
        _ => None,
    }
}

/// "#ff4f8b".
pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Relative luminance per WCAG 2, 0.0 (black) to 1.0 (white).
pub fn luminance(c: [u8; 3]) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG contrast ratio between two colours, 1.0 to 21.0.
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Text on a `fill`: black or white, whichever reads better. One of the two
/// always reaches 4.5:1, whatever the fill.
pub fn text_on(fill: [u8; 3]) -> [u8; 3] {
    const WHITE: [u8; 3] = [255, 255, 255];
    const BLACK: [u8; 3] = [0, 0, 0];
    if contrast(fill, WHITE) >= contrast(fill, BLACK) {
        WHITE
    } else {
        BLACK
    }
}

/// Hue (0..360), saturation and value (0..1) to RGB.
pub fn from_hsv(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r, g, b].map(|u| ((u + m) * 255.0).round() as u8)
}

/// RGB to hue (0..360), saturation and value (0..1). A grey has hue 0.
pub fn to_hsv(c: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = c.map(|u| u as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

fn blend(a: [u8; 3], b: [u8; 3], f: f32) -> [u8; 3] {
    [
        lerp(a[0], b[0], f),
        lerp(a[1], b[1], f),
        lerp(a[2], b[2], f),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_palettes_have_their_own_names_and_rise_from_silence() {
        let mut names: Vec<&str> = PALETTES.iter().map(|p| p.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), PALETTES.len());
        assert!(!names.contains(&CUSTOM));
        for p in &PALETTES {
            assert!(
                luminance(p.rgb(0.0)) < 0.02,
                "{} should start near black",
                p.name
            );
            assert!(
                p.stops.windows(2).all(|w| w[0].0 < w[1].0),
                "{} stops in order",
                p.name
            );
        }
    }

    #[test]
    fn a_custom_palette_shows_its_own_colours() {
        let four: Vec<String> = CUSTOM_START.iter().map(|s| s.to_string()).collect();
        let p = resolve(CUSTOM, &four);
        assert_eq!(p.name, CUSTOM);
        assert_eq!(p.marks().map(hex), CUSTOM_START.map(String::from));
        assert_eq!(hex(p.accent(true)), "#ff4f8b");
        assert!(luminance(p.rgb(0.0)) < 0.02);
        // Two colours: the first and the last bar are exactly them.
        let p = resolve(CUSTOM, &["#112233".into(), "#ddeeff".into()]);
        assert_eq!(hex(p.marks()[0]), "#112233");
        assert_eq!(hex(p.marks()[3]), "#ddeeff");
        // Nothing readable: the default palette, as an unknown name gets.
        assert_eq!(resolve(CUSTOM, &["nope".into()]), PALETTES[0]);
        assert_eq!(resolve("ice", &four).name, "ice");
    }

    #[test]
    fn hex_and_hsv_round_trip() {
        assert_eq!(parse_hex("#FF4f8b"), Some([0xff, 0x4f, 0x8b]));
        assert_eq!(parse_hex("f48"), Some([0xff, 0x44, 0x88]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#gg0000"), None);
        for c in [
            [0xff, 0x4f, 0x8b],
            [0, 0, 0],
            [255, 255, 255],
            [0x3d, 0xdc, 0x84],
            [12, 200, 77],
        ] {
            let (h, s, v) = to_hsv(c);
            let back = from_hsv(h, s, v);
            assert!(
                back.iter()
                    .zip(c)
                    .all(|(a, b)| (*a as i32 - b as i32).abs() <= 1),
                "{c:?} came back {back:?}"
            );
        }
    }

    #[test]
    fn text_on_any_fill_reads() {
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(17) {
                for b in (0..=255).step_by(17) {
                    let fill = [r as u8, g as u8, b as u8];
                    assert!(contrast(fill, text_on(fill)) >= 4.5, "{fill:?}");
                }
            }
        }
        assert_eq!(text_on([0xff, 0xd2, 0x3f]), [0, 0, 0]);
        assert_eq!(text_on([0x2a, 0x22, 0x44]), [255, 255, 255]);
    }
}
