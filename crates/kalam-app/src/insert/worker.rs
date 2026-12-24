//! Carries out one insert after the other on its own thread. Every wait has an end and keeps handling messages: while our text
//! is on offer, another program may be waiting for this very thread.
use super::clipboard::Clipboard;
use super::keys::{self, Typing};
use super::rules::{self, Chord, Hands, Move, Place, Profile, Proof, Situation, Step, Undo, ANSWER_WITHIN};
use super::{InsertDone, InsertRequest, ReplaceRequest};
use crate::context::apps::Ask;
use crate::context::field::tidy;
use crate::context::uia::{self, Selecting, Session, Uia};
use crate::context::{field_without_uia, win32};
use kalam_core::settings::InsertMethod;
use kalam_core::{AppKind, Field, FieldState, HoldReason, InsertOutcome, JobId, Target};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::Controls::{EM_EMPTYUNDOBUFFER, EM_REPLACESEL, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_DELETE, VK_F2, VK_Z};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const NO_JOB: u64 = u64::MAX;

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

const PING: Duration = ms(60);
const PING_EVERY: Duration = ms(100);
/// The paste modifier stays down until the text was taken, but no longer than this.
const HOLD_CHORD: Duration = ms(100);
/// Time to look whether the text arrived before reporting it. Browsers show it to others a moment after they show it to the
/// user. The reported time is that of the arrival, not of the proof.
const READING_BACK: Duration = ms(500);
/// Windows remembers that a key went down only until any program asks, so during a dictation we also look at the keys
/// themselves. A finger stays on a key longer than this.
const LOOK_AT_KEYS_EVERY: Duration = ms(25);
/// Nobody is watched longer than this, should a dictation never end.
const LONGEST_DICTATION: Duration = Duration::from_secs(20 * 60);
/// Where the text cannot be read, it is taken back only this soon after it was typed: the keys are watched for that long.
const CAN_BE_UNDONE: Duration = Duration::from_secs(60);
/// A field that can be read but does not show the text yet: its app is busy and may fetch it (again) this late.
const UNSEEN: Duration = ms(4000);
/// Remote desktops need to tell the other side about the new clipboard before the paste key arrives.
const FORWARDING: Duration = ms(250);
const SAVING: Duration = ms(400);
/// A copy of the clipboard that was not needed is thrown away after this.
const KEEP_COPY: Duration = ms(60_000);

// ------------------------------------------------------------------ between the threads

/// Wakes a thread that waits for messages.
pub struct Event(HANDLE);
// SAFETY: event handles may be used from any thread.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

impl Event {
    pub fn new() -> windows::core::Result<Event> {
        // SAFETY: an unnamed event that resets itself.
        unsafe { CreateEventW(None, false, false, None) }.map(Event)
    }

    pub fn set(&self) {
        // SAFETY: the handle lives as long as `self`.
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        drop(win32::Owned(self.0));
    }
}

/// What the supervisor may tell a worker that is in the middle of something.
pub struct Signals {
    pub wake: Event,
    /// It took too long: another worker has its place, and it must not touch anything any more.
    pub abandoned: AtomicBool,
    pub cancelled: AtomicU64,
}

pub enum Task {
    Prepare,
    Insert(Box<InsertRequest>, Instant),
    Replace(Box<ReplaceRequest>, Instant),
    Copy(String),
    Selection(Box<Target>, Instant),
}

pub enum Reply {
    Inserted(InsertDone),
    Selection(Option<String>),
    /// Ready for the next task.
    Free,
    /// Something unexpected happened inside; this worker is gone.
    Broken,
}

/// Waits until `done`, handling messages. Returns whether it was done in time.
fn wait_until(signals: &Signals, until: Instant, mut done: impl FnMut() -> bool) -> bool {
    loop {
        let mut message = MSG::default();
        // SAFETY: handles this thread's own messages; messages sent by other programs are delivered inside the call.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        if done() {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || signals.abandoned.load(Ordering::Relaxed) {
            return false;
        }
        let left = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).clamp(1, 60_000);
        // SAFETY: the event outlives the call.
        unsafe { MsgWaitForMultipleObjectsEx(Some(&[signals.wake.0]), left, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    }
}

/// The same for things that do not wake this thread, such as the window in front.
fn poll_until(signals: &Signals, until: Instant, mut done: impl FnMut() -> bool) -> bool {
    loop {
        if done() {
            return true;
        }
        let now = Instant::now();
        if now >= until || signals.abandoned.load(Ordering::Relaxed) {
            return false;
        }
        wait_until(signals, until.min(now + ms(3)), || false);
    }
}

// ------------------------------------------------------------------ the worker

struct Landed {
    outcome: InsertOutcome,
    at: Instant,
    /// The clipboard may be given back from then on.
    release_at: Instant,
    /// This field can be read and still shows what it showed before.
    unseen: Option<Box<(Target, Field)>>,
}

/// Where it goes, and how this app wants it.
struct Spot<'a> {
    target: &'a Target,
    field: &'a Field,
    profile: Profile,
}

