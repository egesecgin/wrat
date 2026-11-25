//! The app icon, drawn from geometry so every size is sharp, and the tiny PNG
//! writer that gets it to disk (stored deflate blocks: a CRC and an Adler sum,
//! no image crate). The macOS bundle, the Linux launcher and the Windows
//! shortcut all use the same artwork.

use std::path::Path;

type Rgba = [u8; 4];

/// Bar heights, left to right, as a share of the tallest: the same shape as
/// `assets/brand/icon.svg` and the native app's icon.
const BARS: [f32; 4] = [320.0 / 576.0, 1.0, 448.0 / 576.0, 256.0 / 576.0];

/// Pink, amber, green, blue.
const COLORS: [[u8; 3]; 4] = [
    [0xff, 0x4f, 0x8b],
    [0xff, 0xb0, 0x2e],
    [0x3d, 0xdc, 0x84],
    [0x4d, 0x9d, 0xff],
];

/// The near-black tile behind the bars.
const FIELD: [u8; 3] = [0x14, 0x12, 0x1a];

/// Distance to a superellipse (the rounded square every Mac icon sits on),
/// negative inside. Not exact, close enough to antialias with.
fn squircle(x: f32, y: f32, half: f32) -> f32 {
    (x.abs().powi(5) + y.abs().powi(5)).powf(0.2) - half
}

/// Distance to a bar with fully rounded ends.
fn pill(x: f32, y: f32, half_w: f32, half_h: f32) -> f32 {
    let dy = (y.abs() - (half_h - half_w)).max(0.0);
    (x * x + dy * dy).sqrt() - half_w
}

/// The app icon: four thick rounded bars of a voice, each its own colour, on
/// a near-black rounded square.
///
/// Laid out on Apple's template: a 1024 canvas with an 824 superellipse tile
/// centred on it, transparent outside, a soft shadow underneath (macOS doesn't
/// mask .icns artwork, so the shape has to be in the art). Bars are 128 wide
/// and 64 apart, the tallest 576. Rendered from geometry at every size rather
/// than downscaled, so edges stay crisp.
pub fn render(size: usize) -> Vec<Rgba> {
    let n = size as f32;
    let u = n / 1024.0;
    let c = n / 2.0;
    let half = 412.0 * u;
    let (bar_w, pitch, tallest) = (128.0 * u, 192.0 * u, 576.0 * u);
    let left = 160.0 * u + bar_w / 2.0;
    let unit = |v: [u8; 3]| v.map(|x| x as f32 / 255.0);
    let tones = COLORS.map(unit);
    let mut out = Vec::with_capacity(size * size);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5 - c, py as f32 + 0.5 - c);
            let shade = squircle(x, y - n * 0.012, half);
            let mut rgb = [0.0f32; 3];
            let mut a = 0.28 * (1.0 - (shade / (n * 0.03)).clamp(0.0, 1.0)).powi(2);
            let inside = (0.5 - squircle(x, y, half)).clamp(0.0, 1.0);
            if inside > 0.0 {
                let mut tile = unit(FIELD);
                for (i, share) in BARS.iter().enumerate() {
                    let bx = left + i as f32 * pitch;
                    let cover = (0.5 - pill(x + c - bx, y, bar_w / 2.0, tallest * share / 2.0))
                        .clamp(0.0, 1.0);
                    for (t, v) in tile.iter_mut().zip(tones[i]) {
                        *t += (v - *t) * cover;
                    }
                }
                rgb = tile;
                a = inside + a * (1.0 - inside);
            }
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.push([byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), byte(a)]);
        }
    }
    out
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
    /// Corners transparent (the shape is in the art), middle opaque, the tall
    /// second bar amber, valid PNG.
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
            let amber = px[size * size / 2 + size * 416 / 1024];
            assert!(
                amber[0] > 230 && amber[1] > 140 && amber[2] < 90,
                "{size}: the tall bar should be amber, got {amber:?}"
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
