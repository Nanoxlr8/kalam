//! The window itself: size, place, title bar, and the message loop of its thread.
use super::web::Web;
use super::{lock, Command, Look, OnEvent, Placement, WindowEvent};
use crate::log;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromRect, HDC,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("Kalam.Window");
/// Resource id of the icon, see build.rs.
const ICON: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
/// Something is in the inbox.
const WM_INBOX: u32 = WM_APP;
/// A page that is hidden sends what was typed last. It gets this long before it is taken away.
const LAST_WORDS: usize = 1;
const LAST_WORDS_MS: u32 = 300;
/// In units of 1/96 inch.
const SIZE: (i32, i32) = (1100, 740);
const MIN_SIZE: (i32, i32) = (720, 520);

/// How other threads reach the window. Works before the window exists, too.
#[derive(Clone, Default)]
pub(super) struct Remote {
    inbox: Arc<Mutex<VecDeque<Command>>>,
    hwnd: Arc<AtomicIsize>,
}

impl Remote {
    pub(super) fn send(&self, command: Command) {
        lock(&self.inbox).push_back(command);
        let hwnd = self.handle();
        if hwnd != 0 {
            // SAFETY: a stale handle only makes the call fail.
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_INBOX, WPARAM(0), LPARAM(0)) };
        }
    }

    pub(super) fn handle(&self) -> isize {
        self.hwnd.load(Ordering::Acquire)
    }

    fn take(&self) -> VecDeque<Command> {
        std::mem::take(&mut *lock(&self.inbox))
    }
}

/// This window cannot be reached any more. The user may have opened a new one meanwhile; that one stays.
fn forget(live: &mut Option<Remote>, own: &Remote) {
    live.take_if(|remote| Arc::ptr_eq(&remote.inbox, &own.inbox));
}

pub(super) struct Setup {
    pub look: Look,
    pub placement: Option<Placement>,
    pub cache: PathBuf,
    pub on_event: OnEvent,
    pub live: Arc<Mutex<Option<Remote>>>,
}

struct Host {
    remote: Remote,
    look: RefCell<Look>,
    on_event: OnEvent,
    live: Arc<Mutex<Option<Remote>>>,
    web: Rc<Web>,
    visible: Cell<bool>,
}

thread_local! {
    /// Set for the life of the window; every thread has at most one.
    static HOST: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
}

fn host() -> Option<Rc<Host>> {
    HOST.with(|host| host.borrow().clone())
}

/// Body of the window's thread.
pub(super) fn run(setup: Setup, remote: Remote) {
    let (live, own, on_event) = (setup.live.clone(), remote.clone(), setup.on_event.clone());
    // SAFETY: balanced with CoUninitialize below; everything made in between is dropped before it.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    if let Err(error) = show_and_wait(setup, remote) {
        log!("window: {error}");
        on_event(WindowEvent::Failed(error.message()));
    }
    HOST.with(|host| host.borrow_mut().take());
    forget(&mut lock(&live), &own);
    if com {
        unsafe { CoUninitialize() };
    }
}

fn show_and_wait(setup: Setup, remote: Remote) -> windows::core::Result<()> {
    let hwnd = create(&setup)?;
    let web = Web::new(hwnd, setup.cache, setup.on_event.clone());
    let host = Rc::new(Host {
        remote: remote.clone(),
        look: RefCell::new(setup.look.clone()),
        on_event: setup.on_event,
        live: setup.live,
        web,
        visible: Cell::new(true),
    });
    HOST.with(|slot| *slot.borrow_mut() = Some(host.clone()));
    remote.hwnd.store(hwnd.0 as isize, Ordering::Release);
    paint_title_bar(hwnd, setup.look.dark);
    let how = if setup.placement.is_some_and(|place| place.maximized) { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL };
    // SAFETY: our own window on this thread.
    unsafe {
        let _ = ShowWindow(hwnd, how);
        let _ = SetForegroundWindow(hwnd);
        // Anything that arrived before the handle was known.
        PostMessageW(Some(hwnd), WM_INBOX, WPARAM(0), LPARAM(0))?;
    }
    host.web.start(&setup.look);
    drop(host);
    let mut message = MSG::default();
    // SAFETY: the usual message loop. -1 (an error) ends it as well.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

fn create(setup: &Setup) -> windows::core::Result<HWND> {
    // SAFETY: the class and the window belong to this module, and the callback matches the expected signature.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // Fails harmlessly when the class is already there from the last time.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), ICON).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let [x, y, width, height] = place(setup.placement);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("Kalam"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

/// Where it was last time if that is still on a screen, otherwise the middle of the screen with the mouse.
fn place(saved: Option<Placement>) -> [i32; 4] {
    if let Some(Placement { rect: [x, y, width, height], .. }) = saved {
        // The title bar must be reachable.
        let bar = RECT { left: x + 40, top: y + 4, right: x + width - 40, bottom: y + 30 };
        // SAFETY: plain values.
        let reachable = unsafe { !MonitorFromRect(&bar, MONITOR_DEFAULTTONULL).is_invalid() };
        if width >= 300 && height >= 200 && reachable {
            return [x, y, width, height];
        }
    }
    let mut mouse = POINT::default();
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut _dpi_y) = (96, 96);
    // SAFETY: plain structures on the stack.
    unsafe {
        let _ = GetCursorPos(&mut mouse);
        let monitor = MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut _dpi_y);
    }
    let area = info.rcWork;
    let (free_width, free_height) = (area.right - area.left, area.bottom - area.top);
    let width = scale(SIZE.0, dpi).min(free_width);
    let height = scale(SIZE.1, dpi).min(free_height);
    [area.left + (free_width - width) / 2, area.top + (free_height - height) / 2, width, height]
}

