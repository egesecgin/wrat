//! `wrat daemon` — tiny resident process that owns the OS-wide hotkey and
//! summons a terminal running `wrat --quick` when it fires.
//!
//! Backends (via the global-hotkey crate): Carbon RegisterEventHotKey on
//! macOS (no accessibility permission needed), RegisterHotKey on Windows,
//! XGrabKey on X11. Wayland compositors own their hotkeys — there the
//! onboarding writes a compositor binding instead and this daemon isn't used.

use crate::config::Config;
use crate::onboard::{launch_command, Combo};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

pub fn run() -> Result<(), String> {
    // Breadcrumb: launchd gives an agent no terminal, so if the daemon dies
    // early the only evidence is this file. Cheap, and it has already paid for
    // itself once.
    // Startup tracing for "the hotkey does nothing" reports. Off unless
    // WRAT_TRACE is set, and deliberately written to an absolute path that
    // doesn't depend on HOME — the point is to work when the environment is
    // the thing that's broken. (This is how the ~/Documents hang was found:
    // a launchd agent whose binary lives in a TCC-protected folder is
    // suspended before main, so nothing else could have shown it.)
    let boot = |stage: &str| {
        if std::env::var_os("WRAT_TRACE").is_none() {
            return;
        }
        let _ = std::fs::write(
            "/tmp/wrat-daemon.boot",
            format!(
                "{stage} pid={} home={:?} data={:?}\n",
                std::process::id(),
                std::env::var("HOME").ok(),
                dirs::data_dir(),
            ),
        );
    };
    boot("start");
    let cfg = Config::load();
    let combo_text = cfg
        .hotkey
        .clone()
        .ok_or("no hotkey configured — run `wrat setup` or set it in settings (s)")?;
    let combo = Combo::parse(&combo_text)
        .ok_or_else(|| format!("could not parse hotkey '{combo_text}'"))?;

    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_none() {
        return Err(
            "pure Wayland session — the compositor owns global hotkeys; bind your compositor \
             to the launch command instead (wrat setup writes it for you)"
                .into(),
        );
    }

    boot("config-ok");
    ensure_single_instance()?;
    boot("single-instance-ok");

    // Modifier-only combos ("ctrl+shift"): Carbon's hotkey API can't register
    // them, but CGEventSource state queries are permission-free — poll the
    // modifier flags and fire on a clean tap-and-release.
    if combo.is_modifier_only() {
        #[cfg(target_os = "macos")]
        {
            eprintln!("wrat daemon: listening for {combo_text} (modifier tap)");
            boot("listening");
            modifier_poll_loop(&combo);
        }
        #[cfg(not(target_os = "macos"))]
        return Err(format!(
            "modifier-only hotkeys ({combo_text}) are macOS-only for now — \
             add a key, e.g. {combo_text}+space"
        ));
    }

    let hotkey = to_hotkey(&combo)?;

    let manager = GlobalHotKeyManager::new().map_err(|e| format!("hotkey backend: {e}"))?;
    manager
        .register(hotkey)
        .map_err(|e| format!("could not register {combo_text}: {e} (already taken?)"))?;
    eprintln!("wrat daemon: listening for {combo_text}");

    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed {
            spawn_launcher();
        }
    }));

    // macOS delivers Carbon hotkey events to the *application* event target —
    // a bare CFRunLoopRun never dispatches them, it must be Carbon's
    // RunApplicationEventLoop (deprecated but alive and exactly right for a
    // headless hotkey daemon). Other platforms get an internal listener
    // thread from the crate, so the main thread just parks.
    #[cfg(target_os = "macos")]
    unsafe {
        RunApplicationEventLoop();
    }
    #[cfg(not(target_os = "macos"))]
    loop {
        std::thread::park();
    }
    #[allow(unreachable_code)]
    Ok(())
}

#[cfg(target_os = "macos")]
#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn RunApplicationEventLoop();
}

