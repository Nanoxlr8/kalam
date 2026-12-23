//! The clipboard, borrowed and given back. The text is handed out on demand: Windows tells us who asks, so only the app we
//! type into gets it, and we know the moment it did. The user's own content is copied before and put back after.
use super::rules::{self, Keep, Proof, Reader, Stage, CF_UNICODETEXT};
use crate::context::win32;
use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{GetLastError, GlobalFree, SetLastError, ERROR_SUCCESS, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Content beyond this is not worth the memory.
const BIGGEST: usize = 64 << 20;
const RETRY: Duration = Duration::from_millis(5);
/// Agreements with Windows: keep it out of the clipboard history, other clipboard managers and the cloud.
const STAY_OUT: [(&str, u32); 3] =
    [("ExcludeClipboardContentFromMonitorProcessing", 1), ("CanIncludeInClipboardHistory", 0), ("CanUploadToCloudClipboard", 0)];
/// Where Chromium apps put their own formats. VS Code says here whether anything was selected.
const CHROMIUM_CUSTOM: &str = "Chromium Web Custom MIME Data Format";

// ------------------------------------------------------------------ what is on offer

#[derive(Default)]
struct Offer {
    /// With Windows line breaks and a closing zero.
    text: Vec<u16>,
    stage: Stage,
    /// Processes that belong to the target.
    family: Vec<u32>,
    forwards_clipboard: bool,
    lenient: bool,
    /// Programs that read the clipboard without being asked to, learned for as long as we run.
    watchers: Vec<u32>,
    watched_by_nameless: bool,
    served: Vec<(Stage, Reader)>,
    served_at: Option<Instant>,
    /// Someone who may be a helper of the target was turned away after the paste key.
    refused_stranger: bool,
    /// Another program took the clipboard over.
    lost: bool,
    /// We are emptying it ourselves.
    emptying: bool,
}

thread_local! {
    /// The window procedure and the worker live on the same thread. Borrows never span a call that handles messages.
    static OFFER: RefCell<Offer> = RefCell::default();
}

fn offer<T>(look: impl FnOnce(&mut Offer) -> T) -> T {
    OFFER.with(|offer| look(&mut offer.borrow_mut()))
}

extern "system" fn window_procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_RENDERFORMAT => {
            if wparam.0 as u32 == CF_UNICODETEXT {
                hand_out();
            }
            LRESULT(0)
        }
        // The window goes away while the text is on offer: it was never meant to stay.
        WM_RENDERALLFORMATS => LRESULT(0),
        WM_DESTROYCLIPBOARD => {
            offer(|offer| {
                if !offer.emptying {
                    offer.lost = true;
                    offer.stage = Stage::Idle;
                }
            });
            LRESULT(0)
        }
        // SAFETY: unhandled messages go to the default handler with their own arguments.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Another program is inside `GetClipboardData` and waits for us. The clipboard is open in its name.
fn hand_out() {
    // SAFETY: a plain query.
    let window = unsafe { GetOpenClipboardWindow() }.map_or(0, |window| window.0 as isize);
    let pid = if window == 0 { 0 } else { win32::owner_of(window).1 };
    offer(|offer| {
        let reader = if pid == 0 {
            Reader::Nameless
        } else if offer.family.contains(&pid) {
            Reader::Target
        } else if offer.watchers.contains(&pid) {
            Reader::Watcher
        } else if win32::is_related(pid, &offer.family) {
            Reader::Target
        } else {
            Reader::Stranger
        };
        if rules::hands_over(offer.stage, reader, offer.forwards_clipboard, offer.lenient) {
            let bytes: Vec<u8> = offer.text.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            if put_bytes(CF_UNICODETEXT, &bytes) {
                offer.served.push((offer.stage, reader));
                offer.served_at.get_or_insert_with(Instant::now);
            }
            return;
        }
        // Giving nothing leaves the text on offer, so the target still gets its turn, and we still hear about it.
        match (offer.stage, reader) {
            (Stage::Offered, Reader::Stranger) => offer.watchers.push(pid),
            (Stage::Offered, Reader::Nameless) => offer.watched_by_nameless = true,
            (Stage::Armed, Reader::Stranger) => offer.refused_stranger = true,
            _ => {}
        }
    });
}

/// The clipboard must be open or being rendered for.
fn put_bytes(format: u32, bytes: &[u8]) -> bool {
    // SAFETY: the block has the size of the data; it belongs to Windows once it was accepted and to us otherwise.
    unsafe {
        let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { return false };
        let data = GlobalLock(block);
        if data.is_null() {
            let _ = GlobalFree(Some(block));
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
        // Reports an error when the lock count reaches zero, which is what we want.
        let _ = GlobalUnlock(block);
        if SetClipboardData(format, Some(HANDLE(block.0))).is_err() {
            let _ = GlobalFree(Some(block));
            return false;
        }
        true
    }
}

/// The clipboard must be open.
fn get_bytes(format: u32, limit: usize) -> Option<Vec<u8>> {
    // SAFETY: the block belongs to the clipboard and stays valid while it is open; it is read only up to its own size.
    unsafe {
        let block = HGLOBAL(GetClipboardData(format).ok()?.0);
        let size = GlobalSize(block);
        if size == 0 || size > limit {
            return None;
        }
        let data = GlobalLock(block);
        if data.is_null() {
            return None;
        }
        let copy = std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec();
        let _ = GlobalUnlock(block);
        Some(copy)
    }
}

fn name_of(format: u32) -> String {
    let mut name = [0u16; 128];
    // SAFETY: the buffer is valid for its length; standard formats have no name and give 0.
    let length = unsafe { GetClipboardFormatNameW(format, &mut name) };
    match format {
        15 => "CF_HDROP".into(),
        _ => String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0).min(name.len())]),
    }
}