fn scale(size: i32, dpi: u32) -> i32 {
    size * dpi as i32 / 96
}

/// The same colours as `--bg` in ui/app.css, as 0xBBGGRR.
fn background(dark: bool) -> COLORREF {
    COLORREF(if dark { 0x001c_1d1a } else { 0x00f3_f4f2 })
}

fn paint_title_bar(hwnd: HWND, dark: bool) {
    let set = |attribute: DWMWINDOWATTRIBUTE, value: u32| {
        // SAFETY: both attributes take four bytes. Older versions of Windows refuse the ones they do not know.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), size_of::<u32>() as u32) };
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark));
    set(DWMWA_CAPTION_COLOR, background(dark).0);
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled = host().and_then(|host| host.handle(hwnd, message, wparam, lparam));
    // SAFETY: passing on what Windows gave us.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, message, wparam, lparam) })
}

impl Host {
    /// None = Windows should do the usual thing.
    fn handle(&self, hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match message {
            WM_INBOX => self.read_inbox(hwnd),
            WM_SIZE => self.on_size(wparam.0 as u32 == SIZE_MINIMIZED),
            WM_MOVE => self.web.moved(),
            WM_SETFOCUS => self.web.focus(),
            WM_ERASEBKGND => self.erase(hwnd, HDC(wparam.0 as *mut _)),
            WM_DPICHANGED => {
                // SAFETY: Windows passes the suggested rectangle.
                let rect = unsafe { *(lparam.0 as *const RECT) };
                let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
                // SAFETY: our own window.
                let _ = unsafe {
                    SetWindowPos(hwnd, None, rect.left, rect.top, width, height, SWP_NOZORDER | SWP_NOACTIVATE)
                };
            }
            WM_GETMINMAXINFO => {
                // SAFETY: Windows passes a structure to fill in.
                unsafe {
                    let dpi = GetDpiForWindow(hwnd);
                    let info = &mut *(lparam.0 as *mut MINMAXINFO);
                    info.ptMinTrackSize = POINT { x: scale(MIN_SIZE.0, dpi), y: scale(MIN_SIZE.1, dpi) };
                }
            }
            WM_CLOSE => self.close(hwnd),
            WM_TIMER if wparam.0 == LAST_WORDS => {
                self.web.close();
                // SAFETY: our own window, on its own thread.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            // SAFETY: ends the loop in `show_and_wait`.
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            _ => return None,
        }
        Some(LRESULT(isize::from(message == WM_ERASEBKGND)))
    }

    fn read_inbox(&self, hwnd: HWND) {
        for command in self.remote.take() {
            match command {
                Command::Show => to_front(hwnd),
                Command::Post(json) => self.web.post(&json),
                Command::Look(look) => {
                    paint_title_bar(hwnd, look.dark);
                    self.web.set_background(look.dark);
                    *self.look.borrow_mut() = look;
                    // SAFETY: our own window.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
                }
                Command::Close => self.close(hwnd),
            }
        }
    }

    fn on_size(&self, minimized: bool) {
        self.web.resized(minimized);
        if self.visible.replace(!minimized) == minimized {
            (self.on_event)(WindowEvent::Visible(!minimized));
        }
    }

    fn erase(&self, hwnd: HWND, canvas: HDC) {
        let mut area = RECT::default();
        // SAFETY: the brush is deleted after use.
        unsafe {
            let _ = GetClientRect(hwnd, &mut area);
            let brush = CreateSolidBrush(background(self.look.borrow().dark));
            FillRect(canvas, &area, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    fn close(&self, hwnd: HWND) {
        // From here on `MainWindow::open` starts a new one. It waits for the lock, so that this news comes first.
        {
            let mut live = lock(&self.live);
            (self.on_event)(WindowEvent::Closed(placement(hwnd)));
            forget(&mut live, &self.remote);
        }
        self.web.resized(true);
        // SAFETY: our own window, on its own thread.
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            SetTimer(Some(hwnd), LAST_WORDS, LAST_WORDS_MS, None);
        }
    }
}

fn to_front(hwnd: HWND) {
    // SAFETY: our own window.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

fn placement(hwnd: HWND) -> Placement {
    let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let mut rect = RECT::default();
    // SAFETY: plain structures on the stack.
    unsafe {
        let _ = GetWindowPlacement(hwnd, &mut place);
        let _ = GetWindowRect(hwnd, &mut rect);
    }
    let maximized = place.showCmd == SW_SHOWMAXIMIZED.0 as u32
        || (place.showCmd == SW_SHOWMINIMIZED.0 as u32 && place.flags.contains(WPF_RESTORETOMAXIMIZED));
    // While maximised or minimised, the size to go back to.
    let normal = if place.showCmd == SW_SHOWNORMAL.0 as u32 { rect } else { place.rcNormalPosition };
    Placement { rect: [normal.left, normal.top, normal.right - normal.left, normal.bottom - normal.top], maximized }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_ends_late_does_not_cut_off_the_one_opened_after_it() {
        let (old, new) = (Remote::default(), Remote::default());
        let mut live = Some(new.clone());
        forget(&mut live, &old);
        assert!(live.is_some());
        forget(&mut live, &new);
        assert!(live.is_none());
    }
}
