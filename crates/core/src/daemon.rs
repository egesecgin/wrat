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
use crate::onboard::Combo;

pub use crate::hotkeys::{combo_from_mask, held_modifiers, other_key_held};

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
            if cfg!(windows) {
                std::env::temp_dir().join("wrat-daemon.boot")
            } else {
                "/tmp/wrat-daemon.boot".into()
            },
            format!(
                "{stage} pid={} home={:?} data={:?}\n",
                std::process::id(),
                std::env::var("HOME").ok(),
                crate::folders::data_dir(),
            ),
        );
    };
    boot("start");
    crate::service::trim_log();
    #[cfg(windows)]
    if let Ok(log) = crate::service::log_path() {
        crate::win::leave_own_console(&log);
    }
    let cfg = Config::load();
    let bound = cfg.hotkeys();
    if bound.is_empty() {
        // Not a failure worth restarting for: exit clean, and the service
        // manager leaves us alone until a hotkey is set (which restarts us).
        eprintln!("wrat daemon: no hotkey configured, run `wrat setup` or set one in settings (s)");
        return Ok(());
    }
    let mut bindings: Vec<Binding> = Vec::new();
    for (text, source) in bound {
        // One slot with a typo in it is skipped (`listen` says so below); it
        // used to take every other hotkey down with it.
        let Some(combo) = Combo::parse(&text) else {
            continue;
        };
        bindings.push(Binding {
            combo,
            source,
            text,
        });
    }

    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_none() {
        return Err(
            "pure Wayland session, the compositor owns global hotkeys; bind your compositor \
             to the launch command instead (wrat setup writes it for you)"
                .into(),
        );
    }

    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        eprintln!(
            "wrat daemon: this is a Wayland session, hotkeys are only heard while an X11 window \
             has the focus; a compositor binding works everywhere (wrat setup)"
        );
    }

    boot("config-ok");
    ensure_single_instance()?;
    boot("single-instance-ok");

    for b in &bindings {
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
    drop(bindings);

    let listener = crate::hotkeys::listen(&cfg, |fired| match fired {
        crate::hotkeys::Fired::Press(source) => request(source),
        crate::hotkeys::Fired::Release => stop_held(),
        // The daemon registers none: those are the app's own, during a take.
        crate::hotkeys::Fired::Take(_) => {}
    })?;
    for note in &listener.skipped {
        eprintln!("wrat daemon: skipping {note}");
    }
    {
        let ptt = listener.push_to_talk_switch();
        let _ = std::thread::Builder::new()
            .name("wrat-config-watch".into())
            .spawn(move || watch_config(cfg, ptt));
    }
    if !listener.needs_event_loop {
        // Only modifier taps: their poll thread is all there is, and nothing
        // needs the main thread.
        loop {
            std::thread::park();
        }
    }

    // macOS delivers Carbon hotkey events to the *application* event target,
    // a bare CFRunLoopRun never dispatches them, it must be Carbon's
    // RunApplicationEventLoop (deprecated but alive and exactly right for a
    // headless hotkey daemon). Windows posts them as messages to the thread
    // that registered the keys, which is this one. X11 gets a listener thread
    // from the crate, so the main thread just parks.
    #[cfg(target_os = "macos")]
    unsafe {
        RunApplicationEventLoop();
    }
    #[cfg(windows)]
    crate::win::pump_messages();
    #[cfg(not(target_os = "macos"))]
    loop {
        std::thread::park();
    }
    #[allow(unreachable_code)]
    Ok(())
}

/// How often the daemon looks at the settings file: one stat, a read only
/// when it changed.
const CONFIG_WATCH: std::time::Duration = std::time::Duration::from_secs(2);

/// Follow the settings while running, so changing a shortcut or hold-to-talk
/// in the app or the terminal takes effect without a restart. Hold-to-talk
/// flips in place; a changed set of hotkeys means registering again, which
/// is done by starting this daemon afresh in the same process (see
/// `restart_self`), the one way that is safe while macOS's event loop owns
/// the main thread.
fn watch_config(mut cfg: Config, ptt: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::Ordering;
    let bound = cfg.hotkeys();
    loop {
        std::thread::sleep(CONFIG_WATCH);
        if !cfg.refresh() {
            continue;
        }
        if let Some(why) = cfg.load_error() {
            // A half-typed hand edit: keep what is registered until it parses.
            eprintln!("wrat daemon: settings not reloaded: {why}");
            continue;
        }
        let hold = cfg.push_to_talk();
        if ptt.swap(hold, Ordering::Relaxed) != hold {
            eprintln!(
                "wrat daemon: hold-to-talk {}",
                if hold { "on" } else { "off" }
            );
        }
        if cfg.hotkeys() != bound {
            eprintln!("wrat daemon: hotkeys changed, registering them again");
            restart_self();
        }
    }
}

