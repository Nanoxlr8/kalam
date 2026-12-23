//! Cuts a recording into phrases at pauses, so that most of a dictation is already decoded when the key goes up.
use kalam_core::audio::{nothing_heard, VoiceDetector};
use kalam_core::{FRAME_SAMPLES, SAMPLE_RATE};
use std::ops::Range;

const FRAMES_PER_SEC: usize = SAMPLE_RATE as usize / FRAME_SAMPLES;
/// Shorter phrases are kept together with the next one: the model needs some context.
const MIN: usize = FRAMES_PER_SEC * 12 / 10;
const PAUSE_MS: u128 = 400;
/// From here on a shorter pause will do, so that the wait after the key goes up stays short.
const LONG: usize = FRAMES_PER_SEC * 10;
const SHORT_PAUSE_MS: u128 = 260;
/// Someone who never pauses is cut at the quietest moment of the last few seconds.
const MAX: usize = FRAMES_PER_SEC * 20;
const SEARCH: usize = FRAMES_PER_SEC * 6;
/// Silence kept in front of a phrase, and more of it before the very first word, which may start as a whisper.
const LEAD: usize = FRAMES_PER_SEC * 4 / 10;
const FIRST_LEAD: usize = FRAMES_PER_SEC;

#[derive(Clone, Debug, PartialEq)]
pub struct Phrase {
    pub pcm: Vec<i16>,
    /// Samples of the job used up by this phrase and everything before it.
    pub end: u64,
    pub voiced_secs: f32,
}

pub struct Segmenter {
    detector: VoiceDetector,
    pcm: Vec<i16>,
    /// Position of `pcm[0]` in the job.
    start: u64,
    /// The rest of the last push that did not fill a frame.
    loose: Vec<i16>,
    voiced_before: f32,
}

impl Segmenter {
    /// `start` is where the audio begins, when an earlier helper has done the part before it.
    pub fn new(start: u64) -> Segmenter {
        Segmenter { detector: VoiceDetector::new(), pcm: Vec::new(), start, loose: Vec::new(), voiced_before: 0.0 }
    }

    pub fn push(&mut self, pcm: &[i16], mut on_phrase: impl FnMut(Phrase)) {
        self.loose.extend_from_slice(pcm);
        let loose = std::mem::take(&mut self.loose);
        let frames = loose.chunks_exact(FRAME_SAMPLES);
        self.loose = frames.remainder().to_vec();
        for frame in frames {
            if let Some(phrase) = self.frame(frame) {
                on_phrase(phrase);
            }
        }
    }

    fn frame(&mut self, frame: &[i16]) -> Option<Phrase> {
        let waiting = self.voiced() <= 0.0;
        self.detector.push(frame);
        self.pcm.extend_from_slice(frame);
        if waiting {
            // Until the first word is heard everything is kept: if none comes, the model gets to decide (see `finish`).
            let spoke_before = self.voiced_before > 0.0;
            if spoke_before || self.voiced() > 0.0 {
                self.keep_last(if spoke_before { LEAD } else { FIRST_LEAD });
            }
            return None;
        }
        let frames = self.pcm.len() / FRAME_SAMPLES;
        let pause = self.detector.quiet_for().as_millis();
        if frames >= MIN && (pause >= PAUSE_MS || frames >= LONG && pause >= SHORT_PAUSE_MS) {
            return Some(self.cut(self.pcm.len()));
        }
        (frames >= MAX).then(|| self.cut(self.quietest_moment(frames - SEARCH..frames - FRAMES_PER_SEC / 5)))
    }

    /// The key is up. What is left becomes the last phrases (several only when no voice was found in a long recording).
    pub fn finish(mut self) -> Vec<Phrase> {
        let loose = std::mem::take(&mut self.loose);
        self.pcm.extend(loose);
        let never_spoke = self.voiced_before + self.voiced() <= 0.0;
        if never_spoke && nothing_heard(0.0, self.detector.peak()) || !never_spoke && self.voiced() <= 0.0 {
            return vec![];
        }
        let mut phrases = vec![];
        while self.pcm.len() > MAX * FRAME_SAMPLES {
            phrases.push(self.cut(self.quietest_moment(MAX - SEARCH..MAX)));
        }
        if !self.pcm.is_empty() {
            phrases.push(self.cut(self.pcm.len()));
        }
        phrases
    }

    fn voiced(&self) -> f32 {
        self.detector.voiced_secs() - self.voiced_before
    }

    fn cut(&mut self, at: usize) -> Phrase {
        let voiced_secs = self.voiced();
        self.voiced_before += voiced_secs;
        let rest = self.pcm.split_off(at);
        let pcm = std::mem::replace(&mut self.pcm, rest);
        self.start += pcm.len() as u64;
        Phrase { pcm, end: self.start, voiced_secs }
    }

    fn keep_last(&mut self, frames: usize) {
        let extra = self.pcm.len().saturating_sub(frames * FRAME_SAMPLES);
        self.pcm.drain(..extra);
        self.start += extra as u64;
    }

    fn quietest_moment(&self, frames: Range<usize>) -> usize {
        quietest(&self.pcm, frames).0 * FRAME_SAMPLES
    }
}

/// The middle of the quietest 100 ms inside `frames`, as a frame number, and its mean power.
pub fn quietest(pcm: &[i16], frames: Range<usize>) -> (usize, f32) {
    const SPAN: usize = 5;
    let power = |frame: usize| -> f32 {
        let from = (frame * FRAME_SAMPLES).min(pcm.len());
        let to = (from + SPAN * FRAME_SAMPLES).min(pcm.len());
        pcm[from..to].iter().map(|&s| f32::from(s).powi(2)).sum::<f32>() / (SPAN * FRAME_SAMPLES) as f32
    };
    let mut best = (frames.start, f32::MAX);
    for frame in frames.start..frames.end.saturating_sub(SPAN).max(frames.start + 1) {
        let p = power(frame);
        if p < best.1 {
            best = (frame + SPAN / 2, p);
        }
    }
    best
}