fn format_named(name: &str) -> u32 {
    // SAFETY: the name lives through the call; 0 on failure.
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

fn sequence() -> u32 {
    // SAFETY: no arguments.
    unsafe { GetClipboardSequenceNumber() }
}

/// Closes the clipboard again whatever happens in between.
struct Opened;

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: it was opened by this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

fn formats() -> Vec<(u32, String)> {
    let mut all = vec![];
    // SAFETY: walks the formats of the open clipboard; 0 ends the walk.
    let mut format = unsafe { EnumClipboardFormats(0) };
    while format != 0 {
        all.push((format, name_of(format)));
        // SAFETY: as above.
        format = unsafe { EnumClipboardFormats(format) };
    }
    all
}

// ------------------------------------------------------------------ the worker's side

struct Saved {
    sequence: u32,
    formats: Vec<(u32, Vec<u8>)>,
    lossy: bool,
    at: Instant,
}

pub struct Clipboard {
    window: HWND,
    saved: Option<Saved>,
}

/// What a program put there by itself.
pub struct Copied {
    pub text: String,
    pub formats: Vec<String>,
    pub editor_data: String,
}

impl Clipboard {
    /// A window nobody sees, on the calling thread, which must handle messages from now on.
    pub fn new() -> windows::core::Result<Clipboard> {
        let class = w!("KalamClipboard");
        // SAFETY: the class name is static and the procedure lives as long as the program. Registering twice fails harmlessly.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_procedure),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            });
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0), class, None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance), None,
            )?;
            Ok(Clipboard { window, saved: None })
        }
    }

    /// Other programs hold it for moments at a time, so this tries again for a while.
    fn open(&self, budget: Duration) -> Option<Opened> {
        let until = Instant::now() + budget;
        loop {
            // SAFETY: our own window; paired with `Opened`.
            if unsafe { OpenClipboard(Some(self.window)) }.is_ok() {
                return Some(Opened);
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(RETRY);
        }
    }

    fn is_ours(&self) -> bool {
        // SAFETY: a plain query.
        unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == self.window)
    }

    /// Our text, or the empty shell of it, is where the user's content belongs.
    pub fn is_borrowed(&self) -> bool {
        offer(|offer| offer.stage != Stage::Idle && !offer.lost)
    }

    /// Copies what is there now, unless that is known already. Programs may have to produce each format first, which takes
    /// time for a large range of cells: after `budget` the rest counts as lost.
    pub fn save(&mut self, budget: Duration) {
        if self.is_borrowed() || self.saved.as_ref().is_some_and(|saved| saved.sequence == sequence()) {
            return;
        }
        self.saved = None;
        let sequence = sequence();
        // SAFETY: a plain query.
        let owner = unsafe { GetClipboardOwner() }.map_or(0, |owner| owner.0 as isize);
        // A frozen owner would keep us, and the clipboard, waiting for its data.
        if owner != 0 && owner != self.window.0 as isize && !win32::is_responsive(owner, Duration::from_millis(60)) {
            return;
        }
        let until = Instant::now() + budget;
        let Some(_opened) = self.open(budget) else { return };
        let (mut copies, mut kept, mut lost, mut total) = (vec![], vec![], vec![], 0);
        for (format, name) in formats() {
            let known: Vec<u32> = copies.iter().map(|(format, _)| *format).collect();
            let wanted = match rules::keep(format, &name, &known) {
                Keep::Copy(wanted) if Instant::now() < until => wanted,
                Keep::Skip => continue,
                Keep::Copy(_) | Keep::Lose => {
                    lost.push(name);
                    continue;
                }
            };
            match get_bytes(wanted, BIGGEST - total) {
                Some(bytes) => {
                    total += bytes.len();
                    copies.push((wanted, bytes));
                    kept.push(name);
                }
                None => lost.push(name),
            }
        }
        self.saved = Some(Saved { sequence, formats: copies, lossy: rules::is_lossy(&kept, &lost), at: Instant::now() });
    }

    /// Putting it back would not give the user everything they had.
    pub fn is_lossy(&self) -> bool {
        self.saved.as_ref().is_none_or(|saved| saved.lossy)
    }

    /// Copies made for a dictation that never came are not kept for long.
    pub fn forget_old_copy(&mut self, age: Duration) {
        if !self.is_borrowed() {
            self.saved.take_if(|saved| saved.at.elapsed() >= age);
        }
    }

    pub fn has_copy(&self) -> bool {
        self.saved.is_some()
    }

    fn empty(&self) -> bool {
        offer(|offer| offer.emptying = true);
        // SAFETY: the clipboard is open in our name.
        let done = unsafe { EmptyClipboard() }.is_ok();
        offer(|offer| offer.emptying = false);
        done
    }

    /// Puts `text` on offer without handing it out yet.
    pub fn offer(&mut self, text: &str, family: &[u32], forwards_clipboard: bool, lenient: bool) -> bool {
        let Some(_opened) = self.open(Duration::from_millis(250)) else { return false };
        offer(|offer| {
            offer.stage = Stage::Offered;
            offer.text = rules::with_crlf(text).encode_utf16().chain([0]).collect();
            offer.family = family.iter().copied().filter(|pid| *pid != 0).collect();
            offer.forwards_clipboard = forwards_clipboard;
            offer.lenient = lenient;
            offer.served.clear();
            offer.served_at = None;
            offer.refused_stranger = false;
            offer.lost = false;
            let ours = std::process::id();
            offer.watchers.retain(|pid| *pid != ours && !family.contains(pid));
        });
        if !self.empty() {
            offer(|offer| offer.stage = Stage::Idle);
            return false;
        }
        for (name, value) in STAY_OUT {
            put_bytes(format_named(name), &value.to_le_bytes());
        }
        // SAFETY: an empty handle promises to deliver the data on request. The call returns that same empty handle when it
        // worked, which looks like a failure, so the error code decides.
        let failed = unsafe {
            SetLastError(ERROR_SUCCESS);
            SetClipboardData(CF_UNICODETEXT, None).is_err() && GetLastError() != ERROR_SUCCESS
        };
        if failed {
            offer(|offer| offer.stage = Stage::Idle);
        }
        !failed
    }

    /// From now on the target may have it.
    pub fn arm(&self) {
        offer(|offer| offer.stage = if offer.lost { Stage::Idle } else { Stage::Armed });
    }

    /// Takes the text back. A paste key that is still on its way gets nothing.
    pub fn disarm(&self) {
        offer(|offer| {
            if offer.stage != Stage::Idle {
                offer.stage = Stage::Disarmed;
            }
        });
    }

    pub fn served_at(&self) -> Option<Instant> {
        offer(|offer| offer.served.iter().any(|read| read.0 == Stage::Armed).then_some(offer.served_at).flatten())
    }

    pub fn proof(&self) -> Proof {
        offer(|offer| rules::proof(&offer.served))
    }

    pub fn is_lost(&self) -> bool {
        offer(|offer| offer.lost)
    }

    pub fn refused_stranger(&self) -> bool {
        offer(|offer| offer.refused_stranger)
    }

    pub fn is_watched_by_nameless(&self) -> bool {
        offer(|offer| offer.watched_by_nameless)
    }

    /// Gives the user their clipboard back, unless they copied something in the meantime. False: another program holds it
    /// open, so this has to be tried again.
    pub fn restore(&mut self) -> bool {
        if self.is_borrowed() && self.is_ours() && !self.put_back() {
            self.disarm();
            return false;
        }
        offer(|offer| {
            offer.stage = Stage::Idle;
            offer.text = vec![];
        });
        self.saved = None;
        true
    }

    /// The same after another program put something there on our request.
    pub fn restore_over(&mut self, their_sequence: u32) {
        if sequence() == their_sequence && self.saved.is_some() {
            self.put_back();
        }
        self.saved = None;
    }

    fn put_back(&mut self) -> bool {
        let Some(_opened) = self.open(Duration::from_millis(250)) else { return false };
        if !self.empty() {
            return false;
        }
        let Some(saved) = &self.saved else { return true };
        for (format, bytes) in &saved.formats {
            put_bytes(*format, bytes);
        }
        // It is in the history already.
        for (name, value) in STAY_OUT {
            let format = format_named(name);
            if !saved.formats.is_empty() && !saved.formats.iter().any(|(known, _)| *known == format) {
                put_bytes(format, &value.to_le_bytes());
            }
        }
        true
    }

    /// An ordinary copy, asked for by the user: it stays, and it belongs in the history.
    pub fn copy(&mut self, text: &str) -> bool {
        let Some(_opened) = self.open(Duration::from_millis(1000)) else { return false };
        self.saved = None;
        offer(|offer| offer.stage = Stage::Idle);
        let units: Vec<u8> = rules::with_crlf(text).encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        self.empty() && put_bytes(CF_UNICODETEXT, &units)
    }

    pub fn sequence(&self) -> u32 {
        sequence()
    }

    /// Text another program copied, once it is complete.
    pub fn read_text(&self) -> Option<Copied> {
        let _opened = self.open(Duration::from_millis(20))?;
        let formats: Vec<String> = formats().into_iter().map(|(_, name)| name).collect();
        let units = |bytes: Vec<u8>| -> Vec<u16> { bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect() };
        let text = units(get_bytes(CF_UNICODETEXT, BIGGEST)?);
        let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
        let custom = formats.iter().any(|name| name == CHROMIUM_CUSTOM);
        let editor_data = if custom { get_bytes(format_named(CHROMIUM_CUSTOM), 1 << 20) } else { None };
        Some(Copied {
            text: String::from_utf16_lossy(&text[..end]),
            formats,
            editor_data: editor_data.map(|bytes| String::from_utf16_lossy(&units(bytes))).unwrap_or_default(),
        })
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.restore();
        // SAFETY: our own window, on its own thread.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}
