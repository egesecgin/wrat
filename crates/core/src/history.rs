//! Transcription history: an append-only log of everything wrat has
//! transcribed, stored as JSON-lines so appends never rewrite the file and a
//! crash can't corrupt earlier entries. The History screen reads this back
//! newest-first; each entry's text doubles as its title.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

/// One transcription. `audio` is the kept recording path when the user has
/// "keep recordings" on, else None.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub text: String,
    pub timestamp: u64,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub audio: Option<String>,
    /// The words as the engine heard them, when `text` is a cleaned up or
    /// rewritten version of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    /// The text before the last rewrite, for `undone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

impl Entry {
    /// This entry with a new text, from `polish::again`. The text it had is
    /// kept for `undone`, what was said in `raw`.
    pub fn rewritten(&self, text: String) -> Entry {
        let said = self.raw.clone().unwrap_or_else(|| self.text.clone());
        Entry {
            raw: (said != text).then_some(said),
            before: (self.text != text).then(|| self.text.clone()),
            text,
            ..self.clone()
        }
    }

    /// This entry with the text from before the last rewrite, line breaks and
    /// clean-up included.
    pub fn undone(&self) -> Option<Entry> {
        let text = self.before.clone()?;
        Some(Entry {
            raw: self.raw.clone().filter(|raw| *raw != text),
            before: None,
            text,
            ..self.clone()
        })
    }

    /// This entry with the words as they were said, when it has them. The
    /// text it had is kept for `undone`.
    pub fn as_said(&self) -> Option<Entry> {
        let said = self.raw.clone().filter(|raw| *raw != self.text)?;
        Some(self.rewritten(said.clone())).map(|e| Entry {
            raw: Some(said),
            ..e
        })
    }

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
    crate::folders::data_dir().map(|d| d.join("wrat").join("history.jsonl"))
}

/// Directory kept recordings live in (shown in the UI, opened in Finder).
pub fn recordings_dir() -> PathBuf {
    crate::folders::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("wrat")
        .join("recordings")
}

/// The recordings folder, created owner-only if it is not there yet (and
/// tightened if an older wrat made it readable by others).
pub fn ensure_recordings_dir() -> PathBuf {
    let dir = recordings_dir();
    let _ = crate::private::dir(&dir);
    dir
}

/// Append one entry. Best-effort, history is a nicety, never fail a
/// transcription because the log couldn't be written.
pub fn append(entry: &Entry) {
    if let Some(path) = file_path() {
        append_to(&path, entry);
    }
}

