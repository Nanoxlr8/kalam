//! UI Automation, kept at arm's length. Every question runs on a worker thread that owns no window; one that does not come
//! back in time is left behind and replaced, and an app that did this twice is not asked again.
//! No event handlers and no tree searches, ever: those are what makes other dictation tools freeze browsers.
use crate::insert::rules::is_reordered;
use super::apps::Ask;
use super::field::{self, Facts, AFTER, BEFORE, MAX_SELECTION};
use super::win32::yes;
use kalam_core::{Field, FieldState, Target};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{Interface, BSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, SAFEARRAY};
use windows::Win32::System::Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayUnaccessData};
use windows::Win32::System::Variant::VT_BOOL;
use windows::Win32::UI::Accessibility::*;

/// Time Windows gives a single question before it fails by itself.
const PATIENCE_MS: u32 = 400;

// ------------------------------------------------------------------ the worker

type Job = Box<dyn FnOnce(&Session) + Send>;

/// One worker thread. Dropping this lets the thread end as soon as its current question returns.
pub struct Uia {
    jobs: Sender<Job>,
}

impl Uia {
    pub fn start() -> Uia {
        let (jobs, inbox) = channel::<Job>();
        // If the thread cannot be made, `ask` reports false and the caller goes on without UI Automation.
        let _ = std::thread::Builder::new().name("kalam-uia".into()).stack_size(512 * 1024).spawn(move || {
            let Some(session) = Session::new() else { return };
            while let Ok(job) = inbox.recv() {
                // One broken answer must not take the worker down; the caller sees its deadline pass.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&session)));
            }
        });
        Uia { jobs }
    }

    /// False when the worker is gone.
    pub fn ask(&self, job: impl FnOnce(&Session) + Send + 'static) -> bool {
        self.jobs.send(Box::new(job)).is_ok()
    }
}

// ------------------------------------------------------------------ apps that hang

/// An app that hangs twice within this time is not asked again until it has passed. Not for good: any app
/// can be slow for a moment on a computer short of memory.
const STRUCK_OUT_FOR: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Copy)]
struct Strikes {
    count: u8,
    last: Instant,
}

impl Strikes {
    fn one_more(earlier: Option<Strikes>, now: Instant) -> Strikes {
        let recent = earlier.filter(|strikes| now.duration_since(strikes.last) < STRUCK_OUT_FOR);
        Strikes { count: recent.map_or(0, |strikes| strikes.count).saturating_add(1), last: now }
    }

    fn are_out(self, now: Instant) -> bool {
        self.count >= 2 && now.duration_since(self.last) < STRUCK_OUT_FOR
    }
}

static STRIKES: Mutex<Option<HashMap<String, Strikes>>> = Mutex::new(None);

fn open<T>(shared: &'static Mutex<T>) -> MutexGuard<'static, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// This app kept a worker beyond the deadline.
pub fn strike(exe: &str) {
    let mut strikes = open(&STRIKES);
    let strikes = strikes.get_or_insert_default();
    let now = Strikes::one_more(strikes.get(exe).copied(), Instant::now());
    strikes.insert(exe.into(), now);
}

pub fn is_struck_out(exe: &str) -> bool {
    open(&STRIKES).as_ref().and_then(|strikes| strikes.get(exe)).is_some_and(|strikes| strikes.are_out(Instant::now()))
}

// ------------------------------------------------------------------ fields we have seen

struct Seen {
    id: Vec<i32>,
    element: IUIAutomationElement,
}
// SAFETY: UI Automation client objects are free-threaded, and all our workers live in the one multithreaded apartment.
unsafe impl Send for Seen {}

/// The last few fields, so the insert worker can put the focus back into one.
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
const SEEN_MAX: usize = 4;

fn remember(id: &[i32], element: &IUIAutomationElement) {
    let mut seen = open(&SEEN);
    seen.retain(|other| other.id != id);
    if seen.len() >= SEEN_MAX {
        seen.remove(0);
    }
    seen.push(Seen { id: id.to_vec(), element: element.clone() });
}

fn recall(id: &[i32]) -> Option<IUIAutomationElement> {
    open(&SEEN).iter().find(|seen| seen.id == id).map(|seen| seen.element.clone())
}

// ------------------------------------------------------------------ the questions

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selecting {
    Done,
    /// Something else stands before the caret.
    NotThere,
    /// The field does not show its text, or does not let others select in it.
    Impossible,
}

/// Lives on the worker thread.
pub struct Session {
    automation: IUIAutomation,
    /// Fetches everything about the focused element in one round trip.
    everything: Option<IUIAutomationCacheRequest>,
}

/// The focused element, as far as "is it still the same field?" needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Focused {
    pub id: Vec<i32>,
    pub password: bool,
}

