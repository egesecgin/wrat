//! `wrat app install|uninstall`, wraps wrat in a real macOS `.app` bundle so
//! it's Spotlight-searchable and double-clickable, as a second entry point
//! alongside the global hotkey. Opening the app runs a plain `wrat` session
//! (no `--hotkey`, no daemon toggle handshake) in the same terminal/window
//! spot the hotkey path uses, from there `s` (settings) and `h` (history)
//! are one keypress away.
//!
//! No compiled stub, no code signing, no dependency: the bundle's
//! "executable" is a shebang shell script (the kernel honors `#!` on exec
//! regardless of whether LaunchServices or a shell invoked it), and the icon
//! is rasterized by hand into a PNG (stored deflate blocks, so the encoder is
//! a CRC and an Adler sum, no image crate) and handed to the `sips`/`iconutil`
//! tools every Mac already has to produce a proper multi-resolution .icns.

use crate::branding;
use std::path::{Path, PathBuf};

const BUNDLE_ID: &str = "dev.wrat.app";

fn bundle_path() -> Result<PathBuf, String> {
    Ok(dirs::home_dir()
        .ok_or("no home directory")?
        .join("Applications")
        .join("Wrat.app"))
}

pub fn install() -> Result<String, String> {
    let bundle = bundle_path()?;
    let contents = bundle.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources = contents.join("Resources");
    std::fs::create_dir_all(&macos_dir).map_err(|e| format!("could not create {macos_dir:?}: {e}"))?;
    std::fs::create_dir_all(&resources)
        .map_err(|e| format!("could not create {resources:?}: {e}"))?;

    write_icon(&resources.join("AppIcon.icns"))?;

    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Wrat</string>
    <key>CFBundleDisplayName</key><string>Wrat</string>
    <key>CFBundleIdentifier</key><string>{BUNDLE_ID}</string>
    <key>CFBundleVersion</key><string>{ver}</string>
    <key>CFBundleShortVersionString</key><string>{ver}</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleExecutable</key><string>wrat-launcher</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#,
        ver = env!("CARGO_PKG_VERSION")
    );
    std::fs::write(contents.join("Info.plist"), plist)
        .map_err(|e| format!("could not write Info.plist: {e}"))?;

    let cmd = crate::onboard::launch_command_plain();
    let launcher = macos_dir.join("wrat-launcher");
    std::fs::write(&launcher, format!("#!/bin/sh\nexec {cmd}\n"))
        .map_err(|e| format!("could not write launcher: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("could not chmod launcher: {e}"))?;
    }

    // Make Spotlight/Finder see it right away instead of waiting for the
    // next periodic Launch Services scan.
    let lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    let _ = std::process::Command::new(lsregister)
        .args(["-f", &bundle.display().to_string()])
        .status();

    Ok(format!(
        "installed {}, press Cmd+Space and type \"wrat\" to find it",
        bundle.display()
    ))
}

pub fn uninstall() -> Result<String, String> {
    let bundle = bundle_path()?;
    if !bundle.exists() {
        return Ok("not installed".into());
    }
    let lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    let _ = std::process::Command::new(lsregister)
        .args(["-u", "-f", &bundle.display().to_string()])
        .status();
    std::fs::remove_dir_all(&bundle).map_err(|e| format!("could not remove {bundle:?}: {e}"))?;
    Ok(format!("removed {}", bundle.display()))
}

// ── icon: rasterize the shared pixel logo, convert via macOS's own tools ───

