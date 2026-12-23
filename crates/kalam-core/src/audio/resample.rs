use super::FULL_SCALE;
use crate::types::SAMPLE_RATE;
use std::f64::consts::PI;

/// Everything up to this share of the smaller Nyquist frequency passes; from the Nyquist frequency on, nothing does.
const PASS: f64 = 0.9;
/// How far aliases are pushed down.
const STOP_DB: f64 = 80.0;
/// Enough phases for every common rate to hit its filter exactly; odd rates interpolate between neighbours.
const MAX_PHASES: usize = 640;
const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

/// Streaming converter from whatever the device delivers to mono 16-bit 16 kHz.
///
/// A windowed-sinc filter bank evaluated once per output sample. The read position is a pair of integers, so it cannot
/// drift, and the output does not depend on how the input was cut into blocks.
pub struct Resampler {
    channels: usize,
    /// Channels that ever carried a signal. Mono microphones often pose as stereo with one dead side; averaging the dead
    /// side in would halve a whisper.
    alive: Vec<bool>,
    filter: Option<Filter>,
}

impl Resampler {
    /// None when the format makes no sense (0 channels, or a rate outside 8-192 kHz).
    pub fn new(in_rate: u32, channels: u16) -> Option<Self> {
        if channels == 0 || !RATES.contains(&in_rate) {
            return None;
        }
        let filter = (in_rate != SAMPLE_RATE).then(|| Filter::new(in_rate));
        Some(Resampler { channels: usize::from(channels), alive: vec![false; usize::from(channels)], filter })
    }

    /// Interleaved float samples (what WASAPI shared mode delivers). Appends to `out`.
    pub fn push_f32(&mut self, interleaved: &[f32], out: &mut Vec<i16>) {
        self.push(interleaved, |s| if s.is_finite() { s } else { 0.0 }, out);
    }

    /// Interleaved 16-bit samples. Appends to `out`.
    pub fn push_i16(&mut self, interleaved: &[i16], out: &mut Vec<i16>) {
        self.push(interleaved, |s| f32::from(s) / FULL_SCALE, out);
    }

    /// End of the recording: the few samples the filter was still holding back.
    pub fn finish(&mut self, out: &mut Vec<i16>) {
        if let Some(filter) = &mut self.filter {
            filter.finish(out);
        }
    }

    fn push<S: Copy>(&mut self, interleaved: &[S], to_f32: impl Fn(S) -> f32, out: &mut Vec<i16>) {
        for frame in interleaved.chunks_exact(self.channels) {
            let mut sum = 0.0;
            let mut count = 0;
            for (sample, alive) in frame.iter().zip(&mut self.alive) {
                let value = to_f32(*sample);
                *alive |= value != 0.0;
                sum += value;
                count += u32::from(*alive);
            }
            let mono = sum / count.max(1) as f32;
            match &mut self.filter {
                Some(filter) => filter.history.push(mono),
                None => out.push(to_i16(mono)),
            }
        }
        if let Some(filter) = &mut self.filter {
            filter.drain(out);
        }
    }
}

/// The cast saturates, so an overdriven input clips instead of wrapping around.
fn to_i16(sample: f32) -> i16 {
    (sample * FULL_SCALE).round() as i16
}

struct Filter {
    /// Output advances by `step / unit` input samples.
    step: usize,
    unit: usize,
    /// Fraction of an input sample between `history[0]`'s filter centre and the next output, in `unit`ths.
    fraction: usize,
    phases: usize,
    /// `phases + 1` rows of `taps` coefficients.
    table: Vec<f32>,
    taps: usize,
    history: Vec<f32>,
}

