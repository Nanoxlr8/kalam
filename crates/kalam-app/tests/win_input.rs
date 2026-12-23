//! The hotkey thread on a real desktop: keys are pressed with SendInput, and an edit box sees what is left of them.
//! One test at a time, because there is only one keyboard: `cargo test --test win_input -- --ignored --test-threads=1`.
#![cfg(windows)]
use kalam_app::input::{Hotkeys, InputEvent, InputThread, KeyProblem, OWN_KEYS};
use kalam_core::orchestrator::HotkeyId::*;
use std::mem::size_of;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const F8: u16 = 0x77;
const F9: u16 = 0x78;
const SPACE: u16 = 0x20;
const LCTRL: u16 = 0xA2;
const RCTRL: u16 = 0xA3;
const LSHIFT: u16 = 0xA0;
const LALT: u16 = 0xA4;
const LWIN: u16 = 0x5B;

fn send(input: INPUT) {
    assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1, "SendInput: {}", unsafe {
        GetLastError().0
    });
}

fn key(vk: u16, up: bool, tag: usize) {
    let extended = matches!(vk, RCTRL | LWIN);
    let mut flags = if extended { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    let scan = unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) } as u16;
    let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: tag };
    send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
}

fn down(vk: u16) {
    key(vk, false, 0);
}

fn up(vk: u16) {
    key(vk, true, 0);
}

fn tap(vk: u16) {
    down(vk);
    up(vk);
}

fn side_button(up: bool) {
    let flags = if up { MOUSEEVENTF_XUP } else { MOUSEEVENTF_XDOWN };
    let mi = MOUSEINPUT { mouseData: XBUTTON1.into(), dwFlags: flags, ..Default::default() };
    send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } });
}

/// Lets the window work for a while.
fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

struct Rig {
    input: InputThread,
    events: Receiver<InputEvent>,
    edit: HWND,
}

impl Rig {
    fn next(&self) -> InputEvent {
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            pump(1);
            if let Ok(event) = self.events.try_recv() {
                return event;
            }
            assert!(Instant::now() < end, "nothing happened");
        }
    }

    #[track_caller]
    fn nothing(&self, ms: u64) {
        pump(ms);
        let event = self.events.try_recv();
        assert!(event.is_err(), "{event:?}");
    }

    fn text(&self) -> String {
        pump(60);
        let mut buffer = [0u16; 256];
        let length = unsafe { GetWindowTextW(self.edit, &mut buffer) } as usize;
        let _ = unsafe { SetWindowTextW(self.edit, w!("")) };
        String::from_utf16_lossy(&buffer[..length])
    }

    fn set(&self, dictate: &str, paste_last: &str, edit_selection: &str) {
        self.input.set_hotkeys(names(dictate, paste_last, edit_selection));
        pump(150);
    }

    /// A press and a release after `ms`, with the delay until each is reported.
    #[track_caller]
    fn hold(&self, vk: u16, ms: u64) -> (Duration, Duration) {
        let pressed = Instant::now();
        down(vk);
        let event = self.next();
        let InputEvent::Down(id, at) = event else { panic!("{event:?}") };
        let first = at.saturating_duration_since(pressed);
        self.nothing(ms);
        let released = Instant::now();
        up(vk);
        let event = self.next();
        let InputEvent::Up(same, at) = event else { panic!("{event:?}") };
        assert_eq!(id, same);
        (first, at.saturating_duration_since(released))
    }
}

fn names(dictate: &str, paste_last: &str, edit_selection: &str) -> Hotkeys {
    Hotkeys { dictate: dictate.into(), paste_last: paste_last.into(), edit_selection: edit_selection.into() }
}

/// A window with an edit box and a menu bar, in front.
fn window() -> HWND {
    unsafe {
        let menu = CreateMenu().unwrap();
        AppendMenuW(menu, MF_STRING, 1, w!("&File")).unwrap();
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
        let frame = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("#32770"),
            w!("Kalam keys"),
            style,
            50,
            50,
            500,
            200,
            None,
            Some(menu),
            None,
            None,
        );
        let frame = frame.unwrap();
        let style = WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_MULTILINE as u32);
        let edit =
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), None, style, 0, 0, 480, 120, Some(frame), None, None, None);
        let edit = edit.unwrap();
        // A click brings it to the front wherever the focus was.
        let mut place = RECT::default();
        GetWindowRect(edit, &mut place).unwrap();
        SetCursorPos(place.left + 50, place.top + 50).unwrap();
        for flags in [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP] {
            pump(100);
            send(INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } },
            });
        }
        let _ = SetForegroundWindow(frame);
        let _ = SetFocus(Some(edit));
        pump(300);
        edit
    }
}

