use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const LANGS: [&str; 10] = ["auto", "en", "de", "fr", "es", "it", "pt", "nl", "ja", "zh"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Engine id: "mlx" | "whispercpp" | "groq". Empty = auto-pick at startup.
    pub engine: String,
    /// Selected model per engine id.
    pub models: HashMap<String, String>,
    /// Preferred input device name; None = system default.
    pub device: Option<String>,
    /// Language code; None = auto-detect.
    pub language: Option<String>,
    /// Exit right after the transcript is copied.
    pub quit_after_copy: bool,
    /// Keep the recorded wav instead of deleting it after transcription.
    pub keep_recordings: bool,
    /// API keys per cloud provider id; provider env vars take precedence.
    pub api_keys: HashMap<String, String>,
    /// Legacy field, migrated into api_keys on load.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groq_api_key: Option<String>,
    /// Visualizer mode name (waterfall / ridge / bars / rings / scope).
    pub viz: String,
    /// The same, for the second graph when recording mic + system.
    pub viz2: String,
    /// What the record screen shows, see `Look`.
    pub look: Look,
    /// Transcript clean-up, see `Polish`.
    pub polish: Polish,
    /// Paste the transcript straight into the app you were in.
    pub auto_paste: bool,
    /// After an auto-paste, put back what was on the clipboard before, so
    /// the transcript does not replace it. Off: the transcript stays there.
    pub keep_clipboard: bool,
    /// Color palette name (see ui::theme::PALETTES).
    pub theme: String,
    /// Global hotkey combo for the daemon, canonical form e.g. "ctrl+alt+space".
    /// Records whatever `source` says.
    pub hotkey: Option<String>,
    /// Extra hotkeys that pin the source for that one recording, whatever
    /// `source` is set to: system audio, and the mic+system mix.
    pub hotkey_desktop: Option<String>,
    pub hotkey_both: Option<String>,
    /// Voice commands on selected text ("make this shorter").
    pub hotkey_command: Option<String>,
    /// Brings up the native app's history, ready to search. Records nothing.
    pub hotkey_search: Option<String>,
    /// Shows the native app's sheet of every shortcut. Records nothing.
    pub hotkey_sheet: Option<String>,
    /// Records a take that is added to the notes file, not pasted.
    #[serde(deserialize_with = "or_default")]
    pub hotkey_note: Option<String>,
    /// Pastes the last result once more. Records nothing.
    #[serde(deserialize_with = "or_default")]
    pub hotkey_paste_last: Option<String>,
    /// Starts a meeting, and finishes the one that runs.
    #[serde(deserialize_with = "or_default")]
    pub hotkey_meeting: Option<String>,
    /// Shortcuts that act on the take being recorded, see `TakeKeys`.
    pub take_keys: TakeKeys,
    /// Hold a hotkey to record only while it is held (tap still toggles).
    /// None = on, which is the default for config files written before it
    /// existed.
    pub push_to_talk: Option<bool>,
    /// While holding a shortcut to talk, let go and tap it again at once to
    /// keep recording hands-free (see `hotkeys::Latch`).
    pub double_tap_lock: bool,
    /// Surprise mode: pick a random visualizer + theme on every launch.
    pub randomize: bool,
    /// Which "copied" animation to play: one of `viz::FinishFx` by name, or
    /// empty/"random" (the default) to roll a fresh one every time.
    pub finish_anim: String,
    /// What to record: "mic", "desktop", or "both".
    pub source: String,
    /// Loopback input that carries system output (e.g. "BlackHole 2ch").
    pub desktop_device: Option<String>,
    /// How long kept recordings stay: 0 keeps them forever (the default),
    /// otherwise they are deleted once older than this many days.
    pub keep_days: u32,
    /// Show the words while you are still talking, see `live`.
    #[serde(deserialize_with = "or_default_on")]
    pub live_words: bool,
    /// "New line", "scratch that" and the like, see `commands`.
    #[serde(deserialize_with = "or_default")]
    pub commands: Commands,
    /// Where notes go, see `notes`.
    #[serde(deserialize_with = "or_default")]
    pub notes: Notes,
    /// Where meetings are written and whether they are summarised.
    #[serde(deserialize_with = "or_default")]
    pub meetings: Meetings,
    /// The native app's own look, see `Desk`.
    pub desk: Desk,
    /// Looking for and installing new versions, see `Updates`.
    pub updates: Updates,
    /// The native app's first-run setup was finished or skipped.
    pub setup_done: bool,
    /// What this config looked like when it was last read or written. `save`
    /// writes only what differs from it, see there.
    #[serde(skip)]
    baseline: Option<serde_json::Value>,
    /// The file's modification time at that moment, for `refresh`.
    #[serde(skip)]
    seen: Option<std::time::SystemTime>,
    /// Why the file could not be read, see `load_error`.
    #[serde(skip)]
    load_error: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            engine: String::new(),
            models: HashMap::new(),
            device: None,
            language: None,
            quit_after_copy: false,
            keep_recordings: false,
            api_keys: HashMap::new(),
            groq_api_key: None,
            viz: String::new(),
            viz2: String::new(),
            look: Look::default(),
            polish: Polish::default(),
            auto_paste: false,
            keep_clipboard: false,
            theme: String::new(),
            hotkey: None,
            hotkey_desktop: None,
            hotkey_both: None,
            hotkey_command: None,
            hotkey_search: None,
            hotkey_sheet: None,
            hotkey_note: None,
            hotkey_paste_last: None,
            hotkey_meeting: None,
            take_keys: TakeKeys::default(),
            push_to_talk: None,
            double_tap_lock: false,
            randomize: false,
            finish_anim: String::new(),
            source: String::new(),
            desktop_device: None,
            keep_days: 0,
            live_words: true,
            commands: Commands::default(),
            notes: Notes::default(),
            meetings: Meetings::default(),
            desk: Desk::default(),
            updates: Updates::default(),
            setup_done: false,
            baseline: None,
            seen: None,
            load_error: None,
        }
    }
}

/// A switch that is on unless the file says false: a value of the wrong kind
/// there must not cost every other setting.
fn or_default_on<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_bool().unwrap_or(true))
}

