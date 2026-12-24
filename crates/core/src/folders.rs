//! The per-user folders wrat keeps its things in. `dirs` with two changes, both
//! for Windows: what wrat writes for this machine (models, history, recordings,
//! signal files) goes in the local AppData, because the roaming one is copied
//! to a server on some networks; and `WRAT_HOME` moves everything elsewhere,
//! which `HOME` does on the other systems and Windows has no variable for.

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
    moved("data").or_else(dirs::data_local_dir)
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
    use super::unprefixed;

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