/// Become a fresh daemon. On unix the process image is replaced, keeping the
/// pid, so the service manager, the pidfile and `daemon_alive` see no change;
/// the new image registers the hotkeys from the settings as they are now.
fn restart_self() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(&exe).args(&args).exec();
        eprintln!("wrat daemon: could not restart ({err}), keeping the old hotkeys");
    }
    #[cfg(not(unix))]
    {
        // The new one waits for this pid to go before it registers anything.
        let mut cmd = std::process::Command::new(&exe);
        match crate::child::quiet(cmd.args(&args))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => std::process::exit(0),
            Err(e) => eprintln!("wrat daemon: could not restart ({e}), keeping the old hotkeys"),
        }
    }
}

#[cfg(target_os = "macos")]
#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn RunApplicationEventLoop();
}

/// A hotkey fired. Either nudge the running instance or start one.
///
/// `source` pins the recording source for this one take ("desktop", "both");
/// None means the configured default.
fn request(source: Option<&str>) {
    // The native app is running: the press is for it, not for a terminal.
    if app_alive() {
        push_app_signal(&match source {
            Some(src) => format!("press {src}\n"),
            None => "press\n".to_string(),
        });
        return;
    }
    // No window needed: the app you are in is still in front.
    if source == Some(crate::hotkeys::PASTE_LAST) {
        std::thread::spawn(|| {
            if let Err(e) = crate::paste::paste_last(Config::load().keep_clipboard) {
                eprintln!("wrat daemon: {e}");
            }
        });
        return;
    }
    // Searching the history and the shortcut sheet are the native app's;
    // without it, nothing to do (and certainly no recording).
    if !crate::hotkeys::records(source) && source != Some(crate::hotkeys::MEETING) {
        return;
    }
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
            let _ = crate::child::spawn_detached(
                std::process::Command::new("open")
                    .args(["-a", crate::onboard::terminal_app()])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null()),
            );
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(window) = instance_window() {
            crate::paste::raise(&window);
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
    #[cfg(unix)]
    let _ = crate::child::spawn_detached(
        std::process::Command::new("sh").args(["-c", &crate::onboard::launch_command()]),
    );
    // A new console opens in whatever terminal Windows is set to use, so there
    // is no terminal to look for and no shell to quote the path for.
    #[cfg(windows)]
    if let Some(exe) = crate::folders::own_exe() {
        use std::os::windows::process::CommandExt;
        let _ = crate::child::spawn_detached(
            std::process::Command::new(exe)
                .arg("--hotkey")
                .creation_flags(crate::win::CREATE_NEW_CONSOLE),
        );
    }
}

/// Push-to-talk released: tell the instance to finish.
///
/// The hold may have been what launched wrat in the first place, and a signal
/// written before the app is up gets cleared as stale when it starts, so wait
/// (briefly) for the instance to exist before writing.
fn stop_held() {
    if app_alive() {
        push_app_signal("release\n");
        return;
    }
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
    // Asked for many times a second by whoever watches for signals: make the
    // folder once, not on every look.
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = crate::folders::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("wrat");
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
    .clone()
}

fn instance_path() -> std::path::PathBuf {
    wrat_dir().join("instance.pid")
}

/// The window the running instance is shown in, where it knows.
#[cfg(not(target_os = "macos"))]
fn instance_window_path() -> std::path::PathBuf {
    wrat_dir().join("instance-window")
}

#[cfg(not(target_os = "macos"))]
fn instance_window() -> Option<String> {
    let text = std::fs::read_to_string(instance_window_path()).ok()?;
    Some(text.trim().to_string()).filter(|w| !w.is_empty())
}

fn signal_path() -> std::path::PathBuf {
    wrat_dir().join("signal")
}

fn pending_source_path() -> std::path::PathBuf {
    wrat_dir().join("pending-source")
}

// ── handing presses to the native app ───────────────────────────────────────
// Two listeners on one hotkey would both fire: a terminal window opening while
// the app records. So there is only ever one. While this daemon runs, the app
// registers nothing and reads what the daemon heard from a file; without a
// daemon, the app listens for itself.

fn app_pid_path() -> std::path::PathBuf {
    wrat_dir().join("app.pid")
}

fn app_signal_path() -> std::path::PathBuf {
    wrat_dir().join("app-signal")
}

/// The native app announces itself (and takes over hotkey presses).
pub fn mark_app() {
    let _ = std::fs::write(app_pid_path(), std::process::id().to_string());
    let _ = std::fs::remove_file(app_signal_path());
}

pub fn clear_app() {
    let _ = std::fs::remove_file(app_pid_path());
    let _ = std::fs::remove_file(app_signal_path());
}

fn pid_in(path: std::path::PathBuf) -> Option<i32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn app_alive() -> bool {
    pid_in(app_pid_path()).is_some_and(is_wrat)
}

/// Is a hotkey daemon running right now? (The app asks before listening.)
pub fn daemon_alive() -> bool {
    pid_in(wrat_dir().join("daemon.pid"))
        .is_some_and(|pid| pid != std::process::id() as i32 && is_wrat(pid))
}

