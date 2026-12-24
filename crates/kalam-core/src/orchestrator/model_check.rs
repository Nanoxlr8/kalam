//! Throws random events at the orchestrator, with messages lost, repeated, late and out of order, and checks after every
//! step that the promises of the contract hold. A failure prints the seed and the whole story.
use super::*;
use crate::audio::signals::Rng;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

const SEQUENCES: u64 = 200_000;
const THREADS: u64 = 2;
const STEPS: usize = 45;

/// What the outside world knows about one dictation.
#[derive(Default)]
struct Track {
    begun: bool,
    finished: bool,
    /// Last status written to the row. `Pending` without an error means it is running.
    status: Option<RowStatus>,
    running: bool,
    /// Asked for on the history page and not sent yet; without a network it may wait for ever.
    queued: bool,
    has_text: bool,
    outcome: Option<InsertOutcome>,
    /// The engine was asked for a text, and gave one.
    asked: bool,
    answered: bool,
    /// Sent again, so it may be typed out of order, or not at all.
    again: bool,
}

/// A stand-in for the app: carries out effects badly, and watches.
struct World {
    rng: Rng,
    brain: Orchestrator,
    now: u64,
    waiting: Vec<(u64, Input)>,
    loss: usize,
    jobs: BTreeMap<JobId, Track>,
    /// The recording that is running, or whose tail is.
    capture: Option<JobId>,
    insert: Option<(JobId, Now)>,
    last_insert_in_order: JobId,
    pill: Option<PillModel>,
    esc: bool,
    ticking: bool,
    seen: BTreeSet<&'static str>,
    story: Option<Vec<String>>,
}

type Check = Result<(), String>;

macro_rules! ensure {
    ($condition:expr, $($message:tt)*) => {
        if !$condition {
            return Err(format!($($message)*));
        }
    };
}

fn random_settings(rng: &mut Rng) -> Settings {
    let methods = [InsertMethod::Auto, InsertMethod::Auto, InsertMethod::Auto, InsertMethod::CopyOnly];
    Settings {
        mode: [Mode::Smart, Mode::Exact, Mode::Rewrite][rng.below(2)],
        hotkey: ["f8", "ctrl+space"][rng.below(1)].into(),
        insert_method: methods[rng.below(3)],
        max_minutes: [0, 1, 2, 20][rng.below(3)],
        app_context: rng.below(1) == 0,
        sounds: rng.below(1) == 0,
        pill: [PillMode::Always, PillMode::WhileDictating][rng.below(1)],
        vocabulary: vec![],
        ..Settings::default()
    }
}

impl World {
    fn new(seed: u64, tell: bool) -> Self {
        let mut rng = Rng::new(seed);
        let brain = Orchestrator::new(random_settings(&mut rng), 1000);
        World {
            loss: [0, 0, 10, 30][rng.below(3)],
            rng,
            brain,
            now: 5_000,
            waiting: vec![],
            jobs: BTreeMap::new(),
            capture: None,
            insert: None,
            last_insert_in_order: 0,
            pill: None,
            esc: false,
            ticking: false,
            seen: BTreeSet::new(),
            story: tell.then(Vec::new),
        }
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.rng.below(99) < percent
    }

    fn pick<T: Clone>(&mut self, options: &[T]) -> T {
        options[self.rng.below(options.len() - 1)].clone()
    }

    fn run(&mut self) -> Check {
        self.step(self.now, Input::Tick)?;
        for _ in 0..STEPS {
            self.now += match self.rng.below(99) {
                0..=69 => self.rng.below(120) as u64,
                70..=94 => self.rng.below(1500) as u64,
                95..=98 => self.rng.below(12_000) as u64,
                _ => 3_600_000,
            };
            match self.rng.below(99) {
                0..=54 if !self.waiting.is_empty() => self.deliver_one()?,
                0..=59 => self.step(self.now, Input::Tick)?,
                60..=95 => self.user_does_something()?,
                _ => self.nonsense()?,
            }
        }
        self.settle()
    }

