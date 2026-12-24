pub mod cloud;
pub mod library;
mod mlx;
mod parakeet;
pub(crate) mod quick;
mod whisper_cpp;
mod whistle;

use std::path::PathBuf;

/// Engine ids in display order: on-device first, then cloud.
pub const ENGINES: [&str; 10] = [
    "mlx",
    "parakeet",
    "whispercpp",
    "whistle",
    "openai",
    "groq",
    "mistral",
    "fireworks",
    "elevenlabs",
    "deepgram",
];

/// The engine to use when none is chosen yet: the first in `ENGINES` that can
/// run right now (on-device first, then a cloud one with a key), else
/// whisper.cpp, which has the best install story everywhere and whose install
/// hint is then what the user sees.
pub fn pick_default(cfg: &crate::config::Config) -> String {
    ENGINES
        .iter()
        .find(|id| available(id, cfg.api_key_for(id).as_deref()).is_ok())
        .map(|id| id.to_string())
        .unwrap_or_else(|| "whispercpp".to_string())
}

/// The engine `cfg` means: its `engine` when that is one wrat knows, else
/// `pick_default`. An empty `engine` (the default) means "pick for me".
pub fn resolve(cfg: &crate::config::Config) -> String {
    if ENGINES.contains(&cfg.engine.as_str()) {
        cfg.engine.clone()
    } else {
        pick_default(cfg)
    }
}

/// whisper.cpp is built into this wrat: it needs nothing installed.
pub const WHISPER_LINKED: bool = whisper_cpp::LINKED;

/// Let go of a speech model kept loaded between takes (whisper.cpp's), to
/// free its memory now. It is also let go after a few idle minutes and,
/// by itself, before the process exits.
pub fn release_models() {
    whisper_cpp::release();
}

pub fn is_cloud(engine: &str) -> bool {
    cloud::provider(engine).is_some()
}

/// Everything a worker thread needs to run one transcription, owned.
#[derive(Clone)]
pub struct Job {
    pub wav: PathBuf,
    pub model: String,
    pub language: Option<String>,
    pub api_key: Option<String>,
    /// Words the speech model should expect (your dictionary).
    pub hint: Option<String>,
}

#[derive(Clone)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub status: ModelStatus,
}

#[derive(Clone, PartialEq)]
pub enum ModelStatus {
    /// Present on disk / in cache.
    Installed,
    /// Fetched automatically by the engine on first use.
    AutoDownload,
    /// We can download it in-app.
    NeedsDownload { url: String, dest: PathBuf },
    /// Lives on someone else's computer.
    Cloud,
}

pub fn label(engine: &str) -> &'static str {
    match engine {
        "mlx" => "MLX Whisper",
        "parakeet" => "Parakeet MLX",
        "whispercpp" => "whisper.cpp",
        "whistle" => "Whistle",
        _ => cloud::provider(engine)
            .map(|p| p.label)
            .unwrap_or("unknown"),
    }
}

pub fn default_model(engine: &str) -> &'static str {
    match engine {
        "mlx" => "mlx-community/whisper-large-v3-turbo",
        "parakeet" => "mlx-community/parakeet-tdt-0.6b-v3",
        "whispercpp" => "base.en",
        "whistle" => "whistle",
        // Cloud providers list their recommended model first, so there is no
        // second table to keep in sync (there used to be, and it drifted).
        _ => cloud::first_model(engine).unwrap_or(""),
    }
}

/// Why an engine can't run right now, laid out for a UI: a plain sentence,
/// and apart from it what to do about it. `Display` joins them into one line
/// for a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    /// One or two plain sentences, e.g. "Parakeet MLX is not installed."
    pub message: String,
    /// A shell command that fixes it, to show on its own (and to copy), e.g.
    /// "uv tool install parakeet-mlx". None when there is nothing to run.
    pub command: Option<String>,
    /// A web page that helps: where to get an API key, a download page.
    pub url: Option<String>,
}

impl Missing {
    pub fn new(message: impl Into<String>) -> Missing {
        Missing {
            message: message.into(),
            command: None,
            url: None,
        }
    }

    fn run(mut self, command: &str) -> Missing {
        self.command = Some(command.to_string());
        self
    }

    fn link(mut self, url: &str) -> Missing {
        self.url = Some(url.to_string());
        self
    }
}

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        if let Some(cmd) = &self.command {
            write!(f, " Run: {cmd}")?;
        }
        if let Some(url) = &self.url {
            write!(f, " See {url}")?;
        }
        Ok(())
    }
}

