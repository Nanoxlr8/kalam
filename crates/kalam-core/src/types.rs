//! Shared vocabulary of the whole app. Every crate and every worker speaks in these types.
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// One dictation, from key press to text on screen. Never reused; also the history row id once saved.
pub type JobId = u64;

/// All audio inside Kalam is mono, 16-bit, 16 kHz.
pub const SAMPLE_RATE: u32 = 16_000;
/// Capture hands over audio in 20 ms frames.
pub const FRAME_SAMPLES: usize = 320;

pub type Frame = Arc<[i16]>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Fillers and false starts removed, punctuation and lists added, words kept.
    #[default]
    Smart,
    /// Near-verbatim.
    Exact,
    /// Polished into clear writing that suits the app.
    Rewrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "mode")]
pub enum JobKind {
    Dictate(Mode),
    /// The user selected text and says how to change it ("make it shorter", "ترجمها إنجليزي").
    EditSelection,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    #[default]
    Generic,
    Email,
    Chat,
    Document,
    Spreadsheet,
    Browser,
    CodeEditor,
    Terminal,
    RemoteDesktop,
    /// Kalam's own window.
    Own,
}

/// The window the user was in when they pressed the key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// Top-level window handle. 0 = nothing was focused.
    pub hwnd: isize,
    /// Focused child control inside it, when Windows reports one. 0 = unknown.
    pub focus_hwnd: isize,
    pub pid: u32,
    /// Process that owns the focused control. In WebView2 apps (WhatsApp, new Outlook, Teams) it is not `pid`.
    pub focus_pid: u32,
    pub thread_id: u32,
    /// Window class of the focused control, for example "Edit" or "Chrome_RenderWidgetHostHWND".
    pub focus_class: String,
    /// Lower-case file name, for example "whatsapp.exe".
    pub exe: String,
    /// What we show the user, for example "WhatsApp".
    pub label: String,
    pub title: String,
    pub kind: AppKind,
    /// Runs as administrator while Kalam does not: Windows blocks any typing into it.
    pub elevated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldState {
    /// The app does not say. We still type: being too strict breaks good apps.
    #[default]
    Unknown,
    Editable,
    ReadOnly,
    /// Never read from it, never type into it.
    Password,
    /// The focused thing is definitely not a text field (a button, a list, the desktop).
    NotText,
}

/// What we know about the exact control the caret is in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub state: FieldState,
    /// UI Automation runtime id, used to tell "same field" from "another field in the same window".
    pub runtime_id: Vec<i32>,
    pub name: String,
    pub multiline: Option<bool>,
    /// Up to ~200 characters on each side of the caret; None = the app would not tell us (not the same as empty).
    pub before: Option<String>,
    pub after: Option<String>,
    pub selection: Option<String>,
    /// Caret rectangle in physical screen pixels: left, top, right, bottom.
    pub caret: Option<[i32; 4]>,
}

/// How a transcript was produced.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Route {
    /// Engine id, see `kalam_engine::ids`.
    pub engine: String,
    pub model: String,
    /// True when the audio was streamed while the user talked.
    pub live: bool,
    /// True when a backup had to be started.
    pub backup: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub audio_tokens: u32,
    pub text_tokens: u32,
    pub out_tokens: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    /// The literal words, when the engine gave them as well as the cleaned text ("Undo cleanup" uses it).
    pub literal: Option<String>,
    pub route: Route,
    pub usage: Usage,
    /// Milliseconds from `finish()` to the first and to the final text.
    pub first_ms: f32,
    pub final_ms: f32,
}

/// Every reason a dictation can fail, so the UI can say something useful in the user's language.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "code", content = "detail")]
pub enum FailReason {
    NoSpeech,
    NoApiKey,
    BadApiKey,
    /// Seconds until it is worth trying again, 0 = unknown.
    RateLimited(u32),
    Offline,
    Timeout,
    Server(String),
    /// The model answered or invented instead of transcribing, and no engine did better.
    Rejected(String),
    /// The name of the microphone, empty when there is none.
    MicUnavailable(String),
    /// The privacy settings of Windows do not let programs use the microphone.
    MicBlocked,
    /// Another program uses this microphone and does not share it.
    MicBusy(String),
    /// The microphone is open but delivers pure silence.
    MicSilent(String),
    Internal(String),
}

/// What happened when we tried to put the text into the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "code", content = "detail")]
pub enum InsertOutcome {
    /// Read back from the field: the text is there.
    Verified,
    /// The target app itself took the text from us. The normal result where the text cannot be read back.
    Delivered,
    /// Sent, but the app gives no way to check.
    Sent,
    /// Not typed. The text is safe and one key press away.
    Held(HoldReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldReason {
    /// The original window is gone or refused to come back to the front.
    TargetGone,
    /// Nothing that accepts text is focused.
    NoTextField,
    Password,
    ReadOnly,
    /// The target runs as administrator.
    Elevated,
    /// The target app is frozen.
    TargetBusy,
    /// The user is already typing somewhere else; stealing the focus would be worse than waiting.
    UserMovedOn,
    /// Ctrl/Alt/Shift/Win stayed down.
    ModifiersHeld,
    /// The user turned typing off: copy only.
    CopyOnly,
    Error,
}
