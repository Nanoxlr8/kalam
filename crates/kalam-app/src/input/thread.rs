//! The Windows side of the hotkeys: one thread, one hidden window.
use super::keys::*;
use super::machine::{Known, Machine, Os, Timer, IDS};
use super::mouse::MouseGrab;
use super::{Hotkeys, InputEvent, KeyProblem, OWN_KEYS};
use std::mem::size_of;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification, HPOWERNOTIFY,
};
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const ORDERS: u32 = WM_APP + 1;
const SESSION: u32 = WM_APP + 2;
const POWER: u32 = WM_APP + 3;
pub(super) const MOUSE: u32 = WM_APP + 4;

pub(super) enum Order {
    SetHotkeys,
    Pause,
    GrabEsc(bool),
    StartCapture,
    StopCapture,
    Quit,
}

/// What the handle and the thread share.
pub(super) struct Link {
    /// 0 until the window exists; the thread looks at `orders` once it does.
    window: AtomicIsize,
    orders: Mutex<Vec<Order>>,
    hotkeys: Mutex<Hotkeys>,
    paused: AtomicBool,
    known: Mutex<[Known; 3]>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Link {
    pub(super) fn new(hotkeys: Hotkeys) -> Self {
        Link {
            window: AtomicIsize::new(0),
            orders: Mutex::default(),
            hotkeys: Mutex::new(hotkeys),
            paused: AtomicBool::new(false),
            known: Mutex::default(),
        }
    }

    pub(super) fn set_hotkeys(&self, hotkeys: Hotkeys) {
        *lock(&self.hotkeys) = hotkeys;
        self.send(Order::SetHotkeys);
    }

    pub(super) fn pause(&self, on: bool) {
        self.paused.store(on, Ordering::SeqCst);
        self.send(Order::Pause);
    }

    pub(super) fn send(&self, order: Order) {
        lock(&self.orders).push(order);
        let window = self.window.load(Ordering::SeqCst);
        if window != 0 {
            post(window, ORDERS, 0, 0);
        }
    }

    pub(super) fn known(&self) -> [Known; 3] {
        *lock(&self.known)
    }
}

pub(super) fn post(window: isize, message: u32, wparam: usize, lparam: isize) {
    // SAFETY: posting takes plain numbers. It fails only when the window is gone, and then nobody needs the message.
    let _ = unsafe { PostMessageW(Some(HWND(window as _)), message, WPARAM(wparam), LPARAM(lparam)) };
}

pub(super) type OnEvent = Box<dyn FnMut(InputEvent) + Send>;

pub(super) fn spawn(link: Arc<Link>, mut on_event: OnEvent) -> std::io::Result<()> {
    let body = move || {
        let mut told = false;
        loop {
            match catch_unwind(AssertUnwindSafe(|| run(&link, &mut on_event))) {
                Ok(End::Asked) => return,
                Ok(End::NoWindow) if !std::mem::replace(&mut told, true) => {
                    IDS.into_iter().for_each(|id| on_event(InputEvent::Unavailable(id, KeyProblem::InUse)));
                }
                // A panic costs one key press, not the hotkeys: start over with a new window.
                Ok(End::NoWindow) | Err(_) => {}
            }
            link.window.store(0, Ordering::SeqCst);
            std::thread::sleep(Duration::from_secs(1));
            if lock(&link.orders).iter().any(|order| matches!(order, Order::Quit)) {
                return;
            }
        }
    };
    std::thread::Builder::new().name("kalam-input".into()).stack_size(256 * 1024).spawn(body).map(drop)
}

enum End {
    /// The handle was dropped.
    Asked,
    /// Windows gave us no window, or took it away.
    NoWindow,
}

fn run(link: &Arc<Link>, on_event: &mut OnEvent) -> End {
    // SAFETY: changes only the calling thread. It sleeps until a key is pressed and must then be first in line.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    let Some(window) = Window::new() else { return End::NoWindow };
    let handle = window.handle.0 as isize;
    // SAFETY: the handle of the own process needs no closing.
    let own_level = integrity(unsafe { GetCurrentProcess() });
    let os = Windows { window: window.handle, link: link.clone(), mouse: MouseGrab::new(handle), own_level };
    let mut machine = Machine::new(os, on_event);
    link.window.store(handle, Ordering::SeqCst);
    machine.pause(Instant::now(), link.paused.load(Ordering::SeqCst));
    // The first keys, and orders given before the window existed.
    machine.set_hotkeys(Instant::now(), lock(&link.hotkeys).clone());
    post(handle, ORDERS, 0, 0);
    let mut message = MSG::default();
    // SAFETY: plain message loop of this thread. 0 = quit, -1 = the window is invalid.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        let now = Instant::now();
        let (wparam, lparam) = (message.wParam.0, message.lParam.0);
        match message.message {
            WM_HOTKEY => machine.on_hotkey(now, wparam as i32),
            WM_INPUT => {
                if let Some((vk, up)) = raw_key(HRAWINPUT(lparam as _)) {
                    machine.on_key(now, vk, up);
                }
            }
            WM_TIMER => {
                let timer = [Timer::Poll, Timer::Retry, Timer::Capture].into_iter().find(|t| *t as usize == wparam);
                timer.into_iter().for_each(|timer| machine.on_timer(now, timer));
            }
            MOUSE => {
                if let Some(button) = MouseButton::ALL.get(wparam & 0xFF) {
                    machine.on_mouse(now, *button, Mods::from_bits((wparam >> 8) as u8), lparam != 0);
                }
            }
            SESSION => match wparam as u32 {
                WTS_SESSION_LOCK => machine.on_lock(now, true),
                WTS_SESSION_UNLOCK => machine.on_lock(now, false),
                WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => machine.on_disconnect(now, true),
                WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => machine.on_disconnect(now, false),
                _ => {}
            },
            POWER => match wparam as u32 {
                PBT_APMSUSPEND => machine.on_suspend(now),
                PBT_APMRESUMEAUTOMATIC => machine.on_resume(),
                _ => {}
            },
            ORDERS if !carry_out(link, &mut machine) => return End::Asked,
            _ => {}
        }
        // SAFETY: the message came from GetMessageW. Raw input must reach DefWindowProc to be freed.
        unsafe { DispatchMessageW(&message) };
    }
    End::NoWindow
}

