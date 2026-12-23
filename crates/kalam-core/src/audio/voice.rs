use super::{power_db, FULL_SCALE};
use crate::types::{FRAME_SAMPLES, SAMPLE_RATE};
use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::time::Duration;

/// A pause this long is a good place to commit what was said so far (literal mode), or to cut a very long dictation.
pub const PAUSE: Duration = Duration::from_millis(400);
/// Sustained peak (1.0 = full scale) under which a recording without any voice holds nothing worth sending: -50 dBFS,
/// some 8 dB below the peaks of a -55 dBFS whisper.
pub const HARD_FLOOR: f32 = 0.0032;

const FRAME_SECS: f32 = FRAME_SAMPLES as f32 / SAMPLE_RATE as f32;
const PAUSE_FRAMES: u32 = PAUSE.as_millis() as u32 / 20;

/// Where speech lives, away from mains hum and the rumble of a desk: centre and Q of each band-pass.
const BANDS: [(f32, f32); 4] = [(450.0, 0.8), (1250.0, 1.0), (2800.0, 1.2), (5200.0, 1.3)];
/// Everything below is rumble.
const RUMBLE_HZ: f32 = 150.0;
/// Per-band power below which sound is the converter's own noise, never speech.
const NOTHING_DB: f32 = -80.0;
/// How far one band, or all bands on average, must rise above the background to be a candidate for speech.
const ONE_BAND_DB: f32 = 8.0;
const ALL_BANDS_DB: f32 = 5.0;

/// The background is the quietest moment of the last three seconds, kept as six half-second minimums.
const BLOCKS: usize = 6;
const BLOCK_FRAMES: u32 = 25;
/// Sound that moves less than this for this long is a machine, not a person.
const STEADY_FRAMES: usize = 30;
const STEADY_DB: f32 = 3.5;

/// Shorter bursts are key clicks and bumps.
const MIN_RUN: u32 = 5;
/// Gaps between syllables that still count as talking.
const BRIDGE: u32 = 10;

/// Kalam's start sound can only be heard this early, even over a slow Bluetooth speaker.
const TONE_FRAMES: u32 = 75;
const TONES_HZ: [f32; 2] = [660.0, 880.0];
/// Share of a frame's power that must sit in the tones. A vowel spreads over many harmonics and stays far below.
const TONE_SHARE: f32 = 0.7;

/// What one frame told us.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    /// The user is talking (stays true through the short gaps between syllables).
    pub voiced: bool,
    /// Set once per pause, on the frame that makes it [`PAUSE`] long. Only after speech.
    pub pause: bool,
}

/// True when a finished recording is not worth sending. The only place that may say so: with any voice, or any sound
/// above [`HARD_FLOOR`], the recording is transcribed and the engine decides (R37).
pub fn nothing_heard(voiced_secs: f32, peak: f32) -> bool {
    voiced_secs <= 0.0 && peak < HARD_FLOOR
}

/// Finds speech in 20 ms frames, down to a whisper, over whatever noise the room has.
///
/// It compares four frequency bands with their own recent minimum, so it needs no calibration and no fixed threshold.
/// Being wrong is cheap: the answer steers the tail, the early commit and the sanity check of the transcript, and never
/// deletes audio.
#[derive(Clone, Debug)]
pub struct VoiceDetector {
    rumble: Biquad,
    bands: [Band; BANDS.len()],
    /// Average level of all bands over the last [`STEADY_FRAMES`].
    recent: VecDeque<f32>,
    frames: u32,
    voiced_frames: u32,
    /// Candidate frames in a row.
    run: u32,
    /// Frames since the last speech; None before the first.
    quiet: Option<u32>,
    /// Peaks of the last two frames, to look past clicks.
    last_peaks: [f32; 2],
    peak: f32,
}

impl Default for VoiceDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceDetector {
    pub fn new() -> Self {
        VoiceDetector {
            rumble: Biquad::high_pass(RUMBLE_HZ, 0.7),
            bands: BANDS.map(|(centre, q)| Band::new(centre, q)),
            recent: VecDeque::with_capacity(STEADY_FRAMES),
            frames: 0,
            voiced_frames: 0,
            run: 0,
            quiet: None,
            last_peaks: [0.0; 2],
            peak: 0.0,
        }
    }

