//! Takes Kalam's own start and stop sounds out of what the microphone hears.
use super::sounds::TONES_HZ;
use kalam_core::SAMPLE_RATE;
use std::f32::consts::TAU;

/// Narrow enough to leave speech alone, wide enough for the soft edges of the tones.
const Q: f32 = 4.0;

/// One narrow gap in the spectrum per tone. It works however late and however loud the echo arrives, and costs speech
/// nothing that matters.
pub(super) struct ToneFilter {
    gaps: [Notch; TONES_HZ.len()],
}

impl ToneFilter {
    pub(super) fn new() -> Self {
        ToneFilter { gaps: TONES_HZ.map(Notch::new) }
    }

    pub(super) fn clean(&mut self, samples: &mut [i16]) {
        for sample in samples {
            let clean = self.gaps.iter_mut().fold(f32::from(*sample), |x, gap| gap.run(x));
            // The cast saturates.
            *sample = clean.round() as i16;
        }
    }
}

/// Second-order band-stop filter (RBJ cookbook), transposed direct form II.
struct Notch {
    b0: f32,
    b1: f32,
    a2: f32,
    z: [f32; 2],
}

impl Notch {
    fn new(centre: f32) -> Self {
        let w = TAU * centre / SAMPLE_RATE as f32;
        let alpha = w.sin() / (2.0 * Q);
        let scale = 1.0 / (1.0 + alpha);
        Notch { b0: scale, b1: -2.0 * w.cos() * scale, a2: (1.0 - alpha) * scale, z: [0.0; 2] }
    }

    fn run(&mut self, x: f32) -> f32 {
        // For a notch b0 = b2 and b1 = a1.
        let y = self.b0 * x + self.z[0];
        self.z[0] = self.b1 * (x - y) + self.z[1];
        self.z[1] = self.b0 * x - self.a2 * y;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::super::sounds;
    use super::*;
    use kalam_core::audio::Resampler;
    use kalam_core::orchestrator::Sound;

    fn power(samples: &[i16]) -> f64 {
        samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / samples.len() as f64
    }

    #[test]
    fn our_own_sounds_almost_disappear() {
        for sound in [Sound::Start, Sound::Stop, Sound::Error] {
            let mut heard = vec![];
            let mut resampler = Resampler::new(sounds::RATE, 1).expect("a normal rate");
            resampler.push_i16(&sounds::synthesise(sound, 100), &mut heard);
            let before = power(&heard);
            ToneFilter::new().clean(&mut heard);
            let left = 10.0 * (power(&heard) / before).log10();
            assert!(left < -13.0, "{sound:?}: {left:.1} dB left");
        }
    }

    #[test]
    fn speech_frequencies_pass() {
        for hz in [150.0f32, 300.0, 450.0, 1200.0, 2500.0, 5000.0] {
            let mut tone: Vec<i16> =
                (0..8000).map(|i| ((TAU * hz * i as f32 / SAMPLE_RATE as f32).sin() * 8000.0) as i16).collect();
            let before = power(&tone);
            ToneFilter::new().clean(&mut tone);
            let change = 10.0 * (power(&tone) / before).log10();
            assert!(change > -1.5, "{hz} Hz: {change:.1} dB");
        }
    }

    #[test]
    fn full_scale_input_does_not_wrap_around() {
        let mut square: Vec<i16> = (0..3200).map(|i| if i / 9 % 2 == 0 { i16::MAX } else { i16::MIN }).collect();
        let before = square.clone();
        ToneFilter::new().clean(&mut square);
        let flipped = square.iter().zip(&before).filter(|(a, b)| a.unsigned_abs() > 30_000 && (**a > 0) != (**b > 0));
        assert_eq!(flipped.count(), 0);
    }
}