/// False when the thread should end.
fn carry_out<E: FnMut(InputEvent)>(link: &Link, machine: &mut Machine<Windows, E>) -> bool {
    let orders = std::mem::take(&mut *lock(&link.orders));
    for order in orders {
        let now = Instant::now();
        match order {
            Order::SetHotkeys => machine.set_hotkeys(now, lock(&link.hotkeys).clone()),
            Order::Pause => machine.pause(now, link.paused.load(Ordering::SeqCst)),
            Order::GrabEsc(on) => machine.grab_esc(on),
            Order::StartCapture => machine.start_capture(now),
            Order::StopCapture => machine.stop_capture(),
            Order::Quit => return false,
        }
    }
    true
}

/// A window nobody sees, together with everything that is registered for it.
struct Window {
    handle: HWND,
    power: Option<HPOWERNOTIFY>,
}

impl Window {
    fn new() -> Option<Window> {
        const CLASS: PCWSTR = w!("KalamInput");
        static CLASS_ONCE: Once = Once::new();
        // SAFETY: `None` = the module of this program, which is never unloaded.
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        CLASS_ONCE.call_once(|| {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: module.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            // SAFETY: the class name is static. If this fails, creating the window fails too, and that is handled.
            unsafe { RegisterClassExW(&class) };
        });
        let (style, parent) = (WINDOW_STYLE(0), Some(HWND_MESSAGE));
        // SAFETY: a message-only window of a class whose window procedure keeps no state.
        let handle = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, None, style, 0, 0, 0, 0, parent, None, Some(module.into()), None)
        };
        let handle = handle.ok()?;
        // SAFETY: both take the window made above and are undone in `drop`. Without them locking or sleeping is noticed
        // through the key state instead.
        let power = unsafe {
            let _ = WTSRegisterSessionNotification(handle, NOTIFY_FOR_THIS_SESSION);
            RegisterSuspendResumeNotification(HANDLE(handle.0), DEVICE_NOTIFY_WINDOW_HANDLE).ok()
        };
        Some(Window { handle, power })
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: handles made in `new`, used by this thread only. Destroying the window also frees its hotkeys.
        unsafe {
            if let Some(power) = self.power {
                let _ = UnregisterSuspendResumeNotification(power);
            }
            let _ = WTSUnRegisterSessionNotification(self.handle);
            let _ = DestroyWindow(self.handle);
        }
    }
}

