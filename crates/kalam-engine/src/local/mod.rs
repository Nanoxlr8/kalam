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
mod helper;
mod install;
mod mel;
mod model;
mod onnx;
mod os;
mod process;
mod repair;
mod segment;
mod supervisor;
#[cfg(test)]
mod tune;
mod wire;

use crate::LocalModelState;
use kalam_core::{Frame, JobId};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;
use supervisor::{Command, Shared, Supervisor};
use tokio::sync::oneshot;

/// Entry point of the helper process. Returns the exit code.
pub use helper::run as helper_main;

/// What to tell the model about a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalOptions {
    /// The user's main language.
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
    /// The model finds out by itself, because English phrases are common; what it cannot place is tried again as Arabic.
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
    pub idle: Duration,
}

impl LocalConfig {
    pub fn new(dir: impl Into<PathBuf>, downloads_https: impl Into<String>) -> Self {
        LocalConfig {
            dir: dir.into(),
            downloads_https: downloads_https.into(),
            helper: None,
            idle: Duration::from_secs(120),
        }
    }

    fn helper_program(&self) -> std::io::Result<(PathBuf, Vec<String>)> {
        match &self.helper {
            Some(program) => Ok(program.clone()),
            None => Ok((std::env::current_exe()?, vec!["--local-engine".into()])),
        }
    }
}

/// The real engine. Cheap to clone; when the last clone is dropped it shuts down.
#[derive(Clone)]
pub struct LocalHandle {
    inner: Arc<Inner>,
}

struct Inner {
    shared: Arc<Shared>,
    commands: Sender<Command>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
    }
}

impl LocalHandle {
    /// Starts nothing but one sleeping thread. `on_state` is called on that thread whenever `state()` changed.
    pub fn new(config: LocalConfig, on_state: impl Fn(LocalModelState) + Send + Sync + 'static) -> LocalHandle {
        let shared = Arc::new(Shared::new(install::state(&config.dir), Box::new(on_state)));
        let (commands, inbox) = channel();
        let supervisor = Supervisor::new(config, shared.clone(), commands.clone());
        let started = std::thread::Builder::new()
            .name("kalam-local".into())
            .stack_size(256 * 1024)
            .spawn(move || supervisor.run(&inbox));
        if let Err(e) = started {
            shared.set(LocalModelState::Failed { message: format!("Windows refused to start a thread: {e}") });
        }
        LocalHandle { inner: Arc::new(Inner { shared, commands }) }
    }

    /// If the thread is gone, the command is dropped, and with it the sender of any reply.
    fn send(&self, command: Command) {
        let _ = self.inner.commands.send(command);
    }
}

impl LocalEngine for LocalHandle {
    fn available(&self) -> bool {
        self.inner.shared.available()
    }

    fn state(&self) -> LocalModelState {
        self.inner.shared.state()
    }

    fn warm(&self) {
        self.send(Command::Warm);
    }

    fn begin(&self, id: JobId, options: LocalOptions, on_partial: Option<OnPartial>) {
        self.send(Command::Begin { id, options, on_partial });
    }

    fn push(&self, id: JobId, frame: Frame) {
        self.send(Command::Push { id, frame });
    }

    fn finish(&self, id: JobId) -> LocalReply {
        let (answer, reply) = oneshot::channel();
        self.send(Command::Finish { id, answer });
        reply
    }

    fn cancel(&self, id: JobId) {
        self.send(Command::Cancel { id });
    }

    fn transcribe(&self, id: JobId, options: LocalOptions, pcm: Arc<Vec<i16>>) -> LocalReply {
        let (answer, reply) = oneshot::channel();
        self.send(Command::Clip { id, options, pcm, answer });
        reply
    }

    fn download(&self) {
        self.send(Command::Download);
    }

    fn remove(&self) {
        self.send(Command::Remove);
    }

    fn shutdown(&self) {
        self.send(Command::Shutdown);
    }
}