    /// Feed every frame of one recording, in order. Start a new detector for the next recording.
    pub fn push(&mut self, frame: &[i16]) -> Heard {
        self.frames += 1;
        if self.frames <= TONE_FRAMES && is_start_tone(frame) {
            return self.count(false);
        }
        self.track_peak(frame);
        let candidate = self.rises_above_background(frame);
        self.count(candidate)
    }

    /// Seconds of speech so far, short gaps included.
    pub fn voiced_secs(&self) -> f32 {
        self.voiced_frames as f32 * FRAME_SECS
    }

    pub fn total_secs(&self) -> f32 {
        self.frames as f32 * FRAME_SECS
    }

    /// Loudest sample that was held up for 60 ms: a key click or our own start sound does not count. 1.0 = full scale.
    pub fn peak(&self) -> f32 {
        self.peak
    }

    /// Time since the last speech; zero before the first word.
    pub fn quiet_for(&self) -> Duration {
        Duration::from_millis(u64::from(self.quiet.unwrap_or(0)) * 20)
    }

    fn track_peak(&mut self, frame: &[i16]) {
        let peak = frame.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        let peak = f32::from(peak) / FULL_SCALE;
        let held = peak.min(self.last_peaks[0]).min(self.last_peaks[1]);
        self.peak = self.peak.max(held);
        self.last_peaks = [self.last_peaks[1], peak];
    }

    fn rises_above_background(&mut self, frame: &[i16]) -> bool {
        let clean: Vec<f32> = frame.iter().map(|s| self.rumble.run(f32::from(*s) / FULL_SCALE)).collect();
        let (mut best, mut sum, mut level) = (f32::MIN, 0.0, 0.0);
        let new_block = self.frames.is_multiple_of(BLOCK_FRAMES);
        for band in &mut self.bands {
            let above = band.push(&clean, new_block);
            best = best.max(above);
            sum += above;
            level += band.level;
        }
        let count = self.bands.len() as f32;
        if self.is_steady(level / count) {
            self.bands.iter_mut().for_each(Band::accept_as_background);
            return false;
        }
        best >= ONE_BAND_DB || sum / count >= ALL_BANDS_DB
    }

    fn is_steady(&mut self, level: f32) -> bool {
        if self.recent.len() == STEADY_FRAMES {
            self.recent.pop_front();
        }
        self.recent.push_back(level);
        let (low, high) = self.recent.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        self.recent.len() == STEADY_FRAMES && high - low < STEADY_DB
    }

    fn count(&mut self, candidate: bool) -> Heard {
        self.run = if candidate { self.run + 1 } else { 0 };
        let quiet = self.quiet.map_or(u32::MAX, |q| q + 1);
        if self.run >= MIN_RUN {
            // The run is credited from its first frame, and a short gap before it belongs to the same words.
            let gap = if self.run == MIN_RUN { quiet.saturating_sub(MIN_RUN) } else { 0 };
            self.voiced_frames += if self.run == MIN_RUN { MIN_RUN } else { 1 };
            self.voiced_frames += if gap <= BRIDGE { gap } else { 0 };
            self.quiet = Some(0);
        } else if self.quiet.is_some() {
            self.quiet = Some(quiet);
        }
        Heard { voiced: self.quiet.is_some_and(|q| q <= BRIDGE), pause: self.quiet == Some(PAUSE_FRAMES) }
    }
}

/// One frequency band: how loud it is now, and how loud it is when nobody talks.
#[derive(Clone, Debug)]
struct Band {
    filter: Biquad,
    /// Smoothed level in dB; None before the first frame.
    smooth: Option<f32>,
    level: f32,
    minimums: [f32; BLOCKS],
    block: usize,
}

impl Band {
    fn new(centre: f32, q: f32) -> Self {
        Band {
            filter: Biquad::band_pass(centre, q),
            smooth: None,
            level: NOTHING_DB,
            minimums: [f32::MAX; BLOCKS],
            block: 0,
        }
    }

