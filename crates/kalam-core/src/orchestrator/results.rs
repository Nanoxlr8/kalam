//! What the engine answers, and what happens when it does not.
use super::job::*;
use super::pill::Card;
use super::*;
use crate::text::{check_output, finish_text, Verdict};
use std::sync::Arc;

/// A streaming answer earns this much more time with every new word.
const STILL_TALKING: Duration = Duration::from_secs(3);
/// The network came back this soon: the user is still waiting at the same place, so the text is typed there.
const STILL_THERE: Duration = Duration::from_secs(30);
/// A rate limit that is over this soon is waited out, a few times. A used-up day is not.
const SHORT_LIMIT_SECS: u32 = 120;
const MAX_WAITS: u32 = 3;

impl Orchestrator {
    pub(super) fn on_interim(&mut self, id: JobId, text: String) {
        let now = self.now;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        match job.stage {
            Stage::Arming | Stage::Listening | Stage::Stopping => job.interim = text,
            Stage::Working => {
                job.interim = text;
                job.extend(now, STILL_TALKING);
            }
            _ => {}
        }
    }

    pub(super) fn on_engine_status(&mut self, id: JobId, backup: bool) {
        let now = self.now;
        let working = self.jobs.iter_mut().find(|job| job.id == id && job.stage == Stage::Working);
        if let Some(job) = working.filter(|job| backup && !job.backup) {
            job.backup = true;
            job.extend(now, job.patience(true));
        }
    }

