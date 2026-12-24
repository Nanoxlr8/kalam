//! The sound of one piece of a dictation, ready for every engine, and where a long dictation may be cut.
use kalam_core::data::opus::StreamEncoder;
use kalam_core::{FRAME_SAMPLES, SAMPLE_RATE};
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

pub(crate) fn secs(samples: usize) -> f32 {
    samples as f32 / SAMPLE_RATE as f32
}

pub(crate) fn length(samples: usize) -> Duration {
    Duration::from_secs_f64(samples as f64 / f64::from(SAMPLE_RATE))
}

/// Little-endian bytes, as every service wants raw sound.
pub(crate) fn pcm_bytes(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// Finished sound. The Opus file is made while the user talks; for a clip that comes at once it is made on demand.
pub(crate) struct Clip {
    pcm: Arc<Vec<i16>>,
    range: Range<usize>,
    ogg: RefCell<Option<Arc<Vec<u8>>>>,
}

impl Clip {
    pub fn new(pcm: Arc<Vec<i16>>, range: Range<usize>) -> Clip {
        let end = range.end.min(pcm.len());
        Clip { range: range.start.min(end)..end, pcm, ogg: RefCell::new(None) }
    }

    pub fn pcm(&self) -> &[i16] {
        &self.pcm[self.range.clone()]
    }

    /// The same, to be kept by somebody else. Copies only when this is a part of a longer recording.
    pub fn shared_pcm(&self) -> Arc<Vec<i16>> {
        if self.range.len() == self.pcm.len() { self.pcm.clone() } else { Arc::new(self.pcm().to_vec()) }
    }

    pub fn secs(&self) -> f32 {
        secs(self.range.len())
    }

    /// Ogg Opus, about 3 KB a second. Encoding a long clip takes seconds, so it does not happen on this thread.
    pub async fn ogg(&self) -> Result<Arc<Vec<u8>>, String> {
        if let Some(ready) = self.ogg.borrow().clone() {
            return Ok(ready);
        }
        let (pcm, range) = (self.pcm.clone(), self.range.clone());
        let encoded = tokio::task::spawn_blocking(move || kalam_core::data::opus::encode(&pcm[range]))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let encoded = Arc::new(encoded);
        self.ogg.replace(Some(encoded.clone()));
        Ok(encoded)
    }
}

/// Collects one piece while it is being spoken.
pub(crate) struct Recorder {
    pcm: Vec<i16>,
    /// None once the codec failed; the clip is then encoded on demand, which reports the error where it matters.
    encoder: Option<StreamEncoder>,
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder { pcm: Vec::new(), encoder: StreamEncoder::new(1).ok() }
    }

    pub fn push(&mut self, frame: &[i16]) {
        self.pcm.extend_from_slice(frame);
        if self.encoder.as_mut().is_some_and(|e| e.push(frame).is_err()) {
            self.encoder = None;
        }
    }

    pub fn samples(&self) -> usize {
        self.pcm.len()
    }

    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }

    pub fn finish(self) -> Clip {
        let ogg = self.encoder.and_then(|mut e| e.finish().is_ok().then(|| Arc::new(e.take_pages())));
        let clip = Clip::new(Arc::new(self.pcm), 0..usize::MAX);
        clip.ogg.replace(ogg);
        clip
    }
}

/// Follows the noise floor and tells speech from pauses. Only used to find a good place to cut and to notice a server that
/// stopped listening; whether anything was said at all is decided elsewhere.
pub(crate) struct Pauses {
    floor_db: f32,
    quiet_samples: usize,
}

const FRAME: f32 = FRAME_SAMPLES as f32;

impl Pauses {
    pub fn new() -> Pauses {
        Pauses { floor_db: -50.0, quiet_samples: 0 }
    }

    /// True while somebody seems to speak.
    pub fn hear(&mut self, frame: &[i16]) -> bool {
        if frame.is_empty() {
            return false;
        }
        let power = frame.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / frame.len() as f64;
        let db = (10.0 * (power.max(0.1) / f64::from(i16::MAX).powi(2)).log10()) as f32;
        // Falls at once, rises by 3 dB a second: speech has gaps, noise has not.
        self.floor_db = if db < self.floor_db { db.max(-75.0) } else { (self.floor_db + 0.06 * frame.len() as f32 / FRAME).min(db) };
        let voiced = db > (self.floor_db + 9.0).max(-55.0);
        self.quiet_samples = if voiced { 0 } else { self.quiet_samples + frame.len() };
        voiced
    }

