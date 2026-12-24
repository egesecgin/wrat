//! Getting text back into the app you were dictating into.
//!
//! The hotkey daemon notes which app was in front at the moment you pressed it,
//! before wrat's window takes focus. When the transcript is ready we switch back
//! there and send the paste shortcut. Synthetic key presses need an OS grant
//! (Accessibility on macOS, a helper tool on Linux); without it the transcript
//! is still on the clipboard, so nothing is lost.

use std::process::{Command, Stdio};

fn front_file() -> std::path::PathBuf {
    crate::folders::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat")
        .join("front-app")
}

#[cfg(not(windows))]
fn stdout_of(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Daemon side: which app has focus right now? (Bundle id on macOS, window id
/// on X11 and Windows.) `lsappinfo` needs no permission, which matters from a LaunchAgent.
pub fn remember_front_app() {
    #[cfg(target_os = "macos")]
    let front = frontmost();
    #[cfg(target_os = "linux")]
    let front = stdout_of("xdotool", &["getactivewindow"]);
    #[cfg(target_os = "windows")]
    let front = crate::win::foreground();
    match front {
        Some(id) => {
            let _ = std::fs::write(front_file(), id);
        }
        None => {
            let _ = std::fs::remove_file(front_file());
        }
    }
}

/// The bundle id of the app in front right now (macOS).
#[cfg(target_os = "macos")]
pub fn frontmost() -> Option<String> {
    let asn = stdout_of("lsappinfo", &["front"])?;
    let info = stdout_of("lsappinfo", &["info", "-only", "bundleid", &asn])?;
    parse_bundle_id(&info)
}

/// Pull the id out of `"CFBundleIdentifier"="com.apple.Terminal"`.
///
/// lsappinfo sometimes answers with the whole record instead of the one line
/// asked for (seen for apps mid-launch and for helpers without a connection).
/// The old parser took everything after the first `=` and trimmed quotes off
/// the two ends, so the "id" it stored was the bundle id, a stray quote and
/// several more lines of record. Nothing matched that: auto-paste could not
/// switch back, and per-app styles never applied. Take the quoted value on the
/// id's own line, and insist it looks like a bundle id.
#[cfg(any(target_os = "macos", test))]
fn parse_bundle_id(info: &str) -> Option<String> {
    // Depending on the macOS version the key is `"CFBundleIdentifier"` (the
    // one-line answer) or `bundleID` (a line of the full record).
    let line = info.lines().find(|l| {
        let key = l.split('=').next().unwrap_or("").to_ascii_lowercase();
        key.contains("cfbundleidentifier") || key.contains("bundleid")
    })?;
    let value = line.split_once('=')?.1.trim();
    let id = value.strip_prefix('"')?.split('"').next()?;
    let plausible = !id.is_empty()
        && id.len() < 200
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    plausible.then(|| id.to_string())
}

/// The apps with a window open right now, by name, with their bundle ids:
/// what a rule per app can be made for. `lsappinfo` needs no permission.
pub fn running_apps() -> Vec<(String, String)> {
    #[cfg(target_os = "macos")]
    {
        stdout_of("lsappinfo", &["list"])
            .map(|list| parse_app_list(&list))
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// (name, bundle id) of each foreground app in `lsappinfo list`, sorted by
/// name, each once.
#[cfg(any(target_os = "macos", test))]
fn parse_app_list(list: &str) -> Vec<(String, String)> {
    let mut apps: Vec<(String, String)> = Vec::new();
    let (mut name, mut bundle): (Option<String>, Option<String>) = (None, None);
    for line in list.lines() {
        let t = line.trim_start();
        // A record starts with ` 12) "Name" ASN:…`.
        if let Some((n, rest)) = t.split_once(") \"") {
            if n.chars().all(|c| c.is_ascii_digit()) {
                name = rest.split('"').next().map(str::to_string);
                bundle = None;
                continue;
            }
        }
        if t.starts_with("bundleID=") {
            bundle = parse_bundle_id(t);
        }
        if t.contains("type=\"Foreground\"") {
            if let (Some(n), Some(b)) = (name.take(), bundle.take()) {
                if !apps.iter().any(|(_, have)| *have == b) {
                    apps.push((n, b));
                }
            }
        }
    }
    apps.sort_by_key(|(n, _)| n.to_lowercase());
    apps
}

/// The app the current take was started from, unless that's wrat's own terminal
/// (dictating into wrat itself isn't a thing).
pub fn front_app() -> Option<String> {
    let id = std::fs::read_to_string(front_file())
        .ok()?
        .trim()
        .to_string();
    // A file written by an older build can still hold a multi-line record.
    if id.contains(char::is_whitespace) || id.contains('"') {
        return None;
    }
    #[cfg(not(target_os = "macos"))]
    if own_window().as_deref() == Some(id.as_str()) {
        return None;
    }
    let own = [
        "com.apple.Terminal",
        "com.mitchellh.ghostty",
        "net.kovidgoyal.kitty",
        "org.alacritty",
        "com.github.wez.wezterm",
    ];
    let terminal = crate::onboard::terminal_app();
    let hosting = own
        .iter()
        .any(|o| o.to_lowercase().contains(&terminal.to_lowercase()) && *o == id);
    (!id.is_empty() && !hosting).then_some(id)
}

/// The window wrat's terminal is, where the terminal says: X11 terminals set
/// `WINDOWID`, Windows is asked.
#[cfg(not(target_os = "macos"))]
pub fn own_window() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        crate::win::own_window()
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("WINDOWID")
            .ok()
            .filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()))
    }
}

