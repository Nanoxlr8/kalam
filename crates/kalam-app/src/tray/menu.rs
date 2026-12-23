//! The menu of the tray icon and of the pill.
use super::{TrayCommand, TrayLook};
use crate::pill::strings::{key_label, Lang};
use kalam_core::Mode;
use std::cell::Cell;
use windows::core::{Result, HSTRING, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreatePopupMenu, DestroyMenu, EndMenu, GetClassNameW, GetWindowThreadProcessId, InsertMenuItemW,
    PostMessageW, SetForegroundWindow, SetWindowsHookExW, TrackPopupMenuEx, UnhookWindowsHookEx, WindowFromPoint,
    HHOOK, HMENU, KBDLLHOOKSTRUCT, MENUITEMINFOW, MENU_ITEM_STATE, MENU_ITEM_TYPE, MFS_CHECKED, MFS_DEFAULT,
    MFS_DISABLED, MFT_RADIOCHECK, MFT_RIGHTORDER, MFT_SEPARATOR, MFT_STRING, MIIM_FTYPE, MIIM_ID, MIIM_STATE,
    MIIM_STRING, MIIM_SUBMENU, MSLLHOOKSTRUCT, TPM_LAYOUTRTL, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_NULL, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
};

/// Class of every menu window in Windows.
const MENU_CLASS: &str = "#32768";

struct Menu {
    handle: HMENU,
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: ours. Submenus go with it.
        let _ = unsafe { DestroyMenu(self.handle) };
    }
}

#[derive(Clone, Copy, Default)]
struct Mark {
    /// One of several: a dot instead of a tick.
    radio: bool,
    on: bool,
    bold: bool,
    grey: bool,
}

struct Builder {
    /// What each item means; its number in the menu is one more than its index here.
    commands: Vec<TrayCommand>,
    rtl: bool,
}

/// Shows the menu at a pixel of the screen until the user has decided.
///
/// From the tray icon the usual way: the menu gets the focus, which the taskbar had anyway. From the pill the focus stays
/// where the user writes; then a click anywhere else and Esc are caught here, because Windows only closes menus of the
/// program in front.
pub fn ask(owner: HWND, look: &TrayLook, (x, y): (i32, i32), keep_focus: bool) -> Option<TrayCommand> {
    let (menu, commands) = build(look).ok()?;
    let mut flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
    if Lang::from_setting(&look.lang).is_rtl() {
        flags |= TPM_LAYOUTRTL;
    }
    let guards = keep_focus.then(|| [Guard::mouse(), Guard::keyboard()]);
    // SAFETY: owner and menu belong to this thread. The empty message afterwards is the documented way to make a tray menu
    // close properly the next time.
    let chosen = unsafe {
        if !keep_focus {
            let _ = SetForegroundWindow(owner);
        }
        let chosen = TrackPopupMenuEx(menu.handle, flags.0, x, y, owner, None).0;
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        chosen
    };
    drop(guards);
    let index = usize::try_from(chosen).ok()?.checked_sub(1)?;
    commands.into_iter().nth(index)
}

fn build(look: &TrayLook) -> Result<(Menu, Vec<TrayCommand>)> {
    let lang = Lang::from_setting(&look.lang);
    let mut b = Builder { commands: vec![], rtl: lang.is_rtl() };
    let with_key = |text: &str, key: &str| if key.is_empty() { text.to_string() } else { format!("{text}\t{key}") };
    let tick = |on| Mark { on, ..Default::default() };
    let radio = |on| Mark { on, radio: true, ..Default::default() };

    let menu = new_menu()?;
    let toggle = if look.recording { lang.stop() } else { lang.start() };
    b.item(&menu, &with_key(toggle, &key_label(&look.hotkey)), TrayCommand::Toggle, Mark::default())?;
    b.item(&menu, lang.paste_last(), TrayCommand::PasteLast, Mark::default())?;
    b.line(&menu)?;

    let modes = new_menu()?;
    for mode in [Mode::Smart, Mode::Exact, Mode::Rewrite] {
        b.item(&modes, lang.mode(mode), TrayCommand::SetMode(mode), radio(mode == look.mode))?;
    }
    b.submenu(&menu, lang.style(), modes)?;
    let mics = b.microphones(look, lang)?;
    b.submenu(&menu, lang.microphone(), mics)?;
    b.line(&menu)?;

    b.item(&menu, lang.pause_keys(), TrayCommand::Pause(!look.paused), tick(look.paused))?;
    b.item(&menu, lang.autostart(), TrayCommand::Autostart(!look.autostart), tick(look.autostart))?;
    b.item(&menu, lang.reset_pill(), TrayCommand::ResetPill, Mark::default())?;
    b.line(&menu)?;
    b.item(&menu, lang.open(), TrayCommand::Open("home"), Mark { bold: true, ..Default::default() })?;
    b.item(&menu, lang.quit(), TrayCommand::Quit, Mark::default())?;
    Ok((menu, b.commands))
}

