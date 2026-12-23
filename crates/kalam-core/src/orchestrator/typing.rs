//! Getting the text into the app: in the order it was spoken, one at a time, and into the hands of the user when it
//! cannot be typed.
use super::job::{End, Job, Stage, Words, INSERTING, LOOKING};
use super::pill::Card;
use super::*;
use crate::text::{fit_to_caret, words as count_words};

/// Text around the caret is only needed for spacing and capitals.
const CONTEXT_CHARS: usize = 200;
/// Where an app hides its text, what Kalam typed there last stands in for it, but only this long: by then the user has
/// probably sent the message or typed something.
const STILL_THERE: Duration = Duration::from_secs(60);

/// One thing to be typed. `id` names the operation; for a dictation typed for the first time it is the dictation itself.
#[derive(Clone, Debug)]
pub(super) struct Typing {
    id: JobId,
    /// The history row that gets the outcome.
    row: Option<JobId>,
    words: Words,
    /// The words, shaped for this place.
    typed: String,
    /// Fit it to the text around the caret (a voice edit is taken as it is).
    shaped: bool,
    smart_spacing: bool,
    replaces: Replaces,
    method: InsertMethod,
    target: Target,
    field: Field,
    stage: TypingStage,
    until: Now,
    done_at: Now,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TypingStage {
    Waiting,
    /// Finding out where the caret is.
    Looking,
    Sent,
}

#[derive(Clone, Debug)]
enum Replaces {
    Nothing,
    Selection,
    /// What Kalam typed last ("Undo cleanup").
    Last(String),
}

/// Why this dictation must not be typed, as far as we know before trying.
pub(super) fn hold_reason(job: &Job) -> Option<HoldReason> {
    let target = job.target.as_ref()?;
    if job.selection_gone {
        return Some(HoldReason::TargetGone);
    }
    refusal(target, &job.field)
}

fn refusal(target: &Target, field: &Field) -> Option<HoldReason> {
    if target.elevated {
        return Some(HoldReason::Elevated);
    }
    if target.hwnd == 0 {
        return Some(HoldReason::NoTextField);
    }
    match field.state {
        FieldState::Password => Some(HoldReason::Password),
        FieldState::ReadOnly => Some(HoldReason::ReadOnly),
        FieldState::NotText => Some(HoldReason::NoTextField),
        FieldState::Unknown | FieldState::Editable => None,
    }
}

/// The user wants text on the clipboard only, or Kalam's own window is in front with no text box selected.
fn copy_only(job: &Job) -> bool {
    let own = job.target.as_ref().is_some_and(|t| t.kind == AppKind::Own) && job.field.state != FieldState::Editable;
    job.method() == InsertMethod::CopyOnly || own
}

impl Typing {
    /// What a message about it is about. Pasting the last text again belongs to no history row, only to itself.
    fn subject(&self) -> Option<JobId> {
        Some(self.row.unwrap_or(self.id))
    }

    /// A dictation typed for the first time, not one the user asked to have again.
    fn is_first(&self) -> bool {
        self.row == Some(self.id)
    }

    fn shape(&mut self, text: &str, last_insert: Option<&str>) {
        self.typed = if !self.shaped {
            text.to_string()
        } else if self.smart_spacing {
            fit_to_caret(text, &self.field, &self.target, last_insert)
        } else {
            let blind = Field { before: None, after: None, ..self.field.clone() };
            fit_to_caret(text, &blind, &self.target, None)
        };
    }

    pub(super) fn is_since(&self, time: Now) -> bool {
        self.done_at >= time
    }

