//! Media-file transcription support: drag a file onto the wrat window (the
//! terminal pastes its path) or pass paths on the CLI, and wrat feeds it to
//! the current engine, converting first when the engine can't eat the format.
//!
//! Rules:
//! - cloud engines accept most compressed formats directly (whisper-style
//!   APIs take flac/mp3/mp4/m4a/ogg/opus/wav/webm), so small enough files
//!   pass through untouched;
//! - local engines (mlx_whisper reads a lot itself, whisper-cli wants wav)
//!   and oversized/odd files get converted to 16 kHz mono via ffmpeg, with
//!   afconvert as the macOS fallback for CoreAudio-known formats.

use std::path::{Path, PathBuf};

const AUDIO_EXTS: [&str; 10] = [
    "mp3", "wav", "m4a", "aac", "ogg", "opus", "flac", "webm", "aiff", "wma",
];
const VIDEO_EXTS: [&str; 8] = ["mp4", "mov", "m4v", "mkv", "avi", "mpg", "mpeg", "ts"];

/// Formats the whisper-style cloud APIs ingest without conversion.
const CLOUD_OK_EXTS: [&str; 9] = [
    "flac", "mp3", "mp4", "m4a", "mpeg", "ogg", "opus", "wav", "webm",
];

/// Stay under the common 25 MB API request cap with headroom.
const CLOUD_MAX_BYTES: u64 = 23 * 1024 * 1024;

pub fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn is_media(path: &Path) -> bool {
    let ext = ext_of(path);
    AUDIO_EXTS.contains(&ext.as_str()) || VIDEO_EXTS.contains(&ext.as_str())
}

pub fn mime_for(path: &Path) -> &'static str {
    match ext_of(path).as_str() {
        "mp3" | "mpga" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" | "mp4" | "m4v" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "webm" => "audio/webm",
        "aiff" => "audio/aiff",
        _ => "application/octet-stream",
    }
}

/// Terminal drag-and-drop arrives as pasted text: one path per drop, shell
/// escaping and quoting vary by terminal. Returns only paths that exist.
pub fn parse_dropped_paths(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        // A terminal pastes dropped files the way a shell would want them:
        // backslash-escaped or quoted, several on one line separated by spaces.
        // Only `\ ` used to be undone, so `Meeting (1).m4a` (pasted as
        // `Meeting\ \(1\).m4a`) and anything with a quote or ampersand in its
        // name was silently ignored.
        let whole = PathBuf::from(line.trim());
        if whole.is_file() {
            out.push(whole);
            continue;
        }
        out.extend(shell_words(line).into_iter().map(PathBuf::from).filter(|p| p.is_file()));
    }
    out
}

/// Split like a shell: spaces separate, quotes group, a backslash keeps the
/// next character.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    let mut started = false;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') | (None, '\\') => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                    started = true;
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '\'') | (None, '"') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (None, c) => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(cur);
    }
    words
}

/// Make `path` acceptable for `engine`. Returns the file to actually send,
/// which is either the original or a fresh temp conversion (16 kHz mono).
pub fn prepare(path: &Path, engine: &str) -> Result<PathBuf, String> {
    let ext = ext_of(path);
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);

    if crate::engine::is_cloud(engine) {
        if CLOUD_OK_EXTS.contains(&ext.as_str()) && size <= CLOUD_MAX_BYTES {
            return Ok(path.to_path_buf());
        }
        // Unsupported container or too big: squeeze to 16k mono m4a (~14 MB/h).
        let out = convert(path, "m4a")?;
        // Still over the cap means hours of audio. Say so now, not as a raw
        // HTTP 413 after the upload.
        if std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) > CLOUD_MAX_BYTES {
            let _ = std::fs::remove_file(&out);
            return Err(
                "too long for a cloud engine (25 MB upload cap even compressed), \
                 use an on-device engine or split the file"
                    .into(),
            );
        }
        Ok(out)
    } else if engine == "parakeet" {
        // parakeet-mlx requires ffmpeg and decodes anything through it.
        Ok(path.to_path_buf())
    } else if engine == "mlx" {
        // mlx_whisper decodes via ffmpeg itself when available; feed wav
        // otherwise so it never chokes.
        if ext == "wav" || crate::engine::find_bin(&["ffmpeg"]).is_some() {
            Ok(path.to_path_buf())
        } else {
            convert(path, "wav")
        }
    } else if is_whisper_wav(path) {
        // Already exactly what whisper-cli wants, which every wrat recording
        // is. Converting anyway cost a process and a temp file per take, and
        // without ffmpeg (a plain Linux or Windows box) it failed every take.
        Ok(path.to_path_buf())
    } else {
        // whisper-cli wants 16 kHz wav.
        convert(path, "wav")
    }
}

