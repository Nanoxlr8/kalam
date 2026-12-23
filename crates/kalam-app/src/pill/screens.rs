//! Which monitor is the user working on, and is something running in full screen there?
use super::place::{Rect, Screen};
use super::theme::text_scale;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, DISPLAY_DEVICEW, HMONITOR, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, EDD_GET_DEVICE_INTERFACE_NAME, GWL_STYLE,
    WS_CAPTION,
};

/// Parts of Windows that come to the front without being the place where the user works.
const SHELL: [&str; 9] = [
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "XamlExplorerHostIslandWindow",
    "Windows.UI.Core.CoreWindow",
    "MultitaskingViewFrame",
    "Progman",
    "WorkerW",
];

pub struct Workplace {
    /// None = the user is in no program right now; stay where you are.
    pub screen: Option<Screen>,
    pub full_screen: bool,
}

pub fn workplace() -> Workplace {
    let nowhere = Workplace { screen: None, full_screen: false };
    // SAFETY: plain call.
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() || SHELL.contains(&class_of(front).as_str()) {
        return nowhere;
    }
    // SAFETY: plain call; a window that is gone gives the nearest monitor or none.
    let monitor = unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) };
    let Some(screen) = describe(monitor) else { return nowhere };
    let full_screen = covers(front, &screen);
    Workplace { screen: Some(screen), full_screen }
}

pub fn screen_at(x: i32, y: i32) -> Option<Screen> {
    // SAFETY: plain call.
    describe(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
}

pub fn main_screen() -> Option<Screen> {
    // SAFETY: plain call.
    describe(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
}

/// A game that owns the screen, or a presentation: nothing may appear on top of it, not even while dictating.
pub fn must_not_be_covered() -> bool {
    // SAFETY: plain call.
    let state = unsafe { SHQueryUserNotificationState() };
    matches!(state, Ok(QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE))
}

fn describe(monitor: HMONITOR) -> Option<Screen> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: the structure is as large as it says.
    if !unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast()) }.as_bool() {
        return None;
    }
    let (mut dpi, mut same) = (96u32, 96u32);
    // SAFETY: both results are ours; on failure they keep 100 %.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) };
    Some(Screen {
        key: stable_name(&info.szDevice),
        bounds: rect(info.monitorInfo.rcMonitor),
        work: rect(info.monitorInfo.rcWork),
        scale: dpi.max(96) as f32 / 96.0 * text_scale(),
    })
}

/// "\\.\DISPLAY1" is given out anew when monitors come and go; the device path names the monitor itself.
fn stable_name(device: &[u16; 32]) -> String {
    let mut monitor = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    // SAFETY: `device` ends with a zero, `monitor` says how large it is.
    let known =
        unsafe { EnumDisplayDevicesW(PCWSTR(device.as_ptr()), 0, &mut monitor, EDD_GET_DEVICE_INTERFACE_NAME) }.as_bool();
    let name = if known { from_wide(&monitor.DeviceID) } else { String::new() };
    if name.is_empty() {
        from_wide(device)
    } else {
        name
    }
}

/// A maximised window can be as large as the screen too (hidden taskbar), but it still has the style of a window with a
/// title bar. Browsers, players, presentations and games drop that style in full screen.
fn covers(window: HWND, screen: &Screen) -> bool {
    let mut frame = RECT::default();
    // SAFETY: plain calls on a window that may already be gone.
    let style = unsafe {
        if GetWindowRect(window, &mut frame).is_err() {
            return false;
        }
        GetWindowLongPtrW(window, GWL_STYLE) as u32
    };
    style & WS_CAPTION.0 != WS_CAPTION.0 && rect(frame).contains(&screen.bounds)
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    // SAFETY: the buffer is passed with its length.
    let length = unsafe { GetClassNameW(window, &mut name) };
    from_wide(&name[..length.max(0) as usize])
}

fn from_wide(text: &[u16]) -> String {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

fn rect(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}
