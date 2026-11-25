//! Transcription history: an append-only log of everything wrat has
//! transcribed, stored as JSON-lines so appends never rewrite the file and a
//! crash can't corrupt earlier entries. The History screen reads this back
//! newest-first; each entry's text doubles as its title.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

/// One transcription. `audio` is the kept recording path when the user has
/// "keep recordings" on, else None.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub text: String,
    pub timestamp: u64,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub audio: Option<String>,
}

impl Entry {
    /// One-line title for the list: first line, whitespace-collapsed, capped.
    pub fn title(&self) -> String {
        let first = self.text.lines().next().unwrap_or("").trim();
        let collapsed: String = first.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            "(empty)".into()
        } else {
            collapsed
        }
    }

    /// The name of the file this came from, when it was a transcribed file
    /// rather than a take: its `audio` is then that file, wherever it lives,
    /// and not a recording of wrat's own.
    pub fn source_file(&self) -> Option<String> {
        let audio = std::path::Path::new(self.audio.as_deref()?);
        if audio.starts_with(recordings_dir()) {
            return None;
        }
        Some(crate::media::file_name(audio))
    }
}

pub fn file_path() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("wrat").join("history.jsonl"))
}

/// Directory kept recordings live in (shown in the UI, opened in Finder).
pub fn recordings_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat")
        .join("recordings")
}

/// Append one entry. Best-effort, history is a nicety, never fail a
/// transcription because the log couldn't be written.
pub fn append(entry: &Entry) {
    let Some(path) = file_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(line) = serde_json::to_string(entry) else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Load all entries, newest first. Skips malformed lines rather than failing.
pub fn load() -> Vec<Entry> {
    let Some(path) = file_path() else {
        return Vec::new();
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut entries: Vec<Entry> = content
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    entries.reverse();
    entries
}

/// The entries written after byte `from` of the log, oldest first, and where
/// the last whole line ends: read from there next time. A line still being
/// written is left for then. `from` must be where a line starts (0, or what
/// an earlier call returned); if the byte before it is not a line's end the
/// file was rewritten meanwhile, and this says so with `None`.
pub fn read_from(path: &std::path::Path, from: u64) -> Option<(Vec<Entry>, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return (from == 0).then(|| (Vec::new(), 0));
    };
    let back = from.min(1);
    f.seek(SeekFrom::Start(from - back)).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    if back == 1 && bytes.first() != Some(&b'\n') {
        return None;
    }
    let body = &bytes[back as usize..];
    let whole = body.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let entries = String::from_utf8_lossy(&body[..whole])
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    Some((entries, from + whole as u64))
}

/// Something that changes when the log is replaced rather than added to
/// (a delete or a clear writes a new file in its place).
pub fn file_identity(path: &std::path::Path) -> Option<u64> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(meta.ino())
    }
    #[cfg(not(unix))]
    {
        meta.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64)
    }
}

/// Overwrite the log with `entries` (kept newest-first in memory, written
/// oldest-first on disk). Used after a delete or a clear.
pub fn save_all(entries: &[Entry]) {
    let Some(path) = file_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut body = String::new();
    for e in entries.iter().rev() {
        if let Ok(line) = serde_json::to_string(e) {
            body.push_str(&line);
            body.push('\n');
        }
    }
    // Write-then-rename: a crash halfway through a plain write truncated the
    // whole history.
    let tmp = path.with_extension(format!("jsonl.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Reveal a path in Finder (macOS), the file manager (Linux), or Explorer.
pub fn reveal(path: &std::path::Path) {
    use crate::child::spawn_detached;
    use std::process::Command;
    #[cfg(target_os = "macos")]
    {
        // -R selects the file in its folder; on a directory it opens it.
        if path.is_dir() {
            let _ = spawn_detached(Command::new("open").arg(path));
        } else {
            let _ = spawn_detached(Command::new("open").arg("-R").arg(path));
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = spawn_detached(Command::new("xdg-open").arg(path));
    }
    #[cfg(target_os = "windows")]
    {
        if path.is_dir() {
            let _ = spawn_detached(Command::new("explorer").arg(path));
        } else {
            let _ = spawn_detached(Command::new("explorer").arg("/select,").arg(path));
        }
    }
}

/// Delete kept recordings older than `days`. Only ever called when the user
/// asked for a limit (`keep_days` above 0), and only touches wrat's own files.
/// Returns how many went.
pub fn prune_recordings(days: u32) -> usize {
    if days == 0 {
        return 0;
    }
    let limit = std::time::Duration::from_secs(days as u64 * 86_400);
    let Ok(entries) = std::fs::read_dir(recordings_dir()) else { return 0 };
    let mut gone = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let ours = name.starts_with("wrat-") && (name.ends_with(".m4a") || name.ends_with(".wav"));
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|age| age > limit)
            .unwrap_or(false);
        if ours && old && std::fs::remove_file(&path).is_ok() {
            gone += 1;
        }
    }
    gone
}

/// Size of the recordings folder in bytes and how many files it holds.
pub fn recordings_usage() -> (u64, usize) {
    let Ok(entries) = std::fs::read_dir(recordings_dir()) else { return (0, 0) };
    entries.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |(b, n), m| (b + m.len(), n + 1))
}
