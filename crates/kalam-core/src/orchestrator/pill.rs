//! What the pill shows. Messages are cards on a stack: the newest one is on top, and one that still needs an answer comes
//! back when whatever covered it is gone. A card's time only runs while it is visible, so no failure passes unseen.
use super::job::{Job, Stage, MIC_SILENT};
use super::typing::hold_reason;
use super::*;

const DONE: Duration = Duration::from_millis(1600);
const PROBLEM: Duration = Duration::from_secs(6);
const HELD: Duration = Duration::from_secs(60);
/// A covered card with less than this left is not worth bringing back.
const TOO_SHORT: Duration = Duration::from_millis(1000);
/// More waiting messages than anyone will read; their texts are all in the history.
const MAX_CARDS: usize = 8;
/// Live words the pill has room for.
const PREVIEW_CHARS: usize = 160;

#[derive(Clone, Debug)]
pub(super) struct Card {
    /// The dictation it is about, and where the buttons look for audio.
    pub job: Option<JobId>,
    pub phase: PillPhase,
    pub message: PillMessage,
    /// The text that Copy and "insert here" use.
    pub words: Words,
    pub buttons: Vec<PillButton>,
    at: Now,
    left: Duration,
    visible_since: Option<Now>,
}

impl Card {
    fn new(
        job: Option<JobId>,
        phase: PillPhase,
        message: PillMessage,
        buttons: Vec<PillButton>,
        left: Duration,
    ) -> Self {
        Card { job, phase, message, words: Words::default(), buttons, at: Now::ZERO, left, visible_since: None }
    }

    pub fn done(job: Option<JobId>, message: PillMessage, can_undo: bool) -> Self {
        let mut buttons = vec![PillButton::Main];
        if can_undo {
            buttons.push(PillButton::UndoCleanup);
        }
        Card::new(job, PillPhase::Done, message, buttons, DONE)
    }

    /// The text is safe but was not typed.
    pub fn held(job: Option<JobId>, reason: HoldReason, words: Words) -> Self {
        let buttons = vec![PillButton::InsertHere, PillButton::Copy, PillButton::Dismiss];
        Card { words, ..Card::new(job, PillPhase::Held, PillMessage::Hold(reason), buttons, HELD) }
    }

    pub fn cancelled(job: JobId, can_restore: bool) -> Self {
        if can_restore {
            let buttons = vec![PillButton::Restore, PillButton::Dismiss];
            return Card::new(Some(job), PillPhase::Notice, PillMessage::Cancelled, buttons, PROBLEM);
        }
        Card::new(Some(job), PillPhase::Notice, PillMessage::Cancelled, vec![PillButton::Dismiss], DONE)
    }

    pub fn problem(job: Option<JobId>, message: PillMessage, can_retry: bool, spare: Option<String>) -> Self {
        let mut buttons = vec![];
        if can_retry {
            buttons.push(PillButton::Retry);
        }
        if spare.is_some() {
            buttons.extend([PillButton::InsertHere, PillButton::Copy]);
        }
        if needs_settings(&message) {
            buttons.push(PillButton::OpenWindow);
        }
        buttons.push(PillButton::Dismiss);
        let gentle = matches!(
            message,
            PillMessage::Fail(FailReason::NoSpeech)
                | PillMessage::SavedOffline
                | PillMessage::NoSelection
                | PillMessage::NothingYet
        );
        let phase = if gentle { PillPhase::Notice } else { PillPhase::Error };
        let words = Words { text: spare.unwrap_or_default(), other: None };
        Card { words, ..Card::new(job, phase, message, buttons, PROBLEM) }
    }

    /// Wants an answer from the user, so it is not lost when something newer covers it.
    fn comes_back(&self) -> bool {
        self.buttons.iter().any(|b| !matches!(b, PillButton::Main | PillButton::UndoCleanup | PillButton::Dismiss))
    }

    fn ends_at(&self) -> Option<Now> {
        self.visible_since.map(|since| since + self.left)
    }
}

