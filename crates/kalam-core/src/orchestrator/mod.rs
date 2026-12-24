//! The brain: a pure state machine. Inputs in, effects out, no clock and no I/O of its own, so every hang and race can be
//! reproduced in a unit test. The app crate executes the effects and feeds back what happened.
//!
//! * `recording`: from the key press to the end of the recording
//! * `results`: what the engine answers, second opinions, retries, the offline queue
//! * `typing`: putting texts into apps, in order, one at a time
//! * `pill`: what the user sees
use crate::data::RowStatus;
use crate::settings::{InsertMethod, PillMode, Settings};
use crate::types::*;
use std::collections::VecDeque;
use std::time::Duration;

mod job;
mod pill;
mod recording;
mod results;
mod typing;

#[cfg(test)]
mod model_check;
#[cfg(test)]
mod tests;

use job::{End, Job, Stage, Words};
use pill::Card;
use recording::Keys;
use typing::Typing;

/// Monotonic time since the app started.
pub type Now = Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyId {
    Dictate,
    PasteLast,
    EditSelection,
}

#[derive(Clone, Debug)]
pub enum Input {
    HotkeyDown(HotkeyId),
    /// Always sent, even when Windows loses the release (the input thread checks the real key state).
    HotkeyUp(HotkeyId),
    /// Between down and up, soon after the press: it was a shortcut such as Ctrl+C with the right Ctrl key. Nothing of
    /// what the press did may remain.
    HotkeyTakenBack(HotkeyId),
    /// Esc is only grabbed while we asked for it with `Effect::GrabEsc(true)`.
    Esc,
    PillClicked(PillButton),
    /// First real samples arrived: now, and only now, the user may be told to speak.
    CaptureStarted { id: JobId, mic: String },
    CaptureFailed { id: JobId, reason: FailReason },
    /// ~30 times a second while recording. 0.0 ..= 1.0.
    Level { id: JobId, level: f32, voiced: bool },
    /// Capture ended, including the tail. `voiced_secs` is speech, `total_secs` is everything.
    CaptureEnded { id: JobId, voiced_secs: f32, total_secs: f32, peak: f32 },
    /// The answer to a `ReadContext`; a later one replaces an earlier one. Never comes if the app in front does not
    /// respond, and nothing waits for it for long.
    ContextReady { id: JobId, target: Target, field: Field },
    Interim { id: JobId, text: String },
    Transcribed { id: JobId, result: Transcript },
    TranscribeFailed { id: JobId, reason: FailReason },
    EngineStatus { id: JobId, backup: bool },
    Inserted { id: JobId, outcome: InsertOutcome, ms: f32 },
    /// Win+L, sleep, or the microphone disappeared while recording.
    Interrupted,
    SettingsChanged(Box<Settings>),
    /// No engine can run because no API key is saved (and no offline model is installed).
    KeyMissing(bool),
    /// Windows says the network is there again: what was saved offline is sent.
    NetworkBack,
    /// Transcribe a saved recording again and update its row, without typing: Retry on the history page, and at start
    /// every row a crash or an offline spell left behind.
    RetryRow { id: JobId, kind: JobKind },
    /// At least every 100 ms while anything is active, otherwise not at all.
    Tick,
}

