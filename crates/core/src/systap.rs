//! macOS system-audio capture, the part that took three attempts to get right.
//!
//! The capture itself is a *global* CoreAudio process tap in a private aggregate
//! device that cpal opens like any input. Global matters: cpal's own tap is tied
//! to one output device and refuses any device that also has a mic, which rules
//! out most headsets, and it dies when the output changes mid-recording.
//!
//! The permission is the hard part. macOS gates taps behind "System Audio
//! Recording", attributes the request to the *responsible process*, and when it
//! isn't granted it does not fail: it delivers perfect digital silence. Run from
//! a terminal, the responsible process is that terminal, so whether you ever see
//! a prompt depends on which terminal you happen to use. So the tap runs in a
//! tiny helper app instead. It is this same binary, copied into a bundle with
//! its own identity and usage string, started through LaunchServices so that it
//! is responsible for itself. It gets one clear "Wrat Audio" prompt, one row in
//! System Settings, and works the same from every terminal. Samples come back
//! over a FIFO as f32le mono 16 kHz, and the helper exits when that pipe closes.

use objc2::AnyThread;
use objc2_core_audio::{
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey,
    kAudioAggregateDeviceUIDKey, kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey,
    AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap, AudioObjectID,
    CATapDescription, CATapMuteBehavior,
};
use objc2_core_foundation::{
    kCFAllocatorDefault, kCFTypeArrayCallBacks, kCFTypeDictionaryKeyCallBacks,
    kCFTypeDictionaryValueCallBacks, CFArray, CFDictionary, CFMutableDictionary, CFRetained,
    CFString,
};
use objc2_foundation::{ns_string, NSArray, NSNumber, NSString};
use std::ffi::{c_void, CStr};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

pub const DEVICE_NAME: &str = "wrat system audio";

pub struct SystemTap {
    tap: AudioObjectID,
    aggregate: AudioObjectID,
}

fn cf(key: &'static CStr) -> CFRetained<CFString> {
    CFString::from_str(key.to_str().unwrap_or_default())
}

impl SystemTap {
    pub fn new() -> Result<SystemTap, String> {
        let excluded: objc2::rc::Retained<NSArray<NSNumber>> = NSArray::new();
        let desc = unsafe {
            CATapDescription::initStereoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &excluded,
            )
        };
        unsafe {
            desc.setMuteBehavior(CATapMuteBehavior::Unmuted);
            desc.setName(ns_string!("wrat system audio"));
            desc.setPrivate(true);
        }
        let mut tap: AudioObjectID = 0;
        let status = unsafe { AudioHardwareCreateProcessTap(Some(desc.as_ref()), &mut tap) };
        if status != 0 || tap == 0 {
            return Err(format!(
                "could not create the system-audio tap (status {status}); needs macOS 14.2+"
            ));
        }
        let tap_uid: objc2::rc::Retained<NSString> = unsafe { desc.UUID().UUIDString() };
        let yes = NSNumber::initWithBool(NSNumber::alloc(), true);
        let device_uid = format!("dev.wrat.systemaudio.{}", std::process::id());
        let dict = unsafe {
            let inner = CFMutableDictionary::new(
                kCFAllocatorDefault,
                2,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
            .unwrap();
            CFMutableDictionary::set_value(
                Some(inner.as_ref()),
                &*cf(kAudioSubTapUIDKey) as *const _ as *const c_void,
                &*tap_uid as *const _ as *const c_void,
            );
            CFMutableDictionary::set_value(
                Some(inner.as_ref()),
                &*cf(kAudioSubTapDriftCompensationKey) as *const _ as *const c_void,
                &*yes as *const _ as *const c_void,
            );
            let items = [&*inner as *const _ as *const c_void];
            let taps = CFArray::new(
                kCFAllocatorDefault,
                items.as_ptr() as *mut *const c_void,
                1,
                &kCFTypeArrayCallBacks,
            )
            .unwrap();
            let d = CFMutableDictionary::new(
                kCFAllocatorDefault,
                5,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
            .unwrap();
            let set = |k: &'static CStr, v: *const c_void| {
                CFMutableDictionary::set_value(
                    Some(d.as_ref()),
                    &*cf(k) as *const _ as *const c_void,
                    v,
                )
            };
            set(
                kAudioAggregateDeviceNameKey,
                &*CFString::from_str(DEVICE_NAME) as *const _ as *const c_void,
            );
            set(
                kAudioAggregateDeviceUIDKey,
                &*CFString::from_str(&device_uid) as *const _ as *const c_void,
            );
            set(
                kAudioAggregateDeviceTapListKey,
                &*taps as *const _ as *const c_void,
            );
            set(
                kAudioAggregateDeviceTapAutoStartKey,
                &*yes as *const _ as *const c_void,
            );
            set(
                kAudioAggregateDeviceIsPrivateKey,
                &*yes as *const _ as *const c_void,
            );
            CFRetained::cast_unchecked::<CFDictionary>(d)
        };
        let mut aggregate: AudioObjectID = 0;
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(dict.as_ref(), NonNull::from(&mut aggregate))
        };
        if status != 0 {
            unsafe { AudioHardwareDestroyProcessTap(tap) };
            return Err(format!(
                "could not create the capture device (status {status})"
            ));
        }
        Ok(SystemTap { tap, aggregate })
    }
}

