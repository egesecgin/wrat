//! `wrat app install|uninstall` — wraps wrat in a real macOS `.app` bundle so
//! it's Spotlight-searchable and double-clickable, as a second entry point
//! alongside the global hotkey. Opening the app runs a plain `wrat` session
//! (no `--hotkey`, no daemon toggle handshake) in the same terminal/window
//! spot the hotkey path uses — from there `s` (settings) and `h` (history)
//! are one keypress away.
//!
//! No compiled stub, no code signing, no dependency: the bundle's
//! "executable" is a shebang shell script (the kernel honors `#!` on exec
//! regardless of whether LaunchServices or a shell invoked it), and the icon
//! is rasterized by hand into a BMP (a format simple enough to emit by hand,
//! no image crate needed) and handed to the `sips`/`iconutil` tools every
//! Mac already has to produce a proper multi-resolution .icns.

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
        "installed {} — press Cmd+Space and type \"wrat\" to find it",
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
    let bmp = tmp.join("icon.bmp");
    render_icon_bmp(&bmp)?;

    let png = tmp.join("icon.png");
    run("sips", &["-s", "format", "png", path_str(&bmp), "--out", path_str(&png)])?;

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

/// Blocky pixel-art icon: the WRAT grid on a dark rounded-feel backdrop
/// (macOS applies its own corner mask), fixed gradient since app icons don't
/// get to be different every launch the way the in-app logo does.
fn render_icon_bmp(path: &Path) -> Result<(), String> {
    const SIZE: usize = 1024;
    const BG: (u8, u8, u8) = (0x12, 0x10, 0x1c);
    const FROM: (u8, u8, u8) = (0xff, 0x5a, 0xa0); // hot pink
    const TO: (u8, u8, u8) = (0xff, 0xc8, 0x5a); // warm amber

    let mut pixels = vec![BG; SIZE * SIZE];
    let cell = (SIZE * 2 / 3) / branding::LOGO_COLS;
    let logo_w = cell * branding::LOGO_COLS;
    let logo_h = cell * branding::LOGO_ROWS;
    let x0 = (SIZE - logo_w) / 2;
    let y0 = (SIZE - logo_h) / 2;

    for (row, line) in branding::LOGO_GRID.iter().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            if ch == '.' {
                continue;
            }
            let t = col as f32 / branding::LOGO_COLS as f32;
            let color = (
                lerp(FROM.0, TO.0, t),
                lerp(FROM.1, TO.1, t),
                lerp(FROM.2, TO.2, t),
            );
            let px0 = x0 + col * cell;
            let py0 = y0 + row * cell;
            for y in py0..py0 + cell {
                for x in px0..px0 + cell {
                    pixels[y * SIZE + x] = color;
                }
            }
        }
    }
    write_bmp(path, SIZE, SIZE, &pixels)
}

fn lerp(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)) as u8
}

/// Hand-rolled 24-bit BMP writer: header + bottom-up BGR rows, padded to a
/// multiple of 4 bytes per row. Simple enough to not need an image crate for
/// a one-shot icon render.
fn write_bmp(path: &Path, w: usize, h: usize, pixels: &[(u8, u8, u8)]) -> Result<(), String> {
    let row_size = w * 3;
    let row_padded = row_size.div_ceil(4) * 4;
    let data_size = row_padded * h;
    let file_size = 54 + data_size;

    let mut buf = Vec::with_capacity(file_size);
    buf.extend_from_slice(b"BM");
    buf.extend_from_slice(&(file_size as u32).to_le_bytes());
    buf.extend_from_slice(&[0, 0, 0, 0]);
    buf.extend_from_slice(&54u32.to_le_bytes());
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&(w as i32).to_le_bytes());
    buf.extend_from_slice(&(h as i32).to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&24u16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&(data_size as u32).to_le_bytes());
    buf.extend_from_slice(&2835i32.to_le_bytes());
    buf.extend_from_slice(&2835i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    for y in (0..h).rev() {
        let mut written = 0;
        for x in 0..w {
            let (r, g, b) = pixels[y * w + x];
            buf.push(b);
            buf.push(g);
            buf.push(r);
            written += 3;
        }
        while written < row_padded {
            buf.push(0);
            written += 1;
        }
    }
    std::fs::write(path, buf).map_err(|e| format!("could not write bmp: {e}"))
}
