//! From the key press to the end of the recording.
use super::job::*;
use super::pill::Card;
use super::*;
use crate::audio::nothing_heard;
use std::sync::Arc;

/// A key that repeats while held repeats at least this often, even with the accessibility delays of Windows. A press
/// after a longer gap is a new one whose release got lost.
const KEY_GAP: Duration = Duration::from_millis(2500);
/// A press with this much speech behind it was no slip, whatever anyone says.
const REAL_SPEECH_SECS: f32 = 1.0;
/// Longest step between two level reports that is counted as sound.
const LEVEL_GAP: Duration = Duration::from_millis(100);

/// Which hotkeys are down, to tell a press from the repeats of a held key.
#[derive(Debug, Default)]
pub(super) struct Keys {
    last_down: [Option<Now>; 3],
    /// The dictation or "paste last" that the key began with this press.
    began: [Option<JobId>; 3],
}

impl Keys {
    /// False for a repeat.
    fn press(&mut self, key: HotkeyId, at: Now) -> bool {
        let before = self.last_down[key as usize].replace(at);
        let is_new = before.is_none_or(|last| at.saturating_sub(last) > KEY_GAP);
        if is_new {
            self.began[key as usize] = None;
        }
        is_new
    }

    fn release(&mut self, key: HotkeyId) {
        self.last_down[key as usize] = None;
        self.began[key as usize] = None;
    }
}

fn kind_of(key: HotkeyId, settings: &Settings) -> Option<JobKind> {
    match key {
        HotkeyId::Dictate => Some(JobKind::Dictate(settings.mode)),
        HotkeyId::EditSelection => Some(JobKind::EditSelection),
        HotkeyId::PasteLast => None,
    }
}

impl Orchestrator {
    pub(super) fn recording(&self) -> Option<&Job> {
        self.jobs.iter().find(|job| job.is_recording())
    }

    /// `at` is when the key really went down, which can be earlier than the messages handled before it.
    pub(super) fn on_key_down(&mut self, key: HotkeyId, at: Now) {
        if !self.keys.press(key, at) {
            return;
        }
        let first_new = self.next_id;
        let kind = kind_of(key, &self.settings);
        let recording = self.jobs.iter_mut().find(|job| job.is_recording());
        match (kind, recording) {
            (None, _) => self.paste_last(),
            (Some(kind), None) => self.start(kind, at, false),
            // Pressing the key of a recording that is still "held" means its release got lost.
            (Some(kind), Some(job)) if job.locked || job.is_edit() == (kind == JobKind::EditSelection) => {
                job.stop_asked.get_or_insert((key, at));
            }
            _ => {}
        }
        self.keys.began[key as usize] = (self.next_id > first_new).then_some(first_new);
    }

    /// The press was part of a shortcut: undo what it began. A recording it was about to end just goes on.
    pub(super) fn on_key_taken_back(&mut self, key: HotkeyId) {
        let index = key as usize;
        let Some(pressed_at) = self.keys.last_down[index] else { return };
        if let Some(job) = self.jobs.iter_mut().find(|job| job.stop_asked.is_some_and(|(by, _)| by == key)) {
            job.stop_asked = None;
            job.locked = true;
        }
        match self.keys.began[index].take() {
            Some(id) => {
                self.drop_errand(id);
                self.drop_slip(id);
            }
            None => self.drop_notes_since(pressed_at),
        }
    }

    fn drop_slip(&mut self, id: JobId) {
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else { return };
        let is_early = match job.stage {
            Stage::Reading | Stage::Arming | Stage::Listening | Stage::Stopping => true,
            // Ended by the same shortcut (Ctrl+Esc), or there is no microphone.
            Stage::Closed(End::Cancelled | End::Failed) => true,
            _ => false,
        };
        let has_speech = job.voiced_secs >= REAL_SPEECH_SECS || job.has_text();
        if !is_early || has_speech {
            return;
        }
        if job.is_open() && job.stage != Stage::Reading {
            self.out.extend([Effect::AbortCapture { id }, Effect::EngineCancel { id }]);
        }
        if job.stage != Stage::Reading {
            self.out.push(Effect::Discard { id });
        }
        self.forget(id);
        self.drop_cards_of(id);
    }