impl Drop for SystemTap {
    fn drop(&mut self) {
        unsafe {
            AudioHardwareDestroyAggregateDevice(self.aggregate);
            AudioHardwareDestroyProcessTap(self.tap);
        }
    }
}

/// Bump when the helper's behaviour changes. The helper is only recopied when
/// this does, because a new binary is a new code identity to macOS (ad-hoc
/// signed), and that means asking for the permission all over again.
const HELPER_VERSION: &str = "2";
/// The helper's bundle id. The system-audio permission is granted to it, not
/// to the app that started it, so a permissions reset has to name it too.
pub const HELPER_ID: &str = "dev.wrat.audio";

/// Global taps arrived in macOS 14.2.
pub fn supported() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| {
        let out = std::process::Command::new("sysctl")
            .args(["-n", "kern.osproductversion"])
            .output();
        let Ok(out) = out else { return false };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut parts = text
            .trim()
            .split('.')
            .map(|p| p.parse::<u32>().unwrap_or(0));
        let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        (major, minor) >= (14, 2)
    })
}

pub(crate) fn helper_path() -> Result<PathBuf, String> {
    Ok(dirs::data_dir()
        .ok_or("no data directory")?
        .join("wrat")
        .join("Wrat Audio.app"))
}

/// Create the helper bundle if it is missing or from another helper version.
fn ensure_helper() -> Result<PathBuf, String> {
    let bundle = helper_path()?;
    let contents = bundle.join("Contents");
    let stamp = contents.join("helper-version");
    if std::fs::read_to_string(&stamp).ok().as_deref() == Some(HELPER_VERSION) {
        return Ok(bundle);
    }
    let _ = std::fs::remove_dir_all(&bundle);
    let macos = contents.join("MacOS");
    let resources = contents.join("Resources");
    std::fs::create_dir_all(&macos).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&resources).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::copy(&exe, macos.join("wrat-audio"))
        .map_err(|e| format!("could not copy helper: {e}"))?;
    let _ = crate::macapp::write_icon(&resources.join("AppIcon.icns"));
    std::fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Wrat Audio</string>
    <key>CFBundleDisplayName</key><string>Wrat Audio</string>
    <key>CFBundleIdentifier</key><string>{HELPER_ID}</string>
    <key>CFBundleVersion</key><string>{HELPER_VERSION}</string>
    <key>CFBundleExecutable</key><string>wrat-audio</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>LSUIElement</key><true/>
    <key>NSAudioCaptureUsageDescription</key><string>wrat listens to what your computer plays so it can turn it into text. Nothing leaves your machine unless you picked a cloud engine.</string>
</dict>
</plist>
"#
        ),
    )
    .map_err(|e| e.to_string())?;
    let signed = std::process::Command::new("codesign")
        .args(["-f", "-s", "-", "--identifier", HELPER_ID])
        .arg(&bundle)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if !signed.map(|s| s.success()).unwrap_or(false) {
        return Err("could not sign the audio helper (is codesign available?)".into());
    }
    std::fs::write(&stamp, HELPER_VERSION).map_err(|e| e.to_string())?;
    Ok(bundle)
}

extern "C" {
    fn mkfifo(path: *const std::ffi::c_char, mode: u16) -> i32;
}

