//! The soft tones at the start and end of a recording, made in memory and played on a thread of their own.
use kalam_core::orchestrator::Sound;
use std::f32::consts::TAU;
use std::sync::mpsc::{sync_channel, SyncSender};
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};

/// The voice detector and the tone filter know these two.
pub(super) const TONES_HZ: [f32; 2] = [660.0, 880.0];
pub(super) const RATE: u32 = 48_000;
/// Peak of the loudest setting, -14 dBFS: a hint, not an alarm.
const LOUDEST: f32 = 0.2;
const FADE_SECS: f32 = 0.012;

/// Frequency (0 = pause) and length of each note.
fn notes(sound: Sound) -> &'static [(f32, f32)] {
    const LOW: f32 = TONES_HZ[0];
    const HIGH: f32 = TONES_HZ[1];
    match sound {
        Sound::Start => &[(LOW, 0.045), (HIGH, 0.06)],
        Sound::Stop => &[(HIGH, 0.045), (LOW, 0.06)],
        Sound::Error => &[(LOW, 0.07), (0.0, 0.05), (LOW, 0.11)],
    }
}

/// Mono samples at [`RATE`]. `volume` goes from 0 to 100 and feels even: half way is half as loud, not half the power.
pub(super) fn synthesise(sound: Sound, volume: u32) -> Vec<i16> {
    let share = volume.min(100) as f32 / 100.0;
    let peak = LOUDEST * share * share * 32767.0;
    let mut samples = vec![];
    for (hz, secs) in notes(sound) {
        let count = (secs * RATE as f32) as usize;
        samples.extend((0..count).map(|i| {
            let at = i as f32 / RATE as f32;
            let edge = at.min(secs - at) / FADE_SECS;
            // Rounded edges, so nothing clicks.
            let shape = if edge < 1.0 { 0.5 - 0.5 * (edge.max(0.0) * TAU / 2.0).cos() } else { 1.0 };
            ((TAU * hz * at).sin() * shape * peak) as i16
        }));
    }
    samples
}

/// A complete .wav file.
fn wav(samples: &[i16]) -> Vec<u8> {
    let size = samples.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + samples.len() * 2);
    file.extend(b"RIFF");
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    for (value, wide) in [(1, false), (1, false), (RATE, true), (RATE * 2, true), (2, false), (16, false)] {
        file.extend(&value.to_le_bytes()[..if wide { 4 } else { 2 }]);
    }
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    file.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    file
}

/// Plays one sound at a time. If the speaker hangs, sounds are skipped and nothing else notices.
pub(super) struct Player {
    queue: Option<SyncSender<(Sound, u32)>>,
}

impl Player {
    pub(super) fn spawn() -> Self {
        let (queue, wanted) = sync_channel::<(Sound, u32)>(1);
        let body = move || {
            for (sound, volume) in wanted {
                let file = wav(&synthesise(sound, volume));
                let data = PCWSTR(file.as_ptr().cast());
                // SAFETY: with SND_MEMORY this is a pointer to a whole .wav file, and with SND_SYNC it is only used
                // until the call returns. Without a speaker the call fails, and silence is right.
                let _ = unsafe { PlaySoundW(data, None, SND_MEMORY | SND_SYNC | SND_NODEFAULT) };
            }
        };
        let thread = std::thread::Builder::new().name("kalam-sound".into()).stack_size(256 * 1024).spawn(body);
        Player { queue: thread.is_ok().then_some(queue) }
    }

    pub(super) fn play(&self, sound: Sound, volume: u32) {
        if let Some(queue) = self.queue.as_ref().filter(|_| volume > 0) {
            // Full = two sounds are still waiting, and a late one would only confuse.
            let _ = queue.try_send((sound, volume));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sounds_are_short_soft_and_without_clicks() {
        for sound in [Sound::Start, Sound::Stop, Sound::Error] {
            let samples = synthesise(sound, 100);
            assert!(samples.len() < RATE as usize / 4, "{sound:?} is under a quarter of a second");
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            assert!((3000..7000).contains(&peak), "{sound:?}: {peak}");
            let jump = samples.windows(2).map(|w| w[0].abs_diff(w[1])).max().unwrap_or(0);
            assert!(jump < 900 && samples[0] == 0 && samples[samples.len() - 1].abs() < 50, "{sound:?}: {jump}");
        }
    }

    #[test]
    fn volume_scales_and_zero_is_silent() {
        let peak = |volume| synthesise(Sound::Start, volume).iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert_eq!(peak(0), 0);
        assert!(peak(25) < peak(50) && peak(50) < peak(100) && peak(1000) == peak(100));
    }

    #[test]
    fn the_file_header_fits_the_samples() {
        let file = wav(&[1, -2, 3]);
        assert_eq!(file.len(), 50);
        assert_eq!(&file[..4], b"RIFF");
        assert_eq!(file[4..8], 42u32.to_le_bytes());
        assert_eq!(&file[8..16], b"WAVEfmt ");
        assert_eq!(file[20..24], [1, 0, 1, 0]);
        assert_eq!(file[24..28], RATE.to_le_bytes());
        assert_eq!(file[28..36], [0, 0x77, 1, 0, 2, 0, 16, 0]);
        assert_eq!(file[40..44], 6u32.to_le_bytes());
        assert_eq!(file[44..], [1, 0, 0xFE, 0xFF, 3, 0]);
    }

    #[test]
    fn playing_never_waits() {
        let player = Player::spawn();
        let start = std::time::Instant::now();
        (0..50).for_each(|_| player.play(Sound::Start, 1));
        assert!(start.elapsed().as_millis() < 100);
    }
}