/// Ok(()) when the engine can run right now; otherwise what is missing, with
/// the install command or key instructions for this platform.
pub fn check(engine: &str, api_key: Option<&str>) -> Result<(), Missing> {
    match engine {
        "mlx" => mlx::available(),
        "parakeet" => parakeet::available(),
        "whispercpp" => whisper_cpp::available(),
        "whistle" => whistle::available(),
        _ => match cloud::provider(engine) {
            Some(p) => {
                if api_key.is_some() {
                    Ok(())
                } else {
                    Err(Missing::new(format!(
                        "{} needs an API key. Add one in settings, or set {}.",
                        p.label, p.env_key
                    ))
                    .link(p.key_url))
                }
            }
            None if engine.is_empty() => Err(Missing::new("No speech engine is chosen yet.")),
            None => Err(Missing::new(format!(
                "There is no speech engine called \"{engine}\"."
            ))),
        },
    }
}

/// `check`, as one line of text (see `Missing`'s `Display`).
pub fn available(engine: &str, api_key: Option<&str>) -> Result<(), String> {
    check(engine, api_key).map_err(|m| m.to_string())
}

pub fn models(engine: &str) -> Vec<ModelInfo> {
    if is_cloud(engine) {
        return cloud::models(engine);
    }
    library::list(engine)
        .into_iter()
        .map(|m| ModelInfo {
            detail: m.summary(),
            status: match &m.state {
                library::State::Ready { .. } => ModelStatus::Installed,
                library::State::ByTool => ModelStatus::AutoDownload,
                library::State::Missing => {
                    let files = library::files(engine, &m.id).unwrap_or_default();
                    match (files.first(), files.last()) {
                        (Some(first), Some(last)) => ModelStatus::NeedsDownload {
                            url: first.url.clone(),
                            dest: last.dest.clone(),
                        },
                        _ => ModelStatus::AutoDownload,
                    }
                }
            },
            id: m.id,
            label: m.label,
        })
        .collect()
}

/// What whisper.cpp answers when there were no words. The other engines
/// return an empty text.
pub(crate) const NOTHING_HEARD: &str = "No speech was recognised.";

pub fn transcribe(engine: &str, job: &Job) -> Result<String, String> {
    match engine {
        "mlx" => mlx::transcribe(job),
        "parakeet" => parakeet::transcribe(job),
        "whispercpp" => whisper_cpp::transcribe(job),
        "whistle" => whistle::transcribe(job),
        _ => cloud::transcribe(engine, job),
    }
}

/// The whisper and parakeet CLIs write one line per segment, so a paragraph of
/// speech arrives as a stack of short lines. Everything downstream (clipboard,
/// history titles) wants a single flowing line.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Last few lines of a child process's stderr, flattened into one line. A
/// Python traceback is 30 lines of noise and one useful last line, and the
/// error has to fit a single status row.
pub fn tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(4)..].join(" ")
}

/// The MLX backends let their CLI fetch models from Hugging Face on first use,
/// so "is it installed" means "is it in the hub cache".
pub fn hf_cached(repo: &str) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let cache = std::env::var("HF_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".cache").join("huggingface"));
    cache
        .join("hub")
        .join(format!("models--{}", repo.replace('/', "--")))
        .is_dir()
}

/// Where in-app downloaded models live.
pub fn models_dir() -> PathBuf {
    crate::folders::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat")
        .join("models")
}

