//! One Kalam per user. Starting it again just opens the window of the one that is running.
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW, RegisterWindowMessageW,
};

/// Class of the hidden window that takes messages for the app; see `shell`.
pub const WINDOW_CLASS: PCWSTR = w!("Kalam.Shell");

pub struct Only(HANDLE);

impl Drop for Only {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// None = Kalam is already running for this user.
pub fn claim() -> Option<Only> {
    // SAFETY: a constant name; "Local" is this logon session.
    unsafe {
        let handle = CreateMutexW(None, false, w!(r"Local\Kalam.Running")).ok()?;
        let only = Only(handle);
        (GetLastError() != ERROR_ALREADY_EXISTS).then_some(only)
    }
}

/// For a Kalam that is quitting to finish, or for one that has just started to become reachable.
const PATIENCE: Duration = Duration::from_secs(10);

/// None = Kalam is running already, and was asked to show its window unless this start is a `hidden` one.
pub fn claim_or_tell(hidden: bool) -> Option<Only> {
    let until = Instant::now() + PATIENCE;
    loop {
        if let Some(only) = claim() {
            return Some(only);
        }
        let reached = if hidden { running().is_some() } else { tell(false) };
        if reached || Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The message with which a second start asks the first one to open its window (`wparam` 0) or to quit (`wparam` 1).
pub fn message() -> u32 {
    // SAFETY: a constant name.
    unsafe { RegisterWindowMessageW(w!("Kalam.Instance")) }
}

/// Tells the running Kalam. False when it is not there.
pub fn tell(quit: bool) -> bool {
    let Some(window) = running() else { return false };
    let mut pid = 0;
    // SAFETY: a window handle may be stale; these calls then just fail.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        // This process was started by the user, so it may hand its right to come to the front to the other one.
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(window), message(), WPARAM(usize::from(quit)), LPARAM(0)).is_ok()
    }
}

pub fn running() -> Option<HWND> {
    // SAFETY: a constant class name.
    unsafe { FindWindowW(WINDOW_CLASS, PCWSTR::null()).ok() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// Quit, and at once started again: the old one is still writing its last file.
    #[test]
    fn a_start_waits_for_one_that_is_quitting() {
        let (ready, is_ready) = channel();
        let old = std::thread::spawn(move || {
            let only = claim().expect("no other Kalam during this test");
            ready.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            drop(only);
        });
        is_ready.recv().unwrap();
        assert!(claim().is_none());
        assert!(claim_or_tell(false).is_some());
        old.join().unwrap();
    }
}
