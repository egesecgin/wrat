//! Files only you can read: the settings (API keys), the history (what you
//! said) and the kept recordings. Folders are created 0700 and files 0600 from
//! the first byte, and ones an older wrat left with the default umask are
//! tightened when they are next read. Elsewhere than Unix these do the plain
//! thing; the folders there are per-user already.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Create `dir` (and its missing parents, as usual) and make `dir` itself
/// owner-only. Parents that already exist are left as they are: they are the
/// user's (~/Library/Application Support, ~/.config), not wrat's.
pub fn dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    tighten(dir);
    Ok(())
}

/// Open `path` for writing from the start, created owner-only.
pub fn create(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(true);
    owner_only(&mut o);
    let f = o.open(path)?;
    tighten(path);
    Ok(f)
}

/// Open `path` for appending, created owner-only.
pub fn append(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.append(true).create(true);
    owner_only(&mut o);
    let f = o.open(path)?;
    tighten(path);
    Ok(f)
}

/// Write `bytes` to a new owner-only file at `path`.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    use std::io::Write;
    create(path)?.write_all(bytes.as_ref())
}

/// Take group and other access off `path` if it has any: 0600 for a file,
/// 0700 for a folder. Missing paths and symlinks are left alone.
pub fn tighten(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.file_type().is_symlink() {
            return;
        }
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            let want = if meta.is_dir() { 0o700 } else { 0o600 };
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(want));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// The permission bits of `path` (Unix), for tests and checks.
#[cfg(unix)]
pub fn mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

/// `text` with every copy of `secret` in it replaced: for errors that quote a
/// server's answer, which might quote the key that was sent.
pub fn redact(text: String, secret: Option<&str>) -> String {
    match secret.map(str::trim).filter(|s| s.len() >= 4) {
        Some(secret) if text.contains(secret) => text.replace(secret, "[API key]"),
        _ => text,
    }
}

/// Whatever these options create is owner-only. A file that is there already
/// keeps the mode it has.
pub(crate) fn owner_only(o: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = o;
}

#[cfg(test)]
#[test]
fn a_key_quoted_in_an_error_is_replaced() {
    let e = "Groq returned HTTP 401: invalid key gsk_abc123 for this project".to_string();
    assert_eq!(
        redact(e.clone(), Some("gsk_abc123")),
        "Groq returned HTTP 401: invalid key [API key] for this project"
    );
    assert_eq!(redact(e.clone(), None), e);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("wrat-private-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn new_files_and_folders_are_owner_only() {
        let d = scratch("new");
        dir(&d.join("inner")).unwrap();
        assert_eq!(mode(&d.join("inner")), Some(0o700));
        write(&d.join("inner/a"), "x").unwrap();
        assert_eq!(mode(&d.join("inner/a")), Some(0o600));
        append(&d.join("inner/b")).unwrap();
        assert_eq!(mode(&d.join("inner/b")), Some(0o600));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn loose_ones_are_tightened_and_tight_ones_kept() {
        let d = scratch("loose");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        let f = d.join("f");
        std::fs::write(&f, "x").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        tighten(&f);
        tighten(&d);
        assert_eq!(mode(&f), Some(0o600));
        assert_eq!(mode(&d), Some(0o700));
        // Stricter than needed stays as it is.
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o400)).unwrap();
        tighten(&f);
        assert_eq!(mode(&f), Some(0o400));
        // An existing file opened again is tightened too.
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        append(&f).unwrap();
        assert_eq!(mode(&f), Some(0o600));
        let _ = std::fs::remove_dir_all(&d);
    }
}