enum Attempt {
    Landed(Landed),
    /// It is certain that nothing arrived.
    Nothing,
    Stop(HoldReason),
}

/// What we typed last, for taking it back.
struct Last {
    window: isize,
    control: isize,
    /// As it was asked for, and as it was typed after shaping.
    asked: String,
    typed: String,
    step: Step,
    /// The user has pressed keys since.
    touched: bool,
    at: Instant,
}

/// The text was taken back from the clipboard while an app might still react to our paste key.
struct Linger {
    window: isize,
    /// How long the window has to answer before the key counts as handled.
    needed: Duration,
    answering_since: Instant,
    give_up: Instant,
}

struct Worker {
    signals: Arc<Signals>,
    clipboard: Clipboard,
    uia: Option<Uia>,
    /// What worked in an app where the usual way did not.
    learned: HashMap<String, Step>,
    last: Option<Last>,
    typing: Typing,
    /// The user pressed writing keys since the dictation began.
    typed: bool,
    /// Until when the keys are looked at between tasks.
    watch_until: Option<Instant>,
    linger: Option<Linger>,
}

/// One text on its way.
struct Job<'a> {
    id: JobId,
    asked: &'a str,
    method: InsertMethod,
    until: Instant,
}

/// The body of the worker thread. Ends when the supervisor drops its end or abandons it.
pub fn run(signals: Arc<Signals>, tasks: &Receiver<Task>, reply: impl Fn(Reply)) {
    let Ok(clipboard) = Clipboard::new() else { return };
    let mut worker = Worker {
        signals,
        clipboard,
        uia: None,
        learned: HashMap::new(),
        last: None,
        typing: Typing::default(),
        typed: false,
        watch_until: None,
        linger: None,
    };
    while !worker.signals.abandoned.load(Ordering::Relaxed) {
        match tasks.try_recv() {
            Ok(task) => {
                // After a panic the state cannot be trusted; ending here makes the supervisor start afresh.
                if catch_unwind(AssertUnwindSafe(|| worker.carry_out(task, &reply))).is_err() {
                    reply(Reply::Broken);
                    return;
                }
                if worker.signals.abandoned.load(Ordering::Relaxed) {
                    return;
                }
                reply(Reply::Free);
            }
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => worker.idle(),
        }
    }
}

impl Worker {
    fn carry_out(&mut self, task: Task, reply: &impl Fn(Reply)) {
        match task {
            Task::Prepare => self.prepare(),
            Task::Insert(request, asked_at) => self.answer(request.id, asked_at, reply, |worker, visit| worker.insert(&request, asked_at, visit)),
            Task::Replace(request, asked_at) => self.answer(request.id, asked_at, reply, |worker, visit| worker.replace(&request, asked_at, visit)),
            Task::Copy(text) => {
                self.linger = None;
                self.clipboard.copy(&text);
            }
            Task::Selection(target, until) => {
                let selection = self.copy_selection(&target, until);
                reply(Reply::Selection(selection));
            }
        }
    }

    /// Between tasks: sleeps until something happens, and gives the clipboard back when an app that was stuck has moved on.
    fn idle(&mut self) {
        if self.watch_until.is_some_and(|until| Instant::now() >= until) {
            self.watch_until = None;
        }
        let next = if self.watch_until.is_some() {
            LOOK_AT_KEYS_EVERY
        } else if self.linger.is_some() {
            PING_EVERY
        } else if self.clipboard.has_copy() {
            KEEP_COPY
        } else {
            // Nothing to look after. Tasks and messages wake us.
            Duration::from_secs(3600)
        };
        let mut woken = false;
        wait_until(&self.signals, Instant::now() + next, || std::mem::replace(&mut woken, true));
        if self.watch_until.is_some() {
            self.note_typing();
        }
        self.clipboard.forget_old_copy(KEEP_COPY);
        self.tend_linger();
    }

    fn tend_linger(&mut self) {
        let Some(linger) = &mut self.linger else { return };
        let now = Instant::now();
        if win32::is_window(linger.window) && !win32::is_responsive(linger.window, PING) {
            linger.answering_since = Instant::now();
        }
        if linger.answering_since.elapsed() >= linger.needed || now >= linger.give_up || self.clipboard.is_lost() {
            self.linger = None;
            self.give_back();
        }
    }

    /// Some apps come back for the text: until it is certain that they have it, the old clipboard must not be there.
    fn keep_offering(&mut self, landed: &Landed) {
        let look = |worker: &Worker, until: Instant| wait_until(&worker.signals, until, || worker.clipboard.is_lost());
        if look(self, landed.release_at) {
            return;
        }
        let Some(unseen) = &landed.unseen else { return };
        let (target, field) = &**unseen;
        while landed.at.elapsed() < UNSEEN && self.shows_nothing_new(target, field) {
            if look(self, Instant::now() + ms(60)) {
                return;
            }
        }
        look(self, Instant::now() + ms(60));
    }