pub(super) fn needs_settings(message: &PillMessage) -> bool {
    use FailReason::{BadApiKey, MicBlocked, MicBusy, MicSilent, MicUnavailable, NoApiKey};
    matches!(
        message,
        PillMessage::Fail(NoApiKey | BadApiKey | MicBlocked | MicBusy(_) | MicUnavailable(_) | MicSilent(_))
    )
}

/// What the pill is about right now.
enum Subject {
    Job(usize),
    Card,
    Nothing,
}

impl Orchestrator {
    /// Puts a message on top. An older message about the same dictation is out of date.
    pub(super) fn show_card(&mut self, mut card: Card) {
        card.at = self.now;
        self.cards.retain(|old| old.job.is_none() || old.job != card.job);
        if self.cards.len() == MAX_CARDS {
            self.cards.remove(0);
        }
        self.cards.push(card);
    }

    /// Messages about no dictation in particular, such as "there is no API key".
    pub(super) fn drop_notes_since(&mut self, time: Now) {
        self.cards.retain(|card| card.job.is_some() || card.at < time);
    }

    pub(super) fn drop_cards_of(&mut self, job: JobId) {
        self.cards.retain(|card| card.job != Some(job));
    }

    /// The card a click on `button` means: the one on top, or else the newest that has such a button.
    pub(super) fn take_card_with(&mut self, button: PillButton) -> Option<Card> {
        let at = self.cards.iter().rposition(|card| card.buttons.contains(&button))?;
        Some(self.cards.remove(at))
    }

    pub(super) fn card_deadline(&self) -> Option<Now> {
        self.cards.iter().filter_map(Card::ends_at).min()
    }

    /// Emits everything that follows from the state: the pill, the Esc grab and the clock. Only what changed.
    pub(super) fn show(&mut self) {
        let subject = self.settle_cards();
        let model = self.model(subject);
        if self.shown.as_ref() != Some(&model) {
            self.shown = Some(model.clone());
            self.out.push(Effect::Pill(Box::new(model)));
        }
        let grab = self.recording().is_some();
        if grab != self.esc_grabbed {
            self.esc_grabbed = grab;
            self.out.push(Effect::GrabEsc(grab));
        }
        let ticking = self.next_deadline().is_some();
        if ticking != self.ticking {
            self.ticking = ticking;
            self.out.push(Effect::Ticking(ticking));
        }
    }

    /// Decides what is visible, and starts, stops and expires the cards accordingly.
    fn settle_cards(&mut self) -> Subject {
        let now = self.now;
        self.cards.retain(|card| card.ends_at().is_none_or(|end| end > now));
        let subject = self.subject();
        let top = self.cards.len().checked_sub(1).filter(|_| matches!(subject, Subject::Card));
        let mut index = 0;
        self.cards.retain_mut(|card| {
            let visible = top == Some(index);
            index += 1;
            if visible {
                card.visible_since.get_or_insert(now);
                return true;
            }
            if let Some(since) = card.visible_since.take() {
                card.left = card.left.saturating_sub(now.saturating_sub(since));
            }
            card.comes_back() && card.left >= TOO_SHORT
        });
        subject
    }

    fn subject(&self) -> Subject {
        if let Some(index) = self.jobs.iter().position(Job::is_recording) {
            return Subject::Job(index);
        }
        let busy = self.newest_busy();
        let busy_since = busy.map(|index| self.jobs[index].busy_since);
        match (self.cards.last(), busy) {
            (Some(card), _) if busy_since.is_none_or(|since| card.at >= since) => Subject::Card,
            (_, Some(index)) => Subject::Job(index),
            _ => Subject::Nothing,
        }
    }

    fn newest_busy(&self) -> Option<usize> {
        let busy = self.jobs.iter().enumerate().filter(|(_, job)| job.is_open() && job.is_foreground());
        busy.max_by_key(|(_, job)| (job.busy_since, job.id)).map(|(index, _)| index)
    }