/// Settings added later than most: a value of the wrong kind in the file gives
/// the default for that one, and does not cost every other setting.
fn or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Commands spoken in a take, see `commands`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Commands {
    /// "New line", "new paragraph" and "scratch that" do what they say.
    pub on: bool,
    /// A take that ends in "press enter" or "send it" presses Return once it
    /// is pasted. Nothing while `on` is off.
    pub send: bool,
}

impl Default for Commands {
    fn default() -> Self {
        Commands {
            on: true,
            send: false,
        }
    }
}

/// Takes that become notes, see `notes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notes {
    /// The Markdown file they are added to. `~` is the home folder; `%Y`,
    /// `%m` and `%d` are the date, so "~/Vault/%Y-%m-%d.md" is a daily note.
    pub path: String,
}

impl Default for Notes {
    fn default() -> Self {
        Notes {
            path: "~/Documents/Wrat notes.md".into(),
        }
    }
}

/// Meetings, see `meeting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meetings {
    /// The folder their Markdown files go to. `~`, `%Y`, `%m` and `%d` are
    /// filled in as in `Notes::path`.
    pub dir: String,
    /// Put what was decided, who does what and what is open at the top.
    pub summary: Summary,
}

/// When a meeting gets its summary by itself. It needs a rewrite backend, and
/// that one reads the whole transcript.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Summary {
    /// With a backend on this machine. A hosted one is not sent a meeting
    /// unasked.
    #[default]
    Local,
    /// Whatever the backend is.
    Always,
    Off,
}

impl<'de> Deserialize<'de> for Summary {
    /// Also reads the switch this was at first. Anything else is the default,
    /// and does not cost the other settings.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        Ok(match (value.as_str(), value.as_bool()) {
            (Some("always"), _) => Summary::Always,
            (Some("off"), _) | (_, Some(false)) => Summary::Off,
            _ => Summary::Local,
        })
    }
}

impl Default for Meetings {
    fn default() -> Self {
        Meetings {
            dir: "~/Documents/Wrat meetings".into(),
            summary: Summary::Local,
        }
    }
}

/// The native app: where the capsule sits and what it shows. Kept apart from
/// `Look`, which describes a terminal screen and means nothing to a window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desk {
    /// Where the capsule sits: "top" or "bottom" edge of the screen, or
    /// "middle", the centre of it.
    pub edge: String,
    /// "left", "center" or "right" along that edge.
    pub align: String,
    /// "small", "medium" or "large".
    pub size: String,
    /// What the capsule draws while you talk, see the app's `Viz`.
    pub viz: String,
    /// Show the capsule only while recording ("recording") or keep a quiet
    /// idle pill on screen ("always").
    pub show: String,
    /// "system", "dark" or "light".
    pub appearance: String,
    /// "pill": the small capsule on the screen edge. "stage": the larger
    /// display, an overlay that shows the graph big while you talk.
    pub mode: String,
    /// The stage display's size, in points: one of the app's presets,
    /// (280, 210), (380, 290) or (540, 400).
    pub stage: (f32, f32),
    /// What plays when a take lands: one of the app's done effects by name,
    /// "random", or "off".
    pub done: String,
    /// Mic and system audio recorded together: one graph each, side by side,
    /// instead of one graph of both.
    pub split: bool,
    /// A short sound when a take starts and when it stops.
    pub sounds: bool,
    /// Keep the capsule out of screen recordings and screen sharing.
    pub private: bool,
    /// The custom palette's colours, two to four hex strings ("#ff4f8b"),
    /// used while `theme` is "custom". See `palette::resolve`.
    pub colors: Vec<String>,
    /// The menu-bar icon in the palette's colours instead of the plain
    /// black-and-white one macOS tints.
    pub tray_color: bool,
    /// The capsule (or display) goes where it was dragged and is the size
    /// it was dragged to, see `spots`, instead of where `edge` and `align`
    /// put it.
    pub custom: bool,
    /// Where it was dragged, one for each arrangement of displays and each
    /// shape: on a laptop alone it can sit somewhere else than with the
    /// monitor plugged in. An arrangement with none uses `edge` and `align`.
    pub spots: Vec<Spot>,
}

/// Where the capsule or the display was dragged to, and its size, in points
/// in the desktop's space (from the top-left of the main display).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spot {
    /// The arrangement of displays it was dragged on, as the app writes it.
    pub screens: String,
    /// "pill" or "stage", as `Desk::mode`.
    pub mode: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Desk {
    /// Where it was dragged on this arrangement, in this shape.
    pub fn spot(&self, screens: &str, mode: &str) -> Option<&Spot> {
        self.spots
            .iter()
            .find(|s| s.screens == screens && s.mode == mode)
    }

    /// Remember where it was dragged, in place of the one before for that
    /// arrangement and shape; the oldest go past a dozen.
    pub fn set_spot(&mut self, spot: Spot) {
        self.spots
            .retain(|s| !(s.screens == spot.screens && s.mode == spot.mode));
        self.spots.push(spot);
        let over = self.spots.len().saturating_sub(12);
        self.spots.drain(..over);
    }
}

impl Default for Desk {
    fn default() -> Self {
        Desk {
            edge: "top".into(),
            align: "center".into(),
            size: "medium".into(),
            viz: "wave".into(),
            show: "recording".into(),
            appearance: "system".into(),
            mode: "pill".into(),
            stage: (380.0, 290.0),
            done: "random".into(),
            split: false,
            sounds: false,
            private: false,
            colors: Vec::new(),
            tray_color: false,
            custom: false,
            spots: Vec::new(),
        }
    }
}

/// New versions (see `update`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    /// Look for a new version at launch and once a day. The terminal tool
    /// then says so in one line when it quits.
    pub check: bool,
    /// The app installs a new version by itself, between takes, while its
    /// window is closed, and opens again. Only ever a version signed by the
    /// same developer as the running one.
    pub install: bool,
}

impl Default for Updates {
    fn default() -> Self {
        Updates {
            check: true,
            install: true,
        }
    }
}