/// Carry them out in the given order.
#[derive(Clone, Debug)]
pub enum Effect {
    StartCapture { id: JobId },
    /// Keep recording `tail` more, then stop. A second one for the same id replaces the first: "stop now, the next
    /// recording follows". Queued behind a start that is still opening the microphone.
    StopCapture { id: JobId, tail: Duration },
    /// Stop at once. What was recorded stays on disk.
    AbortCapture { id: JobId },
    /// This dictation never happened: delete its row and its recording. If one is running, `AbortCapture` and
    /// `EngineCancel` came just before, so the file may still be open for a moment.
    Discard { id: JobId },
    /// What is the user standing on? Asked at key-down and again at key-up (by then browsers have woken up, and the user
    /// may have clicked elsewhere), and before a text goes to "wherever the caret is now".
    /// `selection`: a voice edit starts, so copy the selection (Ctrl+C) if the app does not tell it. Never do that
    /// otherwise: in many apps it copies a whole line, and in a terminal it stops the running program.
    ReadContext { id: JobId, selection: bool },
    /// Key-down: the user is talking, so there is time to save the clipboard. An `Insert` need not follow.
    PrepareInsert { id: JobId },
    /// Comes before `StartCapture`, so for a dictation the app in front is not known yet; see `EngineContext`.
    EngineBegin { id: JobId, kind: JobKind, source_text: Option<String>, target: Option<Target> },
    /// The app in front is known now: rebuild the prompt for backups and Rewrite. `kind` differs from `EngineBegin` when a
    /// rule for this app asks for another mode.
    EngineContext { id: JobId, kind: JobKind, target: Option<Target> },
    EngineFinish { id: JobId, voiced_secs: f32 },
    EngineCancel { id: JobId },
    /// Transcribe audio already on disk (Retry, or after a crash / offline spell).
    EngineRetry { id: JobId, kind: JobKind, source_text: Option<String>, target: Option<Target> },
    /// `target.hwnd == 0`: the app did not say where the caret is; type into whatever is focused. `method` is the user's
    /// setting or their rule for this app, never `CopyOnly`. Answered with `Inserted`.
    Insert { id: JobId, text: String, target: Target, field: Field, method: InsertMethod, replace_selection: bool },
    /// Take back `old`, which Kalam typed last at this place, and type `text` instead. If `old` is not right before the
    /// caret any more, change nothing and answer `Held(Error)`. Answered with `Inserted`.
    Replace { id: JobId, old: String, text: String, target: Target, field: Field, method: InsertMethod },
    /// It took too long and the user was told that the text is held: do not type it any more. If it did arrive in the
    /// meantime, still say so with `Inserted`.
    CancelInsert { id: JobId },
    CopyToClipboard { text: String },
    /// Create or update the history row. The data worker merges the known fields.
    Save(Box<SaveRow>),
    Pill(Box<PillModel>),
    Sound(Sound),
    GrabEsc(bool),
    /// Ask for `Input::Tick` while true.
    Ticking(bool),
    OpenWindow { page: String },
    /// A patch for the settings file, as in the page's `settings.set`. The orchestrator already uses the new value.
    SaveSettings(serde_json::Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Start,
    Stop,
    Error,
}

/// Fields that became known; None = leave as it is.
#[derive(Clone, Debug, Default)]
pub struct SaveRow {
    pub id: JobId,
    pub kind: Option<JobKind>,
    pub status: Option<crate::data::RowStatus>,
    pub text: Option<String>,
    pub transcript: Option<Transcript>,
    pub error: Option<FailReason>,
    pub outcome: Option<InsertOutcome>,
    pub target: Option<Target>,
    pub audio_secs: Option<f32>,
    pub total_ms: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PillButton {
    /// The body of the pill: start / stop.
    Main,
    Cancel,
    Retry,
    Copy,
    /// Type the held text into whatever is focused now.
    InsertHere,
    /// Swap the last insert for the literal words.
    UndoCleanup,
    /// Bring back a dictation cancelled with Esc.
    Restore,
    NextMode,
    OpenWindow,
    Dismiss,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PillPhase {
    #[default]
    Idle,
    /// Microphone is opening.
    Arming,
    Listening,
    Working,
    Done,
    /// Text is ready but was not typed.
    Held,
    Notice,
    Error,
}

/// Everything the pill draws. Level is sent separately (it changes 30 times a second).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PillModel {
    pub phase: PillPhase,
    pub mode: Mode,
    pub editing: bool,
    /// Hands-free (tap) rather than hold-to-talk.
    pub locked: bool,
    /// "WhatsApp" - where the text will go.
    pub target: String,
    /// Live words, or the final text when held.
    pub preview: String,
    pub message: PillMessage,
    pub buttons: Vec<PillButton>,
    /// When listening began, for the timer.
    pub since: Option<Now>,
    /// Other dictations still being transcribed.
    pub queued: u32,
    pub visible: bool,
}

/// What to say; the app crate turns it into Arabic or English.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PillMessage {
    #[default]
    None,
    Fail(FailReason),
    Hold(HoldReason),
    /// `verified`: the app has the text (read back, or taken by the app itself). Otherwise it was only sent (R4).
    Inserted { words: u32, ms: f32, verified: bool },
    Copied,
    Cancelled,
    TryingBackup,
    /// Seconds left before the recording limit.
    LimitSoon(u32),
    SavedOffline,
    /// Voice edit without a selection.
    NoSelection,
    /// "Paste last" before anything was dictated.
    NothingYet,
}

/// Closed dictations kept in memory for late answers and clicks. Everything else is in the history.
const REMEMBERED: usize = 32;

pub struct Orchestrator {
    pub settings: Settings,
    /// Latest time seen. Input times may be a little older, because key events carry the time they happened.
    now: Now,
    next_id: JobId,
    key_missing: bool,
    keys: Keys,
    /// Open ones and recently closed ones.
    jobs: Vec<Job>,
    typing: Option<Typing>,
    /// Texts the user asked to have typed: paste last, insert here, undo cleanup.
    errands: VecDeque<Typing>,
    /// Given up on, but it may still turn out to have worked.
    overdue: Option<Typing>,
    last_typed: Option<Typing>,
    last_words: Words,
    last_words_from: JobId,
    /// Parked dictations are being sent.
    resend: bool,
    /// When a rate limit is over and they can be sent again.
    resend_at: Option<Now>,
    /// Messages, the newest last.
    cards: Vec<Card>,
    shown: Option<PillModel>,
    esc_grabbed: bool,
    ticking: bool,
    out: Vec<Effect>,
}

impl Orchestrator {
    /// `first_id` must be above every id in the history. The first call of `handle` always returns the pill.
    pub fn new(settings: Settings, first_id: JobId) -> Self {
        Orchestrator {
            settings,
            now: Now::ZERO,
            next_id: first_id,
            key_missing: false,
            keys: Keys::default(),
            jobs: vec![],
            typing: None,
            errands: VecDeque::new(),
            overdue: None,
            last_typed: None,
            last_words: Words::default(),
            last_words_from: 0,
            resend: false,
            resend_at: None,
            cards: vec![],
            shown: None,
            esc_grabbed: false,
            ticking: false,
            out: vec![],
        }
    }

