//! Windows to type into, in a process of their own, and a small "Kalam" that does it.
//!
//! The helper process is this very test program, started again with `KALAM_HELPER` set. These tests press keys and move the
//! focus, so they only run when `KALAM_GUI_TESTS` is set.
#![allow(dead_code)]
use kalam_app::context::{win32, ContextReady, ContextThread, ReadOptions};
use kalam_app::insert::{keys, InsertDone, InsertRequest, InsertThread, ReplaceRequest};
use kalam_core::settings::InsertMethod;
use kalam_core::{InsertOutcome, JobId};
use std::cell::{Cell, RefCell};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::System::Memory::*;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// One test at a time has the desktop. None: not asked to run these.
pub fn desktop() -> Option<MutexGuard<'static, ()>> {
    static DESKTOP: Mutex<()> = Mutex::new(());
    if std::env::var_os("KALAM_GUI_TESTS").is_none() {
        eprintln!("skipped: KALAM_GUI_TESTS is not set");
        return None;
    }
    let guard = DESKTOP.lock().unwrap_or_else(PoisonError::into_inner);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    release_all();
    Some(guard)
}

pub fn wait_for(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + within;
    while !done() {
        assert!(Instant::now() < until, "waited in vain for {what}; in front: {:?}", win32::target_now().0);
        std::thread::sleep(ms(5));
    }
}

/// p50 and p95 for the log.
pub fn report(what: &str, times: &[f32]) {
    let mut sorted = times.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |share: f32| sorted[((sorted.len() - 1) as f32 * share).round() as usize];
    println!("TIMING {what}: n={} p50={:.1} ms p95={:.1} ms max={:.1} ms", sorted.len(), at(0.5), at(0.95), at(1.0));
}

// ------------------------------------------------------------------ Kalam

pub struct Kalam {
    pub context: ContextThread,
    pub insert: InsertThread,
    ready: Receiver<ContextReady>,
    done: Receiver<InsertDone>,
}

pub fn new_id() -> JobId {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Kalam {
    pub fn new() -> Kalam {
        let (on_ready, ready) = channel();
        let (on_done, done) = channel();
        Kalam {
            context: ContextThread::spawn(move |r| drop(on_ready.send(r))).unwrap(),
            insert: InsertThread::spawn(move |d| drop(on_done.send(d))).unwrap(),
            ready,
            done,
        }
    }

    pub fn look(&self, id: JobId) -> ContextReady {
        self.look_with(id, ReadOptions { text: true, ..ReadOptions::default() })
    }

    pub fn look_with(&self, id: JobId, options: ReadOptions) -> ContextReady {
        self.context.read(id, options);
        let ready = self.ready.recv_timeout(ms(1300)).expect("context must always answer");
        assert_eq!(ready.id, id);
        ready
    }

    /// Key-down, a short dictation, key-up.
    pub fn talk(&self) -> ContextReady {
        let id = new_id();
        self.insert.prepare(id);
        self.look(id);
        std::thread::sleep(ms(150));
        self.look(id)
    }

    pub fn request(&self, place: &ContextReady, text: &str) -> InsertRequest {
        InsertRequest {
            id: place.id,
            text: text.into(),
            target: place.target.clone(),
            field: place.field.clone(),
            method: InsertMethod::Auto,
            at_current_focus: false,
        }
    }

    pub fn wait_done(&self, id: JobId) -> InsertDone {
        let done = self.done.recv_timeout(ms(5500)).expect("an insert must always be answered");
        assert_eq!(done.id, id);
        done
    }

    pub fn put(&self, place: &ContextReady, text: &str) -> InsertDone {
        self.put_by(place, text, InsertMethod::Auto)
    }

    pub fn put_by(&self, place: &ContextReady, text: &str, method: InsertMethod) -> InsertDone {
        self.insert.insert(InsertRequest { method, ..self.request(place, text) });
        self.wait_done(place.id)
    }

    pub fn dictate(&self, text: &str) -> InsertDone {
        self.put(&self.talk(), text)
    }

    pub fn swap(&self, old: &str, text: &str) -> InsertDone {
        let place = self.look(new_id());
        self.insert.replace(ReplaceRequest {
            id: place.id,
            old: old.into(),
            text: text.into(),
            target: place.target,
            field: place.field,
            method: InsertMethod::Auto,
        });
        self.wait_done(place.id)
    }

    pub fn no_more_answers(&self) {
        assert!(self.done.try_recv().is_err(), "answered twice");
    }
}

impl Drop for Kalam {
    fn drop(&mut self) {
        self.insert.shutdown();
        self.context.shutdown();
    }
}

pub fn arrived(done: &InsertDone) -> bool {
    !matches!(done.outcome, InsertOutcome::Held(_))
}

// ------------------------------------------------------------------ keys of the user

fn user_key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    if matches!(vk, VK_LWIN | VK_RWIN | VK_RCONTROL | VK_RMENU | VK_HOME | VK_END | VK_LEFT) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC) } as u16;
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