impl Session {
    fn new() -> Option<Session> {
        // SAFETY: COM is initialised on this thread before its first use and stays so until the thread ends.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
            let automation: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                .ok()?;
            if let Ok(tunable) = automation.cast::<IUIAutomation2>() {
                // The defaults are 2 s and 20 s, and by default questions may move the user's focus.
                let _ = tunable.SetConnectionTimeout(PATIENCE_MS);
                let _ = tunable.SetTransactionTimeout(PATIENCE_MS);
                let _ = tunable.SetAutoSetFocus(false);
            }
            let everything = automation.CreateCacheRequest().ok().filter(|request| {
                let properties = [
                    UIA_ControlTypePropertyId,
                    UIA_IsPasswordPropertyId,
                    UIA_NamePropertyId,
                    UIA_FrameworkIdPropertyId,
                    UIA_AriaPropertiesPropertyId,
                ];
                properties.iter().all(|property| request.AddProperty(*property).is_ok())
            });
            Some(Session { automation, everything })
        }
    }

    fn focused(&self, all: bool) -> Option<IUIAutomationElement> {
        // SAFETY: COM calls on live interfaces.
        let get = || unsafe {
            match self.everything.as_ref().filter(|_| all) {
                Some(request) => self.automation.GetFocusedElementBuildCache(request),
                None => self.automation.GetFocusedElement(),
            }
        };
        match get() {
            Ok(element) => Some(element),
            // The page replaced the element while we asked.
            Err(error) if error.code().0 as u32 == UIA_E_ELEMENTNOTAVAILABLE => get().ok(),
            Err(_) => None,
        }
    }

    /// `all` = false: only the identity, which does not wake the full accessibility mode of chat apps.
    pub fn focused_now(&self, all: bool) -> Option<Focused> {
        let element = self.focused(false)?;
        // SAFETY: a COM call on a live interface.
        let password = all && unsafe { yes(element.CurrentIsPassword()) };
        Some(Focused { id: runtime_id(&element)?, password })
    }

    /// Reads the field with the caret. `patience`: how long to wait for a browser that builds its answer only now.
    pub fn read(&self, target: &Target, ask: Ask, patience: Duration) -> Option<Field> {
        let started = Instant::now();
        let all = match ask {
            Ask::Nothing => return None,
            Ask::TextOnly => false,
            Ask::All | Ask::Late => true,
        };
        let mut wait = Duration::from_millis(30);
        loop {
            let element = self.focused(all)?;
            // SAFETY: a COM call on a live interface.
            let pid = unsafe { element.CurrentProcessId() }.map_or(0, |pid| pid as u32);
            if pid != target.pid && pid != target.focus_pid {
                // The focus went to another app while we asked; what we would read belongs to that one.
                return None;
            }
            let (facts, field) = self.examine(&element, all);
            // Chromium builds its tree after the first question. Until then it only knows "a page".
            let is_waking = facts.chromium && facts.is_whole_page() && field.state != FieldState::Editable;
            if !is_waking || started.elapsed() + wait > patience {
                if !field.runtime_id.is_empty() {
                    remember(&field.runtime_id, &element);
                }
                return Some(field);
            }
            std::thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_millis(120));
        }
    }

    fn examine(&self, element: &IUIAutomationElement, all: bool) -> (Facts, Field) {
        let mut facts = Facts::default();
        let mut field = Field { runtime_id: runtime_id(element).unwrap_or_default(), ..Field::default() };
        if all {
            // SAFETY: COM calls on live interfaces; the cached getters fail cleanly when nothing was cached.
            unsafe {
                facts.control_type = element.CachedControlType().or_else(|_| element.CurrentControlType()).map_or(0, |kind| kind.0);
                facts.password = yes(element.CachedIsPassword().or_else(|_| element.CurrentIsPassword()));
                facts.chromium = text(element.CachedFrameworkId().or_else(|_| element.CurrentFrameworkId())) == "Chrome";
                field.name = text(element.CachedName().or_else(|_| element.CurrentName()));
                if facts.password {
                    // Nothing else is read from a password field.
                    field.state = FieldState::Password;
                    return (facts, field);
                }
                if let Ok(value) = element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                    facts.value_read_only = value.CurrentIsReadOnly().ok().map(|b| b.as_bool());
                }
                field.multiline = field::multiline(&text(element.CachedAriaProperties().or_else(|_| element.CurrentAriaProperties())));
            }
        }
        if let Some(range) = selection(element) {
            facts.has_caret = true;
            facts.caret_read_only = is_read_only(&range);
            (field.before, field.after, field.selection) = around(element, &range);
            // An empty text box of a browser shows a piece of its label as text.
            if field.before.as_deref() == Some("") && field.after.as_deref().is_some_and(|after| !after.is_empty()) && is_empty(element) {
                field.after = Some(String::new());
            }
            field.caret = rectangle(&range);
        }
        field.state = field::classify(&facts);
        (facts, field)
    }

    /// Up to `BEFORE` characters before the caret of the field `id`; None when another field has the focus or it does not say.
    pub fn text_before_caret(&self, id: &[i32]) -> Option<String> {
        let element = self.focused_as(id)?;
        around(&element, &selection(&element)?).0
    }

    fn focused_as(&self, id: &[i32]) -> Option<IUIAutomationElement> {
        self.focused(false).filter(|element| runtime_id(element).as_deref() == Some(id))
    }

    /// Puts the keyboard back into a field seen before.
    pub fn return_to(&self, id: &[i32]) -> bool {
        // SAFETY: a COM call on a live interface; a field that is gone gives an error.
        recall(id).is_some_and(|element| unsafe { element.SetFocus() }.is_ok())
    }

    /// The same for a control that has a window of its own.
    pub fn return_to_window(&self, window: isize) -> bool {
        // SAFETY: COM calls on live interfaces.
        unsafe { self.automation.ElementFromHandle(super::win32::hwnd(window)).and_then(|element| element.SetFocus()) }.is_ok()
    }

    /// Is this field still part of its page? A browser tab in the background is not.
    pub fn is_alive(&self, id: &[i32]) -> bool {
        // SAFETY: COM calls on a live interface.
        recall(id).is_some_and(|element| unsafe { element.CurrentIsOffscreen() }.is_ok_and(|hidden| !hidden.as_bool()))
    }

    /// Selects `old`, which must stand right before the caret of the field `id`. Unless it is done, the caret stays put.
    pub fn select_before_caret(&self, id: &[i32], old: &str) -> Selecting {
        self.try_select(id, old).unwrap_or(Selecting::Impossible)
    }

    fn try_select(&self, id: &[i32], old: &str) -> Option<Selecting> {
        let element = self.focused_as(id)?;
        let caret = selection(&element)?;
        let old = field::tidy(old);
        // SAFETY: COM calls on live interfaces.
        unsafe {
            let range = caret.Clone().ok()?;
            range.MoveEndpointByRange(TextPatternRangeEndpoint_End, &caret, TextPatternRangeEndpoint_Start).ok()?;
            range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -clamp(old.chars().count())).ok()?;
            // Apps count joined characters differently, so the start is adjusted until the text is exactly the old one.
            let mut found = field::tidy(&text(range.GetText(-1)));
            for _ in 0..24 {
                if same(&found, &old) {
                    break;
                }
                let step = if found.chars().count() > old.chars().count() { 1 } else { -1 };
                if range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, step).unwrap_or(0) == 0 {
                    break;
                }
                found = field::tidy(&text(range.GetText(-1)));
            }
            if !same(&found, &old) {
                return Some(Selecting::NotThere);
            }
            range.Select().ok()?;
            // Browsers carry it out in the page, a moment later.
            for _ in 0..12 {
                if selection(&element).is_some_and(|now| same(&field::tidy(&text(now.GetText(clamp(MAX_SELECTION)))), &old)) {
                    return Some(Selecting::Done);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = caret.Select();
        }
        None
    }
}

