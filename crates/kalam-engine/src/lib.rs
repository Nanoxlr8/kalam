//! Speech engines and the router that races them. Runs on its own thread with a single-threaded tokio runtime.
//! Nothing here ever blocks the caller: every method only posts a message.
use kalam_core::data::AttemptEnd;
use kalam_core::{FailReason, Frame, JobId, JobKind, Settings, Transcript};
use std::sync::Arc;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

mod actor;
mod audio;
mod clip;
mod context;
mod errors;
mod health;
mod job;
mod keytest;
mod live;
pub mod local;
#[cfg(feature = "mock")]
pub mod mock;
mod net;
mod offline;
mod plan;
mod polish;
mod race;
mod spare;
mod tuning;

use actor::Command;
pub use tuning::{Check, Tuning};

/// Engine ids, used in settings (`engine_order`), history rows and the UI.
pub mod ids {
    /// Streams while you talk. Default.
    pub const GEMINI_LIVE: &str = "gemini-live";
    /// Dedicated transcription model, whole clip after release.
    pub const GEMINI_CLIP: &str = "gemini-clip";
    /// General model with our full prompt; best control over wording.
    pub const GEMINI_FLASH: &str = "gemini-flash";
    /// Second vendor, best published result on Egyptian Arabic mixed with English.
    pub const ELEVENLABS: &str = "elevenlabs";
    pub const GROQ: &str = "groq";
    /// Runs on this PC, no internet.
    pub const LOCAL: &str = "local";
}

/// API keys by provider: "gemini", "elevenlabs", "groq". Never printed.
#[derive(Clone, Default)]
pub struct Keys(pub std::collections::BTreeMap<String, String>);

impl Keys {
    pub fn get(&self, provider: &str) -> Option<&str> {
        self.0.get(provider).map(String::as_str).filter(|k| !k.is_empty())
    }
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub settings: Settings,
    pub keys: Keys,
    /// Base URLs, overridden by tests to point at the mock servers.
    pub endpoints: Endpoints,
    /// Folder of the optional offline model and its helper.
    pub local_dir: std::path::PathBuf,
}

