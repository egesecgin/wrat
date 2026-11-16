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
        let mut cfg: Config = Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if let Some(key) = cfg.groq_api_key.take() {
            cfg.api_keys.entry("groq".into()).or_insert(key);
        }
        cfg
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Write-then-rename: the file holds API keys, and a crash halfway
        // through an in-place write left a truncated file that `load` reads as
        // "no config", silently dropping every key and setting. Owner-only
        // permissions for the same reason.
        let Ok(json) = serde_json::to_string_pretty(self) else { return };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(&tmp, &path);
    }

    pub fn model_for(&self, engine: &str) -> String {
        self.models
            .get(engine)
            .cloned()
            .unwrap_or_else(|| crate::engine::default_model(engine).to_string())
    }

    /// API key for a cloud engine: its env var wins, config second.
    pub fn api_key_for(&self, engine: &str) -> Option<String> {
        let env_key = crate::engine::cloud::provider(engine).map(|p| p.env_key)?;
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
