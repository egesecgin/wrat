//! First-run onboarding wizard: engine install → model prep → mic check →
//! global hotkey setup. Every step has a skip and a copy-the-command failsafe;
//! the wizard never leaves the user stuck.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    Welcome,
    Engine,
    Model,
    Mic,
    /// Pick how the record screen looks.
    Look,
    Hotkey,
    Done,
}

/// A long-running shell task (engine install, model warm-up) streaming its
/// output into a shared log the UI tails.
pub struct InstallJob {
    pub label: String,
    pub log: Arc<Mutex<Vec<String>>>,
    pub done: Arc<Mutex<Option<Result<(), String>>>>,
}

impl InstallJob {
    pub fn finished(&self) -> Option<Result<(), String>> {
        self.done.lock().ok().and_then(|g| g.clone())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum HotkeyPhase {
    /// Waiting for the user to press a modifier combo (or pick a menu key).
    Capture,
    /// Choosing from the preset list.
    Preset,
    /// Typing a combo as text ("cmd+shift+d").
    Type,
    /// Combo chosen, picking where to install it.
    Target,
}

#[derive(Clone, Copy, PartialEq)]
pub enum InputKind {
    /// API key for the cloud provider in `Onboard::key_engine`.
    ApiKey,
    Combo,
}

#[derive(Clone, Default)]
pub struct Combo {
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl Combo {
    pub fn human(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.cmd {
            parts.push(if cfg!(target_os = "macos") {
                "⌘"
            } else if cfg!(windows) {
                "win"
            } else {
                "super"
            });
        }
        if self.ctrl {
            parts.push("ctrl");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        let mut s = parts.join("+");
        if !self.key.is_empty() {
            if !s.is_empty() {
                s.push('+');
            }
            let said = SIDED
                .iter()
                .find(|(name, ..)| *name == self.key)
                .map(|(_, said, _)| *said);
            s.push_str(said.unwrap_or(&self.key));
        }
        s
    }

    /// Stable plain-text form stored in the config and re-parsed by the daemon.
    pub fn canonical(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.cmd {
            parts.push("cmd");
        }
        if self.ctrl {
            parts.push("ctrl");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        // No leading "+" for a key on its own: the F19 preset was saved as
        // "+f19", which `parse` then refused, so picking it installed a daemon
        // that died on start.
        if !self.key.is_empty() {
            parts.push(&self.key);
        }
        parts.join("+")
    }

    pub fn parse(text: &str) -> Option<Combo> {
        let mut combo = Combo::default();
        for part in text.split('+').map(|p| p.trim().to_lowercase()) {
            match part.as_str() {
                "cmd" | "command" | "super" | "win" | "meta" | "⌘" => combo.cmd = true,
                "ctrl" | "control" => combo.ctrl = true,
                "alt" | "option" | "opt" => combo.alt = true,
                "shift" => combo.shift = true,
                "" => return None,
                key => combo.key = key.to_string(),
            }
        }
        let held = combo.cmd || combo.ctrl || combo.alt || combo.shift;
        // One side of one modifier ("ralt") is a key of its own only when it
        // stands alone; next to anything else it is just that modifier.
        if let Some((_, _, which)) = SIDED.iter().find(|(name, ..)| *name == combo.key) {
            if held {
                match *which {
                    "cmd" => combo.cmd = true,
                    "ctrl" => combo.ctrl = true,
                    "alt" => combo.alt = true,
                    "shift" => combo.shift = true,
                    _ => {}
                }
                combo.key.clear();
            }
        }
        // Anything goes: a combination, a key on its own, a pair of modifiers,
        // a single one. What makes a good shortcut is the user's call.
        (held || !combo.key.is_empty()).then_some(combo)
    }

    /// A shortcut with no ordinary key in it: modifiers held together, or one
    /// particular modifier key. These are watched rather than registered.
    pub fn is_modifier_only(&self) -> bool {
        self.key.is_empty() || self.sided().is_some()
    }

    /// The single physical modifier key this shortcut is, if it is one.
    pub fn sided(&self) -> Option<&'static str> {
        SIDED
            .iter()
            .find(|(name, ..)| *name == self.key)
            .map(|(name, ..)| *name)
    }
}

/// Single modifier keys that can be a shortcut by themselves: (name in the
/// config, how to say it, the modifier it is).
pub const SIDED: [(&str, &str, &str); 9] = [
    ("lctrl", "left ctrl", "ctrl"),
    ("rctrl", "right ctrl", "ctrl"),
    ("lalt", "left alt", "alt"),
    ("ralt", "right alt", "alt"),
    ("lshift", "left shift", "shift"),
    ("rshift", "right shift", "shift"),
    ("lcmd", "left cmd", "cmd"),
    ("rcmd", "right cmd", "cmd"),
    ("fn", "fn", ""),
];

pub fn presets() -> Vec<Combo> {
    let combo = |cmd, ctrl, alt, shift, key: &str| Combo {
        cmd,
        ctrl,
        alt,
        shift,
        key: key.into(),
    };
    if cfg!(target_os = "macos") {
        vec![
            combo(false, true, false, false, "x"), // ctrl+x default
            combo(false, true, false, true, ""),   // ctrl+shift tap (modifier-only)
            combo(true, false, false, true, "d"),
            combo(true, false, false, true, "space"),
            combo(false, true, true, false, "space"),
            combo(false, false, true, false, "space"),
            combo(false, false, false, false, "f19"),
        ]
    } else {
        // Never plain ctrl+letter: a system-wide ctrl+x takes Cut away from
        // every app here, where on a Mac it is a free combination.
        vec![
            combo(true, false, false, true, "d"), // super on linux, win on windows
            combo(true, false, false, true, "space"),
            combo(false, true, true, false, "space"),
            combo(false, false, true, false, "space"),
        ]
    }
}

/// A place we know how to install the hotkey into.
pub struct HotkeyTarget {
    pub name: String,
    /// File we can append the snippet to; None = copy-only target.
    pub write_path: Option<PathBuf>,
    pub snippet: String,
    pub reload_hint: String,
    /// The built-in daemon: saves the combo to config, installs the login
    /// service, starts it. No files to explain, no snippet to paste.
    pub builtin: bool,
}

pub struct Onboard {
    /// When the wizard opened, drives the welcome/logo animations.
    pub started: std::time::Instant,
    pub step: Step,
    pub sel: usize,
    pub install: Option<InstallJob>,
    pub mic_ok: bool,
    pub hotkey_phase: HotkeyPhase,
    pub combo: Option<Combo>,
    pub targets: Vec<HotkeyTarget>,
    pub input: String,
    pub input_kind: Option<InputKind>,
    /// Which cloud provider the ApiKey input is for.
    pub key_engine: String,
    pub status: String,
    pub hotkey_done: Option<String>, // summary of what happened
}

impl Default for Onboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Onboard {
    pub fn new() -> Onboard {
        Onboard {
            started: std::time::Instant::now(),
            step: Step::Welcome,
            sel: 0,
            install: None,
            mic_ok: false,
            hotkey_phase: HotkeyPhase::Capture,
            combo: None,
            targets: Vec::new(),
            input: String::new(),
            input_kind: None,
            key_engine: String::new(),
            status: String::new(),
            hotkey_done: None,
        }
    }
}

// ── install / warm-up jobs ──────────────────────────────────────────────────

/// Auto-install command for a missing engine, if there is one we can run
/// without sudo. None = user has to do it themselves (hint gets copied).
pub fn install_command(engine: &str) -> Option<(String, Vec<String>)> {
    match engine {
        "mlx" => {
            if crate::engine::find_bin(&["uv"]).is_some() {
                Some((
                    "uv".into(),
                    vec!["tool".into(), "install".into(), "mlx-whisper".into()],
                ))
            } else if crate::engine::find_bin(&["pipx"]).is_some() {
                Some(("pipx".into(), vec!["install".into(), "mlx-whisper".into()]))
            } else if crate::engine::find_bin(&["pip3"]).is_some() {
                Some((
                    "pip3".into(),
                    vec!["install".into(), "--user".into(), "mlx-whisper".into()],
                ))
            } else {
                None
            }
        }
        "parakeet" => {
            if crate::engine::find_bin(&["parakeet-mlx"]).is_some() {
                // Installed; what is left is ffmpeg, which it reads audio with.
                crate::engine::find_bin(&["brew"])
                    .map(|_| ("brew".into(), vec!["install".into(), "ffmpeg".into()]))
            } else if crate::engine::find_bin(&["uv"]).is_some() {
                Some((
                    "uv".into(),
                    vec!["tool".into(), "install".into(), "parakeet-mlx".into()],
                ))
            } else if crate::engine::find_bin(&["pipx"]).is_some() {
                Some(("pipx".into(), vec!["install".into(), "parakeet-mlx".into()]))
            } else {
                None
            }
        }
        "whispercpp" if crate::engine::WHISPER_LINKED => None,
        "whispercpp" => {
            if cfg!(target_os = "macos") && crate::engine::find_bin(&["brew"]).is_some() {
                Some(("brew".into(), vec!["install".into(), "whisper-cpp".into()]))
            } else {
                None // linux package managers need sudo, copy the command instead
            }
        }
        _ => None,
    }
}

pub fn spawn_install(label: String, bin: String, args: Vec<String>) -> InstallJob {
    let job = InstallJob {
        label,
        log: Arc::new(Mutex::new(Vec::new())),
        done: Arc::new(Mutex::new(None)),
    };
    let log = job.log.clone();
    let done = job.done.clone();
    std::thread::spawn(move || {
        let result = run_streaming(&bin, &args, &log);
        if let Ok(mut d) = done.lock() {
            *d = Some(result);
        }
    });
    job
}

/// Force an mlx model into the Hugging Face cache by transcribing half a
/// second of silence, after this, real transcriptions start instantly.
pub fn spawn_warm(engine: String, model: String) -> InstallJob {
    let job = InstallJob {
        label: format!("preparing {model}"),
        log: Arc::new(Mutex::new(vec![
            "downloading model on first use, this can take a few minutes".into(),
        ])),
        done: Arc::new(Mutex::new(None)),
    };
    let done = job.done.clone();
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let wav = std::env::temp_dir().join("wrat-warmup.wav");
            let silence = vec![0.0f32; 8000]; // 0.5 s
            crate::audio::write_wav(&wav, &silence)?;
            let outcome = crate::engine::transcribe(
                &engine,
                &crate::engine::Job {
                    wav: wav.clone(),
                    model,
                    language: Some("en".into()),
                    api_key: None,
                    hint: None,
                },
            );
            let _ = std::fs::remove_file(&wav);
            // Empty transcript on silence is success, the model loaded.
            match outcome {
                Ok(_) => Ok(()),
                Err(e) => Err(e),
            }
        })();
        if let Ok(mut d) = done.lock() {
            *d = Some(result);
        }
    });
    job
}

