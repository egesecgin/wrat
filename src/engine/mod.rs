pub mod cloud;
mod mlx;
mod whisper_cpp;

use std::path::PathBuf;

/// Engine ids in display order: on-device first, then cloud.
pub const ENGINES: [&str; 8] = [
    "mlx",
    "whispercpp",
    "openai",
    "groq",
    "mistral",
    "fireworks",
    "elevenlabs",
    "deepgram",
];

pub fn is_cloud(engine: &str) -> bool {
    cloud::provider(engine).is_some()
}

/// Everything a worker thread needs to run one transcription, owned.
pub struct Job {
    pub wav: PathBuf,
    pub model: String,
    pub language: Option<String>,
    pub api_key: Option<String>,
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
        "whispercpp" => "whisper.cpp",
        _ => cloud::provider(engine).map(|p| p.label).unwrap_or("unknown"),
    }
}

pub fn default_model(engine: &str) -> &'static str {
    match engine {
        "mlx" => "mlx-community/whisper-large-v3-turbo",
        "whispercpp" => "base.en",
        _ => cloud::provider(engine)
            .and_then(|p| models_first(p.id))
            .unwrap_or(""),
    }
}

fn models_first(engine: &str) -> Option<&'static str> {
    cloud::provider(engine).and_then(|p| cloud::models(p.id).first().map(|_| ()))?;
    // First catalog entry is the recommended default for every provider.
    match engine {
        "openai" => Some("gpt-4o-mini-transcribe"),
        "groq" => Some("whisper-large-v3-turbo"),
        "mistral" => Some("voxtral-mini-latest"),
        "fireworks" => Some("whisper-v3-turbo"),
        "elevenlabs" => Some("scribe_v1"),
        "deepgram" => Some("nova-3"),
        _ => None,
    }
}

/// Ok(()) when the engine can run right now; Err(hint) with the install
/// command / key instruction for this platform otherwise.
pub fn available(engine: &str, api_key: Option<&str>) -> Result<(), String> {
    match engine {
        "mlx" => mlx::available(),
        "whispercpp" => whisper_cpp::available(),
        _ => match cloud::provider(engine) {
            Some(p) => {
                if api_key.is_some() {
                    Ok(())
                } else {
                    Err(format!("needs an API key: set {} (get one at {})", p.env_key, p.key_url))
                }
            }
            None => Err(format!("unknown engine '{engine}'")),
        },
    }
}

pub fn models(engine: &str) -> Vec<ModelInfo> {
    match engine {
        "mlx" => mlx::models(),
        "whispercpp" => whisper_cpp::models(),
        _ => cloud::models(engine),
    }
}

pub fn transcribe(engine: &str, job: &Job) -> Result<String, String> {
    match engine {
        "mlx" => mlx::transcribe(job),
        "whispercpp" => whisper_cpp::transcribe(job),
        _ => cloud::transcribe(engine, job),
    }
}

/// Where in-app downloaded models live.
pub fn models_dir() -> PathBuf {
    dirs::data_dir()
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
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            #[cfg(windows)]
            {
                let exe = dir.join(format!("{name}.exe"));
                if exe.is_file() {
                    return Some(exe);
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
            Some(r) if r >= 16 => ("great for on-device — MLX large-v3-turbo will fly", true),
            Some(_) => ("good for on-device — MLX small/base recommended", true),
            None => ("Apple Silicon — great for on-device MLX", true),
        }
    } else {
        match ram_gb {
            Some(r) if r >= 16 => ("good for on-device — whisper.cpp medium or smaller", true),
            Some(r) if r >= 8 => ("okay for on-device — whisper.cpp small/base", true),
            Some(_) => ("low RAM — tiny models only, cloud recommended", false),
            None => ("unknown specs — whisper.cpp base is a safe start", true),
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

fn total_ram_gb() -> Option<u64> {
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
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}