pub fn user_presses(keys: &[(VIRTUAL_KEY, bool)]) {
    let events: Vec<INPUT> = keys.iter().map(|(vk, up)| user_key(*vk, *up)).collect();
    assert_eq!(unsafe { SendInput(&events, size_of::<INPUT>() as i32) } as usize, events.len());
}

pub fn user_types(text: &str) {
    for letter in text.to_ascii_uppercase().bytes() {
        // A fast typist's finger.
        user_presses(&[(VIRTUAL_KEY(letter.into()), false)]);
        std::thread::sleep(ms(60));
        user_presses(&[(VIRTUAL_KEY(letter.into()), true)]);
    }
}

pub fn release_all() {
    for vk in [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN] {
        if unsafe { GetAsyncKeyState(vk.0.into()) } < 0 {
            user_presses(&[(VIRTUAL_KEY(0xE8), false), (VIRTUAL_KEY(0xE8), true), (vk, true)]);
        }
    }
}

pub fn to_front(window: isize) {
    for _ in 0..20 {
        unsafe {
            let _ = SetForegroundWindow(win32::hwnd(window));
        }
        std::thread::sleep(ms(30));
        if win32::focus_now().root == window {
            return;
        }
        keys::claim_input();
    }
    panic!("window {window:#x} does not come to the front; in front: {:?}", win32::target_now().0);
}

// ------------------------------------------------------------------ helper processes

pub struct Helper {
    child: Child,
    pub window: isize,
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn find_window(class: PCWSTR, pid: u32) -> Option<isize> {
    let mut after = None;
    loop {
        let window = unsafe { FindWindowExW(None, after, class, None) }.ok()?;
        if win32::owner_of(window.0 as isize).1 == pid {
            return Some(window.0 as isize);
        }
        after = Some(window);
    }
}

/// `test`: the name of the `#[test]` in the same file that calls [`helper_main`].
fn start(role: &str, class: PCWSTR) -> Helper {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "helper_process", "--nocapture", "--test-threads=1"])
        .env("KALAM_HELPER", role)
        .spawn()
        .unwrap();
    let mut helper = Helper { child, window: 0 };
    let pid = helper.child.id();
    wait_for("the helper window", ms(15_000), || {
        helper.window = find_window(class, pid).unwrap_or(0);
        helper.window != 0
    });
    helper
}

const FOCUS: u32 = WM_APP + 1;
const FREEZE: u32 = WM_APP + 2;
const COUNT: u32 = WM_APP + 3;
const CHILD: u32 = WM_APP + 4;
/// The home-drawn control takes this long before it reads the clipboard after Ctrl+V.
const SLOW: u32 = WM_APP + 5;
/// It opens the clipboard without giving its window.
const NAMELESS: u32 = WM_APP + 6;
const LAYOUT: u32 = WM_APP + 7;
const MENU: u32 = WM_APP + 8;
const CLEAR: u32 = WM_APP + 9;
/// UI Automation gets stuck in it, although the window answers pings.
const STUCK: u32 = WM_APP + 10;

