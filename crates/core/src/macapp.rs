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
    Ok(dirs::home_dir()
        .ok_or("no home directory")?
        .join("Applications"))
}

/// A launcher from before the rename, still sitting at `Wrat.app`. Only ever
/// true for a bundle this module wrote, never for the native app.
fn old_launcher() -> Option<PathBuf> {
    let path = apps_dir().ok()?.join("Wrat.app");
    let plist = std::fs::read_to_string(path.join("Contents/Info.plist")).ok()?;
    plist
        .contains(&format!("<string>{BUNDLE_ID}</string>"))
        .then_some(path)
}

pub fn install() -> Result<String, String> {
    if let Some(old) = old_launcher() {
        let _ = std::fs::remove_dir_all(old);
    }
    let bundle = bundle_path()?;
    let contents = bundle.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources = contents.join("Resources");
    std::fs::create_dir_all(&macos_dir)
        .map_err(|e| format!("could not create {macos_dir:?}: {e}"))?;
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
    run(
        "iconutil",
        &["-c", "icns", path_str(&iconset), "-o", path_str(out_icns)],
    )?;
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
        Err(format!(
            "{bin} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Files the system hands the app: dropped on its icon in the Dock or the
/// Finder, or opened with it ("Open With"). AppKit delivers them as an "open
/// documents" Apple event; winit answers none, so this takes the event over.
pub mod open_files {
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, NSObject, Sel};
    use objc2::{class, msg_send, sel, ClassType};
    use objc2_foundation::NSString;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    /// `'aevt'` / `'odoc'`: kCoreEventClass, kAEOpenDocuments.
    const CORE: u32 = u32::from_be_bytes(*b"aevt");
    const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
    /// `'----'`: keyDirectObject, the list of files.
    const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

    type Hook = Box<dyn Fn(Vec<PathBuf>) + Send + Sync>;
    static HOOK: OnceLock<Hook> = OnceLock::new();

    /// The files an "open documents" event names.
    pub fn files_of(event: &AnyObject) -> Vec<PathBuf> {
        // SAFETY: `event` is an NSAppleEventDescriptor; every message is
        // nil-safe and returns autoreleased objects, released with the pool.
        autoreleasepool(|_| unsafe {
            let list: *mut AnyObject = msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT];
            let Some(list) = list.as_ref() else {
                return Vec::new();
            };
            let n: isize = msg_send![list, numberOfItems];
            let items: Vec<&AnyObject> = if n >= 1 {
                (1..=n)
                    .filter_map(|i| {
                        let item: *mut AnyObject = msg_send![list, descriptorAtIndex: i];
                        item.as_ref()
                    })
                    .collect()
            } else {
                vec![list]
            };
            items
                .into_iter()
                .filter_map(|item| {
                    let url: *mut AnyObject = msg_send![item, fileURLValue];
                    let path: *mut NSString = msg_send![url.as_ref()?, path];
                    Some(PathBuf::from(path.as_ref()?.to_string()))
                })
                .collect()
        })
    }

    extern "C" fn handle(_: &AnyObject, _: Sel, event: *mut AnyObject, _reply: *mut AnyObject) {
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: AppKit passes the event, or nil.
            let files = unsafe { event.as_ref() }.map(files_of).unwrap_or_default();
            if let (Some(hook), false) = (HOOK.get(), files.is_empty()) {
                hook(files);
            }
        }));
        if caught.is_err() {
            eprintln!("wrat: the open-files handler panicked");
        }
    }

    /// Our handler object, made once and kept for the process (the event
    /// manager does not retain it).
    fn handler() -> Option<*mut AnyObject> {
        static MADE: OnceLock<usize> = OnceLock::new();
        let made = *MADE.get_or_init(|| {
            const NAME: &std::ffi::CStr = c"WratOpenFilesHandler";
            let class = AnyClass::get(NAME).or_else(|| {
                let mut builder = ClassBuilder::new(NAME, NSObject::class())?;
                // SAFETY: matches `handleOpenDocuments:withReplyEvent:` (two objects, void).
                unsafe {
                    builder.add_method(
                        sel!(handleOpenDocuments:withReplyEvent:),
                        handle as extern "C" fn(_, _, _, _),
                    )
                };
                Some(builder.register())
            });
            let Some(class) = class else { return 0 };
            // SAFETY: `new` on an NSObject subclass; the +1 reference is kept.
            let made: *mut AnyObject = unsafe { msg_send![class, new] };
            made as usize
        });
        (made != 0).then_some(made as *mut AnyObject)
    }

    /// From now on, files the system asks this app to open go to `hook`.
    /// Call on the main thread once the app is running (AppKit installs its
    /// own handler while it starts, and the last one installed wins). False
    /// when it could not be installed, or was already.
    pub fn listen(hook: impl Fn(Vec<PathBuf>) + Send + Sync + 'static) -> bool {
        if HOOK.set(Box::new(hook)).is_err() {
            return false;
        }
        let Some(handler) = handler() else {
            return false;
        };
        // SAFETY: Foundation calls, with the handler alive for the process.
        autoreleasepool(|_| unsafe {
            let manager: *mut AnyObject =
                msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
            let Some(manager) = manager.as_ref() else {
                return false;
            };
            let _: () = msg_send![manager, setEventHandler: handler, andSelector: sel!(handleOpenDocuments:withReplyEvent:),
                forEventClass: CORE, andEventID: OPEN_DOCUMENTS];
            true
        })
    }

    /// An "open documents" event naming `paths`, as Finder sends one.
    #[cfg(test)]
    pub(crate) fn event_for(paths: &[PathBuf]) -> objc2::rc::Retained<AnyObject> {
        // SAFETY: class methods and setters on NSAppleEventDescriptor and NSURL.
        unsafe {
            let list: *mut AnyObject = msg_send![class!(NSAppleEventDescriptor), listDescriptor];
            for p in paths {
                let s = NSString::from_str(&p.to_string_lossy());
                let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: &*s];
                let item: *mut AnyObject =
                    msg_send![class!(NSAppleEventDescriptor), descriptorWithFileURL: url];
                let _: () = msg_send![list, insertDescriptor: item, atIndex: 0isize];
            }
            let event: *mut AnyObject = msg_send![class!(NSAppleEventDescriptor), appleEventWithEventClass: CORE, eventID: OPEN_DOCUMENTS,
                targetDescriptor: std::ptr::null_mut::<AnyObject>(), returnID: -1i16, transactionID: 0i32];
            let _: () = msg_send![event, setParamDescriptor: list, forKeyword: DIRECT_OBJECT];
            objc2::rc::Retained::retain(event).expect("an Apple event")
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn an_open_documents_event_names_its_files() {
            let paths = vec![
                PathBuf::from("/tmp/a talk.m4a"),
                PathBuf::from("/tmp/b.mp4"),
            ];
            let event = event_for(&paths);
            assert_eq!(files_of(&event), paths);
            // The handler AppKit calls hands them on.
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let into = seen.clone();
            let _ = HOOK.set(Box::new(move |files| into.lock().unwrap().extend(files)));
            handle(
                &event,
                sel!(handleOpenDocuments:withReplyEvent:),
                objc2::rc::Retained::as_ptr(&event) as *mut _,
                std::ptr::null_mut(),
            );
            assert_eq!(*seen.lock().unwrap(), paths);
        }
    }
}