/// The parts of the record screen you can turn off, and how it draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// The recording clock: "big" (pixel font), "small" or "off".
    pub clock: String,
    /// The level strip that jumps with your voice.
    pub meter: bool,
    /// Device, engine and view names.
    pub info: bool,
    /// The row of key hints along the bottom.
    pub keys: bool,
    /// Two-source layout: "auto", "side" or "stacked".
    pub split: String,
    /// Drawing rate. Lower is gentler on the terminal, and on your GPU.
    pub fps: u32,
    /// The terminal's colour theme, kept apart from `theme` (the palette the
    /// app draws with): "terminal", a palette name, "custom", "app" (follow
    /// the app's palette) or a terminal-only one. Empty reads as "terminal".
    pub theme: String,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            clock: "big".into(),
            meter: true,
            info: true,
            keys: true,
            split: "auto".into(),
            fps: 30,
            theme: String::new(),
        }
    }
}

/// Shortcuts that work only while a take is recording, and are let go the
/// moment it ends, so they never stand in the way of typing otherwise. Each
/// is a combo as `hotkey` spells it, or None for no shortcut. See
/// `hotkeys::TakeKey` for what each does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TakeKeys {
    pub stop: Option<String>,
    pub cancel: Option<String>,
    /// Marks the take to be cleaned (or unmarks it), with `CleanMode::Key`.
    pub clean: Option<String>,
    pub view: Option<String>,
    pub colors: Option<String>,
    pub open: Option<String>,
    pub history: Option<String>,
}

impl Default for TakeKeys {
    fn default() -> Self {
        // Only clean has one to start with: a bare key or Esc taken during
        // a take would be kept from the app you are typing in meanwhile.
        TakeKeys {
            stop: None,
            cancel: None,
            clean: Some("ctrl+c".into()),
            view: None,
            colors: None,
            open: None,
            history: None,
        }
    }
}

impl TakeKeys {
    /// The combo for one action.
    pub fn get(&self, key: crate::hotkeys::TakeKey) -> &Option<String> {
        use crate::hotkeys::TakeKey::*;
        match key {
            Stop => &self.stop,
            Cancel => &self.cancel,
            Clean => &self.clean,
            View => &self.view,
            Colors => &self.colors,
            Open => &self.open,
            History => &self.history,
        }
    }

    pub fn get_mut(&mut self, key: crate::hotkeys::TakeKey) -> &mut Option<String> {
        use crate::hotkeys::TakeKey::*;
        match key {
            Stop => &mut self.stop,
            Cancel => &mut self.cancel,
            Clean => &mut self.clean,
            View => &mut self.view,
            Colors => &mut self.colors,
            Open => &mut self.open,
            History => &mut self.history,
        }
    }
}

/// Which takes the AI rewrite cleans up, see `polish::cleans`. With no
/// rewrite backend chosen, none are, whatever this says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CleanMode {
    /// Only a take the clean key (`TakeKeys::clean`) was pressed during;
    /// the others are pasted as they were said.
    Key,
    /// None: every take is pasted as it was said.
    Off,
    /// Every take: what wrat always did, and the default. A value this
    /// version does not know reads as this.
    #[default]
    #[serde(other)]
    Always,
}

impl CleanMode {
    /// As the settings file spells it.
    pub fn id(self) -> &'static str {
        match self {
            CleanMode::Always => "always",
            CleanMode::Key => "key",
            CleanMode::Off => "off",
        }
    }

    pub fn from_id(id: &str) -> CleanMode {
        match id {
            "key" => CleanMode::Key,
            "off" => CleanMode::Off,
            _ => CleanMode::Always,
        }
    }
}

/// Clean-up applied to a dictated transcript before it reaches the clipboard.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Polish {
    /// Strip um/uh locally, no AI involved.
    pub fillers: bool,
    /// AI rewrite backend: "" (off), or one of `polish::BACKENDS`.
    pub backend: String,
    /// Which takes the rewrite cleans up: all, those marked with a key, or
    /// none. Replacements and the dictionary apply either way.
    pub clean: CleanMode,
    /// Chosen model per backend.
    pub models: HashMap<String, String>,
    /// Built-in style name, see `polish::STYLES`.
    pub style: String,
    /// Your own extra instructions, followed on every rewrite.
    pub instructions: String,
    /// Base URL for the "custom" backend (any OpenAI-compatible server).
    pub base_url: String,
    /// Translate every rewrite into this language; empty keeps the speaker's.
    pub translate: String,
    /// Names and terms to spell exactly: a hint to the speech engine and the
    /// rewrite, and a fix-up for near misses when nothing rewrites.
    pub dictionary: Vec<String>,
    /// Say this, get that: spoken phrases and the text each one becomes.
    pub replacements: Vec<Replacement>,
    /// How the rewrite writes for particular apps, see `polish::app_rule`.
    pub apps: Vec<AppStyle>,
}

/// How the rewrite writes for one app: dictating into Mail, Slack or a code
/// editor each can have its own style, language and instructions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppStyle {
    /// The app: its bundle id on a Mac.
    pub app: String,
    /// Its name, as shown.
    pub name: String,
    /// One of `polish::STYLES`; empty keeps the style chosen for everything.
    pub style: String,
    /// A language to translate into, "off" for none; empty keeps the setting
    /// for everything.
    pub translate: String,
    /// Followed in this app, after the instructions for everything.
    pub instructions: String,
}

/// One "say this, get that", see `polish::expand`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Replacement {
    /// What you say: a word or a phrase.
    pub say: String,
    /// What it becomes, exactly as written: one line or several.
    pub text: String,
}

/// Recording sources, in settings order.
pub const SOURCES: [&str; 3] = ["mic", "desktop", "both"];

/// Every setting, with the API keys left out: a `{:?}` of the settings must
/// never put a key into a log, an error or a crash report.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(map) = value.as_object_mut() {
            if let Some(keys) = map.get_mut("api_keys").and_then(|k| k.as_object_mut()) {
                for v in keys.values_mut() {
                    *v = serde_json::Value::String("[hidden]".into());
                }
            }
            if map.contains_key("groq_api_key") {
                map.insert(
                    "groq_api_key".into(),
                    serde_json::Value::String("[hidden]".into()),
                );
            }
        }
        write!(f, "Config {value}")
    }
}

impl Config {
    /// Recording source, defaulting to the microphone for old config files
    /// written before this setting existed.
    pub fn source(&self) -> &str {
        match self.source.as_str() {
            "desktop" => "desktop",
            "both" => "both",
            _ => "mic",
        }
    }