    /// Tap or hold is decided by the times of the key events alone, so a slow microphone cannot turn one into the other.
    pub(super) fn on_key_up(&mut self, key: HotkeyId, at: Now) {
        self.keys.release(key);
        let asked = self.recording().and_then(|job| Some((job.id, job.stop_asked?)));
        if let Some((id, (_, asked_at))) = asked.filter(|(_, (by, _))| *by == key) {
            self.stop(id, asked_at);
            return;
        }
        let Some(kind) = kind_of(key, &self.settings) else { return };
        let Some(job) = self.jobs.iter_mut().find(|job| job.is_recording() && !job.locked) else { return };
        if job.is_edit() != (kind == JobKind::EditSelection) {
            return;
        }
        if at.saturating_sub(job.pressed_at) <= TAP {
            job.locked = true;
        } else {
            let id = job.id;
            self.stop(id, at);
        }
    }

    /// A click on the pill: hands-free start, or stop.
    pub(super) fn toggle(&mut self) {
        match self.recording().map(|job| job.id) {
            Some(id) => self.stop(id, self.now),
            None => self.start(JobKind::Dictate(self.settings.mode), self.now, true),
        }
    }

    fn start(&mut self, kind: JobKind, at: Now, locked: bool) {
        if self.key_missing {
            self.show_card(Card::problem(None, PillMessage::Fail(FailReason::NoApiKey), false, None));
            self.play(Sound::Error);
            return;
        }
        let id = self.new_id();
        let mut job = Job::new(id, kind, Arc::new(self.settings.clone()), self.now);
        job.pressed_at = at;
        job.locked = locked;
        self.out.extend([
            Effect::ReadContext { id, selection: kind == JobKind::EditSelection },
            Effect::PrepareInsert { id },
        ]);
        if kind == JobKind::EditSelection {
            job.stage = Stage::Reading;
            job.until = self.now + READING;
        }
        self.jobs.push(job);
        if kind != JobKind::EditSelection {
            self.open_microphone(id);
        }
    }

    /// The engine is told first, so that no frame can reach it before it knows the dictation.
    fn open_microphone(&mut self, id: JobId) {
        self.free_microphone();
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        job.stage = Stage::Arming;
        job.until = self.now + ARMING;
        let (kind, source_text, target) = (job.kind, job.source.clone(), job.target_for_engine());
        self.out.push(Effect::EngineBegin { id, kind, source_text, target });
        self.out.push(Effect::StartCapture { id });
        self.save(SaveRow { id, kind: Some(kind), status: Some(RowStatus::Pending), ..SaveRow::default() });
    }

    /// The next dictation started while the tail of the last one was still being recorded: end that one now, so both
    /// are whole and only one recording runs.
    fn free_microphone(&mut self) {
        for job in self.jobs.iter().filter(|job| job.stage == Stage::Stopping) {
            self.out.push(Effect::StopCapture { id: job.id, tail: Duration::ZERO });
        }
    }

