//! Speech engines and the router that races them. Runs on its own thread with a single-threaded tokio runtime.
//! Nothing here ever blocks the caller: every method only posts a message.
use kalam_core::{Frame, JobId, JobKind, Transcript, FailReason, Settings};
use std::sync::Arc;

pub mod local;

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

/// Cheap to clone, callable from any thread, never blocks.
#[derive(Clone)]
pub struct Engine {
    _private: Arc<()>,
}

/// Entry point of the offline helper process (`Kalam.exe --local-engine`). Returns the exit code.
pub fn local_helper_main() -> i32 {
    0
}

impl Engine {
    pub fn spawn(config: EngineConfig, on_event: impl Fn(EngineEvent) + Send + Sync + 'static) -> Engine {
        let _ = (config, on_event);
        Engine { _private: Arc::new(()) }
    }
    pub fn configure(&self, _config: EngineConfig) {}
    /// Network changed or the PC woke up: drop stale sockets, dial a fresh spare.
    pub fn refresh_connections(&self) {}
    /// Key down. Audio may start arriving at once.
    pub fn begin(&self, _spec: JobSpec) {}
    pub fn push(&self, _id: JobId, _frame: Frame) {}
    /// Key up and the tail has been pushed.
    pub fn finish(&self, _id: JobId, _voiced_secs: f32) {}
    pub fn cancel(&self, _id: JobId) {}
    /// Whole clip at once: Retry, offline queue.
    pub fn transcribe_clip(&self, _spec: JobSpec, _pcm: Arc<Vec<i16>>, _voiced_secs: f32) {}
    pub fn test_key(&self, _engine: &str, _key: &str) {}
    pub fn download_local_model(&self) {}
    pub fn remove_local_model(&self) {}
    pub fn shutdown(&self) {}
}
