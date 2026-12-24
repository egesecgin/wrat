//! Fire-and-forget child processes (`open`, `xdg-open`, the launcher script).
//!
//! Dropping a `std::process::Child` neither waits for it nor kills it, so a
//! long-lived process (the daemon, the app) that spawned and forgot left one
//! zombie per launch until it exited itself. This waits on a thread of its own
//! instead, so the caller still never blocks.

use std::process::Command;

/// Start `cmd` and reap it in the background once it exits. Returns the
/// child's pid; an error only when it could not be started at all.
pub fn spawn_detached(cmd: &mut Command) -> std::io::Result<u32> {
    let mut child = cmd.spawn()?;
    let pid = child.id();
    std::thread::Builder::new()
        .name("wrat-reap".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(pid)
}

/// Run `cmd`, a console program, without a console window. On Windows one
/// started from a process that has no console of its own opens a window for as
/// long as it runs. Nothing to do elsewhere.
pub fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::win::CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn a_detached_child_is_reaped() {
        let pid = super::spawn_detached(&mut std::process::Command::new("true")).unwrap();
        // Once reaped, the pid is gone: kill(pid, 0) fails.
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let gone = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            unsafe { kill(pid as i32, 0) != 0 }
        });
        assert!(gone, "child {pid} was left as a zombie");
    }
}