pub const EDIT: usize = 0;
pub const RICH: usize = 1;
pub const PASSWORD: usize = 2;
pub const READ_ONLY: usize = 3;
pub const ONE_LINE: usize = 4;
/// Draws itself, knows no edit messages: Ctrl+V, Ctrl+C, Ctrl+Z and letters only.
pub const DRAWN: usize = 5;
pub const BUTTON: usize = 6;

impl Helper {
    pub fn target() -> Helper {
        let helper = start("target", w!("KalamTarget"));
        to_front(helper.window);
        helper
    }

    /// Reads every clipboard content as soon as it appears, as rudely as possible.
    pub fn watcher(nameless: bool) -> Helper {
        start(if nameless { "nameless watcher" } else { "watcher" }, w!("KalamWatcher"))
    }

    pub fn ask(&self, message: u32, value: usize) -> usize {
        win32::ask(self.window, message, value, 0, ms(15_000)).unwrap_or_default()
    }

    pub fn child(&self, which: usize) -> isize {
        self.ask(CHILD, which) as isize
    }

    pub fn focus(&self, which: usize) {
        self.ask(FOCUS, which);
        let child = self.child(which);
        wait_for("the focus", ms(2000), || win32::focus_now().control == child);
    }

    /// Returns at once; the target stops answering.
    pub fn freeze(&self, time: Duration) {
        unsafe { PostMessageW(Some(win32::hwnd(self.window)), FREEZE, WPARAM(time.as_millis() as usize), LPARAM(0)) }.unwrap();
        std::thread::sleep(ms(30));
    }

    pub fn slow_paste(&self, time: Duration) {
        self.ask(SLOW, time.as_millis() as usize);
    }

    pub fn nameless(&self, on: bool) {
        self.ask(NAMELESS, on.into());
    }

    pub fn stuck_for_uia(&self, time: Duration) {
        self.ask(STUCK, time.as_millis() as usize);
    }

    pub fn use_layout(&self, name: usize) -> usize {
        self.ask(LAYOUT, name)
    }

    /// How often a menu was opened.
    pub fn menus(&self) -> usize {
        self.ask(MENU, 0)
    }

    pub fn text(&self, which: usize) -> String {
        let window = self.child(which);
        let length = win32::ask(window, WM_GETTEXTLENGTH, 0, 0, ms(15_000)).unwrap_or(0);
        let mut units = vec![0u16; length + 1];
        let got = win32::ask(window, WM_GETTEXT, units.len(), units.as_mut_ptr() as isize, ms(15_000)).unwrap_or(0);
        String::from_utf16_lossy(&units[..got.min(length)]).replace("\r\n", "\n").replace('\r', "\n")
    }

    pub fn clear(&self) {
        self.ask(CLEAR, 0);
    }

    pub fn select_all(&self, which: usize) {
        win32::ask(self.child(which), 0xB1, 0, -1, ms(1000));
    }

    /// Watcher: how many times it got a text.
    pub fn count(&self) -> usize {
        self.ask(COUNT, 0)
    }
}

// ------------------------------------------------------------------ inside the helper

thread_local! {
    static CHILDREN: RefCell<Vec<isize>> = const { RefCell::new(vec![]) };
    static FOCUSED: Cell<usize> = const { Cell::new(0) };
    static SLOWNESS: Cell<u64> = const { Cell::new(0) };
    static IS_NAMELESS: Cell<bool> = const { Cell::new(false) };
    static STUCK_FOR: Cell<u64> = const { Cell::new(0) };
    static MENUS: Cell<usize> = const { Cell::new(0) };
    static GOT: Cell<usize> = const { Cell::new(0) };
    static UNDO: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
}

fn child(which: usize) -> HWND {
    win32::hwnd(CHILDREN.with(|c| c.borrow().get(which).copied().unwrap_or_default()))
}

fn clipboard_text(window: Option<HWND>) -> Option<String> {
    unsafe {
        let until = Instant::now() + ms(200);
        while OpenClipboard(window).is_err() {
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(ms(1));
        }
        let text = GetClipboardData(13).ok().map(|handle| {
            let block = HGLOBAL(handle.0);
            let units = std::slice::from_raw_parts(GlobalLock(block).cast::<u16>(), GlobalSize(block) / 2);
            let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(block);
            text
        });
        let _ = CloseClipboard();
        text
    }
}

