//! Everything on disk: settings file, API keys, history database, saved audio.
use crate::types::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowStatus {
    /// Recorded, not transcribed yet (offline, crashed, or still running).
    Pending,
    Ok,
    Empty,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryRow {
    pub id: JobId,
    /// Unix seconds.
    pub ts: f64,
    pub kind: JobKind,
    pub status: RowStatus,
    pub text: Option<String>,
    pub literal: Option<String>,
    pub error: Option<FailReason>,
    pub outcome: Option<InsertOutcome>,
    pub app: String,
    pub app_label: String,
    pub audio_secs: f32,
    pub words: u32,
    pub route: Route,
    pub usage: Usage,
    /// Key-up to final text, and to text on screen.
    pub final_ms: Option<f32>,
    pub total_ms: Option<f32>,
    pub has_audio: bool,
}
