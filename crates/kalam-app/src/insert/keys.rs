//! Pressing keys for the user. Works with any keyboard layout, including Arabic: shortcuts are sent as key positions and
//! text as characters.
use super::rules::{Chord, Press};
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Marks our own key presses (`dwExtraInfo`), so the hotkey code can tell them from the user's.
pub const TAG: usize = 0x4B41_4C4D;

/// Not assigned to any key. Pressed between Alt or Win and their release, it keeps the menu bar and the Start menu shut, and
/// stops Ctrl+Shift and Alt+Shift from switching the keyboard language.
const MASK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
const MODIFIERS: [VIRTUAL_KEY; 8] = [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN];
/// Keys that write something: letters, digits, signs, the number pad, space, Enter, Backspace, Delete.
const WRITING: [std::ops::RangeInclusive<u16>; 7] = [0x08..=0x08, 0x0D..=0x0D, 0x20..=0x20, 0x2E..=0x2E, 0x30..=0x5A, 0x60..=0x6F, 0xBA..=0xE2];

fn event(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: TAG } } }
}

/// `layout`: the one the target uses. Browsers and VS Code look at the position of the key, so it is always filled in.
fn key(vk: VIRTUAL_KEY, up: bool, layout: HKL) -> INPUT {
    // SAFETY: a pure lookup.
    let scan = unsafe { MapVirtualKeyExW(u32::from(vk.0), MAPVK_VK_TO_VSC_EX, Some(layout)) } & 0xFF;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if matches!(vk, VK_INSERT | VK_DELETE | VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    event(vk, scan as u16, flags)
}

/// True says only that Windows took the events, not that the app got them.
fn send(events: &[INPUT]) -> bool {
    // SAFETY: the slice is valid and the size is that of its elements.
    unsafe { SendInput(events, size_of::<INPUT>() as i32) as usize == events.len() }
}

/// An empty mouse event. It makes us the program that received input last, which Windows wants to see before it lets a
/// program bring a window to the front.
pub fn claim_input() {
    send(&[INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwExtraInfo: TAG, ..Default::default() } } }]);
}

pub fn layout_of(thread: u32) -> HKL {
    // SAFETY: a plain query; an unknown thread gives an empty layout, which means the default one.
    unsafe { GetKeyboardLayout(thread) }
}

pub fn tap(vk: VIRTUAL_KEY, layout: HKL) -> bool {
    send(&[key(vk, false, layout), key(vk, true, layout)])
}

pub fn backspace(times: usize, layout: HKL) -> bool {
    (0..times).all(|_| tap(VK_BACK, layout))
}

fn parts(chord: Chord) -> (VIRTUAL_KEY, VIRTUAL_KEY) {
    match chord {
        Chord::CtrlV => (VK_LCONTROL, VK_V),
        Chord::ShiftInsert => (VK_LSHIFT, VK_INSERT),
    }
}

/// Presses the paste keys but keeps the modifier down: some programs look at it late. Follow with [`release_chord`].
pub fn press_chord(chord: Chord, layout: HKL) -> bool {
    let (modifier, letter) = parts(chord);
    send(&[key(modifier, false, layout), key(letter, false, layout), key(letter, true, layout)])
}

pub fn release_chord(chord: Chord, layout: HKL) {
    send(&[key(parts(chord).0, true, layout)]);
}

pub fn ctrl_with(letter: VIRTUAL_KEY, layout: HKL) -> bool {
    let ctrl = |up| key(VK_LCONTROL, up, layout);
    send(&[ctrl(false), key(letter, false, layout), key(letter, true, layout), ctrl(true)])
}

/// One batch of typed text.
pub fn press(batch: &[Press], enter_sends: bool, layout: HKL) -> bool {
    let mut events = Vec::with_capacity(batch.len() * 4);
    for press in batch {
        match *press {
            Press::Unit(unit) => {
                events.push(event(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE));
                events.push(event(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
            Press::Tab => events.extend([key(VK_TAB, false, layout), key(VK_TAB, true, layout)]),
            Press::LineBreak => {
                let enter = [key(VK_RETURN, false, layout), key(VK_RETURN, true, layout)];
                if enter_sends {
                    events.push(key(VK_LSHIFT, false, layout));
                    events.extend(enter);
                    events.push(key(VK_LSHIFT, true, layout));
                } else {
                    events.extend(enter);
                }
            }
        }
    }
    send(&events)
}

// ------------------------------------------------------------------ what the user holds down

fn is_down(vk: u16) -> bool {
    // SAFETY: a plain query.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

fn held(harmless: &[VIRTUAL_KEY]) -> Vec<VIRTUAL_KEY> {
    MODIFIERS.into_iter().filter(|vk| !harmless.contains(vk) && is_down(vk.0)).collect()
}

/// Modifiers that do no harm to a shortcut because they are part of it.
pub fn harmless(chord: Chord) -> [VIRTUAL_KEY; 2] {
    match chord {
        Chord::CtrlV => [VK_LCONTROL, VK_RCONTROL],
        Chord::ShiftInsert => [VK_LSHIFT, VK_RSHIFT],
    }
}

fn lift(keys: &[VIRTUAL_KEY]) {
    let layout = HKL::default();
    let mut events = vec![event(MASK, 0, KEYBD_EVENT_FLAGS(0)), event(MASK, 0, KEYEVENTF_KEYUP)];
    events.extend(keys.iter().map(|vk| key(*vk, true, layout)));
    send(&events);
}

/// Ctrl+V with Shift still down is another shortcut. Gives the user a moment to let go of the hotkey, then lets go for them.
/// False: they keep a key down on purpose. `wait` must keep the clipboard window alive.
pub fn free_modifiers(harmless: &[VIRTUAL_KEY], patience: Duration, mut wait: impl FnMut(Duration)) -> bool {
    const STEP: Duration = Duration::from_millis(5);
    let mut waited = Duration::ZERO;
    while !held(harmless).is_empty() && waited < patience {
        wait(STEP);
        waited += STEP;
    }
    let still = held(harmless);
    if still.is_empty() {
        return true;
    }
    lift(&still);
    // A key that is really held repeats and comes back down within moments.
    wait(Duration::from_millis(35));
    waited = Duration::ZERO;
    while !held(harmless).is_empty() {
        if waited > Duration::from_millis(850) {
            return false;
        }
        wait(STEP);
        waited += STEP;
    }
    true
}

// ------------------------------------------------------------------ is the user typing?

/// Writing keys pressed since [`Typing::watch`]. Windows remembers for each key whether it went down since it was last
/// asked, so this needs neither a hook nor a list of what was typed.
#[derive(Default)]
pub struct Typing {
    /// Down at the start: part of the hotkey, and repeating.
    held: Vec<u16>,
}

impl Typing {
    pub fn watch() -> Typing {
        // SAFETY: a plain query; asking resets the "went down" bit.
        let held = WRITING.into_iter().flatten().filter(|vk| unsafe { GetAsyncKeyState(i32::from(*vk)) } < 0);
        Typing { held: held.collect() }
    }

    /// Asking also resets it.
    pub fn happened(&mut self) -> bool {
        let mut any = false;
        for vk in WRITING.into_iter().flatten() {
            // SAFETY: a plain query.
            let state = unsafe { GetAsyncKeyState(i32::from(vk)) };
            any |= state != 0 && !self.held.contains(&vk);
        }
        any
    }
}
