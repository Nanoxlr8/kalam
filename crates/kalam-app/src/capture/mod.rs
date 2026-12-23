//! Microphone capture (WASAPI) on its own thread, plus the start/stop sounds.
use kalam_core::{FailReason, Frame, JobId};

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Mic {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub bluetooth: bool,
}

#[derive(Clone, Debug)]
pub enum CaptureEvent {
    /// First real samples are in: the user may speak.
    Started { id: JobId, mic: String },
    /// 20 ms, 16 kHz mono, in order, including any pre-roll.
    Frame { id: JobId, frame: Frame },
    Level { id: JobId, level: f32, voiced: bool },
    Ended { id: JobId, voiced_secs: f32, total_secs: f32, peak: f32 },
    Failed { id: JobId, reason: FailReason },
    /// The microphone disappeared mid-recording. `Ended` follows with what was captured.
    Lost { id: JobId },
    Devices(Vec<Mic>),
    TestLevel(f32),
}