    /// Takes a frame and says how many dB it is above the background.
    fn push(&mut self, frame: &[f32], new_block: bool) -> f32 {
        let power = frame.iter().map(|s| self.filter.run(*s).powi(2)).sum::<f32>() / frame.len().max(1) as f32;
        let now = power_db(power).max(NOTHING_DB);
        self.level = self.smooth.map_or(now, |s| (s + now) / 2.0);
        self.smooth = Some(self.level);
        if new_block {
            self.block = (self.block + 1) % BLOCKS;
            self.minimums[self.block] = self.level;
        }
        self.minimums[self.block] = self.minimums[self.block].min(self.level);
        self.level - self.background()
    }

    fn background(&self) -> f32 {
        self.minimums.iter().copied().fold(f32::MAX, f32::min)
    }

    /// Someone switched a fan on: that is the new silence.
    fn accept_as_background(&mut self) {
        self.minimums = [self.level; BLOCKS];
    }
}

/// Second-order filter section (RBJ cookbook), transposed direct form II.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn high_pass(freq: f32, q: f32) -> Self {
        let (cos, alpha) = Self::angle(freq, q);
        let edge = (1.0 + cos) / 2.0;
        Self::normalised([edge, -(1.0 + cos), edge], cos, alpha)
    }

    fn band_pass(freq: f32, q: f32) -> Self {
        let (cos, alpha) = Self::angle(freq, q);
        Self::normalised([alpha, 0.0, -alpha], cos, alpha)
    }

    fn angle(freq: f32, q: f32) -> (f32, f32) {
        let w = TAU * freq / SAMPLE_RATE as f32;
        (w.cos(), w.sin() / (2.0 * q))
    }

    fn normalised(b: [f32; 3], cos: f32, alpha: f32) -> Self {
        let a0 = 1.0 + alpha;
        Biquad { b: b.map(|v| v / a0), a: [-2.0 * cos / a0, (1.0 - alpha) / a0], z: [0.0; 2] }
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        // The tiny offset keeps the filter out of denormal numbers, which are very slow, during digital silence.
        self.z[1] = self.b[2] * x - self.a[1] * y + 1e-20;
        y
    }
}

/// Goertzel at Kalam's own two notes, against the whole frame.
fn is_start_tone(frame: &[i16]) -> bool {
    let len = frame.len().max(1) as f32;
    let windowed: Vec<f32> = frame
        .iter()
        .enumerate()
        .map(|(i, s)| f32::from(*s) / FULL_SCALE * (0.5 - 0.5 * (TAU * (i as f32 + 0.5) / len).cos()))
        .collect();
    let total: f32 = windowed.iter().map(|s| s * s).sum();
    if total / len < 1e-9 {
        return false;
    }
    let tones: f32 = TONES_HZ.iter().map(|hz| goertzel(&windowed, *hz)).sum();
    // With a Hann window a pure tone reaches exactly 1.0 here.
    tones * 3.0 / len / total > TONE_SHARE
}

fn goertzel(samples: &[f32], freq: f32) -> f32 {
    let turn = 2.0 * (TAU * freq / SAMPLE_RATE as f32).cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for x in samples {
        (s1, s2) = (x + turn * s1 - s2, s1);
    }
    s1 * s1 + s2 * s2 - turn * s1 * s2
}

#[cfg(test)]
mod tests {
    use super::super::signals::*;
    use super::*;
    use std::time::Instant;

    fn listen(sound: &[i16]) -> VoiceDetector {
        let mut detector = VoiceDetector::new();
        sound.chunks_exact(320).for_each(|f| {
            detector.push(f);
        });
        detector
    }

    fn share_voiced(sound: &[i16]) -> f32 {
        let detector = listen(sound);
        detector.voiced_secs() / detector.total_secs()
    }

    #[test]
    fn hears_normal_speech_at_any_loudness() {
        for seed in 1..=6 {
            for level in [-45.0, -35.0, -25.0, -12.0] {
                let sound = mix(&join(&[&silence(0.5), &speech(4.0, level, false, seed)]), &noise(4.5, -68.0, seed));
                let heard = listen(&sound).voiced_secs();
                assert!((2.8..4.4).contains(&heard), "{level} dBFS, voice {seed}: {heard} s of 4");
            }
        }
    }

