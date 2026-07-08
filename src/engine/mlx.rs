//! MLX Whisper backend — Apple Silicon only. Shells out to the `mlx_whisper`
//! CLI (pip/pipx/uv installable) so we ship zero Python bindings. Models are
//! Hugging Face repos that mlx_whisper fetches and caches on first use.

use super::{Job, ModelInfo, ModelStatus};
use std::path::PathBuf;
use std::process::Command;

const CATALOG: [(&str, &str, &str); 9] = [
    (
        "mlx-community/whisper-large-v3-turbo",
        "large-v3-turbo",
        "~1.6 GB · multilingual · recommended",
    ),
    (
        "mlx-community/whisper-large-v3-mlx",
        "large-v3",
        "~2.9 GB · multilingual · highest accuracy",
    ),
    (
        "mlx-community/distil-whisper-large-v3",
        "distil-large-v3",
        "~1.5 GB · english · fast",
    ),
    (
        "mlx-community/whisper-medium-mlx",
        "medium",
        "~1.5 GB · multilingual",
    ),
    (
        "mlx-community/whisper-small.en-mlx",
        "small.en",
        "~470 MB · english",
    ),
    (
        "mlx-community/whisper-small-mlx",
        "small",
        "~470 MB · multilingual",
    ),
    (
        "mlx-community/whisper-base.en-mlx",
        "base.en",
        "~140 MB · english",
    ),
    (
        "mlx-community/whisper-base-mlx",
        "base",
        "~140 MB · multilingual",
    ),
    (
        "mlx-community/whisper-tiny-mlx",
        "tiny",
        "~75 MB · multilingual · fastest",
    ),
];

pub fn available() -> Result<(), String> {
    if !(cfg!(target_os = "macos") && cfg!(target_arch = "aarch64")) {
        return Err("MLX needs an Apple Silicon Mac — use whisper.cpp here".into());
    }
    if super::find_bin(&["mlx_whisper"]).is_some() {
        Ok(())
    } else {
        Err("install with: pip install mlx-whisper  (or: uv tool install mlx-whisper)".into())
    }
}

pub fn models() -> Vec<ModelInfo> {
    CATALOG
        .iter()
        .map(|(id, label, detail)| ModelInfo {
            id: id.to_string(),
            label: label.to_string(),
            detail: detail.to_string(),
            status: if hf_cached(id) {
                ModelStatus::Installed
            } else {
                ModelStatus::AutoDownload
            },
        })
        .collect()
}

/// mlx_whisper caches repos in the Hugging Face hub cache — peek there so the
/// model list can show what's already local.
fn hf_cached(repo: &str) -> bool {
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

pub fn transcribe(job: &Job) -> Result<String, String> {
    let bin = super::find_bin(&["mlx_whisper"])
        .ok_or("mlx_whisper not found — pip install mlx-whisper")?;

    let out_dir = std::env::temp_dir().join(format!("wrat-mlx-{}", std::process::id()));
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("could not create temp dir: {e}"))?;

    let mut cmd = Command::new(bin);
    cmd.arg(&job.wav)
        .arg("--model")
        .arg(&job.model)
        .arg("--output-dir")
        .arg(&out_dir)
        .arg("--output-format")
        .arg("txt")
        .arg("--task")
        .arg("transcribe");
    if let Some(lang) = &job.language {
        cmd.arg("--language").arg(lang);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("could not run mlx_whisper: {e}"))?;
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
        return Err(format!("mlx_whisper failed: {tail}"));
    }

    let stem = job
        .wav
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    let txt_path = out_dir.join(format!("{stem}.txt"));
    let text = std::fs::read_to_string(&txt_path)
        .map_err(|e| format!("mlx_whisper produced no output ({e})"))?;
    let _ = std::fs::remove_dir_all(&out_dir);
    Ok(one_line(&text))
}

/// whisper writes one line per segment, so a paragraph of speech arrives as a
/// stack of short lines. Everything downstream (clipboard, history titles)
/// wants a single flowing line, so collapse all whitespace runs into spaces.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
