//! Listening for the global hotkeys, wherever wrat runs: the terminal's
//! `wrat daemon`, or inside the native app, which needs no daemon at all.
//!
//! Two kinds of binding, and a config can mix them freely. Modifier-only combos
//! ("ctrl+shift") can't go through the OS hotkey API at all, but asking "is
//! this key down right now" is permission-free everywhere, so those are polled
//! on their own thread. Everything with a real key registers normally and
//! arrives as press/release events.
//!
//! Every hotkey also does push-to-talk: tap it to toggle, or hold it and the
//! recording lasts exactly as long as your fingers do.

use crate::config::Config;
use crate::onboard::Combo;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// Hold a hotkey at least this long and it counts as push-to-talk rather than
/// a tap. Long enough that a deliberate tap never trips it, short enough that
/// holding it feels immediate.
const PTT_HOLD: std::time::Duration = std::time::Duration::from_millis(350);

/// How soon after letting go of a held shortcut a tap still locks the take
/// on. The tap of a modifier-only shortcut is only known when it is let go,
/// so this has room for the tap itself as well as the gap before it.
pub const LOCK_WINDOW: std::time::Duration = std::time::Duration::from_millis(450);

/// Hands-free lock. Hold the shortcut to talk; let go and tap it again at
/// once, and the take keeps going on its own until the next press. Made of
/// presses and releases alone, so it works the same whether they come
/// straight from the system or through the daemon, for any kind of shortcut,
/// and nothing extra is typed into the app in front.
///
/// The front-end feeds it what happens to a take that is recording and acts
/// on the answers; with the lock off it stops on every release, as before.
#[derive(Debug, Default)]
pub struct Latch {
    /// A held take was let go then, and may yet be locked.
    let_go: Option<std::time::Instant>,
    /// Locked on: let-goes mean nothing, the next press stops.
    locked: bool,
}

impl Latch {
    /// A held shortcut was let go while recording. True: stop now. With the
    /// lock on, the stop waits `LOCK_WINDOW` for a tap (see `due`).
    pub fn release(&mut self, lock: bool, now: std::time::Instant) -> bool {
        if self.locked {
            return false;
        }
        if !lock {
            return true;
        }
        self.let_go = Some(now);
        false
    }

    /// A press while recording. True: it was the tap right after letting go,
    /// and the take is now locked on. False: an ordinary press, which stops.
    pub fn press(&mut self, now: std::time::Instant) -> bool {
        match self.let_go.take() {
            Some(at) if now.saturating_duration_since(at) <= LOCK_WINDOW => {
                self.locked = true;
                true
            }
            _ => false,
        }
    }

    /// The let-go has waited long enough with no tap: stop now (once).
    pub fn due(&mut self, now: std::time::Instant) -> bool {
        if self
            .let_go
            .is_some_and(|at| now.saturating_duration_since(at) > LOCK_WINDOW)
        {
            self.let_go = None;
            return true;
        }
        false
    }

    /// Waiting to see whether a tap follows a let-go.
    pub fn waiting(&self) -> bool {
        self.let_go.is_some()
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    /// A new take, or the end of one.
    pub fn reset(&mut self) {
        *self = Latch::default();
    }
}

/// The source a "Search history" hotkey fires with. It records nothing: it
/// brings up the history, so it is a press and never a push-to-talk release.
pub const SEARCH: &str = "search";

/// The source a "Show shortcuts" hotkey fires with: the native app's sheet
/// of every shortcut. Like `SEARCH`, it records nothing.
pub const SHEET: &str = "shortcuts";

/// The source a "Take a note" hotkey fires with: a take like any other, from
/// the configured source, that goes to the notes file (`notes::append`).
pub const NOTE: &str = "note";

/// The source a "Paste last" hotkey fires with. It records nothing.
pub const PASTE_LAST: &str = "paste-last";

/// The source the "Meeting" hotkey fires with: one press starts it, the next
/// finishes it. Never held.
pub const MEETING: &str = "meeting";

/// A hotkey with this source starts and stops takes; the others (`SEARCH`,
/// `SHEET`, `PASTE_LAST`, `MEETING`) do one thing and are never a push-to-talk release.
pub fn records(source: Option<&str>) -> bool {
    !matches!(
        source,
        Some(SEARCH) | Some(SHEET) | Some(PASTE_LAST) | Some(MEETING)
    )
}

/// Every source a hotkey can fire with besides the plain one.
pub(crate) const PINS: [&str; 8] = [
    "desktop", "both", "command", SEARCH, SHEET, NOTE, PASTE_LAST, MEETING,
];

/// What a during-a-take shortcut does (see `config::TakeKeys`). The same
/// actions the terminal app has keys for while it records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeKey {
    /// Stop and transcribe.
    Stop,
    /// Throw the take away.
    Cancel,
    /// Mark the take to be cleaned up, or unmark it (`CleanMode::Key`).
    Clean,
    /// The next view.
    View,
    /// The next colors.
    Colors,
    /// Bring up the app's window.
    Open,
    /// Bring up the history.
    History,
}