    /// The newest text in the history, so that "paste last" also works right after a restart.
    pub fn set_last_text(&mut self, text: String) {
        self.last_words = Words { text, other: None };
    }

    pub fn handle(&mut self, now: Now, input: Input) -> Vec<Effect> {
        self.now = self.now.max(now);
        self.dispatch(now, input);
        self.run_deadlines();
        self.type_next();
        self.send_parked();
        self.forget_old_jobs();
        self.show();
        std::mem::take(&mut self.out)
    }

    fn dispatch(&mut self, at: Now, input: Input) {
        match input {
            Input::HotkeyDown(key) => self.on_key_down(key, at),
            Input::HotkeyUp(key) => self.on_key_up(key, at),
            Input::HotkeyTakenBack(key) => self.on_key_taken_back(key),
            Input::Esc => self.on_esc(),
            Input::PillClicked(button) => self.on_click(button),
            Input::CaptureStarted { id, mic } => self.on_capture_started(id, mic),
            Input::CaptureFailed { id, reason } => self.on_capture_failed(id, reason),
            Input::Level { id, level, voiced } => self.on_level(id, level, voiced),
            Input::CaptureEnded { id, voiced_secs, total_secs, peak } => {
                self.on_capture_ended(id, voiced_secs, total_secs, peak);
            }
            Input::ContextReady { id, target, field } => self.on_context(id, target, field),
            Input::Interim { id, text } => self.on_interim(id, text),
            Input::Transcribed { id, result } => self.on_transcribed(id, result),
            Input::TranscribeFailed { id, reason } => self.on_transcribe_failed(id, reason),
            Input::EngineStatus { id, backup } => self.on_engine_status(id, backup),
            Input::Inserted { id, outcome, ms } => self.on_inserted(id, outcome, ms),
            Input::Interrupted => self.on_interrupted(),
            Input::SettingsChanged(settings) => self.settings = *settings,
            Input::KeyMissing(missing) => self.key_missing = missing,
            Input::NetworkBack => self.resend = true,
            Input::RetryRow { id, kind } => self.retry_row(id, kind),
            Input::Tick => {}
        }
    }

