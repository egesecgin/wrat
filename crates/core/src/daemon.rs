//! `wrat daemon`, tiny resident process that owns the OS-wide hotkeys and
//! summons a terminal running `wrat --hotkey` when one fires.
//!
//! Up to three hotkeys are bound at once: the main one records whatever the
//! source setting says, and two optional ones pin the source for that single
//! recording (system audio, mic+system). Every hotkey also does push-to-talk:
//! tap it to toggle, or hold it and the recording lasts exactly as long as
//! your fingers do.
//!
//! Backends (via the global-hotkey crate): Carbon RegisterEventHotKey on
//! macOS (no accessibility permission needed), RegisterHotKey on Windows,
//! XGrabKey on X11. Wayland compositors own their hotkeys, there the
//! onboarding writes a compositor binding instead and this daemon isn't used.

use crate::config::Config;
use crate::onboard::{launch_command, Combo};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// Hold a hotkey at least this long and it counts as push-to-talk rather than
/// a tap. Long enough that a deliberate tap never trips it, short enough that
/// holding it feels immediate.
const PTT_HOLD: std::time::Duration = std::time::Duration::from_millis(350);

/// One bound hotkey: the combo, the source it pins (None = whatever the
/// source setting says), and the text it was parsed from, for log lines.
struct Binding {
    combo: Combo,
    source: Option<&'static str>,
    text: String,
}

pub fn run() -> Result<(), String> {
    // Breadcrumb: launchd gives an agent no terminal, so if the daemon dies
    // early the only evidence is this file. Cheap, and it has already paid for
    // itself once.
    // Startup tracing for "the hotkey does nothing" reports. Off unless
    // WRAT_TRACE is set, and deliberately written to an absolute path that
    // doesn't depend on HOME, the point is to work when the environment is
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
    crate::service::trim_log();
    let cfg = Config::load();
    let bound = cfg.hotkeys();
    if bound.is_empty() {
        // Not a failure worth restarting for: exit clean, and the service
        // manager leaves us alone until a hotkey is set (which restarts us).
        eprintln!("wrat daemon: no hotkey configured, run `wrat setup` or set one in settings (s)");
        return Ok(());
    }
    let ptt = cfg.push_to_talk();
    let mut bindings: Vec<Binding> = Vec::new();
    for (text, source) in bound {
        let combo = Combo::parse(&text)
            .ok_or_else(|| format!("could not parse hotkey '{text}'"))?;
        bindings.push(Binding { combo, source, text });
    }

    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_none() {
        return Err(
            "pure Wayland session, the compositor owns global hotkeys; bind your compositor \
             to the launch command instead (wrat setup writes it for you)"
                .into(),
        );
    }

    boot("config-ok");
    ensure_single_instance()?;
    boot("single-instance-ok");

    // Two kinds of binding, and a config can mix them freely.
    //
    // Modifier-only combos ("ctrl+shift") can't go through Carbon's hotkey API
    // at all, but CGEventSource state queries are permission-free, so those
    // are polled on their own thread. Everything with a real key registers
    // normally and arrives as press/release events.
    let (taps, keyed): (Vec<Binding>, Vec<Binding>) =
        bindings.into_iter().partition(|b| b.combo.is_modifier_only());

    // Wayland doesn't let anyone read the keyboard state, by design.
    if !taps.is_empty() && keys::modifiers().is_none() {
        let text = &taps[0].text;
        return Err(format!(
            "modifier-only hotkeys ({text}) can't work here, add a key, e.g. {text}+space"
        ));
    }

    for b in taps.iter().chain(keyed.iter()) {
        let how = if b.combo.is_modifier_only() {
            "modifier tap"
        } else {
            "key"
        };
        match b.source {
            Some(src) => eprintln!("wrat daemon: listening for {} ({how}, {src})", b.text),
            None => eprintln!("wrat daemon: listening for {} ({how})", b.text),
        }
    }
    boot("listening");

    let have_taps = !taps.is_empty();
    if have_taps {
        if keyed.is_empty() {
            // Nothing else needs the main thread.
            modifier_poll_loop(taps, ptt);
        }
        std::thread::spawn(move || modifier_poll_loop(taps, ptt));
    }

    if keyed.is_empty() {
        unreachable!("the poll loop above never returns");
    }

    let manager = GlobalHotKeyManager::new().map_err(|e| format!("hotkey backend: {e}"))?;
    // id -> source override, so the handler knows which hotkey fired.
    //
    // Each registration stands alone: one combo another app already owns must
    // not take the working ones (and the modifier-tap thread) down with it,
    // and exiting here would just have launchd restart us into the same
    // failure forever.
    let mut sources: Vec<(u32, Option<&'static str>)> = Vec::new();
    for b in &keyed {
        let registered = to_hotkey(&b.combo).and_then(|hotkey| {
            manager
                .register(hotkey)
                .map(|()| hotkey.id())
                .map_err(|e| format!("{e} (already taken?)"))
        });
        match registered {
            Ok(id) => sources.push((id, b.source)),
            Err(e) => eprintln!("wrat daemon: skipping {}: {e}", b.text),
        }
    }
    if sources.is_empty() && !have_taps {
        return Err("none of the configured hotkeys could be registered".into());
    }

    // Press starts, release only matters if you held it: that single rule
    // gives tap-to-toggle and hold-to-talk without a timer. A tap's release
    // does nothing, so the recording keeps running until the next tap; a long
    // hold's release finishes it.
    // The handler has to be Fn, and it has to remember when each key went
    // down, so the press times live behind a lock.
    let held: std::sync::Mutex<Vec<(u32, std::time::Instant)>> =
        std::sync::Mutex::new(Vec::new());
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        let source = sources
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, s)| *s)
            .unwrap_or(None);
        match event.state {
            HotKeyState::Pressed => {
                if let Ok(mut down) = held.lock() {
                    down.retain(|(id, _)| *id != event.id);
                    down.push((event.id, std::time::Instant::now()));
                }
                request(source);
            }
            HotKeyState::Released => {
                let since = held.lock().ok().and_then(|mut down| {
                    down.iter()
                        .position(|(id, _)| *id == event.id)
                        .map(|i| down.remove(i).1.elapsed())
                });
                if ptt && since.map(|d| d >= PTT_HOLD).unwrap_or(false) {
                    stop_held();
                }
            }
        }
    }));

    // macOS delivers Carbon hotkey events to the *application* event target,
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
// Polling key *state* needs no Input Monitoring / Accessibility permission
// (unlike event taps or hooks), we only ever ask "is this key down right now",
// never observe the event stream. Same idea on all three: CGEventSource on
// macOS, GetAsyncKeyState on Windows, XQueryKeymap on X11.