#[derive(Clone, Debug)]
pub struct Endpoints {
    pub gemini_https: String,
    pub gemini_wss: String,
    pub elevenlabs_https: String,
    pub groq_https: String,
    /// Where the optional offline model and its runtime are downloaded from.
    pub downloads_https: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            gemini_https: "https://generativelanguage.googleapis.com".into(),
            gemini_wss: "wss://generativelanguage.googleapis.com".into(),
            elevenlabs_https: "https://api.elevenlabs.io".into(),
            groq_https: "https://api.groq.com".into(),
            downloads_https: "https://github.com".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct JobSpec {
    pub id: JobId,
    pub kind: JobKind,
    /// The selected text, for `JobKind::EditSelection`.
    pub source_text: Option<String>,
    /// System prompt from `kalam_core::text::build_prompt`, for engines that take one.
    pub prompt: String,
}

#[derive(Clone, Debug)]
pub enum EngineEvent {
    /// Live guess of everything said so far. Replaces the previous one.
    Interim { id: JobId, text: String },
    Status { id: JobId, backup: bool },
    /// Exactly one of Final / Failed per job, unless it was cancelled.
    Final { id: JobId, result: Transcript },
    Failed { id: JobId, reason: FailReason },
    Health(Vec<EngineHealth>),
    /// Answer to `test_key`.
    KeyTest { engine: String, ok: bool, message: String, ms: f32 },
    /// Real quota numbers read from a 429.
    QuotaLearned { model: String, rpm: Option<u32>, rpd: Option<u32>, tpm: Option<u32> },
    LocalModel(LocalModelState),
    /// One request to one model, for the attempts table: once when it leaves (`end` is None, it counts against the quota
    /// from now on) and once when it is over. A live request starts with 0 seconds of audio.
    Attempt { id: JobId, engine: String, model: String, audio_secs: f32, end: Option<AttemptEnd> },
    /// After an `Offline` failure: a service can be reached again.
    NetworkBack,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct EngineHealth {
    pub engine: String,
    pub model: String,
    pub has_key: bool,
    /// Seconds until it is tried again after errors or a rate limit.
    pub cooldown_secs: u32,
    pub p50_ms: Option<f32>,
    pub p90_ms: Option<f32>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum LocalModelState {
    NotInstalled { download_mb: u32 },
    Downloading { percent: f32 },
    Ready,
    Failed { message: String },
}

/// Entry point of the offline helper process (`Kalam.exe --local-engine`). Returns the exit code.
pub fn local_helper_main() -> i32 {
    local::helper_main()
}

/// Cheap to clone, callable from any thread, never blocks. The engine stops when the last one is dropped.
#[derive(Clone)]
pub struct Engine {
    commands: UnboundedSender<Command>,
    local: Option<Arc<dyn local::LocalEngine>>,
}

impl Engine {
    pub fn spawn(config: EngineConfig, on_event: impl Fn(EngineEvent) + Send + Sync + 'static) -> Engine {
        let on_event = Arc::new(on_event);
        let tell = on_event.clone();
        let local = local::LocalHandle::new(
            local::LocalConfig::new(&config.local_dir, config.endpoints.downloads_https.as_str()),
            move |state| tell(EngineEvent::LocalModel(state)),
        );
        on_event(EngineEvent::LocalModel(local::LocalEngine::state(&local)));
        Engine::spawn_with(config, Tuning::default(), Some(Arc::new(local)), move |event| on_event(event))
    }

    /// With other timings, and any offline engine or none.
    pub fn spawn_with(
        config: EngineConfig,
        tuning: Tuning,
        local: Option<Arc<dyn local::LocalEngine>>,
        on_event: impl Fn(EngineEvent) + Send + Sync + 'static,
    ) -> Engine {
        let (commands, inbox) = unbounded_channel();
        let on_event: context::Emit = Arc::new(on_event);
        let (thread_local, emit) = (local.clone(), on_event.clone());
        let body = move || actor::thread_main(config, tuning, thread_local, inbox, emit);
        if let Err(e) = std::thread::Builder::new().name("kalam-engine".into()).spawn(body) {
            on_event(EngineEvent::Health(vec![EngineHealth { last_error: Some(e.to_string()), ..EngineHealth::default() }]));
        }
        Engine { commands, local }
    }

    fn send(&self, command: Command) {
        // Only fails after `shutdown`, when nobody is interested any more.
        let _ = self.commands.send(command);
    }

    /// New settings or keys. Dictations under way keep theirs.
    pub fn configure(&self, config: EngineConfig) {
        self.send(Command::Configure(Box::new(config)));
    }

    /// Network changed or the PC woke up: drop stale sockets, dial a fresh spare.
    pub fn refresh_connections(&self) {
        self.send(Command::Refresh);
    }

    /// Key down. Audio may start arriving at once.
    pub fn begin(&self, spec: JobSpec) {
        self.send(Command::Begin(spec));
    }

    /// The app in front became known after `begin`: a new kind and prompt for backups and for the pass over the text.
    /// The live engine keeps listening the way it was set up. Ignored after `finish`; `source_text` cannot be changed.
    pub fn update(&self, spec: JobSpec) {
        self.send(Command::Update(spec));
    }

    pub fn push(&self, id: JobId, frame: Frame) {
        self.send(Command::Push(id, frame));
    }

    /// Key up and the tail has been pushed.
    pub fn finish(&self, id: JobId, voiced_secs: f32) {
        self.send(Command::Finish(id, voiced_secs));
    }

    pub fn cancel(&self, id: JobId) {
        self.send(Command::Cancel(id));
    }

    /// Whole clip at once: Retry, offline queue.
    pub fn transcribe_clip(&self, spec: JobSpec, pcm: Arc<Vec<i16>>, voiced_secs: f32) {
        self.send(Command::Clip(spec, pcm, voiced_secs));
    }

    /// `engine` is the provider ("gemini"). An empty key means the saved one. Costs no quota.
    pub fn test_key(&self, engine: &str, key: &str) {
        self.send(Command::TestKey { engine: engine.into(), key: key.into() });
    }

    pub fn download_local_model(&self) {
        if let Some(local) = &self.local {
            local.download();
        }
    }

    pub fn remove_local_model(&self) {
        if let Some(local) = &self.local {
            local.remove();
        }
    }

    pub fn shutdown(&self) {
        self.send(Command::Shutdown);
        if let Some(local) = &self.local {
            local.shutdown();
        }
    }
}