fn write_icon(out_icns: &Path) -> Result<(), String> {
    let tmp = std::env::temp_dir().join(format!("wrat-icon-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let png = tmp.join("icon.png");
    write_png(&png, ICON, ICON, &render_icon())?;

    let iconset = tmp.join("AppIcon.iconset");
    std::fs::create_dir_all(&iconset).map_err(|e| e.to_string())?;
    // Apple's required iconset naming: base size + "@2x" for the next size up.
    const SIZES: [(u32, &str); 10] = [
        (16, "icon_16x16"),
        (32, "icon_16x16@2x"),
        (32, "icon_32x32"),
        (64, "icon_32x32@2x"),
        (128, "icon_128x128"),
        (256, "icon_128x128@2x"),
        (256, "icon_256x256"),
        (512, "icon_256x256@2x"),
        (512, "icon_512x512"),
        (1024, "icon_512x512@2x"),
    ];
    for (size, name) in SIZES {
        let out = iconset.join(format!("{name}.png"));
        run(
            "sips",
            &[
                "-z",
                &size.to_string(),
                &size.to_string(),
                path_str(&png),
                "--out",
                path_str(&out),
            ],
        )?;
    }
    run("iconutil", &["-c", "icns", path_str(&iconset), "-o", path_str(out_icns)])?;
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

fn path_str(p: &Path) -> &str {
    p.to_str().unwrap_or_default()
}

fn run(bin: &str, args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {bin}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{bin} failed: {}", String::from_utf8_lossy(&out.stderr)))
    }
}

const ICON: usize = 1024;

type Rgba = [u8; 4];

/// The app icon, drawn the way the app looks: the WRAT pixel logo with
/// bevelled pixels and a drop shadow, over a pixel LED spectrum, on a dark
/// squircle with a faint pixel grid.
///
/// Since Big Sur, macOS no longer masks app icons: the artwork has to bring
/// its own rounded shape and transparent corners (macOS 26 puts anything
/// square into a grey frame). The body follows Apple's grid, an 824 px
/// squircle centred on the 1024 canvas, approximated by a superellipse with
/// n = 5 and antialiased by supersampling just the edge pixels.
fn render_icon() -> Vec<Rgba> {
    const INSET: f32 = 100.0;
    const BODY: f32 = ICON as f32 - 2.0 * INSET;
    const TOP: (u8, u8, u8) = (0x22, 0x1a, 0x3a);
    const BOTTOM: (u8, u8, u8) = (0x0b, 0x09, 0x14);
    const FROM: (u8, u8, u8) = (0xff, 0x5a, 0xa0); // hot pink
    const TO: (u8, u8, u8) = (0xff, 0xc8, 0x5a); // warm amber

    // Superellipse value at a point: < 1 inside the body.
    let shape = |x: f32, y: f32| {
        let u = ((x - ICON as f32 / 2.0) / (BODY / 2.0)).abs();
        let v = ((y - ICON as f32 / 2.0) / (BODY / 2.0)).abs();
        u.powi(5) + v.powi(5)
    };

    let mut px: Vec<Rgba> = vec![[0, 0, 0, 0]; ICON * ICON];

    // ── body: gradient, a soft glow behind the logo, the pixel grid ────────
    for y in 0..ICON {
        for x in 0..ICON {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = shape(fx, fy);
            let coverage = if d < 0.92 {
                1.0
            } else if d > 1.08 {
                0.0
            } else {
                // 4x4 supersample only where the edge actually is.
                let mut hit = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let ox = x as f32 + (sx as f32 + 0.5) / 4.0;
                        let oy = y as f32 + (sy as f32 + 0.5) / 4.0;
                        if shape(ox, oy) <= 1.0 {
                            hit += 1;
                        }
                    }
                }
                hit as f32 / 16.0
            };
            if coverage == 0.0 {
                continue;
            }
            let t = ((fy - INSET) / BODY).clamp(0.0, 1.0);
            let mut c = [
                lerp_f(TOP.0, BOTTOM.0, t),
                lerp_f(TOP.1, BOTTOM.1, t),
                lerp_f(TOP.2, BOTTOM.2, t),
            ];
            // Warm glow centred on the logo, so the letters sit in light.
            let gx = (fx - 512.0) / 430.0;
            let gy = (fy - 400.0) / 300.0;
            let glow = (1.0 - (gx * gx + gy * gy)).max(0.0).powi(2) * 0.55;
            c[0] += (0x6a as f32 - c[0]) * glow * 0.5;
            c[1] += (0x2a as f32 - c[1]) * glow * 0.5;
            c[2] += (0x5a as f32 - c[2]) * glow * 0.5;
            // Faint 32 px pixel grid: the canvas the art is "drawn" on.
            if x % 32 == 0 || y % 32 == 0 {
                c = c.map(|v| v + 7.0);
            }
            // Thin lit rim along the top edge, darker along the bottom.
            if d > 0.94 {
                let rim = if fy < 512.0 { 22.0 } else { -10.0 };
                c = c.map(|v| v + rim * ((d - 0.94) / 0.06).min(1.0));
            }
            px[y * ICON + x] = [
                c[0].clamp(0.0, 255.0) as u8,
                c[1].clamp(0.0, 255.0) as u8,
                c[2].clamp(0.0, 255.0) as u8,
                (coverage * 255.0) as u8,
            ];
        }
    }

    // Paint an opaque rectangle, blended over what's there (body only).
    let fill = |px: &mut Vec<Rgba>, x0: usize, y0: usize, w: usize, h: usize, c: (u8, u8, u8), a: f32| {
        for y in y0..(y0 + h).min(ICON) {
            for x in x0..(x0 + w).min(ICON) {
                let p = &mut px[y * ICON + x];
                if p[3] == 0 {
                    continue;
                }
                p[0] = (p[0] as f32 + (c.0 as f32 - p[0] as f32) * a) as u8;
                p[1] = (p[1] as f32 + (c.1 as f32 - p[1] as f32) * a) as u8;
                p[2] = (p[2] as f32 + (c.2 as f32 - p[2] as f32) * a) as u8;
            }
        }
    };
    let shade = |c: (u8, u8, u8), k: f32| {
        let f = |v: u8| (v as f32 * k).clamp(0.0, 255.0) as u8;
        (f(c.0), f(c.1), f(c.2))
    };

    // ── the pixel spectrum under the logo ──────────────────────────────────
    // Hand-placed like pixel art, not a formula: a spoken phrase has a lumpy,
    // lopsided spectrum, and anything smooth reads as a pyramid. Each bar is a
    // stack of LED segments coloured from deep violet at the floor to cream at
    // the top, and the tallest few keep a floating peak cap like the in-app
    // bars visualizer.
    const LEVELS: [usize; 18] = [3, 5, 4, 7, 10, 8, 6, 9, 11, 8, 5, 7, 9, 6, 4, 5, 3, 2];
    const PEAKS: [usize; 18] = [0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0];
    const BAR_W: usize = 24;
    const STEP: usize = 32;
    const SEG: usize = 16;
    const FLOOR: usize = 828;
    let bars_x0 = (ICON - (LEVELS.len() * STEP - (STEP - BAR_W))) / 2;
    let heat = [
        (0x3b, 0x0f, 0x70),
        (0x8c, 0x29, 0x81),
        (0xde, 0x49, 0x68),
        (0xfe, 0x9f, 0x6d),
        (0xfc, 0xfd, 0xbf),
    ];
    let seg_color = |s: usize| {
        let k = (s as f32 / 10.0).min(1.0) * (heat.len() - 1) as f32;
        let (i, f) = (k.floor() as usize, k.fract());
        let (a, c) = (heat[i.min(heat.len() - 1)], heat[(i + 1).min(heat.len() - 1)]);
        (lerp(a.0, c.0, f), lerp(a.1, c.1, f), lerp(a.2, c.2, f))
    };
    for (b, (&segs, &peak)) in LEVELS.iter().zip(PEAKS.iter()).enumerate() {
        let x = bars_x0 + b * STEP;
        for s in 0..segs {
            let y = FLOOR - (s + 1) * (SEG + 4);
            let col = seg_color(s);
            fill(&mut px, x, y, BAR_W, SEG, col, 0.92);
            fill(&mut px, x, y, BAR_W, 3, shade(col, 1.25), 0.9);
        }
        if peak > 0 {
            let y = FLOOR - (segs + peak + 1) * (SEG + 4) + SEG / 2;
            fill(&mut px, x, y, BAR_W, SEG / 2, seg_color(10), 0.95);
        }
    }

    // ── the logo: shadow first, then bevelled pixels ───────────────────────
    let cell = 16;
    let logo_w = cell * branding::LOGO_COLS;
    let x0 = (ICON - logo_w) / 2;
    let y0 = 262;
    let lit = |row: usize, col: usize| {
        branding::LOGO_GRID
            .get(row)
            .and_then(|r| r.as_bytes().get(col))
            .map(|c| *c != b'.')
            .unwrap_or(false)
    };
    for (row, line) in branding::LOGO_GRID.iter().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            if ch != '.' {
                fill(&mut px, x0 + col * cell + 10, y0 + row * cell + 14, cell, cell, (0, 0, 0), 0.42);
            }
        }
    }
    for (row, line) in branding::LOGO_GRID.iter().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            if ch == '.' {
                continue;
            }
            let t = (col as f32 + row as f32 * 0.35) / (branding::LOGO_COLS as f32 + 5.0);
            let base = (lerp(FROM.0, TO.0, t), lerp(FROM.1, TO.1, t), lerp(FROM.2, TO.2, t));
            let (px0, py0) = (x0 + col * cell, y0 + row * cell);
            fill(&mut px, px0, py0, cell, cell, base, 1.0);
            // Bevel only on edges that face empty space, so letters read as
            // solid shapes rather than a grid of tiles.
            if !lit(row.wrapping_sub(1), col) || row == 0 {
                fill(&mut px, px0, py0, cell, 4, shade(base, 1.22), 1.0);
            }
            if !lit(row + 1, col) {
                fill(&mut px, px0, py0 + cell - 4, cell, 4, shade(base, 0.72), 1.0);
            }
            if col == 0 || !lit(row, col - 1) {
                fill(&mut px, px0, py0, 3, cell, shade(base, 1.12), 1.0);
            }
            if !lit(row, col + 1) {
                fill(&mut px, px0 + cell - 3, py0, 3, cell, shade(base, 0.8), 1.0);
            }
        }
    }
    px
}

