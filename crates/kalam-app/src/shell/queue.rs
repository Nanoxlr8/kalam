//! How every other thread talks to the app: leave an event, wake the app's window, go on.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// "The queue has something."
pub const WM_QUEUE: u32 = WM_APP + 1;

pub struct Queue<T> {
    shared: Arc<Shared<T>>,
}

struct Shared<T> {
    events: Mutex<VecDeque<T>>,
    hwnd: AtomicIsize,
    /// A wake-up is already on its way; one is enough for any number of events.
    awake: AtomicBool,
}

impl<T> Clone for Queue<T> {
    fn clone(&self) -> Self {
        Queue { shared: self.shared.clone() }
    }
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        let shared = Shared { events: Mutex::default(), hwnd: AtomicIsize::new(0), awake: AtomicBool::new(false) };
        Queue { shared: Arc::new(shared) }
    }
}

impl<T> Queue<T> {
    /// From now on `WM_QUEUE` goes to this window. Events sent before are announced now.
    pub fn attach(&self, hwnd: HWND) {
        self.shared.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
        self.shared.awake.store(false, Ordering::SeqCst);
        self.wake();
    }

    /// Never blocks.
    pub fn send(&self, event: T) {
        self.events().push_back(event);
        self.wake();
    }

    /// Everything that arrived, in order. Call it for every `WM_QUEUE`.
    pub fn take(&self) -> VecDeque<T> {
        // Before looking: an event that comes in between then sends its own wake-up.
        self.shared.awake.store(false, Ordering::SeqCst);
        std::mem::take(&mut *self.events())
    }

    fn wake(&self) {
        let hwnd = self.shared.hwnd.load(Ordering::SeqCst);
        if hwnd == 0 || self.shared.awake.swap(true, Ordering::SeqCst) {
            return;
        }
        // SAFETY: posting to a window that is gone fails and does nothing else.
        if unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_QUEUE, WPARAM(0), LPARAM(0)) }.is_err() {
            self.shared.awake.store(false, Ordering::SeqCst);
        }
    }

    fn events(&self) -> std::sync::MutexGuard<'_, VecDeque<T>> {
        self.shared.events.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