const SHIFT: u64 = 1;
const CTRL: u64 = 2;
const ALT: u64 = 4;
const CMD: u64 = 8;

#[cfg(target_os = "macos")]
mod keys {
    use super::{ALT, CMD, CTRL, SHIFT};

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state: i32) -> u64;
        fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    }
    const COMBINED: i32 = 0; // kCGEventSourceStateCombinedSessionState

    pub fn modifiers() -> Option<u64> {
        let flags = unsafe { CGEventSourceFlagsState(COMBINED) };
        let mut mask = 0;
        for (bit, ours) in [(0x0002_0000, SHIFT), (0x0004_0000, CTRL), (0x0008_0000, ALT), (0x0010_0000, CMD)] {
            if flags & bit != 0 {
                mask |= ours;
            }
        }
        Some(mask)
    }

    /// Is a non-modifier key down? Asks about every keycode, so callers keep
    /// this off the fast path.
    pub fn other_key_down() -> bool {
        const MOD_KEYCODES: [u16; 10] = [54, 55, 56, 57, 58, 59, 60, 61, 62, 63];
        (0u16..127)
            .filter(|k| !MOD_KEYCODES.contains(k))
            .any(|k| unsafe { CGEventSourceKeyState(COMBINED, k) })
    }
}

#[cfg(target_os = "windows")]
mod keys {
    use super::{ALT, CMD, CTRL, SHIFT};

    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    fn down(key: i32) -> bool {
        unsafe { GetAsyncKeyState(key) as u16 & 0x8000 != 0 }
    }

    pub fn modifiers() -> Option<u64> {
        let mut mask = 0;
        for (vk, ours) in [(0x10, SHIFT), (0x11, CTRL), (0x12, ALT), (0x5B, CMD), (0x5C, CMD)] {
            if down(vk) {
                mask |= ours;
            }
        }
        Some(mask)
    }