    #[test]
    fn r37_hears_a_whisper_at_minus_55_dbfs() {
        for seed in 1..=8 {
            for floor in [-90.0, -75.0, -68.0] {
                let sound =
                    mix(&join(&[&silence(0.4), &speech(3.0, -55.0, true, seed)]), &noise(3.4, floor, seed + 50));
                let detector = listen(&sound);
                assert!(detector.voiced_secs() > 1.5, "whisper {seed} over {floor} dBFS: {} s", detector.voiced_secs());
                assert!(!nothing_heard(detector.voiced_secs(), detector.peak()));
                // Even a detector that heard nothing would not get this recording thrown away.
                assert!(detector.peak() > HARD_FLOOR, "peak {}", db(detector.peak()));
            }
        }
    }

    #[test]
    fn hears_speech_that_starts_with_the_very_first_sample() {
        for seed in 1..=8 {
            let sound = mix(&speech(1.2, -28.0, false, seed), &noise(1.2, -65.0, seed));
            let heard = listen(&sound).voiced_secs();
            assert!(heard > 0.4, "voice {seed}: {heard} s");
        }
    }

    #[test]
    fn hears_one_short_word() {
        for seed in 1..=10 {
            let sound =
                mix(&join(&[&silence(0.3), &speech(0.3, -30.0, false, seed), &silence(0.4)]), &noise(1.0, -65.0, seed));
            let heard = listen(&sound).voiced_secs();
            assert!((0.1..0.5).contains(&heard), "word {seed}: {heard} s");
        }
    }

    #[test]
    fn hears_speech_over_a_running_fan() {
        for seed in 1..=6 {
            let sound =
                mix(&join(&[&silence(1.0), &speech(4.0, -30.0, false, seed), &silence(1.0)]), &fan(6.0, -45.0, seed));
            let heard = listen(&sound).voiced_secs();
            assert!((2.0..4.6).contains(&heard), "voice {seed}: {heard} s of 4");
        }
    }

    #[test]
    fn r36_a_minute_of_noise_is_not_speech() {
        for level in [-70.0, -55.0, -40.0, -25.0] {
            for seed in 1..=3 {
                assert_eq!(listen(&noise(60.0, level, seed)).voiced_secs(), 0.0, "hiss at {level} dBFS, seed {seed}");
                assert_eq!(listen(&fan(60.0, level, seed)).voiced_secs(), 0.0, "fan at {level} dBFS, seed {seed}");
            }
        }
        assert_eq!(listen(&tone(50.0, 60.0, -20.0)).voiced_secs(), 0.0, "mains hum");
    }

    #[test]
    fn a_fan_switched_on_is_silence_again_within_a_second() {
        let sound = join(&[&noise(3.0, -65.0, 1), &fan(20.0, -35.0, 2)]);
        let heard = listen(&sound).voiced_secs();
        assert!(heard < 1.0, "{heard} s");
        let mut detector = listen(&sound);
        let after: usize = fan(20.0, -35.0, 3).chunks_exact(320).filter(|f| detector.push(f).voiced).count();
        assert_eq!(after, 0);
    }

    #[test]
    fn a_long_hesitation_does_not_deafen_it() {
        let hum = resonant_hum(1.5, -28.0);
        let sound =
            mix(&join(&[&silence(0.5), &hum, &silence(0.2), &speech(3.0, -28.0, false, 4)]), &noise(5.2, -65.0, 9));
        let mut detector = VoiceDetector::new();
        let mut late = 0;
        for (i, frame) in sound.chunks_exact(320).enumerate() {
            let voiced = detector.push(frame).voiced;
            late += usize::from(voiced && i > 110);
        }
        assert!(late > 120, "only {late} of 150 frames after a drawn-out vowel");
    }

    fn resonant_hum(secs: f32, level: f32) -> Vec<i16> {
        let parts: Vec<Vec<i16>> = (1..8).map(|h| tone(130.0 * h as f32, secs, level - 6.0 * h as f32)).collect();
        parts.iter().fold(vec![], |all, part| mix(&all, part))
    }

    #[test]
    fn silence_is_nothing_and_quiet_rooms_are_nothing() {
        for sound in [silence(3.0), noise(3.0, -75.0, 1), noise(3.0, -66.0, 2)] {
            let detector = listen(&sound);
            assert_eq!(detector.voiced_secs(), 0.0);
            assert!(nothing_heard(detector.voiced_secs(), detector.peak()), "peak {}", db(detector.peak()));
        }
    }