/// Session and power messages are sent, not posted, so they arrive here. They join the queue like everything else.
extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_WTSSESSION_CHANGE => post(window.0 as isize, SESSION, wparam.0, 0),
        WM_POWERBROADCAST => {
            post(window.0 as isize, POWER, wparam.0, 0);
            return LRESULT(1);
        }
        _ => {}
    }
    // SAFETY: forwards what Windows gave us.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Which key, and whether it went up. None for keys Kalam pressed itself.
fn raw_key(handle: HRAWINPUT) -> Option<(u16, bool)> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let buffer = Some(std::ptr::from_mut(&mut input).cast());
    // SAFETY: the buffer is as large as `size` says; a keyboard event always fits.
    let read = unsafe { GetRawInputData(handle, RID_INPUT, buffer, &mut size, size_of::<RAWINPUTHEADER>() as u32) };
    if read == u32::MAX || read == 0 || input.header.dwType != RIM_TYPEKEYBOARD.0 {
        return None;
    }
    // SAFETY: the type says it is a keyboard event.
    let key = unsafe { input.data.keyboard };
    if key.ExtraInformation == OWN_KEYS as u32 || key.VKey == 0 || key.VKey >= 0xFF {
        return None;
    }
    let flags = u32::from(key.Flags);
    Some((sided(key.VKey, key.MakeCode, flags & RI_KEY_E0 != 0), flags & RI_KEY_BREAK != 0))
}

/// Raw input says "Ctrl"; the scan code says which one.
fn sided(vk: u16, make: u16, extended: bool) -> u16 {
    match (vk, extended) {
        (0x10, _) if make == 0x36 => 0xA1,
        (0x10, _) => 0xA0,
        (0x11, false) => 0xA2,
        (0x11, true) => VK_RCTRL,
        (0x12, false) => 0xA4,
        (0x12, true) => VK_RALT,
        _ => vk,
    }
}

