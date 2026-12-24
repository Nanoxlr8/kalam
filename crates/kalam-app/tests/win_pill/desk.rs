//! The pill next to other programs: it must never take the focus, and cost nothing while it rests.
use crate::shots::screen;
use kalam_app::capture::Mic;
use kalam_app::pill::{Moved, Pill, PillLook};
use kalam_app::tray::{Tray, TrayCommand, TrayLook};
use kalam_core::orchestrator::PillButton::{self, *};
use kalam_core::orchestrator::{PillMessage, PillModel, PillPhase};
use std::cell::RefCell;
use std::process::{Child, Command};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
    MOUSE_EVENT_FLAGS, VIRTUAL_KEY, VK_ESCAPE, VK_F11,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, MsgWaitForMultipleObjects,
    PeekMessageW, SendMessageW, SetCursorPos, SetForegroundWindow, SystemParametersInfoW, GUITHREADINFO, MSG,
    PM_REMOVE, QS_ALLINPUT, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, WM_CLOSE, WM_GETTEXT,
};

const EM_GETSEL: u32 = 0xB0;

/// Runs the message loop, asleep between messages like the real program. Returns how many messages came.
fn pump(time: Duration) -> u32 {
    let end = Instant::now() + time;
    let mut count = 0;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return count;
        }
        // SAFETY: an ordinary message loop.
        unsafe {
            MsgWaitForMultipleObjects(None, false, left.as_millis() as u32 + 1, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                count += 1;
                DispatchMessageW(&message);
            }
        }
    }
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn send(input: INPUT) {
    // SAFETY: one complete input.
    assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
}

fn key(key: VIRTUAL_KEY, letter: u16) {
    for up in [false, true] {
        let mut flags = if letter != 0 { KEYEVENTF_UNICODE } else { Default::default() };
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let ki = KEYBDINPUT { wVk: key, wScan: letter, dwFlags: flags, ..Default::default() };
        send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
    }
}

fn write(text: &str) {
    text.encode_utf16().for_each(|letter| key(VIRTUAL_KEY(0), letter));
}

fn mouse(flags: MOUSE_EVENT_FLAGS) {
    let mi = MOUSEINPUT { dwFlags: flags, ..Default::default() };
    send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } });
}

fn point(x: i32, y: i32) {
    // SAFETY: plain call.
    unsafe { SetCursorPos(x, y) }.expect("mouse");
}

fn click() {
    mouse(MOUSEEVENTF_LEFTDOWN);
    pump(ms(40));
    mouse(MOUSEEVENTF_LEFTUP);
    pump(ms(80));
}

fn frame(window: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: plain call.
    unsafe { GetWindowRect(window, &mut rect) }.expect("window");
    rect
}

fn fills_the_screen(window: HWND) -> bool {
    let mut at = RECT::default();
    // SAFETY: plain calls. While windows change places there may be none in front.
    let found = unsafe { GetWindowRect(window, &mut at) }.is_ok();
    // SAFETY: plain calls.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    found && at.left <= 0 && at.top <= 0 && at.right >= width && at.bottom >= height
}

fn middle(window: HWND) -> POINT {
    let r = frame(window);
    POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }
}

fn is_visible(window: HWND) -> bool {
    // SAFETY: plain call.
    unsafe { IsWindowVisible(window) }.as_bool()
}

fn work_area() -> RECT {
    let mut area = RECT::default();
    // SAFETY: fills one RECT.
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&mut area as *mut RECT).cast()), Default::default()) }
        .expect("work area");
    area
}

fn shoot(name: &str) {
    // SAFETY: plain calls.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    screen(0, 0, width, height).send(name);
}

/// The lower middle of the screen, where the pill is.
fn shoot_pill(name: &str) {
    let area = work_area();
    screen((area.left + area.right) / 2 - 260, area.bottom - 190, 520, 190).send(name);
}

fn cpu_time() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: four results of our own process.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) }.expect("times");
    let ticks = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

