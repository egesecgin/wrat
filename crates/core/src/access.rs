//! The permissions an app has to be given before it can hear and paste:
//! what each one's answer is right now, and how to ask for it properly, so
//! the app shows up in System Settings by itself instead of having to be
//! found and added by hand.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Allowed,
    Denied,
    /// Never asked: asking now shows the system's own prompt.
    NotAsked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Microphone,
    Accessibility,
    SystemAudio,
}

#[cfg(target_os = "macos")]
pub(crate) mod mac {
    use super::State;
    use std::ffi::c_void;

    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {}

    #[repr(C)]
    pub struct Opaque {
        _private: [u8; 0],
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
        static kAXTrustedCheckOptionPrompt: *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: Opaque;
        static kCFTypeDictionaryValueCallBacks: Opaque;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_callbacks: *const Opaque,
            value_callbacks: *const Opaque,
        ) -> *const c_void;
        /// Declared once for the crate: two declarations with different
        /// pointer types clash.
        pub(crate) fn CFRelease(cf: *const c_void);
    }

    pub fn microphone() -> State {
        let Some(class) = objc2::runtime::AnyClass::get(c"AVCaptureDevice") else {
            return State::NotAsked;
        };
        // AVMediaTypeAudio.
        let audio = objc2_foundation::NSString::from_str("soun");
        let status: isize =
            unsafe { objc2::msg_send![class, authorizationStatusForMediaType: &*audio] };
        match status {
            3 => State::Allowed,
            0 => State::NotAsked,
            _ => State::Denied,
        }
    }

    pub fn accessibility() -> bool {
        unsafe { AXIsProcessTrusted() != 0 }
    }

    pub fn ask_accessibility() -> bool {
        unsafe {
            let (keys, values) = ([kAXTrustedCheckOptionPrompt], [kCFBooleanTrue]);
            let options = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            );
            let trusted = AXIsProcessTrustedWithOptions(options) != 0;
            if !options.is_null() {
                CFRelease(options);
            }
            trusted
        }
    }
}

/// May this app hear the microphone?
pub fn microphone() -> State {
    #[cfg(target_os = "macos")]
    return mac::microphone();
    #[cfg(not(target_os = "macos"))]
    State::Allowed
}

/// May this app press keys in other apps (which is how it pastes)?
pub fn accessibility() -> bool {
    #[cfg(target_os = "macos")]
    return mac::accessibility();
    #[cfg(not(target_os = "macos"))]
    true
}

/// Is "Reduce motion" on (System Settings > Accessibility > Display)? A
/// preference, not a permission: reading it never prompts.
pub fn reduce_motion() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        let Some(class) = AnyClass::get(c"NSWorkspace") else {
            return false;
        };
        unsafe {
            let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
            if workspace.is_null() {
                return false;
            }
            let reduced: Bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
            reduced.as_bool()
        }
    }
    #[cfg(not(target_os = "macos"))]
    false
}

/// Ask for Accessibility the way macOS means it to be asked: the system shows
/// its own dialog and puts this app in the list, switched off, so all that is
/// left to do is flip the switch. True if it was already allowed.
pub fn ask_accessibility() -> bool {
    #[cfg(target_os = "macos")]
    return mac::ask_accessibility();
    #[cfg(not(target_os = "macos"))]
    true
}

/// Open a source for a moment, which is what makes macOS show its prompt for
/// it (and list this app under that permission). Returns at once.
fn touch(source: &'static str, hold: std::time::Duration) {
    std::thread::spawn(move || {
        let path =
            std::env::temp_dir().join(format!("wrat-access-{}-{source}.wav", std::process::id()));
        if let Ok(capture) = crate::audio::Capture::start_with(
            None,
            &path,
            crate::audio::Source::from_name(source),
            None,
        ) {
            std::thread::sleep(hold);
            drop(capture);
        }
        let _ = std::fs::remove_file(&path);
    });
}

pub fn ask_microphone() {
    touch("mic", std::time::Duration::from_millis(400));
}

pub fn ask_system_audio() {
    touch("desktop", std::time::Duration::from_millis(1500));
}

/// Open System Settings on the page where that permission is given.
pub fn open_pane(pane: Pane) {
    #[cfg(target_os = "macos")]
    {
        let anchor = match pane {
            Pane::Microphone => "Privacy_Microphone",
            Pane::Accessibility => "Privacy_Accessibility",
            Pane::SystemAudio => "Privacy_ScreenCapture",
        };
        let _ = crate::child::spawn_detached(
            std::process::Command::new("open")
                .arg(format!(
                    "x-apple.systempreferences:com.apple.preference.security?{anchor}"
                ))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
    }
    #[cfg(not(target_os = "macos"))]
    let _ = pane;
}

/// Forget every answer given to the app with this bundle id, so each
/// permission can be asked for again from a clean slate.
///
/// System audio is recorded by a helper bundle of its own
/// (`systap::HELPER_ID`), and that permission is the helper's, so it is reset
/// as well, when the helper exists (macOS knows nothing of it otherwise).
pub fn reset(bundle_id: &str) -> Result<(), String> {
    reset_one("All", bundle_id)?;
    #[cfg(target_os = "macos")]
    {
        let helper = crate::systap::HELPER_ID;
        let installed = crate::systap::helper_path().is_ok_and(|p| p.exists());
        if bundle_id != helper && installed {
            reset_one("All", helper).map_err(|e| format!("{e} for system audio ({helper})"))?;
        }
    }
    Ok(())
}

/// Forget the answer for one permission ("Accessibility", "Microphone"). An
/// entry left by an earlier build with another signature looks switched on in
/// System Settings and does nothing; clearing it first makes the next ask
/// start from a row that works.
pub fn reset_one(service: &str, bundle_id: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let done = std::process::Command::new("/usr/bin/tccutil")
            .args(["reset", service, bundle_id])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        if done.success() {
            Ok(())
        } else {
            Err("macOS would not reset the permissions".into())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (service, bundle_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_answers_can_be_read_without_asking() {
        // Reading never prompts; whatever the answers are, this must not crash.
        let _ = (super::microphone(), super::accessibility());
    }
}