fn text_of(window: HWND) -> String {
    let mut units = vec![0u16; unsafe { GetWindowTextLengthW(window) } as usize + 1];
    let got = unsafe { GetWindowTextW(window, &mut units) } as usize;
    String::from_utf16_lossy(&units[..got])
}

fn add_text(window: HWND, more: &str) {
    let old = text_of(window);
    unsafe { SetWindowTextW(window, &HSTRING::from(format!("{old}{more}"))) }.unwrap();
    UNDO.with(|undo| undo.borrow_mut().push(old));
}

extern "system" fn drawn(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0.into()) } < 0;
    match message {
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(wparam.0 as u16);
            let only_ctrl = down(VK_CONTROL) && !down(VK_SHIFT) && !down(VK_MENU) && !down(VK_LWIN);
            let only_shift = down(VK_SHIFT) && !down(VK_CONTROL) && !down(VK_MENU);
            if (key == VK_V && only_ctrl) || (key == VK_INSERT && only_shift) {
                std::thread::sleep(ms(SLOWNESS.get()));
                if let Some(text) = clipboard_text((!IS_NAMELESS.get()).then_some(window)) {
                    add_text(window, &text);
                }
            } else if key == VK_C && only_ctrl {
                put_on_clipboard(window, &[(13, utf16("the drawn selection"))]);
            } else if key == VK_Z && only_ctrl {
                if let Some(old) = UNDO.with(|undo| undo.borrow_mut().pop()) {
                    unsafe { SetWindowTextW(window, &HSTRING::from(old)) }.unwrap();
                }
            }
            LRESULT(0)
        }
        WM_GETOBJECT if STUCK_FOR.get() > 0 => {
            std::thread::sleep(ms(STUCK_FOR.get()));
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(letter) = char::from_u32(wparam.0 as u32).filter(|c| !c.is_control()) {
                add_text(window, &letter.to_string());
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

extern "system" fn target(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_CREATE => {
                let _ = LoadLibraryW(w!("Msftedit.dll"));
                let edit = |multi: bool, extra: i32| WINDOW_STYLE((if multi { ES_MULTILINE | ES_AUTOVSCROLL } else { ES_AUTOHSCROLL } | extra) as u32);
                let kinds: [(PCWSTR, WINDOW_STYLE); 7] = [
                    (w!("EDIT"), edit(true, 0)),
                    (w!("RICHEDIT50W"), edit(true, 0)),
                    (w!("EDIT"), edit(false, ES_PASSWORD)),
                    (w!("EDIT"), edit(true, ES_READONLY)),
                    (w!("EDIT"), edit(false, 0)),
                    (w!("KalamDrawn"), WINDOW_STYLE(0)),
                    (w!("BUTTON"), WINDOW_STYLE(0)),
                ];
                for (i, (class, style)) in kinds.into_iter().enumerate() {
                    let (x, y) = (10 + (i % 2) as i32 * 330, 10 + (i / 2) as i32 * 110);
                    let made = CreateWindowExW(WS_EX_CLIENTEDGE, class, None, style | WS_CHILD | WS_VISIBLE, x, y, 320, 100, Some(window), None, None, None);
                    let made = made.map_or(0, |child| child.0 as isize);
                    CHILDREN.with(|c| c.borrow_mut().push(made));
                }
                LRESULT(0)
            }
            WM_SETFOCUS => {
                let _ = SetFocus(Some(child(FOCUSED.get())));
                LRESULT(0)
            }
            WM_ENTERMENULOOP => {
                MENUS.set(MENUS.get() + 1);
                LRESULT(0)
            }
            FOCUS => {
                FOCUSED.set(wparam.0);
                let _ = SetFocus(Some(child(wparam.0)));
                LRESULT(0)
            }
            FREEZE => {
                std::thread::sleep(ms(wparam.0 as u64));
                LRESULT(0)
            }
            CHILD => LRESULT(child(wparam.0).0 as isize),
            SLOW => {
                SLOWNESS.set(wparam.0 as u64);
                LRESULT(0)
            }
            NAMELESS => {
                IS_NAMELESS.set(wparam.0 != 0);
                LRESULT(0)
            }
            STUCK => {
                STUCK_FOR.set(wparam.0 as u64);
                LRESULT(0)
            }
            LAYOUT => {
                let layout = LoadKeyboardLayoutW(&HSTRING::from(format!("{:08x}", wparam.0)), KLF_ACTIVATE);
                LRESULT(layout.map_or(0, |layout| layout.0 as isize))
            }
            MENU => LRESULT(MENUS.get() as isize),
            CLEAR => {
                for which in 0..7 {
                    let _ = SetWindowTextW(child(which), w!(""));
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

extern "system" fn watcher(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_CLIPBOARDUPDATE => {
            if clipboard_text((!IS_NAMELESS.get()).then_some(window)).is_some() {
                GOT.set(GOT.get() + 1);
            }
            LRESULT(0)
        }
        COUNT => LRESULT(GOT.get() as isize),
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

type Procedure = extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

fn register(class: PCWSTR, procedure: Procedure) {
    unsafe {
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        });
    }
}

/// The body of the helper process.
pub fn helper_main() {
    let Ok(role) = std::env::var("KALAM_HELPER") else { return };
    // Never outlives a test run.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(900));
        std::process::exit(0);
    });
    if role == "normal user" {
        return normal_user();
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if role == "target" {
            let _ = LoadKeyboardLayoutW(w!("00000409"), KLF_ACTIVATE);
            register(w!("KalamDrawn"), drawn);
            register(w!("KalamTarget"), target);
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("KalamTarget"), w!("Kalam test target"), style, 40, 40, 700, 500, None, None, None, None).unwrap();
        } else {
            IS_NAMELESS.set(role.starts_with("nameless"));
            register(w!("KalamWatcher"), watcher);
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("KalamWatcher"), None, WS_OVERLAPPEDWINDOW, 0, 0, 0, 0, None, None, None, None).unwrap();
            AddClipboardFormatListener(window).unwrap();
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

// ------------------------------------------------------------------ the clipboard of the user

pub fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

pub fn format_named(name: &str) -> u32 {
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

fn put_on_clipboard(window: HWND, formats: &[(u32, Vec<u8>)]) {
    unsafe {
        while OpenClipboard(Some(window)).is_err() {
            std::thread::sleep(ms(2));
        }
        EmptyClipboard().unwrap();
        for (format, bytes) in formats {
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), GlobalLock(block).cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(block);
            SetClipboardData(*format, Some(HANDLE(block.0))).unwrap();
        }
        CloseClipboard().unwrap();
    }
}

/// The user copies something.
pub fn user_copies(formats: &[(u32, Vec<u8>)]) {
    unsafe {
        let owner = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
        put_on_clipboard(owner, formats);
        DestroyWindow(owner).unwrap();
    }
}

pub fn user_copies_text(text: &str) {
    user_copies(&[(13, utf16(text))]);
}

pub fn clipboard_now() -> Option<String> {
    clipboard_text(None)
}

pub fn clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    unsafe {
        while OpenClipboard(None).is_err() {
            std::thread::sleep(ms(2));
        }
        let bytes = GetClipboardData(format).ok().map(|handle| {
            let block = HGLOBAL(handle.0);
            let bytes = std::slice::from_raw_parts(GlobalLock(block).cast::<u8>(), GlobalSize(block)).to_vec();
            let _ = GlobalUnlock(block);
            bytes
        });
        let _ = CloseClipboard();
        bytes
    }
}

/// The user's clipboard is back, a moment after the insert was reported.
pub fn expect_clipboard(text: &str) {
    wait_for("the user's clipboard", ms(5000), || clipboard_now().as_deref() == Some(text));
}

// ------------------------------------------------------------------ real programs

pub fn temp_folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("kalam-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// A program with the class of its window; closed with everything it started.
pub struct Program {
    child: Option<Child>,
    /// The window belongs to a program that was already running; Windows Terminal may be the one our own shell lives in.
    shared: bool,
    pub window: isize,
}

impl Drop for Program {
    fn drop(&mut self) {
        if let Some(child) = &self.child {
            let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &child.id().to_string()]).output();
        }
        // Edge hands over to a process that is not a child any more.
        let owner = win32::owner_of(self.window).1;
        if self.shared {
            let _ = unsafe { PostMessageW(Some(win32::hwnd(self.window)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        } else if owner != 0 && owner != std::process::id() {
            let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &owner.to_string()]).output();
        }
        if let Some(child) = &mut self.child {
            let _ = child.wait();
        }
    }
}

fn windows_of(class: PCWSTR) -> Vec<isize> {
    let (mut all, mut after) = (vec![], None);
    while let Ok(window) = unsafe { FindWindowExW(None, after, class, None) } {
        if unsafe { IsWindowVisible(window) }.as_bool() {
            all.push(window.0 as isize);
        }
        after = Some(window);
    }
    all
}

pub fn launch(command: &mut Command, class: PCWSTR) -> Program {
    wait_for_window(class, || Some(command.spawn().unwrap()))
}

/// As if started from the Start menu: with a console of its own and no pipes to ours.
pub fn launch_from_shell(exe: &str, arguments: &str, class: PCWSTR) -> Program {
    wait_for_window(class, || {
        let (exe, arguments) = (HSTRING::from(exe), HSTRING::from(arguments));
        let started = unsafe { windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), &exe, &arguments, None, SW_SHOWNORMAL) };
        assert!(started.0 as usize > 32, "cannot start {exe}");
        None
    })
}

