use super::{mean_square, power_db};

/// Loudness that draws as an empty and as a full meter. A whisper (-55 dBFS) still moves it clearly (R37).
const EMPTY_DB: f32 = -68.0;
const FULL_DB: f32 = -14.0;
/// Any sound at all shows at least this much, so exactly 0.0 always means a dead microphone.
const FAINTEST: f32 = 0.02;
/// Share of the gap closed per 20 ms frame: up fast, down slowly, like the eye expects.
const RISE: f32 = 0.7;
const FALL: f32 = 0.22;

/// Turns 20 ms frames into the 0..1 level the pill draws.
#[derive(Clone, Debug, Default)]
pub struct LevelMeter {
    level: f32,
}

impl LevelMeter {
    pub fn new() -> Self {
        Self::default()
    }

    /// The new level, 0.0 ..= 1.0. 0.0 only after digital silence.
    pub fn push(&mut self, frame: &[i16]) -> f32 {
        let target = loudness(mean_square(frame));
        let share = if target > self.level { RISE } else { FALL };
        self.level += (target - self.level) * share;
        if target == 0.0 && self.level < FAINTEST {
            self.level = 0.0;
        }
        self.level
    }

    pub fn reset(&mut self) {
        self.level = 0.0;
    }
}

fn loudness(power: f32) -> f32 {
    if power == 0.0 {
        return 0.0;
    }
    ((power_db(power) - EMPTY_DB) / (FULL_DB - EMPTY_DB)).clamp(FAINTEST, 1.0)
}

#[cfg(test)]
mod tests {
    use super::super::signals::{noise, tone};
    use super::*;

    fn settle(samples: &[i16]) -> f32 {
        let mut meter = LevelMeter::new();
        samples.chunks(320).map(|f| meter.push(f)).last().unwrap_or(0.0)
    }

    #[test]
    fn digital_silence_is_exactly_zero_and_any_sound_is_not() {
        assert_eq!(settle(&[0; 16_000]), 0.0);
        let mut one_bit = vec![0i16; 16_000];
        one_bit.iter_mut().step_by(40).for_each(|s| *s = 1);
        assert!(settle(&one_bit) > 0.0);
    }

    #[test]
    fn grows_with_loudness_and_stays_in_range() {
        let levels: Vec<f32> =
            [-75.0, -55.0, -40.0, -25.0, -12.0, 0.0].iter().map(|db| settle(&noise(1.0, *db, 1))).collect();
        assert!(levels.windows(2).all(|w| w[0] < w[1] || w[1] == 1.0), "{levels:?}");
        assert!(levels.iter().all(|l| (0.0..=1.0).contains(l)), "{levels:?}");
        assert!(levels[1] > 0.15, "a whisper must be visible: {levels:?}");
        assert!((0.6..0.95).contains(&levels[3]), "normal speech fills most of the meter: {levels:?}");
    }

    #[test]
    fn rises_within_two_frames_and_falls_gently() {
        let mut meter = LevelMeter::new();
        let loud = tone(440.0, 0.02, -14.0);
        meter.push(&loud);
        let up = meter.push(&loud);
        assert!(up > 0.85, "{up}");
        let after_one = meter.push(&[0; 320]);
        assert!(after_one > 0.5, "no flicker between syllables: {after_one}");
        for _ in 0..40 {
            meter.push(&[0; 320]);
        }
        assert_eq!(meter.push(&[0; 320]), 0.0);
    }

    #[test]
    fn survives_odd_frames() {
        let mut meter = LevelMeter::new();
        assert_eq!(meter.push(&[]), 0.0);
        assert_eq!(meter.push(&[i16::MIN; 7]), 0.7);
        meter.reset();
        assert_eq!(meter.push(&[]), 0.0);
    }
}