impl Filter {
    fn new(in_rate: u32) -> Self {
        let divisor = gcd(in_rate, SAMPLE_RATE);
        let unit = (SAMPLE_RATE / divisor) as usize;
        let phases = unit.min(MAX_PHASES);
        let nyquist = f64::from(in_rate.min(SAMPLE_RATE)) / 2.0 / f64::from(in_rate);
        let half = half_length(nyquist * (1.0 - PASS));
        let cutoff = nyquist * (1.0 + PASS) / 2.0;
        let table = (0..=phases).flat_map(|p| row(p as f64 / phases as f64, half, cutoff)).collect();
        // The first output is centred on the first input sample, so nothing is delayed or lost at the start.
        let history = vec![0.0; half - 1];
        Filter { step: (in_rate / divisor) as usize, unit, fraction: 0, phases, table, taps: 2 * half, history }
    }

    fn drain(&mut self, out: &mut Vec<i16>) {
        let mut start = 0;
        while start + self.taps <= self.history.len() {
            let window = &self.history[start..start + self.taps];
            out.push(to_i16(self.output(window)));
            self.fraction += self.step;
            start += self.fraction / self.unit;
            self.fraction %= self.unit;
        }
        // Never past the end: the window is always many steps long.
        self.history.drain(..start);
    }

    fn finish(&mut self, out: &mut Vec<i16>) {
        self.history.resize(self.history.len() + self.taps / 2, 0.0);
        self.drain(out);
        self.history.clear();
        self.history.resize(self.taps / 2 - 1, 0.0);
        self.fraction = 0;
    }

    fn output(&self, window: &[f32]) -> f32 {
        let scaled = self.fraction * self.phases;
        let (phase, rest) = (scaled / self.unit, scaled % self.unit);
        let exact = dot(window, self.row(phase));
        if rest == 0 {
            return exact;
        }
        let next = dot(window, self.row(phase + 1));
        exact + (next - exact) * (rest as f32 / self.unit as f32)
    }