    pub(super) fn on_transcribed(&mut self, id: JobId, result: Transcript) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        match job.stage {
            Stage::Working => self.judge(id, result),
            Stage::Arming | Stage::Listening | Stage::Stopping => {
                // The engine closed the job although the user is still talking: only part of it can be in here.
                job.spare = Some(words_of(job, &result).text).filter(|text| !text.is_empty()).or(job.spare.take());
                job.early = Some(FailReason::Rejected("it answered before the end".into()));
            }
            Stage::Closed(End::Failed | End::Empty | End::Cancelled | End::Parked) if job.words.is_none() => {
                self.accept_late(id, result);
            }
            // Typed, about to be typed, or a repeated message.
            _ => {}
        }
    }

    pub(super) fn on_transcribe_failed(&mut self, id: JobId, reason: FailReason) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        match job.stage {
            Stage::Working => self.give_up(id, reason),
            Stage::Arming | Stage::Listening | Stage::Stopping => job.early = Some(reason),
            _ => {}
        }
    }

    /// Looks at an answer before anyone sees it (R36).
    fn judge(&mut self, id: JobId, result: Transcript) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        let words = words_of(job, &result);
        let doubt = if !words.text.is_empty() {
            match check_output(
                &result.text,
                literal_of(job, &result),
                job.voiced_secs,
                job.kind,
                &job.settings.vocabulary,
            ) {
                Verdict::Good => None,
                Verdict::Suspicious(why) => Some(why),
            }
        } else if job.interim.trim().is_empty() && job.voiced_secs <= 0.0 {
            self.nothing_said(id, false);
            return;
        } else {
            Some("no words came back".to_string())
        };
        // Two answers with the same words: strange, but that is what was said.
        let confirmed = job.doubt.is_some() && job.spare.as_ref().is_some_and(|first| same_words(first, &words.text));
        let Some(why) = doubt.filter(|_| !confirmed) else {
            self.accept(id, words, result);
            return;
        };
        if !words.text.is_empty() {
            job.spare = Some(words.text);
        }
        if job.doubt.is_none() && !job.is_edit() && job.has_audio() {
            job.doubt = Some(why);
            self.ask_again(id);
        } else {
            self.fail(id, FailReason::Rejected(why));
        }
    }

    fn accept(&mut self, id: JobId, words: Words, result: Transcript) {
        self.store(id, words, result, true);
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        match job.delivery {
            Delivery::Insert => {
                job.stage = Stage::Ready;
                // An engine works again, so whatever is waiting for one can go too.
                self.resend = true;
            }
            Delivery::Offer => self.hold(id, HoldReason::UserMovedOn),
            Delivery::RowOnly => job.stage = Stage::Closed(End::Done),
        }
    }

    /// An answer nobody was waiting for any more. The words are kept; typing them now would come as a surprise.
    fn accept_late(&mut self, id: JobId, result: Transcript) {
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else { return };
        let words = words_of(job, &result);
        if words.text.is_empty() {
            return;
        }
        let was_cancelled = job.stage == Stage::Closed(End::Cancelled);
        let is_foreground = job.is_foreground();
        self.store(id, words, result, !was_cancelled);
        if !was_cancelled && is_foreground {
            self.hold(id, HoldReason::UserMovedOn);
        } else if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id && !was_cancelled) {
            job.stage = Stage::Closed(End::Done);
        }
    }

    /// Puts a text into its history row before anything else can go wrong with it.
    fn store(&mut self, id: JobId, words: Words, result: Transcript, finished: bool) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        job.words = Some(words.clone());
        let row = SaveRow {
            id,
            kind: Some(job.kind),
            status: finished.then_some(RowStatus::Ok),
            text: Some(words.text.clone()),
            transcript: Some(result),
            target: job.target.clone(),
            audio_secs: Some(job.total_secs).filter(|secs| *secs > 0.0),
            ..SaveRow::default()
        };
        if finished {
            self.remember(id, words);
        }
        self.save(row);
    }

    /// For "paste last": what the user said last, or what they just asked to have again.
    fn remember(&mut self, id: JobId, words: Words) {
        let on_request = |job: &Job| job.is_foreground() && job.released_at.is_none();
        if id >= self.last_words_from || self.jobs.iter().any(|job| job.id == id && on_request(job)) {
            self.last_words_from = id.max(self.last_words_from);
            self.last_words = words;
        }
    }

    fn give_up(&mut self, id: JobId, reason: FailReason) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        if let Some(why) = job.doubt.clone() {
            // The second opinion did not come. The first answer is still there for the user to judge.
            self.fail(id, FailReason::Rejected(why));
            return;
        }
        match reason {
            FailReason::NoSpeech if job.voiced_secs <= 0.0 && job.interim.trim().is_empty() => {
                self.nothing_said(id, false)
            }
            FailReason::NoSpeech => self.fail(id, FailReason::Rejected("no words came back".into())),
            FailReason::Offline | FailReason::RateLimited(_) => self.park(id, reason),
            other => self.fail(id, other),
        }
    }

    pub(super) fn on_working_deadline(&mut self, id: JobId) {
        self.out.push(Effect::EngineCancel { id });
        self.give_up(id, FailReason::Timeout);
    }

    /// Nobody spoke. The audio stays anyway, with a way to send it (R37).
    pub(super) fn nothing_said(&mut self, id: JobId, dead_microphone: bool) {
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else { return };
        if dead_microphone {
            let reason = FailReason::MicSilent(job.mic.clone());
            self.end_without_text(id, End::Failed, RowStatus::Failed, reason.clone(), PillMessage::Fail(reason));
        } else {
            let reason = FailReason::NoSpeech;
            self.end_without_text(id, End::Empty, RowStatus::Empty, reason.clone(), PillMessage::Fail(reason));
        }
    }

    pub(super) fn fail(&mut self, id: JobId, reason: FailReason) {
        self.end_without_text(id, End::Failed, RowStatus::Failed, reason.clone(), PillMessage::Fail(reason));
    }

    /// The engines cannot be reached now. The audio waits and goes out by itself later (R48).
    fn park(&mut self, id: JobId, reason: FailReason) {
        let message = match reason {
            FailReason::Offline => PillMessage::SavedOffline,
            _ => PillMessage::Fail(reason.clone()),
        };
        self.resend = false;
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
            job.parked_at.get_or_insert(self.now);
            if let FailReason::RateLimited(secs @ 1..=SHORT_LIMIT_SECS) = reason {
                if job.waits < MAX_WAITS {
                    job.waits += 1;
                    self.resend_at = Some(self.now + Duration::from_secs(u64::from(secs)));
                }
            }
        }
        self.end_without_text(id, End::Parked, RowStatus::Pending, reason, message);
    }

    fn end_without_text(&mut self, id: JobId, end: End, status: RowStatus, reason: FailReason, message: PillMessage) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        job.stage = Stage::Closed(end);
        if job.spare.is_none() && !job.is_edit() {
            // The live words are better than nothing.
            let live = finish_text(&job.interim, &job.settings, JobKind::Dictate(Mode::Exact));
            job.spare = Some(live).filter(|text| !text.trim().is_empty());
        }
        let row = SaveRow {
            id,
            kind: Some(job.kind),
            // Asking again for a row that already has its text cannot make it worse.
            status: Some(if job.words.is_some() { RowStatus::Ok } else { status }),
            text: job.spare.clone().filter(|_| job.words.is_none()),
            error: Some(reason),
            target: job.target.clone(),
            audio_secs: Some(job.total_secs).filter(|secs| *secs > 0.0),
            ..SaveRow::default()
        };
        let card = Card::problem(Some(id), message, job.has_audio(), job.spare.clone());
        let is_foreground = job.is_foreground();
        self.save(row);
        if is_foreground {
            self.show_card(card);
            self.play(Sound::Error);
        }
    }

    // --- sending audio from disk

    /// Sends the whole clip again. After a wrong-looking answer it is asked for word for word.
    pub(super) fn ask_again(&mut self, id: JobId) {
        let now = self.now;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        let exact = job.doubt.is_some() && !job.is_edit();
        job.early = None;
        job.backup = exact;
        job.start_working(now, true);
        self.out.push(Effect::EngineRetry {
            id,
            kind: if exact { JobKind::Dictate(Mode::Exact) } else { job.kind },
            source_text: job.source.clone(),
            target: job.target_for_engine(),
        });
    }

    fn reopen(&mut self, id: JobId, delivery: Delivery) {
        let now = self.now;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        job.delivery = delivery;
        job.busy_since = now;
        job.released_at = None;
        self.drop_cards_of(id);
        if delivery != Delivery::RowOnly {
            // The others already are, or still say why they had to wait.
            self.mark_pending(id);
        }
        self.ask_again(id);
    }

    fn mark_pending(&mut self, id: JobId) {
        self.save(SaveRow { id, status: Some(RowStatus::Pending), ..SaveRow::default() });
    }

    /// Retry on the pill.
    pub(super) fn retry(&mut self) {
        let Some(id) = self.take_card_with(PillButton::Retry).and_then(|card| card.job) else { return };
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
            (job.parked_at, job.waits) = (None, 0);
        }
        self.reopen(id, Delivery::Insert);
    }

    /// Takes back an Esc.
    pub(super) fn restore(&mut self) {
        let Some(id) = self.take_card_with(PillButton::Restore).and_then(|card| card.job) else { return };
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        if let Some(words) = job.words.clone() {
            job.stage = Stage::Ready;
            job.busy_since = self.now;
            self.remember(id, words);
            self.save(SaveRow { id, status: Some(RowStatus::Ok), ..SaveRow::default() });
        } else {
            self.reopen(id, Delivery::Insert);
        }
    }

    /// Retry on the history page, or a row left over from a crash or an earlier offline spell.
    pub(super) fn retry_row(&mut self, id: JobId, kind: JobKind) {
        if !self.jobs.iter().any(|job| job.id == id) {
            // The selected text of an old voice edit is gone; the spoken words can still be had.
            let kind = if kind == JobKind::EditSelection { JobKind::Dictate(Mode::Exact) } else { kind };
            let mut job = Job::new(id, kind, Arc::new(self.settings.clone()), self.now);
            job.stage = Stage::Closed(End::Parked);
            job.listening_since = Some(self.now);
            job.voiced_secs = -1.0;
            self.next_id = self.next_id.max(id.saturating_add(1));
            self.jobs.push(job);
        }
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        if job.is_open() || !job.has_audio() {
            return;
        }
        job.stage = Stage::Closed(End::Parked);
        (job.delivery, job.waits) = (Delivery::RowOnly, 0);
        self.drop_cards_of(id);
        // At once, even if it has to queue: the page shows that something happens.
        self.mark_pending(id);
        self.resend = true;
    }

    /// Sends what is parked, one clip at a time and oldest first, so a returning network is not flooded.
    pub(super) fn send_parked(&mut self) {
        let one_is_out = self.jobs.iter().any(|job| job.stage == Stage::Working && job.released_at.is_none());
        if !self.resend || one_is_out {
            return;
        }
        let parked = self.jobs.iter().filter(|job| job.stage == Stage::Closed(End::Parked));
        let Some(job) = parked.min_by_key(|job| job.id) else {
            self.resend = false;
            return;
        };
        let (id, delivery) = (job.id, self.delivery_after_wait(job));
        self.reopen(id, delivery);
    }

    /// After a short hiccup everything is typed as if nothing had happened. Later, only the newest text is offered; the
    /// others go to the history, because nobody wants yesterday's words typed into today's window.
    fn delivery_after_wait(&self, job: &Job) -> Delivery {
        if job.delivery == Delivery::RowOnly {
            return Delivery::RowOnly;
        }
        let mut newer = self.jobs.iter().filter(|other| other.id > job.id && other.has_audio());
        let just_now = job.parked_at.is_some_and(|at| self.now.saturating_sub(at) <= STILL_THERE);
        if just_now && newer.clone().all(|other| other.is_open() || other.stage == Stage::Closed(End::Parked)) {
            Delivery::Insert
        } else if newer.next().is_none() {
            Delivery::Offer
        } else {
            Delivery::RowOnly
        }
    }
}

