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

use std::path::{Path, PathBuf};

const BUNDLE_ID: &str = "dev.wrat.app";

/// The terminal launcher has its own name. It used to be `Wrat.app`, which is
/// what the native app is called: `wrat app install` would have replaced one
/// with the other.
fn bundle_path() -> Result<PathBuf, String> {
    Ok(apps_dir()?.join("Wrat Terminal.app"))
}

fn apps_dir() -> Result<PathBuf, String> {
    Ok(dirs::home_dir().ok_or("no home directory")?.join("Applications"))
}

/// A launcher from before the rename, still sitting at `Wrat.app`. Only ever
/// true for a bundle this module wrote, never for the native app.
fn old_launcher() -> Option<PathBuf> {
    let path = apps_dir().ok()?.join("Wrat.app");
    let plist = std::fs::read_to_string(path.join("Contents/Info.plist")).ok()?;
    plist.contains(&format!("<string>{BUNDLE_ID}</string>")).then_some(path)
}

pub fn install() -> Result<String, String> {
    if let Some(old) = old_launcher() {
        let _ = std::fs::remove_dir_all(old);
    }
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
    <key>CFBundleName</key><string>Wrat Terminal</string>
    <key>CFBundleDisplayName</key><string>Wrat Terminal</string>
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
    if let Some(old) = old_launcher() {
        let _ = std::fs::remove_dir_all(old);
    }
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

pub fn write_icon(out_icns: &Path) -> Result<(), String> {
    write_icns(out_icns, &|size| crate::icon::render(size))
}

/// Build an .icns from any square RGBA renderer, at every size macOS wants.
pub fn write_icns(out_icns: &Path, render: &dyn Fn(usize) -> Vec<[u8; 4]>) -> Result<(), String> {
    let tmp = std::env::temp_dir().join(format!("wrat-icon-{}", std::process::id()));
    let iconset = tmp.join("AppIcon.iconset");
    std::fs::create_dir_all(&iconset).map_err(|e| e.to_string())?;
    // Apple's required iconset naming: base size + "@2x" for the next size up.
    const SIZES: [(usize, &str); 10] = [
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
        crate::icon::write_png(&iconset.join(format!("{name}.png")), size, &render(size))?;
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
