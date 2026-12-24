//! Audio maths: levels, speech detection, resampling, 20 ms frames. No devices and no files here.
//!
//! The path of one recording: device samples -> [`Resampler`] -> [`FrameSlicer`] -> frames, each of which goes to the
//! engine, to disk, to the [`LevelMeter`] and to the [`VoiceDetector`]. With a warm microphone the frames sit in a
//! [`PreRoll`] until the key goes down.
mod frames;
mod level;
mod resample;
mod voice;

#[cfg(test)]
pub(crate) mod signals;

pub use frames::{FrameSlicer, PreRoll};
pub use level::LevelMeter;
pub use resample::Resampler;
pub use voice::{nothing_heard, Heard, VoiceDetector, HARD_FLOOR, PAUSE};

const FULL_SCALE: f32 = 32768.0;

/// Mean square of a frame, 1.0 = full scale. 0.0 for an empty frame.
fn mean_square(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: i64 = frame.iter().map(|&s| i64::from(s) * i64::from(s)).sum();
    (sum as f64 / frame.len() as f64) as f32 / (FULL_SCALE * FULL_SCALE)
}

/// Power to decibels, never minus infinity.
fn power_db(power: f32) -> f32 {
    10.0 * power.max(1e-12).log10()
}
