//! Everything on disk: settings file, API keys, history database, saved audio.
use crate::types::*;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

pub mod attempts;
pub mod audio_store;
pub mod days;
pub mod files;
pub mod history;
pub mod limits;
pub mod models;
pub mod opus;
mod schema;
mod search;
pub mod secrets;
#[cfg(test)]
mod speed;
pub mod stats;
mod store;
#[cfg(test)]
pub(crate) mod testing;

pub use attempts::{AttemptEnd, AttemptStatus};
pub use history::{count_words, Filter, History, ListQuery, Page};
pub use limits::ModelLimits;
pub use stats::{HomeStats, Period, UsageStats};
pub use store::{HistoryCondition, Opened, Store};

pub type Result<T> = std::result::Result<T, Error>;

/// Never carries dictated text or a key, so it is safe to log.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Db(rusqlite::Error),
    /// libopus error code.
    Codec(i32),
    Corrupt(&'static str),
    Crypto(String),
    Invalid(String),
    NotFound,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "file: {e}"),
            Error::Db(e) => write!(f, "database: {e}"),
            Error::Codec(code) => write!(f, "audio codec error {code}"),
            Error::Corrupt(what) => write!(f, "damaged: {what}"),
            Error::Crypto(why) => write!(f, "encryption: {why}"),
            Error::Invalid(why) => f.write_str(why),
            Error::NotFound => f.write_str("not found"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}

pub(crate) fn unix_time(time: SystemTime) -> f64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64(),
        Err(before) => -before.duration().as_secs_f64(),
    }
}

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

impl RowStatus {
    /// As stored in the database and sent to the page.
    pub fn name(self) -> &'static str {
        match self {
            RowStatus::Pending => "pending",
            RowStatus::Ok => "ok",
            RowStatus::Empty => "empty",
            RowStatus::Failed => "failed",
            RowStatus::Cancelled => "cancelled",
        }
    }

    fn from_name(name: &str) -> RowStatus {
        match name {
            "pending" => RowStatus::Pending,
            "ok" => RowStatus::Ok,
            "empty" => RowStatus::Empty,
            "cancelled" => RowStatus::Cancelled,
            _ => RowStatus::Failed,
        }
    }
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