/// The literal words to compare an answer with: the engine's own, or the last live guess.
fn literal_of<'a>(job: &'a Job, result: &'a Transcript) -> Option<&'a str> {
    result.literal.as_deref().or(Some(job.interim.as_str())).filter(|text| !text.trim().is_empty())
}

/// The final wording, and the one "Undo cleanup" swaps to: the literal words, or the text a voice edit replaced.
fn words_of(job: &Job, result: &Transcript) -> Words {
    let text = finish_text(&result.text, &job.settings, job.kind);
    if is_blank(&text) {
        return Words::default();
    }
    let other = match job.kind {
        JobKind::EditSelection => job.source.clone(),
        JobKind::Dictate(_) => {
            result.literal.as_deref().map(|literal| finish_text(literal, &job.settings, JobKind::Dictate(Mode::Exact)))
        }
    };
    let other = other.filter(|other| !is_blank(other) && *other != text);
    Words { text, other }
}

fn same_words(a: &str, b: &str) -> bool {
    let letters =
        |text: &str| text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let a = letters(a);
    !a.is_empty() && a == letters(b)
}

/// A lone line break is not blank: that is what "سطر جديد" becomes.
fn is_blank(text: &str) -> bool {
    text.trim_matches([' ', '\t']).is_empty()
}
