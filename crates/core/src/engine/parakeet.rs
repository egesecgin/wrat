//! Parakeet backend, Apple Silicon only. NVIDIA's Parakeet (TDT/RNNT) models
//! run through `parakeet-mlx`, the MLX port, which we shell out to exactly the
//! way the MLX Whisper backend does, so wrat still ships zero Python bindings.
//!
//! Why it is here at all when MLX Whisper already is: Parakeet is a different
//! architecture (token-and-duration transducer, not an encoder-decoder), and
//! it is roughly an order of magnitude faster per minute of audio at
//! whisper-large accuracy on English and the 25 European languages v3 covers.
//! On an M-series laptop that is the difference between "wait for it" and
//! "the text is already in your clipboard".
//!
//! Models are Hugging Face repos; parakeet-mlx fetches and caches them on
//! first use, same as mlx_whisper, so the status here is Installed or
//! AutoDownload and never NeedsDownload.

use super::Missing;
use super::{Job, ModelInfo, ModelStatus};
use std::process::Command;

const BIN: &str = "parakeet-mlx";

/// (hf repo, label, detail). Sizes are the real `model.safetensors` weights,
/// measured from the Hugging Face API, not guessed from the parameter count.
const CATALOG: [(&str, &str, &str); 5] = [
    (
        "mlx-community/parakeet-tdt-0.6b-v3",
        "tdt-0.6b-v3",
        "~2.5 GB · 25 european languages · recommended",
    ),
    (
        "mlx-community/parakeet-tdt-0.6b-v2",
        "tdt-0.6b-v2",
        "~2.5 GB · english · fastest at this accuracy",
    ),
    (
        "mlx-community/parakeet-tdt_ctc-110m",
        "tdt_ctc-110m",
        "~460 MB · english · tiny and instant",
    ),
    (
        "mlx-community/parakeet-tdt-1.1b",
        "tdt-1.1b",
        "~4.3 GB · multilingual · highest accuracy",
    ),
    (
        "mlx-community/parakeet-rnnt-0.6b",
        "rnnt-0.6b",
        "~2.5 GB · english · rnnt decoder",
    ),
];

pub fn available() -> Result<(), Missing> {
    if !(cfg!(target_os = "macos") && cfg!(target_arch = "aarch64")) {
        return Err(Missing::new("Parakeet runs on MLX, so it needs a Mac with Apple Silicon."));
    }
    if super::find_bin(&[BIN]).is_none() {
        return Err(Missing::new("Parakeet MLX is not installed.").run("uv tool install parakeet-mlx"));
    }
    // parakeet-mlx decodes its input through ffmpeg, and unlike the whisper
    // CLIs it will not even take a plain wav without it.
    if super::find_bin(&["ffmpeg"]).is_none() {
        return Err(Missing::new("Parakeet MLX also needs ffmpeg to read audio.").run("brew install ffmpeg"));
    }
    Ok(())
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
    let bin = super::find_bin(&[BIN]).ok_or("parakeet-mlx not found, uv tool install parakeet-mlx")?;

    let out_dir = std::env::temp_dir().join(format!("wrat-parakeet-{}", std::process::id()));
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("could not create temp dir: {e}"))?;

    // No --language flag exists: Parakeet detects the language itself, so the
    // language setting simply does not apply to this engine. Chunking is left
    // at the default (120 s windows, 15 s overlap), which is what the CLI uses
    // for long files and is fine for dictation-length clips too.
    let output = Command::new(bin)
        .arg(&job.wav)
        .arg("--model")
        .arg(&job.model)
        .arg("--output-dir")
        .arg(&out_dir)
        .arg("--output-format")
        .arg("txt")
        .output();

    let finish = |result: Result<String, String>| -> Result<String, String> {
        let _ = std::fs::remove_dir_all(&out_dir);
        result
    };

    let output = match output {
        Ok(o) => o,
        Err(e) => return finish(Err(format!("could not run parakeet-mlx: {e}"))),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return finish(Err(format!("parakeet-mlx failed: {}", super::tail(&stderr))));
    }

    let stem = job
        .wav
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    let text = match std::fs::read_to_string(out_dir.join(format!("{stem}.txt"))) {
        Ok(t) => t,
        Err(e) => return finish(Err(format!("parakeet-mlx produced no output ({e})"))),
    };
    finish(Ok(super::one_line(&text)))
}
