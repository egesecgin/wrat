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

/// Every extension `is_media` takes, audio first: for a file picker's filter
/// and a bundle's document types.
pub fn extensions() -> Vec<&'static str> {
    AUDIO_EXTS
        .iter()
        .chain(VIDEO_EXTS.iter())
        .copied()
        .collect()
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
        out.extend(
            shell_words(line)
                .into_iter()
                .map(PathBuf::from)
                .filter(|p| p.is_file()),
        );
    }
    out
}

/// Split like the shell of this system: spaces separate, quotes group and,
/// except on Windows, a backslash keeps the next character.
fn shell_words(line: &str) -> Vec<String> {
    split_words(line, !cfg!(windows))
}

/// `unix`: single quotes and backslashes mean something. In a Windows path the
/// one is a letter like any other and the other separates folders.
fn split_words(line: &str, unix: bool) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    let mut started = false;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') | (None, '\\') if unix => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                    started = true;
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"') | (None, '\'') if c == '"' || unix => {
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
    // Two conversions in the same millisecond (a queue of files, pieces of
    // one) must not write the same file.
    static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out = std::env::temp_dir().join(format!(
        "wrat-file-{stamp}-{}-{n}.{target_ext}",
        std::process::id()
    ));

    if let Some(ffmpeg) = crate::engine::find_bin(&["ffmpeg"]) {
        let mut cmd = std::process::Command::new(ffmpeg);
        crate::child::quiet(&mut cmd);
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

/// The file's name as people see it in Finder.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

/// Whether `path` is a file wrat can transcribe, as one plain line when not.
pub fn check_file(path: &Path) -> Result<(), String> {
    let name = file_name(path);
    if path.is_dir() {
        return Err(format!("{name} is a folder, not an audio or video file"));
    }
    if !is_media(path) {
        return Err(format!("{name} is not an audio or video file"));
    }
    match std::fs::File::open(path) {
        Ok(_) if path.is_file() => Ok(()),
        _ => Err(format!("{name} could not be read")),
    }
}

/// Seconds of audio per piece when a file is too long for one upload: at the
/// 48 kbps m4a `convert` writes, ten minutes is about 3.6 MB.
const CHUNK_SECS: u32 = 600;

/// A media file made ready for an engine: the pieces to transcribe, in order,
/// and the temporary files to delete once done.
pub struct Prepared {
    pub pieces: Vec<PathBuf>,
    temp: Vec<PathBuf>,
}

impl Prepared {
    /// Delete the temporary conversions; the original file is never touched.
    pub fn cleanup(&self) {
        for p in &self.temp {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Ready any audio or video file for `engine`. An engine on this machine
/// gets what `prepare` gives a take. A cloud engine always gets a compressed
/// upload under its size cap; a file too long for one upload is cut into
/// pieces of ten minutes, each compressed, transcribed one after the other.
pub fn prepare_file(path: &Path, engine: &str) -> Result<Prepared, String> {
    prepare_file_with(path, engine, CLOUD_MAX_BYTES, CHUNK_SECS)
}

fn prepare_file_with(
    path: &Path,
    engine: &str,
    cap: u64,
    chunk_secs: u32,
) -> Result<Prepared, String> {
    check_file(path)?;
    let name = file_name(path);
    let unreadable = |e: String| {
        format!(
            "{name} could not be read as audio ({})",
            e.lines().last().unwrap_or("").trim()
        )
    };
    if !crate::engine::is_cloud(engine) {
        let prepared = prepare(path, engine).map_err(unreadable)?;
        let temp = if is_temp_conversion(path, &prepared) {
            vec![prepared.clone()]
        } else {
            Vec::new()
        };
        return Ok(Prepared {
            pieces: vec![prepared],
            temp,
        });
    }
    // Always squeezed to speech-sized m4a (16 kHz mono, 48 kbps): an upload
    // is never raw PCM or a video track, and a file that does not decode is
    // found here, before anything is sent.
    let m4a = convert(path, "m4a").map_err(unreadable)?;
    if std::fs::metadata(&m4a).map(|m| m.len()).unwrap_or(0) <= cap {
        return Ok(Prepared {
            pieces: vec![m4a.clone()],
            temp: vec![m4a],
        });
    }
    let _ = std::fs::remove_file(&m4a);
    // Too long for one upload even compressed: pieces, each its own upload.
    let wav = convert(path, "wav").map_err(unreadable)?;
    let cut = split_wav(&wav, chunk_secs);
    let _ = std::fs::remove_file(&wav);
    let cut = cut?;
    let mut prepared = Prepared {
        pieces: Vec::new(),
        temp: Vec::new(),
    };
    for piece in cut {
        let out = piece.with_extension("m4a");
        let done = transcode_m4a(&piece, &out);
        let _ = std::fs::remove_file(&piece);
        if let Err(e) = done {
            prepared.cleanup();
            return Err(e);
        }
        prepared.temp.push(out.clone());
        prepared.pieces.push(out);
    }
    Ok(prepared)
}

/// Cut a 16 kHz mono wav into pieces of `secs` seconds, next to it.
fn split_wav(wav: &Path, secs: u32) -> Result<Vec<PathBuf>, String> {
    let mut reader = hound::WavReader::open(wav)
        .map_err(|e| format!("could not read the converted audio: {e}"))?;
    let spec = reader.spec();
    let per = (spec.sample_rate as usize * spec.channels as usize * secs.max(1) as usize).max(1);
    let mut pieces = Vec::new();
    let mut writer: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>> = None;
    let mut written = 0usize;
    for sample in reader.samples::<i16>() {
        let sample = sample.map_err(|e| format!("could not read the converted audio: {e}"))?;
        if writer.is_none() || written == per {
            if let Some(w) = writer.take() {
                w.finalize().map_err(|e| e.to_string())?;
            }
            let path = wav.with_file_name(format!(
                "{}-part{}.wav",
                wav.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("wrat-file"),
                pieces.len() + 1
            ));
            writer = Some(hound::WavWriter::create(&path, spec).map_err(|e| e.to_string())?);
            pieces.push(path);
            written = 0;
        }
        if let Some(w) = writer.as_mut() {
            w.write_sample(sample).map_err(|e| e.to_string())?;
        }
        written += 1;
    }
    if let Some(w) = writer.take() {
        w.finalize().map_err(|e| e.to_string())?;
    }
    if pieces.is_empty() {
        return Err("the file has no audio".into());
    }
    Ok(pieces)
}

/// Transcode a finished recording to 16 kHz mono m4a at `dest`. Used to
/// archive recordings compactly: speech lands around a fifth of the WAV size
/// (~0.36 MB/min vs ~1.8), and every cloud engine accepts m4a directly.
pub fn transcode_m4a(src: &Path, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Some(ffmpeg) = crate::engine::find_bin(&["ffmpeg"]) {
        let mut cmd = std::process::Command::new(ffmpeg);
        // No stdin: ffmpeg reads keys from the terminal it would share.
        let ok = crate::child::quiet(&mut cmd)
            .stdin(std::process::Stdio::null())
            .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(src)
            .args([
                "-vn", "-ac", "1", "-ar", "16000", "-c:a", "aac", "-b:a", "48k",
            ])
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
    use super::*;

    /// A few seconds of a tone as 16 kHz mono wav, in a fresh folder.
    fn tone(name: &str, secs: u32) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wrat-media-test-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}.wav"));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..16_000 * secs {
            w.write_sample(((i as f32 * 0.07).sin() * 8000.0) as i16)
                .unwrap();
        }
        w.finalize().unwrap();
        path
    }

    #[test]
    fn files_that_are_not_media_say_so_in_one_line() {
        let dir =
            std::env::temp_dir().join(format!("wrat-media-test-{}-check", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.pdf");
        std::fs::write(&notes, b"%PDF").unwrap();
        assert_eq!(
            check_file(&notes).unwrap_err(),
            "notes.pdf is not an audio or video file"
        );
        assert_eq!(
            check_file(&dir.join("gone.mp3")).unwrap_err(),
            "gone.mp3 could not be read"
        );
        assert!(check_file(&dir).unwrap_err().contains("folder"));
        let bad = dir.join("broken.m4a");
        std::fs::write(&bad, b"not audio at all").unwrap();
        let e = prepare_file(&bad, "groq")
            .err()
            .expect("garbage is refused");
        assert!(
            e.starts_with("broken.m4a could not be read as audio") || e.contains("broken.m4a"),
            "{e}"
        );
        assert!(!e.contains('\n'), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A cloud engine never gets raw wav, and a file too long for one upload
    /// goes up in compressed pieces that add up to all of it.
    #[test]
    fn a_cloud_upload_is_compressed_and_long_files_go_in_pieces() {
        let wav = tone("cloud", 3);
        let one = prepare_file(&wav, "groq").unwrap();
        assert_eq!(one.pieces.len(), 1);
        assert_eq!(
            ext_of(&one.pieces[0]),
            "m4a",
            "wav is compressed before it is sent"
        );
        assert!(
            std::fs::metadata(&one.pieces[0]).unwrap().len()
                < std::fs::metadata(&wav).unwrap().len()
        );
        one.cleanup();
        assert!(!one.pieces[0].exists());
        // A cap no single upload fits: one-second pieces.
        let cut = prepare_file_with(&wav, "groq", 1, 1).unwrap();
        assert_eq!(cut.pieces.len(), 3, "{:?}", cut.pieces);
        assert!(cut.pieces.iter().all(|p| ext_of(p) == "m4a" && p.exists()));
        cut.cleanup();
        assert!(cut.pieces.iter().all(|p| !p.exists()));
        assert!(wav.exists(), "the original is never touched");
        // An engine on this machine hears the file as it is.
        let local = prepare_file(&wav, "whispercpp").unwrap();
        assert_eq!(local.pieces, vec![wav.clone()]);
        let _ = std::fs::remove_dir_all(wav.parent().unwrap());
    }

    #[test]
    fn a_dropped_windows_path_keeps_its_backslashes() {
        assert_eq!(
            split_words(r#""C:\Users\Al O'Hara\talk 1.mp3" D:\b's.wav"#, false),
            [r"C:\Users\Al O'Hara\talk 1.mp3", r"D:\b's.wav"]
        );
    }

    #[test]
    fn dropped_names_are_unescaped_like_a_shell_would() {
        let shell_words = |line: &str| split_words(line, true);
        assert_eq!(
            shell_words(r"/tmp/Meeting\ \(1\).m4a"),
            ["/tmp/Meeting (1).m4a"]
        );
        assert_eq!(
            shell_words(r"/a/one.mp3 /a/two\ three.mp3"),
            ["/a/one.mp3", "/a/two three.mp3"]
        );
        assert_eq!(
            shell_words("'/a/it''s.wav' \"/b/c d.wav\""),
            ["/a/its.wav", "/b/c d.wav"]
        );
        assert_eq!(shell_words("'"), [""]);
        assert!(shell_words("   ").is_empty());
    }
}