    pub fn quiet(&self) -> Duration {
        length(self.quiet_samples)
    }
}

/// How long a pause has to be to cut there. The closer the hard limit, the less picky.
pub(crate) fn may_cut(length: Duration, quiet: Duration, after: Duration, at: Duration) -> bool {
    if length < after {
        return false;
    }
    let used = (length - after).as_secs_f32() / (at.saturating_sub(after)).as_secs_f32().max(0.001);
    let wanted = Duration::from_millis((400.0 - 320.0 * used.clamp(0.0, 1.0)) as u64);
    length >= at || quiet >= wanted
}

/// Cuts a whole recording into pieces, by the same rule as a live one.
pub(crate) fn pieces(pcm: &[i16], after: Duration, at: Duration) -> Vec<Range<usize>> {
    let (mut pieces, mut start, mut pauses) = (Vec::new(), 0, Pauses::new());
    for (i, frame) in pcm.chunks(FRAME_SAMPLES).enumerate() {
        pauses.hear(frame);
        let end = i * FRAME_SAMPLES + frame.len();
        if end < pcm.len() && may_cut(length(end - start), pauses.quiet(), after, at) {
            pieces.push(start..end);
            start = end;
        }
    }
    pieces.push(start..pcm.len());
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(secs: f32, amplitude: f32) -> Vec<i16> {
        (0..(secs * 16_000.0) as usize).map(|i| ((i as f32 * 0.12).sin() * amplitude) as i16).collect()
    }

    #[test]
    fn a_long_recording_is_cut_in_its_pauses() {
        let mut pcm = Vec::new();
        for _ in 0..40 {
            pcm.extend(tone(2.0, 6000.0));
            pcm.extend(tone(0.5, 20.0));
        }
        let cuts = pieces(&pcm, Duration::from_secs(15), Duration::from_secs(20));
        assert!(cuts.len() >= 5);
        assert_eq!(cuts.iter().map(|r| r.len()).sum::<usize>(), pcm.len());
        for cut in &cuts[..cuts.len() - 1] {
            let around = &pcm[cut.end - 160..cut.end];
            assert!(around.iter().all(|s| s.abs() < 50), "cut at {} is not in a pause", secs(cut.end));
            assert!(length(cut.len()) <= Duration::from_secs(20));
        }
    }

    #[test]
    fn speech_without_a_pause_is_cut_at_the_limit() {
        // Only the 40 ms between words.
        let mut pcm = tone(50.0, 6000.0);
        pcm.chunks_mut(6_400).for_each(|word| word[..640].fill(0));
        let cuts = pieces(&pcm, Duration::from_secs(15), Duration::from_secs(20));
        assert_eq!(cuts, vec![0..320_000, 320_000..640_000, 640_000..800_000]);
        assert_eq!(pieces(&[], Duration::from_secs(15), Duration::from_secs(20)), vec![0..0]);
    }

    #[test]
    fn steady_noise_is_not_speech_and_a_whisper_is() {
        let mut pauses = Pauses::new();
        for frame in tone(30.0, 300.0).chunks(320) {
            pauses.hear(frame);
        }
        assert!(!pauses.hear(&tone(0.02, 300.0)));
        let mut pauses = Pauses::new();
        for frame in tone(1.0, 10.0).chunks(320) {
            pauses.hear(frame);
        }
        assert!(pauses.hear(&tone(0.02, 200.0)));
    }

    #[test]
    fn live_and_late_encoding_give_the_same_file() {
        let pcm = tone(1.3, 5000.0);
        let mut recorder = Recorder::new();
        pcm.chunks(320).for_each(|f| recorder.push(f));
        let live = recorder.finish();
        let late = Clip::new(Arc::new(pcm), 0..usize::MAX);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (live, late) = runtime.block_on(async { (live.ogg().await.unwrap(), late.ogg().await.unwrap()) });
        assert_eq!(live, late);
        assert!((kalam_core::data::opus::duration(&live).unwrap() - 1.3).abs() < 0.03);
    }
}