    /// Usually the oldest message that is due; sometimes any other.
    fn deliver_one(&mut self) -> Check {
        let at = if self.chance(80) {
            (0..self.waiting.len()).min_by_key(|i| self.waiting[*i].0).unwrap_or(0)
        } else {
            self.rng.below(self.waiting.len() - 1)
        };
        let (due, input) = self.waiting.remove(at);
        self.now = self.now.max(due);
        if self.chance(self.loss) {
            return Ok(());
        }
        if self.chance(8) {
            let again = self.now + self.rng.below(3000) as u64;
            self.waiting.push((again, input.clone()));
        }
        self.step(self.now, input)
    }

    fn user_does_something(&mut self) -> Check {
        let key = self.pick(&[
            HotkeyId::Dictate,
            HotkeyId::Dictate,
            HotkeyId::Dictate,
            HotkeyId::EditSelection,
            HotkeyId::PasteLast,
        ]);
        // Key events are stamped when they happen and may be handled later.
        let at = self.now.saturating_sub([0, 0, 0, 400][self.rng.below(3)]);
        let input = match self.rng.below(99) {
            0..=34 => Input::HotkeyDown(key),
            35..=54 => Input::HotkeyUp(key),
            55..=59 => Input::HotkeyTakenBack(key),
            60..=64 => Input::Esc,
            65..=89 => self.click(),
            90..=91 => Input::Interrupted,
            92..=94 => Input::NetworkBack,
            95 => Input::SettingsChanged(Box::new(random_settings(&mut self.rng))),
            96 => Input::KeyMissing(self.rng.below(3) == 0),
            _ => {
                let id = if self.chance(50) { self.known_id() } else { self.rng.below(5) as JobId + 1 };
                let kind = self.pick(&[JobKind::Dictate(Mode::Smart), JobKind::EditSelection]);
                Input::RetryRow { id, kind }
            }
        };
        let is_key = matches!(input, Input::HotkeyDown(_) | Input::HotkeyUp(_));
        self.step(if is_key { at } else { self.now }, input)
    }

    /// Mostly a button that is there, now and then one that just disappeared.
    fn click(&mut self) -> Input {
        let shown = self.pill.as_ref().map(|pill| pill.buttons.clone()).unwrap_or_default();
        let all = [
            PillButton::Main,
            PillButton::Cancel,
            PillButton::Retry,
            PillButton::Copy,
            PillButton::InsertHere,
            PillButton::UndoCleanup,
            PillButton::Restore,
            PillButton::NextMode,
            PillButton::OpenWindow,
            PillButton::Dismiss,
        ];
        let from_pill = !shown.is_empty() && self.chance(80);
        Input::PillClicked(if from_pill { self.pick(&shown) } else { self.pick(&all) })
    }

    fn known_id(&mut self) -> JobId {
        let ids: Vec<JobId> = self.jobs.keys().copied().collect();
        if ids.is_empty() {
            1000
        } else {
            self.pick(&ids)
        }
    }

    /// Messages about dictations that are over, never existed, or are not that far yet.
    fn nonsense(&mut self) -> Check {
        let id = if self.chance(80) { self.known_id() } else { self.rng.below(2000) as JobId };
        let input = match self.rng.below(7) {
            0 => Input::CaptureStarted { id, mic: "?".into() },
            1 => self.capture_ended(id),
            2 => self.answer(id),
            3 => Input::TranscribeFailed { id, reason: FailReason::Timeout },
            4 => Input::Inserted { id, outcome: InsertOutcome::Sent, ms: 1.0 },
            5 => Input::Level { id, level: 0.5, voiced: true },
            6 => self.context(id),
            _ => Input::EngineStatus { id, backup: true },
        };
        self.step(self.now, input)
    }

    // --- the workers

    fn later(&mut self, max_ms: usize, input: Input) {
        let due = self.now + self.rng.below(max_ms) as u64;
        self.waiting.push((due, input));
    }

