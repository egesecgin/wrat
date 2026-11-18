//! The app icon, drawn from geometry at whatever size is asked for: five
//! bars of a voice, warm on a dark rounded square. No image file ships; this
//! is the icon.

/// Bar heights, left to right, as a share of the tallest. The same shape as
/// the mark in the window and the menu bar.
pub const BARS: [f32; 5] = [0.38, 0.68, 1.0, 0.6, 0.32];

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn hex(c: u32) -> [f32; 3] {
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// Distance to a superellipse (the "squircle" every Mac icon sits on),
/// negative inside. Not exact, close enough to antialias with.
fn squircle(x: f32, y: f32, half: f32) -> f32 {
    let n = 5.0;
    (x.abs().powf(n) + y.abs().powf(n)).powf(1.0 / n) - half
}

/// Distance to a bar with fully rounded ends.
fn pill(x: f32, y: f32, half_w: f32, half_h: f32) -> f32 {
    let dy = (y.abs() - (half_h - half_w)).max(0.0);
    (x * x + dy * dy).sqrt() - half_w
}

/// `size` x `size` straight-alpha RGBA.
pub fn render(size: usize) -> Vec<[u8; 4]> {
    let n = size as f32;
    let c = n / 2.0;
    let half = n * 0.402;
    let bar_w = n * 0.078;
    let pitch = bar_w + n * 0.046;
    let tallest = n * 0.46;
    let left = c - pitch * 2.0;
    // Purple through coral to cream: the warm end of the magma palette.
    let tones = [hex(0xa8327d), hex(0xd8456c), hex(0xf8765c), hex(0xfeb078), hex(0xfde3a8)];
    let (top, bottom) = (hex(0x2a2244), hex(0x0d0a17));
    let mut out = Vec::with_capacity(size * size);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5 - c, py as f32 + 0.5 - c);
            // A soft shadow under the tile, then the tile.
            let shade = squircle(x, y - n * 0.014, half);
            let mut rgb = [0.0f32; 3];
            let mut a = 0.30 * (1.0 - (shade / (n * 0.035)).clamp(0.0, 1.0)).powi(2);
            let d = squircle(x, y, half);
            let inside = (0.5 - d).clamp(0.0, 1.0);
            if inside > 0.0 {
                let v = (y + half) / (2.0 * half);
                let mut tile = mix(top, bottom, v.clamp(0.0, 1.0));
                // A warm glow rising from behind the bars.
                let glow = (-((x * x) / (n * n * 0.07) + ((y - n * 0.06) * (y - n * 0.06)) / (n * n * 0.035))).exp();
                tile = mix(tile, hex(0xb0306f), glow * 0.42);
                // A lit top edge, the way a physical tile catches light.
                let rim = (1.0 - (-d / (n * 0.006)).clamp(0.0, 1.0)) * (1.0 - v).clamp(0.0, 1.0);
                tile = mix(tile, [1.0, 1.0, 1.0], rim * 0.22);
                for (i, share) in BARS.iter().enumerate() {
                    let bx = left + i as f32 * pitch;
                    let bd = pill(x + c - bx, y, bar_w / 2.0, tallest * share / 2.0);
                    let halo = (-(bd.max(0.0) / (n * 0.03))).exp() * 0.2;
                    tile = mix(tile, tones[i], halo);
                    let cover = (0.5 - bd).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        // Brighter toward the top of each bar.
                        let lift = 1.0 - ((y / (tallest * share / 2.0)) * 0.5 + 0.5).clamp(0.0, 1.0);
                        tile = mix(tile, mix(tones[i], [1.0, 1.0, 1.0], lift * 0.18), cover);
                    }
                }
                rgb = mix(rgb, tile, inside);
                a = inside + a * (1.0 - inside);
            }
            out.push([
                (rgb[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                (rgb[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                (rgb[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            ]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn the_icon_is_a_tile_with_bars_at_every_size() {
        for size in [16usize, 32, 128, 512] {
            let px = render(size);
            assert_eq!(px.len(), size * size);
            // Corners are clear, the centre is the bright middle bar.
            assert_eq!(px[0][3], 0, "{size}: the corner should be transparent");
            let mid = px[size / 2 * size + size / 2];
            assert_eq!(mid[3], 255);
            assert!(mid[0] > 200 && mid[2] < 160, "{size}: the centre should be warm, got {mid:?}");
        }
    }
}