fn new_menu() -> Result<Menu> {
    // SAFETY: plain call.
    Ok(Menu { handle: unsafe { CreatePopupMenu() }? })
}

impl Builder {
    fn microphones(&mut self, look: &TrayLook, lang: Lang) -> Result<Menu> {
        let menu = new_menu()?;
        let choice = |on| Mark { on, radio: true, ..Default::default() };
        let default = look.mics.iter().find(|mic| mic.is_default).map(|mic| mic.name.as_str());
        self.item(&menu, &lang.default_mic(default), TrayCommand::SetMic(None), choice(look.mic_id.is_none()))?;
        for mic in &look.mics {
            let chosen = look.mic_id.as_ref() == Some(&mic.id);
            self.item(&menu, &mic.name, TrayCommand::SetMic(Some(mic.id.clone())), choice(chosen))?;
        }
        let missing = look.mic_id.as_ref().filter(|id| look.mics.iter().all(|mic| mic.id != **id));
        if let Some(id) = missing {
            let name = look.mic_name.as_deref().filter(|name| !name.is_empty()).unwrap_or(lang.microphone());
            let mark = Mark { on: true, radio: true, grey: true, bold: false };
            self.item(&menu, &lang.missing_mic(name), TrayCommand::SetMic(Some(id.clone())), mark)?;
        }
        Ok(menu)
    }

    fn item(&mut self, menu: &Menu, text: &str, command: TrayCommand, mark: Mark) -> Result<()> {
        self.commands.push(command);
        let mut state = MENU_ITEM_STATE::default();
        for (on, flag) in [(mark.on, MFS_CHECKED), (mark.bold, MFS_DEFAULT), (mark.grey, MFS_DISABLED)] {
            if on {
                state |= flag;
            }
        }
        let kind = if mark.radio { MFT_RADIOCHECK } else { MFT_STRING };
        self.insert(menu, text, kind, state, self.commands.len() as u32, None)
    }

    fn submenu(&mut self, menu: &Menu, text: &str, inner: Menu) -> Result<()> {
        self.insert(menu, text, MFT_STRING, MENU_ITEM_STATE::default(), 0, Some(inner.handle))?;
        // It belongs to `menu` now, which destroys it.
        std::mem::forget(inner);
        Ok(())
    }

    fn line(&mut self, menu: &Menu) -> Result<()> {
        self.insert(menu, "", MFT_SEPARATOR, MENU_ITEM_STATE::default(), 0, None)
    }

    fn insert(
        &self,
        menu: &Menu,
        text: &str,
        kind: MENU_ITEM_TYPE,
        state: MENU_ITEM_STATE,
        id: u32,
        submenu: Option<HMENU>,
    ) -> Result<()> {
        // An "&" would underline the next letter instead.
        let text = HSTRING::from(text.replace('&', "&&"));
        let mut mask = MIIM_FTYPE | MIIM_STATE | MIIM_ID;
        if kind != MFT_SEPARATOR {
            mask |= MIIM_STRING;
        }
        if submenu.is_some() {
            mask |= MIIM_SUBMENU;
        }
        let item = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: mask,
            fType: if self.rtl { kind | MFT_RIGHTORDER } else { kind },
            fState: state,
            wID: id,
            hSubMenu: submenu.unwrap_or_default(),
            dwTypeData: PWSTR(text.as_ptr().cast_mut()),
            cch: text.len() as u32,
            ..Default::default()
        };
        // SAFETY: Windows copies the text; past the end of a menu means "at the end".
        unsafe { InsertMenuItemW(menu.handle, u32::MAX, true, &item) }
    }
}

/// A hook that exists only while the menu is open.
struct Guard(Option<HHOOK>);

