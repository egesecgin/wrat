//! The app icon, drawn from geometry so every size is sharp, and the tiny PNG
//! writer that gets it to disk (stored deflate blocks: a CRC and an Adler sum,
//! no image crate). The macOS bundle, the Linux launcher and the Windows
//! shortcut all use the same artwork.

use std::path::Path;

const ICON: usize = 1024;

type Rgba = [u8; 4];
type Rgb = (u8, u8, u8);

/// Signal yellow and near-black: flat, no gradients, nothing to squint at, and
/// it stands out in a Dock full of blue and grey.
const FIELD: Rgb = (0xff, 0xc4, 0x00);
const INK: Rgb = (0x12, 0x10, 0x0c);

fn in_poly(pts: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn in_rect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
    x >= x0 && x <= x1 && y >= y0 && y <= y1
}

/// Heavy block capitals in a unit square. Drawn as shapes, not a font, so they
/// are exactly this heavy at every size and need no font on the machine.
fn in_letter(c: char, x: f32, y: f32) -> bool {
    match c {
        'W' => {
            let (w, b) = (0.25, 0.235);
            in_poly(
                &[(0.0, 0.0), (w, 0.0), (b + w / 2.0, 1.0), (b - w / 2.0, 1.0)],
                x,
                y,
            ) || in_poly(
                &[
                    (0.5 - w / 2.0, 0.22),
                    (0.5 + w / 2.0, 0.22),
                    (b + w / 2.0, 1.0),
                    (b - w / 2.0, 1.0),
                ],
                x,
                y,
            ) || in_poly(
                &[
                    (0.5 - w / 2.0, 0.22),
                    (0.5 + w / 2.0, 0.22),
                    (1.0 - b + w / 2.0, 1.0),
                    (1.0 - b - w / 2.0, 1.0),
                ],
                x,
                y,
            ) || in_poly(
                &[
                    (1.0 - w, 0.0),
                    (1.0, 0.0),
                    (1.0 - b + w / 2.0, 1.0),
                    (1.0 - b - w / 2.0, 1.0),
                ],
                x,
                y,
            )
        }
        'R' => {
            let bowl = in_rect(x, y, 0.0, 0.0, 0.7, 0.66) || {
                // The bowl's right side is a half circle.
                let (dx, dy) = (x - 0.67, y - 0.33);
                dx > 0.0 && dx * dx + dy * dy <= 0.33 * 0.33
            };
            let counter = in_rect(x, y, 0.3, 0.23, 0.66, 0.43) || {
                let (dx, dy) = (x - 0.66, y - 0.33);
                dx > 0.0 && dx * dx + dy * dy <= 0.1 * 0.1
            };
            in_rect(x, y, 0.0, 0.0, 0.3, 1.0)
                || (bowl && !counter)
                || in_poly(&[(0.36, 0.6), (0.68, 0.6), (1.0, 1.0), (0.66, 1.0)], x, y)
        }
        'A' => {
            let outer = [
                (0.335, 0.0),
                (0.665, 0.0),
                (1.0, 1.0),
                (0.69, 1.0),
                (0.625, 0.8),
                (0.375, 0.8),
                (0.31, 1.0),
                (0.0, 1.0),
            ];
            in_poly(&outer, x, y) && !in_poly(&[(0.5, 0.27), (0.565, 0.56), (0.435, 0.56)], x, y)
        }
        'T' => in_rect(x, y, 0.0, 0.0, 1.0, 0.27) || in_rect(x, y, 0.35, 0.0, 0.65, 1.0),
        _ => false,
    }
}

/// Bar heights of the sound wave, hand-placed like a spoken phrase.
const WAVE: [f32; 17] = [
    0.2, 0.42, 0.7, 0.34, 0.55, 0.95, 0.5, 1.0, 0.62, 0.85, 0.4, 0.72, 0.48, 0.6, 0.3, 0.42, 0.2,
];