    fn capture_ended(&mut self, id: JobId) -> Input {
        let voiced_secs = [0.0, 0.0, 1.5, 4.0][self.rng.below(3)];
        let peak = [0.0, 0.001, 0.2, 0.9][self.rng.below(3)];
        Input::CaptureEnded { id, voiced_secs, total_secs: [0.0, 2.0, 5.0, 300.0][self.rng.below(3)], peak }
    }

    fn answer(&mut self, id: JobId) -> Input {
        let text = self.pick(&["", " \n", "ابعت الـ invoice النهارده", "تمام يا باشا", "send it now please"]);
        let literal = self.pick(&[None, Some("ابعت لا قصدي امسح الفاتورة"), Some("")]).map(String::from);
        Input::Transcribed { id, result: Transcript { text: text.into(), literal, ..Transcript::default() } }
    }

    fn context(&mut self, id: JobId) -> Input {
        let hwnd = self.pick(&[0, 1, 1, 1, 2]);
        let elevated = self.chance(5);
        let kind = self.pick(&[AppKind::Chat, AppKind::Chat, AppKind::Own]);
        let target = Target { hwnd, elevated, kind, label: "App".into(), exe: "app.exe".into(), ..Target::default() };
        let states = [
            FieldState::Unknown,
            FieldState::Editable,
            FieldState::Editable,
            FieldState::NotText,
            FieldState::Password,
        ];
        let state = self.pick(&states);
        let selection = self.pick(&[None, Some("النص القديم"), Some("النص القديم")]).map(String::from);
        let field = Field { state, selection, before: Some("قبل ".into()), ..Field::default() };
        Input::ContextReady { id, target, field }
    }

    fn engine_answers(&mut self, id: JobId) {
        if self.chance(25) {
            self.later(1500, Input::EngineStatus { id, backup: true });
        }
        if self.chance(30) {
            self.later(1500, Input::Interim { id, text: "ابعت الـ invoice".into() });
        }
        if self.chance(70) {
            let answer = self.answer(id);
            let within = self.pick(&[800, 3000, 12_000]);
            self.later(within, answer);
        } else {
            let reasons = [
                FailReason::Offline,
                FailReason::Offline,
                FailReason::RateLimited(30),
                FailReason::NoSpeech,
                FailReason::BadApiKey,
                FailReason::Server("503".into()),
            ];
            let reason = self.pick(&reasons);
            self.later(3000, Input::TranscribeFailed { id, reason });
        }
    }

    fn insert_answers(&mut self, id: JobId) {
        let held = [HoldReason::TargetGone, HoldReason::ModifiersHeld, HoldReason::Error].map(InsertOutcome::Held);
        let outcome = if self.chance(75) { InsertOutcome::Verified } else { self.pick(&held) };
        let within = self.pick(&[100, 1000, 9000]);
        self.later(within, Input::Inserted { id, outcome, ms: 40.0 });
    }

    // --- one step, and what must be true after it

    fn step(&mut self, at: u64, input: Input) -> Check {
        self.before(&input);
        if let Some(story) = &mut self.story {
            story.push(format!("{at:>8}  {input:?}"));
        }
        let effects = self.brain.handle(Duration::from_millis(at), input);
        for effect in effects {
            if let Some(story) = &mut self.story {
                story.push(format!("             -> {effect:?}"));
            }
            self.carry_out(effect)?;
        }
        self.after()
    }

    fn before(&mut self, input: &Input) {
        match input {
            Input::CaptureEnded { id, .. } | Input::CaptureFailed { id, .. } if self.capture == Some(*id) => {
                self.capture = None;
            }
            Input::Inserted { id, .. } if self.insert.is_some_and(|(insert, _)| insert == *id) => self.insert = None,
            Input::Transcribed { id, result } if !result.text.trim().is_empty() => {
                if let Some(track) = self.jobs.get_mut(id).filter(|track| track.asked) {
                    track.answered = true;
                }
            }
            Input::RetryRow { id, .. } => {
                let track = self.jobs.entry(*id).or_default();
                track.queued |= !track.running;
            }
            _ => {}
        }
    }