fn run_streaming(bin: &str, args: &[String], log: &Arc<Mutex<Vec<String>>>) -> Result<(), String> {
    use std::io::BufRead;
    let mut cmd = std::process::Command::new(bin);
    let mut child = crate::child::quiet(cmd.args(args))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run {bin}: {e}"))?;

    let push = |log: &Arc<Mutex<Vec<String>>>, line: String| {
        // Installers love \r progress bars and ANSI colors, keep only the
        // final segment of the line and drop control characters.
        let line: String = line
            .rsplit('\r')
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        if line.trim().is_empty() {
            return;
        }
        if let Ok(mut l) = log.lock() {
            l.push(line);
            let excess = l.len().saturating_sub(200);
            if excess > 0 {
                l.drain(..excess);
            }
        }
    };
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        let log = log.clone();
        readers.push(std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                push(&log, line);
            }
        }));
    }
    if let Some(err) = child.stderr.take() {
        let log = log.clone();
        readers.push(std::thread::spawn(move || {
            for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                push(&log, line);
            }
        }));
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{bin} exited with {status}"))
    }
}

// ── hotkey targets ──────────────────────────────────────────────────────────

/// The command a hotkey should run: absolute path to this binary in hotkey
/// mode, wrapped for whichever terminal we can find.
///
/// macOS note: the daemon runs as a LaunchAgent, and AppleScript from a
/// LaunchAgent needs an automation (TCC) permission the user never sees a
/// prompt for, so the Terminal.app fallback goes through `open` with a
/// .command script instead, which needs no permission at all. Positioning
/// and window closing happen inside that script, where osascript runs under
/// Terminal's own identity (self-automation, no prompt).
pub fn launch_command() -> String {
    launch_command_for(true)
}

