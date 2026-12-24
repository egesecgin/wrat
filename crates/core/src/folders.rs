//! The per-user folders wrat keeps its things in. `dirs` with two changes, both
//! for Windows: what wrat writes for this machine (models, history, recordings,
//! signal files) goes in the local AppData, because the roaming one is copied
//! to a server on some networks; and `WRAT_HOME` moves everything elsewhere,
//! which `HOME` does on the other systems and Windows has no variable for.

#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(windows)]
fn moved(to: &str) -> Option<PathBuf> {
    std::env::var_os("WRAT_HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(to))
}

#[cfg(not(windows))]
fn moved(_to: &str) -> Option<PathBuf> {
    None
}

/// Settings: `~/Library/Application Support`, `~/.config`, `%APPDATA%`.
pub fn config_dir() -> Option<PathBuf> {
    moved("config").or_else(dirs::config_dir)
}

/// Everything else that is kept: `~/Library/Application Support`,
/// `~/.local/share`, `%LOCALAPPDATA%`.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(moved) = moved("data") {
        return Some(moved);
    }
    let dir = dirs::data_local_dir()?;
    #[cfg(windows)]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            if let Some(old) = dirs::data_dir() {
                carry_over(&old.join("wrat"), &dir.join("wrat"));
            }
        });
    }
    Some(dir)
}

/// Bring what an older wrat kept in the roaming AppData to where it is looked
/// for now. The settings are in that folder too and stay, so it goes piece by
/// piece; one that is in the new place already is left alone.
#[cfg(any(windows, test))]
fn carry_over(old: &Path, new: &Path) {
    /// The rest is written anew at every start.
    const KEPT: [&str; 3] = ["history.jsonl", "recordings", "models"];
    for name in KEPT {
        let (from, to) = (old.join(name), new.join(name));
        if !from.exists() || to.exists() || crate::private::dir(new).is_err() {
            continue;
        }
        if std::fs::rename(&from, &to).is_ok() {
            continue;
        }
        // On another drive. Under a name of its own until all of it is there.
        let part = new.join(format!("{name}.{}.part", std::process::id()));
        if copy(&from, &part).is_ok() && std::fs::rename(&part, &to).is_ok() {
            let _ = remove(&from);
        } else {
            let _ = remove(&part);
        }
    }
}

#[cfg(any(windows, test))]
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(|_| ());
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn remove(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// What can be fetched again: `~/Library/Caches`, `~/.cache`, `%LOCALAPPDATA%`.
pub fn cache_dir() -> Option<PathBuf> {
    moved("cache").or_else(dirs::cache_dir)
}

/// This program's own path, to be written down for something else to start.
///
/// Symlinks are followed, except on Windows: there that would name a Scoop
/// install by its version folder, gone after the next upgrade, in a `\\?\C:\`
/// form the registry's Run key and shortcuts do not take.
pub fn own_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(windows) {
        return Some(exe);
    }
    exe.canonicalize().ok()
}

/// `path` without the `\\?\` that `canonicalize` puts in front of it on
/// Windows, so it compares equal to an ordinary path. Unchanged elsewhere.
pub fn plain(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    path.to_str()
        .and_then(unprefixed)
        .map(PathBuf::from)
        .unwrap_or(path)
}

fn unprefixed(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    if let Some(share) = rest.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{share}"));
    }
    (rest.as_bytes().get(1) == Some(&b':')).then(|| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::{carry_over, copy, unprefixed};

    #[test]
    fn data_of_an_older_wrat_is_carried_over_once() {
        let root = std::env::temp_dir().join(format!("wrat-carry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (root.join("roaming"), root.join("local"));
        std::fs::create_dir_all(old.join("recordings/more")).unwrap();
        for name in ["config.json", "history.jsonl", "recordings/more/a.m4a"] {
            std::fs::write(old.join(name), name).unwrap();
        }
        // The folder is there already: the downloads cache is in it.
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("update-wrat.json"), "{}").unwrap();
        carry_over(&old, &new);
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
        assert_eq!(read(new.join("history.jsonl")), "history.jsonl");
        assert!(new.join("recordings/more/a.m4a").is_file());
        assert!(!old.join("history.jsonl").exists() && !old.join("recordings").exists());
        assert!(old.join("config.json").is_file(), "the settings stay");
        // An old one that turns up later does not replace the new one.
        std::fs::write(old.join("history.jsonl"), "older").unwrap();
        carry_over(&old, &new);
        assert_eq!(read(new.join("history.jsonl")), "history.jsonl");
        assert_eq!(read(old.join("history.jsonl")), "older");
        // What happens on another drive.
        copy(&new.join("recordings"), &root.join("copied")).unwrap();
        assert!(root.join("copied/more/a.m4a").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_verbatim_windows_path_reads_as_an_ordinary_one() {
        assert_eq!(
            unprefixed(r"\\?\C:\Users\A B\wrat.exe").as_deref(),
            Some(r"C:\Users\A B\wrat.exe")
        );
        assert_eq!(
            unprefixed(r"\\?\UNC\server\share\wrat.exe").as_deref(),
            Some(r"\\server\share\wrat.exe")
        );
        assert_eq!(unprefixed(r"C:\wrat.exe"), None);
        assert_eq!(unprefixed(r"\\?\Volume{1}\wrat.exe"), None);
    }
}