/// The app icon: WRAT stacked in two rows so the letters can fill the whole
/// shape, with a sound wave in the band between them.
///
/// Made for the Mac first, per Apple's icon template: a 1024 canvas with an 824
/// rounded square centred on it (100 px gutter, continuous corners, here a
/// superellipse), transparent outside, and the template's soft shadow underneath.
/// macOS doesn't mask .icns artwork, so the shape has to be in the art.
///
/// Rendered from geometry at every size rather than downscaled, so edges stay
/// crisp. Very small sizes drop the wave and the shadow and lose some gutter,
/// the way Apple's own icons simplify: at 16 px, four legible letters are the
/// whole job.
pub fn render(size: usize) -> Vec<Rgba> {
    let small = size <= 48;
    // Everything below is laid out on the 1024 grid and scaled.
    let k = ICON as f32 / size as f32;
    let (inset, wave_on, shadow_on) = if small {
        (40.0, false, false)
    } else {
        (100.0, true, true)
    };
    let body = ICON as f32 - 2.0 * inset;
    let mid = ICON as f32 / 2.0;
    let shape = |x: f32, y: f32| {
        let u = ((x - mid) / (body / 2.0)).abs();
        let v = ((y - mid) / (body / 2.0)).abs();
        u.powi(5) + v.powi(5)
    };

    // Letter boxes: overfilled on purpose, right up to the edge of the shape.
    let pad = if small { 36.0 } else { 44.0 };
    let band = if wave_on { 150.0 } else { 40.0 };
    let gutter = if small { 40.0 } else { 26.0 };
    let (cell_w, cell_h) = (
        (body - 2.0 * pad - gutter) / 2.0,
        (body - 2.0 * pad - band) / 2.0,
    );
    let (x0, y0) = (inset + pad, inset + pad);
    let boxes = [
        ('W', x0, y0),
        ('R', x0 + cell_w + gutter, y0),
        ('A', x0, y0 + cell_h + band),
        ('T', x0 + cell_w + gutter, y0 + cell_h + band),
    ];
    let lettered = |x: f32, y: f32| {
        boxes.iter().any(|(c, bx, by)| {
            let (u, v) = ((x - bx) / cell_w, (y - by) / cell_h);
            (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) && in_letter(*c, u, v)
        })
    };

    // The wave: rounded bars centred in the band, edge to edge.
    let bar_w = 24.0;
    let bar_step = (body - 2.0 * pad - bar_w) / (WAVE.len() - 1) as f32;
    let reach = (band - 2.0 * 22.0) / 2.0;
    let in_wave = |x: f32, y: f32| {
        if !wave_on {
            return false;
        }
        let i = ((x - x0 - bar_w / 2.0) / bar_step).round();
        if i < 0.0 || i >= WAVE.len() as f32 {
            return false;
        }
        let cx = x0 + bar_w / 2.0 + i * bar_step;
        let dx = (x - cx).abs();
        if dx > bar_w / 2.0 {
            return false;
        }
        let half = WAVE[i as usize] * reach;
        let over = ((y - mid).abs() - (half - bar_w / 2.0).max(0.0)).max(0.0);
        dx * dx + over * over <= bar_w * bar_w / 4.0
    };

    let samples = if size >= 512 { 3 } else { 4 };
    let mut px = vec![[0u8, 0, 0, 0]; size * size];
    for py in 0..size {
        for qx in 0..size {
            let (mut body_hits, mut ink_hits) = (0u32, 0u32);
            for sy in 0..samples {
                for sx in 0..samples {
                    let x = (qx as f32 + (sx as f32 + 0.5) / samples as f32) * k;
                    let y = (py as f32 + (sy as f32 + 0.5) / samples as f32) * k;
                    if shape(x, y) > 1.0 {
                        continue;
                    }
                    body_hits += 1;
                    if lettered(x, y) || in_wave(x, y) {
                        ink_hits += 1;
                    }
                }
            }
            let total = samples * samples;
            let (cx, cy) = ((qx as f32 + 0.5) * k, (py as f32 + 0.5) * k);
            // Apple's template shadow: 50% black, 12 down, 28 blur.
            let shade = if shadow_on {
                let d = shape(cx, cy - 12.0).powf(0.2);
                let edge = 28.0 / (body / 2.0);
                (0.5 * (1.0 - ((d - 1.0 + edge * 0.35) / edge).clamp(0.0, 1.0))).powi(2) * 2.0
            } else {
                0.0
            };
            let cover = body_hits as f32 / total as f32;
            let alpha = cover + shade * (1.0 - cover);
            if alpha <= 0.0 {
                continue;
            }
            let t = if body_hits == 0 {
                0.0
            } else {
                ink_hits as f32 / body_hits as f32
            };
            let mix = |f: u8, i: u8| (f as f32 + (i as f32 - f as f32) * t) * cover / alpha;
            px[py * size + qx] = [
                mix(FIELD.0, INK.0) as u8,
                mix(FIELD.1, INK.1) as u8,
                mix(FIELD.2, INK.2) as u8,
                (alpha * 255.0) as u8,
            ];
        }
    }
    px
}

/// Minimal PNG writer: RGBA8, one IHDR, one IDAT of *stored* (uncompressed)
/// deflate blocks, IEND. ~4 MB for a 1024 icon, which only lives in a temp
/// dir until `iconutil` compresses it into the .icns.
pub fn write_png(path: &Path, size: usize, pixels: &[Rgba]) -> Result<(), String> {
    let (w, h) = (size, size);
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = Vec::with_capacity(4 + data.len());
        body.extend_from_slice(kind);
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }

    // Raw scanlines, each prefixed with filter type 0.
    let mut raw = Vec::with_capacity(h * (1 + w * 4));
    for y in 0..h {
        raw.push(0);
        for p in &pixels[y * w..(y + 1) * w] {
            raw.extend_from_slice(p);
        }
    }
    // zlib stream: header, stored blocks of at most 65535 bytes, Adler-32.
    let mut z = vec![0x78, 0x01];
    let blocks = raw.chunks(65_535).collect::<Vec<_>>();
    for (i, block) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        let len = block.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, no interlace

    let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out).map_err(|e| format!("could not write png: {e}"))
}

#[cfg(test)]
mod tests {
    /// Corners transparent (the shape is in the art), middle opaque, valid PNG.
    /// WRAT_ICON_PREVIEW=/some/dir keeps the rendered sizes to look at.
    #[test]
    fn icon_is_well_formed_at_every_size() {
        for size in [16, 32, 64, 128, 256, 512, 1024] {
            let px = super::render(size);
            assert_eq!(px.len(), size * size);
            assert_eq!(px[0][3], 0, "{size}: corner should be transparent");
            assert_eq!(
                px[size * size / 2 + size / 2][3],
                255,
                "{size}: middle should be opaque"
            );
            let out = std::env::temp_dir().join(format!("wrat-icon-test-{size}.png"));
            super::write_png(&out, size, &px).unwrap();
            let bytes = std::fs::read(&out).unwrap();
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
            if let Ok(dir) = std::env::var("WRAT_ICON_PREVIEW") {
                std::fs::copy(&out, format!("{dir}/icon-{size}.png")).unwrap();
            }
            let _ = std::fs::remove_file(out);
        }
    }
}
