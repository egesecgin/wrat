//! Getting text back into the app you were dictating into.
//!
//! The hotkey daemon notes which app was in front at the moment you pressed it,
//! before wrat's window takes focus. When the transcript is ready we switch back
//! there and send the paste shortcut. Synthetic key presses need an OS grant
//! (Accessibility on macOS, a helper tool on Linux); without it the transcript
//! is still on the clipboard, so nothing is lost.

use std::process::{Command, Stdio};

fn front_file() -> std::path::PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat")
        .join("front-app")
}

#[cfg(not(windows))]
fn stdout_of(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Daemon side: which app has focus right now? (Bundle id on macOS, window id
/// on X11.) `lsappinfo` needs no permission, which matters from a LaunchAgent.
pub fn remember_front_app() {
    #[cfg(target_os = "macos")]
    let front = stdout_of("lsappinfo", &["front"]).and_then(|asn| {
        stdout_of("lsappinfo", &["info", "-only", "bundleid", &asn]).and_then(|line| {
            let id = line.split_once('=')?.1.trim().trim_matches('"').to_string();
            (!id.is_empty() && id != "[ NULL ]").then_some(id)
        })
    });
    #[cfg(target_os = "linux")]
    let front = stdout_of("xdotool", &["getactivewindow"]);
    #[cfg(target_os = "windows")]
    let front: Option<String> = Some("previous-window".to_string());
    match front {
        Some(id) => {
            let _ = std::fs::write(front_file(), id);
        }
        None => {
            let _ = std::fs::remove_file(front_file());
        }
    }
}

/// The app the current take was started from, unless that's wrat's own terminal
/// (dictating into wrat itself isn't a thing).
pub fn front_app() -> Option<String> {
    let id = std::fs::read_to_string(front_file()).ok()?.trim().to_string();
    let own = ["com.apple.Terminal", "com.mitchellh.ghostty", "net.kovidgoyal.kitty", "org.alacritty", "com.github.wez.wezterm"];
    let terminal = crate::onboard::terminal_app();
    let hosting = own.iter().any(|o| o.to_lowercase().contains(&terminal.to_lowercase()) && *o == id);
    (!id.is_empty() && !hosting).then_some(id)
}

fn activate(app: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let ok = Command::new("open").args(["-b", app]).status();
    #[cfg(target_os = "linux")]
    let ok = Command::new("xdotool").args(["windowactivate", "--sync", app]).status();
    #[cfg(target_os = "windows")]
    let ok = {
        let _ = app;
        Command::new("powershell")
            .args(["-NoProfile", "-Command", "(New-Object -ComObject WScript.Shell).SendKeys('%{TAB}')"])
            .status()
    };
    match ok {
        Ok(s) if s.success() => {
            std::thread::sleep(std::time::Duration::from_millis(250));
            Ok(())
        }
        _ => Err("could not switch back to your app".into()),
    }
}

/// Send one shortcut with the platform's command key: 'v' or 'c'.
fn shortcut(key: char) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let status = Command::new("osascript")
        .arg("-e")
        .arg(format!("tell application \"System Events\" to keystroke \"{key}\" using command down"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(target_os = "linux")]
    let status = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wtype").args(["-M", "ctrl", &key.to_string(), "-m", "ctrl"]).status()
    } else {
        Command::new("xdotool").args(["key", "--clearmodifiers", &format!("ctrl+{key}")]).status()
    };
    #[cfg(target_os = "windows")]
    let status = Command::new("powershell")
        .args(["-NoProfile", "-Command", &format!("(New-Object -ComObject WScript.Shell).SendKeys('^{key}')")])
        .status();
    match status {
        Ok(s) if s.success() => Ok(()),
        _ => Err(setup_hint().to_string()),
    }
}

/// Switch back and paste what's on the clipboard.
pub fn paste_into(app: &str) -> Result<(), String> {
    activate(app)?;
    shortcut('v')
}

/// Switch back and copy the current selection (voice commands).
pub fn copy_selection(app: &str) -> Result<String, String> {
    activate(app)?;
    let before = crate::clipboard::read();
    let _ = crate::clipboard::copy("");
    shortcut('c')?;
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
    let _ = Command::new("open")
        .arg("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AudioCapture")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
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
    let _ = cmd.arg(path).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}