/// 16 kHz, mono, 16-bit PCM?
fn is_whisper_wav(path: &Path) -> bool {
    ext_of(path) == "wav"
        && hound::WavReader::open(path)
            .map(|r| {
                let s = r.spec();
                s.sample_rate == 16_000 && s.channels == 1 && s.bits_per_sample == 16
            })
            .unwrap_or(false)
}

fn convert(path: &Path, target_ext: &str) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let out = std::env::temp_dir().join(format!("wrat-file-{stamp}.{target_ext}"));

    if let Some(ffmpeg) = crate::engine::find_bin(&["ffmpeg"]) {
        let mut cmd = std::process::Command::new(ffmpeg);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(path)
            .args(["-vn", "-ac", "1", "-ar", "16000"]);
        if target_ext == "m4a" {
            cmd.args(["-c:a", "aac", "-b:a", "48k"]);
        }
        cmd.arg(&out);
        let output = cmd
            .output()
            .map_err(|e| format!("could not run ffmpeg: {e}"))?;
        if output.status.success() && out.is_file() {
            return Ok(out);
        }
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ffmpeg could not convert {}: {}",
            path.display(),
            err.lines().last().unwrap_or("unknown error")
        ));
    }

    // macOS fallback: afconvert reads CoreAudio formats (mp3/m4a/mp4/mov/…)
    // but not opus/webm/mkv.
    #[cfg(target_os = "macos")]
    {
        let (fmt_args, dst): (&[&str], &PathBuf) = if target_ext == "m4a" {
            (&["-f", "m4af", "-d", "aac", "-b", "48000", "-c", "1"], &out)
        } else {
            (&["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"], &out)
        };
        let output = std::process::Command::new("afconvert")
            .args(fmt_args)
            .arg(path)
            .arg(dst)
            .output()
            .map_err(|e| format!("could not run afconvert: {e}"))?;
        if output.status.success() && out.is_file() {
            return Ok(out);
        }
        Err(format!(
            "this format needs ffmpeg (brew install ffmpeg), afconvert couldn't read {}",
            path.display()
        ))
    }

    #[cfg(not(target_os = "macos"))]
    Err("converting this format needs ffmpeg, install it and retry".into())
}

/// True if `prepared` is a temp conversion we own (safe to delete after use).
pub fn is_temp_conversion(original: &Path, prepared: &Path) -> bool {
    original != prepared
}

/// Transcode a finished recording to 16 kHz mono m4a at `dest`. Used to
/// archive recordings compactly: speech lands around a fifth of the WAV size
/// (~0.36 MB/min vs ~1.8), and every cloud engine accepts m4a directly.
pub fn transcode_m4a(src: &Path, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Some(ffmpeg) = crate::engine::find_bin(&["ffmpeg"]) {
        let ok = std::process::Command::new(ffmpeg)
            .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(src)
            .args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "aac", "-b:a", "48k"])
            .arg(dest)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && dest.is_file() {
            return Ok(());
        }
    }
    #[cfg(target_os = "macos")]
    {
        // afconvert ships with macOS, so archiving still shrinks without ffmpeg.
        let ok = std::process::Command::new("afconvert")
            .args(["-f", "m4af", "-d", "aac", "-b", "48000", "-c", "1"])
            .arg(src)
            .arg(dest)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && dest.is_file() {
            return Ok(());
        }
    }
    Err("could not transcode the recording to m4a".into())
}

#[cfg(test)]
mod tests {
    use super::shell_words;

    #[test]
    fn dropped_names_are_unescaped_like_a_shell_would() {
        assert_eq!(shell_words(r"/tmp/Meeting\ \(1\).m4a"), ["/tmp/Meeting (1).m4a"]);
        assert_eq!(shell_words(r"/a/one.mp3 /a/two\ three.mp3"), ["/a/one.mp3", "/a/two three.mp3"]);
        assert_eq!(shell_words("'/a/it''s.wav' \"/b/c d.wav\""), ["/a/its.wav", "/b/c d.wav"]);
        assert_eq!(shell_words("'"), [""]);
        assert!(shell_words("   ").is_empty());
    }
}
