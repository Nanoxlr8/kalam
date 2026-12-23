//! Getting the text into the app: in the order it was spoken, one at a time, and into the hands of the user when it
//! cannot be typed.
use super::job::{End, Job, Stage, Words, INSERTING};
use super::pill::Card;
use super::*;
use crate::text::fit_to_caret;

/// Text around the caret is only needed for spacing and capitals.
const CONTEXT_CHARS: usize = 200;

/// One thing to be typed. `id` names the operation; for a dictation typed for the first time it is the dictation itself.
#[derive(Clone, Debug)]
pub(super) struct Typing {
    id: JobId,
    /// The history row that gets the outcome.
    row: Option<JobId>,
    words: Words,
    /// The words, shaped for this place.
    typed: String,
    /// `typed` was adapted to the text around the caret (a voice edit is taken as it is).
    shaped: bool,
    replaces: Replaces,
    target: Target,
    field: Field,
    until: Now,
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
    if target.elevated {
        return Some(HoldReason::Elevated);
    }
    if target.hwnd == 0 {
        return Some(HoldReason::NoTextField);
    }
    match job.field.state {
        FieldState::Password => Some(HoldReason::Password),
        FieldState::ReadOnly => Some(HoldReason::ReadOnly),
        FieldState::NotText => Some(HoldReason::NoTextField),
        FieldState::Unknown | FieldState::Editable => None,
    }
}

/// The user wants text on the clipboard only, or Kalam's own window is in front with no text box selected.
fn copy_only(job: &Job) -> bool {
    let method = job.rule().and_then(|rule| rule.method).unwrap_or(job.settings.insert_method);
    let own = job.target.as_ref().is_some_and(|t| t.kind == AppKind::Own) && job.field.state != FieldState::Editable;
    method == InsertMethod::CopyOnly || own
}

impl Typing {
    /// What a message about it is about. Pasting the last text again belongs to no history row, only to itself.
    fn subject(&self) -> Option<JobId> {
        Some(self.row.unwrap_or(self.id))
    }
}

impl Orchestrator {
    /// Starts the next thing to type if nothing is being typed. An older dictation goes first; one that fails or runs out
    /// of time closes itself, so it cannot hold up the newer ones for good (R27).
    pub(super) fn type_next(&mut self) {
        while self.typing.is_none() {
            if let Some(errand) = self.errands.pop_front() {
                self.send(errand);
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
        let target = job.target.clone().unwrap_or_default();
        let field = job.field.clone();
        let shaped = !job.is_edit();
        let (typed, replaces) = if shaped {
            let before = self.last_typed.as_ref().filter(|last| same_place(last, &target, &field));
            let before = before.map(|last| last.typed.as_str());
            (fit_to_caret(&words.text, &field, &target, before), Replaces::Nothing)
        } else {
            (words.text.clone(), Replaces::Selection)
        };
        self.send(Typing { id, row: Some(id), words, typed, shaped, replaces, target, field, until: Now::ZERO });
    }

    fn send(&mut self, mut typing: Typing) {
        typing.until = self.now + INSERTING;
        let Typing { id, typed, target, field, .. } = typing.clone();
        self.out.push(match &typing.replaces {
            Replaces::Last(old) => Effect::Replace { id, old: old.clone(), text: typed, target, field },
            other => {
                let replace_selection = matches!(other, Replaces::Selection);
                Effect::Insert { id, text: typed, target, field, replace_selection }
            }
        });
        self.typing = Some(typing);
    }

    pub(super) fn on_inserted(&mut self, id: JobId, outcome: InsertOutcome, took_ms: f32) {
        if let Some(typing) = self.typing.take_if(|typing| typing.id == id) {
            match outcome {
                InsertOutcome::Held(reason) => self.not_typed(typing, reason),
                done => self.typed(typing, done, took_ms),
            }
        } else if let Some(typing) = self.overdue.take_if(|typing| typing.id == id) {
            // It did arrive, only later than anyone would wait.
            if !matches!(outcome, InsertOutcome::Held(_)) {
                self.typed(typing, outcome, took_ms);
            }
        }
    }

    pub(super) fn typing_deadline(&self) -> Option<Now> {
        self.typing.as_ref().map(|typing| typing.until)
    }

    pub(super) fn give_up_typing(&mut self) {
        if let Some(typing) = self.typing.take() {
            self.overdue = Some(typing.clone());
            self.not_typed(typing, HoldReason::Error);
        }
    }

    fn typed(&mut self, typing: Typing, outcome: InsertOutcome, took_ms: f32) {
        let released_at =
            typing.row.filter(|row| *row == typing.id).and_then(|id| self.close(id, End::Done)?.released_at);
        let total_ms = released_at.map(|at| self.now.saturating_sub(at).as_secs_f32() * 1000.0);
        let message = PillMessage::Inserted {
            words: count_words(&typing.words.text),
            ms: total_ms.unwrap_or(took_ms),
            verified: outcome == InsertOutcome::Verified,
        };
        if let Some(row) = typing.row {
            self.save_outcome(row, outcome, total_ms);
        }
        self.show_card(Card::done(typing.subject(), message, typing.words.other.is_some()));
        self.follow_the_caret(&typing);
        if matches!(typing.replaces, Replaces::Last(_)) {
            // The user prefers this wording, so "paste last" gives it too.
            self.last_words = typing.words.clone();
        }
        self.last_typed = Some(typing);
    }

    fn not_typed(&mut self, typing: Typing, reason: HoldReason) {
        if let Some(row) = typing.row {
            self.close(row, End::Held);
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

    /// Dictations that are still on their way read the text around the caret before this one was typed there. Without
    /// this, two quick sentences would join as "there.How" (R39).
    fn follow_the_caret(&mut self, typing: &Typing) {
        for job in self.jobs.iter_mut().filter(|job| job.is_open()) {
            let same = job.target.as_ref().is_some_and(|target| same_place(typing, target, &job.field));
            let Some(before) = job.field.before.as_mut().filter(|before| same && !before.ends_with(&typing.typed))
            else {
                continue;
            };
            if let Replaces::Last(old) = &typing.replaces {
                let kept = before.strip_suffix(old.as_str()).unwrap_or(before).len();
                before.truncate(kept);
            }
            before.push_str(&typing.typed);
            if let Some((cut, _)) = before.char_indices().rev().nth(CONTEXT_CHARS) {
                before.drain(..cut);
            }
            job.field.selection = None;
        }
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
            typed: words.text.clone(),
            words,
            shaped: false,
            replaces: Replaces::Nothing,
            target: Target::default(),
            field: Field::default(),
            until: Now::ZERO,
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
        let Some(other) = last.words.other else { return };
        let typed = if last.shaped { fit_to_caret(&other, &last.field, &last.target, None) } else { other.clone() };
        let id = self.new_id();
        self.errands.push_back(Typing {
            id,
            row: None,
            words: Words { text: other, other: Some(last.words.text) },
            typed,
            shaped: last.shaped,
            replaces: Replaces::Last(last.typed),
            target: last.target,
            field: last.field,
            until: Now::ZERO,
        });
    }
}

fn same_place(typing: &Typing, target: &Target, field: &Field) -> bool {
    target.hwnd != 0
        && typing.target.hwnd == target.hwnd
        && typing.target.focus_hwnd == target.focus_hwnd
        && typing.field.runtime_id == field.runtime_id
}

/// Words as a person would count them: a lone dash or full stop is not one.
fn count_words(text: &str) -> u32 {
    text.split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric)).count() as u32
}