// ── modifier-only hotkey (macOS) ────────────────────────────────────────────
// CGEventSource *state queries* need no Input Monitoring / Accessibility
// permission (unlike event taps) — we only ever ask "is this key down right
// now", never observe the event stream.

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
}

#[cfg(target_os = "macos")]
fn modifier_poll_loop(combo: &Combo) -> ! {
    const COMBINED: i32 = 0; // kCGEventSourceStateCombinedSessionState
    const SHIFT: u64 = 0x0002_0000;
    const CTRL: u64 = 0x0004_0000;
    const ALT: u64 = 0x0008_0000;
    const CMD: u64 = 0x0010_0000;
    // Virtual keycodes that ARE modifiers — everything else counts as "the
    // user was typing a real shortcut, don't fire".
    const MOD_KEYCODES: [u16; 10] = [54, 55, 56, 57, 58, 59, 60, 61, 62, 63];

    let mut required: u64 = 0;
    if combo.shift {
        required |= SHIFT;
    }
    if combo.ctrl {
        required |= CTRL;
    }
    if combo.alt {
        required |= ALT;
    }
    if combo.cmd {
        required |= CMD;
    }
    let all = SHIFT | CTRL | ALT | CMD;

    let mut armed = false;
    let mut dirty = false;
    let mut armed_at = std::time::Instant::now();

    loop {
        // Poll gently when idle; tightly while the combo is held, so a real
        // key press during the hold (ctrl+shift+T, …) can't slip between
        // polls and cause a false trigger.
        std::thread::sleep(std::time::Duration::from_millis(if armed { 2 } else { 8 }));
        let flags = unsafe { CGEventSourceFlagsState(COMBINED) };
        let exact = (flags & all) == required;

        if exact && !armed {
            armed = true;
            dirty = false;
            armed_at = std::time::Instant::now();
        }
        if armed {
            // Any real key going down while held means this was a normal
            // shortcut — disarm the tap.
            if !dirty {
                for key in 0u16..127 {
                    if MOD_KEYCODES.contains(&key) {
                        continue;
                    }
                    if unsafe { CGEventSourceKeyState(COMBINED, key) } {
                        dirty = true;
                        break;
                    }
                }
            }
            if (flags & required) != required {
                // released (at least one of the pair went up); a deliberate
                // tap is 60ms..900ms with nothing else touched
                let held = armed_at.elapsed();
                if !dirty
                    && held >= std::time::Duration::from_millis(15)
                    && held < std::time::Duration::from_millis(1200)
                {
                    spawn_launcher();
                }
                armed = false;
            } else if !exact {
                // extra modifier joined in — not our tap
                dirty = true;
            }
        }
    }
}