    #[test]
    fn loud_enough_audio_is_never_thrown_away_even_when_unsure() {
        let detector = listen(&noise(3.0, -45.0, 3));
        assert_eq!(detector.voiced_secs(), 0.0);
        assert!(!nothing_heard(detector.voiced_secs(), detector.peak()), "the engine decides about steady sound");
        assert!(!nothing_heard(0.02, 0.0), "any voice at all is sent");
        assert!(nothing_heard(0.0, 0.0));
    }

    #[test]
    fn kalams_own_start_sound_is_not_speech() {
        for level in [-10.0, -20.0, -35.0, -50.0] {
            for offset in [0, 57, 160, 311] {
                let lead = vec![0; 1600 + offset];
                let sound = mix(&join(&[&lead, &start_tone(level), &silence(1.5)]), &noise(1.7, -75.0, 5));
                let detector = listen(&sound);
                assert_eq!(detector.voiced_secs(), 0.0, "{level} dBFS, offset {offset}");
                assert!(
                    nothing_heard(detector.voiced_secs(), detector.peak()),
                    "{level} dBFS: peak {}",
                    db(detector.peak())
                );
            }
        }
    }

    #[test]
    fn speech_right_after_or_over_the_start_sound_still_counts() {
        for seed in 1..=5 {
            let after = join(&[&silence(0.1), &start_tone(-20.0), &speech(1.5, -28.0, false, seed)]);
            assert!(listen(&mix(&after, &noise(1.7, -65.0, seed))).voiced_secs() > 0.7);
            let over = mix(&join(&[&silence(0.1), &start_tone(-35.0)]), &speech(1.5, -25.0, false, seed));
            assert!(listen(&over).voiced_secs() > 0.7);
        }
    }

    #[test]
    fn key_clicks_are_not_speech_and_do_not_raise_the_peak() {
        let mut sound = noise(3.0, -68.0, 1);
        for at in [1_000, 9_000, 21_000, 30_500] {
            for (i, s) in noise(0.012, -18.0, at as u64).into_iter().enumerate() {
                sound[at + i] = s;
            }
        }
        let detector = listen(&sound);
        assert_eq!(detector.voiced_secs(), 0.0);
        assert!(nothing_heard(detector.voiced_secs(), detector.peak()));
    }

    #[test]
    fn a_pause_is_reported_once_when_it_is_400_ms_long() {
        let sentence = speech(1.5, -28.0, false, 2);
        let sound =
            join(&[&silence(1.0), &sentence, &silence(1.0), &sentence, &silence(0.15), &sentence, &silence(3.0)]);
        let sound = mix(&sound, &noise(9.6, -66.0, 4));
        let mut detector = VoiceDetector::new();
        let pauses: Vec<f32> = sound
            .chunks_exact(320)
            .enumerate()
            .filter(|(_, f)| detector.push(f).pause)
            .map(|(i, _)| i as f32 * 0.02)
            .collect();
        assert_eq!(pauses.len(), 2, "{pauses:?}");
        assert!((2.8..3.1).contains(&pauses[0]) && (7.0..7.3).contains(&pauses[1]), "{pauses:?}");
        assert!(detector.quiet_for() >= Duration::from_millis(2500));
    }

    #[test]
    fn no_pause_before_the_first_word() {
        let mut detector = VoiceDetector::new();
        assert!(noise(5.0, -60.0, 1).chunks_exact(320).all(|f| detector.push(f) == Heard::default()));
        assert_eq!(detector.quiet_for(), Duration::ZERO);
    }

    #[test]
    fn survives_odd_frames() {
        let mut detector = VoiceDetector::new();
        for frame in [&[][..], &[i16::MIN; 1], &[i16::MAX; 320], &[i16::MIN; 5000], &[0; 320]] {
            detector.push(frame);
        }
        assert!(detector.voiced_secs().is_finite() && detector.peak() <= 1.0);
    }

    #[test]
    fn costs_well_under_one_percent_of_a_core() {
        let sound = mix(&speech(10.0, -28.0, false, 1), &noise(10.0, -60.0, 1));
        let start = Instant::now();
        let share = share_voiced(&sound);
        let cost = start.elapsed().as_secs_f64() / 10.0 * 100.0;
        println!("voice detector: {cost:.3} % of a core, {share:.2} voiced");
        if !cfg!(debug_assertions) {
            assert!(cost < 1.0, "{cost} %");
        }
    }
}
