//! Whistle, Cactus Compute's 17 MB speech model: a small runner binary and
//! one weights file, both fetched in-app, nothing else to install. Runs on the
//! CPU in a few hundredths of a second per clip; accuracy is in Whisper-base
//! territory, so it is the instant option, not the most accurate one.
//!
//! Seven languages (en, de, fr, es, it, nl, pl), detected automatically.

use super::Job;
use super::Missing;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The runner's folder name for this machine, where one is published.
fn platform() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-arm64")
    } else {
        None
    }
}

/// The languages it has, as its page lists them.
const LANGUAGES: [&str; 7] = ["en", "de", "fr", "es", "it", "nl", "pl"];

/// Whether it can transcribe this language code.
pub(crate) fn speaks(language: &str) -> bool {
    LANGUAGES.contains(&language)
}

fn has_both_files(dir: &Path) -> bool {
    dir.join(super::library::WHISTLE_RUNNER.2).is_file()
        && dir.join(super::library::WHISTLE_WEIGHTS.2).is_file()
}

/// Prefer a user-downloaded copy in wrat's models folder; fall back to a
/// bundled copy inside `Wrat.app/Contents/Resources/whistle`.
fn resolve_dir_from(downloaded: &Path, bundled: Option<&Path>) -> Option<PathBuf> {
    if has_both_files(downloaded) {
        Some(downloaded.to_path_buf())
    } else {
        bundled.filter(|d| has_both_files(d)).map(Path::to_path_buf)
    }
}

fn resolved_dir() -> Option<PathBuf> {
    let downloaded = super::library::whistle_dir();
    let bundled = super::library::bundled_whistle_dir();
    resolve_dir_from(&downloaded, bundled.as_deref())
}

pub fn available() -> Result<(), Missing> {
    if platform().is_none() {
        return Err(Missing::new(
            "Whistle runs only on Macs with Apple Silicon for now.",
        ));
    }
    if resolved_dir().is_some() {
        Ok(())
    } else {
        Err(Missing::new(
            "The Whistle model is not downloaded yet. Download it in the model list (18 MB).",
        ))
    }
}

pub fn transcribe(job: &Job) -> Result<String, String> {
    available().map_err(|m| m.to_string())?;
    let output = command(&job.wav, job.language.as_deref())?
        .output()
        .map_err(|e| format!("could not run Whistle: {e}"))?;
    answer(&output)
}

/// The runner, told what to transcribe. A language it lacks is left for it to
/// detect.
fn command(wav: &Path, language: Option<&str>) -> Result<Command, String> {
    let dir = resolved_dir().ok_or_else(|| {
        "The Whistle model is not downloaded yet. Download it in the model list (18 MB)."
            .to_string()
    })?;
    let mut cmd = Command::new(dir.join(super::library::WHISTLE_RUNNER.2));
    crate::child::quiet(&mut cmd)
        .arg("--model")
        .arg(dir.join(super::library::WHISTLE_WEIGHTS.2))
        .arg("--audio")
        .arg(wav);
    if let Some(language) = language.filter(|l| speaks(l)) {
        cmd.args(["--audio-language", language]);
    }
    Ok(cmd)
}

fn answer(output: &std::process::Output) -> Result<String, String> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Whistle failed: {}",
            super::tail(&format!("{stdout}\n{stderr}"))
        ));
    }
    Ok(unquoted(&super::one_line(&text_of(&stdout))).to_string())
}

/// Without a quotation mark at the very start or end that has no partner:
/// Whistle opens some questions with one and never closes it.
fn unquoted(text: &str) -> &str {
    let mark = |c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}');
    let mut text = text;
    if let Some(rest) = text.strip_prefix(['"', '\u{201c}']) {
        // The next one closes it, unless that one starts a quotation too.
        let paired = rest.find(mark).is_some_and(|i| {
            !rest[..i].ends_with(char::is_whitespace) && !rest[i..].starts_with('\u{201c}')
        });
        if !paired {
            text = rest.trim_start();
        }
    }
    if let Some(rest) = text.strip_suffix(['"', '\u{201d}']) {
        let paired = rest.rfind(mark).is_some_and(|i| {
            let before = &rest[..i];
            (before.is_empty() || before.ends_with(|c: char| c.is_whitespace() || c == '('))
                && !rest[i..].starts_with('\u{201d}')
        });
        // 27" is a size.
        if !paired && !rest.ends_with(|c: char| c.is_ascii_digit()) {
            text = rest.trim_end();
        }
    }
    text
}