/// PATH lookup plus the usual suspects GUI-launched terminals miss on macOS.
pub fn find_bin(names: &[&str]) -> Option<PathBuf> {
    let mut dirs_to_check: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] {
        dirs_to_check.push(PathBuf::from(extra));
    }
    if let Some(home) = dirs::home_dir() {
        dirs_to_check.push(home.join(".local").join("bin"));
    }
    for dir in dirs_to_check {
        for name in names {
            // On Windows a file with no extension beside a .cmd is a script
            // for some other shell and does not start.
            let endings: &[&str] = if cfg!(windows) {
                &[".exe", ".cmd"]
            } else {
                &[""]
            };
            for ending in endings {
                let candidate = dir.join(format!("{name}{ending}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Quick capability read on this machine: is it good for on-device whisper,
/// and which model class fits? Shown in onboarding.
pub struct Assessment {
    pub summary: String,
    pub on_device_ok: bool,
}

pub fn assess_machine() -> Assessment {
    let ram_gb = total_ram_gb();
    let apple_silicon = cfg!(all(target_os = "macos", target_arch = "aarch64"));

    let (verdict, ok) = if apple_silicon {
        match ram_gb {
            Some(r) if r >= 16 => ("great for on-device, MLX large-v3-turbo will fly", true),
            Some(_) => ("good for on-device, MLX small/base recommended", true),
            None => ("Apple Silicon, great for on-device MLX", true),
        }
    } else {
        match ram_gb {
            Some(r) if r >= 16 => ("good for on-device, whisper.cpp medium or smaller", true),
            Some(r) if r >= 8 => ("okay for on-device, whisper.cpp small/base", true),
            Some(_) => ("low RAM, tiny models only, cloud recommended", false),
            None => ("unknown specs, whisper.cpp base is a safe start", true),
        }
    };

    let chip = if apple_silicon {
        "Apple Silicon".to_string()
    } else {
        std::env::consts::ARCH.to_string()
    };
    let ram = ram_gb.map(|r| format!(", {r} GB RAM")).unwrap_or_default();
    Assessment {
        summary: format!("this machine ({chip}{ram}): {verdict}"),
        on_device_ok: ok,
    }
}

/// Asked once: the onboarding screen calls this on every frame, and on macOS
/// the answer used to cost a `sysctl` process each time, thirty a second.
pub(crate) fn total_ram_gb() -> Option<u64> {
    static RAM: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *RAM.get_or_init(read_total_ram_gb)
}

fn read_total_ram_gb() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(bytes >> 30)
    }
    #[cfg(target_os = "linux")]
    {
        let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb: u64 = meminfo
            .lines()
            .find(|l| l.starts_with("MemTotal:"))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        Some(kb >> 20)
    }
    #[cfg(windows)]
    {
        crate::win::ram_gb()
    }
}

// ── downloading a model ─────────────────────────────────────────────────────

/// A model download running on a worker thread; whoever draws it reads the
/// counters. Every file is pinned and checked (see `library`).
pub struct Download {
    pub engine: String,
    pub model_id: String,
    pub received: std::sync::atomic::AtomicU64,
    pub total: std::sync::atomic::AtomicU64,
    pub done: std::sync::Mutex<Option<Result<(), String>>>,
    cancel: std::sync::atomic::AtomicBool,
}

impl Download {
    /// Start fetching the model `model_id` of `engine`. Returns at once. The
    /// `url` and `dest` a `ModelStatus::NeedsDownload` carries are not used:
    /// what is fetched, and where to, is the library's pinned list.
    pub fn start(
        engine: &str,
        model_id: &str,
        url: String,
        dest: PathBuf,
    ) -> std::sync::Arc<Download> {
        let _ = (url, dest);
        match library::files(engine, model_id) {
            Some(files) => Download::spawn(engine, model_id, files),
            None => {
                let dl = Download::new(engine, model_id);
                if let Ok(mut done) = dl.done.lock() {
                    *done = Some(Err(format!("{model_id} is not a model wrat can download")));
                }
                std::sync::Arc::new(dl)
            }
        }
    }

    fn new(engine: &str, model_id: &str) -> Download {
        Download {
            engine: engine.to_string(),
            model_id: model_id.to_string(),
            received: Default::default(),
            total: Default::default(),
            done: std::sync::Mutex::new(None),
            cancel: Default::default(),
        }
    }

    /// Fetch exactly these files (the library's, or a test's), checked.
    pub fn spawn(
        engine: &str,
        model_id: &str,
        files: Vec<library::File>,
    ) -> std::sync::Arc<Download> {
        let dl = std::sync::Arc::new(Download::new(engine, model_id));
        let worker = dl.clone();
        std::thread::spawn(move || {
            let result = library::fetch_all(&files, &worker);
            if let Ok(mut done) = worker.done.lock() {
                *done = Some(result);
            }
        });
        dl
    }

    /// Stop. The download finishes with `library::CANCELLED` and leaves
    /// nothing behind.
    pub fn cancel(&self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 0.0..1.0 once the size is known.
    pub fn progress(&self) -> Option<f64> {
        use std::sync::atomic::Ordering;
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.received.load(Ordering::Relaxed) as f64 / total as f64).min(1.0))
    }

    pub fn finished(&self) -> Option<Result<(), String>> {
        self.done.lock().ok().and_then(|g| g.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_engine_is_kept_and_an_empty_one_is_picked() {
        let mut cfg = crate::config::Config::default();
        cfg.engine = "groq".into();
        assert_eq!(resolve(&cfg), "groq");
        cfg.engine = String::new();
        assert!(ENGINES.contains(&resolve(&cfg).as_str()));
        cfg.engine = "nonsense".into();
        assert!(ENGINES.contains(&resolve(&cfg).as_str()));
    }

    #[test]
    fn missing_reads_as_one_line_and_keeps_its_parts() {
        let m = Missing::new("Parakeet MLX is not installed.").run("uv tool install parakeet-mlx");
        assert_eq!(
            m.to_string(),
            "Parakeet MLX is not installed. Run: uv tool install parakeet-mlx"
        );
        let key = check("groq", None).unwrap_err();
        assert!(key.message.contains("API key") && key.command.is_none() && key.url.is_some());
        assert!(check("groq", Some("k")).is_ok());
    }
}
