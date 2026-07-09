//! whisper.cpp backend — the cross-platform workhorse (Metal on macOS,
//! CPU/CUDA/Vulkan elsewhere). Shells out to `whisper-cli`; ggml models are
//! downloaded in-app from Hugging Face into the wrat data dir.

use super::{Job, ModelInfo, ModelStatus};
use std::path::PathBuf;
use std::process::Command;

const BIN_NAMES: [&str; 3] = ["whisper-cli", "whisper-cpp", "whisper-cpp-cli"];

const CATALOG: [(&str, &str); 9] = [
    ("tiny", "~75 MB · multilingual · fastest"),
    ("tiny.en", "~75 MB · english · fastest"),
    ("base", "~140 MB · multilingual"),
    ("base.en", "~140 MB · english · recommended"),
    ("small", "~470 MB · multilingual"),
    ("small.en", "~470 MB · english"),
    ("medium", "~1.5 GB · multilingual"),
    ("medium.en", "~1.5 GB · english"),
    ("large-v3-turbo", "~1.6 GB · multilingual · best"),
];

pub fn available() -> Result<(), String> {
    if super::find_bin(&BIN_NAMES).is_some() {
        return Ok(());
    }
    let hint = if cfg!(target_os = "macos") {
        "install with: brew install whisper-cpp"
    } else if cfg!(target_os = "windows") {
        "grab whisper-cli from github.com/ggml-org/whisper.cpp releases, put it on PATH"
    } else {
        "install whisper.cpp (Arch: pacman -S whisper.cpp · or build from source)"
    };
    Err(hint.into())
}

fn model_path(id: &str) -> PathBuf {
    super::models_dir().join(format!("ggml-{id}.bin"))
}

fn model_url(id: &str) -> String {
    format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{id}.bin")
}

pub fn models() -> Vec<ModelInfo> {
    CATALOG
        .iter()
        .map(|(id, detail)| {
            let dest = model_path(id);
            ModelInfo {
                id: id.to_string(),
                label: id.to_string(),
                detail: detail.to_string(),
                status: if dest.is_file() {
                    ModelStatus::Installed
                } else {
                    ModelStatus::NeedsDownload {
                        url: model_url(id),
                        dest,
                    }
                },
            }
        })
        .collect()
}

pub fn transcribe(job: &Job) -> Result<String, String> {
    let bin = super::find_bin(&BIN_NAMES).ok_or("whisper-cli not found")?;
    let model = model_path(&job.model);
    if !model.is_file() {
        return Err(format!(
            "model '{}' not downloaded — grab it in settings (s)",
            job.model
        ));
    }

    let mut cmd = Command::new(bin);
    cmd.arg("-m")
        .arg(&model)
        .arg("-f")
        .arg(&job.wav)
        .arg("-nt") // no timestamps
        .arg("-np") // no progress prints
        .arg("-l")
        .arg(job.language.as_deref().unwrap_or("auto"));

    let output = cmd
        .output()
        .map_err(|e| format!("could not run whisper-cli: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: String = stderr
            .lines()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!("whisper-cli failed: {tail}"));
    }

    // Same segment-per-line output as mlx — flatten to one line.
    let text = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return Err("whisper-cli returned empty output".into());
    }
    Ok(text)
}
