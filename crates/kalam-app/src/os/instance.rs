//! One Kalam per user. Starting it again just opens the window of the one that is running.
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowExW, GetWindowThreadProcessId, PostMessageW, RegisterWindowMessageW, HWND_MESSAGE,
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
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, WINDOW_CLASS, PCWSTR::null()).ok() }
}