/// End the running daemon, if there is one. Only Windows needs this: launchd
/// and systemd stop their own.
#[cfg(windows)]
pub fn stop() -> bool {
    pid_in(wrat_dir().join("daemon.pid"))
        .filter(|pid| *pid != std::process::id() as i32 && is_wrat(*pid))
        .is_some_and(|pid| crate::win::stop(pid as u32))
}

/// Hand this launch to the window that is already open, as the daemon would.
/// For Wayland, where the compositor starts `wrat --hotkey` on every press and
/// no daemon stands in between: the second press has to stop the take, not
/// open another window. False when there is no window to hand it to.
/// `source` is what the press is for, as in `Signal::Toggle`.
pub fn hand_over(source: Option<&str>) -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() || !instance_alive() {
        return false;
    }
    push_signal(&Signal::Toggle(source.map(str::to_string)));
    true
}

fn push_app_signal(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(app_signal_path())
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// What the daemon heard for the app since the last call (consumes it).
pub fn take_app_signals() -> Vec<crate::hotkeys::Fired> {
    let path = app_signal_path();
    if !path.exists() {
        return Vec::new();
    }
    let Some(text) = take_file(&path) else {
        return Vec::new();
    };
    parse_app_signals(&text)
}

/// The presses and releases in what the daemon wrote for the app, in order.
pub fn parse_app_signals(text: &str) -> Vec<crate::hotkeys::Fired> {
    use crate::hotkeys::Fired;
    text.lines()
        .filter_map(|line| match line.trim() {
            "release" => Some(Fired::Release),
            "press" => Some(Fired::Press(None)),
            other => {
                let pin = other.strip_prefix("press ")?.trim();
                let pin = crate::hotkeys::PINS.iter().find(|p| **p == pin)?;
                Some(Fired::Press(Some(*pin)))
            }
        })
        .collect()
}

/// Read a signal file and consume it. Reading and then removing lost any line
/// the daemon appended in between (a push-to-talk release landing right after
/// its press). Renaming first takes the file as one piece: later appends start
/// a fresh file, and what was renamed is read and deleted at leisure.
fn take_file(path: &std::path::Path) -> Option<String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let name = path.file_name()?.to_string_lossy();
    let taken = path.with_file_name(format!(
        "{name}.{}-{}.taking",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::rename(path, &taken).ok()?;
    let text = std::fs::read_to_string(&taken).ok();
    let _ = std::fs::remove_file(&taken);
    text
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
    let Some(text) = take_file(&signal_path()) else {
        return Vec::new();
    };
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
    #[cfg(not(target_os = "macos"))]
    let _ = std::fs::write(
        instance_window_path(),
        crate::paste::own_window().unwrap_or_default(),
    );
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
    #[cfg(not(target_os = "macos"))]
    let _ = std::fs::remove_file(instance_window_path());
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

#[cfg(windows)]
fn is_wrat(pid: i32) -> bool {
    crate::win::is_wrat(pid as u32)
}

fn instance_alive() -> bool {
    pid_in(instance_path()).is_some_and(is_wrat)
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
    let dir = crate::folders::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat");
    let _ = std::fs::create_dir_all(&dir);
    let pidfile = dir.join("daemon.pid");

    if let Some(pid) = pid_in(pidfile.clone()) {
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

#[cfg(test)]
mod tests {
    /// Every hotkey the settings can hold reaches the native app as itself.
    #[test]
    fn every_pin_survives_the_signal_file() {
        use crate::hotkeys::{Fired, PINS};
        let mut cfg = crate::config::Config::default();
        let slots = [
            &mut cfg.hotkey_desktop,
            &mut cfg.hotkey_both,
            &mut cfg.hotkey_command,
            &mut cfg.hotkey_search,
            &mut cfg.hotkey_sheet,
            &mut cfg.hotkey_note,
            &mut cfg.hotkey_paste_last,
            &mut cfg.hotkey_meeting,
        ];
        assert_eq!(slots.len(), PINS.len());
        for (i, slot) in slots.into_iter().enumerate() {
            *slot = Some(format!("f{}", i + 1));
        }
        for (_, pin) in cfg.hotkeys() {
            let pin = pin.unwrap();
            assert_eq!(
                super::parse_app_signals(&format!("press {pin}\n")),
                vec![Fired::Press(Some(pin))]
            );
        }
        assert!(super::parse_app_signals("pres\npress nonsense\nx\n").is_empty());
    }

    #[test]
    fn taking_a_signal_file_consumes_it_whole() {
        let dir = std::env::temp_dir().join(format!("wrat-signal-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("signal");
        std::fs::write(&path, "toggle\nstop\n").unwrap();
        assert_eq!(super::take_file(&path).as_deref(), Some("toggle\nstop\n"));
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "the renamed copy is deleted too"
        );
        assert_eq!(super::take_file(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