    /// Adds what was typed to the text that `job` believes to be in front of the caret, if it is the same caret.
    pub(super) fn push_caret(&self, job: &mut Job) {
        let same = job.target.as_ref().is_some_and(|target| same_place(self, target, &job.field));
        let Some(before) = job.field.before.as_mut().filter(|before| same && !before.ends_with(&self.typed)) else {
            return;
        };
        if let Replaces::Last(old) = &self.replaces {
            let kept = before.strip_suffix(old.as_str()).unwrap_or(before).len();
            before.truncate(kept);
        }
        before.push_str(&self.typed);
        if let Some((cut, _)) = before.char_indices().rev().nth(CONTEXT_CHARS) {
            before.drain(..cut);
        }
        job.field.selection = None;
    }
}

impl Orchestrator {
    /// Starts the next thing to type if nothing is being typed. An older dictation goes first; one that fails or runs out
    /// of time closes itself, so it cannot hold up the newer ones for good (R27).
    pub(super) fn type_next(&mut self) {
        while self.typing.is_none() {
            if let Some(errand) = self.errands.pop_front() {
                self.look_or_send(errand);
            } else if let Some(id) = self.next_to_type() {
                self.deliver(id);
            } else {
                return;
            }
        }
    }

    fn next_to_type(&self) -> Option<JobId> {
        if self.modifier_is_held() {
            return None;
        }
        let queue = self.jobs.iter().filter(|job| job.is_open() && job.is_foreground());
        queue.min_by_key(|job| job.id).filter(|job| job.stage == Stage::Ready).map(|job| job.id)
    }

    /// Talking while holding a combination such as Ctrl+F8: whatever is typed now would arrive as shortcuts (R24).
    fn modifier_is_held(&self) -> bool {
        self.recording().is_some_and(|job| {
            let key = if job.is_edit() { &job.settings.hotkey_edit } else { &job.settings.hotkey };
            !job.locked && key.contains('+')
        })
    }

    fn deliver(&mut self, id: JobId) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else { return };
        let words = job.words.clone().unwrap_or_default();
        if copy_only(job) {
            job.stage = Stage::Closed(End::Done);
            self.out.push(Effect::CopyToClipboard { text: words.text });
            self.save_outcome(id, InsertOutcome::Held(HoldReason::CopyOnly), None);
            self.show_card(Card::done(Some(id), PillMessage::Copied, false));
            return;
        }
        if let Some(reason) = hold_reason(job) {
            self.hold(id, reason);
            return;
        }
        job.stage = Stage::Inserting;
        let mut typing = Typing {
            id,
            row: Some(id),
            words,
            typed: String::new(),
            shaped: !job.is_edit(),
            smart_spacing: job.settings.smart_spacing,
            replaces: if job.is_edit() { Replaces::Selection } else { Replaces::Nothing },
            method: job.method(),
            target: job.target.clone().unwrap_or_default(),
            field: job.field.clone(),
            stage: TypingStage::Waiting,
            until: Now::ZERO,
            done_at: Now::ZERO,
        };
        self.shape_here(&mut typing);
        self.send(typing);
    }

    fn shape_here(&self, typing: &mut Typing) {
        let recent = self.last_typed.as_ref().filter(|last| last.is_since(self.now.saturating_sub(STILL_THERE)));
        let last = recent.filter(|last| same_place(last, &typing.target, &typing.field));
        let text = typing.words.text.clone();
        typing.shape(&text, last.map(|last| last.typed.as_str()));
    }

    /// "Wherever the caret is now" needs a quick look first: spacing, no line breaks into a terminal, no passwords.
    fn look_or_send(&mut self, mut typing: Typing) {
        if typing.target.hwnd != 0 {
            self.send(typing);
            return;
        }
        (typing.stage, typing.until) = (TypingStage::Looking, self.now + LOOKING);
        self.out.push(Effect::ReadContext { id: typing.id, selection: false });
        self.typing = Some(typing);
    }

    /// The answer to that look.
    pub(super) fn on_place(&mut self, id: JobId, target: Target, field: Field) {
        let looking = |typing: &mut Typing| typing.id == id && typing.stage == TypingStage::Looking;
        let Some(mut typing) = self.typing.take_if(looking) else { return };
        let is_own = target.kind == AppKind::Own && field.state != FieldState::Editable;
        if let Some(reason) = refusal(&target, &field).or(is_own.then_some(HoldReason::NoTextField)) {
            self.not_typed(typing, reason);
            return;
        }
        (typing.target, typing.field) = (target, field);
        self.shape_here(&mut typing);
        self.send(typing);
    }