fn wait_for_window(class: PCWSTR, start: impl FnOnce() -> Option<Child>) -> Program {
    let before = windows_of(class);
    let mut program = Program { child: start(), shared: false, window: 0 };
    wait_for("the program's window", ms(40_000), || {
        program.window = windows_of(class).into_iter().find(|window| !before.contains(window)).unwrap_or(0);
        program.window != 0
    });
    let owner = |window| win32::owner_of(window).1;
    program.shared = before.iter().any(|window| owner(*window) == owner(program.window));
    to_front(program.window);
    program
}

/// A page whose title tells the truth about the field it is asked to show: `<name>|<text>`.
const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>loading</title>
<style>body{font:18px sans-serif} textarea,input,[contenteditable]{display:block;margin:12px;width:600px;min-height:40px;border:1px solid #888}</style>
<textarea id=textarea aria-label="Message"></textarea>
<div id=rich contenteditable aria-label="Rich text"></div>
<input id=line aria-label="One line">
<input id=password type=password>
<input id=readonly readonly value="fixed">
<textarea id=busy></textarea>
<button id=button>Press</button>
<script>
const name = new URLSearchParams(location.search).get('f');
const field = document.getElementById(name);
const text = () => field ? (field.value ?? field.innerText) : '';
const tell = () => document.title = name + '|' + text().replace(/\n/g, '⏎');
document.addEventListener('input', tell);
if (name === 'busy') field.addEventListener('keydown', e => {
  if (e.ctrlKey && e.code === 'KeyV') { const end = performance.now() + 2500; while (performance.now() < end); }
});
window.addEventListener('keydown', e => { if (!field) document.title = 'nothing|key ' + e.key; });
setTimeout(() => { if (field) { field.focus(); if (name === 'rich') { field.innerText = ''; } } tell(); }, 300);
</script>"#;

pub struct Edge {
    pub program: Program,
    exe: std::path::PathBuf,
    folder: std::path::PathBuf,
}

impl Edge {
    fn command(exe: &std::path::Path, folder: &std::path::Path, field: &str) -> Command {
        let page = folder.join("page.html").to_string_lossy().replace('\\', "/");
        let mut command = Command::new(exe);
        command.arg(format!("--user-data-dir={}", folder.join("profile").display()));
        command.args(["--no-first-run", "--no-default-browser-check", "--disable-sync", "--window-size=900,700"]);
        command.arg(format!("file:///{page}?f={field}"));
        command
    }

    /// None where Edge is not installed.
    pub fn start(field: &str) -> Option<Edge> {
        let places = ["ProgramFiles(x86)", "ProgramFiles"].map(|name| std::env::var(name).unwrap_or_default());
        let exe = places.iter().map(|place| std::path::Path::new(place).join(r"Microsoft\Edge\Application\msedge.exe")).find(|exe| exe.exists())?;
        let folder = temp_folder("edge");
        std::fs::write(folder.join("page.html"), PAGE).unwrap();
        let program = launch(&mut Edge::command(&exe, &folder, field), w!("Chrome_WidgetWin_1"));
        let edge = Edge { program, exe, folder };
        edge.wait_for(field, "");
        Some(edge)
    }

    /// The same page in a new tab, with another field focused.
    pub fn open(&self, field: &str) {
        Edge::command(&self.exe, &self.folder, field).spawn().unwrap().wait().unwrap();
        self.wait_for(field, if field == "readonly" { "fixed" } else { "" });
        to_front(self.program.window);
        std::thread::sleep(ms(300));
    }

    /// Waits until the page itself says that `field` begins with `text`.
    pub fn wait_for(&self, field: &str, text: &str) {
        let start = format!("{field}|{}", text.replace('\n', "⏎"));
        let mut title = String::new();
        let until = Instant::now() + ms(20_000);
        while !title.starts_with(&start) {
            assert!(Instant::now() < until, "the page says {title:?} instead of {start:?}");
            std::thread::sleep(ms(20));
            title = win32::title_of(self.program.window);
        }
    }
}

/// Runs this test program's helper with the rights of a normal user, while we are an administrator. None: we are not one.
pub fn as_normal_user(role: &str, variables: &[(&str, &str)]) -> Option<u32> {
    use windows::core::PWSTR;
    use windows::Win32::Security::*;
    use windows::Win32::System::Threading::*;
    let program = std::env::current_exe().unwrap();
    let line = format!("\"{}\" --exact helper_process --nocapture --test-threads=1", program.display());
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    let mut environment = String::new();
    std::env::vars().for_each(|(name, value)| environment += &format!("{name}={value}\0"));
    variables.iter().for_each(|(name, value)| environment += &format!("{name}={value}\0"));
    let environment: Vec<u16> = format!("{environment}KALAM_HELPER={role}\0\0").encode_utf16().collect();
    unsafe {
        let (mut token, mut copy) = (HANDLE::default(), HANDLE::default());
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token).unwrap();
        DuplicateTokenEx(token, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut copy).unwrap();
        // S-1-16-8192: medium integrity.
        let mut sid = [0u8; 16];
        let mut size = sid.len() as u32;
        let sid = PSID(sid.as_mut_ptr().cast());
        CreateWellKnownSid(WinMediumLabelSid, None, Some(sid), &mut size).unwrap();
        let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0x20 } };
        SetTokenInformation(copy, TokenIntegrityLevel, (&raw const label).cast(), size_of_val(&label) as u32 + size).unwrap();
        let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut made = PROCESS_INFORMATION::default();
        CreateProcessWithTokenW(
            copy,
            CREATE_PROCESS_LOGON_FLAGS(0),
            None,
            Some(PWSTR(line.as_mut_ptr())),
            CREATE_UNICODE_ENVIRONMENT,
            Some(environment.as_ptr().cast()),
            None,
            &startup,
            &mut made,
        )
        .ok()?;
        WaitForSingleObject(made.hProcess, 30_000);
        Some(made.dwProcessId)
    }
}

/// Role "normal user": looks at the window in front and tries to type into it.
fn normal_user() {
    let place = {
        let kalam = Kalam::new();
        let place = kalam.look(new_id());
        let done = kalam.put(&place, "must not arrive");
        format!("elevated={} outcome={:?}", place.target.elevated, done.outcome)
    };
    std::fs::write(std::env::var("KALAM_ANSWER").unwrap(), place).unwrap();
}
