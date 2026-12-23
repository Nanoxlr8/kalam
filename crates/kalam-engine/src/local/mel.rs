//! Log-mel features exactly as the model was trained on: pre-emphasis 0.97, 25 ms Hann window every 10 ms,
//! 512-point FFT, 128 Slaney bands up to 8 kHz, natural log, then each band normalised over the phrase.
use std::f64::consts::PI;

pub const BANDS: usize = 128;
const RATE: f64 = kalam_core::SAMPLE_RATE as f64;
const N: usize = 512;
const HOP: usize = 160;
const WINDOW: usize = 400;

pub struct Mel {
    window: Vec<f64>,
    /// First FFT bin and the weights from there on, per band.
    bands: Vec<(usize, Vec<f64>)>,
    /// e^(-2 pi i k / N) for k < N/2.
    twiddles: Vec<(f64, f64)>,
}

impl Mel {
    pub fn new() -> Mel {
        let mut window = vec![0.0; N];
        for i in 0..WINDOW {
            window[(N - WINDOW) / 2 + i] = 0.5 - 0.5 * (2.0 * PI * i as f64 / (WINDOW - 1) as f64).cos();
        }
        let top = to_mel(RATE / 2.0);
        let edges: Vec<f64> = (0..BANDS + 2).map(|i| to_hz(top * i as f64 / (BANDS + 1) as f64)).collect();
        let bands = edges
            .windows(3)
            .map(|e| {
                let weight = |bin: usize| {
                    let f = bin as f64 * RATE / N as f64;
                    ((f - e[0]) / (e[1] - e[0])).min((e[2] - f) / (e[2] - e[1])).max(0.0) * 2.0 / (e[2] - e[0])
                };
                let first = (0..=N / 2).find(|&b| weight(b) > 0.0).unwrap_or(0);
                (first, (first..=N / 2).map(weight).take_while(|&w| w > 0.0).collect())
            })
            .collect();
        let twiddles = (0..N / 2).map(|k| (2.0 * PI * k as f64 / N as f64).sin_cos()).map(|(s, c)| (c, -s)).collect();
        Mel { window, bands, twiddles }
    }

    /// Band after band, `frames` values each. Returns the values and the number of frames.
    pub fn features(&self, pcm: &[i16]) -> (Vec<f32>, usize) {
        let frames = 1 + pcm.len() / HOP;
        let mut out = vec![0f32; BANDS * frames];
        // Two real frames per complex transform.
        for t in (0..frames).step_by(2) {
            let mut z = [(0.0, 0.0); N];
            for (i, z) in z.iter_mut().enumerate() {
                *z = (self.sample(pcm, t, i), if t + 1 < frames { self.sample(pcm, t + 1, i) } else { 0.0 });
            }
            fft(&mut z, &self.twiddles);
            let mut power = [[0.0f64; N / 2 + 1]; 2];
            for k in 0..=N / 2 {
                let (a, b) = (z[k], z[(N - k) % N]);
                let sum = (a.0 + b.0, a.1 - b.1);
                let diff = (a.1 + b.1, b.0 - a.0);
                power[0][k] = (sum.0 * sum.0 + sum.1 * sum.1) / 4.0;
                power[1][k] = (diff.0 * diff.0 + diff.1 * diff.1) / 4.0;
            }
            for (half, power) in power.iter().enumerate().take(frames - t) {
                for (band, (first, weights)) in self.bands.iter().enumerate() {
                    let energy: f64 = weights.iter().zip(&power[*first..]).map(|(w, p)| w * p).sum();
                    out[band * frames + t + half] = (energy + (-24f64).exp2()).ln() as f32;
                }
            }
        }
        for band in out.chunks_exact_mut(frames) {
            normalise(band);
        }
        (out, frames)
    }

    /// Windowed, pre-emphasised sample `i` of frame `t`; the signal is centred on its frames and zero outside.
    fn sample(&self, pcm: &[i16], t: usize, i: usize) -> f64 {
        let Some(at) = (t * HOP + i).checked_sub(N / 2) else { return 0.0 };
        let Some(&x) = pcm.get(at) else { return 0.0 };
        let before = if at == 0 { 0.0 } else { f64::from(pcm[at - 1]) };
        (f64::from(x) - 0.97 * before) / 32768.0 * self.window[i]
    }
}