    fn send(&mut self, mut typing: Typing) {
        if typing.typed.is_empty() {
            // Only a line break was said, and this field takes none.
            self.not_typed(typing, HoldReason::NoTextField);
            return;
        }
        (typing.stage, typing.until) = (TypingStage::Sent, self.now + INSERTING);
        let Typing { id, typed: text, target, field, method, .. } = typing.clone();
        // Asked for by hand, so "copy only" does not count.
        let method = if method == InsertMethod::CopyOnly { InsertMethod::Auto } else { method };
        self.out.push(match &typing.replaces {
            Replaces::Last(old) => Effect::Replace { id, old: old.clone(), text, target, field, method },
            other => {
                let replace_selection = matches!(other, Replaces::Selection);
                Effect::Insert { id, text, target, field, method, replace_selection }
            }
        });
        self.typing = Some(typing);
    }

    pub(super) fn on_inserted(&mut self, id: JobId, outcome: InsertOutcome, took_ms: f32) {
        if let Some(typing) = self.typing.take_if(|typing| typing.id == id && typing.stage == TypingStage::Sent) {
            match outcome {
                InsertOutcome::Held(reason) => self.not_typed(typing, reason),
                done => self.typed(typing, done, took_ms),
            }
        } else if let Some(typing) = self.overdue.take_if(|typing| typing.id == id) {
            // It did arrive, only later than anyone would wait.
            if !matches!(outcome, InsertOutcome::Held(_)) {
                self.drop_second_copy(&typing);
                self.typed(typing, outcome, took_ms);
            }
        }
    }

    /// The user already clicked "insert here", and then the first try turned out to have worked.
    fn drop_second_copy(&mut self, first: &Typing) {
        let is_copy =
            |typing: &Typing| typing.row.is_some() && typing.row == first.row && typing.stage != TypingStage::Sent;
        self.errands.retain(|errand| !is_copy(errand));
        self.typing.take_if(|typing| is_copy(typing));
    }

    pub(super) fn typing_deadline(&self) -> Option<Now> {
        self.typing.as_ref().map(|typing| typing.until)
    }

    pub(super) fn on_typing_deadline(&mut self) {
        let Some(mut typing) = self.typing.take() else { return };
        if typing.stage == TypingStage::Looking {
            // The app does not answer. The worker still types into whatever is focused.
            self.shape_here(&mut typing);
            self.send(typing);
        } else {
            self.out.push(Effect::CancelInsert { id: typing.id });
            self.overdue = Some(typing.clone());
            self.not_typed(typing, HoldReason::Error);
        }
    }

    fn typed(&mut self, mut typing: Typing, outcome: InsertOutcome, took_ms: f32) {
        // A very late answer can meet a dictation that is being transcribed once more; that goes on.
        let first = self.jobs.iter_mut().find(|job| typing.is_first() && job.id == typing.id);
        let first = first.filter(|job| matches!(job.stage, Stage::Inserting | Stage::Closed(_)));
        let released_at = first.and_then(|job| {
            job.stage = Stage::Closed(End::Done);
            job.released_at
        });
        // Until the text arrived. The answer comes later, when it has also been looked at.
        let sent_at = typing.until.saturating_sub(INSERTING);
        let total_ms = released_at.map(|at| sent_at.saturating_sub(at).as_secs_f32() * 1000.0 + took_ms);
        let message = PillMessage::Inserted {
            words: count_words(&typing.words.text),
            ms: total_ms.unwrap_or(took_ms),
            verified: outcome != InsertOutcome::Sent,
        };
        if let Some(row) = typing.row {
            self.save_outcome(row, outcome, total_ms);
        }
        self.show_card(Card::done(typing.subject(), message, typing.words.other.is_some()));
        // Dictations that are still on their way read the text around the caret before this one was typed there. Without
        // this, two quick sentences would join as "there.How" (R39).
        self.jobs.iter_mut().filter(|job| job.is_open()).for_each(|job| typing.push_caret(job));
        if matches!(typing.replaces, Replaces::Last(_)) {
            // The user prefers this wording, so "paste last" gives it too.
            self.last_words = typing.words.clone();
        }
        typing.done_at = self.now;
        self.last_typed = Some(typing);
    }

