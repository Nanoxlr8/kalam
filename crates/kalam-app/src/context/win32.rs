//! Facts about windows and processes from plain Win32 calls. Nothing here waits for another program longer than the
//! timeout it is given; most calls only read what the system already knows.
use super::apps::{self, Ask};
use super::field::{self, Around};
use kalam_core::{AppKind, Field, FieldState, Target};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;
use windows::core::{BOOL, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::{EM_GETPASSWORDCHAR, EM_GETSEL};
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

/// Closes a kernel handle when it goes out of scope.
pub struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by us and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn is_window(window: isize) -> bool {
    // SAFETY: any value is allowed.
    window != 0 && unsafe { IsWindow(Some(hwnd(window))) }.as_bool()
}

pub fn class_of(window: isize) -> String {
    let mut name = [0u16; 256];
    // SAFETY: the buffer is valid for its length; a dead window gives 0.
    let length = unsafe { GetClassNameW(hwnd(window), &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0).min(name.len())])
}

/// `(thread, process)` that own a window.
pub fn owner_of(window: isize) -> (u32, u32) {
    let mut pid = 0;
    // SAFETY: a dead window gives 0.
    let thread = unsafe { GetWindowThreadProcessId(hwnd(window), Some(&mut pid)) };
    (thread, pid)
}

/// Read from the system's own copy, so a frozen app cannot hold it up.
pub fn title_of(window: isize) -> String {
    let mut text = [0u16; 512];
    // SAFETY: the buffer is valid for its length.
    let length = unsafe { GetWindowTextW(hwnd(window), &mut text) };
    String::from_utf16_lossy(&text[..usize::try_from(length).unwrap_or(0).min(text.len())])
}

/// The window's thread answers messages. Our own sent messages keep being handled meanwhile, which matters while an app
/// waits for the clipboard from this thread.
pub fn is_responsive(window: isize, within: Duration) -> bool {
    // SAFETY: plain query by handle.
    if unsafe { IsHungAppWindow(hwnd(window)) }.as_bool() {
        return false;
    }
    ask(window, WM_NULL, 0, 0, within).is_some()
}

/// `SendMessageTimeoutW`: the answer, or None when there was none in time.
pub fn ask(window: isize, message: u32, wparam: usize, lparam: isize, within: Duration) -> Option<usize> {
    let mut answer = 0usize;
    let limit = u32::try_from(within.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: callers pass pointers in `lparam` only for messages the system copies between processes, and those buffers
    // outlive the call: on a timeout the system drops the message or finishes with its own copy.
    let done = unsafe {
        let flags = SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
        SendMessageTimeoutW(hwnd(window), message, WPARAM(wparam), LPARAM(lparam), flags, limit, Some(&mut answer))
    };
    (done.0 != 0).then_some(answer)
}

/// Where the keyboard goes right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Focus {
    /// Top-level window in front, 0 = none.
    pub root: isize,
    /// Control inside it, 0 = not reported.
    pub control: isize,
    pub thread: u32,
    /// A menu is open: keys go to the menu, and Windows refuses to change the window in front.
    pub in_menu: bool,
    /// Window that shows the system caret, with the caret in its client coordinates.
    caret: Option<(isize, [i32; 4])>,
}

impl Focus {
    pub fn has_caret(&self) -> bool {
        self.caret.is_some()
    }
}

fn thread_info(thread: u32) -> Option<GUITHREADINFO> {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: the structure is valid and carries its size.
    unsafe { GetGUIThreadInfo(thread, &mut info) }.ok()?;
    Some(info)
}

pub fn focus_now() -> Focus {
    // SAFETY: no arguments.
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() {
        return Focus::default();
    }
    // SAFETY: a plain query; 0 for a window that just died.
    let top = unsafe { GetAncestor(front, GA_ROOT) };
    let root = if top.is_invalid() { front.0 as isize } else { top.0 as isize };
    let mut thread = owner_of(root).0;
    let mut info = thread_info(thread);
    // A store app lives inside a frame that belongs to someone else.
    if info.is_none_or(|i| i.hwndFocus.is_invalid()) {
        if let Some(inner) = hosted_window(root) {
            thread = owner_of(inner).0;
            info = thread_info(thread);
        }
    }
    let Some(info) = info else { return Focus { root, thread, ..Focus::default() } };
    let r = info.rcCaret;
    Focus {
        root,
        control: info.hwndFocus.0 as isize,
        thread,
        in_menu: info.flags.0 & (GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0 | GUI_SYSTEMMENUMODE.0) != 0,
        caret: (!info.hwndCaret.is_invalid()).then_some((info.hwndCaret.0 as isize, [r.left, r.top, r.right, r.bottom])),
    }
}