fn lerp_f(a: u8, b: u8, t: f32) -> f32 {
    a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)
}

fn lerp(a: u8, b: u8, t: f32) -> u8 {
    lerp_f(a, b, t) as u8
}

/// Minimal PNG writer: RGBA8, one IHDR, one IDAT of *stored* (uncompressed)
/// deflate blocks, IEND. ~4 MB for a 1024 icon, which only lives in a temp
/// dir until `iconutil` compresses it into the .icns.
fn write_png(path: &Path, w: usize, h: usize, pixels: &[Rgba]) -> Result<(), String> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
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

/// Set WRAT_ICON_PREVIEW=/some/path.png when running this test to keep the
/// rendered icon and look at it.
#[cfg(test)]
mod tests {
    #[test]
    fn icon_png_is_well_formed() {
        let px = super::render_icon();
        assert_eq!(px.len(), super::ICON * super::ICON);
        // Corners are transparent (the squircle brings its own shape), the
        // middle is opaque.
        assert_eq!(px[0][3], 0);
        assert_eq!(px[super::ICON * super::ICON - 1][3], 0);
        assert_eq!(px[512 * super::ICON + 512][3], 255);
        let out = std::env::temp_dir().join("wrat-icon-test.png");
        super::write_png(&out, super::ICON, super::ICON, &px).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        if let Ok(dest) = std::env::var("WRAT_ICON_PREVIEW") {
            std::fs::copy(&out, dest).unwrap();
        }
        let _ = std::fs::remove_file(out);
    }
}