fn private_memory() -> f64 {
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let out = (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>();
    // SAFETY: the structure is as large as we say.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), out, size) }.expect("memory");
    memory.PrivateUsage as f64 / 1e6
}

struct Notepad {
    process: Child,
    window: HWND,
    edit: HWND,
}

/// Everything a program notices when the focus moves away.
#[derive(Debug, PartialEq)]
struct Focus {
    front: HWND,
    control: HWND,
    caret: isize,
}

impl Notepad {
    fn open() -> Notepad {
        // SAFETY: plain call. The tests measure in real pixels, like the pill.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let process = Command::new("notepad.exe").spawn().expect("Notepad");
        let mut notepad = Notepad { process, window: HWND::default(), edit: HWND::default() };
        for _ in 0..100 {
            pump(ms(100));
            // SAFETY: plain calls.
            unsafe {
                let Ok(window) = FindWindowW(w!("Notepad"), None) else { continue };
                let Ok(edit) = FindWindowExW(Some(window), None, w!("Edit"), PCWSTR::null()) else { continue };
                let _ = SetForegroundWindow(window);
                pump(ms(300));
                if GetForegroundWindow() == window {
                    (notepad.window, notepad.edit) = (window, edit);
                    return notepad;
                }
            }
        }
        panic!("Notepad did not come to the front");
    }

    fn focus(&self) -> Focus {
        // SAFETY: plain calls on a window of another program.
        unsafe {
            let thread = GetWindowThreadProcessId(self.window, None);
            let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
            GetGUIThreadInfo(thread, &mut info).expect("focus");
            let caret = SendMessageW(self.edit, EM_GETSEL, None, None).0;
            Focus { front: GetForegroundWindow(), control: info.hwndFocus, caret }
        }
    }

    fn text(&self) -> String {
        let mut text = [0u16; 512];
        let (room, out) = (WPARAM(text.len()), LPARAM(text.as_mut_ptr() as isize));
        // SAFETY: Windows copies the text between the programs, at most as much as fits.
        let length = unsafe { SendMessageW(self.edit, WM_GETTEXT, Some(room), Some(out)) }.0;
        String::from_utf16_lossy(&text[..length as usize])
    }
}

impl Drop for Notepad {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

type Heard<T> = Rc<RefCell<Vec<T>>>;

fn pill() -> (Pill, Heard<PillButton>, Heard<Moved>) {
    let (buttons, moves): (Heard<PillButton>, Heard<Moved>) = Default::default();
    let (to_buttons, to_moves) = (buttons.clone(), moves.clone());
    let look = PillLook { lang: "en".into(), theme: "dark".into(), hotkey: "f8".into(), ..Default::default() };
    let pill = Pill::create(look, move |b| to_buttons.borrow_mut().push(b), move |m| to_moves.borrow_mut().push(m));
    (pill.expect("pill"), buttons, moves)
}

fn idle() -> PillModel {
    PillModel { visible: true, buttons: vec![Main, NextMode, OpenWindow], ..Default::default() }
}

fn listening(preview: &str) -> PillModel {
    PillModel {
        phase: PillPhase::Listening,
        target: "Notepad".into(),
        preview: preview.into(),
        buttons: vec![Main, Cancel],
        since: Some(ms(1000)),
        locked: true,
        ..idle()
    }
}

/// Talks for a while: a level every 33 ms, a new word every 150.
fn talk(pill: &Pill, words: &str, time: Duration) {
    let begin = Instant::now();
    let words: Vec<&str> = words.split(' ').collect();
    let mut said = 0;
    while begin.elapsed() < time {
        let t = begin.elapsed().as_secs_f32();
        pill.set_level(((t * 9.0).sin() * 0.35 + (t * 23.0).sin() * 0.25 + 0.55).clamp(0.05, 1.0), true);
        let now = ((t / 0.15) as usize).min(words.len());
        if now != said {
            said = now;
            pill.set_model(&listening(&words[..said].join(" ")), ms(1000 + (t * 1000.0) as u64));
        }
        pump(ms(33));
    }
}

#[test]
fn desk_1_the_pill_leaves_the_focus_alone() {
    let notepad = Notepad::open();
    write("hello");
    pump(ms(300));
    assert_eq!(notepad.text(), "hello");
    let focus = notepad.focus();
    let before = private_memory();
    let (pill, buttons, moves) = pill();
    let window = pill.window();
    assert!(!is_visible(window), "nothing is shown before the first model");

    // At rest: bottom centre, above the taskbar.
    pill.set_model(&idle(), ms(0));
    pump(ms(600));
    let area = work_area();
    let rest = frame(window);
    assert!(is_visible(window));
    assert!((rest.left + rest.right - area.left - area.right).abs() <= 2, "{rest:?} in {area:?}");
    assert!(rest.bottom <= area.bottom + 4 && rest.bottom > area.bottom - 40, "{rest:?} in {area:?}");
    assert_eq!(notepad.focus(), focus, "after showing");
    println!("private memory of the pill at rest: {:.1} MB", private_memory() - before);
    shoot_pill("desk-idle");

    // The mouse comes: it opens. The first button dictates.
    let at = middle(window);
    point(at.x, at.y);
    pump(ms(900));
    let open = frame(window);
    assert!(open.right - open.left > 2 * (rest.right - rest.left), "{open:?}");
    shoot_pill("desk-hover");
    point(open.left + 35, middle(window).y);
    pump(ms(900));
    shoot_pill("desk-tip");
    click();
    assert_eq!(buttons.take(), [Main]);
    assert_eq!(notepad.focus(), focus, "after a click");

    // Talking, with words, at full speed.
    pill.take_stats();
    let cpu = cpu_time();
    let begin = Instant::now();
    let words = "ابعت الـ invoice للـ client النهارده وقوله إن الـ VAT اتحسب على المبلغ كله زي ما اتفقنا";
    talk(&pill, words, ms(3000));
    let stats = pill.take_stats();
    let seconds = begin.elapsed().as_secs_f32();
    println!(
        "listening: {:.0} pictures a second, {:.2} ms each, slowest {:.2} ms, {:.1} % of a core",
        stats.frames as f32 / seconds,
        stats.total_ms / stats.frames as f32,
        stats.slowest_ms,
        (cpu_time() - cpu).as_secs_f32() / seconds * 100.0
    );
    shoot_pill("desk-listening");
    assert!(stats.frames > 30, "{stats:?}");
    assert!(stats.total_ms / stats.frames as f32 <= 8.0, "{stats:?}");
    let talking = frame(window);
    point(talking.left + 17 + 20, talking.bottom - 17 - 20);
    pump(ms(200));
    click();
    assert_eq!(buttons.take(), [Cancel]);
    assert_eq!(notepad.focus(), focus, "after cancelling");

    // It makes way for the caret, and comes back.
    let caret = [middle(window).x, talking.bottom - 60, middle(window).x + 1, talking.bottom - 40];
    pill.set_caret(Some(caret));
    pump(ms(900));
    assert!(frame(window).bottom - 10 < caret[1], "{:?} covers {caret:?}", frame(window));
    let mut working = listening(words);
    working.phase = PillPhase::Working;
    pill.set_model(&working, ms(4000));
    pump(ms(700));
    shoot("desk-working");
    let done = PillMessage::Inserted { words: 14, ms: 430.0, verified: true };
    pill.set_model(&PillModel { phase: PillPhase::Done, message: done, ..idle() }, ms(4400));
    pump(ms(700));
    point(200, 200);
    pill.set_model(&idle(), ms(6000));
    pump(ms(900));
    assert_eq!(frame(window), rest, "back at rest in its first place");

    // Dragging.
    let from = middle(window);
    point(from.x, from.y);
    mouse(MOUSEEVENTF_LEFTDOWN);
    for step in 1..=20 {
        point(from.x - 15 * step, from.y - 20 * step);
        // The last step and letting go come together.
        if step < 20 {
            pump(ms(10));
        }
    }
    mouse(MOUSEEVENTF_LEFTUP);
    pump(ms(100));
    point(200, 200);
    pump(ms(900));
    let moved = moves.take();
    let [Moved { pos: Some([x, y]), places }] = moved.as_slice() else { panic!("{moved:?}") };
    assert_eq!(places.len(), 1, "{places:?}");
    let now = middle(window);
    assert!((now.x - from.x + 300).abs() < 4 && (now.y - from.y + 400).abs() < 6, "{now:?} from {from:?}");
    assert!((x - now.x).abs() < 4 && (y - now.y).abs() < 6);
    assert!(buttons.take().is_empty(), "a drag is not a click");
    assert_eq!(notepad.focus(), focus, "after dragging");
    pill.reset_position();
    pump(ms(900));
    assert_eq!(frame(window), rest);

    // A tool that closes windows does not get rid of it.
    // SAFETY: our own window.
    unsafe { SendMessageW(window, WM_CLOSE, None, None) };
    assert!(is_visible(window));

    // At rest it costs nothing.
    pump(ms(500));
    pill.take_stats();
    let cpu = cpu_time();
    let messages = pump(ms(10_000));
    let used = cpu_time() - cpu;
    println!("idle for 10 s: {used:?} of processor time, {messages} messages, {:?}", pill.take_stats());
    assert!(used < ms(50), "{used:?}");
    println!("private memory of the pill after use: {:.1} MB", private_memory() - before);

    write(" world");
    pump(ms(300));
    assert_eq!(notepad.text(), "hello world");
}

#[test]
fn desk_2_menu_from_the_pill() {
    let notepad = Notepad::open();
    write("menu");
    pump(ms(300));
    let focus = notepad.focus();
    let (pill, buttons, _moves) = pill();
    let chosen: Heard<TrayCommand> = Default::default();
    let to_chosen = chosen.clone();
    let mic = |name: &str, is_default| Mic { id: name.into(), name: name.into(), is_default, bluetooth: false };
    let look = |lang: &str| TrayLook {
        lang: lang.into(),
        theme: "dark".into(),
        hotkey: "f8".into(),
        mics: vec![mic("Microphone Array (Realtek)", true), mic("Headset", false)],
        autostart: true,
        ..Default::default()
    };
    let tray = Tray::create(look("en"), move |c| to_chosen.borrow_mut().push(c)).expect("tray");
    pill.set_model(&idle(), ms(0));
    pump(ms(600));
    println!("tray icon taken: {}", tray.is_there());
    assert!(tray.is_there());

    /// What happens while this thread waits inside the menu.
    fn meanwhile(name: &'static str, act: impl FnOnce(RECT) + Send + 'static) -> std::thread::JoinHandle<isize> {
        std::thread::spawn(move || {
            // SAFETY: plain calls.
            unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                std::thread::sleep(ms(900));
                let menu = FindWindowW(w!("#32768"), None).expect("menu");
                shoot(name);
                act(frame(menu));
                menu.0 as isize
            }
        })
    }

    let at = middle(pill.window());
    let open = |act: std::thread::JoinHandle<isize>| {
        point(at.x, at.y);
        mouse(MOUSEEVENTF_RIGHTDOWN);
        mouse(MOUSEEVENTF_RIGHTUP);
        pump(ms(2000));
        let menu = HWND(act.join().expect("menu") as *mut _);
        assert!(!is_visible(menu), "the menu is closed");
        assert_eq!(notepad.focus(), focus, "after the menu");
    };
    open(meanwhile("desk-menu-en", |_| key(VK_ESCAPE, 0)));
    assert!(chosen.take().is_empty());
    tray.set(look("ar"));
    open(meanwhile("desk-menu-ar", |menu| {
        // The first item: start.
        point((menu.left + menu.right) / 2, menu.top + 14);
        mouse(MOUSEEVENTF_LEFTDOWN);
        mouse(MOUSEEVENTF_LEFTUP);
    }));
    assert_eq!(chosen.take(), [TrayCommand::Toggle]);
    open(meanwhile("desk-menu-outside", |_| {
        point(300, 500);
        mouse(MOUSEEVENTF_LEFTDOWN);
        mouse(MOUSEEVENTF_LEFTUP);
    }));
    assert!(chosen.take().is_empty() && buttons.take().is_empty());
    assert_eq!(notepad.text(), "menu");
}

#[test]
fn desk_3_hides_over_full_screen() {
    // SAFETY: plain call.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let edge = ["C:\\Program Files (x86)", "C:\\Program Files"]
        .map(|base| format!("{base}\\Microsoft\\Edge\\Application\\msedge.exe"))
        .into_iter()
        .find(|path| std::path::Path::new(path).exists());
    let Some(edge) = edge else {
        println!("no Edge here, full screen not tried");
        return;
    };
    let profile = std::env::temp_dir().join("kalam-pill-edge");
    let mut browser = Command::new(edge)
        .args(["--no-first-run", "--no-default-browser-check", "--new-window", "about:blank"])
        .arg(format!("--user-data-dir={}", profile.display()))
        .spawn()
        .expect("Edge");
    let in_front = || {
        let mut name = [0u16; 64];
        // SAFETY: the buffer is passed with its length.
        let length = unsafe { GetClassNameW(GetForegroundWindow(), &mut name) } as usize;
        String::from_utf16_lossy(&name[..length]).starts_with("Chrome_WidgetWin")
    };
    let mut waited = 0;
    while !in_front() && waited < 150 {
        pump(ms(200));
        waited += 1;
    }
    pump(ms(3000));
    let (pill, _buttons, _moves) = pill();
    pill.set_model(&idle(), ms(0));
    pump(ms(800));
    let window = pill.window();
    let normal = is_visible(window);
    // Edge can miss a key while it is still starting, so the pill is only judged once Edge has really changed.
    let turn = |wanted: bool| {
        let begin = Instant::now();
        while begin.elapsed() < ms(30_000) {
            key(VK_F11, 0);
            let pressed = Instant::now();
            while pressed.elapsed() < ms(5000) {
                pump(ms(50));
                // SAFETY: plain call.
                if fills_the_screen(unsafe { GetForegroundWindow() }) == wanted {
                    pump(ms(1500));
                    return;
                }
            }
            println!("Edge did not take F11");
        }
        shoot("desk-fullscreen");
        panic!("Edge did not change to full screen: {wanted}");
    };
    turn(true);
    let full = is_visible(window);
    shoot("desk-fullscreen");
    pill.set_model(&listening("the user presses the key"), ms(1500));
    pump(ms(600));
    let talking = is_visible(window);
    pill.set_model(&idle(), ms(3000));
    pump(ms(600));
    let after = is_visible(window);
    turn(false);
    let back = is_visible(window);
    let _ = browser.kill();
    let _ = browser.wait();
    let _ = Command::new("taskkill").args(["/f", "/im", "msedge.exe"]).output();
    assert_eq!([normal, full, talking, after, back], [true, false, true, false, true]);
}

#[test]
fn desk_4_the_tray_survives_explorer() {
    let tray = Tray::create(TrayLook { lang: "en".into(), hotkey: "f8".into(), ..Default::default() }, |_| {});
    let tray = tray.expect("tray");
    pump(ms(500));
    assert!(tray.is_there());
    let bar = |tray: &Tray| icon_place(tray.window());
    assert!(bar(&tray).is_some());
    let killed = Command::new("taskkill").args(["/f", "/im", "explorer.exe"]).output().expect("taskkill");
    println!("{}", String::from_utf8_lossy(&killed.stdout));
    pump(ms(3000));
    // SAFETY: plain call.
    if unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_err() {
        Command::new("cmd").args(["/c", "start", "explorer.exe"]).status().expect("Explorer");
    }
    let mut found = None;
    for _ in 0..60 {
        pump(ms(500));
        found = bar(&tray);
        if found.is_some() {
            break;
        }
    }
    println!("icon after the restart: {found:?}");
    assert!(found.is_some());
    tray.set(TrayLook { lang: "en".into(), recording: true, ..Default::default() });
    pump(ms(1500));
    shoot("desk-tray");
}

/// Where the taskbar shows the icon; None = it does not have it.
fn icon_place(window: HWND) -> Option<RECT> {
    use windows::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
    let icon = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    };
    // SAFETY: a complete structure.
    unsafe { Shell_NotifyIconGetRect(&icon) }.ok()
}