#[test]
#[ignore = "presses keys and clicks on the desktop"]
fn hotkeys_on_a_real_desktop() {
    let edit = window();
    let (tell, events) = channel();
    let spawned = Instant::now();
    let input = InputThread::spawn(names("f8", "shift+f8", "ctrl+f8"), move |event| drop(tell.send(event))).unwrap();
    assert!(spawned.elapsed() < Duration::from_millis(50));
    let rig = Rig { input, events, edit };
    pump(300);
    tap(0x41);
    let typed = rig.text();
    assert_eq!(typed, "a", "the test window has the keyboard");

    println!("== hold and release");
    let mut times: Vec<(Duration, Duration)> = (0..20).map(|i| rig.hold(F8, 20 + i * 5)).collect();
    times.sort_by_key(|(_, release)| *release);
    println!("press {:?}, release median {:?}, worst {:?}", times[10].0, times[10].1, times[19].1);
    assert!(times[19].1 < Duration::from_millis(60), "{times:?}");

    println!("== a held key repeats, and that is still one press");
    down(F8);
    assert!(matches!(rig.next(), InputEvent::Down(Dictate, _)));
    for _ in 0..20 {
        down(F8);
        pump(10);
    }
    rig.nothing(50);
    up(F8);
    assert!(matches!(rig.next(), InputEvent::Up(Dictate, _)));

    println!("== modifiers");
    for (modifier, id) in [(LSHIFT, PasteLast), (LCTRL, EditSelection)] {
        down(modifier);
        down(F8);
        assert!(matches!(rig.next(), InputEvent::Down(got, _) if got == id));
        up(modifier);
        rig.nothing(80);
        up(F8);
        assert!(matches!(rig.next(), InputEvent::Up(got, _) if got == id));
    }
    assert_eq!(rig.text(), "", "the app sees nothing of it");

    println!("== two hundred quick presses");
    for i in 0..200u64 {
        tap(F8);
        pump(16 + i % 5);
    }
    pump(100);
    let all: Vec<_> = rig.events.try_iter().collect();
    println!("{} events", all.len());
    assert!(all.chunks(2).all(|pair| matches!(pair, [InputEvent::Down(..), InputEvent::Up(..)])), "{all:?}");
    assert!(all.len() >= 398, "{}", all.len());

    println!("== check");
    assert_eq!(rig.input.check("f8", Dictate), None);
    assert_eq!(rig.input.check("f8", PasteLast), Some(KeyProblem::Duplicate));
    assert_eq!(rig.input.check("f12", Dictate), Some(KeyProblem::Reserved));
    assert_eq!(rig.input.check("a", Dictate), Some(KeyProblem::TypesText));
    assert_eq!(rig.input.check("ctrl+shift+f9", Dictate), None);
    unsafe { RegisterHotKey(None, 1, MOD_CONTROL | MOD_SHIFT, F9.into()) }.unwrap();
    assert_eq!(rig.input.check("ctrl+shift+f9", Dictate), Some(KeyProblem::InUse));

    println!("== a key another program has");
    rig.set("f8", "", "ctrl+shift+f9");
    assert_eq!(rig.next(), InputEvent::Unavailable(EditSelection, KeyProblem::InUse));
    unsafe { UnregisterHotKey(None, 1) }.unwrap();
    rig.set("f8", "", "ctrl+shift+f9");
    down(LCTRL);
    down(LSHIFT);
    tap(F9);
    up(LSHIFT);
    up(LCTRL);
    assert!(matches!(rig.next(), InputEvent::Down(EditSelection, _)));
    assert!(matches!(rig.next(), InputEvent::Up(EditSelection, _)));

    println!("== Esc");
    tap(0x1B);
    rig.nothing(50);
    rig.input.grab_esc(true);
    pump(50);
    tap(0x1B);
    assert_eq!(rig.next(), InputEvent::Esc);
    rig.input.grab_esc(false);
    pump(50);
    tap(0x1B);
    rig.nothing(50);

    println!("== ctrl+win+space: {:?}", rig.input.check("ctrl+win+space", Dictate));
    println!("== ctrl+shift+space, let go in the usual order");
    rig.set("ctrl+shift+space", "", "");
    down(LCTRL);
    down(LSHIFT);
    down(SPACE);
    assert!(matches!(rig.next(), InputEvent::Down(Dictate, _)));
    up(LCTRL);
    down(SPACE);
    pump(30);
    up(LSHIFT);
    for _ in 0..5 {
        down(SPACE);
        pump(10);
    }
    rig.nothing(30);
    up(SPACE);
    assert!(matches!(rig.next(), InputEvent::Up(Dictate, _)));
    tap(SPACE);
    assert_eq!(rig.text(), " ", "no space leaks while the key is held, and afterwards it types again");

    println!("== win+f9 opens no Start menu");
    rig.set("win+f9", "", "");
    down(LWIN);
    down(F9);
    assert!(matches!(rig.next(), InputEvent::Down(Dictate, _)));
    up(F9);
    up(LWIN);
    assert!(matches!(rig.next(), InputEvent::Up(Dictate, _)));
    pump(700);
    tap(0x43);
    assert_eq!(rig.text(), "c", "the window still has the keyboard");

    println!("== alt+f9 opens no menu");
    rig.set("alt+f9", "", "");
    down(LALT);
    down(F9);
    assert!(matches!(rig.next(), InputEvent::Down(Dictate, _)));
    up(F9);
    up(LALT);
    assert!(matches!(rig.next(), InputEvent::Up(Dictate, _)));
    pump(50);
    let mut gui = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(0, &mut gui) }.unwrap();
    assert!(gui.flags & GUI_INMENUMODE == GUITHREADINFO_FLAGS(0), "the menu bar took the keyboard");
    tap(0x42);
    assert_eq!(rig.text(), "b");

    println!("== right Ctrl");
    rig.set("right ctrl", "", "");
    let (_, release) = rig.hold(RCTRL, 300);
    println!("release after {release:?}");
    down(LCTRL);
    up(LCTRL);
    rig.nothing(50);
    down(RCTRL);
    down(0x41);
    up(0x41);
    up(RCTRL);
    assert!(matches!(rig.next(), InputEvent::Down(Dictate, _)));
    assert_eq!(rig.next(), InputEvent::TakeBack(Dictate));
    assert!(matches!(rig.next(), InputEvent::Up(Dictate, _)));
    key(RCTRL, false, OWN_KEYS);
    key(RCTRL, true, OWN_KEYS);
    rig.nothing(50);

    println!("== side button");
    rig.set("mouse4", "", "");
    side_button(false);
    assert!(matches!(rig.next(), InputEvent::Down(Dictate, _)));
    rig.nothing(200);
    side_button(true);
    assert!(matches!(rig.next(), InputEvent::Up(Dictate, _)));

    println!("== choosing a key");
    rig.set("f8", "", "");
    let choose = |press: &dyn Fn()| {
        rig.input.capture_next();
        pump(100);
        press();
        match rig.next() {
            InputEvent::Captured(name) => name,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(choose(&|| tap(F8)).as_deref(), Some("f8"));
    assert_eq!(rig.input.check("f8", Dictate), None);
    rig.hold(F8, 30);
    let combo = || {
        down(LCTRL);
        down(LSHIFT);
        tap(F9);
        up(LSHIFT);
        up(LCTRL);
    };
    assert_eq!(choose(&combo).as_deref(), Some("ctrl+shift+f9"));
    assert_eq!(choose(&|| tap(RCTRL)).as_deref(), Some("right ctrl"));
    let button = || {
        side_button(false);
        side_button(true);
    };
    assert_eq!(choose(&button).as_deref(), Some("mouse4"));
    assert_eq!(choose(&|| tap(0x1B)), None);

    println!("== a key another program holds can still be seen");
    unsafe { RegisterHotKey(None, 1, HOT_KEY_MODIFIERS(0), F9.into()) }.unwrap();
    assert_eq!(choose(&|| tap(F9)).as_deref(), Some("f9"));
    unsafe { UnregisterHotKey(None, 1) }.unwrap();

    println!("== pause");
    rig.input.pause(true);
    pump(100);
    tap(F8);
    rig.nothing(80);
    rig.input.pause(false);
    pump(100);
    rig.hold(F8, 30);

    println!("== the thread lets go of everything at the end");
    let Rig { input, events, .. } = rig;
    drop(input);
    let end = Instant::now() + Duration::from_secs(2);
    while events.recv_timeout(Duration::from_millis(100)) != Err(std::sync::mpsc::RecvTimeoutError::Disconnected) {
        assert!(Instant::now() < end, "the thread is still there");
    }
    unsafe { RegisterHotKey(None, 1, HOT_KEY_MODIFIERS(0), F8.into()) }.unwrap();
}

#[test]
#[ignore = "locks the PC"]
fn zz_locking_the_pc_is_noticed() {
    let (tell, events) = channel();
    let _input = InputThread::spawn(names("f8", "", ""), move |event| drop(tell.send(event))).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    windows_core::link!("user32.dll" "system" fn LockWorkStation() -> windows_core::BOOL);
    unsafe { LockWorkStation() }.ok().unwrap();
    assert_eq!(events.recv_timeout(Duration::from_secs(10)), Ok(InputEvent::Locked));
}