/// Same terminal-detection and window-position memory as the hotkey path,
/// but a plain `wrat` invocation, no `--hotkey`, no daemon toggle handshake.
/// Used by the macOS app bundle (Spotlight/Finder launches don't go through
/// the daemon at all, so there is no second press to toggle).
#[cfg(target_os = "macos")]
pub fn launch_command_plain() -> String {
    launch_command_for(false)
}

/// The macOS terminal app wrat gets launched in, same detection order as
/// `launch_command_for`. Everything that brings the window back to the front
/// has to name *this* app: raising Terminal.app while wrat lives in Ghostty
/// opened a stray Terminal window on every hotkey tap.
pub fn terminal_app() -> &'static str {
    let app = |name: &str| {
        PathBuf::from(format!("/Applications/{name}.app")).exists()
            || dirs::home_dir()
                .map(|h| h.join(format!("Applications/{name}.app")).exists())
                .unwrap_or(false)
    };
    if app("Ghostty") {
        "Ghostty"
    } else if crate::engine::find_bin(&["kitty"]).is_some() {
        "kitty"
    } else if app("Alacritty") || crate::engine::find_bin(&["alacritty"]).is_some() {
        "Alacritty"
    } else if app("WezTerm") {
        "WezTerm"
    } else {
        "Terminal"
    }
}