    fn on_click(&mut self, button: PillButton) {
        match button {
            PillButton::Main => self.toggle(),
            PillButton::Cancel => self.cancel(),
            PillButton::Retry => self.retry(),
            PillButton::Copy => self.copy_card(),
            PillButton::InsertHere => self.insert_here(),
            PillButton::UndoCleanup => self.swap_last(),
            PillButton::Restore => self.restore(),
            PillButton::NextMode => self.next_mode(),
            PillButton::OpenWindow => self.open_window(),
            PillButton::Dismiss => {
                self.take_card_with(PillButton::Dismiss);
            }
        }
    }

    fn next_mode(&mut self) {
        self.settings.mode = match self.settings.mode {
            Mode::Smart => Mode::Exact,
            Mode::Exact => Mode::Rewrite,
            Mode::Rewrite => Mode::Smart,
        };
        self.out.push(Effect::SaveSettings(serde_json::json!({ "mode": self.settings.mode })));
    }

    fn open_window(&mut self) {
        let wants_key = self.cards.last().is_some_and(|card| pill::needs_settings(&card.message));
        let page = if wants_key { "settings" } else { "home" };
        self.out.push(Effect::OpenWindow { page: page.into() });
    }

    // --- time

    /// When something must happen even if no message ever arrives again. None = nothing is going on.
    fn next_deadline(&self) -> Option<Now> {
        let jobs = self.jobs.iter().filter_map(Job::deadline).min();
        [jobs, self.typing_deadline(), self.card_deadline(), self.resend_at].into_iter().flatten().min()
    }

    fn run_deadlines(&mut self) {
        let now = self.now;
        if self.resend_at.take_if(|due| *due <= now).is_some() {
            self.resend = true;
        }
        if self.typing_deadline().is_some_and(|due| due <= now) {
            self.on_typing_deadline();
        }
        while let Some(job) = self.jobs.iter().find(|job| job.deadline().is_some_and(|due| due <= now)) {
            let id = job.id;
            match job.stage {
                Stage::Working => self.on_working_deadline(id),
                _ => self.on_recording_deadline(id),
            }
        }
    }

    // --- small helpers for the parts

    fn new_id(&mut self) -> JobId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn save(&mut self, row: SaveRow) {
        self.out.push(Effect::Save(Box::new(row)));
    }

    fn play(&mut self, sound: Sound) {
        if self.settings.sounds {
            self.out.push(Effect::Sound(sound));
        }
    }

    fn forget(&mut self, id: JobId) {
        self.jobs.retain(|job| job.id != id);
    }

    fn forget_old_jobs(&mut self) {
        let cards = &self.cards;
        let expendable = |job: &Job| {
            matches!(job.stage, Stage::Closed(end) if end != End::Parked)
                && !cards.iter().any(|card| card.job == Some(job.id))
        };
        let mut surplus = self.jobs.iter().filter(|job| expendable(job)).count().saturating_sub(REMEMBERED);
        self.jobs.retain(|job| {
            let drop = surplus > 0 && expendable(job);
            surplus -= usize::from(drop);
            !drop
        });
    }
}