/// The app inside an `ApplicationFrameWindow`.
fn hosted_window(root: isize) -> Option<isize> {
    if class_of(root) != "ApplicationFrameWindow" {
        return None;
    }
    let class = HSTRING::from("Windows.UI.Core.CoreWindow");
    // SAFETY: the class name lives through the call.
    let child = unsafe { FindWindowExW(Some(hwnd(root)), None, &class, None) }.ok()?;
    Some(child.0 as isize)
}

/// In screen pixels: left, top, right, bottom.
fn caret_on_screen(focus: &Focus) -> Option<[i32; 4]> {
    let (window, [left, top, right, bottom]) = focus.caret?;
    if bottom <= top {
        return None;
    }
    let mut origin = POINT { x: left, y: top };
    // SAFETY: the point is valid; a dead window gives FALSE.
    if !unsafe { ClientToScreen(hwnd(window), &mut origin) }.as_bool() {
        return None;
    }
    Some([origin.x, origin.y, origin.x + (right - left).max(1), origin.y + bottom - top])
}

/// Everything about the window in front that needs no help from it.
pub fn target_now() -> (Target, Focus) {
    let mut focus = focus_now();
    if focus.root != 0 && focus.control == 0 {
        // While a window is being activated there is no focus for a moment.
        std::thread::sleep(Duration::from_millis(10));
        focus = focus_now();
    }
    (describe(&focus), focus)
}

fn describe(focus: &Focus) -> Target {
    if focus.root == 0 {
        return Target::default();
    }
    let root_class = class_of(focus.root);
    let app_window = hosted_window(focus.root).unwrap_or(focus.root);
    let (app_thread, pid) = owner_of(app_window);
    let (thread_id, focus_pid) = if focus.control == 0 { (app_thread, pid) } else { owner_of(focus.control) };
    let title = title_of(focus.root);
    let (path, exe) = process_of(pid);
    let mut kind = apps::kind_of(&exe, &root_class).0;
    let mut label = label_for(&path, &exe, &root_class, &title);
    if pid == std::process::id() {
        kind = AppKind::Own;
        label = "Kalam".into();
    } else if kind == AppKind::Browser {
        if let Some((name, what)) = apps::site(&title) {
            (label, kind) = (name.into(), what);
        }
    }
    Target {
        hwnd: focus.root,
        focus_hwnd: focus.control,
        pid,
        focus_pid,
        thread_id,
        focus_class: if focus.control == 0 { root_class } else { class_of(focus.control) },
        elevated: pid != std::process::id() && is_above_us(pid),
        exe,
        label,
        title,
        kind,
    }
}

/// How far this app may be questioned through UI Automation.
pub fn questions_for(target: &Target) -> Ask {
    match target.kind {
        AppKind::Own => Ask::Nothing,
        _ => apps::kind_of(&target.exe, &class_of(target.hwnd)).1,
    }
}

// ------------------------------------------------------------------ processes

/// `(full path, lower-case file name)`. A WebView2 window without a host of its own is named after the program that
/// started it.
fn process_of(pid: u32) -> (String, String) {
    const WEBVIEW: &str = "msedgewebview2.exe";
    let path = path_of(pid);
    let exe = file_name(&path);
    let mut child = pid;
    for _ in 0..4 {
        if exe != WEBVIEW {
            break;
        }
        let Some(parent) = parent_of(child) else { break };
        let host = path_of(parent);
        let name = file_name(&host);
        if !name.is_empty() && name != WEBVIEW {
            return (host, name);
        }
        child = parent;
    }
    (path, exe)
}

fn file_name(path: &str) -> String {
    path.rsplit('\\').next().unwrap_or_default().to_lowercase()
}