    pub(super) fn on_context(&mut self, id: JobId, target: Target, field: Field) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else {
            self.on_place(id, target, field);
            return;
        };
        if matches!(job.stage, Stage::Inserting | Stage::Closed(_)) {
            return;
        }
        let known = (job.kind, job.target_for_engine());
        job.see(target, field);
        // This look can be older than what was typed since it was asked for.
        if let Some(last) = self.last_typed.as_ref().filter(|last| last.is_since(job.looked_at)) {
            last.push_caret(job);
        }
        if job.stage == Stage::Reading {
            self.edit_or_explain(id);
            return;
        }
        // A rule for this app may ask for another mode. It counts as long as the user is still talking.
        if job.mode().is_some() && matches!(job.stage, Stage::Arming | Stage::Listening | Stage::Stopping) {
            job.kind = JobKind::Dictate(job.rule().and_then(|rule| rule.mode).unwrap_or(job.settings.mode));
        }
        let news = (job.kind, job.target_for_engine());
        if news != known && job.stage != Stage::Ready {
            let (kind, target) = news;
            self.out.push(Effect::EngineContext { id, kind, target });
        }
    }

    /// A voice edit goes on only with a selection to work on.
    fn edit_or_explain(&mut self, id: JobId) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        let selection = job.field.selection.clone().filter(|text| !text.trim().is_empty());
        if selection.is_some() {
            job.source = selection;
            self.open_microphone(id);
            return;
        }
        let message = match super::typing::hold_reason(job) {
            Some(reason @ (HoldReason::Elevated | HoldReason::Password)) => PillMessage::Hold(reason),
            _ => PillMessage::NoSelection,
        };
        self.forget(id);
        self.show_card(Card::problem(None, message, false, None));
        self.play(Sound::Error);
    }

    pub(super) fn on_capture_started(&mut self, id: JobId, mic: String) {
        let now = self.now;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        match job.stage {
            Stage::Arming => {
                job.mic = mic;
                job.stage = Stage::Listening;
                job.listening_since = Some(now);
                job.last_level_at = now;
                job.until = now + job.recording_limit();
                self.play(Sound::Start);
            }
            Stage::Listening | Stage::Stopping => {
                job.mic = mic;
                job.listening_since.get_or_insert(now);
            }
            _ => {}
        }
    }

    pub(super) fn on_level(&mut self, id: JobId, level: f32, voiced: bool) {
        let now = self.now;
        if self.jobs.iter().any(|job| job.id == id && job.stage == Stage::Arming) {
            // Sound is arriving, so the microphone did start; only the message about it got lost.
            self.on_capture_started(id, String::new());
        }
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        if !matches!(job.stage, Stage::Listening | Stage::Stopping) {
            return;
        }
        if voiced {
            job.voiced_secs += now.saturating_sub(job.last_level_at).min(LEVEL_GAP).as_secs_f32();
            job.last_voice_at = Some(now);
        }
        job.mic_alive |= level > 0.0;
        job.last_level_at = now;
    }

    /// The user is done. `at` is when they said so.
    pub(super) fn stop(&mut self, id: JobId, at: Now) {
        let now = self.now;
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else { return };
        // The voice detector looks past the gaps between syllables, so its first quiet level already means a real pause.
        let quiet = job.last_voice_at.is_some_and(|voice| voice < job.last_level_at);
        // The tail is counted from the moment the user was done, not from when we were sure of it.
        let tail = if quiet { SHORT_TAIL } else { TAIL }.saturating_sub(now.saturating_sub(at));
        self.stop_with_tail(id, at, tail);
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
            job.looked_at = now;
            self.out.push(Effect::ReadContext { id, selection: false });
        }
    }

    fn stop_with_tail(&mut self, id: JobId, at: Now, tail: Duration) {
        let now = self.now;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        if job.stage == Stage::Reading {
            // The key was let go before there was anything to edit, and nothing was recorded.
            self.forget(id);
            self.show_card(Card::cancelled(id, false));
            return;
        }
        // A microphone that has not opened yet still gets its time: the stop is queued behind the start.
        let patience = if job.stage == Stage::Arming { ARMING } else { HAND_OVER };
        job.stage = Stage::Stopping;
        job.stop_asked = None;
        job.until = now + tail + patience;
        job.released_at = Some(at);
        job.busy_since = now;
        self.out.push(Effect::StopCapture { id, tail });
    }

    /// The PC locks or sleeps, or the microphone is gone: keep and use what was said (R21). The screen is not looked at
    /// again, because it may show the lock screen by now.
    pub(super) fn on_interrupted(&mut self) {
        if let Some(id) = self.recording().map(|job| job.id) {
            self.stop_with_tail(id, self.now, Duration::ZERO);
        }
    }

    pub(super) fn on_capture_failed(&mut self, id: JobId, reason: FailReason) {
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else { return };
        match job.stage {
            Stage::Arming | Stage::Stopping if !job.has_audio() => {
                self.out.push(Effect::EngineCancel { id });
                self.fail(id, reason);
            }
            // It broke half-way. What was said until then is on disk and with the engine.
            Stage::Listening | Stage::Stopping => self.finish_recording(id, None),
            _ => {}
        }
    }

    pub(super) fn on_capture_ended(&mut self, id: JobId, voiced_secs: f32, total_secs: f32, peak: f32) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        if !matches!(job.stage, Stage::Arming | Stage::Listening | Stage::Stopping) {
            return;
        }
        // `max` also turns a NaN into zero.
        job.voiced_secs = voiced_secs.max(0.0);
        job.total_secs = total_secs.max(0.0);
        if job.total_secs > 0.0 {
            job.listening_since.get_or_insert(self.now);
        }
        if job.has_audio() {
            self.finish_recording(id, Some(peak));
        } else {
            let mic = job.mic.clone();
            self.out.push(Effect::EngineCancel { id });
            self.fail(id, FailReason::MicUnavailable(mic));
        }
    }

    /// The recording is over and safe on disk. `peak` is None when nobody measured it.
    fn finish_recording(&mut self, id: JobId, peak: Option<f32>) {
        let now = self.now;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        job.estimate_length(now);
        if job.stage != Stage::Stopping {
            job.released_at = Some(now);
        }
        job.busy_since = now;
        let voiced_secs = job.voiced_secs;
        let silent = peak.is_some_and(|peak| nothing_heard(voiced_secs, peak)) && job.interim.trim().is_empty();
        let early = job.early.clone();
        job.start_working(now, false);
        match early {
            _ if silent => {
                self.out.push(Effect::EngineCancel { id });
                self.nothing_said(id, peak == Some(0.0));
                return;
            }
            Some(reason @ (FailReason::NoApiKey | FailReason::BadApiKey)) => {
                self.fail(id, reason);
                return;
            }
            // The engine gave up while the user was talking. The clip is whole now, so it gets a second chance.
            Some(_) => self.ask_again(id),
            None => self.out.push(Effect::EngineFinish { id, voiced_secs }),
        }
        self.play(Sound::Stop);
    }

    pub(super) fn on_recording_deadline(&mut self, id: JobId) {
        let now = self.now;
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else { return };
        if let Some((_, at)) = job.stop_asked.filter(|(_, at)| *at + STOP_SURE <= now) {
            self.stop(id, at);
            return;
        }
        match job.stage {
            Stage::Reading => self.edit_or_explain(id),
            Stage::Listening if job.until <= now => self.stop(id, now),
            Stage::Listening => self.stop_with_tail(id, now, Duration::ZERO),
            _ if job.has_audio() => {
                self.out.push(Effect::AbortCapture { id });
                self.finish_recording(id, None);
            }
            _ => {
                let mic = job.mic.clone();
                self.out.extend([Effect::AbortCapture { id }, Effect::EngineCancel { id }]);
                self.fail(id, FailReason::MicUnavailable(mic));
            }
        }
    }

    /// Esc is only ours while recording. One that arrives later was meant for the app in front (R17).
    pub(super) fn on_esc(&mut self) {
        if let Some(id) = self.recording().map(|job| job.id) {
            self.cancel_job(id);
        }
    }

    /// The X on the pill. Nothing is thrown away: the audio stays and "Restore" brings it back (R17).
    pub(super) fn cancel(&mut self) {
        let recording = self.recording().map(|job| job.id);
        let busy = self
            .jobs
            .iter()
            .filter(|job| job.is_foreground() && matches!(job.stage, Stage::Stopping | Stage::Working | Stage::Ready));
        let Some(id) = recording.or_else(|| busy.max_by_key(|job| job.busy_since).map(|job| job.id)) else { return };
        self.cancel_job(id);
    }

    fn cancel_job(&mut self, id: JobId) {
        let now = self.now;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        let stage = std::mem::replace(&mut job.stage, Stage::Closed(End::Cancelled));
        job.estimate_length(now);
        let can_restore = job.has_audio() || job.words.is_some();
        let audio_secs = Some(job.total_secs);
        let target = job.target.clone();
        if stage == Stage::Reading {
            self.forget(id);
            self.show_card(Card::cancelled(id, false));
            return;
        }
        if matches!(stage, Stage::Arming | Stage::Listening | Stage::Stopping) {
            self.out.push(Effect::AbortCapture { id });
        }
        if stage != Stage::Ready {
            self.out.push(Effect::EngineCancel { id });
        }
        self.save(SaveRow { id, status: Some(RowStatus::Cancelled), audio_secs, target, ..SaveRow::default() });
        self.show_card(Card::cancelled(id, can_restore));
    }
}