    pub fn cycle_source(&mut self) {
        let i = SOURCES
            .iter()
            .position(|s| *s == self.source())
            .unwrap_or(0);
        self.source = SOURCES[(i + 1) % SOURCES.len()].to_string();
    }

    pub fn path() -> Option<PathBuf> {
        crate::folders::config_dir().map(|d| d.join("wrat").join("config.json"))
    }

    /// Read the settings file. A missing file gives the defaults. A file that
    /// does not parse also gives the defaults, but says so in `load_error`,
    /// and `save` will not write over it (see there).
    pub fn load() -> Config {
        match Self::path() {
            Some(path) => {
                let mut cfg = Self::load_from(&path);
                cfg.adopt_old_files(&path);
                cfg
            }
            None => Config::default(),
        }
    }

    /// Word lists that were plain-text files before they were settings (see
    /// `polish::adopt_old_files`) move in, and the files are set aside once
    /// the settings on disk hold them.
    fn adopt_old_files(&mut self, path: &Path) {
        if self.load_error.is_some() {
            return;
        }
        let files = crate::polish::adopt_old_files(self);
        if files.is_empty() {
            return;
        }
        self.save_to(path);
        if let Read::Good(disk, _) = read(path) {
            if disk.polish == self.polish {
                for file in files {
                    let _ = std::fs::rename(&file, file.with_extension("txt.imported"));
                }
            }
        }
    }

    fn load_from(path: &Path) -> Config {
        // The file holds API keys: owner-only, and its folder too, even when an
        // older wrat or a hand edit left them readable by others.
        if let Some(parent) = path.parent() {
            crate::private::tighten(parent);
        }
        crate::private::tighten(path);
        let seen = modified(path);
        let mut cfg = match read(path) {
            Read::Missing => Config::default(),
            Read::Broken(why) => Config {
                load_error: Some(why),
                ..Config::default()
            },
            Read::Good(cfg, _) => *cfg,
        };
        cfg.seen = seen;
        cfg.rebase();
        // The legacy key has moved into api_keys: take it off the disk too, so
        // it stops being migrated (and kept in plain sight) on every load.
        if let Some(key) = cfg.groq_api_key.take() {
            cfg.api_keys.entry("groq".into()).or_insert(key);
            cfg.save_to(path);
        }
        cfg
    }

    /// Why the settings file could not be read, when it could not: a syntax
    /// error from a hand edit, say. The settings in use are then the last good
    /// ones this process had (or the defaults, if it never had any). Meant to
    /// be shown to the user as it is.
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// Treat the config as it stands as "what is on disk". Call it after
    /// applying command-line overrides, so `--engine x` lasts for that run
    /// instead of being written back by the next unrelated save.
    pub fn rebase(&mut self) {
        // The legacy key is serialized only while it is still set, which is
        // exactly when the file has it.
        self.baseline = serde_json::to_value(&*self).ok();
    }

    /// Pick up changes another wrat made (the app while the terminal is open,
    /// a second window, a hand edit). Cheap enough to call every second: one
    /// stat, and a read only when the file actually changed. True if it did.
    ///
    /// A file that no longer parses leaves the settings as they were (the last
    /// good ones) and sets `load_error`; true is returned then as well, so the
    /// caller redraws and can show it. The next good change clears it.
    pub fn refresh(&mut self) -> bool {
        match Self::path() {
            Some(path) => self.refresh_from(&path),
            None => false,
        }
    }

    fn refresh_from(&mut self, path: &Path) -> bool {
        let now = modified(path);
        if now == self.seen {
            return false;
        }
        match read(path) {
            Read::Broken(why) => {
                self.seen = now;
                self.load_error = Some(why);
            }
            _ => *self = Config::load_from(path),
        }
        true
    }

    /// Write what changed, and only that.
    ///
    /// wrat is rarely one process: the window behind the hotkey stays resident,
    /// the app or a second window may be open next to it, and each holds its own
    /// copy of the settings. Writing the whole struct made the last writer win
    /// everything, so a window that had been sitting there since morning would
    /// put back every setting changed elsewhere the moment it saved anything
    /// (and with "surprise me" on, it saves on every take). So: read the file as
    /// it is now, lay over it just the fields that differ from what this process
    /// last saw, and write that. What was written is then taken back in, so
    /// changes the other programs made are in this copy too.
    ///
    /// A file that does not parse is never written over: it holds API keys
    /// that a hand edit with one stray comma would otherwise lose for good. It
    /// is moved aside to `config.json.bad` first, and `load_error` says where.
    pub fn save(&mut self) {
        if let Some(path) = Self::path() {
            self.save_to(&path);
        }
    }