fn normalise(band: &mut [f32]) {
    let n = band.len() as f64;
    let mean = band.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let variance = band.iter().map(|&v| (f64::from(v) - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    let scale = variance.sqrt() + 1e-5;
    for v in band {
        *v = ((f64::from(*v) - mean) / scale) as f32;
    }
}

fn to_mel(hz: f64) -> f64 {
    if hz < 1000.0 { hz * 3.0 / 200.0 } else { 15.0 + (hz / 1000.0).ln() * 27.0 / 6.4f64.ln() }
}

fn to_hz(mel: f64) -> f64 {
    if mel < 15.0 { mel * 200.0 / 3.0 } else { 1000.0 * ((mel - 15.0) * 6.4f64.ln() / 27.0).exp() }
}

/// In-place radix-2 transform.
fn fft(z: &mut [(f64, f64); N], twiddles: &[(f64, f64)]) {
    for i in 0..N {
        let j = i.reverse_bits() >> (usize::BITS - N.trailing_zeros());
        if i < j {
            z.swap(i, j);
        }
    }
    let mut half = 1;
    while half < N {
        for block in z.chunks_exact_mut(2 * half) {
            let (low, high) = block.split_at_mut(half);
            for (k, (a, b)) in low.iter_mut().zip(high).enumerate() {
                let w = twiddles[k * (N / 2 / half)];
                let t = (b.0 * w.0 - b.1 * w.1, b.0 * w.1 + b.1 * w.0);
                *b = (a.0 - t.0, a.1 - t.1);
                *a = (a.0 + t.0, a.1 + t.1);
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(len: usize) -> Vec<i16> {
        let mut seed = 1u32;
        (0..len)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 18) as i16 - 8192
            })
            .collect()
    }

    #[test]
    fn matches_a_direct_transform() {
        let mel = Mel::new();
        let pcm = noise(N + 3 * HOP);
        let mut z = [(0.0, 0.0); N];
        for (i, z) in z.iter_mut().enumerate() {
            *z = (mel.sample(&pcm, 2, i), 0.0);
        }
        let input = z;
        fft(&mut z, &mel.twiddles);
        for k in [0, 1, 7, 100, 255, 256, 511] {
            let (mut re, mut im) = (0.0, 0.0);
            for (n, x) in input.iter().enumerate() {
                let a = -2.0 * PI * (k * n) as f64 / N as f64;
                re += x.0 * a.cos();
                im += x.0 * a.sin();
            }
            assert!((z[k].0 - re).abs() < 1e-9 && (z[k].1 - im).abs() < 1e-9, "bin {k}");
        }
    }

    #[test]
    fn shape_and_normalisation() {
        let mel = Mel::new();
        for len in [0, 1, 159, 160, 16_000, 16_123] {
            let (values, frames) = mel.features(&noise(len));
            assert_eq!(frames, 1 + len / HOP);
            assert_eq!(values.len(), BANDS * frames);
            assert!(values.iter().all(|v| v.is_finite()));
        }
        let (values, frames) = mel.features(&noise(16_000));
        let band = &values[40 * frames..41 * frames];
        let mean: f32 = band.iter().sum::<f32>() / frames as f32;
        assert!(mean.abs() < 1e-4);
    }

    #[test]
    fn a_tone_lands_in_its_band() {
        let mel = Mel::new();
        assert_eq!(mel.bands.len(), BANDS);
        assert!(mel.bands.iter().all(|(_, w)| !w.is_empty()));
        // 1 kHz is mel 15 of about 45.2, so just below band 42 of 128.
        let bin = 1000 * N / RATE as usize;
        let best = (0..BANDS)
            .max_by(|&a, &b| {
                let w = |i: usize| bin.checked_sub(mel.bands[i].0).and_then(|j| mel.bands[i].1.get(j)).copied().unwrap_or(0.0);
                w(a).total_cmp(&w(b))
            })
            .unwrap();
        assert!((40..45).contains(&best), "{best}");
    }
}
