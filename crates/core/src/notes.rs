//! Notes: takes that are added to a Markdown file instead of being pasted.
//! The file is yours, in an Obsidian vault or anywhere else, so wrat only
//! ever adds to the end of it.

use crate::config::{Config, Notes};
use crate::search::{local, Local};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Where a note taken now goes: `Notes::path` with `~` and the date filled in.
pub fn path(cfg: &Config) -> PathBuf {
    path_at(&cfg.notes, &local(crate::search::now()))
}

fn path_at(notes: &Notes, at: &Local) -> PathBuf {
    let set = match notes.path.trim() {
        "" => Notes::default().path,
        set => set.to_string(),
    };
    expand(&set, at)
}

/// Fill in `~`, `%Y`, `%m` and `%d`.
pub(crate) fn expand(path: &str, at: &Local) -> PathBuf {
    let dated = path
        .replace("%Y", &format!("{:04}", at.year))
        .replace("%m", &format!("{:02}", at.month))
        .replace("%d", &format!("{:02}", at.day));
    match (dated.strip_prefix('~'), dirs::home_dir()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with(['/', '\\']) => home.join(&rest[1..]),
        _ => PathBuf::from(dated),
    }
}

/// Add a note to the file and say which file that was. The folder is made if
/// it is not there. A failed note is worth telling: the words are in the
/// error's caller's hands and nowhere else.
pub fn append(cfg: &Config, text: &str) -> Result<PathBuf, String> {
    let at = local(crate::search::now());
    let path = path_at(&cfg.notes, &at);
    // One file a day needs no heading for the day.
    let heading = (!cfg.notes.path.contains("%d")).then(|| day(&at));
    write(&path, text, &at, heading.as_deref())
        .map(|()| path.clone())
        .map_err(|e| format!("could not write to {}: {e}", path.display()))
}

/// "24 December 2026".
pub(crate) fn day(at: &Local) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    format!(
        "{} {} {}",
        at.day,
        MONTHS[(at.month as usize + 11) % 12],
        at.year
    )
}

fn write(path: &Path, text: &str, at: &Local, heading: Option<&str>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true).read(true);
    // The file is yours: one that others may read stays that way.
    crate::private::owner_only(&mut options);
    let mut file = options.open(path)?;
    let mut have = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.read_to_end(&mut have)?;
    let mut add = String::new();
    if !have.is_empty() && !have.ends_with(b"\n") {
        add.push('\n');
    }
    if let Some(day) = heading {
        let line = format!("## {day}");
        let there = String::from_utf8_lossy(&have)
            .lines()
            .any(|l| l.trim_end() == line);
        if !there {
            if !have.is_empty() && !have.ends_with(b"\n\n") {
                add.push('\n');
            }
            add.push_str(&line);
            add.push_str("\n\n");
        }
    }
    add.push_str(&format!("- {:02}:{:02} ", at.hour, at.minute));
    // Further lines are indented, so they stay part of the same item.
    for (i, line) in text.trim().lines().enumerate() {
        if i > 0 {
            add.push('\n');
            if !line.trim().is_empty() {
                add.push_str("  ");
            }
        }
        add.push_str(line.trim_end());
    }
    add.push('\n');
    // One write, so two wrats adding at once do not mix their lines.
    file.write_all(add.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Local = Local {
        year: 2026,
        month: 12,
        day: 4,
        hour: 9,
        minute: 5,
        second: 0,
        weekday: 5,
    };

    fn notes(path: &str) -> Notes {
        Notes { path: path.into() }
    }

    #[test]
    fn the_path_is_filled_in() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            path_at(&Notes::default(), &AT),
            home.join("Documents/Wrat notes.md")
        );
        assert_eq!(
            path_at(&notes("  "), &AT),
            home.join("Documents/Wrat notes.md")
        );
        assert_eq!(
            path_at(&notes("~/Vault/%Y/%Y-%m-%d.md"), &AT),
            home.join("Vault/2026/2026-12-04.md")
        );
        assert_eq!(
            path_at(&notes("/tmp/100%.md"), &AT),
            Path::new("/tmp/100%.md")
        );
        assert_eq!(
            path_at(&notes("~other/n.md"), &AT),
            Path::new("~other/n.md")
        );
    }

    #[test]
    fn notes_are_added_under_one_heading_a_day() {
        let dir = std::env::temp_dir().join(format!("wrat-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("deep/er/notes.md");
        let day = |at: &Local| Some(super::day(at));
        write(&path, " Buy milk. \n", &AT, day(&AT).as_deref()).unwrap();
        let later = Local { hour: 14, ..AT };
        write(
            &path,
            "Two lines\nin one\n\nnote",
            &later,
            day(&later).as_deref(),
        )
        .unwrap();
        // Someone wrote below and left no line break at the end.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        f.write_all(b"\nmy own words").unwrap();
        let next = Local { day: 5, ..AT };
        write(&path, "New day", &next, day(&next).as_deref()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "## 4 December 2026\n\n- 09:05 Buy milk.\n- 14:05 Two lines\n  in one\n\n  note\n\nmy own words\n\n## 5 December 2026\n\n- 09:05 New day\n"
        );
        // A file for each day has no heading.
        let daily = dir.join("2026-12-04.md");
        write(&daily, "One", &AT, None).unwrap();
        write(&daily, "Two", &AT, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&daily).unwrap(),
            "- 09:05 One\n- 09:05 Two\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_is_yours_alone_and_an_old_one_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wrat-note-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Notes.md");
        write(&path, "one", &AT, None).unwrap();
        assert_eq!(crate::private::mode(&path), Some(0o600));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write(&path, "two", &AT, None).unwrap();
        assert_eq!(crate::private::mode(&path), Some(0o644));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