impl Guard {
    fn mouse() -> Guard {
        // SAFETY: a plain function, called on this thread while the menu waits for messages.
        Guard(unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0) }.ok())
    }

    fn keyboard() -> Guard {
        // SAFETY: as above.
        Guard(unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0) }.ok())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(hook) = self.0 {
            // SAFETY: ours.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }
}

unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let pressed = matches!(w.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN);
    if code >= 0 && pressed {
        // SAFETY: for this hook `l` points to this structure.
        let window = unsafe { WindowFromPoint((*(l.0 as *const MSLLHOOKSTRUCT)).pt) };
        if !is_menu(window) {
            // SAFETY: this thread shows the menu.
            let _ = unsafe { EndMenu() };
            if is_ours(window) {
                // A click on the pill only closes the menu.
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passes the event on.
    unsafe { CallNextHookEx(None, code, w, l) }
}

unsafe extern "system" fn on_key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let pressed = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    // SAFETY: for this hook `l` points to this structure.
    if code >= 0 && pressed && unsafe { (*(l.0 as *const KBDLLHOOKSTRUCT)).vkCode } == u32::from(VK_ESCAPE.0) {
        // SAFETY: this thread shows the menu.
        let _ = unsafe { EndMenu() };
        return LRESULT(1);
    }
    // SAFETY: passes the event on.
    unsafe { CallNextHookEx(None, code, w, l) }
}

fn is_menu(window: HWND) -> bool {
    let mut name = [0u16; 16];
    // SAFETY: the buffer is passed with its length.
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    is_ours(window) && String::from_utf16_lossy(&name[..length]) == MENU_CLASS
}

fn is_ours(window: HWND) -> bool {
    let mut process = 0;
    // SAFETY: plain calls; no window has process 0.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        process == GetCurrentProcessId()
    }
}

/// Only one menu at a time.
#[derive(Default)]
pub struct Gate(Cell<bool>);

impl Gate {
    /// None = a menu is already open; it closes now.
    pub fn enter(&self) -> Option<Pass<'_>> {
        if self.0.replace(true) {
            // SAFETY: this thread shows the menu.
            let _ = unsafe { EndMenu() };
            return None;
        }
        Some(Pass(self))
    }
}

pub struct Pass<'a>(&'a Gate);

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.0 .0.set(false);
    }
}

/// The texts of a menu, top to bottom, for the tests.
#[cfg(test)]
fn texts(menu: HMENU) -> Vec<String> {
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuStringW, MF_BYPOSITION};
    // SAFETY: plain calls on our own menu.
    unsafe {
        (0..GetMenuItemCount(Some(menu)))
            .map(|at| {
                let mut text = [0u16; 128];
                let length = GetMenuStringW(menu, at as u32, Some(&mut text), MF_BYPOSITION);
                String::from_utf16_lossy(&text[..length.max(0) as usize])
            })
            .filter(|text| !text.is_empty())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Mic;

    fn look(lang: &str) -> TrayLook {
        let mic =
            |id: &str, is_default| Mic { id: id.into(), name: format!("{id} & co"), is_default, bluetooth: false };
        TrayLook {
            lang: lang.into(),
            hotkey: "f8".into(),
            mics: vec![mic("a", true), mic("b", false)],
            mic_id: Some("gone".into()),
            mic_name: Some("Headset".into()),
            recording: true,
            ..Default::default()
        }
    }

    #[test]
    fn both_languages_build_the_same_menu() {
        let (english, commands) = build(&look("en")).unwrap();
        let (arabic, same) = build(&look("ar")).unwrap();
        assert_eq!(commands, same);
        let (english, arabic) = (texts(english.handle), texts(arabic.handle));
        assert_eq!(english.len(), 9);
        assert_eq!(arabic.len(), 9);
        assert_eq!(english[0], "Stop and write\tF8");
        assert!(arabic.iter().all(|text| text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c))), "{arabic:?}");
        assert_eq!(commands.last(), Some(&TrayCommand::Quit));
        assert!(commands.contains(&TrayCommand::SetMic(Some("b".into()))));
    }

    #[test]
    fn microphones_show_the_default_and_the_missing_one() {
        let mut b = Builder { commands: vec![], rtl: false };
        let menu = b.microphones(&look("en"), Lang::En).unwrap();
        let expected = ["Windows default: a && co", "a && co", "b && co", "Headset (not connected)"];
        assert_eq!(texts(menu.handle), expected);
    }
}