    fn not_typed(&mut self, typing: Typing, reason: HoldReason) {
        if typing.is_first() {
            self.close(typing.id, End::Held);
        }
        if let Some(row) = typing.row {
            self.save_outcome(row, InsertOutcome::Held(reason), None);
        }
        self.show_card(Card::held(typing.subject(), reason, typing.words));
        self.play(Sound::Error);
    }

    /// Keeps a finished text in front of the user instead of typing it.
    pub(super) fn hold(&mut self, id: JobId, reason: HoldReason) {
        let words = self.close(id, End::Held).and_then(|job| job.words.clone()).unwrap_or_default();
        self.save_outcome(id, InsertOutcome::Held(reason), None);
        self.show_card(Card::held(Some(id), reason, words));
        self.play(Sound::Error);
    }

    fn close(&mut self, id: JobId, end: End) -> Option<&Job> {
        let job = self.jobs.iter_mut().find(|job| job.id == id)?;
        job.stage = Stage::Closed(end);
        Some(job)
    }

    fn save_outcome(&mut self, id: JobId, outcome: InsertOutcome, total_ms: Option<f32>) {
        self.save(SaveRow { id, outcome: Some(outcome), total_ms, ..SaveRow::default() });
    }

    // --- what the user asks for

    /// Types the last text again wherever the caret is now (R5).
    pub(super) fn paste_last(&mut self) {
        if self.last_words.text.is_empty() {
            self.show_card(Card::problem(None, PillMessage::NothingYet, false, None));
        } else {
            self.type_here(None, self.last_words.clone());
        }
    }

    /// The press that asked for it was a mistake. What is already on its way to the app cannot be called back.
    pub(super) fn drop_errand(&mut self, id: JobId) {
        self.errands.retain(|errand| errand.id != id);
        self.typing.take_if(|typing| typing.id == id && typing.stage == TypingStage::Looking);
    }

    /// Types a held text wherever the caret is now.
    pub(super) fn insert_here(&mut self) {
        if let Some(card) = self.take_card_with(PillButton::InsertHere) {
            let row = card.job.filter(|id| self.jobs.iter().any(|job| job.id == *id));
            self.type_here(row, card.words);
        }
    }

    pub(super) fn copy_card(&mut self) {
        if let Some(card) = self.take_card_with(PillButton::Copy) {
            self.out.push(Effect::CopyToClipboard { text: card.words.text });
            self.show_card(Card::done(card.job, PillMessage::Copied, false));
        }
    }

    fn type_here(&mut self, row: Option<JobId>, words: Words) {
        let id = self.new_id();
        self.errands.push_back(Typing {
            id,
            row,
            words,
            typed: String::new(),
            shaped: true,
            smart_spacing: self.settings.smart_spacing,
            replaces: Replaces::Nothing,
            method: self.settings.insert_method,
            target: Target::default(),
            field: Field::default(),
            stage: TypingStage::Waiting,
            until: Now::ZERO,
            done_at: Now::ZERO,
        });
    }

    pub(super) fn can_undo(&self) -> bool {
        self.last_typed.as_ref().is_some_and(|last| last.words.other.is_some())
    }

    /// Swaps what was typed last with its other wording: cleaned text and literal words, or the edited text and the
    /// original (R38, R51). Doing it twice brings the first one back.
    pub(super) fn swap_last(&mut self) {
        // Something on its way would land after the text this is about.
        let Some(last) = self.last_typed.clone().filter(|_| self.typing.is_none() && self.errands.is_empty()) else {
            return;
        };
        let Some(other) = last.words.other.clone() else { return };
        let mut swap = Typing {
            id: self.new_id(),
            row: None,
            words: Words { text: other.clone(), other: Some(last.words.text.clone()) },
            replaces: Replaces::Last(last.typed.clone()),
            stage: TypingStage::Waiting,
            ..last
        };
        swap.shape(&other, None);
        self.errands.push_back(swap);
    }
}

fn same_place(typing: &Typing, target: &Target, field: &Field) -> bool {
    target.hwnd != 0
        && typing.target.hwnd == target.hwnd
        && typing.target.focus_hwnd == target.focus_hwnd
        && typing.field.runtime_id == field.runtime_id
}
