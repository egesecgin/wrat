//! `wrat service install|uninstall|restart`, start the hotkey daemon at
//! login. LaunchAgent on macOS, systemd user unit on Linux, Run registry key
//! on Windows.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
const MAC_LABEL: &str = "dev.wrat.daemon";

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn exe() -> Result<String, String> {
    crate::folders::own_exe()
        .map(|p| p.display().to_string())
        .ok_or("could not resolve wrat binary path".into())
}

/// Keep the daemon's log from growing forever: past 256 KB, keep the last
/// 64 KB. launchd (on Windows, the daemon) appends to this file for as long as
/// the agent is installed and nothing else ever looks at it.
pub fn trim_log() {
    #[cfg(any(target_os = "macos", windows))]
    {
        let Ok(path) = log_path() else { return };
        let Ok(meta) = std::fs::metadata(&path) else {
            return;
        };
        if meta.len() <= 256 * 1024 {
            return;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            let keep = &bytes[bytes.len().saturating_sub(64 * 1024)..];
            let start = keep
                .iter()
                .position(|b| *b == b'\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            // In place, not write-then-rename: launchd holds this file open in
            // append mode and would keep writing to the renamed-away inode.
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&path)
            {
                let _ = f.write_all(&keep[start..]);
            }
        }
    }
}

pub fn install() -> Result<String, String> {
    let exe = exe()?;
    // A launchd agent whose binary lives in Documents/Desktop/Downloads is
    // suspended before main by macOS privacy protection, it looks exactly
    // like "the hotkey silently stopped working". Refuse to set that up.
    #[cfg(target_os = "macos")]
    if let Some(home) = dirs::home_dir().map(|h| h.display().to_string()) {
        for guarded in ["Documents", "Desktop", "Downloads"] {
            if exe.starts_with(&format!("{home}/{guarded}/")) {
                return Err(format!(
                    "the wrat binary is inside ~/{guarded}, which macOS protects, a \
                     login agent there gets blocked before it can start. Install it \
                     somewhere neutral first:\n    cargo install --path .\n\
                     then run: ~/.cargo/bin/wrat service install"
                ));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let plist_path = agent_plist_path()?;
        // launchd gives an agent almost no environment: no HOME, and a PATH of
        // just /usr/bin:/bin:/usr/sbin:/sbin. wrat needs HOME to find its
        // config, and homebrew paths for ffmpeg/whisper, so spell both out.
        // The log file makes a misbehaving daemon diagnosable instead of silent.
        let home = dirs::home_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let log = log_path()?.display().to_string();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{MAC_LABEL}</string>
    <key>ProgramArguments</key>
    <array><string>{exe}</string><string>daemon</string></array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>HOME</key><string>{home}</string>
        <key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
    </dict>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
    <key>ThrottleInterval</key><integer>30</integer>
    <key>StandardOutPath</key><string>{log}</string>
    <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#
        );
        if let Some(parent) = plist_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&plist_path, plist).map_err(|e| e.to_string())?;
        start_agent(&plist_path)?;
        Ok(format!(
            "daemon installed & started, runs at every login ({})",
            plist_path.display()
        ))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let unit_path = systemd_unit_path()?;
        // Tied to the graphical session, not default.target: started before
        // the session exports DISPLAY, the daemon died at once and systemd's
        // start limiter gave up on it while install still reported success.
        let unit = format!(
            "[Unit]\nDescription=wrat global hotkey daemon\nAfter=graphical-session.target\nPartOf=graphical-session.target\n\n[Service]\nExecStart=\"{exe}\" daemon\nRestart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=graphical-session.target\n"
        );
        if let Some(parent) = unit_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&unit_path, unit).map_err(|e| e.to_string())?;
        run("systemctl", &["--user", "daemon-reload"])?;
        run(
            "systemctl",
            &["--user", "enable", "--now", "wrat-daemon.service"],
        )?;
        Ok(format!(
            "daemon installed & started via systemd user unit ({})",
            unit_path.display()
        ))
    }
    #[cfg(windows)]
    {
        run(
            "reg",
            &[
                "add",
                RUN_KEY,
                "/v",
                "wrat",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{exe}\" daemon"),
                "/f",
            ],
        )?;
        crate::daemon::stop();
        start_daemon(&exe)?;
        Ok("daemon registered for startup (HKCU Run key) and started".into())
    }
}

