//! Whistle, Cactus Compute's 17 MB speech model: a small runner binary and
//! one weights file, both fetched in-app, nothing else to install. Runs on the
//! CPU in a few hundredths of a second per clip; accuracy is in Whisper-base
//! territory, so it is the instant option, not the most accurate one.
//!
//! Seven languages (en, de, fr, es, it, nl, pl), detected automatically.

use super::Missing;
use super::{Job, ModelInfo, ModelStatus};
use std::path::PathBuf;
use std::process::Command;

/// The runner release this was written against.
const RELEASE: &str = "4.1.1";
const WEIGHTS_URL: &str = "https://huggingface.co/Cactus-Compute/whistle/resolve/main/whistle.cact";

/// The runner's folder name for this machine, where one is published.
fn platform() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-arm64")
    } else {
        None
    }
}

fn dir() -> PathBuf {
    super::models_dir().join("whistle")
}

fn runner() -> PathBuf {
    dir().join("cactus")
}

fn weights() -> PathBuf {
    dir().join("whistle.cact")
}

pub fn available() -> Result<(), Missing> {
    if platform().is_none() {
        return Err(Missing::new("Whistle runs only on Macs with Apple Silicon for now."));
    }
    if runner().is_file() && weights().is_file() {
        Ok(())
    } else {
        Err(Missing::new("The Whistle model is not downloaded yet. Pick it in the model list to download it (18 MB)."))
    }
}

pub fn models() -> Vec<ModelInfo> {
    let ready = runner().is_file() && weights().is_file();
    vec![ModelInfo {
        id: "whistle".into(),
        label: "whistle".into(),
        detail: "~18 MB · 7 languages · instant".into(),
        status: if ready || platform().is_none() {
            ModelStatus::Installed
        } else {
            ModelStatus::NeedsDownload { url: WEIGHTS_URL.into(), dest: weights() }
        },
    }]
}

/// What has to arrive besides the weights: the runner itself.
pub fn companions() -> Vec<(String, PathBuf)> {
    match platform() {
        Some(p) if !runner().is_file() => vec![(
            format!("https://huggingface.co/Cactus-Compute/cactus/resolve/main/releases/{RELEASE}/{p}/cactus"),
            runner(),
        )],
        _ => Vec::new(),
    }
}

/// The runner is a program: make it one.
pub fn after_download() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(runner(), std::fs::Permissions::from_mode(0o755));
    }
}

pub fn transcribe(job: &Job) -> Result<String, String> {
    available().map_err(|m| m.to_string())?;
    let output = Command::new(runner())
        .arg("--model")
        .arg(weights())
        .arg("--audio")
        .arg(&job.wav)
        .output()
        .map_err(|e| format!("could not run Whistle: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Whistle failed: {}", super::tail(&format!("{stdout}\n{stderr}"))));
    }
    Ok(super::one_line(&text_of(&stdout)))
}

/// The runner answers in JSON with the transcript under "text". Take it from
/// there; if a version answers in plain text instead, that is the transcript.
fn text_of(stdout: &str) -> String {
    let json = stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with('{'))
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .or_else(|| serde_json::from_str::<serde_json::Value>(stdout.trim()).ok());
    match json {
        Some(v) => v["text"].as_str().unwrap_or_default().trim().to_string(),
        None => stdout.trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::text_of;

    #[test]
    fn the_transcript_is_found_in_whatever_the_runner_prints() {
        assert_eq!(text_of(r#"{"text":" Hello there.","language":"en","ttft_ms":11.1}"#), "Hello there.");
        assert_eq!(text_of("loading whistle.cact\n{\"text\": \"Two lines.\", \"decode_tps\": 1300}\n"), "Two lines.");
        assert_eq!(text_of("{\n  \"text\": \"Pretty printed.\"\n}\n"), "Pretty printed.");
        assert_eq!(text_of("Just the words.\n"), "Just the words.");
        assert_eq!(text_of(r#"{"text":""}"#), "");
    }
}