fn path_of(pid: u32) -> String {
    // SAFETY: a failed open is an error, and the handle is closed by `Owned`.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return String::new() };
    let process = Owned(process);
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: `length` is the size of the buffer.
    let got = unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length) };
    if got.is_ok() { String::from_utf16_lossy(&path[..(length as usize).min(path.len())]) } else { String::new() }
}

fn parent_of(pid: u32) -> Option<u32> {
    // SAFETY: the snapshot handle is closed by `Owned`, and the entry carries its size.
    unsafe {
        let snapshot = Owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot.0, &mut entry);
        while more.is_ok() {
            if entry.th32ProcessID == pid {
                return Some(entry.th32ParentProcessID).filter(|parent| *parent != 0);
            }
            more = Process32NextW(snapshot.0, &mut entry);
        }
    }
    None
}

/// True for a member of the family, a child of one, or a program from the same installation folder: browsers and remote
/// desktop clients read the clipboard in helpers.
pub fn is_related(pid: u32, family: &[u32]) -> bool {
    if family.contains(&pid) {
        return true;
    }
    let folder = |pid| path_of(pid).rsplit_once('\\').map(|(folder, _)| folder.to_lowercase());
    // Unrelated programs share the system folders.
    let theirs = folder(pid).filter(|folder| !folder.contains(r":\windows"));
    let same_folder = theirs.is_some() && family.iter().any(|member| folder(*member) == theirs);
    same_folder || parent_of(pid).is_some_and(|parent| family.contains(&parent))
}

/// Integrity level of a process, None when it cannot be read.
fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = HANDLE::default();
    // SAFETY: the token handle is closed by `Owned`. The buffer is aligned for the structure, and the SID inside it is
    // only read while the buffer lives.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let token = Owned(token);
        let mut buffer = [0u64; 16];
        let size = size_of_val(&buffer) as u32;
        let mut used = 0;
        GetTokenInformation(token.0, TokenIntegrityLevel, Some(buffer.as_mut_ptr().cast()), size, &mut used).ok()?;
        let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        (count > 0).then(|| *GetSidSubAuthority(sid, u32::from(count) - 1))
    }
}

/// Windows lets no input through to a program with higher rights. One we may not even ask counts as such.
fn is_above_us(pid: u32) -> bool {
    static OURS: OnceLock<u32> = OnceLock::new();
    // SAFETY: a pseudo handle that needs no closing.
    let ours = *OURS.get_or_init(|| integrity(unsafe { GetCurrentProcess() }).unwrap_or(0x2000));
    // SAFETY: as in `path_of`.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return true };
    integrity(Owned(process).0).is_none_or(|theirs| theirs > ours)
}

// ------------------------------------------------------------------ names for people

fn label_for(path: &str, exe: &str, root_class: &str, title: &str) -> String {
    if let Some(app) = apps::known(exe) {
        return app.label.into();
    }
    // The frame of a store app carries the app's own name.
    if root_class == "ApplicationFrameWindow" && !title.is_empty() {
        return title.into();
    }
    static NAMES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    let names = || NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(name) = names().as_ref().and_then(|names| names.get(path)).cloned() {
        return name;
    }
    // A program on a network share could make the version query wait for the network.
    let described = if path.starts_with(r"\\") { None } else { description_of(path) };
    let described = described.map(|text| apps::tidy_description(&text)).filter(|text| !text.is_empty());
    let name = described.unwrap_or_else(|| apps::name_from_file(exe));
    names().get_or_insert_default().insert(path.into(), name.clone());
    name
}

