//! MLX Whisper backend, Apple Silicon only. Shells out to the `mlx_whisper`
//! CLI (pip/pipx/uv installable) so we ship zero Python bindings. Models are
//! Hugging Face repos that mlx_whisper fetches and caches on first use.

use super::Missing;
use super::{Job, ModelInfo, ModelStatus};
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

pub fn available() -> Result<(), Missing> {
    if !(cfg!(target_os = "macos") && cfg!(target_arch = "aarch64")) {
        return Err(Missing::new("MLX Whisper needs a Mac with Apple Silicon. Use whisper.cpp on this computer."));
    }
    if super::find_bin(&["mlx_whisper"]).is_some() {
        Ok(())
    } else {
        Err(Missing::new("MLX Whisper is not installed.").run("pip install mlx-whisper"))
    }
}

pub fn models() -> Vec<ModelInfo> {
    CATALOG
        .iter()
        .map(|(id, label, detail)| ModelInfo {
            id: id.to_string(),
            label: label.to_string(),
            detail: detail.to_string(),
            status: if super::hf_cached(id) {
                ModelStatus::Installed
            } else {
                ModelStatus::AutoDownload
            },
        })
        .collect()
}

pub fn transcribe(job: &Job) -> Result<String, String> {
    let bin = super::find_bin(&["mlx_whisper"])
        .ok_or("mlx_whisper not found, pip install mlx-whisper")?;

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
    if let Some(hint) = &job.hint {
        cmd.arg("--initial-prompt").arg(hint);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("could not run mlx_whisper: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("mlx_whisper failed: {}", super::tail(&stderr)));
    }

    let stem = job
        .wav
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    let txt_path = out_dir.join(format!("{stem}.txt"));
    let text = std::fs::read_to_string(&txt_path);
    let _ = std::fs::remove_dir_all(&out_dir);
    // mlx_whisper catches its own failures, prints "Skipping ..." and exits 0,
    // so a missing ffmpeg or a failed model download looked like "no output
    // (os error 2)". What it printed is the actual reason.
    let text = text.map_err(|_| {
        let said = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let why = super::tail(&said);
        if why.trim().is_empty() {
            "mlx_whisper produced no transcript".to_string()
        } else {
            format!("mlx_whisper produced no transcript: {why}")
        }
    })?;
    Ok(super::one_line(&text))
}
