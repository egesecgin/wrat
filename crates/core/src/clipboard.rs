//! Clipboard with a Linux twist: arboard's X11/Wayland clipboard is owned by
//! the process and vanishes when wrat exits, deadly for --quick mode. So on
//! Linux we prefer wl-copy / xclip / xsel (they daemonize and outlive us) and
//! fall back to arboard only when none exist.

#[cfg(target_os = "linux")]
use std::io::Write;

/// `WRAT_CLIPBOARD_FILE`: a file that stands in for the clipboard, so a
/// scripted run leaves the real one alone.
fn stand_in() -> Option<std::path::PathBuf> {
    std::env::var_os("WRAT_CLIPBOARD_FILE").map(Into::into)
}

pub fn copy(text: &str) -> Result<(), String> {
    if let Some(file) = stand_in() {
        return std::fs::write(file, text).map_err(|e| format!("clipboard error: {e}"));
    }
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

    let clipboard_error = |e| format!("clipboard error: {e}");
    let mut cb = arboard::Clipboard::new().map_err(clipboard_error)?;
    cb.set_text(text.to_string()).map_err(clipboard_error)?;
    // The text is served by this process for as long as the handle lives:
    // dropped here, it was gone before anyone could paste it.
    #[cfg(target_os = "linux")]
    {
        static SERVING: std::sync::Mutex<Option<arboard::Clipboard>> = std::sync::Mutex::new(None);
        if let Ok(mut serving) = SERVING.lock() {
            *serving = Some(cb);
        }
    }
    Ok(())
}

/// Put `text` on the clipboard only to paste it, with the clipboard put back
/// afterwards: marked with the nspasteboard.org types (transient, concealed)
/// so clipboard managers leave it out of their history. Elsewhere than macOS
/// this is a plain `copy`.
pub fn copy_transient(text: &str) -> Result<(), String> {
    if stand_in().is_some() {
        return copy(text);
    }
    #[cfg(target_os = "macos")]
    {
        mac::set_marked(text)
    }
    #[cfg(not(target_os = "macos"))]
    {
        copy(text)
    }
}

/// The pasteboard types that tell clipboard managers to skip an item.
pub const TRANSIENT_TYPES: [&str; 2] = [
    "org.nspasteboard.TransientType",
    "org.nspasteboard.ConcealedType",
];

#[cfg(target_os = "macos")]
mod mac {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2_foundation::NSString;

    pub fn set_marked(text: &str) -> Result<(), String> {
        let class = AnyClass::get(c"NSPasteboard").ok_or("clipboard error: no pasteboard")?;
        objc2::rc::autoreleasepool(|_| unsafe {
            let board: *mut AnyObject = msg_send![class, generalPasteboard];
            if board.is_null() {
                return Err("clipboard error: no pasteboard".to_string());
            }
            let _: isize = msg_send![board, clearContents];
            let words = NSString::from_str(text);
            let plain = NSString::from_str("public.utf8-plain-text");
            let ok: Bool = msg_send![board, setString: &*words, forType: &*plain];
            if !ok.as_bool() {
                return Err("clipboard error: the text was not taken".to_string());
            }
            let empty = NSString::from_str("");
            for marker in super::TRANSIENT_TYPES {
                let kind = NSString::from_str(marker);
                let _: Bool = msg_send![board, setString: &*empty, forType: &*kind];
            }
            Ok(())
        })
    }

    /// The types on the clipboard now, for tests.
    #[cfg(test)]
    pub fn types() -> Vec<String> {
        let Some(class) = AnyClass::get(c"NSPasteboard") else {
            return Vec::new();
        };
        objc2::rc::autoreleasepool(|_| unsafe {
            let board: *mut AnyObject = msg_send![class, generalPasteboard];
            let list: *mut AnyObject = msg_send![board, types];
            if list.is_null() {
                return Vec::new();
            }
            let n: usize = msg_send![list, count];
            (0..n)
                .map(|i| {
                    let t: *mut NSString = msg_send![list, objectAtIndex: i];
                    (*t).to_string()
                })
                .collect()
        })
    }
}

/// What's on the clipboard now, if it is text.
pub fn read() -> Option<String> {
    if let Some(file) = stand_in() {
        return std::fs::read_to_string(file).ok();
    }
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

/// Writes the real clipboard, so it is opt-in and puts back what was there:
/// `WRAT_CLIPBOARD_TEST=1 cargo test -p wrat-core marked -- --ignored`.
#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore]
fn a_marked_copy_carries_the_skip_types() {
    if std::env::var_os("WRAT_CLIPBOARD_TEST").is_none() {
        return;
    }
    let before = read();
    copy_transient("wrat marked copy").unwrap();
    let on = read();
    let types = mac::types();
    if let Some(text) = before {
        let _ = copy(&text);
    }
    assert_eq!(on.as_deref(), Some("wrat marked copy"));
    for marker in TRANSIENT_TYPES {
        assert!(
            types.iter().any(|t| t == marker),
            "{marker} missing from {types:?}"
        );
    }
}
