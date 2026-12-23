//! Mouse buttons as hotkeys. Only when the user chose one: a side button must not also send the browser "Back", and
//! holding a button back is possible with a mouse hook only. The hook lives on a thread of its own that does nothing
//! else, so the pointer is never delayed, and it exists only while a mouse button is a hotkey.
use super::keys::{Mods, MouseButton};
use super::thread::{mods_down, post, MOUSE};
use super::OWN_KEYS;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Windows removes a hook without a word if it ever answers too late. This often we look whether it still works.
const CHECK_MS: u32 = 30_000;

/// Bit n of the 16 bits of a button: grab it while exactly the modifiers n are down.
fn wanted_bit(button: MouseButton, mods: Mods) -> u64 {
    1 << (button as u32 * 16 + u32::from(mods.bits()))
}

struct Shared {
    /// The window of the hotkey thread.
    window: isize,
    wanted: AtomicU64,
    /// Buttons that are down and were held back, one bit each.
    down: AtomicU8,
}

pub(super) struct MouseGrab {
    shared: Arc<Shared>,
    thread: Option<HookThread>,
}

impl MouseGrab {
    pub(super) fn new(window: isize) -> Self {
        let shared = Shared { window, wanted: AtomicU64::new(0), down: AtomicU8::new(0) };
        MouseGrab { shared: Arc::new(shared), thread: None }
    }

    pub(super) fn set(&mut self, wanted: &[(MouseButton, Mods)]) {
        let bits = wanted.iter().fold(0, |bits, (button, mods)| bits | wanted_bit(*button, *mods));
        self.shared.wanted.store(bits, Ordering::Release);
        if bits == 0 {
            self.thread = None;
            self.shared.down.store(0, Ordering::Release);
        } else if self.thread.is_none() {
            self.thread = HookThread::spawn(self.shared.clone());
        }
    }

    pub(super) fn is_down(&self, button: MouseButton) -> bool {
        self.shared.down.load(Ordering::Acquire) & (1 << button as u8) != 0
    }
}

struct HookThread {
    id: u32,
}

impl HookThread {
    fn spawn(shared: Arc<Shared>) -> Option<HookThread> {
        let (tell, told) = std::sync::mpsc::sync_channel(1);
        let body = move || {
            // SAFETY: reads the id of the calling thread; the queue it gets a line later is where `drop` posts to.
            let id = unsafe { GetCurrentThreadId() };
            let mut message = MSG::default();
            // SAFETY: looks at the empty queue, which creates it.
            let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
            if tell.send(id).is_ok() {
                run(shared);
            }
        };
        std::thread::Builder::new().name("kalam-mouse".into()).stack_size(128 * 1024).spawn(body).ok()?;
        told.recv().ok().map(|id| HookThread { id })
    }
}

impl Drop for HookThread {
    fn drop(&mut self) {
        // SAFETY: the thread made its queue before it told us its id, and it ends only because of this message.
        let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

thread_local! {
    static SHARED: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
    /// The hook was called since the last check.
    static ALIVE: Cell<bool> = const { Cell::new(true) };
}

struct Hook(Option<HHOOK>);

impl Hook {
    fn set() -> Hook {
        // SAFETY: the hook procedure lives as long as the program and runs on this thread, which pumps messages.
        Hook(unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0) }.ok())
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        if let Some(hook) = self.0 {
            // SAFETY: set by this thread. If Windows already removed it there is nothing left to do.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }
}

fn run(shared: Arc<Shared>) {
    SHARED.set(Some(shared));
    // SAFETY: changes only the calling thread. The pointer waits for it, so it must always run first.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    let mut hook = Hook::set();
    let mut pointer = POINT::default();
    // SAFETY: a timer of this thread without a window or a callback; it ends with the thread.
    unsafe { SetCoalescableTimer(None, 0, CHECK_MS, None, CHECK_MS / 4) };
    let mut message = MSG::default();
    // SAFETY: plain message loop; hook calls arrive while it waits.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if message.message != WM_TIMER {
            continue;
        }
        let mut now = POINT::default();
        // SAFETY: writes one POINT. It fails on the lock screen, where there is nothing to check.
        let moved = unsafe { GetCursorPos(&mut now) }.is_ok() && now != pointer;
        if !ALIVE.replace(false) && moved {
            // The old one goes first, otherwise a hook that does work would be called twice.
            drop(hook);
            hook = Hook::set();
        }
        pointer = now;
    }
}

extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    ALIVE.set(true);
    let message = wparam.0 as u32;
    if code == HC_ACTION as i32 && matches!(message, WM_MBUTTONDOWN | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP) {
        // SAFETY: for HC_ACTION Windows passes a pointer to this struct that is valid during the call.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if hold_back(message, info) {
            return LRESULT(1);
        }
    }
    // SAFETY: passes on what Windows gave us; the first argument is ignored.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Reports a button that is ours. False = it belongs to the program under the pointer.
fn hold_back(message: u32, info: &MSLLHOOKSTRUCT) -> bool {
    let button = match message {
        WM_MBUTTONDOWN | WM_MBUTTONUP => MouseButton::Middle,
        _ if (info.mouseData >> 16) as u16 == XBUTTON1 => MouseButton::Back,
        _ => MouseButton::Forward,
    };
    if info.dwExtraInfo == OWN_KEYS {
        return false;
    }
    SHARED.with_borrow(|shared| {
        let Some(shared) = shared else { return false };
        let bit = 1 << button as u8;
        let up = matches!(message, WM_MBUTTONUP | WM_XBUTTONUP);
        let mods = if up { Mods::NONE } else { mods_down() };
        let ours = if up {
            shared.down.fetch_and(!bit, Ordering::AcqRel) & bit != 0
        } else {
            shared.wanted.load(Ordering::Acquire) & wanted_bit(button, mods) != 0
        };
        if ours {
            if !up {
                shared.down.fetch_or(bit, Ordering::AcqRel);
            }
            post(shared.window, MOUSE, button as usize | usize::from(mods.bits()) << 8, up.into());
        }
        ours
    })
}
