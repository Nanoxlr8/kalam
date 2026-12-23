//! The brain: a pure state machine. Inputs in, effects out, no clock and no I/O of its own, so every hang and race can be
//! reproduced in a unit test. The app crate executes the effects and feeds back what happened.
use crate::settings::{PillMode, Settings};
use crate::types::*;
use std::time::Duration;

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
    ContextReady { id: JobId, target: Target, field: Field },
    Interim { id: JobId, text: String },
    Transcribed { id: JobId, result: Transcript },
    TranscribeFailed { id: JobId, reason: FailReason },
    EngineStatus { id: JobId, backup: bool },
    Inserted { id: JobId, outcome: InsertOutcome, ms: f32 },
    /// Win+L, sleep, or the microphone disappeared while recording.
    Interrupted,
    SettingsChanged(Box<Settings>),
    KeyMissing(bool),
    /// At least every 100 ms while anything is active, otherwise not at all.
    Tick,
}

#[derive(Clone, Debug)]
pub enum Effect {
    StartCapture { id: JobId },
    /// Keep recording `tail` more, then stop.
    StopCapture { id: JobId, tail: Duration },
    AbortCapture { id: JobId },
    ReadContext { id: JobId },
    EngineBegin { id: JobId, kind: JobKind, source_text: Option<String>, target: Option<Target> },
    EngineFinish { id: JobId, voiced_secs: f32 },
    EngineCancel { id: JobId },
    /// Transcribe audio already on disk (Retry, or after a crash / offline spell).
    EngineRetry { id: JobId, kind: JobKind },
    Insert { id: JobId, text: String, target: Target, field: Field, replace_selection: bool },
    CopyToClipboard { text: String },
    /// Create or update the history row. The data worker merges the known fields.
    Save(Box<SaveRow>),
    Pill(Box<PillModel>),
    Sound(Sound),
    GrabEsc(bool),
    /// Ask for `Input::Tick` while true.
    Ticking(bool),
    OpenWindow { page: String },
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

pub struct Orchestrator {
    pub settings: Settings,
}

impl Orchestrator {
    pub fn new(settings: Settings, first_id: JobId) -> Self {
        let _ = first_id;
        Orchestrator { settings }
    }

    pub fn handle(&mut self, now: Now, input: Input) -> Vec<Effect> {
        let _ = (now, input, PillMode::Always);
        vec![]
    }
}
