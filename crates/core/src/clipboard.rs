//! Clipboard with a Linux twist: arboard's X11/Wayland clipboard is owned by
//! the process and vanishes when wrat exits, deadly for --quick mode. So on
//! Linux we prefer wl-copy / xclip / xsel (they daemonize and outlive us) and
//! fall back to arboard only when none exist.

#[cfg(target_os = "linux")]
use std::io::Write;

pub fn copy(text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && pipe_to("wl-copy", &[], text) {
            return Ok(());
        }
        if pipe_to("xclip", &["-selection", "clipboard"], text) {
            return Ok(());
        }
        if pipe_to("xsel", &["--input", "--clipboard"], text) {
            return Ok(());
        }
    }

    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_text(text.to_string()))
        .map_err(|e| format!("clipboard error: {e}"))
}

/// What's on the clipboard now, if it is text.
pub fn read() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

#[cfg(target_os = "linux")]
fn pipe_to(bin: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = std::process::Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(stdin) = child.stdin.take() {
        let mut stdin = stdin;
        if stdin.write_all(text.as_bytes()).is_err() {
            let _ = child.kill();
            return false;
        }
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}