    fn shows_nothing_new(&mut self, target: &Target, field: &Field) -> bool {
        field.before.is_some() && self.read_back(target, field) == field.before
    }

    fn give_back(&mut self) {
        if !self.clipboard.restore() {
            // Another program is busy with it. Between tasks we try again.
            let now = Instant::now();
            self.linger = Some(Linger { window: 0, needed: Duration::ZERO, answering_since: now, give_up: now });
        }
    }

    fn pause(&self, time: Duration) {
        wait_until(&self.signals, Instant::now() + time, || false);
    }

    /// The last word before anything is sent to an app.
    fn may_go_on(&self, id: JobId) -> Result<(), HoldReason> {
        let stopped = self.signals.abandoned.load(Ordering::SeqCst) || self.signals.cancelled.load(Ordering::SeqCst) == id;
        if stopped { Err(HoldReason::Error) } else { Ok(()) }
    }

    /// Asks UI Automation without going deaf: the app we ask may itself be waiting for our clipboard.
    fn question<R: Send + 'static>(&mut self, within: Duration, ask: impl FnOnce(&Session) -> R + Send + 'static) -> Option<R> {
        let (answer, answers) = channel();
        let signals = self.signals.clone();
        let asked = self.uia.get_or_insert_with(Uia::start).ask(move |session| {
            let _ = answer.send(ask(session));
            signals.wake.set();
        });
        let mut got = None;
        if asked {
            wait_until(&self.signals, Instant::now() + within, || {
                got = answers.try_recv().ok();
                got.is_some()
            });
        }
        if got.is_none() {
            // It may be stuck. The next question gets a new worker.
            self.uia = None;
        }
        got
    }

    // -------------------------------------------------------------- tasks

    /// Key-down. The user is talking, so there is time to copy the clipboard.
    fn prepare(&mut self) {
        self.note_typing();
        self.typing = Typing::watch();
        self.typed = false;
        self.watch_until = Some(Instant::now() + LONGEST_DICTATION);
        let focus = win32::focus_now();
        // Classic edit controls take the text directly.
        if focus.control == 0 || !rules::is_edit_control(&win32::class_of(focus.control)) {
            self.clipboard.save(SAVING);
        }
    }

    fn note_typing(&mut self) {
        if self.typing.happened() {
            self.typed = true;
            if let Some(last) = &mut self.last {
                last.touched = true;
            }
        }
    }

    /// Runs `work`, reports once, and tidies up afterwards.
    fn answer(
        &mut self,
        id: JobId,
        asked_at: Instant,
        reply: &impl Fn(Reply),
        work: impl FnOnce(&mut Worker, &mut Option<Visit>) -> Result<Landed, HoldReason>,
    ) {
        let mut visit = None;
        let result = work(self, &mut visit);
        let (outcome, at) = match &result {
            Ok(landed) => (landed.outcome.clone(), landed.at),
            Err(reason) => (InsertOutcome::Held(*reason), Instant::now()),
        };
        // What we pressed ourselves is not the user typing.
        self.typing = Typing::watch();
        self.typed = false;
        self.watch_until = self.last.is_some().then(|| Instant::now() + CAN_BE_UNDONE);
        if self.signals.abandoned.load(Ordering::SeqCst) {
            return;
        }
        reply(Reply::Inserted(InsertDone { id, outcome, ms: at.saturating_duration_since(asked_at).as_secs_f32() * 1000.0 }));
        if let Some(visit) = visit.filter(|visit| win32::focus_now().root == visit.at) {
            // Not `bring_to_front`: if another window comes to the front now, the user wanted that.
            for _ in 0..2 {
                // SAFETY: a plain call by handle.
                let _ = unsafe { SetForegroundWindow(win32::hwnd(visit.from)) };
                if poll_until(&self.signals, Instant::now() + ms(80), || win32::focus_now().root != visit.at) {
                    break;
                }
                keys::claim_input();
            }
        }
        if self.linger.is_none() {
            if let Ok(landed) = result {
                self.keep_offering(&landed);
            }
            self.give_back();
        }
    }

    fn insert(&mut self, request: &InsertRequest, asked_at: Instant, visit: &mut Option<Visit>) -> Result<Landed, HoldReason> {
        let here = request.at_current_focus || request.target.hwnd == 0;
        let (target, field) = if here { self.look_here() } else { (request.target.clone(), request.field.clone()) };
        let insisted = here || matches!(request.method, InsertMethod::Paste | InsertMethod::Type);
        if let Some(reason) = rules::refusal(&target, &field, request.method, insisted) {
            return Err(reason);
        }
        let job = Job { id: request.id, asked: &request.text, method: request.method, until: asked_at + ANSWER_WITHIN };
        self.reach(&job, &target, &field, here, visit)?;
        self.put(&job, &target, &field)
    }

    /// "Wherever the caret is now."
    fn look_here(&mut self) -> (Target, Field) {
        let (target, focus) = win32::target_now();
        let mut field = field_without_uia(&target, &focus);
        let ask = win32::questions_for(&target);
        if field.runtime_id.is_empty() && field.state == FieldState::Unknown && ask != Ask::Nothing && !uia::is_struck_out(&target.exe) {
            let asked = target.clone();
            if let Some(Some(seen)) = self.question(ms(300), move |session| session.read(&asked, ask, ms(200))) {
                field = seen;
            }
        }
        (target, field)
    }

    /// Gets the keyboard to the field the text belongs to, or says why not.
    fn reach(&mut self, job: &Job, target: &Target, field: &Field, here: bool, visit: &mut Option<Visit>) -> Result<(), HoldReason> {
        if !win32::is_window(target.hwnd) {
            return Err(HoldReason::TargetGone);
        }
        // An earlier paste key may still be on its way to this window; a second one would meet it.
        while self.linger.as_ref().is_some_and(|linger| linger.window == target.hwnd) {
            if Instant::now() >= job.until {
                return Err(HoldReason::TargetBusy);
            }
            self.pause(PING_EVERY);
            self.tend_linger();
        }
        self.wait_for_answers(target.hwnd, job)?;
        if here {
            return Ok(());
        }
        self.note_typing();
        for _ in 0..4 {
            let (place, from) = self.place(target, field)?;
            let same_page = win32::title_of(target.hwnd) == target.title;
            let arrived = match rules::after_moving(place, self.typed, same_page) {
                Move::TypeHere => return Ok(()),
                Move::Hold(reason) => return Err(reason),
                Move::ReturnToWindow => {
                    self.may_go_on(job.id)?;
                    if visit.is_none() && from != 0 {
                        *visit = Some(Visit { at: target.hwnd, from });
                    }
                    self.bring_to_front(target.hwnd)
                }
                Move::ReturnToField => {
                    self.may_go_on(job.id)?;
                    self.return_to_field(target, field)
                }
            };
            if !arrived {
                break;
            }
        }
        Err(HoldReason::TargetGone)
    }

    /// A frozen app gets time to recover. Nothing has been sent to it yet.
    fn wait_for_answers(&self, window: isize, job: &Job) -> Result<(), HoldReason> {
        while !win32::is_responsive(window, PING_EVERY) {
            self.may_go_on(job.id)?;
            if Instant::now() >= job.until || !win32::is_window(window) {
                return Err(HoldReason::TargetBusy);
            }
            self.pause(ms(50));
        }
        Ok(())
    }

    /// Where the keyboard is compared with where it should be, and the window in front.
    fn place(&mut self, target: &Target, field: &Field) -> Result<(Place, isize), HoldReason> {
        // Between two windows there is a moment without any; menus close by themselves or by the user.
        poll_until(&self.signals, Instant::now() + ms(150), || {
            let focus = win32::focus_now();
            focus.root != 0 && (focus.root != target.hwnd || focus.control != 0 || target.focus_hwnd == 0)
        });
        if !poll_until(&self.signals, Instant::now() + ms(20), || !win32::focus_now().in_menu) {
            let mut closed = false;
            for _ in 0..30 {
                self.pause(ms(50));
                closed = !win32::focus_now().in_menu;
                if closed {
                    break;
                }
            }
            if !closed {
                return Err(HoldReason::UserMovedOn);
            }
        }
        let focus = win32::focus_now();
        if !win32::is_window(target.hwnd) {
            return Ok((Place::WindowGone, focus.root));
        }
        if focus.root != target.hwnd {
            return Ok((Place::OtherWindow, focus.root));
        }
        // Chromium moves the focus between its helper windows without the user doing anything; its own answer below counts.
        let is_browser = |window: isize| win32::class_of(window).starts_with("Chrome_");
        let known = target.focus_hwnd != 0 && focus.control != target.focus_hwnd && win32::is_window(target.focus_hwnd);
        if known && !(is_browser(focus.control) && is_browser(target.focus_hwnd)) {
            return Ok((Place::OtherField, focus.root));
        }
        if !self.can_ask(target, field) || field.state != FieldState::Editable {
            return Ok((Place::Same, focus.root));
        }
        let (id, all) = (field.runtime_id.clone(), win32::questions_for(target) != Ask::TextOnly);
        let asked = self.question(ms(150), move |session| {
            let now = session.focused_now(all)?;
            let is_same = now.id == id;
            Some((is_same, now.password && !is_same, is_same || session.is_alive(&id)))
        });
        match asked.flatten() {
            Some((_, true, _)) => Err(HoldReason::Password),
            Some((false, _, true)) => Ok((Place::OtherField, focus.root)),
            Some((false, _, false)) => Ok((Place::FieldGone, focus.root)),
            // No answer is no reason to refuse.
            Some((true, ..)) | None => Ok((Place::Same, focus.root)),
        }
    }

    /// The field was read through UI Automation, so it can be asked again.
    fn can_ask(&self, target: &Target, field: &Field) -> bool {
        !field.runtime_id.is_empty()
            && !rules::is_edit_control(&target.focus_class)
            && win32::questions_for(target) != Ask::Nothing
            && !uia::is_struck_out(&target.exe)
    }

    /// Joining the input queues of both programs would be simpler, but then a frozen one freezes us too.
    fn bring_to_front(&self, window: isize) -> bool {
        // SAFETY: plain calls by handle; the restore is posted, so it does not wait for the other program.
        unsafe {
            if IsIconic(win32::hwnd(window)).as_bool() {
                let _ = ShowWindowAsync(win32::hwnd(window), SW_RESTORE);
            }
        }
        for _ in 0..6 {
            // SAFETY: as above.
            let _ = unsafe { SetForegroundWindow(win32::hwnd(window)) };
            if poll_until(&self.signals, Instant::now() + ms(80), || win32::focus_now().root == window) {
                return true;
            }
            keys::claim_input();
        }
        false
    }

    fn return_to_field(&mut self, target: &Target, field: &Field) -> bool {
        let (id, control) = (field.runtime_id.clone(), target.focus_hwnd);
        let by_id = self.can_ask(target, field);
        let done = self.question(ms(400), move |session| if by_id { session.return_to(&id) } else { session.return_to_window(control) });
        if done == Some(true) {
            self.pause(ms(30));
        }
        done == Some(true)
    }

    // -------------------------------------------------------------- putting it in

    fn put(&mut self, job: &Job, target: &Target, field: &Field) -> Result<Landed, HoldReason> {
        let spot = Spot { target, field, profile: rules::profile(target) };
        let profile = &spot.profile;
        let text = rules::shape(job.asked, profile, field);
        if text.is_empty() {
            return Err(HoldReason::NoTextField);
        }
        let edit_control = target.focus_hwnd != 0 && rules::is_edit_control(&target.focus_class);
        if !edit_control {
            self.clipboard.save(SAVING);
        }
        let types_text = matches!(target.kind, AppKind::Terminal | AppKind::Spreadsheet);
        let steps = rules::plan(
            profile,
            &Situation {
                text: &text,
                method: job.method,
                edit_control,
                text_field: field.state == FieldState::Editable || types_text || win32::focus_now().has_caret(),
                lossy: !edit_control && self.clipboard.is_lossy(),
                learned: self.learned.get(&target.exe).copied(),
            },
        );
        for (tried, step) in steps.iter().enumerate() {
            self.may_go_on(job.id)?;
            let attempt = match step {
                Step::Edit => self.edit(job, target, &text)?,
                Step::Paste(chord) => self.paste(job, &spot, *chord, &text)?,
                Step::Type => self.type_letters(job, &spot, &text)?,
            };
            match attempt {
                Attempt::Landed(landed) => {
                    if tried > 0 {
                        self.learned.insert(target.exe.clone(), *step);
                    }
                    self.last = Some(Last {
                        window: target.hwnd,
                        control: target.focus_hwnd,
                        asked: job.asked.into(),
                        typed: text,
                        step: *step,
                        touched: false,
                        at: Instant::now(),
                    });
                    return Ok(landed);
                }
                Attempt::Nothing if Instant::now() < job.until => {}
                Attempt::Nothing => break,
                Attempt::Stop(reason) => return Err(reason),
            }
        }
        Err(if field.state == FieldState::Editable { HoldReason::Error } else { HoldReason::NoTextField })
    }

    /// The text before the caret, if this app shows it.
    fn read_back(&mut self, target: &Target, field: &Field) -> Option<String> {
        if target.focus_hwnd != 0 && rules::is_edit_control(&target.focus_class) {
            let text = win32::edit_text(target.focus_hwnd, &target.focus_class)?;
            return Some(tidy(&String::from_utf16_lossy(&text.units[text.start.saturating_sub(400)..text.start])));
        }
        if !self.can_ask(target, field) {
            return None;
        }
        let id = field.runtime_id.clone();
        self.question(ms(150), move |session| session.text_before_caret(&id)).flatten()
    }

    fn is_there(&mut self, target: &Target, field: &Field, text: &str, until: Instant) -> bool {
        let mut wait = ms(5);
        loop {
            match self.read_back(target, field) {
                Some(now) if rules::landed(&now, field.before.as_deref(), text) => return true,
                // Now and then a browser has no answer while it lays out the page.
                None if !self.can_ask(target, field) => return false,
                _ if Instant::now() + wait >= until => return false,
                _ => self.pause(wait),
            }
            wait = (wait * 2).min(ms(40));
        }
    }

    fn edit(&mut self, job: &Job, target: &Target, text: &str) -> Result<Attempt, HoldReason> {
        let (control, class) = (target.focus_hwnd, target.focus_class.as_str());
        let before = win32::edit_text(control, class);
        let caret = win32::edit_selection(control);
        let units: Vec<u16> = rules::with_crlf(text).encode_utf16().chain([0]).collect();
        let left = job.until.saturating_duration_since(Instant::now()).min(ms(800));
        self.may_go_on(job.id)?;
        if !rules::is_rich_edit(class) {
            // It remembers one step and adds neighbouring texts to it: Ctrl+Z would also take back what stood there before.
            win32::ask(control, EM_EMPTYUNDOBUFFER, 0, 0, PING);
        }
        // 1 = it can be undone.
        let taken = win32::ask(control, EM_REPLACESEL, 1, units.as_ptr() as isize, left).is_some();
        let at = Instant::now();
        if !taken {
            // Either the system took the message back, or the control is still at work on it. Its text will tell.
            self.wait_for_answers(control, job)?;
        }
        let landed = |outcome| Attempt::Landed(Landed { outcome, at, release_at: at, unseen: None });
        Ok(match (before, win32::edit_text(control, class)) {
            (Some(before), Some(after)) if after.start > before.start => {
                let arrived = tidy(&String::from_utf16_lossy(&after.units[before.start.min(after.start)..after.start]));
                // Anything else means the control changed or cut it, by its own rules.
                landed(if arrived == tidy(text) { InsertOutcome::Verified } else { InsertOutcome::Delivered })
            }
            (Some(_), Some(_)) => Attempt::Nothing,
            _ if win32::edit_selection(control) > caret => landed(InsertOutcome::Delivered),
            _ if taken => landed(InsertOutcome::Sent),
            _ => Attempt::Nothing,
        })
    }

    fn type_letters(&mut self, job: &Job, spot: &Spot, text: &str) -> Result<Attempt, HoldReason> {
        let target = spot.target;
        if !self.free_modifiers(&[]) {
            return Ok(Attempt::Stop(HoldReason::ModifiersHeld));
        }
        let layout = keys::layout_of(target.thread_id);
        for batch in rules::presses(text, 32) {
            self.may_go_on(job.id)?;
            if win32::focus_now().root != target.hwnd {
                return Ok(Attempt::Stop(HoldReason::UserMovedOn));
            }
            if !keys::press(&batch, spot.profile.enter_sends, layout) {
                return Ok(Attempt::Stop(HoldReason::Error));
            }
            self.pause(ms(4));
        }
        let at = Instant::now();
        let verified = self.is_there(target, spot.field, text, at + READING_BACK);
        let outcome = if verified { InsertOutcome::Verified } else { InsertOutcome::Sent };
        Ok(Attempt::Landed(Landed { outcome, at, release_at: at, unseen: None }))
    }

    fn free_modifiers(&self, harmless: &[windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY]) -> bool {
        keys::free_modifiers(harmless, ms(150), |time| self.pause(time))
    }

    fn paste(&mut self, job: &Job, spot: &Spot, chord: Chord, text: &str) -> Result<Attempt, HoldReason> {
        // Again after the user copied something in the middle of it, or when a helper process turns out to do the reading.
        let mut lenient = false;
        for _ in 0..3 {
            match self.paste_once(job, spot, chord, text, lenient)? {
                Pasted::Done(attempt) => return Ok(attempt),
                Pasted::Interrupted => {}
                Pasted::HelperRefused => lenient = true,
            }
        }
        Ok(Attempt::Nothing)
    }

    fn paste_once(&mut self, job: &Job, spot: &Spot, chord: Chord, text: &str, lenient: bool) -> Result<Pasted, HoldReason> {
        let Spot { target, field, profile } = spot;
        self.clipboard.save(SAVING);
        if !self.free_modifiers(&keys::harmless(chord)) {
            return Ok(Pasted::Done(Attempt::Stop(HoldReason::ModifiersHeld)));
        }
        let layout = keys::layout_of(target.thread_id);
        if profile.grid && text.contains('\n') {
            // Inside the cell line breaks stay in the cell.
            self.may_go_on(job.id)?;
            keys::tap(VK_F2, layout);
            self.pause(ms(60));
        }
        // Whatever an earlier attempt left on offer is replaced by this.
        self.linger = None;
        if !self.clipboard.offer(text, &[target.pid, target.focus_pid], profile.forwards_clipboard, lenient) {
            return Ok(Pasted::Done(Attempt::Nothing));
        }
        if profile.forwards_clipboard {
            self.pause(FORWARDING);
        }
        let focus = win32::focus_now();
        if focus.root != target.hwnd || focus.in_menu {
            return Ok(Pasted::Done(Attempt::Stop(HoldReason::UserMovedOn)));
        }
        self.may_go_on(job.id)?;
        self.clipboard.arm();
        let sent_at = Instant::now();
        if !keys::press_chord(chord, layout) {
            keys::release_chord(chord, layout);
            self.clipboard.disarm();
            return Ok(Pasted::Done(Attempt::Stop(HoldReason::Error)));
        }
        let clipboard = &self.clipboard;
        wait_until(&self.signals, sent_at + HOLD_CHORD, || clipboard.served_at().is_some() || clipboard.is_lost());
        keys::release_chord(chord, layout);
        if let Some(refused) = self.wait_for_reader(job, spot, sent_at) {
            return Ok(refused);
        }
        let served_at = self.clipboard.served_at().unwrap_or(sent_at);
        let proof = self.clipboard.proof();
        let verified = self.is_there(target, field, text, served_at + READING_BACK);
        let outcome = match proof {
            _ if verified => InsertOutcome::Verified,
            Proof::Target => InsertOutcome::Delivered,
            Proof::Unknown | Proof::Nobody => InsertOutcome::Sent,
        };
        let late = profile.hands == Hands::Elsewhere;
        let release_at = served_at + rules::linger(proof, verified, self.clipboard.is_watched_by_nameless(), late);
        let unseen = (!verified && self.shows_nothing_new(target, field)).then(|| Box::new(((*target).clone(), (*field).clone())));
        Ok(Pasted::Done(Attempt::Landed(Landed { outcome, at: served_at, release_at, unseen })))
    }

    /// None: someone took the text. Otherwise nobody did, and nobody will.
    fn wait_for_reader(&mut self, job: &Job, spot: &Spot, sent_at: Instant) -> Option<Pasted> {
        let Spot { target, field, profile } = spot;
        // Only time in which the app was answering counts.
        let mut answering_since = sent_at;
        let mut answers = true;
        loop {
            let clipboard = &self.clipboard;
            let next = (Instant::now() + PING_EVERY).min(job.until);
            wait_until(&self.signals, next, || clipboard.served_at().is_some() || clipboard.is_lost());
            if self.clipboard.served_at().is_some() {
                return None;
            }
            if self.clipboard.is_lost() {
                return Some(Pasted::Interrupted);
            }
            let out_of_time = Instant::now() >= job.until;
            if out_of_time || self.may_go_on(job.id).is_err() {
                self.take_back(target, profile);
                // The app may have come for it at the last moment.
                if self.clipboard.served_at().is_some() {
                    return None;
                }
                let reason = match field.state {
                    _ if !out_of_time => HoldReason::Error,
                    FieldState::Editable => HoldReason::TargetBusy,
                    _ if !answers => HoldReason::TargetBusy,
                    _ => HoldReason::NoTextField,
                };
                return Some(Pasted::Done(Attempt::Stop(reason)));
            }
            answers = win32::is_responsive(target.hwnd, PING);
            if !answers {
                answering_since = Instant::now();
            }
            if answering_since.elapsed() >= profile.hands.patience() {
                if self.clipboard.refused_stranger() && win32::focus_now().root == target.hwnd {
                    return Some(Pasted::HelperRefused);
                }
                self.take_back(target, profile);
                return if self.clipboard.served_at().is_some() { None } else { Some(Pasted::Done(Attempt::Nothing)) };
            }
        }
    }

    /// A paste key that is handled only now gets nothing. The user's clipboard comes back when that can no longer happen.
    fn take_back(&mut self, target: &Target, profile: &Profile) {
        if self.clipboard.served_at().is_some() {
            return;
        }
        self.clipboard.disarm();
        let needed = if profile.hands == Hands::Elsewhere { ms(1500) } else { ms(700) };
        let now = Instant::now();
        self.linger = Some(Linger { window: target.hwnd, needed, answering_since: now, give_up: now + ms(30_000) });
    }

    // -------------------------------------------------------------- taking it back

    fn replace(&mut self, request: &ReplaceRequest, asked_at: Instant, visit: &mut Option<Visit>) -> Result<Landed, HoldReason> {
        let here = request.target.hwnd == 0;
        let (target, field) = if here { self.look_here() } else { (request.target.clone(), request.field.clone()) };
        if let Some(reason) = rules::refusal(&target, &field, request.method, true) {
            return Err(reason);
        }
        let job = Job { id: request.id, asked: &request.text, method: request.method, until: asked_at + ANSWER_WITHIN };
        self.reach(&job, &target, &field, here, visit)?;
        // What stands there is what we made of it.
        let last = self.last.as_ref().filter(|last| last.window == target.hwnd && last.control == target.focus_hwnd);
        let last = last.filter(|last| last.asked == request.old || last.typed == request.old);
        let old = last.map_or(request.old.clone(), |last| last.typed.clone());
        if old.is_empty() {
            return Err(HoldReason::Error);
        }
        self.may_go_on(job.id)?;
        let selected = if rules::is_edit_control(&target.focus_class) {
            select_in_edit(&target, &old)
        } else if self.can_ask(&target, &field) {
            let (id, wanted) = (field.runtime_id.clone(), old.clone());
            self.question(ms(700), move |session| session.select_before_caret(&id, &wanted)).unwrap_or(Selecting::Impossible)
        } else {
            Selecting::Impossible
        };
        match selected {
            Selecting::Done => {}
            Selecting::NotThere => return Err(HoldReason::Error),
            Selecting::Impossible => self.undo(&job, &target, &field, &old)?,
        }
        // What stood before the caret is not known exactly any more.
        let field = Field { before: None, after: None, selection: None, ..field };
        if !request.text.is_empty() {
            return self.put(&job, &target, &field);
        }
        self.last = None;
        if selected == Selecting::Done {
            self.free_modifiers(&[]);
            self.may_go_on(job.id)?;
            keys::tap(VK_DELETE, keys::layout_of(target.thread_id));
        }
        Ok(Landed { outcome: InsertOutcome::Sent, at: Instant::now(), release_at: Instant::now(), unseen: None })
    }

    /// For apps that hide their text. Only right after our own insert, with no key pressed since.
    fn undo(&mut self, job: &Job, target: &Target, field: &Field, old: &str) -> Result<(), HoldReason> {
        let ours = self.last.as_ref().filter(|last| {
            !last.touched && !self.typed && last.at.elapsed() < CAN_BE_UNDONE && last.window == target.hwnd && last.control == target.focus_hwnd && last.typed == old
        });
        let Some(step) = ours.map(|last| last.step) else { return Err(HoldReason::Error) };
        if self.read_back(target, field).is_some_and(|now| !rules::is_before_caret(&now, old)) {
            return Err(HoldReason::Error);
        }
        if !self.free_modifiers(&[]) {
            return Err(HoldReason::ModifiersHeld);
        }
        self.may_go_on(job.id)?;
        let layout = keys::layout_of(target.thread_id);
        if rules::profile(target).undo == Undo::CtrlZ && matches!(step, Step::Paste(_)) {
            keys::ctrl_with(VK_Z, layout);
        } else {
            keys::backspace(rules::backspaces(old).ok_or(HoldReason::Error)?, layout);
        }
        self.last = None;
        // Until it is gone, a new text would land beside it.
        let until = Instant::now() + ms(500);
        loop {
            self.pause(ms(60));
            match self.read_back(target, field) {
                Some(now) if rules::is_before_caret(&now, old) => {
                    if Instant::now() >= until {
                        return Err(HoldReason::Error);
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    // -------------------------------------------------------------- the selected text

    /// Ctrl+C, and the user's clipboard back. None: nothing is selected, or this app must not be asked that way.
    fn copy_selection(&mut self, target: &Target, until: Instant) -> Option<String> {
        // In a terminal Ctrl+C ends the running program.
        let forbidden = target.elevated || matches!(target.kind, AppKind::Terminal | AppKind::RemoteDesktop);
        if forbidden || target.hwnd == 0 || win32::focus_now().root != target.hwnd || !win32::is_responsive(target.hwnd, PING) {
            return None;
        }
        if rules::is_edit_control(&target.focus_class) {
            let text = win32::edit_text(target.focus_hwnd, &target.focus_class)?;
            return Some(tidy(&String::from_utf16_lossy(&text.units[text.start..text.end]))).filter(|text| !text.is_empty());
        }
        self.clipboard.save(ms(150));
        // The user is holding the hotkey, so waiting for them to let go is pointless.
        keys::free_modifiers(&keys::harmless(Chord::CtrlV), Duration::ZERO, |time| self.pause(time.min(ms(5))));
        if self.signals.abandoned.load(Ordering::SeqCst) || Instant::now() >= until {
            return None;
        }
        let before = self.clipboard.sequence();
        keys::ctrl_with(VK_C, keys::layout_of(target.thread_id));
        let mut copied = None;
        while copied.is_none() && Instant::now() < until {
            self.pause(ms(10));
            if self.clipboard.sequence() != before {
                copied = self.clipboard.read_text();
            }
        }
        let after = self.clipboard.sequence();
        if after != before {
            // The app may still be adding formats.
            self.pause(ms(20));
            self.clipboard.restore_over(self.clipboard.sequence());
        }
        let copied = copied?;
        let whole_line = rules::is_whole_line_copy(target.kind, &copied.text, &copied.formats, &copied.editor_data);
        (!whole_line && !copied.text.trim().is_empty()).then(|| tidy(&copied.text))
    }
}

/// The window we went to, and the one the user is really in.
struct Visit {
    at: isize,
    from: isize,
}

enum Pasted {
    Done(Attempt),
    /// The user copied something else before the app came for the text.
    Interrupted,
    HelperRefused,
}

fn select_in_edit(target: &Target, old: &str) -> Selecting {
    let Some(text) = win32::edit_text(target.focus_hwnd, &target.focus_class) else { return Selecting::Impossible };
    let line_break = if rules::is_rich_edit(&target.focus_class) { "\r" } else { "\r\n" };
    let wanted: Vec<u16> = tidy(old).replace('\n', line_break).encode_utf16().collect();
    if text.start != text.end || !text.units[..text.start].ends_with(&wanted) {
        return Selecting::NotThere;
    }
    let from = text.start - wanted.len();
    match win32::ask(target.focus_hwnd, EM_SETSEL, from, text.start as isize, ms(300)) {
        Some(_) => Selecting::Done,
        None => Selecting::NotThere,
    }
}
