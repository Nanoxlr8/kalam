//! Every number the engine's timing depends on, in one place. Tests shorten the long ones.
use kalam_core::text::Verdict;
use kalam_core::JobKind;
use std::time::Duration;

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// Same shape as `kalam_core::text::check_output`.
pub type Check = fn(&str, Option<&str>, f32, JobKind, &[String]) -> Verdict;

#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    // --- the spare socket
    /// Google drops an idle socket without a word somewhere after 4 minutes.
    pub spare_age: Duration,
    /// Nobody dictated for this long: stop renewing it.
    pub spare_idle: Duration,

    // --- one live turn
    /// The server ends a turn at about 220 s and ignores the rest, so we end it earlier: at a pause, or at last anyway.
    pub cut_after: Duration,
    pub cut_at: Duration,
    /// Held-back audio goes out this many times faster than speech, beyond a small burst. All at once closes the session.
    pub pace: f32,
    pub burst: Duration,
    /// Sent before the end signal, so the last syllable is not swallowed.
    pub trailing_silence: Duration,
    /// A socket that has not accepted the setup by now is probably dead: dial a second one next to it.
    pub setup_patience: Duration,
    pub open_limit: Duration,
    /// The final is here but the server does not say that it is done.
    pub final_grace: Duration,
    /// The server says that it is done and nothing was left to finalise.
    pub settle: Duration,
    /// The final looks like it belongs to an earlier part of the speech.
    pub doubt_grace: Duration,
    /// This much speech without a single sign of life from the server.
    pub deaf_after: Duration,

    // --- the race
    /// Key-up to the first backup while nothing is known about the engine's speed yet.
    pub backup_after: Duration,
    pub backup_per_voiced_sec: Duration,
    /// Bounds for a backup start learned from real answers.
    pub backup_bounds: (Duration, Duration),
    /// From one backup to the next.
    pub next_backup: Duration,
    /// Nothing valid: give up and offer Retry. More for long recordings, never beyond `deadline_max`.
    pub deadline: Duration,
    pub deadline_per_audio_sec: Duration,
    pub deadline_max: Duration,
    /// Rewrite and voice edits: time for the pass over the text.
    pub second_pass: Duration,

    // --- the network
    pub connect: Duration,
    pub probe_first: Duration,
    pub probe_max: Duration,

    pub check: Check,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            spare_age: ms(120_000),
            spare_idle: ms(600_000),
            cut_after: ms(150_000),
            cut_at: ms(200_000),
            pace: 4.0,
            burst: ms(400),
            trailing_silence: ms(200),
            setup_patience: ms(700),
            open_limit: ms(5_000),
            final_grace: ms(150),
            settle: ms(250),
            doubt_grace: ms(400),
            deaf_after: ms(8_000),
            backup_after: ms(900),
            backup_per_voiced_sec: ms(15),
            backup_bounds: (ms(500), ms(1_500)),
            next_backup: ms(1_000),
            deadline: ms(8_000),
            deadline_per_audio_sec: ms(100),
            deadline_max: ms(27_000),
            second_pass: ms(3_000),
            connect: ms(2_500),
            probe_first: ms(1_000),
            probe_max: ms(60_000),
            check: kalam_core::text::check_output,
        }
    }
}