/// `transcribe` for live words: two threads instead of four, and `stop` ends
/// the runner at once.
pub(crate) fn hear(
    wav: &Path,
    language: Option<&str>,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<String, String> {
    use std::process::Stdio;
    let mut child = command(wav, language)?
        .args(["--threads", "2"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run Whistle: {e}"))?;
    // Its answer is a few hundred bytes, so it never waits for a reader.
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(String::new());
        }
        match child.try_wait() {
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(4)),
            Ok(Some(_)) => break,
            Err(e) => return Err(format!("could not run Whistle: {e}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("could not run Whistle: {e}"))?;
    answer(&output)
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
    use super::{resolve_dir_from, text_of, unquoted};
    use crate::engine::library::{WHISTLE_RUNNER, WHISTLE_WEIGHTS};

    #[test]
    fn a_quotation_mark_without_a_partner_is_dropped() {
        for (heard, want) in [
            (
                "\"Can we move it to Thursday? It is late.",
                "Can we move it to Thursday? It is late.",
            ),
            (
                "Can we move it to Thursday?\"",
                "Can we move it to Thursday?",
            ),
            ("\u{201c}Can we move it?", "Can we move it?"),
            (
                "\"Can we call it \"done\" now?",
                "Can we call it \"done\" now?",
            ),
            (
                "We can call it \"done\" now.\"",
                "We can call it \"done\" now.",
            ),
        ] {
            assert_eq!(unquoted(heard), want);
        }
        for same in [
            "\"Yes,\" he said.",
            "He said \"yes.\"",
            "\"All of it.\"",
            "\"One\" and \"two\"",
            "She said \"wait and left.",
            "It is 27\"",
            "\u{201c}Yes.\u{201d}",
            "",
        ] {
            assert_eq!(unquoted(same), same);
        }
    }

    #[test]
    fn the_transcript_is_found_in_whatever_the_runner_prints() {
        assert_eq!(
            text_of(r#"{"text":" Hello there.","language":"en","ttft_ms":11.1}"#),
            "Hello there."
        );
        assert_eq!(
            text_of("loading whistle.cact\n{\"text\": \"Two lines.\", \"decode_tps\": 1300}\n"),
            "Two lines."
        );
        assert_eq!(
            text_of("{\n  \"text\": \"Pretty printed.\"\n}\n"),
            "Pretty printed."
        );
        assert_eq!(text_of("Just the words.\n"), "Just the words.");
        assert_eq!(text_of(r#"{"text":""}"#), "");
    }

    #[test]
    fn prefers_downloaded_whistle_and_falls_back_to_bundled() {
        let base = std::env::temp_dir().join(format!("wrat-whistle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let downloaded = base.join("downloaded");
        let bundled = base.join("bundled");
        std::fs::create_dir_all(&downloaded).unwrap();
        std::fs::create_dir_all(&bundled).unwrap();

        // Neither populated -> None.
        assert_eq!(resolve_dir_from(&downloaded, Some(&bundled)), None);

        // Bundled populated, downloaded empty -> falls back to bundled.
        std::fs::write(bundled.join(WHISTLE_RUNNER.2), b"r").unwrap();
        std::fs::write(bundled.join(WHISTLE_WEIGHTS.2), b"w").unwrap();
        assert_eq!(
            resolve_dir_from(&downloaded, Some(&bundled)),
            Some(bundled.clone())
        );

        // Partial downloaded copy still falls back to bundled.
        std::fs::write(downloaded.join(WHISTLE_RUNNER.2), b"r").unwrap();
        assert_eq!(
            resolve_dir_from(&downloaded, Some(&bundled)),
            Some(bundled.clone())
        );

        // Complete downloaded copy wins over bundled.
        std::fs::write(downloaded.join(WHISTLE_WEIGHTS.2), b"w").unwrap();
        assert_eq!(
            resolve_dir_from(&downloaded, Some(&bundled)),
            Some(downloaded.clone())
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