fn vk_is_down(vk: u16) -> bool {
    // SAFETY: only reads the state of a key. The high bit makes the number negative.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

pub(super) fn mods_down() -> Mods {
    let keys = [(0x11, Mods::CTRL), (0x12, Mods::ALT), (0x10, Mods::SHIFT), (0x5B, Mods::WIN), (0x5C, Mods::WIN)];
    keys.into_iter().filter(|(vk, _)| vk_is_down(*vk)).fold(Mods::NONE, |all, (_, one)| all.with(one))
}

/// Can this key be registered right now? Nobody, Kalam included, has it.
pub(super) fn is_free(mods: Mods, vk: u16) -> bool {
    /// Any number that the calling thread does not use for a hotkey of its own.
    const TRY: i32 = 0x4B4C;
    // SAFETY: registers for the calling thread and gives it back at once.
    unsafe {
        let free = RegisterHotKey(None, TRY, HOT_KEY_MODIFIERS(mods.bits().into()), vk.into()).is_ok();
        if free {
            let _ = UnregisterHotKey(None, TRY);
        }
        free
    }
}

struct Windows {
    window: HWND,
    link: Arc<Link>,
    mouse: MouseGrab,
    own_level: Option<u32>,
}

impl Os for Windows {
    fn register(&mut self, id: i32, mods: Mods, vk: u16) -> bool {
        let mods = HOT_KEY_MODIFIERS(mods.bits().into()) | MOD_NOREPEAT;
        // SAFETY: the window belongs to this thread.
        unsafe { RegisterHotKey(Some(self.window), id, mods, vk.into()) }.is_ok()
    }

    fn unregister(&mut self, id: i32) {
        // SAFETY: the window belongs to this thread. An id that is not registered is not an error worth knowing.
        let _ = unsafe { UnregisterHotKey(Some(self.window), id) };
    }

    fn hear_keyboard(&mut self, on: bool) {
        let device = RAWINPUTDEVICE {
            usUsagePage: 1, // generic desktop
            usUsage: 6,     // keyboard
            dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
            hwndTarget: if on { self.window } else { HWND::default() },
        };
        // SAFETY: one valid entry. If it fails, the key state poll still sees every release.
        let _ = unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) };
    }

    fn grab_mouse(&mut self, wanted: &[(MouseButton, Mods)]) {
        self.mouse.set(wanted);
    }

    fn set_timer(&mut self, timer: Timer, every: Option<Duration>) {
        // SAFETY: timers of our own window, without a callback.
        unsafe {
            match every {
                Some(every) => drop(SetTimer(Some(self.window), timer as usize, every.as_millis() as u32, None)),
                None => drop(KillTimer(Some(self.window), timer as usize)),
            }
        }
    }

    fn is_down(&self, key: Key) -> bool {
        match key {
            Key::Vk(vk) => vk_is_down(vk),
            Key::RightCtrl => vk_is_down(VK_RCTRL),
            Key::Mouse(button) => self.mouse.is_down(button) && desktop_is_ours(),
        }
    }

    fn mods_down(&self) -> Mods {
        mods_down()
    }

    fn front_is_elevated(&self) -> bool {
        let mut pid = 0;
        // SAFETY: reads who owns the window in front; `pid` outlives the call.
        let thread = unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
        if thread == 0 {
            return false;
        }
        // SAFETY: asks for the weakest access there is; the handle is closed below.
        match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            Ok(process) => {
                let level = integrity(process);
                // SAFETY: opened just above.
                let _ = unsafe { CloseHandle(process) };
                level.is_none() || level > self.own_level
            }
            Err(error) => error.code() == E_ACCESSDENIED,
        }
    }

    fn tap_mask_key(&mut self) {
        /// No keyboard has it and no program uses it.
        const NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: NOTHING, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: OWN_KEYS },
            },
        };
        // SAFETY: two complete keyboard events.
        unsafe { SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
    }

    fn publish(&mut self, known: [Known; 3]) {
        *lock(&self.link.known) = known;
    }
}

/// False on the lock screen and behind an administrator prompt, where no release of a mouse button is reported.
fn desktop_is_ours() -> bool {
    let mut point = POINT::default();
    // SAFETY: writes one POINT. It fails exactly when another desktop has the input.
    unsafe { GetCursorPos(&mut point) }.is_ok()
}

/// How far Windows trusts a process: 0x2000 for normal programs, 0x3000 for administrators.
fn integrity(process: HANDLE) -> Option<u32> {
    /// Room for the label and its SID, aligned for the pointer inside.
    #[repr(C, align(8))]
    struct Label([u8; 96]);
    let mut token = HANDLE::default();
    // SAFETY: `token` receives a handle that is closed below.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
    let mut label = Label([0; 96]);
    let mut size = 0;
    let buffer = Some(std::ptr::from_mut(&mut label).cast());
    // SAFETY: the buffer is as large as we say; the call fails if that is not enough.
    let read = unsafe { GetTokenInformation(token, TokenIntegrityLevel, buffer, 96, &mut size) };
    // SAFETY: opened above, used nowhere else.
    let _ = unsafe { CloseHandle(token) };
    read.ok()?;
    // SAFETY: Windows filled the buffer with a TOKEN_MANDATORY_LABEL whose SID lies in the same buffer. The level is
    // the last part of that SID.
    unsafe {
        let sid = (*std::ptr::from_ref(&label).cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, last.into()))
    }
}