    fn carry_out(&mut self, effect: Effect) -> Check {
        match effect {
            Effect::ReadContext { id, selection } => {
                let edit_starts = self.brain.jobs.iter().any(|job| job.id == id && job.stage == Stage::Reading);
                ensure!(selection == edit_starts, "{id}: selection {selection}, but an edit starts: {edit_starts}");
                let context = self.context(id);
                self.later(if selection { 1400 } else { 800 }, context);
            }
            Effect::PrepareInsert { id } => {
                ensure!(!self.jobs.contains_key(&id), "id {id} used twice");
                self.jobs.insert(id, Track::default());
            }
            Effect::EngineBegin { id, .. } => {
                let track = self.known(id)?;
                ensure!(!track.begun, "{id} begun twice");
                track.begun = true;
                if self.chance(5) {
                    self.later(900, Input::TranscribeFailed { id, reason: FailReason::Offline });
                }
                if self.chance(40) {
                    self.later(1500, Input::Interim { id, text: "ابعت".into() });
                }
            }
            Effect::StartCapture { id } => {
                ensure!(self.known(id)?.begun, "audio of {id} would reach an engine that does not know it");
                ensure!(self.capture.is_none(), "{id} starts while {:?} still records", self.capture);
                self.capture = Some(id);
                if self.chance(8) {
                    self.later(500, Input::CaptureFailed { id, reason: FailReason::MicUnavailable("busy".into()) });
                } else {
                    let within = self.pick(&[80, 600, 4000]);
                    self.later(within, Input::CaptureStarted { id, mic: "m".into() });
                    self.later(2500, Input::Level { id, level: 0.4, voiced: true });
                }
            }
            Effect::StopCapture { id, tail } => {
                self.known(id)?;
                if tail.is_zero() && self.capture == Some(id) {
                    self.capture = None;
                }
                let ended = self.capture_ended(id);
                self.later(tail.as_millis() as usize + 300, ended);
            }
            Effect::AbortCapture { id } => {
                self.known(id)?;
                if self.capture == Some(id) {
                    self.capture = None;
                }
                self.seen.insert("abort");
            }
            Effect::Discard { id } => {
                ensure!(self.capture != Some(id), "{id} is deleted while it records");
                ensure!(self.insert.is_none_or(|(insert, _)| insert != id), "{id} is deleted while it is typed");
                // Any later effect about it is an error, because it is unknown from now on.
                let track = self.jobs.remove(&id).ok_or("the unknown is deleted")?;
                ensure!(!track.answered && !track.has_text, "{id}: its text is deleted");
                self.seen.insert("discard");
            }
            Effect::EngineFinish { id, voiced_secs } => {
                let track = self.known(id)?;
                ensure!(track.begun && !track.finished, "{id} finished out of turn");
                ensure!(voiced_secs.is_finite() && !voiced_secs.is_sign_negative(), "{id}: {voiced_secs} s of speech");
                (track.finished, track.asked) = (true, true);
                self.engine_answers(id);
            }
            Effect::EngineRetry { id, .. } => {
                let track = self.known(id)?;
                track.again |= !track.running;
                (track.asked, track.running, track.queued) = (true, true, false);
                self.seen.insert("retry");
                self.engine_answers(id);
            }
            Effect::CancelInsert { id } => {
                ensure!(self.insert.is_some_and(|(insert, _)| insert == id), "{id} was not being typed");
            }
            Effect::EngineCancel { id } | Effect::EngineContext { id, .. } => {
                self.known(id)?;
            }
            Effect::Insert { id, text, target, field, method, .. } => {
                ensure!(!text.trim().is_empty(), "{id}: nothing to type");
                ensure!(method != InsertMethod::CopyOnly, "{id}: copy only is not a way to type");
                let forbidden =
                    matches!(field.state, FieldState::Password | FieldState::ReadOnly | FieldState::NotText);
                ensure!(!target.elevated && !forbidden, "{id} is typed into {:?}", field.state);
                self.typing_starts(id)?;
                self.check_order(id)?;
            }
            Effect::Replace { id, text, .. } => {
                ensure!(!text.trim().is_empty(), "{id}: the last insert would be deleted");
                self.typing_starts(id)?;
                self.seen.insert("swap");
            }
            Effect::CopyToClipboard { text } => {
                ensure!(!text.is_empty(), "an empty copy destroys the clipboard");
                self.seen.insert("copy");
            }
            Effect::Save(row) => self.saved(*row)?,
            Effect::Pill(model) => {
                ensure!(self.pill.as_ref() != Some(&*model), "the same pill twice");
                self.pill = Some(*model);
            }
            Effect::GrabEsc(on) => {
                ensure!(on != self.esc, "GrabEsc({on}) twice");
                self.esc = on;
            }
            Effect::Ticking(on) => {
                ensure!(on != self.ticking, "Ticking({on}) twice");
                self.ticking = on;
            }
            Effect::Sound(_) | Effect::OpenWindow { .. } | Effect::SaveSettings(_) => {}
        }
        Ok(())
    }