    pub fn other_key_down() -> bool {
        // Everything except the mouse buttons, the generic and left/right
        // modifier codes and the windows keys.
        (0x08..0xFE)
            .filter(|vk| !matches!(*vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5))
            .any(down)
    }
}

/// X11 through a runtime-loaded libX11, so a Wayland-only or headless machine
/// doesn't fail to start over a library it would never use.
#[cfg(target_os = "linux")]
mod keys {
    use super::{ALT, CMD, CTRL, SHIFT};
    use std::ffi::{c_char, c_int, c_ulong, c_void};
    use std::sync::OnceLock;

    extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    struct X {
        display: usize,
        query: extern "C" fn(*mut c_void, *mut [u8; 32]) -> c_int,
        /// Keycodes of each modifier (left and right).
        mods: [(u8, u64); 8],
    }

    fn x() -> Option<&'static X> {
        static CONN: OnceLock<Option<X>> = OnceLock::new();
        CONN.get_or_init(|| unsafe {
            let lib = dlopen(c"libX11.so.6".as_ptr(), 2);
            if lib.is_null() {
                return None;
            }
            let open = dlsym(lib, c"XOpenDisplay".as_ptr());
            let query = dlsym(lib, c"XQueryKeymap".as_ptr());
            let code = dlsym(lib, c"XKeysymToKeycode".as_ptr());
            if open.is_null() || query.is_null() || code.is_null() {
                return None;
            }
            let open: extern "C" fn(*const c_char) -> *mut c_void = std::mem::transmute(open);
            let code: extern "C" fn(*mut c_void, c_ulong) -> u8 = std::mem::transmute(code);
            let display = open(std::ptr::null());
            if display.is_null() {
                return None;
            }
            let of = |sym: c_ulong| code(display, sym);
            Some(X {
                display: display as usize,
                query: std::mem::transmute::<*mut c_void, extern "C" fn(*mut c_void, *mut [u8; 32]) -> c_int>(query),
                mods: [
                    (of(0xffe1), SHIFT), (of(0xffe2), SHIFT),
                    (of(0xffe3), CTRL), (of(0xffe4), CTRL),
                    (of(0xffe9), ALT), (of(0xffea), ALT),
                    (of(0xffeb), CMD), (of(0xffec), CMD),
                ],
            })
        })
        .as_ref()
    }

    fn keymap(x: &X) -> [u8; 32] {
        let mut map = [0u8; 32];
        (x.query)(x.display as *mut c_void, &mut map);
        map
    }

    pub fn modifiers() -> Option<u64> {
        let x = x()?;
        let map = keymap(x);
        let down = |code: u8| map[code as usize / 8] & (1 << (code % 8)) != 0;
        Some(x.mods.iter().filter(|(c, _)| down(*c)).fold(0, |m, (_, bit)| m | bit))
    }

    pub fn other_key_down() -> bool {
        let Some(x) = x() else { return false };
        let mut map = keymap(x);
        for (code, _) in x.mods {
            map[code as usize / 8] &= !(1 << (code % 8));
        }
        map.iter().any(|b| *b != 0)
    }
}

/// Which modifiers are held right now, where the OS lets us ask without any
/// permission. None on Wayland, which by design doesn't.
pub fn held_modifiers() -> Option<u64> {
    keys::modifiers()
}

/// Is a key other than a modifier down right now?
pub fn other_key_held() -> bool {
    keys::other_key_down()
}

pub fn combo_from_mask(mask: u64) -> Combo {
    Combo {
        cmd: mask & CMD != 0,
        ctrl: mask & CTRL != 0,
        alt: mask & ALT != 0,
        shift: mask & SHIFT != 0,
        key: String::new(),
    }
}