pub fn uninstall() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let plist_path = agent_plist_path()?;
        let _ = launchctl(&["bootout", &format!("gui/{}/{MAC_LABEL}", uid())]);
        let _ = std::fs::remove_file(&plist_path);
        Ok("daemon stopped and removed from login items".into())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = run(
            "systemctl",
            &["--user", "disable", "--now", "wrat-daemon.service"],
        );
        let _ = std::fs::remove_file(systemd_unit_path()?);
        let _ = run("systemctl", &["--user", "daemon-reload"]);
        Ok("daemon stopped and systemd unit removed".into())
    }
    #[cfg(windows)]
    {
        crate::daemon::stop();
        if is_installed() {
            run("reg", &["delete", RUN_KEY, "/v", "wrat", "/f"])?;
        }
        Ok("daemon stopped and startup entry removed".into())
    }
}

/// Restart, for a changed hotkey or a new binary. Best-effort.
pub fn restart() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let plist_path = agent_plist_path()?;
        if plist_path.exists() {
            start_agent(&plist_path)?;
        } else {
            launchctl(&["kickstart", "-k", &format!("gui/{}/{MAC_LABEL}", uid())])?;
        }
        Ok("daemon restarted".into())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        run("systemctl", &["--user", "restart", "wrat-daemon.service"])?;
        Ok("daemon restarted".into())
    }
    #[cfg(windows)]
    {
        crate::daemon::stop();
        start_daemon(&exe()?)?;
        Ok("daemon restarted".into())
    }
}

pub fn is_installed() -> bool {
    #[cfg(target_os = "macos")]
    {
        agent_plist_path().map(|p| p.exists()).unwrap_or(false)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        systemd_unit_path().map(|p| p.exists()).unwrap_or(false)
    }
    #[cfg(windows)]
    {
        let mut reg = std::process::Command::new("reg");
        crate::child::quiet(reg.args(["query", RUN_KEY, "/v", "wrat"]))
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}

/// Where the daemon's stdout/stderr land, so "the hotkey did nothing" is
/// always debuggable: `tail ~/Library/Application Support/wrat/daemon.log`, or
/// `%LOCALAPPDATA%\wrat\daemon.log` on Windows.
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn log_path() -> Result<PathBuf, String> {
    let dir = crate::folders::data_dir()
        .ok_or("no data directory")?
        .join("wrat");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("daemon.log"))
}

#[cfg(target_os = "macos")]
fn agent_plist_path() -> Result<PathBuf, String> {
    dirs::home_dir()
        .map(|h| {
            h.join("Library/LaunchAgents")
                .join(format!("{MAC_LABEL}.plist"))
        })
        .ok_or("no home directory".into())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn systemd_unit_path() -> Result<PathBuf, String> {
    dirs::config_dir()
        .map(|c| c.join("systemd/user/wrat-daemon.service"))
        .ok_or("no config directory".into())
}

/// Start the agent, stopping the one that runs. Not with `kickstart -k`: after
/// an update launchd may hold the new binary against the old one's signature
/// and refuse to run it. Loaded anew, it reads the signature again.
#[cfg(target_os = "macos")]
fn start_agent(plist_path: &std::path::Path) -> Result<(), String> {
    let _ = launchctl(&["bootout", &format!("gui/{}/{MAC_LABEL}", uid())]);
    // bootout returns before launchd has finished letting go of the old
    // agent, and a bootstrap that arrives in that window fails with
    // "Bootstrap failed: 5: Input/output error", leaving no daemon at all.
    // So give it a moment, and a few tries.
    let mut started = Err(String::new());
    for attempt in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(if attempt == 0 {
            150
        } else {
            400
        }));
        started = launchctl(&[
            "bootstrap",
            &format!("gui/{}", uid()),
            &plist_path.display().to_string(),
        ]);
        if started.is_ok() {
            break;
        }
    }
    started
}

#[cfg(target_os = "macos")]
fn uid() -> u32 {
    unsafe { getuid() }
}

#[cfg(target_os = "macos")]
extern "C" {
    fn getuid() -> u32;
}

#[cfg(target_os = "macos")]
fn launchctl(args: &[&str]) -> Result<(), String> {
    run("launchctl", args)
}

/// Start the daemon with no window and no tie to this console.
#[cfg(windows)]
fn start_daemon(exe: &str) -> Result<(), String> {
    use std::process::Stdio;
    let mut cmd = std::process::Command::new(exe);
    crate::child::spawn_detached(
        crate::child::quiet(cmd.arg("daemon"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
    .map(|_| ())
    .map_err(|e| format!("could not start the daemon: {e}"))
}

fn run(bin: &str, args: &[&str]) -> Result<(), String> {
    let mut cmd = std::process::Command::new(bin);
    let out = crate::child::quiet(cmd.args(args))
        .output()
        .map_err(|e| format!("could not run {bin}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{bin} {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}