/// Bring a window (by the id `own_window` gives) to the front.
#[cfg(not(target_os = "macos"))]
pub fn raise(window: &str) {
    #[cfg(target_os = "windows")]
    crate::win::bring_forward(window);
    #[cfg(not(target_os = "windows"))]
    let _ = crate::child::spawn_detached(
        Command::new("xdotool")
            .args(["windowactivate", window])
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
}

fn activate(app: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let ok = Command::new("open")
        .args(["-b", app])
        .status()
        .is_ok_and(|s| s.success());
    #[cfg(target_os = "linux")]
    let ok = Command::new("xdotool")
        .args(["windowactivate", "--sync", app])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    #[cfg(target_os = "windows")]
    let ok = crate::win::bring_forward(app);
    if !ok {
        return Err("could not switch back to your app".into());
    }
    std::thread::sleep(std::time::Duration::from_millis(250));
    Ok(())
}

/// Send one shortcut with the platform's command key: 'v' or 'c'.
fn shortcut(key: char) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let sent = Command::new("osascript")
        .arg("-e")
        // By key code, not by character: `keystroke "v"` types whatever the
        // current layout puts on that letter, and on a non-Latin layout that
        // is not a paste.
        .arg(format!(
            "tell application \"System Events\" to key code {} using command down",
            if key == 'c' { 8 } else { 9 }
        ))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    #[cfg(target_os = "linux")]
    let sent = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wtype")
            .args(["-M", "ctrl", &key.to_string(), "-m", "ctrl"])
            .stderr(Stdio::null())
            .status()
    } else {
        Command::new("xdotool")
            .args(["key", "--clearmodifiers", &format!("ctrl+{key}")])
            .stderr(Stdio::null())
            .status()
    }
    .is_ok_and(|s| s.success());
    #[cfg(target_os = "windows")]
    let sent = crate::win::ctrl_key(key);
    if sent {
        Ok(())
    } else {
        Err(setup_hint().to_string())
    }
}

/// Switch back and paste what's on the clipboard.
pub fn paste_into(app: &str) -> Result<(), String> {
    activate(app)?;
    shortcut('v')
}

/// Paste the newest history entry into the app in front, which is where you
/// are when you press a hotkey. With `keep_clipboard` what was on the
/// clipboard comes back afterwards. Blocks for a moment.
pub fn paste_last(keep_clipboard: bool) -> Result<(), String> {
    let last = crate::history::last().ok_or("there is nothing to paste yet")?;
    // The hotkey's own keys are still down: with ctrl or shift held, cmd+v
    // is some other shortcut.
    for _ in 0..100 {
        if crate::hotkeys::held_modifiers().is_none_or(|m| m == 0) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let before = if keep_clipboard {
        crate::clipboard::read()
    } else {
        None
    };
    if before.is_some() {
        crate::clipboard::copy_transient(&last.text)?;
    } else {
        crate::clipboard::copy(&last.text)?;
    }
    shortcut('v')?;
    if before.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(400));
        restore_clipboard(before, std::time::Duration::ZERO);
    }
    Ok(())
}

/// Press Return in the app in front, for a take that ended in "send it"
/// (`TakeDone::press_enter`). Only after `paste_into` worked: the text has to
/// be there first.
pub fn press_return() -> Result<(), String> {
    // The app is still taking in what was pasted.
    std::thread::sleep(BEFORE_RETURN);
    #[cfg(target_os = "macos")]
    let status = Command::new("osascript")
        .args([
            "-e",
            "tell application \"System Events\" to key code 36", // Return
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(target_os = "linux")]
    let status = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wtype").args(["-k", "Return"]).status()
    } else {
        Command::new("xdotool")
            .args(["key", "--clearmodifiers", "Return"])
            .status()
    };
    #[cfg(target_os = "windows")]
    let status = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "(New-Object -ComObject WScript.Shell).SendKeys('{ENTER}')",
        ])
        .status();
    match status {
        Ok(s) if s.success() => Ok(()),
        _ => Err("pasted, but could not press Return".into()),
    }
}