fn modifier_poll_loop(bindings: Vec<Binding>, ptt: bool) -> ! {
    // Modifier mask per binding, worked out once.
    let wanted: Vec<(u64, Option<&'static str>)> = bindings
        .iter()
        .map(|b| {
            let mut mask = 0u64;
            if b.combo.shift {
                mask |= SHIFT;
            }
            if b.combo.ctrl {
                mask |= CTRL;
            }
            if b.combo.alt {
                mask |= ALT;
            }
            if b.combo.cmd {
                mask |= CMD;
            }
            (mask, b.source)
        })
        .collect();

    // Which binding is currently held, if any, and what has happened to it.
    let mut armed: Option<(u64, Option<&'static str>)> = None;
    let mut dirty = false;
    let mut fired = false;
    let mut armed_at = std::time::Instant::now();
    let mut last_scan = std::time::Instant::now();

    loop {
        // Poll gently when idle; tightly while a combo is held, so a real key
        // press during the hold (ctrl+shift+T, …) can't slip between polls and
        // cause a false trigger.
        std::thread::sleep(std::time::Duration::from_millis(if armed.is_some() {
            2
        } else {
            8
        }));
        let held = keys::modifiers().unwrap_or(0);

        if armed.is_none() {
            if let Some(&(mask, source)) = wanted.iter().find(|(mask, _)| *mask == held) {
                armed = Some((mask, source));
                dirty = false;
                fired = false;
                armed_at = std::time::Instant::now();
                last_scan = armed_at;
            }
        }
        let Some((mask, source)) = armed else { continue };

        // Any real key going down while held means this was a normal shortcut,
        // disarm the tap. The scan asks about every non-modifier keycode, so
        // it is far too expensive to run on every 2 ms poll; a key involved in
        // a shortcut stays down for tens of milliseconds, so 16 ms is plenty.
        if !dirty && last_scan.elapsed() >= std::time::Duration::from_millis(16) {
            last_scan = std::time::Instant::now();
            dirty = keys::other_key_down();
        }

        if (held & mask) != mask {
            // Released (at least one of the pair went up).
            let for_how_long = armed_at.elapsed();
            if fired {
                // Push-to-talk: it has been recording since the hold began.
                stop_held();
            } else if !dirty
                && for_how_long >= std::time::Duration::from_millis(15)
                && for_how_long < std::time::Duration::from_millis(1200)
            {
                request(source);
            }
            armed = None;
        } else if held != mask {
            // Extra modifier joined in, not our tap.
            dirty = true;
        } else if ptt && !fired && !dirty && armed_at.elapsed() >= PTT_HOLD {
            // Still down past the hold threshold: start recording now and let
            // the release end it.
            fired = true;
            request(source);
        }
    }
}

/// A hotkey fired. Either nudge the running instance or start one.
///
/// `source` pins the recording source for this one take ("desktop", "both");
/// None means the configured default.
fn request(source: Option<&str>) {
    // Before anything takes focus: this is where the transcript should go back
    // to if auto-paste is on.
    crate::paste::remember_front_app();
    // A wrat window is already up: hand it a toggle (the app drains the signal
    // file every tick) and bring it back to the front. The window may be
    // buried behind whatever you were doing, so fronting it is the whole point
    // of tapping the key again.
    //
    // `open -a` goes through LaunchServices, which, unlike Apple Events, needs
    // no automation permission, so this works from a LaunchAgent.
    if instance_alive() {
        push_signal(&Signal::Toggle(source.map(|s| s.to_string())));
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open")
                .args(["-a", crate::onboard::terminal_app()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        return;
    }
    // Fresh launch. The source can't ride on the command line (the launcher
    // script is generated once and shared), so it is left in a file the
    // starting instance picks up before it opens the mic.
    match source {
        Some(src) => {
            let _ = std::fs::write(pending_source_path(), src);
        }
        None => {
            let _ = std::fs::remove_file(pending_source_path());
        }
    }
    let cmd = launch_command();
    #[cfg(unix)]
    let _ = std::process::Command::new("sh").args(["-c", &cmd]).spawn();
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd").args(["/C", &cmd]).spawn();
}

/// Push-to-talk released: tell the instance to finish.
///
/// The hold may have been what launched wrat in the first place, and a signal
/// written before the app is up gets cleared as stale when it starts, so wait
/// (briefly) for the instance to exist before writing.
fn stop_held() {
    for _ in 0..40 {
        if instance_alive() {
            push_signal(&Signal::Stop);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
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

fn signal_path() -> std::path::PathBuf {
    wrat_dir().join("signal")
}

fn pending_source_path() -> std::path::PathBuf {
    wrat_dir().join("pending-source")
}

/// What a hotkey asked the running instance to do.
pub enum Signal {
    /// Start if idle, finish if recording. `Some(src)` pins the source for
    /// this take ("desktop" / "both").
    Toggle(Option<String>),
    /// A held hotkey was released: finish now, never start.
    Stop,
}

/// Append, never overwrite: a push-to-talk release can land one tick after the
/// start that preceded it, and losing either half strands the recording.
fn push_signal(sig: &Signal) {
    use std::io::Write;
    let line = match sig {
        Signal::Toggle(Some(src)) => format!("toggle {src}\n"),
        Signal::Toggle(None) => "toggle\n".to_string(),
        Signal::Stop => "stop\n".to_string(),
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(signal_path())
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Everything the daemon has asked for since the last check (consumes it).
pub fn take_signals() -> Vec<Signal> {
    // Signals are for whoever holds the instance pidfile. Every running window
    // used to drain this file, so with two open (the hotkey one, and one from
    // the app launcher or a shell) they raced for each tap: half the time the
    // buried window won, opened the mic behind your back and saved its stale
    // settings over the newer ones.
    let mine = std::fs::read_to_string(instance_path())
        .ok()
        .and_then(|t| t.trim().parse::<u32>().ok())
        == Some(std::process::id());
    if !mine {
        return Vec::new();
    }
    let path = signal_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let _ = std::fs::remove_file(&path);
    text.lines()
        .filter_map(|line| match line.trim() {
            "" => None,
            "stop" => Some(Signal::Stop),
            "toggle" => Some(Signal::Toggle(None)),
            rest => rest
                .strip_prefix("toggle ")
                .map(|src| Signal::Toggle(Some(src.trim().to_string()))),
        })
        .collect()
}

/// The source a fresh hotkey launch asked for, if any (consumes it).
pub fn take_pending_source() -> Option<String> {
    let path = pending_source_path();
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let name = text.trim().to_string();
    (!name.is_empty()).then_some(name)
}

pub fn mark_instance() {
    let _ = std::fs::write(instance_path(), std::process::id().to_string());
    // Anything queued before we existed was meant for a previous instance.
    let _ = std::fs::remove_file(signal_path());
}

pub fn clear_instance() {
    // Only if it is still ours: a newer window may have claimed it since, and
    // deleting its pidfile made the next hotkey tap open yet another window.
    let ours = std::fs::read_to_string(instance_path())
        .ok()
        .and_then(|t| t.trim().parse::<u32>().ok())
        == Some(std::process::id());
    if !ours {
        return;
    }
    let _ = std::fs::remove_file(instance_path());
    let _ = std::fs::remove_file(signal_path());
    let _ = std::fs::remove_file(pending_source_path());
}

/// Is anything running under this pid?
#[cfg(target_os = "macos")]
pub fn pid_alive(pid: i32) -> bool {
    unsafe { libc_kill(pid, 0) == 0 }
}

/// Is `pid` a running wrat? A bare kill(pid, 0) only says "something has this
/// pid", and pidfiles outlive reboots: after one, the stale number belongs to
/// some other process, and trusting it either wedged the daemon at startup
/// or swallowed every hotkey tap as a toggle for a window that isn't there.
#[cfg(unix)]
fn is_wrat(pid: i32) -> bool {
    if unsafe { libc_kill(pid, 0) } != 0 {
        return false;
    }
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("wrat"))
        .unwrap_or(true) // no ps: fall back to the old liveness-only answer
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
        is_wrat(pid)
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
/// the file is alive, therefore refuse to start" check loses that race, the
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
            let alive = || is_wrat(pid);
            if alive() {
                // Give the outgoing daemon up to ~1.5s to finish exiting.
                for _ in 0..30 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    if !alive() {
                        break;
                    }
                }
                if alive() {
                    // A healthy daemon already holds the hotkeys. Exiting here
                    // is what the service manager is told to undo: launchd's
                    // KeepAlive restarted us every ten seconds, each restart
                    // logged a line and exited again, and that ran for days
                    // (tens of thousands of lines in daemon.log). So stand by
                    // instead: say it once, sleep, and take over if the other
                    // one ever goes away.
                    eprintln!("wrat daemon: another daemon is running (pid {pid}), standing by");
                    while alive() {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                    }
                    eprintln!("wrat daemon: pid {pid} is gone, taking over");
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