/// `FileDescription` from the file's version resource. Windows loads the translation for the user's language by itself.
fn description_of(path: &str) -> Option<String> {
    let file = HSTRING::from(path);
    // SAFETY: the buffer has the size Windows asked for and outlives the pointers into it.
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, None, size, data.as_mut_ptr().cast()).ok()?;
        let query = |name: &str| {
            let (mut value, mut length) = (std::ptr::null_mut(), 0u32);
            let found = VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(name), &mut value, &mut length).as_bool();
            (found && !value.is_null() && length > 0).then_some((value.cast::<u16>(), length as usize))
        };
        // A pair of language and code page, measured in bytes; the text below is measured in characters.
        let pair = query(r"\VarFileInfo\Translation").filter(|(_, bytes)| *bytes >= 4);
        let (language, code_page) = pair.map_or((0x0409, 0x04b0), |(p, _)| (p.read_unaligned(), p.add(1).read_unaligned()));
        let (text, length) = query(&format!(r"\StringFileInfo\{language:04x}{code_page:04x}\FileDescription"))?;
        let units: Vec<u16> = (0..length).map(|i| text.add(i).read_unaligned()).collect();
        Some(String::from_utf16_lossy(&units).trim_matches(['\0', ' ']).to_string()).filter(|name| !name.is_empty())
    }
}

// ------------------------------------------------------------------ classic edit controls

const EDIT_WAIT: Duration = Duration::from_millis(150);
/// Reading a whole log file to see two hundred characters is not worth it.
const BIGGEST_TEXT: usize = 512 * 1024;

/// What a system edit control says about itself: no UI Automation needed, and no way to misread it.
pub fn edit_field(window: isize, class: &str, read_text: bool, focus: &Focus) -> Field {
    // SAFETY: a plain query.
    let style = unsafe { GetWindowLongW(hwnd(window), GWL_STYLE) };
    let hides_text = || ask(window, EM_GETPASSWORDCHAR, 0, 0, EDIT_WAIT).is_some_and(|c| c != 0);
    let state = if style & ES_PASSWORD != 0 || hides_text() {
        FieldState::Password
    } else if style & ES_READONLY != 0 {
        FieldState::ReadOnly
    } else {
        FieldState::Editable
    };
    let mut field = Field {
        state,
        // The id UI Automation gives such a window.
        runtime_id: vec![42, window as i32],
        multiline: Some(style & ES_MULTILINE != 0),
        caret: caret_on_screen(focus),
        ..Field::default()
    };
    if read_text && state != FieldState::Password {
        if let Some(around) = edit_text(window, class).and_then(|text| field::around(&text.units, text.start, text.end)) {
            let Around { before, after, selection } = around;
            (field.before, field.after, field.selection) = (Some(before), Some(after), selection);
        }
    }
    field
}

pub struct EditText {
    pub units: Vec<u16>,
    /// The selection as positions in `units`; equal = just a caret.
    pub start: usize,
    pub end: usize,
}

pub fn edit_selection(window: isize) -> Option<(usize, usize)> {
    let (mut start, mut end) = (0u32, 0u32);
    ask(window, EM_GETSEL, &raw mut start as usize, &raw mut end as isize, EDIT_WAIT)?;
    Some((start.min(end) as usize, start.max(end) as usize))
}

pub fn edit_text(window: isize, class: &str) -> Option<EditText> {
    let length = ask(window, WM_GETTEXTLENGTH, 0, 0, EDIT_WAIT)?;
    if length > BIGGEST_TEXT {
        return None;
    }
    let mut units = vec![0u16; length + 1];
    let got = ask(window, WM_GETTEXT, units.len(), units.as_mut_ptr() as isize, EDIT_WAIT * 2)?;
    units.truncate(got.min(length));
    if crate::insert::rules::is_rich_edit(class) {
        // It hands out CR LF but counts one position.
        let mut last = 0;
        units.retain(|&unit| {
            let is_second_half = unit == 10 && last == 13;
            last = unit;
            !is_second_half
        });
    }
    let (start, end) = edit_selection(window)?;
    let end = end.min(units.len());
    Some(EditText { start: start.min(end), end, units })
}

/// Fields nobody can look into: the window class, the caret, and nothing else.
pub fn plain_field(target: &Target, focus: &Focus) -> Field {
    let nothing = target.hwnd == 0 || apps::is_shell_surface(&class_of(target.hwnd));
    Field { state: if nothing { FieldState::NotText } else { FieldState::Unknown }, caret: caret_on_screen(focus), ..Field::default() }
}

/// UI Automation answers many questions with a BOOL that may be missing.
pub fn yes(answer: windows::core::Result<BOOL>) -> bool {
    answer.is_ok_and(|b| b.as_bool())
}