    fn save_to(&mut self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = crate::private::dir(parent);
        }
        let Ok(ours) = serde_json::to_value(&*self) else {
            return;
        };
        let mut disk = match read(path) {
            Read::Missing => serde_json::Value::Null,
            Read::Good(_, value) => value,
            Read::Broken(why) => {
                let aside = set_aside_path(path);
                if std::fs::rename(path, &aside).is_err() {
                    // Could not keep a copy: then nothing gets written.
                    self.load_error = Some(format!("{why}. Settings were not saved."));
                    return;
                }
                self.load_error = Some(format!(
                    "{why}. That file was moved to {} and a new one written from the settings in use.",
                    aside.display()
                ));
                serde_json::Value::Null
            }
        };
        let base = self.baseline.take().unwrap_or(serde_json::Value::Null);
        merge_changes(&base, &ours, &mut disk);
        // Write-then-rename: the file holds API keys, and a crash halfway
        // through an in-place write left a truncated file that `load` reads as
        // "no config", silently dropping every key and setting. Owner-only
        // permissions for the same reason. The temp name carries the pid so two
        // writers can't share one.
        let Ok(json) = serde_json::to_string_pretty(&disk) else {
            self.baseline = Some(base);
            return;
        };
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        // Created 0600, never briefly readable by others between write and chmod.
        if crate::private::write(&tmp, json).is_err() {
            self.baseline = Some(base);
            return;
        }
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            self.baseline = Some(base);
            return;
        }
        // Take the merged file back in: it carries what the other programs
        // changed since this copy was read. Advancing `seen` without doing so
        // hid those changes from `refresh` for good.
        match serde_json::from_value::<Config>(disk) {
            Ok(mut merged) => {
                merged.baseline = None;
                merged.seen = None;
                merged.load_error = self.load_error.take();
                merged.groq_api_key = None;
                *self = merged;
                self.rebase();
            }
            Err(_) => self.baseline = Some(ours),
        }
        self.seen = modified(path);
    }

    pub fn model_for(&self, engine: &str) -> String {
        self.models
            .get(engine)
            .cloned()
            .unwrap_or_else(|| crate::engine::default_model(engine).to_string())
    }

    /// API key for a cloud engine: its env var wins, config second.
    pub fn api_key_for(&self, engine: &str) -> Option<String> {
        self.api_key_from(engine, |name| std::env::var(name).ok())
    }

    /// `api_key_for` with the environment given, so it can be tested.
    fn api_key_from(&self, engine: &str, env: impl Fn(&str) -> Option<String>) -> Option<String> {
        let env_key = match crate::engine::cloud::provider(engine) {
            Some(p) => p.env_key,
            // Not a speech engine, but the clean-up can run on it.
            None => crate::polish::backend(engine)
                .map(|b| b.env_key)
                .filter(|k| !k.is_empty())?,
        };
        env(env_key)
            .filter(|k| !k.is_empty())
            .or_else(|| self.api_keys.get(engine).cloned().filter(|k| !k.is_empty()))
    }

    /// Config files written before this setting existed read as "random".
    pub fn finish_label(&self) -> &str {
        if self.finish_anim.is_empty() {
            "random"
        } else {
            &self.finish_anim
        }
    }

    /// Hold-to-record, on unless explicitly turned off.
    pub fn push_to_talk(&self) -> bool {
        self.push_to_talk.unwrap_or(true)
    }

    /// Every bound hotkey with the source it forces, in settings order.
    /// `None` means "whatever the source setting says".
    pub fn hotkeys(&self) -> Vec<(String, Option<&'static str>)> {
        [
            (self.hotkey.as_deref(), None),
            (self.hotkey_desktop.as_deref(), Some("desktop")),
            (self.hotkey_both.as_deref(), Some("both")),
            (self.hotkey_command.as_deref(), Some("command")),
            (self.hotkey_search.as_deref(), Some(crate::hotkeys::SEARCH)),
            (self.hotkey_sheet.as_deref(), Some(crate::hotkeys::SHEET)),
            (self.hotkey_note.as_deref(), Some(crate::hotkeys::NOTE)),
            (
                self.hotkey_paste_last.as_deref(),
                Some(crate::hotkeys::PASTE_LAST),
            ),
            (
                self.hotkey_meeting.as_deref(),
                Some(crate::hotkeys::MEETING),
            ),
        ]
        .into_iter()
        .filter_map(|(combo, source)| Some((combo?.to_string(), source)))
        // A hand-edited config can repeat a combo across slots; the first
        // (main) one wins rather than registering it twice.
        .fold(
            Vec::new(),
            |mut seen: Vec<(String, Option<&'static str>)>, (c, s)| {
                if !seen.iter().any(|(have, _)| *have == c) {
                    seen.push((c, s));
                }
                seen
            },
        )
    }

    pub fn language_label(&self) -> &str {
        self.language.as_deref().unwrap_or("auto")
    }

    pub fn cycle_language(&mut self) {
        let current = self.language_label();
        let idx = LANGS.iter().position(|l| *l == current).unwrap_or(0);
        let next = LANGS[(idx + 1) % LANGS.len()];
        self.language = if next == "auto" {
            None
        } else {
            Some(next.to_string())
        };
    }
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// What is in the settings file.
enum Read {
    /// No file (or an empty one): nothing to lose.
    Missing,
    /// Parsed, as settings and as the raw value `save` merges into.
    Good(Box<Config>, serde_json::Value),
    /// There, but not settings: a syntax error, or a value of the wrong kind.
    Broken(String),
}

fn read(path: &Path) -> Read {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
        Err(e) => return Read::Broken(format!("could not read {}: {e}", path.display())),
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Read::Missing;
    }
    let broken =
        |e: serde_json::Error| Read::Broken(format!("{} has an error: {e}", path.display()));
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return broken(e),
    };
    match serde_json::from_value::<Config>(value.clone()) {
        Ok(cfg) => Read::Good(Box::new(cfg), value),
        Err(e) => broken(e),
    }
}

