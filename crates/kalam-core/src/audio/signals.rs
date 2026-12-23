//! Made-up sounds for the audio tests: noise, fans, tones, and speech-shaped voices and whispers.
use std::f32::consts::TAU;

const RATE: f32 = 16_000.0;

/// xorshift64*: small, repeatable, and good enough to surprise the code under test.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// 0 ..= max
    pub fn below(&mut self, max: usize) -> usize {
        (self.next() >> 33) as usize % (max + 1)
    }
    /// 0.0 .. 1.0
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn gauss(&mut self) -> f32 {
        (0..6).map(|_| self.unit()).sum::<f32>() - 3.0
    }
}

pub fn db(amplitude: f32) -> f32 {
    20.0 * amplitude.max(1e-9).log10()
}

fn samples(secs: f32) -> usize {
    (secs * RATE) as usize
}

/// Scales to an exact RMS level in dBFS.
fn at_level(mut sound: Vec<f32>, level_db: f32) -> Vec<i16> {
    let rms = (sound.iter().map(|s| s * s).sum::<f32>() / sound.len().max(1) as f32).sqrt();
    let gain = 10f32.powf(level_db / 20.0) / rms.max(1e-9);
    sound.iter_mut().for_each(|s| *s *= gain * 32768.0);
    sound.iter().map(|s| s.round() as i16).collect()
}

/// Two-pole resonance: the building block of a vowel.
fn resonate(input: &[f32], centre: f32, width: f32) -> Vec<f32> {
    let r = (-std::f32::consts::PI * width / RATE).exp();
    let (a, b) = (2.0 * r * (TAU * centre / RATE).cos(), -r * r);
    let (mut y1, mut y2) = (0.0, 0.0);
    input
        .iter()
        .map(|x| {
            let y = x * (1.0 - r) + a * y1 + b * y2;
            (y2, y1) = (y1, y);
            y
        })
        .collect()
}

pub fn noise(secs: f32, level_db: f32, seed: u64) -> Vec<i16> {
    let mut rng = Rng::new(seed);
    at_level((0..samples(secs)).map(|_| rng.gauss()).collect(), level_db)
}

/// Low, slightly throbbing roar with a blade hum in it.
pub fn fan(secs: f32, level_db: f32, seed: u64) -> Vec<i16> {
    let mut rng = Rng::new(seed);
    let mut low = 0.0;
    let sound = (0..samples(secs))
        .map(|i| {
            let t = i as f32 / RATE;
            low += (rng.gauss() - low) * 0.12;
            (low + 0.12 * rng.gauss() + 0.2 * (TAU * 118.0 * t).sin()) * (1.0 + 0.12 * (TAU * 1.3 * t).sin())
        })
        .collect();
    at_level(sound, level_db)
}

pub fn tone(freq: f32, secs: f32, level_db: f32) -> Vec<i16> {
    at_level((0..samples(secs)).map(|i| (TAU * freq * i as f32 / RATE).sin()).collect(), level_db)
}

/// Kalam's own start sound: 660 Hz for 50 ms, then 880 Hz for 70 ms, with soft edges.
pub fn start_tone(level_db: f32) -> Vec<i16> {
    let mut sound = vec![];
    for (freq, secs) in [(660.0, 0.05), (880.0, 0.07)] {
        sound.extend((0..samples(secs)).map(|i| {
            let t = i as f32 / RATE;
            (TAU * freq * t).sin() * (t / 0.008).min((secs - t) / 0.02).min(1.0)
        }));
    }
    at_level(sound, level_db)
}

const VOWELS: [[f32; 3]; 5] = [
    [700.0, 1200.0, 2600.0],
    [300.0, 2200.0, 3000.0],
    [350.0, 800.0, 2400.0],
    [500.0, 1800.0, 2500.0],
    [450.0, 1000.0, 2500.0],
];

/// Speech-shaped sound: syllables of changing vowels with fricatives and short closures between them.
/// `whisper` replaces the vocal cords with breath noise.
pub fn speech(secs: f32, level_db: f32, whisper: bool, seed: u64) -> Vec<i16> {
    let mut rng = Rng::new(seed);
    let mut sound = vec![];
    while sound.len() < samples(secs) {
        let vowel = VOWELS[rng.below(VOWELS.len() - 1)];
        let pitch = 110.0 + 60.0 * rng.unit();
        let voiced = samples(0.1 + 0.12 * rng.unit());
        let mut phase = 0.0;
        let source: Vec<f32> = (0..voiced)
            .map(|_| {
                phase = (phase + pitch / RATE) % 1.0;
                if whisper {
                    rng.gauss() * 0.4
                } else {
                    phase - 0.5 + 0.02 * rng.gauss()
                }
            })
            .collect();
        let formants = vowel.map(|f| resonate(&source, f, 90.0));
        sound.extend((0..voiced).map(|i| {
            let edge = (i.min(voiced - i) as f32 / samples(0.02) as f32).min(1.0);
            (formants[0][i] + 0.6 * formants[1][i] + 0.3 * formants[2][i]) * edge
        }));
        let hiss = samples(0.04 + 0.05 * rng.unit());
        let mut last = 0.0;
        sound.extend((0..hiss).map(|_| {
            let white = rng.gauss();
            let high = white - last;
            last = white;
            high * 0.012
        }));
        sound.extend(std::iter::repeat_n(0.0, samples(0.02 + 0.05 * rng.unit())));
    }
    sound.truncate(samples(secs));
    at_level(sound, level_db)
}

pub fn silence(secs: f32) -> Vec<i16> {
    vec![0; samples(secs)]
}

pub fn mix(a: &[i16], b: &[i16]) -> Vec<i16> {
    (0..a.len().max(b.len())).map(|i| a.get(i).unwrap_or(&0).saturating_add(*b.get(i).unwrap_or(&0))).collect()
}

/// Sounds one after the other.
pub fn join(parts: &[&[i16]]) -> Vec<i16> {
    parts.concat()
}