fn spawn_launcher() {
    // A wrat window is already up: hand it the toggle (the app polls this file
    // every tick) and bring it back to the front. The window may be buried
    // behind whatever you were doing, so fronting it is the whole point of
    // tapping the key again.
    //
    // `open -a` goes through LaunchServices, which — unlike Apple Events —
    // needs no automation permission, so this works from a LaunchAgent.
    if instance_alive() {
        let _ = std::fs::write(toggle_path(), b"1");
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open")
                .args(["-a", "Terminal"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        return;
    }
    let cmd = launch_command();
    #[cfg(unix)]
    let _ = std::process::Command::new("sh").args(["-c", &cmd]).spawn();
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd").args(["/C", &cmd]).spawn();
}

// ── hotkey-instance handshake (shared with app.rs) ──────────────────────────

fn wrat_dir() -> std::path::PathBuf {
    let dir = dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn instance_path() -> std::path::PathBuf {
    wrat_dir().join("instance.pid")
}

pub fn toggle_path() -> std::path::PathBuf {
    wrat_dir().join("toggle")
}

pub fn mark_instance() {
    let _ = std::fs::write(instance_path(), std::process::id().to_string());
    let _ = std::fs::remove_file(toggle_path());
}

pub fn clear_instance() {
    let _ = std::fs::remove_file(instance_path());
    let _ = std::fs::remove_file(toggle_path());
}

/// True when the toggle file appeared since the last check (consumes it).
pub fn take_toggle() -> bool {
    let path = toggle_path();
    if path.exists() {
        let _ = std::fs::remove_file(path);
        true
    } else {
        false
    }
}

fn instance_alive() -> bool {
    let Ok(text) = std::fs::read_to_string(instance_path()) else {
        return false;
    };
    let Ok(pid) = text.trim().parse::<i32>() else {
        return false;
    };
    #[cfg(unix)]
    {
        unsafe { libc_kill(pid, 0) == 0 }
    }
    #[cfg(windows)]
    {
        // tasklist round-trip is fine at hotkey frequency
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}")])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }
}

fn to_hotkey(c: &Combo) -> Result<HotKey, String> {
    let mut mods = Modifiers::empty();
    if c.cmd {
        mods |= Modifiers::META;
    }
    if c.ctrl {
        mods |= Modifiers::CONTROL;
    }
    if c.alt {
        mods |= Modifiers::ALT;
    }
    if c.shift {
        mods |= Modifiers::SHIFT;
    }
    let code = key_code(&c.key).ok_or_else(|| format!("unsupported key '{}'", c.key))?;
    Ok(HotKey::new(Some(mods), code))
}

fn key_code(key: &str) -> Option<Code> {
    let k = key.to_lowercase();
    if k.len() == 1 {
        let ch = k.chars().next()?;
        if ch.is_ascii_alphabetic() {
            return code_from_name(&format!("Key{}", ch.to_ascii_uppercase()));
        }
        if ch.is_ascii_digit() {
            return code_from_name(&format!("Digit{ch}"));
        }
    }
    match k.as_str() {
        "space" => Some(Code::Space),
        "enter" | "return" => Some(Code::Enter),
        "tab" => Some(Code::Tab),
        "escape" | "esc" => Some(Code::Escape),
        "backspace" => Some(Code::Backspace),
        "minus" | "-" => Some(Code::Minus),
        "equal" | "=" => Some(Code::Equal),
        "comma" | "," => Some(Code::Comma),
        "period" | "." => Some(Code::Period),
        "slash" | "/" => Some(Code::Slash),
        "backquote" | "`" => Some(Code::Backquote),
        _ => {
            if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                if (1..=24).contains(&n) {
                    return code_from_name(&format!("F{n}"));
                }
            }
            None
        }
    }
}

fn code_from_name(name: &str) -> Option<Code> {
    use std::str::FromStr;
    Code::from_str(name).ok()
}

/// One daemon max: a pidfile with a liveness check.
/// Keep exactly one daemon alive.
///
/// The subtlety is `wrat service restart`: launchd SIGTERMs the old daemon and
/// starts the new one immediately, so for a moment both exist. A naive "pid in
/// the file is alive, therefore refuse to start" check loses that race — the
/// new daemon exits, launchd's KeepAlive restarts it, and it flaps. So wait
/// briefly for the previous one to go away, and only give up if it truly
/// outlives that grace period.
fn ensure_single_instance() -> Result<(), String> {
    let dir = dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat");
    let _ = std::fs::create_dir_all(&dir);
    let pidfile = dir.join("daemon.pid");

    #[cfg(unix)]
    if let Some(pid) = std::fs::read_to_string(&pidfile)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
    {
        if pid != std::process::id() as i32 {
            let alive = || unsafe { libc_kill(pid, 0) } == 0;
            if alive() {
                // Give the outgoing daemon up to ~1.5s to finish exiting.
                for _ in 0..30 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    if !alive() {
                        break;
                    }
                }
                if alive() {
                    return Err(format!("wrat daemon already running (pid {pid})"));
                }
            }
        }
    }

    std::fs::write(&pidfile, std::process::id().to_string())
        .map_err(|e| format!("could not write pidfile: {e}"))?;
    Ok(())
}

#[cfg(unix)]
extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}