/// Where a file that does not parse goes before a fresh one is written:
/// `config.json.bad`, or with a number when an older one is already there.
fn set_aside_path(path: &Path) -> PathBuf {
    let first = path.with_extension("json.bad");
    if !first.exists() {
        return first;
    }
    (1..)
        .map(|n| path.with_extension(format!("json.bad.{n}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Lay onto `disk` every value in `ours` that differs from `base`, going into
/// objects key by key so that changing one API key leaves the others, and one
/// look setting leaves the rest of the look, exactly as the file has them.
/// Keys that were in `base` and are gone from `ours` are removed.
fn merge_changes(base: &serde_json::Value, ours: &serde_json::Value, disk: &mut serde_json::Value) {
    use serde_json::Value;
    let Value::Object(ours_map) = ours else {
        if ours != base {
            *disk = ours.clone();
        }
        return;
    };
    if !disk.is_object() {
        *disk = Value::Object(Default::default());
    }
    let Value::Object(disk_map) = disk else {
        return;
    };
    let empty = serde_json::Map::new();
    let base_map = base.as_object().unwrap_or(&empty);
    for (key, value) in ours_map {
        let was = base_map.get(key).unwrap_or(&Value::Null);
        if value.is_object() {
            let slot = disk_map.entry(key.clone()).or_insert(Value::Null);
            // Something on disk that isn't an object where we hold one: ours
            // wins whole, there is nothing to merge into.
            if !slot.is_object() {
                *slot = value.clone();
            } else {
                merge_changes(was, value, slot);
            }
        } else if value != was || !disk_map.contains_key(key) {
            disk_map.insert(key.clone(), value.clone());
        }
    }
    for key in base_map.keys() {
        if !ours_map.contains_key(key) {
            disk_map.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_save_writes_only_what_this_process_changed() {
        // Two windows read the same file. One turns the meter off; the other,
        // still holding the old copy, changes only its view.
        let base =
            json!({"viz": "bars", "look": {"meter": true, "fps": 30}, "api_keys": {"groq": "a"}});
        let mut disk = json!({"viz": "bars", "look": {"meter": false, "fps": 30}, "api_keys": {"groq": "a", "openai": "b"}});
        let stale =
            json!({"viz": "rings", "look": {"meter": true, "fps": 30}, "api_keys": {"groq": "a"}});
        merge_changes(&base, &stale, &mut disk);
        assert_eq!(
            disk,
            json!({"viz": "rings", "look": {"meter": false, "fps": 30}, "api_keys": {"groq": "a", "openai": "b"}})
        );
    }

    #[test]
    fn removed_keys_go_and_new_files_get_everything() {
        let base = json!({"api_keys": {"groq": "a", "openai": "b"}});
        let ours = json!({"api_keys": {"groq": "a"}});
        let mut disk = json!({"api_keys": {"groq": "a", "openai": "b"}, "theme": "ice"});
        merge_changes(&base, &ours, &mut disk);
        assert_eq!(disk, json!({"api_keys": {"groq": "a"}, "theme": "ice"}));

        let mut fresh = serde_json::Value::Null;
        merge_changes(
            &serde_json::Value::Null,
            &json!({"viz": "bars", "look": {"meter": true}}),
            &mut fresh,
        );
        assert_eq!(fresh, json!({"viz": "bars", "look": {"meter": true}}));
    }

    #[test]
    fn unknown_fields_on_disk_survive() {
        // A newer wrat (or the other front-end) wrote settings this build has
        // never heard of. Saving must not strip them.
        let base = json!({"viz": "bars"});
        let ours = json!({"viz": "duo"});
        let mut disk = json!({"viz": "bars", "from_the_future": {"x": 1}});
        merge_changes(&base, &ours, &mut disk);
        assert_eq!(disk, json!({"viz": "duo", "from_the_future": {"x": 1}}));
    }

    /// Settings files from before a setting existed, and ones where it holds
    /// something of the wrong kind, still load with everything else in them.
    #[test]
    fn new_settings_do_not_break_old_files() {
        let read = |v: serde_json::Value| serde_json::from_value::<Config>(v).unwrap();
        assert!(Config::default().live_words);
        assert!(read(json!({"viz": "bars"})).live_words);
        let odd = read(json!({"viz": "bars", "live_words": "sometimes"}));
        assert!(odd.live_words && odd.viz == "bars");
        assert!(!read(json!({"live_words": false})).live_words);
        assert_eq!(
            read(json!({"commands": 3})).commands,
            Commands {
                on: true,
                send: false
            }
        );
        assert!(read(json!({"commands": {"send": true}})).commands.on);
        let odd = read(json!({"viz": "bars", "notes": [], "hotkey_note": 7}));
        assert_eq!(odd.notes, Notes::default());
        let wrong = read(json!({"meetings": {"summary": "x"}}));
        assert_eq!(wrong.meetings, Meetings::default());
        let set = read(json!({"meetings": {"summary": false}})).meetings;
        assert!(set.summary == Summary::Off && set.dir.starts_with("~/"));
        assert!(odd.hotkey_note.is_none() && odd.viz == "bars");
    }

    /// A fresh folder for one test's config file, never the real one.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wrat-config-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.json")
    }

    /// Write `text` and give it a modification time clearly after the last
    /// one, so `refresh` sees a change even on a coarse clock.
    fn write_later(path: &Path, text: &str) {
        let before = modified(path).unwrap_or(std::time::SystemTime::now());
        std::fs::write(path, text).unwrap();
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(before + std::time::Duration::from_secs(5))
            .unwrap();
    }

    fn on_disk(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn every_keyed_provider_reads_its_environment_variable_first() {
        let mut cfg = Config::default();
        let ids: Vec<(&str, &str)> = crate::engine::cloud::PROVIDERS
            .iter()
            .map(|p| (p.id, p.env_key))
            .chain(
                crate::polish::CATALOG
                    .iter()
                    .filter(|b| !b.env_key.is_empty())
                    .map(|b| (b.id, b.env_key)),
            )
            .collect();
        assert!(ids.len() >= 10);
        for (id, var) in ids {
            cfg.api_keys.insert(id.into(), "saved".into());
            let env = |name: &str| (name == var).then(|| "from-env".to_string());
            assert_eq!(
                cfg.api_key_from(id, env).as_deref(),
                Some("from-env"),
                "{id} ignores {var}"
            );
            assert_eq!(
                cfg.api_key_from(id, |_| Some(String::new())).as_deref(),
                Some("saved"),
                "{id}"
            );
            assert_eq!(
                cfg.api_key_from(id, |_| None).as_deref(),
                Some("saved"),
                "{id}"
            );
        }
    }

    #[test]
    fn debug_output_never_shows_a_key() {
        let mut cfg = Config::default();
        cfg.api_keys
            .insert("groq".into(), "gsk_secret_value".into());
        cfg.groq_api_key = Some("gsk_legacy_value".into());
        let shown = format!("{cfg:?} {cfg:#?}");
        assert!(
            !shown.contains("secret_value") && !shown.contains("legacy_value"),
            "{shown}"
        );
        assert!(shown.contains("groq"));
    }

    #[cfg(unix)]
    #[test]
    fn the_settings_file_and_its_folder_are_owner_only() {
        use crate::private::mode;
        use std::os::unix::fs::PermissionsExt;
        let path = scratch("modes");
        let dir = path.parent().unwrap().to_path_buf();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cfg = Config::load_from(&path);
        cfg.api_keys.insert("groq".into(), "k".into());
        cfg.save_to(&path);
        assert_eq!(mode(&path), Some(0o600));
        assert_eq!(mode(&dir), Some(0o700));
        // Loosened by hand or by an older wrat: tightened on the next load.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.api_keys.get("groq").map(String::as_str), Some("k"));
        assert_eq!(mode(&path), Some(0o600));
        assert_eq!(mode(&dir), Some(0o700));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_with_a_syntax_error_is_set_aside_not_overwritten() {
        let path = scratch("broken");
        let broken = r#"{"api_keys": {"groq": "secret"}, "viz": "bars",}"#;
        std::fs::write(&path, broken).unwrap();
        let mut cfg = Config::load_from(&path);
        assert!(cfg.load_error().is_some());
        assert!(cfg.api_keys.is_empty());
        cfg.theme = "ice".into();
        cfg.save_to(&path);
        // The broken file, keys and all, is kept byte for byte.
        let aside = path.with_extension("json.bad");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), broken);
        assert!(cfg.load_error().unwrap().contains("config.json.bad"));
        // And what was written in its place parses.
        assert_eq!(Config::load_from(&path).theme, "ice");
        assert!(Config::load_from(&path).load_error().is_none());
        // A second broken file does not replace the first one set aside.
        std::fs::write(&path, "nope").unwrap();
        let mut again = Config::load_from(&path);
        again.save_to(&path);
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), broken);
        assert_eq!(
            std::fs::read_to_string(path.with_extension("json.bad.1")).unwrap(),
            "nope"
        );
    }

    #[test]
    fn a_failed_refresh_keeps_the_last_good_settings() {
        let path = scratch("refresh-broken");
        std::fs::write(&path, r#"{"api_keys": {"groq": "k"}, "viz": "bars"}"#).unwrap();
        let mut cfg = Config::load_from(&path);
        assert_eq!(cfg.api_keys.get("groq").map(String::as_str), Some("k"));
        write_later(&path, r#"{"api_keys": {"groq": "k"}, "viz": "rings""#);
        assert!(cfg.refresh_from(&path));
        assert_eq!(cfg.viz, "bars");
        assert_eq!(cfg.api_keys.get("groq").map(String::as_str), Some("k"));
        assert!(cfg.load_error().is_some());
        // Unchanged since: no second read.
        assert!(!cfg.refresh_from(&path));
        // Saving now keeps the keys this process still holds.
        cfg.theme = "ice".into();
        cfg.save_to(&path);
        let disk = on_disk(&path);
        assert_eq!(disk["api_keys"]["groq"], "k");
        assert_eq!(disk["theme"], "ice");
        // Fixed by hand: picked up, error gone.
        write_later(&path, r#"{"api_keys": {"groq": "k"}, "viz": "rings"}"#);
        assert!(cfg.refresh_from(&path));
        assert_eq!(cfg.viz, "rings");
        assert!(cfg.load_error().is_none());
    }

    #[test]
    fn after_a_save_other_writers_changes_are_still_seen() {
        let path = scratch("save-then-refresh");
        std::fs::write(&path, r#"{"viz": "bars", "theme": "ice"}"#).unwrap();
        let mut app = Config::load_from(&path);
        let mut tui = Config::load_from(&path);
        // The terminal changes the theme; the app, still on its old copy,
        // changes the view. The app's save takes the theme in.
        tui.theme = "ember".into();
        tui.save_to(&path);
        app.viz = "rings".into();
        app.save_to(&path);
        assert_eq!(app.theme, "ember");
        assert_eq!(app.viz, "rings");
        // A change made after that save is seen by refresh.
        write_later(&path, r#"{"viz": "rings", "theme": "moss"}"#);
        assert!(app.refresh_from(&path));
        assert_eq!(app.theme, "moss");
        // And the app's next save does not put its older theme back.
        app.randomize = true;
        app.save_to(&path);
        assert_eq!(on_disk(&path)["theme"], "moss");
    }

    /// Settings from every part of the app at once: colours, updates, the
    /// first-run setup, the dictionary, replacements, per-app style and the
    /// hands-free lock all come back after a save, and a second writer that
    /// changes something else keeps them.
    #[test]
    fn every_kind_of_setting_survives_a_round_trip() {
        let path = scratch("round-trip");
        std::fs::write(&path, "{}").unwrap();
        let mut app = Config::load_from(&path);
        let mut tui = Config::load_from(&path);
        app.theme = crate::palette::CUSTOM.into();
        app.desk.colors = vec!["#ff4f8b".into(), "#4d9dff".into()];
        app.desk.tray_color = true;
        app.updates.check = false;
        app.updates.install = false;
        app.setup_done = true;
        app.double_tap_lock = true;
        app.polish.dictionary = vec!["Supabase".into(), "Ege".into()];
        crate::polish::set_replacement(
            &mut app.polish.replacements,
            "my link",
            "https://cal.com/ege",
        );
        crate::polish::add_app_rule(&mut app.polish.apps, "com.apple.mail", "Mail");
        app.polish.apps[0].style = "email".into();
        app.save_to(&path);
        tui.viz = "rings".into();
        tui.save_to(&path);
        let back = Config::load_from(&path);
        assert_eq!(back.viz, "rings");
        assert_eq!(back.theme, crate::palette::CUSTOM);
        assert_eq!(back.desk.colors, app.desk.colors);
        assert!(back.desk.tray_color);
        assert!(!back.updates.check && !back.updates.install);
        assert!(back.setup_done);
        assert!(back.double_tap_lock);
        assert_eq!(back.polish.dictionary, app.polish.dictionary);
        assert_eq!(back.polish.replacements.len(), 1);
        assert_eq!(back.polish.replacements[0].text, "https://cal.com/ege");
        assert_eq!(back.polish.apps.len(), 1);
        assert_eq!(back.polish.apps[0].style, "email");
    }

    /// Clean mode, the during-a-take shortcuts and the shortcut sheet's
    /// hotkey: a file from before them reads as clean always, with clean on
    /// ctrl+c and nothing else; they come back after a save and another
    /// writer; a cleared key stays cleared; a mode from a newer version
    /// reads as always.
    #[test]
    fn clean_mode_and_the_take_keys_survive_a_round_trip() {
        let path = scratch("clean-mode");
        std::fs::write(
            &path,
            r#"{"polish": {"backend": "ollama"}, "theme": "ice"}"#,
        )
        .unwrap();
        let mut app = Config::load_from(&path);
        assert_eq!(app.polish.clean, CleanMode::Always);
        assert_eq!(app.take_keys, TakeKeys::default());
        assert_eq!(app.take_keys.clean.as_deref(), Some("ctrl+c"));
        assert!(
            app.take_keys.stop.is_none()
                && app.take_keys.cancel.is_none()
                && app.hotkey_sheet.is_none()
        );
        let mut tui = Config::load_from(&path);
        app.polish.clean = CleanMode::Key;
        app.take_keys.clean = None;
        app.take_keys.stop = Some("ctrl+enter".into());
        app.hotkey_sheet = Some("f19".into());
        app.save_to(&path);
        tui.viz = "rings".into();
        tui.save_to(&path);
        let back = Config::load_from(&path);
        assert_eq!(back.polish.clean, CleanMode::Key);
        assert_eq!(back.take_keys.clean, None, "cleared stays cleared");
        assert_eq!(back.take_keys.stop.as_deref(), Some("ctrl+enter"));
        assert_eq!(back.hotkey_sheet.as_deref(), Some("f19"));

        assert!(back
            .hotkeys()
            .contains(&("f19".to_string(), Some(crate::hotkeys::SHEET))));
        assert_eq!(
            (back.viz.as_str(), back.polish.backend.as_str()),
            ("rings", "ollama")
        );
        assert_eq!(on_disk(&path)["polish"]["clean"], "key");
        for (id, mode) in [
            ("always", CleanMode::Always),
            ("key", CleanMode::Key),
            ("off", CleanMode::Off),
        ] {
            assert_eq!(CleanMode::from_id(id), mode);
            assert_eq!(mode.id(), id);
        }
        std::fs::write(&path, r#"{"polish": {"clean": "sometimes"}}"#).unwrap();
        let newer = Config::load_from(&path);
        assert!(newer.load_error().is_none());
        assert_eq!(newer.polish.clean, CleanMode::Always);
    }

    /// Where the capsule was dragged: one spot per arrangement of displays
    /// and shape, the newest kept, a dozen at most; it survives a save and
    /// another writer, and a file from before has none.
    #[test]
    fn a_dragged_spot_is_kept_per_arrangement() {
        let path = scratch("spots");
        std::fs::write(&path, r#"{"desk": {"edge": "bottom"}}"#).unwrap();
        let mut app = Config::load_from(&path);
        assert!(!app.desk.custom && app.desk.spots.is_empty());
        let mut tui = Config::load_from(&path);
        let at = |screens: &str, mode: &str, x: f32| Spot {
            screens: screens.into(),
            mode: mode.into(),
            x,
            y: 500.0,
            w: 300.0,
            h: 48.0,
        };
        app.desk.custom = true;
        app.desk.set_spot(at("0,0,1512,982", "pill", 300.0));
        app.desk.set_spot(at("0,0,1512,982", "pill", 310.0));
        app.desk
            .set_spot(at("0,0,1512,982;1512,0,1920,1080", "pill", 2000.0));
        app.save_to(&path);
        tui.viz = "rings".into();
        tui.save_to(&path);
        let back = Config::load_from(&path);
        assert!(back.desk.custom);
        assert_eq!(back.desk.edge, "bottom");
        assert_eq!(back.desk.spots.len(), 2, "one per arrangement and shape");
        assert_eq!(
            back.desk.spot("0,0,1512,982", "pill").map(|s| s.x),
            Some(310.0)
        );
        assert_eq!(
            back.desk
                .spot("0,0,1512,982;1512,0,1920,1080", "pill")
                .map(|s| s.x),
            Some(2000.0)
        );
        assert!(back.desk.spot("0,0,1512,982", "stage").is_none());
        let mut many = Desk::default();
        for i in 0..20 {
            many.set_spot(at(&format!("{i}"), "pill", i as f32));
        }
        assert_eq!(many.spots.len(), 12);
        assert!(many.spot("19", "pill").is_some() && many.spot("7", "pill").is_none());
    }

    #[test]
    fn a_custom_palette_survives_a_save_and_another_writer() {
        let path = scratch("custom-palette");
        // A file from before custom palettes: the new fields take defaults.
        std::fs::write(&path, r#"{"theme": "ice", "desk": {"edge": "bottom"}}"#).unwrap();
        let mut app = Config::load_from(&path);
        assert!(app.desk.colors.is_empty());
        assert!(!app.desk.tray_color);
        let mut tui = Config::load_from(&path);
        app.theme = crate::palette::CUSTOM.into();
        app.desk.colors = vec!["#ff4f8b".into(), "#4d9dff".into(), "#ffd23f".into()];
        app.desk.tray_color = true;
        app.save_to(&path);
        // Another writer that never heard of the colours keeps them.
        tui.viz = "rings".into();
        tui.save_to(&path);
        let back = Config::load_from(&path);
        assert_eq!(back.desk.colors, app.desk.colors);
        assert!(back.desk.tray_color);
        assert_eq!(back.desk.edge, "bottom");
        assert_eq!(back.viz, "rings");
        let p = crate::palette::of(&back);
        assert_eq!(crate::palette::hex(p.marks()[0]), "#ff4f8b");
        assert_eq!(crate::palette::hex(p.marks()[3]), "#ffd23f");
    }

    #[test]
    fn the_legacy_groq_key_leaves_the_file_once_migrated() {
        let path = scratch("legacy");
        std::fs::write(&path, r#"{"groq_api_key": "old", "viz": "bars"}"#).unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.api_keys.get("groq").map(String::as_str), Some("old"));
        let disk = on_disk(&path);
        assert!(disk.get("groq_api_key").is_none());
        assert_eq!(disk["api_keys"]["groq"], "old");
        assert_eq!(disk["viz"], "bars");
    }

    #[test]
    fn the_meeting_summary_reads_old_and_broken_values() {
        for (value, want) in [
            ("\"local\"", Summary::Local),
            ("\"always\"", Summary::Always),
            ("\"off\"", Summary::Off),
            ("true", Summary::Local),
            ("false", Summary::Off),
            ("7", Summary::Local),
        ] {
            let text = format!(r#"{{"meetings": {{"dir": "/m", "summary": {value}}}}}"#);
            let cfg: Config = serde_json::from_str(&text).unwrap();
            assert_eq!((cfg.meetings.summary, &*cfg.meetings.dir), (want, "/m"));
            let again: Meetings =
                serde_json::from_value(serde_json::to_value(&cfg.meetings).unwrap()).unwrap();
            assert_eq!(again, cfg.meetings);
        }
        assert_eq!(Config::default().meetings.summary, Summary::Local);
    }
}