/// How long after a paste Return is pressed.
const BEFORE_RETURN: std::time::Duration = std::time::Duration::from_millis(150);

/// Switch back and copy the current selection (voice commands).
pub fn copy_selection(app: &str) -> Result<String, String> {
    activate(app)?;
    let before = crate::clipboard::read();
    let _ = crate::clipboard::copy("");
    if let Err(e) = shortcut('c') {
        // Put back what was there: failing to copy must not also cost the
        // clipboard it emptied to tell "copied nothing" from "copied the same".
        if let Some(text) = &before {
            let _ = crate::clipboard::copy(text);
        }
        return Err(e);
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let selection = crate::clipboard::read().unwrap_or_default();
    if selection.trim().is_empty() {
        if let Some(text) = before {
            let _ = crate::clipboard::copy(&text);
        }
        return Err("nothing selected: select some text, then use the voice command".into());
    }
    Ok(selection)
}

/// What auto-paste needs on this platform.
pub const fn setup_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "pasting needs System Settings > Privacy & Security > Accessibility > your terminal"
    } else if cfg!(target_os = "linux") {
        "pasting needs xdotool (X11) or wtype (Wayland); the text is on your clipboard"
    } else {
        "could not paste; the text is on your clipboard"
    }
}

/// Open the OS page where system-audio permission lives.
pub fn open_audio_permission() {
    #[cfg(target_os = "macos")]
    let _ = crate::child::spawn_detached(
        Command::new("open")
            .arg("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AudioCapture")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
}

/// Open one of wrat's plain-text files in the default editor.
pub fn open_file(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg("-t");
        c
    };
    #[cfg(target_os = "linux")]
    let mut cmd = Command::new("xdg-open");
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("notepad");
    let _ = crate::child::spawn_detached(cmd.arg(path).stdout(Stdio::null()).stderr(Stdio::null()));
}

// ── pasting from a native app (macOS) ───────────────────────────────────────
// The terminal has to switch back to your app and then ask System Events to
// type cmd+v, which costs two process launches, a quarter-second sleep and two
// separate permissions. A window that never took focus needs none of that: the
// app you were in is still in front, so the key press goes straight there.

/// May this process post key presses? Reads the current state, never prompts.
#[cfg(target_os = "macos")]
pub fn can_post_keys() -> bool {
    crate::access::accessibility()
}

/// Open the Accessibility page, where that permission is granted.
#[cfg(target_os = "macos")]
pub fn open_accessibility_settings() {
    let _ = crate::child::spawn_detached(
        Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
}

/// Press cmd+v in whatever app has focus, in-process. Needs Accessibility for
/// this app; without it the text simply stays on the clipboard.
#[cfg(target_os = "macos")]
pub fn paste_here() -> Result<(), String> {
    if !can_post_keys() {
        return Err("to paste for you, allow wrat under System Settings > Privacy & Security > Accessibility; the text is on your clipboard".into());
    }
    command_key(9).map_err(|e| format!("{e}; the text is on your clipboard"))
}

/// `press_return`, in-process: after `paste_here` worked, for the native app.
/// Blocks for a moment first, so call it off the UI thread.
#[cfg(target_os = "macos")]
pub fn press_return_here() -> Result<(), String> {
    if !can_post_keys() {
        return Err("pasted, but could not press Return".into());
    }
    std::thread::sleep(BEFORE_RETURN);
    key_press(36, 0)
}

/// Copy what is selected in the app in front, in-process (cmd+c), for Edit
/// selection. Returns the selection and the clipboard's text as it was, for
/// `restore_clipboard` to put back once the edit is pasted. Nothing selected
/// leaves the clipboard as it was and says so. Needs Accessibility, like
/// pasting; never asks for it.
#[cfg(target_os = "macos")]
pub fn grab_selection() -> Result<(String, Option<String>), String> {
    if !can_post_keys() {
        return Err("Edit selection needs wrat allowed under System Settings > Privacy & Security > Accessibility".into());
    }
    let before = crate::clipboard::read();
    // Emptied first, so "copied nothing" can't pass for "copied the same".
    let _ = crate::clipboard::copy("");
    if let Err(e) = command_key(8) {
        restore_clipboard(before, std::time::Duration::ZERO);
        return Err(e);
    }
    // Apps answer cmd+c in their own time: wait for the clipboard to fill.
    let mut selection = String::new();
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        selection = crate::clipboard::read().unwrap_or_default();
        if !selection.is_empty() {
            break;
        }
    }
    if selection.trim().is_empty() {
        restore_clipboard(before, std::time::Duration::ZERO);
        return Err("Select some text first".into());
    }
    Ok((selection, before))
}