    fn model(&self, subject: Subject) -> PillModel {
        let mut model = match subject {
            Subject::Job(index) => self.job_model(&self.jobs[index]),
            Subject::Card => self.cards.last().map(|card| self.card_model(card)).unwrap_or_default(),
            Subject::Nothing => self.idle_model(),
        };
        let open = self.jobs.iter().filter(|job| job.is_open()).count() as u32;
        model.queued = open - u32::from(matches!(subject, Subject::Job(_)));
        model.visible = self.settings.pill == PillMode::Always || model.phase != PillPhase::Idle;
        model
    }

    fn idle_model(&self) -> PillModel {
        let mut buttons = vec![PillButton::Main, PillButton::NextMode, PillButton::OpenWindow];
        if self.can_undo() {
            buttons.push(PillButton::UndoCleanup);
        }
        PillModel { mode: self.settings.mode, buttons, ..PillModel::default() }
    }

    fn card_model(&self, card: &Card) -> PillModel {
        let job = card.job.and_then(|id| self.jobs.iter().find(|job| job.id == id));
        PillModel {
            phase: card.phase,
            mode: job.and_then(Job::mode).unwrap_or(self.settings.mode),
            editing: job.is_some_and(Job::is_edit),
            target: job.map(label).unwrap_or_default(),
            preview: card.words.text.clone(),
            message: card.message.clone(),
            buttons: card.buttons.clone(),
            ..PillModel::default()
        }
    }

    fn job_model(&self, job: &Job) -> PillModel {
        PillModel {
            phase: job.phase(),
            mode: job.mode().unwrap_or(self.settings.mode),
            editing: job.is_edit(),
            locked: job.locked,
            target: label(job),
            preview: last_words(&job.interim),
            message: self.job_message(job),
            buttons: vec![PillButton::Main, PillButton::Cancel],
            since: job.listening_since.filter(|_| job.stage == Stage::Listening),
            ..PillModel::default()
        }
    }

    fn job_message(&self, job: &Job) -> PillMessage {
        if job.stage != Stage::Listening {
            return if job.backup { PillMessage::TryingBackup } else { PillMessage::None };
        }
        if let Some(left) = job.limit_warning(self.now) {
            return PillMessage::LimitSoon(left.as_millis().div_ceil(1000) as u32);
        }
        if let Some(reason) = &job.early {
            return PillMessage::Fail(reason.clone());
        }
        let listened = self.now.saturating_sub(job.listening_since.unwrap_or(self.now));
        if !job.mic_alive && listened >= MIC_SILENT {
            return PillMessage::Fail(FailReason::MicSilent(job.mic.clone()));
        }
        hold_reason(job).map_or(PillMessage::None, PillMessage::Hold)
    }
}

fn label(job: &Job) -> String {
    job.target.as_ref().map(|target| target.label.clone()).unwrap_or_default()
}

/// The end of the live text, starting at a whole word.
fn last_words(text: &str) -> String {
    let Some((cut, _)) = text.char_indices().rev().nth(PREVIEW_CHARS - 1).filter(|(cut, _)| *cut > 0) else {
        return text.to_string();
    };
    let tail = &text[cut..];
    let start = tail.find(char::is_whitespace).unwrap_or(0);
    tail[start..].trim_start().to_string()
}

#[cfg(test)]
mod tests {
    use super::last_words;

    #[test]
    fn preview_is_the_end_of_the_text_from_a_whole_word() {
        assert_eq!(last_words(""), "");
        assert_eq!(last_words("ابعت الـ invoice"), "ابعت الـ invoice");
        let long = "كلمة ".repeat(100) + "الـ meeting بكرة 😀";
        let tail = last_words(&long);
        assert!(
            tail.chars().count() <= 160 && tail.starts_with("كلمة") && tail.ends_with("الـ meeting بكرة 😀"),
            "{tail}"
        );
        assert_eq!(last_words(&"م".repeat(400)).chars().count(), 160, "one endless word is still cut");
    }
}