    fn row(&self, phase: usize) -> &[f32] {
        &self.table[phase * self.taps..][..self.taps]
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Kaiser's formula: samples on each side needed for a transition this wide (as a share of the input rate).
fn half_length(transition: f64) -> usize {
    let taps = (STOP_DB - 8.0) / (2.285 * 2.0 * PI * transition);
    (taps / 2.0).ceil() as usize + 1
}

/// Filter coefficients for an output that falls `fraction` of a sample after the middle of the window.
fn row(fraction: f64, half: usize, cutoff: f64) -> Vec<f32> {
    let beta = 0.1102 * (STOP_DB - 8.7);
    let raw: Vec<f64> = (0..2 * half)
        .map(|i| {
            let distance = fraction + (half - 1) as f64 - i as f64;
            sinc(2.0 * cutoff * distance) * kaiser(distance / half as f64, beta)
        })
        .collect();
    let gain: f64 = raw.iter().sum();
    raw.iter().map(|c| (c / gain) as f32).collect()
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

fn kaiser(x: f64, beta: f64) -> f64 {
    bessel_i0(beta * (1.0 - x * x).max(0.0).sqrt()) / bessel_i0(beta)
}

fn bessel_i0(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut k = 1.0;
    while term > sum * 1e-12 {
        term *= quarter / (k * k);
        sum += term;
        k += 1.0;
    }
    sum
}

/// Written in lanes because the compiler may not reorder a plain float sum, and so could not use SIMD for it.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    const LANES: usize = 8;
    let mut sums = [0.0f32; LANES];
    let (a, b) = (a.chunks_exact(LANES), b.chunks_exact(LANES));
    let rest: f32 = a.remainder().iter().zip(b.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in a.zip(b) {
        for lane in 0..LANES {
            sums[lane] += x[lane] * y[lane];
        }
    }
    sums.iter().sum::<f32>() + rest
}

#[cfg(test)]
mod tests {
    use super::super::signals::{db, Rng};
    use super::*;
    use std::time::Instant;

    const RATES_IN_USE: [u32; 13] =
        [8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

    fn convert(rate: u32, input: &[f32], block: usize) -> Vec<i16> {
        let mut resampler = Resampler::new(rate, 1).expect("valid format");
        let mut out = vec![];
        input.chunks(block).for_each(|b| resampler.push_f32(b, &mut out));
        resampler.finish(&mut out);
        out
    }

    fn sine(rate: u32, freq: f64, secs: f64) -> Vec<f32> {
        (0..(f64::from(rate) * secs) as usize)
            .map(|i| (0.5 * (2.0 * PI * freq * i as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    /// Loudest difference from the ideal 16 kHz sine, away from the two ends, in dB below that sine.
    fn error_db(out: &[i16], freq: f64) -> f32 {
        let worst = (400..out.len() - 400)
            .map(|i| {
                let ideal = 0.5 * (2.0 * PI * freq * i as f64 / 16_000.0).sin();
                (f64::from(out[i]) / 32768.0 - ideal).abs()
            })
            .fold(0.0, f64::max);
        db((worst / 0.5) as f32)
    }

    #[test]
    fn a_tone_comes_out_as_the_same_tone_at_every_rate() {
        for rate in RATES_IN_USE.into_iter().chain([44_099, 47_999, 37_800]) {
            for freq in [200.0, 1_000.0, 3_400.0] {
                let error = error_db(&convert(rate, &sine(rate, freq, 0.5), 480), freq);
                assert!(error < -60.0, "{rate} Hz, tone {freq}: error {error} dB");
            }
        }
    }

    #[test]
    fn speech_range_is_flat_and_everything_above_is_gone() {
        for rate in [44_100, 48_000, 96_000, 192_000] {
            for freq in [100.0, 2_500.0, 5_000.0, 7_000.0] {
                let error = error_db(&convert(rate, &sine(rate, freq, 0.3), 1000), freq);
                assert!(error < -55.0, "{rate} Hz, tone {freq}: error {error} dB");
            }
            for freq in [8_100.0, 9_000.0, 12_000.0, 15_900.0, 20_000.0] {
                let out = convert(rate, &sine(rate, freq, 0.3), 1000);
                let loudest = out[400..out.len() - 400].iter().map(|s| i32::from(*s).abs()).max().unwrap_or(0);
                assert!(loudest <= 4, "{rate} Hz: {freq} Hz leaked through as {loudest}");
            }
        }
    }

    #[test]
    fn a_sweep_has_no_clicks_and_no_block_edges() {
        let rate = 48_000;
        let sweep: Vec<f32> = (0..rate as usize * 2)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                (0.5 * (2.0 * PI * (100.0 * t + 1_500.0 * t * t)).sin()) as f32
            })
            .collect();
        for block in [441, 480, 1024] {
            let out = convert(rate, &sweep, block);
            for (i, sample) in out.iter().enumerate().take(out.len() - 400).skip(400) {
                let t = i as f64 / 16_000.0;
                let ideal = 0.5 * (2.0 * PI * (100.0 * t + 1_500.0 * t * t)).sin();
                let error = (f64::from(*sample) / 32768.0 - ideal).abs();
                assert!(error < 0.001, "sample {i}, block {block}: off by {error}");
            }
        }
    }

    #[test]
    fn output_does_not_depend_on_block_size() {
        let mut rng = Rng::new(7);
        for rate in [8_000, 11_025, 16_000, 44_100, 44_099, 48_000, 192_000] {
            let input: Vec<f32> = (0..rate as usize / 4).map(|_| rng.unit() - 0.5).collect();
            let whole = convert(rate, &input, input.len());
            for block in [1, 3, 37, 480, 481, 4096] {
                assert_eq!(convert(rate, &input, block), whole, "{rate} Hz in blocks of {block}");
            }
            let mut resampler = Resampler::new(rate, 1).expect("valid format");
            let (mut out, mut at) = (vec![], 0);
            while at < input.len() {
                let end = (at + rng.below(900)).min(input.len());
                resampler.push_f32(&input[at..end], &mut out);
                at = end;
            }
            resampler.finish(&mut out);
            assert_eq!(out, whole, "{rate} Hz in random blocks");
        }
    }

    #[test]
    fn length_is_exact_so_nothing_drifts() {
        for rate in RATES_IN_USE.into_iter().chain([44_099, 47_999]) {
            let samples = rate as usize * 3 + 17;
            let mut resampler = Resampler::new(rate, 1).expect("valid format");
            let mut out = vec![];
            let block = vec![0.1f32; 4096];
            let mut left = samples;
            let mut total = 0;
            while left > 0 {
                let take = left.min(block.len());
                resampler.push_f32(&block[..take], &mut out);
                left -= take;
                total += out.len();
                out.clear();
            }
            resampler.finish(&mut out);
            total += out.len();
            let expected = (samples as u64 * 16_000).div_ceil(u64::from(rate));
            assert_eq!(total as u64, expected, "{rate} Hz");
        }
    }

    #[test]
    fn sixteen_khz_passes_untouched() {
        let input: Vec<i16> = (-2000..2000).map(|i| (i * 16) as i16).chain([i16::MIN, i16::MAX, 0]).collect();
        let mut out = vec![];
        let mut resampler = Resampler::new(16_000, 1).expect("valid format");
        resampler.push_i16(&input, &mut out);
        resampler.finish(&mut out);
        assert_eq!(out, input);
    }

    #[test]
    fn channels_are_averaged_and_dead_ones_ignored() {
        let mut both = Resampler::new(16_000, 2).expect("valid format");
        let mut out = vec![];
        both.push_i16(&[1000, 3000, -2000, 0], &mut out);
        assert_eq!(out, [2000, -1000]);

        let mut one_dead = Resampler::new(16_000, 4).expect("valid format");
        out.clear();
        one_dead.push_i16(&[0, 800, 0, 0, 0, -400, 0, 0], &mut out);
        assert_eq!(out, [800, -400], "a mono microphone posing as many channels keeps its loudness");

        out.clear();
        one_dead.push_i16(&[1, 2, 3], &mut out);
        assert!(out.is_empty(), "an incomplete sample frame is not guessed at");
    }

    #[test]
    fn hostile_floats_neither_panic_nor_spread() {
        let mut resampler = Resampler::new(48_000, 1).expect("valid format");
        let mut out = vec![];
        let mut input = vec![0.0f32; 4800];
        input[100] = f32::NAN;
        input[200] = f32::INFINITY;
        resampler.push_f32(&input, &mut out);
        assert!(out.iter().all(|s| *s == 0));
        out.clear();
        resampler.push_f32(&[5.0; 4800], &mut out);
        assert_eq!(out.last(), Some(&i16::MAX), "too loud clips, it does not wrap");
    }

    #[test]
    fn silly_formats_are_refused() {
        for (rate, channels) in [(0, 1), (48_000, 0), (7_999, 1), (192_001, 2), (u32::MAX, 1)] {
            assert!(Resampler::new(rate, channels).is_none(), "{rate} Hz, {channels} channels");
        }
    }

    /// Not a claim about the user's PC, but an order of magnitude: the budget is 1 % of a core.
    #[test]
    fn costs_well_under_one_percent_of_a_core() {
        for (rate, channels) in [(48_000u32, 2u16), (44_100, 2), (192_000, 2)] {
            let block = vec![0.1f32; rate as usize / 100 * usize::from(channels)];
            let setup = Instant::now();
            let mut resampler = Resampler::new(rate, channels).expect("valid format");
            let setup = setup.elapsed();
            let mut out = Vec::with_capacity(16_000);
            let start = Instant::now();
            for _ in 0..1000 {
                out.clear();
                resampler.push_f32(&block, &mut out);
            }
            let share = start.elapsed().as_secs_f64() / 10.0 * 100.0;
            println!("{rate} Hz x{channels}: {share:.3} % of a core, setup {setup:?}");
            if !cfg!(debug_assertions) {
                assert!(share < 1.0, "{rate} Hz costs {share} %");
            }
        }
    }
}