/// Every during-a-take action, in the order they are shown: the action,
/// its id, and what it is called.
pub const TAKE_KEYS: [(TakeKey, &str, &str); 7] = [
    (TakeKey::Clean, "clean", "Clean this take"),
    (TakeKey::Stop, "stop", "Stop and transcribe"),
    (TakeKey::Cancel, "cancel", "Discard the take"),
    (TakeKey::View, "view", "Next view"),
    (TakeKey::Colors, "colors", "Next colors"),
    (TakeKey::Open, "open", "Open wrat"),
    (TakeKey::History, "history", "Search history"),
];

impl TakeKey {
    pub fn id(self) -> &'static str {
        TAKE_KEYS
            .iter()
            .find(|(k, ..)| *k == self)
            .map_or("", |(_, id, _)| id)
    }

    pub fn label(self) -> &'static str {
        TAKE_KEYS
            .iter()
            .find(|(k, ..)| *k == self)
            .map_or("", |(.., label)| label)
    }
}

/// The during-a-take shortcuts a take should listen for right now: those
/// set, the clean one only while it means something (`polish::clean_on_key`),
/// none that is also a global hotkey (that one is the global's), and none
/// without a real key (a bare modifier is watched for, not registered).
pub fn take_keys_for(cfg: &Config) -> Vec<(Combo, TakeKey)> {
    let global: Vec<String> = cfg
        .hotkeys()
        .iter()
        .filter_map(|(c, _)| Combo::parse(c))
        .map(|c| c.canonical())
        .collect();
    let mut out: Vec<(Combo, TakeKey)> = Vec::new();
    for (key, ..) in TAKE_KEYS {
        if key == TakeKey::Clean && !crate::polish::clean_on_key(cfg) {
            continue;
        }
        let Some(combo) = cfg.take_keys.get(key).as_deref().and_then(Combo::parse) else {
            continue;
        };
        if combo.is_modifier_only()
            || global.contains(&combo.canonical())
            || out.iter().any(|(c, _)| c.canonical() == combo.canonical())
        {
            continue;
        }
        out.push((combo, key));
    }
    out
}

/// What a hotkey did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fired {
    /// Pressed (or tapped): start if idle, finish if recording. `Some(src)`
    /// pins the source for this take ("desktop", "both"), or says what else
    /// the press is for ("command", `NOTE`, `SEARCH`, `SHEET`, `PASTE_LAST`, `MEETING`).
    Press(Option<&'static str>),
    /// A held hotkey was let go: finish now, never start.
    Release,
    /// A during-a-take shortcut was pressed.
    Take(TakeKey),
}

