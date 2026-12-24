//! The Win32 calls wrat makes itself: which window is in front and putting one
//! there, pressing ctrl+v, asking about and stopping a process, and a few facts
//! the standard library has no stable way to read.

use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
};
use windows_sys::Win32::System::Console::{
    FreeConsole, GetConsoleProcessList, GetConsoleWindow, SetStdHandle, STD_ERROR_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetAncestor, GetForegroundWindow, GetMessageW, IsIconic, IsWindow,
    IsWindowVisible, SetForegroundWindow, ShowWindow, GA_ROOTOWNER, MSG, SW_RESTORE,
};

/// For `Command::creation_flags`: a console program that gets no window.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// For `Command::creation_flags`: a console program in a window of its own.
pub const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// Exit code of a process that has not exited.
const STILL_ACTIVE: u32 = 259;

/// An open process, closed when dropped.
struct Process(HANDLE);

impl Process {
    fn open(pid: u32, access: u32) -> Option<Process> {
        // SAFETY: takes no pointers; a failure is a null handle.
        let h = unsafe { OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Process(h))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `open` and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Is `pid` a running wrat? By the name of its program, since a pid from a file
/// may have gone to something else since.
pub fn is_wrat(pid: u32) -> bool {
    let Some(p) = Process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return false;
    };
    let mut code = 0u32;
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    // SAFETY: valid pointers to locals, `len` is the buffer's length.
    let read = unsafe {
        GetExitCodeProcess(p.0, &mut code) != 0
            && code == STILL_ACTIVE
            && QueryFullProcessImageNameW(p.0, 0, name.as_mut_ptr(), &mut len) != 0
    };
    read && String::from_utf16_lossy(&name[..len as usize])
        .rsplit('\\')
        .next()
        .is_some_and(|file| file.to_lowercase().contains("wrat"))
}

/// End `pid` and wait (briefly) until it is gone.
pub fn stop(pid: u32) -> bool {
    let Some(p) = Process::open(pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) else {
        return false;
    };
    // SAFETY: a handle opened with the rights both calls need.
    unsafe { TerminateProcess(p.0, 0) != 0 && WaitForSingleObject(p.0, 2000) == 0 }
}

/// Hand out this thread's window messages for good. A registered hotkey
/// arrives as one, on the thread that registered it.
pub fn pump_messages() {
    // SAFETY: `msg` is filled by GetMessageW before it is dispatched.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

/// Close the console window if this process is the only one in it (started at
/// login, or by `wrat service`), and send what it prints to `log` instead. Run
/// by hand in a shell, the shell shares the console and nothing changes.
pub fn leave_own_console(log: &Path) {
    use std::os::windows::io::IntoRawHandle;
    let mut pids = [0u32; 2];
    // SAFETY: the buffer holds the two entries it is said to. The handles set
    // are null or a file that is left open for the life of the process.
    unsafe {
        if GetConsoleProcessList(pids.as_mut_ptr(), 2) != 1 {
            return;
        }
        FreeConsole();
        // The old handles now name nothing, and their numbers get used again.
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .map(|f| f.into_raw_handle() as HANDLE)
            .unwrap_or(std::ptr::null_mut());
        SetStdHandle(STD_INPUT_HANDLE, std::ptr::null_mut());
        SetStdHandle(STD_OUTPUT_HANDLE, file);
        SetStdHandle(STD_ERROR_HANDLE, file);
    }
}

// Windows are passed around as text, like the bundle ids and X11 window ids
// they stand in for.

fn id_of(window: HWND) -> Option<String> {
    (!window.is_null()).then(|| (window as isize).to_string())
}

/// The window in front.
pub fn foreground() -> Option<String> {
    // SAFETY: takes nothing, returns a window or null.
    id_of(unsafe { GetForegroundWindow() })
}

/// The window this process is shown in: the console's, or the Windows Terminal
/// window that owns it.
pub fn own_window() -> Option<String> {
    // SAFETY: each call accepts a null window.
    unsafe {
        let top = GetAncestor(GetConsoleWindow(), GA_ROOTOWNER);
        (IsWindowVisible(top) != 0).then(|| id_of(top)).flatten()
    }
}

/// Put a window in front, and say whether it got there. Windows may refuse a
/// process the user is not working in; a tap of alt lifts that.
pub fn bring_forward(id: &str) -> bool {
    let Ok(window) = id.parse::<isize>() else {
        return false;
    };
    let window = window as HWND;
    // SAFETY: IsWindow vets the handle; the others tolerate a stale one.
    unsafe {
        if IsWindow(window) == 0 {
            return false;
        }
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        for tap_alt in [false, true] {
            if tap_alt {
                press(&[(VK_MENU, false), (VK_MENU, true)]);
            }
            SetForegroundWindow(window);
            for _ in 0..10 {
                if GetForegroundWindow() == window {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
    false
}

/// Press ctrl and a letter in the window in front. Other modifiers still held
/// are let go first, or the app would see a different shortcut.
pub fn ctrl_key(key: char) -> bool {
    let letter = key.to_ascii_uppercase() as u16;
    let mut keys = held(&[VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]);
    keys.extend([
        (VK_CONTROL, false),
        (letter, false),
        (letter, true),
        (VK_CONTROL, true),
    ]);
    press(&keys)
}

/// Press Return in the window in front, with every modifier let go first:
/// ctrl+Return sends in one app and does nothing in another.
pub fn return_key() -> bool {
    let mut keys = held(&[VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]);
    keys.extend([(VK_RETURN, false), (VK_RETURN, true)]);
    press(&keys)
}

/// The let-go of each of these keys that is down right now.
fn held(keys: &[u16]) -> Vec<(u16, bool)> {
    keys.iter()
        // SAFETY: asks about one key, takes no pointers.
        .filter(|vk| unsafe { GetAsyncKeyState(**vk as i32) } < 0)
        .map(|vk| (*vk, true))
        .collect()
}

/// Send key events, each a virtual key and whether it goes up.
fn press(keys: &[(u16, bool)]) -> bool {
    let events: Vec<INPUT> = keys
        .iter()
        .map(|&(vk, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        })
        .collect();
    // SAFETY: the array and its length and element size agree.
    let sent = unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    sent as usize == events.len()
}

/// Installed memory, in whole GB.
pub fn ram_gb() -> Option<u64> {
    // SAFETY: a plain struct, told its own size as the call asks.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // Slightly less than what is fitted: round to the nearest.
        (GlobalMemoryStatusEx(&mut m) != 0).then(|| (m.ullTotalPhys + (1 << 29)) >> 30)
    }
}

/// The number the file system knows a file by. The creation time will not do:
/// a file put in another's place within 15 seconds is given the old one's.
pub fn file_id(path: &Path) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    let f = std::fs::File::open(path).ok()?;
    // SAFETY: an open file's handle and a struct to fill.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        (GetFileInformationByHandle(f.as_raw_handle() as HANDLE, &mut info) != 0)
            .then_some((info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64)
    }
}

/// Seconds the local clock was ahead of UTC at `at` (seconds since 1970).
pub fn utc_offset(at: i64) -> i64 {
    // FILETIME counts 100 ns steps from 1601.
    const EPOCH: i64 = 11_644_473_600;
    let ticks = (at + EPOCH).max(0) as u64 * 10_000_000;
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: valid pointers to locals; null means the current time zone.
    unsafe {
        let mut there: SYSTEMTIME = std::mem::zeroed();
        let mut here: SYSTEMTIME = std::mem::zeroed();
        let mut local: FILETIME = std::mem::zeroed();
        if FileTimeToSystemTime(&utc, &mut there) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &there, &mut here) == 0
            || SystemTimeToFileTime(&here, &mut local) == 0
        {
            return 0;
        }
        let local = (local.dwHighDateTime as u64) << 32 | local.dwLowDateTime as u64;
        (local as i64 - ticks as i64) / 10_000_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_told_from_a_pid_nobody_has() {
        // This test program is called wrat_core-….exe.
        assert!(is_wrat(std::process::id()));
        // Pids are multiples of four.
        assert!(!is_wrat(3));
        assert!(!is_wrat(4), "the System process is not wrat");
    }

    #[test]
    fn a_child_can_be_stopped() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(stop(child.id()));
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    fn a_replaced_file_has_another_id() {
        let dir = std::env::temp_dir().join(format!("wrat-win-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, "one").unwrap();
        let before = file_id(&a);
        assert!(before.is_some());
        std::fs::write(&a, "one, more").unwrap();
        assert_eq!(file_id(&a), before);
        std::fs::write(&b, "two").unwrap();
        std::fs::rename(&b, &a).unwrap();
        assert_ne!(file_id(&a), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_and_the_clock_read_as_plausible() {
        assert!(ram_gb().is_some_and(|gb| (1..100_000).contains(&gb)));
        let offset = utc_offset(1_700_000_000);
        assert!(offset.abs() <= 14 * 3600 && offset % 900 == 0, "{offset}");
    }

    /// Run by scripts/ci/windows-smoke.ps1, which opens the window
    /// `WRAT_PASTE_TEST` names and reads what arrived in it.
    #[test]
    #[ignore = "takes the clipboard and presses keys in a real window"]
    fn pasted_into_a_real_window() {
        let window = std::env::var("WRAT_PASTE_TEST").expect("a window handle");
        crate::clipboard::copy("wrat was here").unwrap();
        crate::paste::paste_into(&window).unwrap();
        // The app reads the clipboard in its own time.
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    #[test]
    fn a_window_that_is_not_one_is_not_brought_forward() {
        assert!(!bring_forward("not a number"));
        assert!(!bring_forward("0"));
    }
}