fn is_empty(element: &IUIAutomationElement) -> bool {
    // SAFETY: COM calls on live interfaces.
    unsafe {
        let value = element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId);
        value.and_then(|value| value.CurrentValue()).is_ok_and(|value| value.is_empty())
    }
}

/// Editors replace spaces with non-breaking ones.
fn same(found: &str, wanted: &str) -> bool {
    let plain = |text: &str| text.replace('\u{a0}', " ");
    let (found, wanted) = (plain(found), plain(wanted));
    !found.is_empty() && (found == wanted || is_reordered(&found, &wanted))
}

fn clamp(count: usize) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

fn text(answer: windows::core::Result<BSTR>) -> String {
    answer.map(|text| String::from_utf16_lossy(&text)).unwrap_or_default()
}

/// The first selected range: empty when there is only a caret.
fn selection(element: &IUIAutomationElement) -> Option<IUIAutomationTextRange> {
    // SAFETY: COM calls on live interfaces.
    unsafe {
        let pattern: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        if ranges.Length().ok()? < 1 { None } else { ranges.GetElement(0).ok() }
    }
}

fn is_read_only(range: &IUIAutomationTextRange) -> Option<bool> {
    // SAFETY: the variant is read as a boolean only when it says it is one.
    unsafe {
        let value = range.GetAttributeValue(UIA_IsReadOnlyAttributeId).ok()?;
        let inner = &value.Anonymous.Anonymous;
        (inner.vt == VT_BOOL).then(|| inner.Anonymous.boolVal.as_bool())
    }
}