/// Start the helper, returning the FIFO it will write to.
pub fn spawn_helper() -> Result<PathBuf, String> {
    let bundle = ensure_helper()?;
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let fifo = std::env::temp_dir().join(format!("wrat-system-{}-{n}.pcm", std::process::id()));
    let _ = std::fs::remove_file(&fifo);
    let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    if unsafe { mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(format!(
            "could not create the audio pipe: {}",
            std::io::Error::last_os_error()
        ));
    }
    let log = bundle.with_file_name("audio-helper.log");
    // LaunchServices, not a child process: that is what makes the helper
    // responsible for itself as far as the permission system is concerned.
    let launched = std::process::Command::new("open")
        .args(["-n", "-g", "-j"])
        .arg(&bundle)
        .arg("--stderr")
        .arg(&log)
        .args(["--args", "audio-helper"])
        .arg(&fifo)
        .arg(std::process::id().to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if !launched.map(|s| s.success()).unwrap_or(false) {
        let _ = std::fs::remove_file(&fifo);
        return Err("could not start the audio helper".into());
    }
    Ok(fifo)
}

/// The app's end of the pipe. Non-blocking, so it can't hang on a helper that
/// never showed up.
pub fn open_reader(fifo: &Path) -> Result<std::fs::File, String> {
    const O_NONBLOCK: i32 = 0x0004;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(fifo)
        .map_err(|e| format!("could not open the audio pipe: {e}"))
}

/// The helper process: tap, stream, write until nobody is reading.
pub fn run_helper(fifo: &str, parent: i32) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    // Blocks until the app has its end open, then again inside SystemTap::new
    // for as long as the permission dialog is up. Both are fine: the app shows
    // "waiting" until the first samples arrive.
    let out = std::fs::OpenOptions::new()
        .write(true)
        .open(fifo)
        .map_err(|e| format!("pipe: {e}"))?;
    let tap = SystemTap::new()?;
    let host = cpal::default_host();
    #[allow(deprecated)]
    let device = host
        .devices()
        .map_err(|e| e.to_string())?
        .find(|d| d.name().map(|n| n == DEVICE_NAME).unwrap_or(false))
        .ok_or("the tap device did not appear")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    let channels = (config.channels as usize).max(1);
    let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<u8>, String>>();
    let failed = tx.clone();
    let mut resampler = crate::audio::Resampler::new(config.sample_rate);
    let stream = device
        .build_input_stream(
            &config,
            move |data: &[f32], _| {
                let mut bytes = Vec::with_capacity(data.len());
                for frame in data.chunks(channels) {
                    let mono = frame.iter().sum::<f32>() / frame.len() as f32;
                    resampler.push(mono, |s| bytes.extend_from_slice(&s.to_le_bytes()));
                }
                let _ = tx.send(Ok(bytes));
            },
            move |e| match e {
                // A gap, and the stream goes on.
                cpal::StreamError::BufferUnderrun => {}
                e => {
                    let _ = failed.send(Err(e.to_string()));
                }
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    let done = relay(&rx, out, || crate::daemon::pid_alive(parent));
    drop(stream);
    drop(tap);
    done
}

/// Pass samples on until the reader or its process is gone, or the stream
/// broke. Ending is how the app hears of that: the pipe closes with `out`.
fn relay(
    samples: &std::sync::mpsc::Receiver<Result<Vec<u8>, String>>,
    mut out: impl std::io::Write,
    wanted: impl Fn() -> bool,
) -> Result<(), String> {
    use std::sync::mpsc::RecvTimeoutError;
    while wanted() {
        match samples.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(Ok(bytes)) => {
                if out.write_all(&bytes).is_err() {
                    break; // the app closed its end: done
                }
            }
            Ok(Err(e)) => return Err(format!("stream error: {e}")),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::relay;
    use std::io::Read;

    #[test]
    fn a_broken_stream_closes_the_pipe() {
        let (mut reader, writer) = std::io::pipe().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(b"abcd".to_vec())).unwrap();
        tx.send(Err("the device is gone".into())).unwrap();
        let helper = std::thread::spawn(move || relay(&rx, writer, || true));
        let mut got = Vec::new();
        reader.read_to_end(&mut got).unwrap(); // returns: the pipe is closed
        assert_eq!(got, b"abcd");
        assert!(helper.join().unwrap().unwrap_err().contains("gone"));
        drop(tx);
        // Nobody wants it any more.
        let (_tx, rx) = std::sync::mpsc::channel();
        assert!(relay(&rx, std::io::sink(), || false).is_ok());
    }
}