    fn known(&mut self, id: JobId) -> Result<&mut Track, String> {
        self.jobs.get_mut(&id).ok_or(format!("an effect about the unknown id {id}"))
    }

    fn typing_starts(&mut self, id: JobId) -> Check {
        if let Some((busy, since)) = self.insert {
            ensure!(self.brain.now >= since + Duration::from_secs(5), "{id} is typed while {busy} still is");
            self.seen.insert("overdue insert");
        }
        self.insert = Some((id, self.brain.now));
        self.insert_answers(id);
        Ok(())
    }

    fn check_order(&mut self, id: JobId) -> Check {
        let Some(track) = self.jobs.get(&id).filter(|track| !track.again) else { return Ok(()) };
        ensure!(track.has_text, "{id} is typed before it is saved");
        ensure!(id > self.last_insert_in_order, "{id} is typed after {}", self.last_insert_in_order);
        self.last_insert_in_order = id;
        self.seen.insert("typed");
        Ok(())
    }

    fn saved(&mut self, row: SaveRow) -> Check {
        let id = row.id;
        let track = self.known(id)?;
        track.has_text |= row.text.as_ref().is_some_and(|text| !text.trim().is_empty());
        track.outcome = row.outcome.or(track.outcome.take());
        let Some(status) = row.status else { return Ok(()) };
        let starts = status == RowStatus::Pending && row.error.is_none();
        if starts {
            ensure!(!track.running || track.queued, "{id} started while it is running");
            track.again |= track.status.is_some() || !track.begun;
        } else if !track.running {
            // Only an answer that came late, or the user, may still change a row that is closed.
            let allowed =
                matches!((track.status, status), (_, RowStatus::Ok) | (Some(RowStatus::Ok), RowStatus::Cancelled));
            ensure!(allowed && track.status != Some(status), "{id}: a second end, {:?} -> {status:?}", track.status);
            track.again |= status == RowStatus::Ok;
        }
        ensure!(status != RowStatus::Ok || track.has_text, "{id} is Ok without a text");
        track.running = starts;
        track.status = Some(status);
        self.seen.insert(match status {
            RowStatus::Pending if starts => "started",
            RowStatus::Pending => "parked",
            RowStatus::Ok => "ok",
            RowStatus::Empty => "empty",
            RowStatus::Failed => "failed",
            RowStatus::Cancelled => "cancelled",
        });
        Ok(())
    }

