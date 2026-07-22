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

/// Append one entry. Best-effort — history is a nicety, never fail a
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
    let _ = std::fs::write(path, body);
}

/// Reveal a path in Finder (macOS), the file manager (Linux), or Explorer.
pub fn reveal(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    {
        // -R selects the file in its folder; on a directory it opens it.
        if path.is_dir() {
            let _ = std::process::Command::new("open").arg(path).spawn();
        } else {
            let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        if path.is_dir() {
            let _ = std::process::Command::new("explorer").arg(path).spawn();
        } else {
            let _ = std::process::Command::new("explorer")
                .arg("/select,")
                .arg(path)
                .spawn();
        }
    }
}
