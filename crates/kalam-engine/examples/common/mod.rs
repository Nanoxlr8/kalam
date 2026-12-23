//! Recordings for the examples: WAV (16-bit, any rate, any number of channels) or Ogg Opus as Kalam saves it.
use kalam_core::audio::{Resampler, VoiceDetector};
use kalam_core::FRAME_SAMPLES;
use kalam_engine::Keys;
use std::path::Path;

pub fn read(path: &Path) -> Result<Vec<i16>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.starts_with(b"OggS") {
        return kalam_core::data::opus::decode(&bytes).map_err(|e| e.to_string());
    }
    wav(&bytes).ok_or_else(|| format!("{}: not a 16-bit WAV or an Ogg Opus file", path.display()))
}

fn wav(bytes: &[u8]) -> Option<Vec<i16>> {
    let short = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut format) = (12, None);
    loop {
        let (name, size) = (bytes.get(at..at + 4)?, long(at + 4)? as usize);
        match name {
            b"fmt " if short(at + 22)? == 16 => format = Some((short(at + 10)?, long(at + 12)?)),
            b"data" => {
                let (channels, rate) = format?;
                let data = &bytes[at + 8..(at + 8).saturating_add(size).min(bytes.len())];
                let samples: Vec<i16> = data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
                let (mut resampler, mut out) = (Resampler::new(rate, channels)?, Vec::new());
                resampler.push_i16(&samples, &mut out);
                resampler.finish(&mut out);
                return Some(out);
            }
            _ => {}
        }
        at += 8 + size + size % 2;
    }
}

pub fn voiced_secs(pcm: &[i16]) -> f32 {
    let mut detector = VoiceDetector::new();
    pcm.chunks(FRAME_SAMPLES).for_each(|f| {
        detector.push(f);
    });
    detector.voiced_secs()
}

/// GEMINI_API_KEY, ELEVENLABS_API_KEY and GROQ_API_KEY, as far as they are set.
pub fn keys() -> Keys {
    let all = [("gemini", "GEMINI_API_KEY"), ("elevenlabs", "ELEVENLABS_API_KEY"), ("groq", "GROQ_API_KEY")];
    Keys(all.into_iter().filter_map(|(name, variable)| Some((name.to_string(), std::env::var(variable).ok()?))).collect())
}
