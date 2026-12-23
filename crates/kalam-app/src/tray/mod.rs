//! Tray icon and its menu. On the UI thread; the menu waits in its own small loop, in which all other messages still arrive.
mod icon;
mod menu;

use crate::capture::Mic;
use crate::pill::strings::{key_label, Lang};
use crate::pill::theme::{self, Theme};
use icon::{Icon, Kind, State};
use kalam_core::Mode;
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer,
    PostMessageW, RegisterClassW, RegisterWindowMessageW, SetTimer, SetWindowLongPtrW, GWLP_USERDATA, MSGFLT_ALLOW,
    WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DISPLAYCHANGE, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

/// From the icon.
const ICON: u32 = WM_APP + 1;
/// From the pill: open the menu there.
const MENU: u32 = WM_APP + 2;
/// Chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
const ICON_ID: u32 = 1;

/// While Windows starts, the taskbar may not take icons yet.
const RETRY: usize = 1;
const RETRY_AFTER: u32 = 2000;
const RETRIES: u32 = 30;

/// Window of the tray, for the pill. 0 = there is none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Everything the icon and the menu show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrayLook {
    /// `Settings::ui_lang`
    pub lang: String,
    /// `Settings::ui_theme`, for the menu. The icon follows the taskbar by itself.
    pub theme: String,
    /// `Settings::hotkey`
    pub hotkey: String,
    pub mode: Mode,
    pub mics: Vec<Mic>,
    pub mic_id: Option<String>,
    /// `Settings::mic_name`, shown while that microphone is missing.
    pub mic_name: Option<String>,
    pub autostart: bool,
    /// The hotkeys are paused.
    pub paused: bool,
    pub recording: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrayCommand {
    /// Start or stop a dictation.
    Toggle,
    SetMode(Mode),
    /// None = the Windows default.
    SetMic(Option<String>),
    PasteLast,
    /// Page of the main window.
    Open(&'static str),
    Pause(bool),
    Autostart(bool),
    ResetPill,
    Quit,
}

pub struct Tray {
    inner: Rc<Inner>,
}

struct Inner {
    window: HWND,
    look: RefCell<TrayLook>,
    icon: RefCell<Option<Icon>>,
    /// The taskbar has our icon.
    is_there: Cell<bool>,
    retries: Cell<u32>,
    gate: menu::Gate,
    /// Sent to everybody when Explorer has started again.
    taskbar_created: u32,
    on_command: Box<dyn Fn(TrayCommand)>,
}

/// Opens the menu at a pixel of the screen without taking the focus. Returns at once.
pub fn open_menu(x: i32, y: i32) {
    let window = WINDOW.load(Ordering::Relaxed);
    if window != 0 {
        // SAFETY: posting to a window that is gone fails harmlessly.
        let _ = unsafe {
            PostMessageW(Some(HWND(window as *mut _)), MENU, WPARAM(x as isize as usize), LPARAM(y as isize))
        };
    }
}

impl Tray {
    /// On the UI thread.
    pub fn create(look: TrayLook, on_command: impl Fn(TrayCommand) + 'static) -> Result<Tray> {
        let window = create_window()?;
        // SAFETY: plain calls. A program with more rights than Explorer would not get this message otherwise.
        let taskbar_created = unsafe {
            let message = RegisterWindowMessageW(w!("TaskbarCreated"));
            let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
            message
        };
        theme::theme_menus(Theme::from_setting(&look.theme));
        let inner = Rc::new(Inner {
            window,
            look: RefCell::new(look),
            icon: RefCell::new(None),
            is_there: Cell::new(false),
            retries: Cell::new(0),
            gate: menu::Gate::default(),
            taskbar_created,
            on_command: Box::new(on_command),
        });
        // SAFETY: `Drop` takes the pointer out of the window before `inner` goes away.
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&inner) as isize) };
        WINDOW.store(window.0 as isize, Ordering::Relaxed);
        inner.show();
        Ok(Tray { inner })
    }

    pub fn set(&self, look: TrayLook) {
        let before = self.inner.look.replace(look);
        let now = self.inner.look.borrow();
        if before.theme != now.theme {
            theme::theme_menus(Theme::from_setting(&now.theme));
        }
        let visible = |l: &TrayLook| (l.lang.clone(), l.hotkey.clone(), l.paused, l.recording);
        let changed = visible(&before) != visible(&now);
        drop(now);
        if changed {
            self.inner.show();
        }
    }

    /// Whether the taskbar has taken the icon (it may still hide it behind the arrow).
    pub fn is_there(&self) -> bool {
        self.inner.is_there.get()
    }

    pub fn window(&self) -> HWND {
        self.inner.window
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        WINDOW.store(0, Ordering::Relaxed);
        self.inner.notify(NIM_DELETE);
        // SAFETY: the window belongs to this thread; without the pointer its messages do nothing.
        unsafe {
            SetWindowLongPtrW(self.inner.window, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.inner.window);
        }
    }
}