    fn after(&mut self) -> Check {
        let Some(pill) = &self.pill else { return Err("no pill".into()) };
        let recording = matches!(pill.phase, PillPhase::Arming | PillPhase::Listening);
        ensure!(self.esc == recording, "Esc grabbed: {}, but the pill says {:?}", self.esc, pill.phase);
        ensure!(self.ticking || pill.phase == PillPhase::Idle, "stuck in {:?} with no deadline", pill.phase);
        let unattended = self.jobs.values().any(|track| track.running && !track.queued);
        ensure!(self.ticking || !unattended, "a dictation runs without a deadline");
        let waiting = self.brain.typing.is_some() || self.brain.resend_at.is_some();
        let busy = pill.phase != PillPhase::Idle || pill.queued > 0 || waiting;
        ensure!(!self.ticking || busy, "the clock runs for nothing");
        if pill.phase == PillPhase::Held {
            ensure!(!pill.preview.is_empty() && pill.buttons.contains(&PillButton::InsertHere), "held, but not usable");
            self.seen.insert("held");
        }
        let left = self.brain.next_deadline().map(|due| due.saturating_sub(self.brain.now));
        ensure!(left.is_some() == self.ticking, "deadline {left:?}, ticking {}", self.ticking);
        ensure!(left != Some(Duration::ZERO), "a deadline that is due was not handled");
        Ok(())
    }

    /// Everyone goes home: no user, no workers, only the clock. All must end, and nothing may be missing.
    fn settle(&mut self) -> Check {
        self.waiting.clear();
        let patiently = self.chance(2);
        for _ in 0..100_000 {
            let Some(due) = self.brain.next_deadline() else { break };
            let due = due.as_nanos().div_ceil(1_000_000) as u64;
            self.now = if patiently { self.now + 100 } else { due.max(self.now) };
            self.step(self.now, Input::Tick)?;
            self.waiting.clear();
        }
        ensure!(!self.ticking && !self.esc, "never came to rest");
        for (id, track) in &self.jobs {
            ensure!(!track.running || (track.queued && !self.brain.resend), "{id} never ended");
            ensure!(
                track.status.is_some() == (track.begun || track.again),
                "{id}: begun {}, but {:?}",
                track.begun,
                track.status
            );
            ensure!(!track.answered || track.has_text, "{id}: its text got lost");
            let must_say_where = track.status == Some(RowStatus::Ok) && !track.again;
            ensure!(!must_say_where || track.outcome.is_some(), "{id}: nobody knows what became of its text");
        }
        Ok(())
    }
}

fn check(seeds: std::ops::Range<u64>) -> BTreeSet<&'static str> {
    let mut seen = BTreeSet::new();
    for seed in seeds {
        let mut world = World::new(seed, false);
        if let Err(problem) = world.run() {
            let mut again = World::new(seed, true);
            let _ = again.run();
            panic!("seed {seed}: {problem}\n{}", again.story.unwrap_or_default().join("\n"));
        }
        seen.append(&mut world.seen);
    }
    seen
}

#[test]
fn no_order_of_events_breaks_the_promises() {
    let sequences = std::env::var("KALAM_SEQUENCES").ok().and_then(|n| n.parse().ok()).unwrap_or(SEQUENCES);
    let start = Instant::now();
    let share = sequences / THREADS;
    let seen = std::thread::scope(|scope| {
        let parts: Vec<_> =
            (0..THREADS).map(|t| scope.spawn(move || check(t * share + 1..(t + 1) * share + 1))).collect();
        let mut seen = BTreeSet::new();
        for part in parts {
            match part.join() {
                Ok(mut found) => seen.append(&mut found),
                Err(problem) => std::panic::resume_unwind(problem),
            }
        }
        seen
    });
    println!("{sequences} sequences of {STEPS} events in {:?}, reached {seen:?}", start.elapsed());
    let everything = [
        "abort",
        "cancelled",
        "copy",
        "discard",
        "empty",
        "failed",
        "held",
        "ok",
        "overdue insert",
        "parked",
        "retry",
        "started",
        "swap",
        "typed",
    ];
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), everything, "the check must really visit all of it");
}
