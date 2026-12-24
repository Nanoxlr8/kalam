//! The pictures next to the clock, one `.ico` per state and colour of the taskbar, each with all sizes from 100 to 300 %.
use crate::pill::theme::{windows_uses_light, Surface};
use windows::core::{w, Result};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, FindWindowW, HICON, LR_DEFAULTCOLOR, SM_CXSMICON,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    Recording,
    Paused,
}

/// What decides how the icon looks. The same key means the same picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    state: State,
    light_taskbar: bool,
    size: i32,
}

impl Kind {
    pub fn now(state: State) -> Kind {
        // SAFETY: plain calls; without a taskbar the scaling of the main monitor is right.
        let size = unsafe {
            let dpi = match FindWindowW(w!("Shell_TrayWnd"), None) {
                Ok(taskbar) => GetDpiForWindow(taskbar),
                Err(_) => GetDpiForSystem(),
            };
            GetSystemMetricsForDpi(SM_CXSMICON, dpi.max(96))
        };
        Kind { state, light_taskbar: windows_uses_light(Surface::Taskbar), size: size.max(16) }
    }

    fn file(self) -> &'static [u8] {
        match (self.state, self.light_taskbar) {
            (State::Ready, false) => include_bytes!("../../../../assets/tray-dark.ico"),
            (State::Ready, true) => include_bytes!("../../../../assets/tray-light.ico"),
            (State::Recording, false) => include_bytes!("../../../../assets/tray-rec-dark.ico"),
            (State::Recording, true) => include_bytes!("../../../../assets/tray-rec-light.ico"),
            (State::Paused, false) => include_bytes!("../../../../assets/tray-off-dark.ico"),
            (State::Paused, true) => include_bytes!("../../../../assets/tray-off-light.ico"),
        }
    }
}

pub struct Icon {
    pub kind: Kind,
    pub handle: HICON,
}

impl Icon {
    pub fn load(kind: Kind) -> Result<Icon> {
        let picture = picture(kind.file(), kind.size).ok_or(E_INVALIDARG)?;
        // SAFETY: a complete picture from our own file; 0x30000 is the only version there is.
        let handle =
            unsafe { CreateIconFromResourceEx(picture, true, 0x0003_0000, kind.size, kind.size, LR_DEFAULTCOLOR) }?;
        Ok(Icon { kind, handle })
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: made by `load`; the shell keeps its own copy.
        let _ = unsafe { DestroyIcon(self.handle) };
    }
}

/// The picture in an `.ico` that needs no enlarging, or else the largest one.
fn picture(file: &[u8], size: i32) -> Option<&[u8]> {
    let count = usize::from(u16::from_le_bytes(file.get(4..6)?.try_into().ok()?));
    let entries = file.get(6..6 + count * 16)?.chunks_exact(16);
    let width = |entry: &[u8]| if entry[0] == 0 { 256 } else { i32::from(entry[0]) };
    let entry = entries.min_by_key(|entry| {
        let missing = size - width(entry);
        (missing > 0, missing.abs())
    })?;
    let number = |at: usize| Some(u32::from_le_bytes(entry.get(at..at + 4)?.try_into().ok()?) as usize);
    let start = number(12)?;
    file.get(start..start.checked_add(number(8)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_loads_in_every_size() {
        for state in [State::Ready, State::Recording, State::Paused] {
            for light_taskbar in [false, true] {
                for size in [16, 20, 24, 28, 32, 40, 48, 64] {
                    let kind = Kind { state, light_taskbar, size };
                    assert!(!Icon::load(kind).unwrap().handle.is_invalid(), "{kind:?}");
                }
            }
        }
    }

    #[test]
    fn it_prefers_a_picture_that_needs_no_enlarging() {
        let width = |size| {
            let png = picture(include_bytes!("../../../../assets/tray-dark.ico"), size).unwrap();
            u32::from_be_bytes(png[16..20].try_into().unwrap())
        };
        assert_eq!([width(16), width(17), width(24), width(36), width(64)], [16, 20, 24, 40, 48]);
        assert!(picture(&[0; 5], 16).is_none() && picture(&[9; 40], 16).is_none());
    }
}