type Handler = Arc<dyn Fn(Fired) + Send + Sync>;
/// Registered hotkey ids and the source each fires with.
type Sources = Arc<std::sync::Mutex<Vec<(u32, Option<&'static str>)>>>;
/// Registered during-a-take shortcut ids and what each does.
type Takes = Arc<std::sync::Mutex<Vec<(u32, TakeKey)>>>;

/// The live registrations. Dropping it stops listening, which is how a
/// rebound hotkey takes effect: drop the old listener, `listen` again.
pub struct Listener {
    manager: Option<GlobalHotKeyManager>,
    on: Handler,
    sources: Sources,
    takes: Takes,
    /// The during-a-take shortcuts registered right now.
    take_hotkeys: Vec<HotKey>,
    stop: Arc<AtomicBool>,
    /// Hold-to-talk on or off, read on every release, so it can change while
    /// the hotkeys stay registered.
    ptt: Arc<AtomicBool>,
    /// Combos that could not be registered, with the reason, for a log line or
    /// a settings hint. The rest still work.
    pub skipped: Vec<String>,
    /// True when keyed hotkeys are registered: on macOS their events arrive
    /// through the application event loop, which the caller must be running.
    pub needs_event_loop: bool,
}

impl Listener {
    /// Turn hold-to-talk on or off without registering anything again.
    pub fn set_push_to_talk(&self, on: bool) {
        self.ptt.store(on, Ordering::Relaxed);
    }

    /// The same switch, to flip from another thread (the listener itself
    /// stays on the thread that made it).
    pub fn push_to_talk_switch(&self) -> Arc<AtomicBool> {
        self.ptt.clone()
    }

    /// A listener with no hotkeys of its own: for the during-a-take
    /// shortcuts while something else (the daemon) holds the global ones.
    /// Main thread only, like `listen`.
    pub fn idle(on: impl Fn(Fired) + Send + Sync + 'static) -> Listener {
        Listener::new(Arc::new(on), Arc::new(AtomicBool::new(false)))
    }

    fn new(on: Handler, ptt: Arc<AtomicBool>) -> Listener {
        Listener {
            manager: None,
            on,
            sources: Arc::default(),
            takes: Arc::default(),
            take_hotkeys: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
            ptt,
            skipped: Vec::new(),
            needs_event_loop: false,
        }
    }

    /// The OS hotkey manager, made (with the one event handler for all of
    /// this listener's hotkeys) the first time it is needed.
    fn manager(&mut self) -> Result<&GlobalHotKeyManager, String> {
        if self.manager.is_none() {
            let m = GlobalHotKeyManager::new().map_err(|e| format!("hotkey backend: {e}"))?;
            install_handler(
                self.on.clone(),
                self.sources.clone(),
                self.takes.clone(),
                self.ptt.clone(),
            );
            self.manager = Some(m);
        }
        self.manager
            .as_ref()
            .ok_or_else(|| "hotkey backend".to_string())
    }

    /// Register exactly these during-a-take shortcuts, letting go of any
    /// registered before: a take started (`take_keys_for`), or it ended
    /// (none). Main thread only. Says which could not be registered.
    pub fn set_take_keys(&mut self, keys: &[(Combo, TakeKey)]) -> Vec<String> {
        let mut skipped = Vec::new();
        if let Some(m) = &self.manager {
            for hotkey in self.take_hotkeys.drain(..) {
                let _ = m.unregister(hotkey);
            }
        }
        if let Ok(mut takes) = self.takes.lock() {
            takes.clear();
        }
        if keys.is_empty() {
            return skipped;
        }
        let mut registered = Vec::new();
        let mut ids = Vec::new();
        match self.manager() {
            Ok(m) => {
                for (combo, key) in keys {
                    match to_hotkey(combo).and_then(|h| {
                        m.register(h)
                            .map(|()| h)
                            .map_err(|e| format!("{e} (already taken?)"))
                    }) {
                        Ok(h) => {
                            ids.push((h.id(), *key));
                            registered.push(h);
                        }
                        Err(e) => skipped.push(format!("{}: {e}", combo.canonical())),
                    }
                }
            }
            Err(e) => skipped.push(e),
        }
        self.take_hotkeys = registered;
        if let Ok(mut takes) = self.takes.lock() {
            *takes = ids;
        }
        skipped
    }

    /// How many during-a-take shortcuts are registered right now.
    pub fn take_keys_registered(&self) -> usize {
        self.take_hotkeys.len()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if self.manager.is_some() {
            GlobalHotKeyEvent::set_event_handler(None::<fn(GlobalHotKeyEvent)>);
        }
    }
}

/// Start listening for every hotkey in `cfg`. Call it on the main thread (the
/// OS registers keyed hotkeys against it). `on` runs on a background thread or
/// inside the event loop, so keep it short: send a message, return.
pub fn listen(
    cfg: &Config,
    on: impl Fn(Fired) + Send + Sync + 'static,
) -> Result<Listener, String> {
    let on: Handler = Arc::new(on);
    let ptt = Arc::new(AtomicBool::new(cfg.push_to_talk()));
    let mut taps: Vec<(Combo, Option<&'static str>, String)> = Vec::new();
    let mut wanted: Vec<(Want, Option<&'static str>)> = Vec::new();
    let mut keyed: Vec<(Combo, Option<&'static str>, String)> = Vec::new();
    let mut skipped = Vec::new();
    for (text, source) in cfg.hotkeys() {
        match Combo::parse(&text) {
            Some(combo) if combo.is_modifier_only() => {
                let phys = match combo.sided() {
                    Some(name) => match keys::physical(name) {
                        Some(code) => Some(code),
                        None => {
                            skipped
                                .push(format!("{text}: that key can't be watched on this system"));
                            continue;
                        }
                    },
                    None => None,
                };
                wanted.push((
                    Want {
                        mask: mask_of(&combo),
                        phys,
                    },
                    source,
                ));
                taps.push((combo, source, text));
            }
            Some(combo) => keyed.push((combo, source, text)),
            None => skipped.push(format!("{text}: could not parse it")),
        }
    }
    if taps.is_empty() && keyed.is_empty() {
        return Err("no hotkey configured".into());
    }
    let mut listener = Listener::new(on.clone(), ptt.clone());

    // Wayland doesn't let anyone read the keyboard state, by design.
    if !taps.is_empty() && keys::modifiers().is_none() {
        let text = taps[0].2.clone();
        if keyed.is_empty() {
            return Err(format!(
                "modifier-only hotkeys ({text}) can't work here, add a key, e.g. {text}+space"
            ));
        }
        skipped.push(format!(
            "{text}: modifier-only hotkeys can't work here, add a key"
        ));
        taps.clear();
    }
    if !taps.is_empty() {
        let (on, stop, ptt) = (on.clone(), listener.stop.clone(), ptt.clone());
        std::thread::spawn(move || modifier_poll_loop(wanted, ptt, on, stop));
    }

    // id -> source override, so the handler knows which hotkey fired.
    //
    // Each registration stands alone: one combo another app already owns must
    // not take the working ones (and the modifier-tap thread) down with it.
    let mut sources: Vec<(u32, Option<&'static str>)> = Vec::new();
    if !keyed.is_empty() {
        let m = listener.manager()?;
        for (combo, source, text) in &keyed {
            let registered = to_hotkey(combo).and_then(|hotkey| {
                m.register(hotkey)
                    .map(|()| hotkey.id())
                    .map_err(|e| format!("{e} (already taken?)"))
            });
            match registered {
                Ok(id) => sources.push((id, *source)),
                Err(e) => skipped.push(format!("{text}: {e}")),
            }
        }
    }
    if sources.is_empty() && taps.is_empty() {
        return Err(format!(
            "none of the hotkeys could be registered ({})",
            skipped.join("; ")
        ));
    }
    listener.needs_event_loop = !sources.is_empty();
    if let Ok(mut s) = listener.sources.lock() {
        *s = sources;
    }
    listener.skipped = skipped;
    Ok(listener)
}

/// The one handler for a listener's registered hotkeys. Press starts,
/// release only matters if you held it: that single rule gives
/// tap-to-toggle and hold-to-talk without a timer. A tap's release does
/// nothing, so the recording keeps running until the next tap; a long
/// hold's release finishes it. The handler has to be Fn, and it has to
/// remember when each key went down, so the press times live behind a lock.
/// A during-a-take shortcut is a press and nothing else.
fn install_handler(on: Handler, sources: Sources, takes: Takes, ptt: Arc<AtomicBool>) {
    let held: std::sync::Mutex<Vec<(u32, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if let Some(key) = takes
            .lock()
            .ok()
            .and_then(|t| t.iter().find(|(id, _)| *id == event.id).map(|(_, k)| *k))
        {
            if event.state == HotKeyState::Pressed {
                on(Fired::Take(key));
            }
            return;
        }
        let Some(source) = sources
            .lock()
            .ok()
            .and_then(|s| s.iter().find(|(id, _)| *id == event.id).map(|(_, s)| *s))
        else {
            return;
        };
        match event.state {
            HotKeyState::Pressed => {
                if let Ok(mut down) = held.lock() {
                    down.retain(|(id, _)| *id != event.id);
                    down.push((event.id, std::time::Instant::now()));
                }
                on(Fired::Press(source));
            }
            HotKeyState::Released => {
                let since = held.lock().ok().and_then(|mut down| {
                    down.iter()
                        .position(|(id, _)| *id == event.id)
                        .map(|i| down.remove(i).1.elapsed())
                });
                if ptt.load(Ordering::Relaxed)
                    && since.map(|d| d >= PTT_HOLD).unwrap_or(false)
                    && records(source)
                {
                    on(Fired::Release);
                }
            }
        }
    }));
}

/// What the watcher waits for: these modifiers held (exactly), and for a
/// single-key shortcut, that particular physical key.
#[derive(Clone, Copy)]
struct Want {
    mask: u64,
    phys: Option<u32>,
}

impl Want {
    fn held(&self, modifiers: u64) -> bool {
        match self.phys {
            Some(code) => keys::down(code),
            None => (modifiers & self.mask) == self.mask,
        }
    }
}

fn mask_of(c: &Combo) -> u64 {
    if let Some(name) = c.sided() {
        return match crate::onboard::SIDED
            .iter()
            .find(|(n, ..)| *n == name)
            .map(|(.., which)| *which)
        {
            Some("ctrl") => CTRL,
            Some("alt") => ALT,
            Some("shift") => SHIFT,
            Some("cmd") => CMD,
            _ => 0,
        };
    }
    let mut mask = 0u64;
    if c.shift {
        mask |= SHIFT;
    }
    if c.ctrl {
        mask |= CTRL;
    }
    if c.alt {
        mask |= ALT;
    }
    if c.cmd {
        mask |= CMD;
    }
    mask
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
        for (bit, ours) in [
            (0x0002_0000, SHIFT),
            (0x0004_0000, CTRL),
            (0x0008_0000, ALT),
            (0x0010_0000, CMD),
        ] {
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

    /// The key code of one particular modifier key.
    pub fn physical(name: &str) -> Option<u32> {
        Some(match name {
            "rcmd" => 54,
            "lcmd" => 55,
            "lshift" => 56,
            "lalt" => 58,
            "lctrl" => 59,
            "rshift" => 60,
            "ralt" => 61,
            "rctrl" => 62,
            "fn" => 63,
            _ => return None,
        })
    }

    pub fn down(code: u32) -> bool {
        unsafe { CGEventSourceKeyState(COMBINED, code as u16) }
    }
}

#[cfg(target_os = "windows")]
mod keys {
    use super::{ALT, CMD, CTRL, SHIFT};

    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    fn down_vk(key: i32) -> bool {
        unsafe { GetAsyncKeyState(key) as u16 & 0x8000 != 0 }
    }

    pub fn modifiers() -> Option<u64> {
        let mut mask = 0;
        for (vk, ours) in [
            (0x10, SHIFT),
            (0x11, CTRL),
            (0x12, ALT),
            (0x5B, CMD),
            (0x5C, CMD),
        ] {
            if down_vk(vk) {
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
            .any(down_vk)
    }

    pub fn physical(name: &str) -> Option<u32> {
        Some(match name {
            "lshift" => 0xA0,
            "rshift" => 0xA1,
            "lctrl" => 0xA2,
            "rctrl" => 0xA3,
            "lalt" => 0xA4,
            "ralt" => 0xA5,
            "lcmd" => 0x5B,
            "rcmd" => 0x5C,
            _ => return None,
        })
    }

    pub fn down(code: u32) -> bool {
        self::down_vk(code as i32)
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
                query: std::mem::transmute::<
                    *mut c_void,
                    extern "C" fn(*mut c_void, *mut [u8; 32]) -> c_int,
                >(query),
                mods: [
                    (of(0xffe1), SHIFT),
                    (of(0xffe2), SHIFT),
                    (of(0xffe3), CTRL),
                    (of(0xffe4), CTRL),
                    (of(0xffe9), ALT),
                    (of(0xffea), ALT),
                    (of(0xffeb), CMD),
                    (of(0xffec), CMD),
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
        Some(
            x.mods
                .iter()
                .filter(|(c, _)| down(*c))
                .fold(0, |m, (_, bit)| m | bit),
        )
    }

    pub fn other_key_down() -> bool {
        let Some(x) = x() else { return false };
        let mut map = keymap(x);
        for (code, _) in x.mods {
            map[code as usize / 8] &= !(1 << (code % 8));
        }
        map.iter().any(|b| *b != 0)
    }

    /// `mods` holds left and right of shift, ctrl, alt and super, in that order.
    pub fn physical(name: &str) -> Option<u32> {
        let slot = [
            "lshift", "rshift", "lctrl", "rctrl", "lalt", "ralt", "lcmd", "rcmd",
        ]
        .iter()
        .position(|n| *n == name)?;
        let code = x()?.mods[slot].0;
        (code != 0).then_some(code as u32)
    }

    pub fn down(code: u32) -> bool {
        let Some(x) = x() else { return false };
        let map = keymap(x);
        map[code as usize / 8] & (1 << (code % 8)) != 0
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

/// The single modifier keys held right now, by name (see `onboard::SIDED`).
/// For recording a shortcut: one key held and let go is that key.
pub fn sided_keys_held() -> Vec<&'static str> {
    crate::onboard::SIDED
        .iter()
        .filter(|(name, ..)| keys::physical(name).is_some_and(keys::down))
        .map(|(name, ..)| *name)
        .collect()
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

/// How often the modifier keys are looked at with nothing held, and with a
/// binding held.
const POLL_IDLE: std::time::Duration = std::time::Duration::from_millis(16);
const POLL_HELD: std::time::Duration = std::time::Duration::from_millis(2);

fn modifier_poll_loop(
    wanted: Vec<(Want, Option<&'static str>)>,
    ptt: Arc<AtomicBool>,
    on: Handler,
    stop: Arc<AtomicBool>,
) {
    // Which binding is currently held, if any, and what has happened to it.
    let mut armed: Option<(Want, Option<&'static str>)> = None;
    let mut dirty = false;
    let mut fired = false;
    let mut armed_at = std::time::Instant::now();
    let mut last_scan = std::time::Instant::now();

    while !stop.load(Ordering::Relaxed) {
        // Poll gently when idle; tightly while a combo is held, so a real key
        // press during the hold (ctrl+shift+T, …) can't slip between polls and
        // cause a false trigger, and a push-to-talk release ends the take at
        // once. Idle, this runs all day: 16 ms is half the wakeups of the old
        // 8 ms, and still sees any deliberate tap (they last 50 ms and more),
        // which only has to be noticed, not timed to the millisecond.
        std::thread::sleep(if armed.is_some() {
            POLL_HELD
        } else {
            POLL_IDLE
        });
        let held = keys::modifiers().unwrap_or(0);

        if armed.is_none() {
            // A single key first: its modifier alone would also match a
            // generic binding on the same modifier.
            let hit = wanted
                .iter()
                .find(|(w, _)| w.phys.is_some() && w.mask == held && w.held(held))
                .or_else(|| {
                    wanted
                        .iter()
                        .find(|(w, _)| w.phys.is_none() && w.mask == held && held != 0)
                });
            if let Some(&(want, source)) = hit {
                armed = Some((want, source));
                dirty = false;
                fired = false;
                armed_at = std::time::Instant::now();
                last_scan = armed_at;
            }
        }
        let Some((want, source)) = armed else {
            continue;
        };
        let mask = want.mask;

        // Any real key going down while held means this was a normal shortcut,
        // disarm the tap. The scan asks about every non-modifier keycode, so
        // it is far too expensive to run on every 2 ms poll; a key involved in
        // a shortcut stays down for tens of milliseconds, so 16 ms is plenty.
        if !dirty && last_scan.elapsed() >= std::time::Duration::from_millis(16) {
            last_scan = std::time::Instant::now();
            dirty = keys::other_key_down();
        }

        if !want.held(held) {
            // Released (at least one of the pair went up).
            let for_how_long = armed_at.elapsed();
            if fired {
                // Push-to-talk: it has been recording since the hold began.
                if records(source) {
                    on(Fired::Release);
                }
            } else if !dirty
                && for_how_long >= std::time::Duration::from_millis(15)
                && for_how_long < std::time::Duration::from_millis(1200)
            {
                on(Fired::Press(source));
            }
            armed = None;
        } else if held != mask {
            // Extra modifier joined in, not our tap.
            dirty = true;
        } else if ptt.load(Ordering::Relaxed) && !fired && !dirty && armed_at.elapsed() >= PTT_HOLD
        {
            // Still down past the hold threshold: start recording now and let
            // the release end it.
            fired = true;
            on(Fired::Press(source));
        }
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
        "left" => Some(Code::ArrowLeft),
        "right" => Some(Code::ArrowRight),
        "up" => Some(Code::ArrowUp),
        "down" => Some(Code::ArrowDown),
        "home" => Some(Code::Home),
        "end" => Some(Code::End),
        "pageup" => Some(Code::PageUp),
        "pagedown" => Some(Code::PageDown),
        "delete" => Some(Code::Delete),
        "insert" => Some(Code::Insert),
        "semicolon" | ";" => Some(Code::Semicolon),
        "quote" | "'" => Some(Code::Quote),
        "backslash" | "\\" => Some(Code::Backslash),
        "bracketleft" | "[" => Some(Code::BracketLeft),
        "bracketright" | "]" => Some(Code::BracketRight),
        "capslock" => Some(Code::CapsLock),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The shortcuts a take listens for: those set; clean only on a key
    /// with a rewrite; never one that is also a global hotkey, nor a bare
    /// modifier, nor the same combo twice.
    #[test]
    fn a_take_listens_only_for_the_keys_that_mean_something() {
        use crate::config::CleanMode;
        let names = |cfg: &Config| {
            take_keys_for(cfg)
                .into_iter()
                .map(|(c, k)| (c.canonical(), k))
                .collect::<Vec<_>>()
        };
        let mut cfg = Config::default();
        cfg.hotkey = Some("ctrl+shift".into());
        assert!(names(&cfg).is_empty(), "clean always: ctrl+c is left alone");
        cfg.polish.clean = CleanMode::Key;
        assert!(names(&cfg).is_empty(), "no backend: still left alone");
        cfg.polish.backend = "ollama".into();
        assert_eq!(names(&cfg), vec![("ctrl+c".to_string(), TakeKey::Clean)]);
        cfg.take_keys.stop = Some("ctrl+enter".into());
        cfg.take_keys.cancel = Some("ctrl+shift".into());
        cfg.take_keys.view = Some("ctrl+c".into());
        cfg.hotkey_desktop = Some("f18".into());
        cfg.take_keys.history = Some("f18".into());
        assert_eq!(
            names(&cfg),
            vec![
                ("ctrl+c".to_string(), TakeKey::Clean),
                ("ctrl+enter".to_string(), TakeKey::Stop)
            ]
        );
        cfg.polish.clean = CleanMode::Off;
        assert_eq!(
            names(&cfg),
            vec![
                ("ctrl+enter".to_string(), TakeKey::Stop),
                ("ctrl+c".to_string(), TakeKey::View)
            ]
        );
        // Every action has an id and a name.
        assert!(TAKE_KEYS
            .iter()
            .all(|(k, id, label)| k.id() == *id && k.label() == *label && !label.is_empty()));
        // The sheet and search bring something up; they never end a take.
        assert!(
            records(None)
                && records(Some("desktop"))
                && !records(Some(SEARCH))
                && !records(Some(SHEET))
                && !records(Some(PASTE_LAST))
                && !records(Some(MEETING))
                && records(Some(NOTE))
        );
        assert_eq!(
            crate::daemon::parse_app_signals("press shortcuts\n"),
            vec![Fired::Press(Some(SHEET))]
        );
    }

    #[test]
    fn a_tap_right_after_letting_go_locks_the_take_on() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        // Lock off: letting go stops, as it always did.
        let mut l = Latch::default();
        assert!(l.release(false, t0));
        // Let go, tap again at once: locked; let-goes mean nothing now.
        assert!(!l.release(true, t0));
        assert!(l.waiting() && !l.due(ms(100)));
        assert!(l.press(ms(300)));
        assert!(l.locked() && !l.waiting());
        assert!(!l.release(true, ms(900)) && !l.due(ms(5000)));
        // ...and the next press is an ordinary one: it stops.
        assert!(!l.press(ms(6000)));
        // Let go with no tap: it stops once the window has passed, once.
        let mut l = Latch::default();
        assert!(!l.release(true, t0));
        assert!(!l.due(ms(LOCK_WINDOW.as_millis() as u64)));
        assert!(l.due(ms(LOCK_WINDOW.as_millis() as u64 + 20)));
        assert!(!l.due(ms(2000)));
        // A tap that comes too late is an ordinary press.
        let mut l = Latch::default();
        l.release(true, t0);
        assert!(!l.press(ms(900)));
        assert!(!l.locked());
        l.reset();
        assert!(!l.waiting() && !l.locked());
    }
}