/// Never shown, but a real top-level window: Explorer only tells those that it has started again.
fn create_window() -> Result<HWND> {
    let class = w!("KalamTray");
    // SAFETY: plain calls with static strings. Registering the class a second time fails, which is fine.
    unsafe {
        let program = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: program.into(),
            lpszClassName: class,
            ..Default::default()
        });
        let (title, own) = (w!("Kalam"), Some(program.into()));
        CreateWindowExW(WS_EX_TOOLWINDOW, class, title, WS_POPUP, 0, 0, 0, 0, None, None, own, None)
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the pointer comes from `Tray::create` and is taken back before the object goes away. Counting it once more
    // keeps the object alive even if a command drops the tray.
    let inner = unsafe {
        let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Inner;
        (!pointer.is_null()).then(|| {
            Rc::increment_strong_count(pointer);
            Rc::from_raw(pointer)
        })
    };
    // A bug in here must not take the program down: Windows would end the process.
    let handled = inner.is_some_and(|inner| {
        catch_unwind(AssertUnwindSafe(|| inner.handle(message, w, l))).unwrap_or(false)
    });
    if handled {
        return LRESULT(0);
    }
    // SAFETY: what we do not know goes to Windows.
    unsafe { DefWindowProcW(window, message, w, l) }
}

impl Inner {
    fn handle(&self, message: u32, w: WPARAM, l: LPARAM) -> bool {
        match message {
            ICON => {
                let at = ((w.0 & 0xFFFF) as i16 as i32, (w.0 >> 16 & 0xFFFF) as i16 as i32);
                match l.0 as u32 & 0xFFFF {
                    NIN_SELECT | NIN_KEYSELECT => (self.on_command)(TrayCommand::Open("home")),
                    WM_CONTEXTMENU => self.ask(at, false),
                    _ => {}
                }
            }
            MENU => self.ask((w.0 as isize as i32, l.0 as i32), true),
            WM_TIMER if w.0 == RETRY => {
                // SAFETY: our own timer.
                let _ = unsafe { KillTimer(Some(self.window), RETRY) };
                self.show();
            }
            _ if message == self.taskbar_created => {
                self.is_there.set(false);
                self.retries.set(0);
                self.show();
            }
            WM_DISPLAYCHANGE => {
                self.show();
                return false;
            }
            _ if theme::is_look_change(message) => {
                self.show();
                return false;
            }
            // Tools that "tidy up" windows close whatever they find.
            WM_CLOSE => {}
            _ => return false,
        }
        true
    }

    fn ask(&self, at: (i32, i32), keep_focus: bool) {
        let Some(pass) = self.gate.enter() else { return };
        let look = self.look.borrow().clone();
        let command = menu::ask(self.window, &look, at, keep_focus);
        drop(pass);
        if let Some(command) = command {
            (self.on_command)(command);
        }
    }

    /// Puts the icon into the taskbar, or brings it up to date.
    fn show(&self) {
        let state = {
            let look = self.look.borrow();
            match (look.recording, look.paused) {
                (true, _) => State::Recording,
                (false, true) => State::Paused,
                (false, false) => State::Ready,
            }
        };
        let kind = Kind::now(state);
        if self.icon.borrow().as_ref().is_none_or(|icon| icon.kind != kind) {
            if let Ok(icon) = Icon::load(kind) {
                *self.icon.borrow_mut() = Some(icon);
            }
        }
        if self.is_there.get() && self.notify(NIM_MODIFY) {
            return;
        }
        // It may still be there from a call that Explorer answered too late: then adding fails and changing works.
        let there = self.notify(NIM_ADD) || self.notify(NIM_MODIFY);
        self.is_there.set(there);
        if there {
            self.notify(NIM_SETVERSION);
            self.retries.set(0);
        } else if self.retries.get() < RETRIES {
            self.retries.set(self.retries.get() + 1);
            // SAFETY: a timer of our own window. It runs once and only while there is no icon.
            unsafe { SetTimer(Some(self.window), RETRY, RETRY_AFTER, None) };
        }
    }

    fn notify(&self, what: NOTIFY_ICON_MESSAGE) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: ICON,
            hIcon: self.icon.borrow().as_ref().map(|icon| icon.handle).unwrap_or_default(),
            ..Default::default()
        };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let tip = self.tip();
        // The last place stays zero.
        let room = data.szTip.len() - 1;
        for (to, from) in data.szTip[..room].iter_mut().zip(tip.encode_utf16()) {
            *to = from;
        }
        // SAFETY: a complete structure for our own window.
        unsafe { Shell_NotifyIconW(what, &data) }.as_bool()
    }

    fn tip(&self) -> String {
        let look = self.look.borrow();
        let lang = Lang::from_setting(&look.lang);
        match (look.recording, look.paused) {
            (true, _) => lang.listening().into(),
            (false, true) => lang.paused().into(),
            (false, false) => lang.ready(&key_label(&look.hotkey)),
        }
    }
}