/// `append` to a given log. The log and its folder are owner-only: they hold
/// everything you said.
pub fn append_to(path: &std::path::Path, entry: &Entry) {
    if let Some(parent) = path.parent() {
        let _ = crate::private::dir(parent);
    }
    let Ok(line) = serde_json::to_string(entry) else {
        return;
    };
    let _held = hold(path);
    if let Ok(mut f) = crate::private::append(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// The right to change the log, for one process at a time: the window and the
/// app write to the same one, and a rewrite that started before the other's
/// append would undo it. The system lets go of it when a process dies.
struct Held(std::fs::File);

impl Drop for Held {
    /// Closing the file is not enough at once: a process being started at
    /// that moment has a copy of it for a few milliseconds.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Wait for the lock, a few milliseconds when another wrat is rewriting. It
/// is a file of its own, since a rewrite replaces the log. None where the
/// folder's file system has no locks: then there is nothing to wait for.
fn hold(path: &std::path::Path) -> Option<Held> {
    let file = crate::private::append(&path.with_extension("lock")).ok()?;
    loop {
        match file.lock() {
            Ok(()) => return Some(Held(file)),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// Put `new` in the place of `old` in the log. False when `old` is no longer
/// there, or the log could not be written. Takes added meanwhile, by any
/// wrat, are kept.
pub fn replace(old: &Entry, new: &Entry) -> bool {
    file_path().is_some_and(|path| change_in(&path, old, Some(new)))
}

/// Take one entry out of the log, as `replace`.
pub fn remove(entry: &Entry) -> bool {
    file_path().is_some_and(|path| remove_from(&path, entry))
}

/// `remove` from a given log.
pub fn remove_from(path: &std::path::Path, entry: &Entry) -> bool {
    change_in(path, entry, None)
}

fn change_in(path: &std::path::Path, old: &Entry, new: Option<&Entry>) -> bool {
    let _held = hold(path);
    let mut entries = load_from(path);
    let same = |e: &Entry| e.timestamp == old.timestamp && e.text == old.text;
    let Some(at) = entries.iter().position(same) else {
        return false;
    };
    match new {
        Some(new) => entries[at] = new.clone(),
        None => {
            entries.remove(at);
        }
    }
    save(path, &entries)
}

/// The newest entry, read from the end of the log: a history of years is not
/// parsed for it.
pub fn last() -> Option<Entry> {
    last_in(&file_path()?)
}

fn last_in(path: &std::path::Path) -> Option<Entry> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut span = 64 * 1024;
    loop {
        let from = len.saturating_sub(span);
        f.seek(SeekFrom::Start(from)).ok()?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        // The first line is likely cut unless this is the whole file, and
        // then it does not parse either.
        let found = text
            .lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Entry>(l).ok());
        if found.is_some() || from == 0 {
            return found;
        }
        span *= 8;
    }
}

/// Load all entries, newest first. Skips malformed lines rather than failing.
/// A log or recordings folder left readable by others (an older wrat used the
/// default permissions) is made owner-only here.
pub fn load() -> Vec<Entry> {
    let Some(path) = file_path() else {
        return Vec::new();
    };
    crate::private::tighten(&recordings_dir());
    load_from(&path)
}

/// `load` from a given log, tightening it and its folder first.
pub fn load_from(path: &std::path::Path) -> Vec<Entry> {
    if let Some(parent) = path.parent() {
        crate::private::tighten(parent);
    }
    crate::private::tighten(path);
    let Ok(content) = std::fs::read_to_string(path) else {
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
/// (a delete or a rewrite puts a new file in its place).
pub fn file_identity(path: &std::path::Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(std::fs::metadata(path).ok()?.ino())
    }
    #[cfg(windows)]
    {
        crate::win::file_id(path)
    }
}

/// Overwrite the log with `entries` (newest first, written oldest first),
/// owner-only like `append_to`. Whoever calls this holds the lock and has
/// read the log since.
fn save(path: &std::path::Path, entries: &[Entry]) -> bool {
    if let Some(parent) = path.parent() {
        let _ = crate::private::dir(parent);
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
    let saved = crate::private::write(&tmp, body).is_ok() && std::fs::rename(&tmp, path).is_ok();
    if !saved {
        let _ = std::fs::remove_file(&tmp);
    }
    saved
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
    let Ok(entries) = std::fs::read_dir(recordings_dir()) else {
        return 0;
    };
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
    let Ok(entries) = std::fs::read_dir(recordings_dir()) else {
        return (0, 0);
    };
    entries
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .fold((0, 0), |(b, n), m| (b + m.len(), n + 1))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::private::mode;
    use std::os::unix::fs::PermissionsExt;

    fn entry(text: &str) -> Entry {
        Entry {
            text: text.into(),
            timestamp: 1,
            engine: String::new(),
            model: String::new(),
            ..Entry::default()
        }
    }

    /// Undoing a rewrite gives back the text it was made from, not the words
    /// the engine heard.
    #[test]
    fn a_rewrite_is_undone_to_the_text_before_it() {
        let said = "um hi mira new paragraph see you at five";
        let clean = Entry {
            raw: Some(said.into()),
            ..entry("Hi Mira,\n\nSee you at five.")
        };
        let once = clean.rewritten("Shorter.".into());
        assert_eq!(once.undone().unwrap(), clean);
        let twice = once.rewritten("Shortest.".into());
        assert_eq!(twice.raw.as_deref(), Some(said));
        assert_eq!(twice.undone().unwrap().text, "Shorter.");
        // The words as they were said, and back.
        let raw = clean.as_said().unwrap();
        assert_eq!(raw.text, said);
        assert!(raw.as_said().is_none());
        assert_eq!(raw.undone().unwrap(), clean);
        // A take nobody changed has neither.
        assert!(entry("one").undone().is_none() && entry("one").as_said().is_none());
    }

    #[test]
    fn a_rewrite_keeps_what_was_said() {
        let dir = std::env::temp_dir().join(format!("wrat-history-raw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.jsonl");
        for text in ["um hello", "two"] {
            append_to(&path, &entry(text));
        }
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(!before.contains("raw"), "nothing new in an ordinary line");
        let old = entry("um hello");
        let once = old.rewritten("Hello.".into());
        assert!(change_in(&path, &old, Some(&once)));
        let twice = once.rewritten("Good day.".into());
        assert!(change_in(&path, &once, Some(&twice)));
        assert!(!change_in(&path, &once, Some(&twice)), "it is gone");
        let log = load_from(&path);
        assert_eq!(
            (log[0].text.as_str(), log[1].text.as_str()),
            ("two", "Good day.")
        );
        assert_eq!(log[1].raw.as_deref(), Some("um hello"));
        assert!(change_in(&path, &log[1], log[1].undone().as_ref()));
        let good = load_from(&path).remove(1);
        assert_eq!((good.text.as_str(), good.before), ("Hello.", None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two front-ends on one log: one adds takes while the other rewrites and
    /// deletes. Nothing that was added goes missing.
    #[test]
    fn takes_added_during_a_rewrite_are_kept() {
        let dir = std::env::temp_dir().join(format!("wrat-history-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.jsonl");
        let old: Vec<Entry> = (0..500)
            .map(|i| entry(&format!("old {i} {}", "word ".repeat(40))))
            .collect();
        old.iter().for_each(|e| append_to(&path, e));
        std::thread::scope(|s| {
            s.spawn(|| {
                for (i, e) in old.iter().take(60).enumerate() {
                    let new = (i % 2 == 0).then(|| e.rewritten(format!("changed {i}")));
                    assert!(change_in(&path, e, new.as_ref()));
                }
            });
            for t in 0..2 {
                let path = &path;
                s.spawn(move || {
                    for i in 0..100 {
                        append_to(path, &entry(&format!("new {t} {i}")));
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                });
            }
        });
        let log = load_from(&path);
        let count = |what: &str| log.iter().filter(|e| e.text.starts_with(what)).count();
        assert_eq!(
            (count("new "), count("changed "), count("old ")),
            (200, 30, 440)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A process killed while it holds the log does not stop the others.
    #[test]
    fn a_dead_process_does_not_keep_the_lock() {
        let dir = std::env::temp_dir().join(format!("wrat-history-dead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.jsonl");
        append_to(&path, &entry("one"));
        // The child's standard input is the locked file: the lock is its.
        let lock = std::fs::File::open(path.with_extension("lock")).unwrap();
        lock.lock().unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .stdin(lock)
            .spawn()
            .unwrap();
        assert!(path.with_extension("lock").exists());
        let held = std::fs::File::open(path.with_extension("lock")).unwrap();
        assert!(held.try_lock().is_err(), "the child has it");
        child.kill().unwrap();
        child.wait().unwrap();
        let t = std::time::Instant::now();
        assert!(change_in(&path, &entry("one"), None));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        assert!(load_from(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_and_its_folder_are_owner_only() {
        let dir = std::env::temp_dir().join(format!("wrat-history-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("wrat").join("history.jsonl");
        append_to(&path, &entry("one"));
        assert_eq!(mode(&path), Some(0o600));
        assert_eq!(mode(path.parent().unwrap()), Some(0o700));
        save(&path, &[entry("two"), entry("one")]);
        assert_eq!(mode(&path), Some(0o600));
        assert_eq!(load_from(&path).len(), 2);
        assert_eq!(last_in(&path).unwrap().text, "two");
        // Longer than one read, and a line cut short after it.
        append_to(&path, &entry(&"long ".repeat(40_000)));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"text\": \"hal")
            .unwrap();
        assert!(last_in(&path).unwrap().text.starts_with("long long"));
        save(&path, &[entry("two"), entry("one")]);

        // One an older wrat left readable by others is tightened on load.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(
            path.parent().unwrap(),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        assert_eq!(load_from(&path).len(), 2);
        assert_eq!(mode(&path), Some(0o600));
        assert_eq!(mode(path.parent().unwrap()), Some(0o700));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
