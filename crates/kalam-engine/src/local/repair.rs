//! The model sometimes keeps only the first language of a phrase and drops the rest without a word. Then there is far
//! too little text for the time spoken, and decoding both halves separately brings the rest back.
use super::onnx::Result;
use super::segment::{quietest, Phrase};
use kalam_core::{FRAME_SAMPLES, SAMPLE_RATE};

/// Even slow dictation gives more letters per spoken second than this.
const FEW_LETTERS: f32 = 8.0;
/// Shorter phrases rarely hold two languages, and their halves would be too short to decode well.
const MIN_VOICE_SECS: f32 = 5.0;
/// The halves count only when they say clearly more than the whole did.
const CLEARLY_MORE: f32 = 1.35;
/// The cut is never closer to an end than this.
const EDGE: usize = SAMPLE_RATE as usize * 2 / FRAME_SAMPLES;

pub fn transcribe(phrase: &Phrase, decode: impl Fn(&[i16]) -> Result<String>) -> Result<String> {
    let whole = decode(&phrase.pcm)?;
    let frames = phrase.pcm.len() / FRAME_SAMPLES;
    let few = letters(&whole) < FEW_LETTERS * phrase.voiced_secs;
    if !few || phrase.voiced_secs < MIN_VOICE_SECS || frames <= 2 * EDGE {
        return Ok(whole);
    }
    let (first, second) = phrase.pcm.split_at(quietest(&phrase.pcm, EDGE..frames - EDGE).0 * FRAME_SAMPLES);
    let halves = format!("{} {}", decode(first)?, decode(second)?);
    Ok(if letters(&halves) > CLEARLY_MORE * letters(&whole) { halves.trim().to_string() } else { whole })
}

fn letters(text: &str) -> f32 {
    text.chars().filter(|c| c.is_alphanumeric()).count() as f32
}
