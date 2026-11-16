//! Colour palettes, shared by every front-end. Plain RGB: the terminal turns
//! it into ratatui colours, the native app into pixels.

/// A color palette: six gradient stops from silence (0.0) to loud (1.0).
pub struct Palette {
    pub name: &'static str,
    pub stops: [(f32, u8, u8, u8); 6],
}

pub const PALETTES: [Palette; 5] = [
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
                return [lerp(prev.1, stop.1, f), lerp(prev.2, stop.2, f), lerp(prev.3, stop.3, f)];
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