fn launch_command_for(hotkey: bool) -> String {
    // Quoted: an install path with a space in it ran the wrong command.
    let exe = crate::folders::own_exe()
        .map(|p| p.display().to_string())
        .map(|p| {
            if cfg!(windows) {
                format!("\"{p}\"")
            } else {
                shell_quote(&p)
            }
        })
        .unwrap_or_else(|| "wrat".into());
    let wrat = if hotkey {
        format!("{exe} --hotkey")
    } else {
        exe.clone()
    };

    if cfg!(target_os = "macos") {
        match terminal_app() {
            "Ghostty" => {
                return format!(
                    "open -na Ghostty --args --title=wrat --window-position-x=9999 --window-position-y=40 -e {wrat}"
                )
            }
            "kitty" => return format!("kitty --title wrat {wrat}"),
            "Alacritty" => return format!("alacritty -T wrat -e {wrat}"),
            "WezTerm" => return format!("open -na WezTerm --args start -- {wrat}"),
            _ => {}
        }
        // Terminal.app (and iTerm) fallback: TCC-free .command launch.
        let script_name = if hotkey {
            "launch.command"
        } else {
            "launch-app.command"
        };
        if let Some(script) = write_mac_launch_script(&wrat, script_name) {
            return format!(
                "open -a Terminal {}",
                shell_quote(&script.display().to_string())
            );
        }
        format!("open -a Terminal {exe}")
    } else if cfg!(windows) {
        // Started by itself it opens in the terminal Windows is set to use.
        wrat
    } else {
        for (bin, tpl) in [
            ("kitty", "kitty --class wrat -e"),
            ("alacritty", "alacritty --class wrat -e"),
            ("foot", "foot --app-id wrat"),
            ("ghostty", "ghostty --class=wrat -e"),
            ("wezterm", "wezterm start --"),
            ("gnome-terminal", "gnome-terminal --"),
            ("konsole", "konsole -e"),
            ("xterm", "xterm -e"),
        ] {
            if crate::engine::find_bin(&[bin]).is_some() {
                return format!("{tpl} {wrat}");
            }
        }
        format!("x-terminal-emulator -e {wrat}")
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Terminal.app launch script: restores the window to wherever the user last
/// left it (bounds captured on exit into window-bounds), defaulting to the
/// top-right corner on first run; runs wrat; saves the (possibly moved /
/// resized) bounds back; closes its own window. All osascript here is
/// Terminal talking to itself, auto-allowed, no TCC prompt.
fn write_mac_launch_script(wrat_cmd: &str, script_name: &str) -> Option<PathBuf> {
    let dir = crate::folders::data_dir()?.join("wrat");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(script_name);
    // Shared across the hotkey and plain-launch scripts on purpose: wherever
    // you last left the window, either launcher opens it there again.
    let bounds_file = dir.join("window-bounds");
    let script = format!(
        r#"#!/bin/zsh
# generated by wrat setup, the global hotkey opens this in Terminal.app.
#
# Speed matters here: this script runs between your keypress and seeing the
# window, and every `osascript` invocation costs ~100-300ms. So the whole
# placement is ONE osascript call, and the screen size is cached on disk after
# the first launch (the AppKit query alone was ~300ms).
clear
BOUNDS_FILE={bounds_file}
SCREEN_FILE="$BOUNDS_FILE.screen"

B=$(cat "$BOUNDS_FILE" 2>/dev/null)
if ! echo "$B" | grep -Eq '^-?[0-9]+, ?-?[0-9]+, ?-?[0-9]+, ?-?[0-9]+$'; then
  # First run only: ask AppKit for the main screen and remember it.
  S=$(cat "$SCREEN_FILE" 2>/dev/null)
  if [ -z "$S" ]; then
    S=$(osascript -l JavaScript -e 'ObjC.import("AppKit"); const f=$.NSScreen.mainScreen.frame; Math.round(f.size.width)+" "+Math.round(f.size.height)' 2>/dev/null)
    [ -n "$S" ] && echo "$S" > "$SCREEN_FILE"
  fi
  W=${{S%% *}}
  [ -n "$W" ] && [ "$W" -gt 400 ] 2>/dev/null && B="$((W-760)), 40, $((W-20)), 560"
fi

if [ -n "$B" ]; then
  X1=$(echo $B | cut -d, -f1 | tr -d ' ')
  Y1=$(echo $B | cut -d, -f2 | tr -d ' ')
  X2=$(echo $B | cut -d, -f3 | tr -d ' ')
  Y2=$(echo $B | cut -d, -f4 | tr -d ' ')
  if [ "$X1" -lt 0 ] || [ "$Y1" -lt 0 ] 2>/dev/null; then
    # Negative coordinates mean a display above/left of the main one. Terminal's
    # own scripting clamps those (the window ends up a screen-height too low),
    # so System Events places it instead, one call, both position and size.
    osascript -e "tell application \"System Events\" to tell process \"Terminal\"
      set position of window 1 to {{$X1, $Y1}}
      set size of window 1 to {{$((X2 - X1)), $((Y2 - Y1))}}
    end tell" >/dev/null 2>&1 \
      && rm -f "$BOUNDS_FILE.needs-accessibility" \
      || touch "$BOUNDS_FILE.needs-accessibility"
  else
    # Set bounds twice inside a single osascript: the first set can land wrong
    # when the window is still on another display, the second is exact.
    osascript -e "tell application \"Terminal\"
      set bounds of front window to {{$X1, $Y1, $X2, $Y2}}
      delay 0.02
      set bounds of front window to {{$X1, $Y1, $X2, $Y2}}
    end tell" >/dev/null 2>&1
  fi
fi

{wrat_cmd}

# Remember where the window ended up, then close it. Both in one call.
osascript -e "tell application \"Terminal\"
  set b to bounds of front window
  set t to (item 1 of b as text) & \", \" & (item 2 of b as text) & \", \" & (item 3 of b as text) & \", \" & (item 4 of b as text)
  do shell script \"echo \" & quoted form of t & \" > \" & quoted form of \"$BOUNDS_FILE\"
  close front window
end tell" >/dev/null 2>&1 &
exit 0
"#,
        bounds_file = shell_quote(&bounds_file.display().to_string()),
    );
    std::fs::write(&path, script).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    Some(path)
}

fn skhd_combo(c: &Combo) -> String {
    let mut mods: Vec<&str> = Vec::new();
    if c.cmd {
        mods.push("cmd");
    }
    if c.ctrl {
        mods.push("ctrl");
    }
    if c.alt {
        mods.push("alt");
    }
    if c.shift {
        mods.push("shift");
    }
    format!("{} - {}", mods.join(" + "), c.key)
}

fn hammerspoon_combo(c: &Combo) -> (String, String) {
    let mut mods: Vec<&str> = Vec::new();
    if c.cmd {
        mods.push("\"cmd\"");
    }
    if c.ctrl {
        mods.push("\"ctrl\"");
    }
    if c.alt {
        mods.push("\"alt\"");
    }
    if c.shift {
        mods.push("\"shift\"");
    }
    (format!("{{{}}}", mods.join(", ")), c.key.clone())
}

fn hyprland_combo(c: &Combo) -> String {
    let mut mods: Vec<&str> = Vec::new();
    if c.cmd {
        mods.push("SUPER");
    }
    if c.ctrl {
        mods.push("CTRL");
    }
    if c.alt {
        mods.push("ALT");
    }
    if c.shift {
        mods.push("SHIFT");
    }
    format!("{}, {}", mods.join(" "), c.key.to_uppercase())
}

fn i3_combo(c: &Combo) -> String {
    let mut parts: Vec<String> = Vec::new();
    if c.cmd {
        parts.push("Mod4".into());
    }
    if c.ctrl {
        parts.push("Ctrl".into());
    }
    if c.alt {
        parts.push("Mod1".into());
    }
    if c.shift {
        parts.push("Shift".into());
    }
    parts.push(c.key.clone());
    parts.join("+")
}

fn sxhkd_combo(c: &Combo) -> String {
    let mut parts: Vec<String> = Vec::new();
    if c.cmd {
        parts.push("super".into());
    }
    if c.ctrl {
        parts.push("ctrl".into());
    }
    if c.alt {
        parts.push("alt".into());
    }
    if c.shift {
        parts.push("shift".into());
    }
    parts.push(c.key.clone());
    parts.join(" + ")
}

/// Detect hotkey tools present on this machine and build ready-to-install
/// snippets for the chosen combo. Always ends with a copy-only fallback.
pub fn detect_targets(combo: &Combo) -> Vec<HotkeyTarget> {
    let cmd = launch_command();
    let mut targets = Vec::new();
    let home = dirs::home_dir().unwrap_or_default();

    // The built-in daemon is the recommended path everywhere the
    // global-hotkey backends work: macOS, Windows, X11. Wayland sessions get
    // compositor bindings below instead. Nearly all of them set DISPLAY too,
    // for XWayland, but a key registered there is only heard while an X11
    // window has the focus.
    let wayland = cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some();
    if !wayland {
        targets.push(HotkeyTarget {
            name: "wrat daemon, OS-wide key + starts at login (recommended)".into(),
            write_path: None,
            snippet: format!("registers {} system-wide, launches: {}", combo.human(), cmd),
            reload_hint: String::new(),
            builtin: true,
        });
    }

    if cfg!(target_os = "macos") {
        let skhdrc = home.join(".config/skhd/skhdrc");
        if crate::engine::find_bin(&["skhd"]).is_some() || skhdrc.exists() {
            targets.push(HotkeyTarget {
                name: "skhd, write to skhdrc".into(),
                write_path: Some(skhdrc),
                snippet: format!("{} : {}", skhd_combo(combo), cmd),
                reload_hint: "then run: skhd --reload".into(),
                builtin: false,
            });
        }
        let hs = home.join(".hammerspoon/init.lua");
        if hs.parent().map(|p| p.exists()).unwrap_or(false) {
            let (mods, key) = hammerspoon_combo(combo);
            targets.push(HotkeyTarget {
                name: "Hammerspoon, write to init.lua".into(),
                write_path: Some(hs),
                snippet: format!(
                    "hs.hotkey.bind({mods}, \"{key}\", function() hs.execute([[{cmd}]]) end)"
                ),
                reload_hint: "then reload the Hammerspoon config".into(),
                builtin: false,
            });
        }
        if PathBuf::from("/Applications/Raycast.app").exists() {
            targets.push(HotkeyTarget {
                name: "Raycast, copy script command".into(),
                write_path: None,
                snippet: format!(
                    "#!/bin/bash\n# @raycast.schemaVersion 1\n# @raycast.title wrat\n# @raycast.mode silent\n{cmd}"
                ),
                reload_hint: format!(
                    "save as a Raycast script command, assign {} in Raycast prefs",
                    combo.human()
                ),
                builtin: false,
            });
        }
    } else if cfg!(target_os = "linux") {
        if std::env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok()
            || home.join(".config/hypr/hyprland.conf").exists()
        {
            targets.push(HotkeyTarget {
                name: "Hyprland, write to hyprland.conf".into(),
                write_path: Some(home.join(".config/hypr/hyprland.conf")),
                snippet: format!(
                    "bind = {}, exec, {}\nwindowrulev2 = float, class:(wrat)\nwindowrulev2 = size 900 400, class:(wrat)\nwindowrulev2 = center, class:(wrat)",
                    hyprland_combo(combo),
                    cmd
                ),
                reload_hint: "then run: hyprctl reload".into(),
                builtin: false,
            });
        }
        for (name, rel) in [("i3", ".config/i3/config"), ("sway", ".config/sway/config")] {
            let path = home.join(rel);
            if path.exists() {
                targets.push(HotkeyTarget {
                    name: format!("{name}, write to config"),
                    write_path: Some(path),
                    snippet: format!(
                        "bindsym {} exec {}\nfor_window [instance=\"wrat\"] floating enable",
                        i3_combo(combo),
                        cmd
                    ),
                    reload_hint: format!("then reload {name}"),
                    builtin: false,
                });
            }
        }
        let sxhkdrc = home.join(".config/sxhkd/sxhkdrc");
        if sxhkdrc.exists() {
            targets.push(HotkeyTarget {
                name: "sxhkd, write to sxhkdrc".into(),
                write_path: Some(sxhkdrc),
                snippet: format!("{}\n    {}", sxhkd_combo(combo), cmd),
                reload_hint: "then: pkill -USR1 sxhkd".into(),
                builtin: false,
            });
        }
    }

    // Failsafe: always offer plain copy.
    targets.push(HotkeyTarget {
        name: "just copy the launch command".into(),
        write_path: None,
        snippet: cmd,
        reload_hint: format!(
            "bind {} to it in your hotkey tool (see extras/hotkeys.md)",
            combo.human()
        ),
        builtin: false,
    });
    targets
}

/// Append a snippet to a config file, marker-guarded so we never double up.
pub fn write_target(target: &HotkeyTarget) -> Result<String, String> {
    let Some(path) = &target.write_path else {
        return Err("copy-only target".into());
    };
    const MARKER: &str = "# wrat hotkey (added by wrat setup)";
    // A file that exists but can't be read as text is left strictly alone.
    // Treating that as "empty" and writing it back replaced someone's whole
    // window-manager config with one wrat snippet.
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(format!(
                "could not read {} ({e}), left it untouched",
                path.display()
            ))
        }
    };
    if existing.contains(MARKER) {
        return Err("already configured, snippet copied to clipboard instead".into());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let block = format!("\n{MARKER}\n{}\n", target.snippet);
    let mut content = existing;
    content.push_str(&block);
    std::fs::write(path, content)
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(format!(
        "written to {}, {}",
        path.display(),
        target.reload_hint
    ))
}

#[cfg(test)]
mod tests {
    use super::Combo;

    #[test]
    fn any_key_can_be_a_shortcut() {
        let round = |text: &str| Combo::parse(text).map(|c| c.canonical());
        assert_eq!(round("ctrl+shift").as_deref(), Some("ctrl+shift"));
        assert_eq!(round("cmd+shift+k").as_deref(), Some("cmd+shift+k"));
        // A key on its own, a function key, one modifier, one side of one.
        assert_eq!(round("j").as_deref(), Some("j"));
        assert_eq!(round("f18").as_deref(), Some("f18"));
        assert_eq!(round("alt").as_deref(), Some("alt"));
        assert_eq!(round("ralt").as_deref(), Some("ralt"));
        assert_eq!(round("fn").as_deref(), Some("fn"));
        assert!(Combo::parse("ralt").unwrap().is_modifier_only());
        assert!(Combo::parse("fn").unwrap().is_modifier_only());
        assert!(!Combo::parse("f18").unwrap().is_modifier_only());
        // Next to another key, a sided name is just that modifier.
        assert_eq!(round("ctrl+ralt").as_deref(), Some("ctrl+alt"));
        assert_eq!(Combo::parse("ralt").unwrap().human(), "right alt");
        assert_eq!(round(""), None);
        assert_eq!(round("ctrl++k"), None);
    }
}