/// `(before, after, selection)`, read in blocks: every call crosses processes.
fn around(element: &IUIAutomationElement, range: &IUIAutomationTextRange) -> (Option<String>, Option<String>, Option<String>) {
    // SAFETY: COM calls on live interfaces.
    unsafe {
        let pattern = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId);
        let whole = pattern.and_then(|pattern| pattern.DocumentRange()).ok();
        // `near` is the edge of the selection the side starts at, `far` the end that moves away from it.
        let side = |near, far, distance: i32| -> windows::core::Result<String> {
            let side = range.Clone()?;
            side.MoveEndpointByRange(near, range, far)?;
            side.MoveEndpointByUnit(far, TextUnit_Character, distance)?;
            // Browsers walk on into the rest of the page.
            if let Some(whole) = &whole {
                if side.CompareEndpoints(far, whole, far)?.signum() == distance.signum() {
                    side.MoveEndpointByRange(far, whole, far)?;
                }
            }
            Ok(field::tidy(&text(side.GetText(4 * distance.abs()))))
        };
        let before = side(TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, -clamp(BEFORE)).ok();
        let after = side(TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End, clamp(AFTER)).ok();
        let selected = field::tidy(&text(range.GetText(clamp(MAX_SELECTION + 1))));
        (
            before.map(|text| field::last_chars(&text, BEFORE).to_string()),
            after.map(|text| field::first_chars(&text, AFTER).to_string()),
            (!selected.is_empty() && selected.chars().count() <= MAX_SELECTION).then_some(selected),
        )
    }
}

/// Where the caret is on the screen. An empty range has no rectangle, so the character next to it lends its edge.
fn rectangle(range: &IUIAutomationTextRange) -> Option<[i32; 4]> {
    // SAFETY: COM calls on live interfaces; the arrays are ours to free, which `take_array` does.
    unsafe {
        let mut numbers: Vec<f64> = take_array(range.GetBoundingRectangles().ok()?);
        if numbers.len() < 4 {
            let wide = range.Clone().ok()?;
            wide.ExpandToEnclosingUnit(TextUnit_Character).ok()?;
            numbers = take_array(wide.GetBoundingRectangles().ok()?);
        }
        let [left, top, width, height] = *numbers.first_chunk::<4>()?;
        (height >= 1.0).then(|| [left as i32, top as i32, (left + width.clamp(1.0, 2.0)) as i32, (top + height) as i32])
    }
}

fn runtime_id(element: &IUIAutomationElement) -> Option<Vec<i32>> {
    // SAFETY: the array is ours to free, which `take_array` does.
    unsafe { element.GetRuntimeId().ok().map(|array| take_array(array)) }.filter(|id| !id.is_empty())
}

/// Copies a one-dimensional array out and frees it.
///
/// # Safety
/// `array` must be null or a valid array that the caller owns.
unsafe fn take_array<T: Copy>(array: *mut SAFEARRAY) -> Vec<T> {
    if array.is_null() {
        return vec![];
    }
    let mut copy = vec![];
    // SAFETY: the element size is checked before the data is read as `T`, and the array is locked while it is read.
    unsafe {
        let mut data = std::ptr::null_mut();
        let fits = (*array).cDims == 1 && (*array).cbElements as usize == size_of::<T>();
        if fits && SafeArrayAccessData(array, &mut data).is_ok() {
            if !data.is_null() {
                copy = std::slice::from_raw_parts(data.cast::<T>(), (*array).rgsabound[0].cElements as usize).to_vec();
            }
            let _ = SafeArrayUnaccessData(array);
        }
        let _ = SafeArrayDestroy(array);
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_that_hung_twice_is_asked_again_later() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let once = Strikes::one_more(None, at(0));
        assert!(!once.are_out(at(0)));
        let twice = Strikes::one_more(Some(once), at(1));
        assert!(twice.are_out(at(1)) && twice.are_out(at(5)));
        assert!(!twice.are_out(at(6)), "not for good");
        assert!(!Strikes::one_more(Some(once), at(60)).are_out(at(60)), "two slow moments an hour apart");
        assert!(!Strikes::one_more(Some(twice), at(60)).are_out(at(60)), "it starts from nothing");
    }
}
