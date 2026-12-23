//! The optional offline engine: Cohere Transcribe 2.0 Nano (int8) on ONNX Runtime, about 1 GB of RAM while in use.
//!
//! The model never lives inside Kalam. It runs in a helper process (`Kalam.exe --local-engine`) that is started on
//! demand and killed after two idle minutes, so all its memory goes back to Windows. A helper that crashes or hangs is
//! killed and restarted once, with only the audio it had not finished; it can never block or crash the app.
//!
//! How the router uses it:
//! ```text
//! let local = LocalHandle::new(LocalConfig::new(dir, downloads_https), on_state);
//! key down, cloud unhealthy or offline:  local.begin(id, opts, on_partial); local.push(id, frame) ...
//! key up:                                let reply = local.finish(id);      // await it, with your own deadline
//! not needed any more / Esc:             local.cancel(id)
//! Retry, offline queue:                  let reply = local.transcribe(id, opts, pcm);
//! ```
//! Phrases are decoded at pauses while the user is still talking, so at key-up usually only the last one is left.
use crate::LocalModelState;
use kalam_core::{Frame, JobId};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::oneshot;

/// What to tell the model about a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalOptions {
    /// The user's main language. Only used for phrases too short to recognise the language from.
    pub lang: LocalLang,
}

impl Default for LocalOptions {
    fn default() -> Self {
        LocalOptions { lang: LocalLang::Arabic }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalLang {
    #[default]
    Arabic,
    /// Always let the model decide.
    Auto,
}

/// A finished offline transcript.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalText {
    /// Empty when there was no speech.
    pub text: String,
    /// `finish()` (or `transcribe()`) to text, in milliseconds. This is what the user waited.
    pub wait_ms: f32,
    /// Pure model time over all phrases.
    pub decode_ms: f32,
    pub audio_secs: f32,
    pub phrases: u32,
    /// True when the helper had to be restarted on the way.
    pub restarted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LocalError {
    /// The model is not on this PC (or is being removed).
    NotInstalled,
    /// `cancel()` or `shutdown()` came first.
    Cancelled,
    /// Not enough free memory to load the model.
    NoMemory,
    /// The helper crashed or hung twice, or the model would not load. The text says what happened, in English, for the log.
    Helper(String),
}

impl std::fmt::Display for LocalError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            LocalError::NotInstalled => f.write_str("The offline model is not installed"),
            LocalError::Cancelled => f.write_str("Cancelled"),
            LocalError::NoMemory => f.write_str("Not enough free memory for the offline model"),
            LocalError::Helper(why) => write!(f, "Offline engine: {why}"),
        }
    }
}

impl std::error::Error for LocalError {}

/// Resolves exactly once. A dropped sender (`RecvError`) can only mean the app is shutting down.
pub type LocalReply = oneshot::Receiver<Result<LocalText, LocalError>>;

/// Everything said so far, whenever another phrase is done. Called on a worker thread; just post a message from it.
pub type OnPartial = Box<dyn Fn(&str) + Send>;

/// What the router needs from an offline engine. Object safe, so tests can use a fake one.
/// No method blocks: each one only posts a message to the engine's own thread.
pub trait LocalEngine: Send + Sync {
    /// The model is installed and the helper is not in its short time-out after failing twice.
    fn available(&self) -> bool;
    fn state(&self) -> LocalModelState;
    /// Start the helper and load the model now, because it may be needed soon. Restarts the two-minute idle clock.
    fn warm(&self);
    /// Key down. Starts the helper if it is not running; audio may be pushed at once.
    fn begin(&self, id: JobId, options: LocalOptions, on_partial: Option<OnPartial>);
    fn push(&self, id: JobId, frame: Frame);
    /// Key up, the tail has been pushed. An unknown id answers `Cancelled`.
    fn finish(&self, id: JobId) -> LocalReply;
    /// Forget the job, whatever its stage. The model stops within milliseconds. Unknown ids are ignored.
    fn cancel(&self, id: JobId);
    /// A whole recording at once. Live dictation goes first if both are waiting.
    fn transcribe(&self, id: JobId, options: LocalOptions, pcm: Arc<Vec<i16>>) -> LocalReply;
    /// Download and install the model. Continues where an earlier attempt stopped. Ignored while one is running.
    fn download(&self);
    /// Stop a running download or helper and delete everything from the disk.
    fn remove(&self);
    /// Kill the helper and stop. Open jobs answer `Cancelled`.
    fn shutdown(&self);
}

/// Where things are. `LocalConfig::new` is right for the app; tests replace `helper`.
#[derive(Clone, Debug)]
pub struct LocalConfig {
    /// `EngineConfig::local_dir`
    pub dir: PathBuf,
    /// `Endpoints::downloads_https`
    pub downloads_https: String,
    /// Program and arguments of the helper. None = this very exe with `--local-engine`.
    pub helper: Option<(PathBuf, Vec<String>)>,
    /// How long the helper may sit unused before it is killed.
    pub idle: std::time::Duration,
}

impl LocalConfig {
    pub fn new(dir: impl Into<PathBuf>, downloads_https: impl Into<String>) -> Self {
        LocalConfig {
            dir: dir.into(),
            downloads_https: downloads_https.into(),
            helper: None,
            idle: std::time::Duration::from_secs(120),
        }
    }
}
