//! One dictation and everything the orchestrator knows about it.
use super::{HotkeyId, Now, PillPhase};
use crate::settings::{AppRule, InsertMethod, Settings};
use crate::types::*;
use std::sync::Arc;
use std::time::Duration;

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// Held longer than this, the key means "talk while I hold"; shorter is a tap that locks the microphone on.
pub(super) const TAP: Duration = ms(350);
/// A press that ends a recording could still turn out to be a shortcut, which the hotkey thread knows within 250 ms.
/// Without a release the recording ends after this.
pub(super) const STOP_SURE: Duration = ms(300);
/// Without a selection there is nothing to edit, so this is the one place that waits for the context. Copying the
/// selection can take a second; the rest is for a busy PC.
pub(super) const READING: Duration = ms(1300);
pub(super) const ARMING: Duration = ms(3000);
/// The capture worker reports ~30 times a second. This much silence from it means it is gone.
pub(super) const MIC_LOST: Duration = ms(3000);
/// Time for the capture worker to hand over the end of a recording, on top of the tail.
pub(super) const HAND_OVER: Duration = ms(2000);
pub(super) const INSERTING: Duration = ms(5000);
/// Finding out where the caret is before "paste last" and "insert here". A frozen app is not waited for.
pub(super) const LOOKING: Duration = ms(250);
/// A microphone that delivers nothing but zeros for this long is muted or broken.
pub(super) const MIC_SILENT: Duration = ms(1500);
/// Recorded after key-up: long while the user is still speaking the last syllable, short when they already stopped (R30).
pub(super) const TAIL: Duration = ms(250);
pub(super) const SHORT_TAIL: Duration = ms(60);
pub(super) const ALREADY_QUIET: Duration = ms(200);
/// Warning before the recording limit (R18).
pub(super) const WARN_BEFORE: Duration = ms(60_000);

const WORKING: Duration = ms(4000);
const WORKING_WITH_BACKUP: Duration = ms(10_000);
const WORKING_MAX: Duration = ms(30_000);
/// The same for a clip from the history, which nobody is waiting for.
const BACKGROUND_MAX: Duration = ms(120_000);
/// Rewrite and voice edits need a second pass over the text.
const SECOND_PASS: Duration = ms(2000);
/// Extra patience per second of audio.
const PER_AUDIO_SECOND: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    /// Voice edit: waiting for the selected text. Nothing is recorded yet.
    Reading,
    /// The microphone is opening.
    Arming,
    Listening,
    /// The key is up, the tail is being recorded.
    Stopping,
    /// The engine has the audio.
    Working,
    /// The text waits for its turn to be typed.
    Ready,
    Inserting,
    Closed(End),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    /// Typed, copied, or put into its history row, whichever was asked for.
    Done,
    /// The text is ready but was not typed.
    Held,
    /// Nothing was said.
    Empty,
    Failed,
    Cancelled,
    /// Waits for the network or the quota, and is sent again without being asked.
    Parked,
}

/// What happens with the text once it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    Insert,
    /// Too late to type it by itself: show it with "insert here".
    Offer,
    /// Asked for on the history page: the row is all that changes.
    RowOnly,
}

/// A finished text and the other wording of it that "Undo cleanup" swaps to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Words {
    pub text: String,
    pub other: Option<String>,
}

#[derive(Debug)]
pub(super) struct Job {
    pub id: JobId,
    pub kind: JobKind,
    /// As they were when the dictation started; later changes are for the next one.
    pub settings: Arc<Settings>,
    pub stage: Stage,
    /// When the current stage must be over. See `deadline`.
    pub until: Now,
    pub delivery: Delivery,

    /// Hands-free: a second press stops it, not the release.
    pub locked: bool,
    pub pressed_at: Now,
    /// The key that was pressed to end the recording, and when. Its release makes it certain.
    pub stop_asked: Option<(HotkeyId, Now)>,
    pub mic: String,
    /// When real samples began to arrive. Some = there is audio on disk.
    pub listening_since: Option<Now>,
    pub last_level_at: Now,
    pub last_voice_at: Option<Now>,
    pub mic_alive: bool,
    /// Speech and length: our own estimate while recording, then the exact numbers of the capture worker. For a
    /// recording from the history nobody knows the speech (negative) nor the length (zero).
    pub voiced_secs: f32,
    pub total_secs: f32,

