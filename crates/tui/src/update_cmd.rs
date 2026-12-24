//! `wrat update`: look for a newer wrat and put it in place of this one,
//! and the one-line notice the app prints on the way out when there is one.

use wrat_core::config::Config;
use wrat_core::update::{self, Found, Installed, Product};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
wrat update, install the newest wrat

USAGE:
  wrat update           check, download, verify and install
  wrat update --check   only say whether there is a newer one

The download is checked against the sha256 the release lists before it
replaces this program. Installed with Homebrew, Scoop or cargo: prints the
command that updates it instead.

The daily check behind the notice on exit is off with
\"updates\": { \"check\": false } in the settings file, or
WRAT_NO_UPDATE_CHECK=1.
";

pub fn run(args: Vec<String>) -> i32 {
    let mut only_check = false;
    for a in &args {
        match a.as_str() {
            "--check" | "-c" => only_check = true,
            "-h" | "--help" => {
                println!("{HELP}");
                return 0;
            }
            other => {
                eprintln!("unknown argument: {other}\n\n{HELP}");
                return 2;
            }
        }
    }

    eprintln!("wrat {VERSION}, checking for a newer one…");
    let release = match update::check(Product::Terminal, VERSION) {
        Ok(Found::UpToDate) => {
            println!("wrat {VERSION} is the newest");
            return 0;
        }
        Ok(Found::Newer(r)) => r,
        Err(missed) => {
            eprintln!("{missed}");
            if let Some(known) = missed.known {
                eprintln!("wrat {known} was out at the last check");
            }
            return 1;
        }
    };
    println!("wrat {} is out ({})", release.version, release.page);
    for line in release.notes.lines().take(12) {
        println!("  {line}");
    }
    if let Some(os) = &release.needs_os {
        eprintln!("wrat {} needs macOS {os} or newer", release.version);
        return 1;
    }
    let (exe, by) = update::this_install();
    if let Some(cmd) = by.upgrade_command() {
        let how = match by {
            Installed::Homebrew => "Homebrew",
            Installed::Scoop => "Scoop",
            _ => "cargo",
        };
        println!("installed with {how}; update with:\n  {cmd}");
        return 0;
    }
    if only_check {
        println!("install it with: wrat update");
        return 0;
    }

    let mut last = u64::MAX;
    let archive = match update::download(&release, &mut |done, total| {
        // No total: the server did not say how big it is.
        if let Some(pct) = (done * 100).checked_div(total) {
            if pct != last {
                last = pct;
                eprint!("\rdownloading {pct:>3}%");
            }
        }
    }) {
        Ok(a) => a,
        Err(why) => {
            eprintln!("\nwrat update: {why}");
            return 1;
        }
    };
    eprintln!("\rdownloaded, checksum matches");
    let result = update::install_binary(&archive, &exe);
    let _ = std::fs::remove_file(&archive);
    match result {
        Ok(()) => {
            println!("updated {} to wrat {}", exe.display(), release.version);
            if wrat_core::daemon::daemon_alive() {
                println!(
                    "the hotkey daemon still runs {VERSION}; `wrat service restart` moves it to {}",
                    release.version
                );
            }
            0
        }
        Err(why) => {
            eprintln!("wrat update: {why}");
            1
        }
    }
}

/// Daily checks are on: in the settings and not switched off by the
/// environment.
fn enabled(cfg: &Config) -> bool {
    cfg.updates.check && !update::disabled_by_env()
}

/// At start: check in the background if a day has passed. Never waits.
/// Says whether checks are on, for `notice`.
pub fn start(cfg: &Config) -> bool {
    update::sweep_replaced();
    let on = enabled(cfg);
    if on {
        update::refresh_if_due(Product::Terminal, VERSION);
    }
    on
}

/// On the way out: one line if the last check found a newer wrat.
pub fn notice(on: bool) -> Option<String> {
    if !on {
        return None;
    }
    let newer = update::known_newer(Product::Terminal, VERSION)?;
    let how = update::this_install()
        .1
        .upgrade_command()
        .unwrap_or_else(|| "wrat update".into());
    Some(format!("wrat {newer} is out (you have {VERSION}): {how}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_can_be_switched_off() {
        let mut cfg = Config::default();
        assert!(cfg.updates.check, "on unless switched off");
        cfg.updates.check = false;
        assert!(!enabled(&cfg));
        assert_eq!(notice(false), None);
    }
}