/// Put the clipboard's text back as it was, after `wait` (time for a paste
/// to land first). On its own thread when there is a wait.
pub fn restore_clipboard(before: Option<String>, wait: std::time::Duration) {
    let Some(text) = before else { return };
    if wait.is_zero() {
        let _ = crate::clipboard::copy(&text);
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        let _ = crate::clipboard::copy(&text);
    });
}

/// Press cmd and one key (by key code) in whatever app has focus.
#[cfg(target_os = "macos")]
fn command_key(key: u16) -> Result<(), String> {
    key_press(key, 0x0010_0000) // kCGEventFlagMaskCommand
}

/// Press one key with these modifier flags in whatever app has focus.
#[cfg(target_os = "macos")]
fn key_press(key: u16, flags: u64) -> Result<(), String> {
    use std::ffi::c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceCreate(state: i32) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, event: *mut c_void);
    }
    use crate::access::mac::CFRelease;
    const HID_STATE: i32 = 1; // kCGEventSourceStateHIDSystemState
    const SESSION_TAP: u32 = 1; // kCGSessionEventTap
    unsafe {
        let source = CGEventSourceCreate(HID_STATE);
        for down in [true, false] {
            let event = CGEventCreateKeyboardEvent(source, key, down);
            if event.is_null() {
                if !source.is_null() {
                    CFRelease(source);
                }
                return Err("could not create the key press".into());
            }
            CGEventSetFlags(event, flags);
            CGEventPost(SESSION_TAP, event);
            CFRelease(event);
            // A press and release in the same instant is dropped by some apps.
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        if !source.is_null() {
            CFRelease(source);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_app_list, parse_bundle_id};

    #[test]
    fn running_apps_are_the_foreground_ones() {
        let list = " 1) \"loginwindow\" ASN:0x0-0x2002: \n    bundleID=\"com.apple.loginwindow\"\n    pid = 420 type=\"UIElement\" flavor=3\n \
                    2) \"Slack\" ASN:0x0-0x9: \n    bundleID=\"com.tinyspeck.slackmacgap\"\n    pid = 7 type=\"Foreground\" flavor=3\n \
                    3) \"helper\" ASN:0x0-0xa: \n    bundleID=[ NULL ] \n    pid = 8 type=\"Foreground\"\n \
                    4) \"Mail\" ASN:0x0-0xb: \n    bundleID=\"com.apple.mail\"\n    pid = 9 !signalled type=\"Foreground\" flavor=3\n";
        assert_eq!(
            parse_app_list(list),
            vec![
                ("Mail".to_string(), "com.apple.mail".to_string()),
                ("Slack".to_string(), "com.tinyspeck.slackmacgap".to_string())
            ]
        );
    }

    #[test]
    fn bundle_ids_come_out_clean() {
        assert_eq!(
            parse_bundle_id("\"CFBundleIdentifier\"=\"com.apple.Terminal\"").as_deref(),
            Some("com.apple.Terminal")
        );
        // The whole-record answer that used to be stored verbatim.
        let record = "\"CFBundleIdentifier\"=\"com.apple.Terminal\"\n    bundle path=[ NULL ] \n    executable path=[ NULL ] \n !cgsConnection !signalled type=[ NULL ]";
        assert_eq!(
            parse_bundle_id(record).as_deref(),
            Some("com.apple.Terminal")
        );
        assert_eq!(parse_bundle_id("\"CFBundleIdentifier\"=[ NULL ]"), None);
        assert_eq!(parse_bundle_id(""), None);
        // What macOS 27 actually prints, `-only bundleid` or not.
        let full = "[ NULL ]  ASN:0x0-0x316d16a: (in front) \n    bundleID=\"com.tinyspeck.slackmacgap\"\n    bundle path=[ NULL ] \n !cgsConnection";
        assert_eq!(
            parse_bundle_id(full).as_deref(),
            Some("com.tinyspeck.slackmacgap")
        );
        assert_eq!(
            parse_bundle_id("[ NULL ]  ASN:0x0-0x1: \n    bundleID=[ NULL ] \n"),
            None
        );
        assert_eq!(
            parse_bundle_id("\"CFBundleIdentifier\"=\"not a bundle id\""),
            None
        );
    }
}