    pub target: Option<Target>,
    pub field: Field,
    /// The selected text a voice edit works on.
    pub source: Option<String>,
    /// That selection is not there any more, so the result has nothing to replace.
    pub selection_gone: bool,
    /// When the last look at the screen was asked for.
    pub looked_at: Now,

    /// Key-up as the input thread saw it, for the latency numbers. None for retries.
    pub released_at: Option<Now>,
    /// When the engine got this job; it orders jobs and messages on the pill, and caps the wait.
    pub busy_since: Now,
    /// When it first had to wait for the network or the quota.
    pub parked_at: Option<Now>,
    /// How often it was sent again because a rate limit was over.
    pub waits: u32,
    pub backup: bool,
    pub interim: String,
    /// The engine closed the job while the user was still talking.
    pub early: Option<FailReason>,
    /// Why the first answer looked wrong. Some = the audio was sent again to be written down word for word.
    pub doubt: Option<String>,
    /// Best text so far when no good one came: a doubted answer, or the live words.
    pub spare: Option<String>,
    pub words: Option<Words>,
}

impl Job {
    pub fn new(id: JobId, kind: JobKind, settings: Arc<Settings>, now: Now) -> Self {
        Job {
            id,
            kind,
            settings,
            stage: Stage::Arming,
            until: now + ARMING,
            delivery: Delivery::Insert,
            locked: false,
            pressed_at: now,
            stop_asked: None,
            mic: String::new(),
            listening_since: None,
            last_level_at: now,
            last_voice_at: None,
            mic_alive: false,
            voiced_secs: 0.0,
            total_secs: 0.0,
            target: None,
            field: Field::default(),
            source: None,
            selection_gone: false,
            looked_at: now,
            released_at: None,
            busy_since: now,
            parked_at: None,
            waits: 0,
            backup: false,
            interim: String::new(),
            early: None,
            doubt: None,
            spare: None,
            words: None,
        }
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.stage, Stage::Closed(_))
    }

    /// The user can still talk into it, and Esc still cancels it.
    pub fn is_recording(&self) -> bool {
        matches!(self.stage, Stage::Reading | Stage::Arming | Stage::Listening)
    }

    /// The pill and the typing queue only care about these.
    pub fn is_foreground(&self) -> bool {
        self.delivery == Delivery::Insert
    }

    pub fn has_audio(&self) -> bool {
        self.listening_since.is_some()
    }

    /// Any words at all, even live or doubted ones.
    pub fn has_text(&self) -> bool {
        self.words.is_some() || self.spare.is_some() || !self.interim.trim().is_empty()
    }

    pub fn mode(&self) -> Option<Mode> {
        match self.kind {
            JobKind::Dictate(mode) => Some(mode),
            JobKind::EditSelection => None,
        }
    }

    pub fn is_edit(&self) -> bool {
        self.kind == JobKind::EditSelection
    }

    /// Takes over a look at the screen. The latest one counts, except where it is worth less than the one before.
    pub fn see(&mut self, target: Target, field: Field) {
        let Some(before) = &self.target else {
            (self.target, self.field) = (Some(target), field);
            return;
        };
        let same_window = before.hwnd == target.hwnd;
        if self.is_edit() {
            // An edit belongs to the text that was selected, wherever the user looks now.
            let selection = field.selection.as_deref().filter(|_| same_window);
            self.selection_gone =
                selection.is_some_and(|now| Some(now.trim()) != self.source.as_deref().map(str::trim));
            return;
        }
        // Clicking "stop" in Kalam's own window does not make it the destination.
        let is_own = target.kind == AppKind::Own && field.state != FieldState::Editable && before.kind != AppKind::Own;
        if (target.hwnd == 0 && before.hwnd != 0) || is_own {
            return;
        }
        // The app did not answer this time. What it said before still holds, above all "this is a password".
        let knows_nothing = field.state == FieldState::Unknown && field.before.is_none() && field.selection.is_none();
        let same_control = same_window
            && before.focus_hwnd == target.focus_hwnd
            && (field.runtime_id.is_empty() || field.runtime_id == self.field.runtime_id);
        if !(knows_nothing && same_control) {
            self.field = field;
        }
        self.target = Some(target);
    }

    /// The user's own rule for the app this goes to.
    pub fn rule(&self) -> Option<&AppRule> {
        let exe = &self.target.as_ref()?.exe;
        self.settings.app_rules.iter().find(|rule| !rule.exe.is_empty() && rule.exe.eq_ignore_ascii_case(exe))
    }

    pub fn method(&self) -> InsertMethod {
        self.rule().and_then(|rule| rule.method).unwrap_or(self.settings.insert_method)
    }

    /// What the engine may know about the app (a setting can forbid it).
    pub fn target_for_engine(&self) -> Option<Target> {
        self.target.clone().filter(|_| self.settings.app_context)
    }

    /// Fills in the length of the recording if the capture worker never told us.
    pub fn estimate_length(&mut self, now: Now) {
        if let Some(since) = self.listening_since.filter(|_| self.total_secs == 0.0) {
            self.total_secs = now.saturating_sub(since).as_secs_f32();
        }
    }

    pub fn recording_limit(&self) -> Duration {
        Duration::from_secs(u64::from(self.settings.max_minutes.clamp(1, 24 * 60)) * 60)
    }

    /// Time left before the recording limit, once it is close enough to say so.
    pub fn limit_warning(&self, now: Now) -> Option<Duration> {
        let limit = self.recording_limit();
        let left = (self.listening_since? + limit).saturating_sub(now);
        (left <= WARN_BEFORE.min(limit / 4)).then_some(left)
    }

    /// How long the engine may take. `whole_clip`: it gets the audio at once instead of having listened live.
    pub fn patience(&self, whole_clip: bool) -> Duration {
        if self.has_audio() && self.total_secs == 0.0 {
            // An old recording of unknown length.
            return self.longest();
        }
        let base = if whole_clip || self.backup { WORKING_WITH_BACKUP } else { WORKING };
        let second_pass = match self.kind {
            JobKind::Dictate(Mode::Rewrite) | JobKind::EditSelection => SECOND_PASS,
            JobKind::Dictate(_) => Duration::ZERO,
        };
        let scaled = Duration::from_secs_f32((self.total_secs * PER_AUDIO_SECOND).clamp(0.0, 30.0));
        (base + second_pass + scaled).min(self.longest())
    }

    fn longest(&self) -> Duration {
        if self.is_foreground() {
            WORKING_MAX
        } else {
            BACKGROUND_MAX
        }
    }

    pub fn start_working(&mut self, now: Now, whole_clip: bool) {
        self.stage = Stage::Working;
        self.until = (now + self.patience(whole_clip)).min(self.busy_since + self.longest());
    }

    /// The engine showed a sign of life: wait a little longer, but never beyond the overall limit.
    pub fn extend(&mut self, now: Now, by: Duration) {
        self.until = self.until.max(now + by).min(self.busy_since + self.longest());
    }

    pub fn deadline(&self) -> Option<Now> {
        let stop = self.stop_asked.filter(|_| self.is_recording()).map(|(_, at)| at + STOP_SURE);
        let stage = match self.stage {
            // Whatever is being typed has its own.
            Stage::Ready | Stage::Inserting | Stage::Closed(_) => return None,
            Stage::Listening => self.until.min(self.last_level_at + MIC_LOST),
            _ => self.until,
        };
        Some(stop.map_or(stage, |stop| stop.min(stage)))
    }

    pub fn phase(&self) -> PillPhase {
        match self.stage {
            Stage::Reading | Stage::Arming => PillPhase::Arming,
            Stage::Listening => PillPhase::Listening,
            Stage::Stopping | Stage::Working | Stage::Ready | Stage::Inserting => PillPhase::Working,
            Stage::Closed(_) => PillPhase::Idle,
        }
    }
}
