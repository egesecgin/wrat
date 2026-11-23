use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub const LANGS: [&str; 10] = [
    "auto", "en", "de", "fr", "es", "it", "pt", "nl", "ja", "zh",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
    /// Hold a hotkey to record only while it is held (tap still toggles).
    /// None = on, which is the default for config files written before it
    /// existed.
    pub push_to_talk: Option<bool>,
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
    /// The native app's own look, see `Desk`.
    pub desk: Desk,
    /// What this config looked like when it was last read or written. `save`
    /// writes only what differs from it, see there.
    #[serde(skip)]
    baseline: Option<serde_json::Value>,
    /// The file's modification time at that moment, for `refresh`.
    #[serde(skip)]
    seen: Option<std::time::SystemTime>,
}

/// The native app: where the capsule sits and what it shows. Kept apart from
/// `Look`, which describes a terminal screen and means nothing to a window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desk {
    /// Where the capsule sits: "top" or "bottom" edge of the screen.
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
    /// "pill": the small capsule on the screen edge. "stage": a window of its
    /// own that you can drag anywhere and resize, the graph filling it.
    pub mode: String,
    /// The stage window's size, in points, as you last left it.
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
            stage: (360.0, 300.0),
            done: "random".into(),
            split: false,
            sounds: false,
            private: false,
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
        }
    }
}

/// Clean-up applied to a dictated transcript before it reaches the clipboard.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Polish {
    /// Strip um/uh locally, no AI involved.
    pub fillers: bool,
    /// AI rewrite backend: "" (off), or one of `polish::BACKENDS`.
    pub backend: String,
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
}

/// Recording sources, in settings order.
pub const SOURCES: [&str; 3] = ["mic", "desktop", "both"];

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
        let i = SOURCES.iter().position(|s| *s == self.source()).unwrap_or(0);
        self.source = SOURCES[(i + 1) % SOURCES.len()].to_string();
    }

    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("wrat").join("config.json"))
    }

    pub fn load() -> Config {
        let path = Self::path();
        let mut cfg: Config = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if let Some(key) = cfg.groq_api_key.take() {
            cfg.api_keys.entry("groq".into()).or_insert(key);
        }
        cfg.seen = path.as_ref().and_then(|p| modified(p));
        cfg.rebase();
        cfg
    }

    /// Treat the config as it stands as "what is on disk". Call it after
    /// applying command-line overrides, so `--engine x` lasts for that run
    /// instead of being written back by the next unrelated save.
    pub fn rebase(&mut self) {
        self.baseline = serde_json::to_value(&*self).ok();
    }

    /// Pick up changes another wrat made (the app while the terminal is open,
    /// a second window, a hand edit). Cheap enough to call every second: one
    /// stat, and a read only when the file actually changed. True if it did.
    pub fn refresh(&mut self) -> bool {
        let Some(path) = Self::path() else { return false };
        let now = modified(&path);
        if now == self.seen {
            return false;
        }
        *self = Config::load();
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
    /// last saw, and write that.
    pub fn save(&mut self) {
        let Some(path) = Self::path() else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(ours) = serde_json::to_value(&*self) else { return };
        let mut disk: serde_json::Value = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(serde_json::Value::Null);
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
        if std::fs::write(&tmp, json).is_err() {
            self.baseline = Some(base);
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            self.baseline = Some(base);
            return;
        }
        self.baseline = Some(ours);
        self.seen = modified(&path);
    }

    pub fn model_for(&self, engine: &str) -> String {
        self.models
            .get(engine)
            .cloned()
            .unwrap_or_else(|| crate::engine::default_model(engine).to_string())
    }

    /// API key for a cloud engine: its env var wins, config second.
    pub fn api_key_for(&self, engine: &str) -> Option<String> {
        let env_key = match crate::engine::cloud::provider(engine) {
            Some(p) => p.env_key,
            // Not a speech engine, but the clean-up can run on it.
            None => match crate::polish::backend(engine).map(|b| b.env_key).filter(|k| !k.is_empty()) {
                Some(k) => k,
                None => return None,
            },
        };
        std::env::var(env_key)
            .ok()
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
        ]
        .into_iter()
        .filter_map(|(combo, source)| Some((combo?.to_string(), source)))
        // A hand-edited config can repeat a combo across slots; the first
        // (main) one wins rather than registering it twice.
        .fold(Vec::new(), |mut seen: Vec<(String, Option<&'static str>)>, (c, s)| {
            if !seen.iter().any(|(have, _)| *have == c) {
                seen.push((c, s));
            }
            seen
        })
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

fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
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
    let Value::Object(disk_map) = disk else { return };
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
        let base = json!({"viz": "bars", "look": {"meter": true, "fps": 30}, "api_keys": {"groq": "a"}});
        let mut disk = json!({"viz": "bars", "look": {"meter": false, "fps": 30}, "api_keys": {"groq": "a", "openai": "b"}});
        let stale = json!({"viz": "rings", "look": {"meter": true, "fps": 30}, "api_keys": {"groq": "a"}});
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
        merge_changes(&serde_json::Value::Null, &json!({"viz": "bars", "look": {"meter": true}}), &mut fresh);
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
}
