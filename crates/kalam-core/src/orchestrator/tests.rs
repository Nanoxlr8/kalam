//! Scenarios, each a sequence of real events with their times. `R..` refers to the numbered requirements in the
//! complaints research, `P0-..` to the defects of Kalam 1.
use super::*;
use crate::audio::VoiceDetector;
use crate::settings::AppRule;

const SENTENCE: &str = "ابعت الفاتورة للعميل النهارده";
const SECOND: &str = "وبعدين نراجع الحسابات سوا";
const THIRD: &str = "وكلمني لما تخلص";

/// The orchestrator with a clock, and everything it said so far.
struct Rig {
    brain: Orchestrator,
    ms: u64,
    all: Vec<Effect>,
    /// Effects of the last step only.
    last: Vec<Effect>,
    pill: PillModel,
    ticking: bool,
    esc: bool,
}

fn settings() -> Settings {
    Settings { snippets: vec![], replacements: vec![], ..Settings::default() }
}

fn chat() -> Target {
    Target {
        hwnd: 11,
        focus_hwnd: 12,
        pid: 1,
        focus_pid: 1,
        thread_id: 2,
        focus_class: "Chrome_RenderWidgetHostHWND".into(),
        exe: "whatsapp.exe".into(),
        label: "WhatsApp".into(),
        title: "Ahmed".into(),
        kind: AppKind::Chat,
        elevated: false,
    }
}

fn text_box() -> Field {
    Field { state: FieldState::Editable, runtime_id: vec![7, 7], before: Some(String::new()), ..Field::default() }
}

fn transcript(text: &str) -> Transcript {
    Transcript { text: text.into(), ..Transcript::default() }
}

impl Rig {
    fn new() -> Self {
        Self::with(settings())
    }

    fn with(settings: Settings) -> Self {
        let mut rig = Rig {
            brain: Orchestrator::new(settings, 100),
            ms: 10_000,
            all: vec![],
            last: vec![],
            pill: PillModel::default(),
            ticking: false,
            esc: false,
        };
        rig.input(Input::Tick);
        rig
    }

    fn now(&self) -> Now {
        Duration::from_millis(self.ms)
    }

    fn input(&mut self, input: Input) -> &mut Self {
        self.input_at(self.ms, input)
    }

    /// An event that really happened at `ms`, handled now.
    fn input_at(&mut self, ms: u64, input: Input) -> &mut Self {
        self.last = self.brain.handle(Duration::from_millis(ms), input);
        for effect in &self.last {
            match effect {
                Effect::Pill(model) => self.pill = (**model).clone(),
                Effect::Ticking(on) => self.ticking = *on,
                Effect::GrabEsc(on) => self.esc = *on,
                _ => {}
            }
        }
        self.all.extend(self.last.iter().cloned());
        self
    }

    /// Time passes the way the app sees it: a tick every 100 ms while asked for, nothing at all otherwise.
    fn wait(&mut self, ms: u64) -> &mut Self {
        let end = self.ms + ms;
        while self.ms < end {
            self.ms = (self.ms + 100).min(end);
            if self.ticking {
                self.input(Input::Tick);
            }
        }
        self
    }

    /// Time passes while the microphone reports its level.
    fn talk(&mut self, id: JobId, ms: u64) -> &mut Self {
        self.hear(id, ms, 0.6, true)
    }

    fn hear(&mut self, id: JobId, ms: u64, level: f32, voiced: bool) -> &mut Self {
        let end = self.ms + ms;
        while self.ms < end {
            self.ms = (self.ms + 50).min(end);
            self.input(Input::Level { id, level, voiced });
            self.input(Input::Tick);
        }
        self
    }

    fn down(&mut self) -> &mut Self {
        self.input(Input::HotkeyDown(HotkeyId::Dictate))
    }

    fn up(&mut self) -> &mut Self {
        self.input(Input::HotkeyUp(HotkeyId::Dictate))
    }

    /// Key down, context read, microphone open. Returns the dictation's id.
    fn begin(&mut self) -> JobId {
        self.begin_in(chat(), text_box())
    }

    fn begin_in(&mut self, target: Target, field: Field) -> JobId {
        self.down();
        let id = self.newest();
        self.wait(30).input(Input::ContextReady { id, target, field });
        self.wait(50).input(Input::CaptureStarted { id, mic: "Laptop mic".into() });
        id
    }

    /// A whole hold-to-talk dictation up to the point where the engine has the audio.
    fn speak(&mut self) -> JobId {
        let id = self.begin();
        self.talk(id, 1500).up();
        self.end_capture(id);
        id
    }

    fn end_capture(&mut self, id: JobId) -> &mut Self {
        self.wait(200).input(Input::CaptureEnded { id, voiced_secs: 1.4, total_secs: 1.8, peak: 0.3 })
    }

    fn answer(&mut self, id: JobId, text: &str) -> &mut Self {
        self.wait(400).input(Input::Transcribed { id, result: transcript(text) })
    }

    fn typed(&mut self, id: JobId) -> &mut Self {
        self.wait(50).input(Input::Inserted { id, outcome: InsertOutcome::Verified, ms: 48.0 })
    }

    fn click(&mut self, button: PillButton) -> &mut Self {
        self.input(Input::PillClicked(button))
    }

    fn newest(&self) -> JobId {
        let mut ids = self.all.iter().filter_map(|e| match e {
            Effect::PrepareInsert { id } => Some(*id),
            _ => None,
        });
        ids.next_back().expect("a dictation was started")
    }

    /// Answers the look that the last step asked for.
    fn see(&mut self, target: Target, field: Field) -> &mut Self {
        let asked = self.last.iter().find_map(|e| match e {
            Effect::ReadContext { id, .. } => Some(*id),
            _ => None,
        });
        let id = asked.expect("nobody looked at the screen");
        self.wait(20).input(Input::ContextReady { id, target, field })
    }

    /// The text sent to be typed in the last step, and into which window.
    fn sent(&self) -> Option<(JobId, String, isize)> {
        self.last.iter().find_map(|e| match e {
            Effect::Insert { id, text, target, .. } => Some((*id, text.clone(), target.hwnd)),
            _ => None,
        })
    }

    fn count(&self, matching: impl Fn(&Effect) -> bool) -> usize {
        self.all.iter().filter(|e| matching(e)).count()
    }

    fn did(&self, matching: impl Fn(&Effect) -> bool) -> bool {
        self.last.iter().any(matching)
    }

    /// Everything that was sent to be typed so far.
    fn typed_texts(&self) -> Vec<(JobId, String)> {
        let texts = self.all.iter().filter_map(|e| match e {
            Effect::Insert { id, text, .. } => Some((*id, text.trim().to_string())),
            _ => None,
        });
        texts.collect()
    }

    /// The history row as the data worker would have merged it.
    fn row(&self, id: JobId) -> SaveRow {
        let mut merged = SaveRow { id, ..SaveRow::default() };
        for effect in &self.all {
            let Effect::Save(row) = effect else { continue };
            if row.id != id {
                continue;
            }
            let row = (**row).clone();
            if row.status.is_some() {
                merged.error = row.error;
            }
            merged.status = row.status.or(merged.status);
            merged.text = row.text.or(merged.text);
            merged.outcome = row.outcome.or(merged.outcome);
            merged.target = row.target.or(merged.target);
            merged.audio_secs = row.audio_secs.or(merged.audio_secs);
            merged.total_ms = row.total_ms.or(merged.total_ms);
            merged.kind = row.kind.or(merged.kind);
            merged.transcript = row.transcript.or(merged.transcript);
        }
        merged
    }

    fn assert_at_rest(&self) {
        assert_eq!(self.pill.phase, PillPhase::Idle, "{:?}", self.pill);
        assert!(!self.ticking, "clock still running");
        assert!(!self.esc, "Esc still grabbed");
    }
}

fn wants_stop(id: JobId) -> impl Fn(&Effect) -> bool {
    move |e| matches!(e, Effect::StopCapture { id: i, .. } if *i == id)
}

fn retries(id: JobId) -> impl Fn(&Effect) -> bool {
    move |e| matches!(e, Effect::EngineRetry { id: i, .. } if *i == id)
}

// --- the normal path

#[test]
fn a_dictation_from_key_press_to_text() {
    let mut rig = Rig::new();
    rig.down();
    let id = rig.newest();
    assert_eq!(id, 100);
    let order: Vec<&str> = rig.last.iter().map(name).collect();
    let expected =
        ["ReadContext", "PrepareInsert", "EngineBegin", "StartCapture", "Save", "Pill", "GrabEsc", "Ticking"];
    assert_eq!(order, expected);
    assert_eq!(rig.pill.phase, PillPhase::Arming, "R29: not 'speak' before the microphone is open");

    rig.wait(40).input(Input::ContextReady { id, target: chat(), field: text_box() });
    assert!(rig.did(|e| matches!(e, Effect::EngineContext { target: Some(t), .. } if t.exe == "whatsapp.exe")));
    assert_eq!(rig.pill.target, "WhatsApp");

    rig.wait(60).input(Input::CaptureStarted { id, mic: "Laptop mic".into() });
    assert!(rig.did(|e| matches!(e, Effect::Sound(Sound::Start))), "R50: the sound says 'speak now'");
    assert_eq!((rig.pill.phase, rig.pill.since), (PillPhase::Listening, Some(rig.now())));

    rig.talk(id, 700).input(Input::Interim { id, text: "ابعت الفاتورة".into() });
    assert_eq!(rig.pill.preview, "ابعت الفاتورة");
    rig.talk(id, 700).up();
    assert!(rig.did(wants_stop(id)));
    assert_eq!(rig.pill.phase, PillPhase::Working);
    assert!(!rig.esc, "Esc belongs to the app again");

    rig.end_capture(id);
    assert!(rig.did(|e| matches!(e, Effect::EngineFinish { voiced_secs, .. } if *voiced_secs == 1.4)));
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts(), [(id, SENTENCE.to_string())]);
    assert_eq!(rig.row(id).status, Some(RowStatus::Ok), "saved before it is typed");

    rig.typed(id);
    let PillMessage::Inserted { words, ms, verified } = rig.pill.message.clone() else { panic!("{:?}", rig.pill) };
    assert_eq!((words, verified, rig.pill.phase), (4, true, PillPhase::Done));
    assert_eq!(ms, 648.0, "from the key release until the text arrived, not until it was checked");
    let row = rig.row(id);
    assert_eq!((row.outcome, row.total_ms), (Some(InsertOutcome::Verified), Some(648.0)));
    assert_eq!((row.audio_secs, row.target.map(|t| t.exe)), (Some(1.8), Some("whatsapp.exe".into())));

    rig.wait(1500);
    assert_eq!(rig.pill.phase, PillPhase::Done);
    rig.wait(200);
    rig.assert_at_rest();
}

fn name(effect: &Effect) -> &'static str {
    match effect {
        Effect::StartCapture { .. } => "StartCapture",
        Effect::StopCapture { .. } => "StopCapture",
        Effect::AbortCapture { .. } => "AbortCapture",
        Effect::Discard { .. } => "Discard",
        Effect::ReadContext { .. } => "ReadContext",
        Effect::PrepareInsert { .. } => "PrepareInsert",
        Effect::EngineBegin { .. } => "EngineBegin",
        Effect::EngineContext { .. } => "EngineContext",
        Effect::EngineFinish { .. } => "EngineFinish",
        Effect::EngineCancel { .. } => "EngineCancel",
        Effect::EngineRetry { .. } => "EngineRetry",
        Effect::Insert { .. } => "Insert",
        Effect::Replace { .. } => "Replace",
        Effect::CancelInsert { .. } => "CancelInsert",
        Effect::CopyToClipboard { .. } => "CopyToClipboard",
        Effect::Save(_) => "Save",
        Effect::Pill(_) => "Pill",
        Effect::Sound(_) => "Sound",
        Effect::GrabEsc(_) => "GrabEsc",
        Effect::Ticking(_) => "Ticking",
        Effect::OpenWindow { .. } => "OpenWindow",
        Effect::SaveSettings(_) => "SaveSettings",
    }
}

#[test]
fn idle_means_idle() {
    let mut rig = Rig::new();
    assert_eq!(rig.last.len(), 1, "only the pill: {:?}", rig.last);
    rig.assert_at_rest();
    assert!(rig.pill.visible);
    rig.input(Input::Tick);
    assert!(rig.last.is_empty());
    let hidden = Rig::with(Settings { pill: PillMode::WhileDictating, ..settings() });
    assert!(!hidden.pill.visible);
}

#[test]
fn r4_says_typed_only_with_proof() {
    for (outcome, proof) in
        [(InsertOutcome::Verified, true), (InsertOutcome::Delivered, true), (InsertOutcome::Sent, false)]
    {
        let mut rig = Rig::new();
        let id = rig.speak();
        rig.answer(id, SENTENCE).input(Input::Inserted { id, outcome: outcome.clone(), ms: 30.0 });
        assert!(matches!(rig.pill.message, PillMessage::Inserted { verified, .. } if verified == proof), "{outcome:?}");
        assert_eq!((rig.pill.phase, rig.row(id).outcome), (PillPhase::Done, Some(outcome)));
    }
}

// --- the key

#[test]
fn a_tap_locks_and_the_next_press_stops() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.up();
    assert!(rig.pill.locked, "80 ms is a tap");
    assert!(!rig.did(wants_stop(id)));
    rig.talk(id, 3000).down().wait(80).up();
    let tail = Duration::from_millis(250 - 80);
    let stop = |e: &Effect| matches!(e, Effect::StopCapture { id: i, tail: t } if (*i, *t) == (id, tail));
    assert!(rig.did(stop), "the tail counts from the press, so waiting for the release costs nothing");
    assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 1, "the release starts nothing");
}

#[test]
fn a_press_that_stops_does_not_need_its_release() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.up().talk(id, 3000).down().wait(400);
    assert_eq!(rig.count(wants_stop(id)), 1);
    rig.up();
    assert_eq!(rig.count(wants_stop(id)), 1);
    rig.end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);
}

/// The window in front runs as administrator: Windows hides the release, so it is reported together with the press.
#[test]
fn presses_without_length_start_and_end_a_hands_free_recording() {
    for key in [HotkeyId::Dictate, HotkeyId::EditSelection] {
        let mut rig = Rig::new();
        rig.input(Input::HotkeyDown(key)).input(Input::HotkeyUp(key));
        let id = rig.newest();
        let field = Field { selection: Some("الاجتماع اتأجل".into()), ..text_box() };
        rig.wait(30).input(Input::ContextReady { id, target: chat(), field });
        rig.wait(50).input(Input::CaptureStarted { id, mic: "m".into() }).talk(id, 5000);
        assert!(rig.pill.locked && rig.pill.phase == PillPhase::Listening, "{key:?} {:?}", rig.pill);
        rig.input(Input::HotkeyDown(key)).input(Input::HotkeyUp(key));
        assert!(rig.did(wants_stop(id)), "{key:?}");
        rig.end_capture(id).answer(id, SENTENCE);
        assert_eq!(rig.typed_texts().len(), 1, "{key:?}");
    }
}

// --- the press was a shortcut

fn taken_back(key: HotkeyId) -> Input {
    Input::HotkeyTakenBack(key)
}

/// No sound, no message, no row, and nothing left running.
fn assert_no_trace(rig: &mut Rig, id: JobId) {
    let quiet = !rig.all.iter().any(|e| matches!(e, Effect::Sound(_)));
    assert!(quiet && rig.pill.message == PillMessage::None, "{:?}", rig.pill);
    rig.up();
    rig.assert_at_rest();
    let before = rig.all.len();
    // What the workers still had to say.
    rig.input(Input::ContextReady { id, target: chat(), field: text_box() });
    rig.input(Input::CaptureStarted { id, mic: "m".into() });
    rig.input(Input::Level { id, level: 0.4, voiced: true });
    rig.input(Input::CaptureEnded { id, voiced_secs: 0.0, total_secs: 0.1, peak: 0.1 });
    rig.input(Input::TranscribeFailed { id, reason: FailReason::NoSpeech });
    assert_eq!(rig.all.len(), before, "{:?}", &rig.all[before..]);
}

#[test]
fn a_shortcut_leaves_no_dictation_behind() {
    let mut rig = Rig::new();
    let id = rig.down().newest();
    rig.wait(120).input(taken_back(HotkeyId::Dictate));
    let order: Vec<&str> = rig.last.iter().map(name).filter(|n| *n != "Pill").collect();
    assert_eq!(order, ["AbortCapture", "EngineCancel", "Discard", "GrabEsc", "Ticking"]);
    assert_no_trace(&mut rig, id);
    // The key works as before.
    let id = rig.speak();
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);
}

#[test]
fn a_shortcut_after_the_microphone_opened_leaves_nothing_either() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 150).input(taken_back(HotkeyId::Dictate));
    assert!(rig.did(|e| matches!(e, Effect::Discard { id: gone } if *gone == id)));
    assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Idle, PillMessage::None));
    rig.up();
    rig.assert_at_rest();
}

#[test]
fn a_shortcut_takes_back_whatever_the_press_showed() {
    // Ctrl+Esc: our Esc came first.
    let mut esc = Rig::new();
    let id = esc.down().newest();
    esc.wait(60).input(Input::Esc).input(taken_back(HotkeyId::Dictate));
    assert!(esc.did(|e| matches!(e, Effect::Discard { .. })));
    assert_no_trace(&mut esc, id);

    let mut no_microphone = Rig::new();
    let id = no_microphone.down().newest();
    no_microphone.wait(60).input(Input::CaptureFailed { id, reason: FailReason::MicUnavailable("busy".into()) });
    no_microphone.input(taken_back(HotkeyId::Dictate));
    assert!(no_microphone.did(|e| matches!(e, Effect::Discard { .. })));
    no_microphone.up().assert_at_rest();

    let mut no_key = Rig::new();
    no_key.input(Input::KeyMissing(true)).down();
    assert_eq!(no_key.pill.phase, PillPhase::Error);
    no_key.wait(100).input(taken_back(HotkeyId::Dictate)).up();
    no_key.assert_at_rest();

    let mut edit = Rig::new();
    let id = edit.input(Input::HotkeyDown(HotkeyId::EditSelection)).newest();
    edit.wait(100).input(taken_back(HotkeyId::EditSelection)).input(Input::HotkeyUp(HotkeyId::EditSelection));
    assert!(!edit.all.iter().any(|e| matches!(e, Effect::Discard { .. })), "there was no row yet");
    assert_no_trace(&mut edit, id);
}

#[test]
fn a_shortcut_during_a_hands_free_recording_does_not_end_it() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.up().talk(id, 3000);
    for _ in 0..3 {
        rig.down().talk(id, 200).input(taken_back(HotkeyId::Dictate)).up().talk(id, 1000);
        assert_eq!((rig.pill.phase, rig.pill.locked), (PillPhase::Listening, true));
    }
    assert_eq!(rig.count(wants_stop(id)), 0);
    assert!(!rig.all.iter().any(|e| matches!(e, Effect::Discard { .. } | Effect::AbortCapture { .. })));
    rig.down().up().end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);
}

#[test]
fn a_shortcut_does_not_end_a_recording_whose_release_got_lost() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 4000).down().talk(id, 100).input(taken_back(HotkeyId::Dictate)).up();
    assert_eq!(rig.count(wants_stop(id)), 0);
    assert!(rig.pill.locked, "no key is down, so from now on it is hands-free");
    rig.talk(id, 1000).down().up();
    assert!(rig.did(wants_stop(id)));
}

#[test]
fn a_shortcut_does_not_touch_older_dictations() {
    let mut rig = Rig::new();
    let (a, b) = (rig.speak(), rig.begin());
    rig.talk(b, 1500).up().wait(40).down();
    let slip = rig.newest();
    rig.wait(100).input(taken_back(HotkeyId::Dictate)).up();
    rig.input(Input::CaptureEnded { id: b, voiced_secs: 1.3, total_secs: 1.6, peak: 0.3 });
    rig.answer(a, SENTENCE).typed(a).answer(b, SECOND).typed(b);
    assert_eq!(rig.typed_texts().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [a, b]);
    assert_eq!(rig.count(|e| matches!(e, Effect::Discard { id } if *id == slip)), 1);
    assert_eq!(rig.count(|e| matches!(e, Effect::Discard { .. })), 1);
}

#[test]
fn a_shortcut_takes_back_paste_last_until_it_is_on_its_way() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.answer(id, SENTENCE).typed(id).wait(2000);
    rig.input(Input::HotkeyDown(HotkeyId::PasteLast)).wait(20).input(taken_back(HotkeyId::PasteLast));
    rig.input(Input::HotkeyUp(HotkeyId::PasteLast)).wait(1000);
    assert_eq!(rig.typed_texts().len(), 1);
    rig.assert_at_rest();
}

#[test]
fn speech_is_never_taken_back() {
    // Far too late to be a shortcut, as if messages got stuck on the way.
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 2000).input(taken_back(HotkeyId::Dictate));
    assert_eq!(rig.pill.phase, PillPhase::Listening);
    rig.up().end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);
    // The key is not down, so there is nothing to take back.
    rig.typed(id).input(taken_back(HotkeyId::Dictate));
    assert_eq!(rig.count(|e| matches!(e, Effect::Discard { .. })), 0);
}

#[test]
fn hold_boundary_is_350_ms() {
    for (held, locked) in [(1, true), (200, true), (350, true), (351, false), (900, false)] {
        let mut rig = Rig::new();
        rig.down();
        let id = rig.newest();
        rig.input_at(rig.ms + held, Input::HotkeyUp(HotkeyId::Dictate));
        assert_eq!(rig.pill.locked, locked, "{held} ms");
        assert_eq!(rig.did(wants_stop(id)), !locked, "{held} ms");
    }
}

#[test]
fn p0_7_a_slow_microphone_turns_no_tap_into_a_hold() {
    let mut rig = Rig::new();
    let pressed = rig.ms;
    rig.down();
    let id = rig.newest();
    rig.wait(1200).input(Input::CaptureStarted { id, mic: "Slow USB".into() });
    // The messages about the key are handled late, but carry the time the key really moved.
    rig.input_at(pressed + 90, Input::HotkeyUp(HotkeyId::Dictate));
    assert_eq!((rig.pill.phase, rig.pill.locked), (PillPhase::Listening, true));
}

#[test]
fn p0_7_a_release_before_the_microphone_opened_still_stops_it() {
    let mut rig = Rig::new();
    rig.down();
    let id = rig.newest();
    rig.wait(500).up();
    assert!(rig.did(wants_stop(id)));
    rig.wait(300).input(Input::CaptureStarted { id, mic: "Slow USB".into() });
    assert_eq!(rig.pill.phase, PillPhase::Working, "the stop is not forgotten");
    rig.input(Input::CaptureEnded { id, voiced_secs: 0.2, total_secs: 0.25, peak: 0.2 });
    assert!(rig.did(|e| matches!(e, Effect::EngineFinish { .. })));
}

#[test]
fn sound_proves_that_the_microphone_is_open() {
    let mut rig = Rig::new();
    rig.down();
    let id = rig.newest();
    // The message that says so got lost.
    rig.talk(id, 1500);
    assert_eq!(rig.pill.phase, PillPhase::Listening);
    rig.up().end_capture(id);
    assert!(rig.did(|e| matches!(e, Effect::EngineFinish { .. })));
}

#[test]
fn repeats_of_a_held_key_do_nothing() {
    let mut rig = Rig::new();
    let id = rig.begin();
    for _ in 0..60 {
        rig.talk(id, 50).down();
    }
    assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 1);
    assert_eq!(rig.count(wants_stop(id)), 0);
    rig.up();
    assert!(rig.did(wants_stop(id)));
    rig.wait(50).down();
    assert_eq!(
        rig.count(|e| matches!(e, Effect::StartCapture { .. })),
        2,
        "after a release the next press counts at once"
    );
}

#[test]
fn p1_6_a_lost_release_does_not_kill_the_key() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 4000);
    rig.down().up();
    assert!(rig.did(wants_stop(id)), "pressing again ends the recording whose release never came");
}

#[test]
fn a_release_without_a_press_is_ignored() {
    let mut rig = Rig::new();
    rig.up().input(Input::HotkeyUp(HotkeyId::EditSelection));
    rig.assert_at_rest();
    let id = rig.begin();
    rig.wait(500).input(Input::HotkeyUp(HotkeyId::EditSelection));
    assert_eq!(rig.count(wants_stop(id)), 0, "another key's release does not stop this one");
}

#[test]
fn the_pill_starts_and_stops_hands_free() {
    let mut rig = Rig::new();
    rig.click(PillButton::Main);
    let id = rig.newest();
    assert!(rig.pill.locked);
    rig.input(Input::CaptureStarted { id, mic: "m".into() }).talk(id, 900).click(PillButton::Main);
    assert!(rig.did(wants_stop(id)));
}

#[test]
fn r30_the_tail_is_long_only_while_still_speaking() {
    let tail_after = |quiet_ms: u64| {
        let mut rig = Rig::new();
        let id = rig.begin();
        // Through the real detector, in the 40 ms steps of the recorder.
        let mut detector = VoiceDetector::new();
        for step in 0..(1000 + quiet_ms) / 40 {
            let loud = if step < 25 { 9_000.0 } else { 0.0 };
            let frame: Vec<i16> = (0..640).map(|i| ((i as f32 * 0.0875).sin() * loud * (step % 5) as f32 / 4.0) as i16).collect();
            let heard: Vec<bool> = frame.chunks(320).map(|half| detector.push(half).voiced).collect();
            rig.hear(id, 40, 0.3, heard.contains(&true));
        }
        rig.up();
        let tail = rig.last.iter().find_map(|e| match e {
            Effect::StopCapture { tail, .. } => Some(tail.as_millis()),
            _ => None,
        });
        tail.expect("stopped")
    };
    assert_eq!(tail_after(0), 250);
    assert_eq!(tail_after(150), 250);
    assert_eq!(tail_after(440), 60, "nothing to wait for");
}

// --- several dictations at once

#[test]
fn r27_three_quick_dictations_arrive_in_the_order_spoken() {
    let mut rig = Rig::new();
    let a = rig.speak();
    rig.input(Input::EngineStatus { id: a, backup: true });
    let (b, c) = (rig.speak(), rig.speak());
    assert_eq!(rig.pill.queued, 2);
    rig.answer(c, THIRD).answer(b, SECOND);
    assert!(rig.typed_texts().is_empty(), "nothing overtakes the first one");
    rig.answer(a, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1, "one at a time");
    rig.typed(a).typed(b).typed(c);
    let texts = rig.typed_texts();
    assert_eq!(texts.iter().map(|t| t.0).collect::<Vec<_>>(), [a, b, c]);
    assert!(texts[1].1.contains(SECOND) && texts[2].1.contains(THIRD));
    rig.wait(2000);
    rig.assert_at_rest();
}

#[test]
fn a_press_right_after_the_release_loses_neither_dictation() {
    let mut rig = Rig::new();
    let a = rig.begin();
    rig.talk(a, 1000).up().wait(80).down();
    let b = rig.newest();
    let order: Vec<&str> = rig.last.iter().map(name).collect();
    let stop = order.iter().position(|n| *n == "StopCapture").expect("the tail is cut short");
    let start = order.iter().position(|n| *n == "StartCapture").expect("the next one starts");
    assert!(stop < start, "{order:?}");
    assert!(rig.did(|e| matches!(e, Effect::StopCapture { id, tail } if *id == a && tail.is_zero())));
    rig.input(Input::CaptureEnded { id: a, voiced_secs: 0.9, total_secs: 1.1, peak: 0.3 });
    rig.input(Input::CaptureStarted { id: b, mic: "m".into() });
    assert_eq!(rig.pill.phase, PillPhase::Listening);
    rig.answer(a, SENTENCE);
    assert_eq!(rig.typed_texts(), [(a, SENTENCE.to_string())], "typed while the next one is being spoken");
}

#[test]
fn a_dead_older_dictation_does_not_block_the_next_one() {
    let mut rig = Rig::new();
    let (a, b) = (rig.speak(), rig.speak());
    rig.answer(b, SECOND);
    assert!(rig.typed_texts().is_empty());
    rig.wait(5000);
    assert_eq!(rig.typed_texts(), [(b, SECOND.to_string())]);
    assert_eq!((rig.row(a).status, rig.row(a).error), (Some(RowStatus::Failed), Some(FailReason::Timeout)));
    rig.typed(b);
    assert_eq!(rig.pill.phase, PillPhase::Done);
    rig.wait(1700);
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::Timeout), "the older failure is still there to retry");
    rig.click(PillButton::Retry);
    assert!(rig.did(retries(a)));
}

#[test]
fn r39_the_second_sentence_knows_what_the_first_one_left_before_the_caret() {
    let mut rig = Rig::new();
    let (a, b) = (rig.speak(), rig.speak());
    rig.answer(a, "Hello there.").typed(a).answer(b, "How are you?");
    let field = rig.last.iter().find_map(|e| match e {
        Effect::Insert { field, .. } => Some(field.clone()),
        _ => None,
    });
    assert_eq!(field.and_then(|f| f.before).as_deref(), Some("Hello there."));
}

#[test]
fn another_field_is_not_mixed_up_with_the_last_one() {
    let mut rig = Rig::new();
    let a = rig.speak();
    let mut elsewhere = text_box();
    elsewhere.runtime_id = vec![9];
    let b = rig.begin_in(chat(), elsewhere);
    rig.talk(b, 800).up().end_capture(b).answer(a, SENTENCE).typed(a).answer(b, SECOND);
    let before = rig.last.iter().find_map(|e| match e {
        Effect::Insert { field, .. } => field.before.clone(),
        _ => None,
    });
    assert_eq!(before.as_deref(), Some(""));
}

// --- Esc and restore

#[test]
fn r17_esc_while_recording_keeps_everything_and_can_be_taken_back() {
    let mut rig = Rig::new();
    let id = rig.begin();
    assert!(rig.esc);
    rig.talk(id, 2000).input(Input::Esc);
    let done: Vec<&str> = rig.last.iter().map(name).collect();
    assert_eq!(done, ["AbortCapture", "EngineCancel", "Save", "Pill", "GrabEsc"]);
    assert!(!rig.esc);
    assert_eq!(rig.row(id).status, Some(RowStatus::Cancelled));
    assert_eq!(rig.row(id).audio_secs, Some(2.0));
    assert_eq!(rig.pill.message, PillMessage::Cancelled);
    assert!(rig.pill.buttons.contains(&PillButton::Restore));

    rig.wait(3000).click(PillButton::Restore);
    assert!(rig.did(retries(id)));
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts(), [(id, SENTENCE.to_string())]);
    rig.typed(id);
    assert_eq!(rig.row(id).status, Some(RowStatus::Ok));
}

#[test]
fn p0_11_esc_while_transcribing_is_not_ours() {
    let mut rig = Rig::new();
    let id = rig.speak();
    assert!(!rig.esc);
    rig.input(Input::Esc).answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1, "an Esc meant for another app does not kill the dictation");
}

#[test]
fn the_restore_offer_fades_after_six_seconds() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 500).input(Input::Esc).wait(5900);
    assert_eq!(rig.pill.phase, PillPhase::Notice);
    rig.wait(200);
    rig.assert_at_rest();
}

#[test]
fn cancelling_before_any_sound_offers_nothing_to_restore() {
    let mut rig = Rig::new();
    rig.down().input(Input::Esc);
    assert!(!rig.pill.buttons.contains(&PillButton::Restore));
    assert_eq!(rig.row(100).status, Some(RowStatus::Cancelled));
    rig.wait(1700);
    rig.assert_at_rest();
}

#[test]
fn a_held_key_does_not_start_again_after_esc() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 600).input(Input::Esc);
    for _ in 0..20 {
        rig.wait(50).down();
    }
    rig.up();
    assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 1);
}

#[test]
fn an_answer_that_crosses_the_cancel_is_kept_and_restore_needs_no_engine() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.click(PillButton::Cancel);
    assert_eq!(rig.row(id).status, Some(RowStatus::Cancelled));
    rig.answer(id, SENTENCE);
    assert!(rig.typed_texts().is_empty(), "cancelled means not typed");
    assert_eq!((rig.row(id).status, rig.row(id).text), (Some(RowStatus::Cancelled), Some(SENTENCE.into())));
    rig.click(PillButton::Restore);
    assert_eq!(rig.count(retries(id)), 0);
    assert_eq!(rig.typed_texts(), [(id, SENTENCE.to_string())]);
    assert_eq!(rig.row(id).status, Some(RowStatus::Ok));
}

// --- deadlines: nothing waits for a message that never comes

#[test]
fn a_microphone_that_never_opens_gives_up_after_three_seconds() {
    let mut rig = Rig::new();
    rig.down().up().wait(2900);
    assert_eq!(rig.pill.phase, PillPhase::Arming);
    rig.wait(200);
    assert!(matches!(rig.pill.message, PillMessage::Fail(FailReason::MicUnavailable(_))), "{:?}", rig.pill);
    assert_eq!(rig.count(|e| matches!(e, Effect::AbortCapture { .. })), 1, "the device is let go");
    assert!(!rig.pill.buttons.contains(&PillButton::Retry), "there is no audio to retry");
    assert_eq!(rig.row(100).status, Some(RowStatus::Failed));
    rig.wait(6100);
    rig.assert_at_rest();
}

#[test]
fn a_recording_nobody_hands_over_is_transcribed_from_what_arrived() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 2000).up().wait(2300);
    assert_eq!(rig.count(|e| matches!(e, Effect::AbortCapture { .. })), 1);
    let voiced = rig.all.iter().find_map(|e| match e {
        Effect::EngineFinish { voiced_secs, .. } => Some(*voiced_secs),
        _ => None,
    });
    assert!((1.8..2.1).contains(&voiced.expect("still transcribed")), "our own count of the speech: {voiced:?}");
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);
}

#[test]
fn a_silent_engine_gives_up_in_five_seconds_with_audio_and_retry() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.wait(4000);
    assert_eq!(rig.pill.phase, PillPhase::Working);
    rig.wait(300);
    assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Error, PillMessage::Fail(FailReason::Timeout)));
    assert_eq!(rig.count(|e| matches!(e, Effect::EngineCancel { .. })), 1);
    assert_eq!(rig.row(id).status, Some(RowStatus::Failed));
    rig.click(PillButton::Retry);
    assert!(rig.did(retries(id)));
    assert_eq!(rig.pill.phase, PillPhase::Working);
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts(), [(id, SENTENCE.to_string())]);
}

#[test]
fn a_running_backup_gets_more_time_but_never_more_than_thirty_seconds() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.wait(900).input(Input::EngineStatus { id, backup: true });
    assert_eq!(rig.pill.message, PillMessage::TryingBackup);
    rig.wait(9000);
    assert_eq!(rig.pill.phase, PillPhase::Working);
    for word in 0..250 {
        rig.wait(100).input(Input::Interim { id, text: format!("كلمة {word}") });
        if rig.pill.phase == PillPhase::Error {
            break;
        }
    }
    assert_eq!(rig.pill.phase, PillPhase::Error, "an engine that talks for ever is stopped too");
    let waited = rig.now() - Duration::from_millis(10_000 + 80 + 1500 + 200);
    assert!((29_900..30_200).contains(&waited.as_millis()), "{waited:?}");
}

#[test]
fn long_recordings_get_more_patience() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 1000).up();
    rig.wait(100).input(Input::CaptureEnded { id, voiced_secs: 100.0, total_secs: 120.0, peak: 0.5 });
    rig.wait(15_500);
    assert_eq!(rig.pill.phase, PillPhase::Working);
    rig.wait(700);
    assert_eq!(rig.pill.phase, PillPhase::Error);
}

#[test]
fn an_insert_that_never_answers_ends_as_held_with_the_text() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.answer(id, SENTENCE).wait(5100);
    assert_eq!((rig.pill.phase, rig.pill.preview.as_str()), (PillPhase::Held, SENTENCE));
    assert_eq!(rig.count(|e| matches!(e, Effect::CancelInsert { .. })), 1, "it must not appear later by surprise");
    assert_eq!(rig.row(id).outcome, Some(InsertOutcome::Held(HoldReason::Error)));
    // The app was only busy: the text did land in the end.
    rig.wait(500).input(Input::Inserted { id, outcome: InsertOutcome::Verified, ms: 5600.0 });
    assert_eq!(rig.pill.phase, PillPhase::Done);
    assert_eq!(rig.row(id).outcome, Some(InsertOutcome::Verified));
    rig.wait(1700);
    rig.assert_at_rest();
}

#[test]
fn a_slow_insert_is_not_transcribed_again() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.wait(3500).input(Input::Transcribed { id, result: transcript(SENTENCE) });
    rig.wait(4500).input(Input::Inserted { id, outcome: InsertOutcome::Delivered, ms: 4500.0 });
    assert_eq!(rig.count(|e| matches!(e, Effect::EngineFinish { .. })), 1);
    assert_eq!((rig.pill.phase, rig.row(id).status), (PillPhase::Done, Some(RowStatus::Ok)));
}

#[test]
fn typing_and_retrying_the_same_dictation_do_not_disturb_each_other() {
    let retry = |id| Input::RetryRow { id, kind: JobKind::Dictate(Mode::Smart) };
    // The first insert answers very late, in the middle of the retry.
    let mut late = Rig::new();
    let id = late.speak();
    late.answer(id, SENTENCE).wait(5100).input(retry(id));
    late.input(Input::Inserted { id, outcome: InsertOutcome::Verified, ms: 5100.0 }).answer(id, SECOND);
    assert_eq!((late.row(id).status, late.row(id).text), (Some(RowStatus::Ok), Some(SECOND.into())));

    // "Insert here" gives up in the middle of the retry.
    let mut held = Rig::new();
    let id = held.begin_in(chat(), Field { state: FieldState::NotText, ..Field::default() });
    held.talk(id, 900).up().end_capture(id).answer(id, SENTENCE);
    held.click(PillButton::InsertHere).see(chat(), text_box()).input(retry(id)).wait(5100);
    held.answer(id, SECOND);
    assert_eq!((held.row(id).status, held.row(id).text), (Some(RowStatus::Ok), Some(SECOND.into())));
}

#[test]
fn a_text_that_arrives_after_all_is_not_typed_twice() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.answer(id, SENTENCE).wait(5100).click(PillButton::InsertHere);
    rig.input(Input::Inserted { id, outcome: InsertOutcome::Delivered, ms: 5200.0 });
    rig.wait(1000);
    assert_eq!(rig.typed_texts().len(), 1);
    assert_eq!(rig.row(id).outcome, Some(InsertOutcome::Delivered));
}

#[test]
fn a_capture_worker_that_dies_silently_ends_the_recording() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.up().talk(id, 2000).wait(3100);
    assert!(rig.count(wants_stop(id)) == 1, "no level for 3 s means the microphone is gone");
    rig.input(Input::CaptureFailed { id, reason: FailReason::MicUnavailable("unplugged".into()) });
    assert!(rig.did(|e| matches!(e, Effect::EngineFinish { .. })), "what was said is still used");
}

#[test]
fn waking_up_after_hours_ends_in_a_message_not_in_a_hang() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.ms += 8 * 3600 * 1000;
    rig.input(Input::Tick);
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::Timeout));
    assert!(rig.pill.buttons.contains(&PillButton::Retry));
    assert_eq!(rig.row(id).status, Some(RowStatus::Failed));
}

// --- silence, and microphones that do not work

#[test]
fn r37_no_speech_only_when_nothing_was_voiced_and_it_was_quiet() {
    let end = |voiced_secs: f32, peak: f32, interim: &str| {
        let mut rig = Rig::new();
        let id = rig.begin();
        if !interim.is_empty() {
            rig.input(Input::Interim { id, text: interim.into() });
        }
        rig.hear(id, 900, 0.03, false).up();
        rig.input(Input::CaptureEnded { id, voiced_secs, total_secs: 1.0, peak });
        rig
    };
    let quiet = end(0.0, 0.001, "");
    assert_eq!(
        (quiet.pill.phase, quiet.pill.message.clone()),
        (PillPhase::Notice, PillMessage::Fail(FailReason::NoSpeech))
    );
    assert!(quiet.pill.buttons.contains(&PillButton::Retry), "the audio is kept, not thrown away");
    assert_eq!(quiet.row(100).status, Some(RowStatus::Empty));
    assert!(quiet.did(|e| matches!(e, Effect::EngineCancel { .. })), "no quota spent on silence");

    for (voiced, peak, interim, why) in [
        (0.0, 0.05, "", "loud enough to be a whisper the detector missed"),
        (0.12, 0.001, "", "a little voice"),
        (0.0, 0.0005, "تمام", "the engine understood something"),
        (f32::NAN, 0.05, "", "broken numbers"),
    ] {
        assert!(end(voiced, peak, interim).did(|e| matches!(e, Effect::EngineFinish { .. })), "{why}");
    }
}

#[test]
fn r32_a_dead_microphone_is_named_while_recording_and_afterwards() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.hear(id, 1000, 0.0, false);
    assert_eq!(rig.pill.message, PillMessage::None);
    rig.hear(id, 600, 0.0, false);
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::MicSilent("Laptop mic".into())));
    let mut muted_first = Rig::new();
    let other = muted_first.begin();
    muted_first.hear(other, 2000, 0.0, false).talk(other, 100);
    assert_eq!(muted_first.pill.message, PillMessage::None, "gone as soon as there is sound");

    rig.up().input(Input::CaptureEnded { id, voiced_secs: 0.0, total_secs: 1.7, peak: 0.0 });
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::MicSilent("Laptop mic".into())));
    assert_eq!(rig.row(id).status, Some(RowStatus::Failed));
}

#[test]
fn an_engine_that_hears_no_words_in_real_speech_is_not_believed() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.wait(300).input(Input::TranscribeFailed { id, reason: FailReason::NoSpeech });
    assert!(matches!(rig.pill.message, PillMessage::Fail(FailReason::Rejected(_))), "{:?}", rig.pill);
    assert!(rig.pill.buttons.contains(&PillButton::Retry));
}

#[test]
fn a_microphone_that_cannot_open_says_so() {
    for reason in [FailReason::MicUnavailable("USB mic".into()), FailReason::MicBusy("USB mic".into()), FailReason::MicBlocked] {
        let mut rig = Rig::new();
        rig.down();
        rig.wait(100).input(Input::CaptureFailed { id: 100, reason: reason.clone() });
        assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Error, PillMessage::Fail(reason)));
        assert!(rig.did(|e| matches!(e, Effect::Sound(Sound::Error))));
        assert!(!rig.esc);
        rig.click(PillButton::OpenWindow);
        assert!(
            rig.did(|e| matches!(e, Effect::OpenWindow { page } if page == "settings")),
            "where the microphone is chosen"
        );
        rig.wait(6100);
        rig.assert_at_rest();
    }
}

/// The pill and the page put the name into "Could not open {}", so nothing else may stand there.
#[test]
fn a_microphone_that_closes_at_once_has_no_made_up_name() {
    let mut rig = Rig::new();
    rig.down();
    rig.wait(100).input(Input::CaptureEnded { id: 100, voiced_secs: 0.0, total_secs: 0.0, peak: 0.0 });
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::MicUnavailable(String::new())));
    rig.down();
    rig.wait(4000);
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::MicUnavailable(String::new())), "it never opened");
}

// --- where the text goes

#[test]
fn text_is_held_when_it_cannot_be_typed_there() {
    let cases = [
        (Target { elevated: true, ..chat() }, text_box(), HoldReason::Elevated),
        (Target { hwnd: 0, ..Target::default() }, Field::default(), HoldReason::NoTextField),
        (chat(), Field { state: FieldState::Password, ..text_box() }, HoldReason::Password),
        (chat(), Field { state: FieldState::ReadOnly, ..text_box() }, HoldReason::ReadOnly),
        (chat(), Field { state: FieldState::NotText, ..text_box() }, HoldReason::NoTextField),
    ];
    for (target, field, reason) in cases {
        let mut rig = Rig::new();
        let id = rig.begin_in(target, field);
        assert_eq!(
            rig.pill.message,
            PillMessage::Hold(reason),
            "R42: said while there is still time to click elsewhere"
        );
        rig.talk(id, 1000).up().end_capture(id).answer(id, SENTENCE);
        assert!(rig.typed_texts().is_empty(), "{reason:?}");
        assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Held, PillMessage::Hold(reason)));
        assert_eq!(rig.pill.preview, SENTENCE);
        assert_eq!(rig.row(id).outcome, Some(InsertOutcome::Held(reason)));
        assert_eq!((rig.row(id).status, rig.row(id).text), (Some(RowStatus::Ok), Some(SENTENCE.into())));

        rig.wait(20_000).click(PillButton::InsertHere).see(Target { hwnd: 77, ..chat() }, text_box());
        let (operation, text, hwnd) = rig.sent().expect("typed on request");
        assert_eq!((text.as_str(), hwnd), (SENTENCE, 77), "wherever the caret is now");
        rig.typed(operation);
        assert_eq!(rig.row(id).outcome, Some(InsertOutcome::Verified), "the row knows");
        assert!(rig.row(operation).status.is_none(), "the operation is no row of its own");
        rig.wait(1700);
        rig.assert_at_rest();
    }
}

#[test]
fn r3_a_silent_app_is_no_reason_to_refuse() {
    let mut rig = Rig::new();
    let id = rig.begin_in(chat(), Field::default());
    rig.talk(id, 900).up().end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);

    let mut hung = Rig::new();
    hung.down();
    let id = hung.newest();
    hung.wait(80).input(Input::CaptureStarted { id, mic: "m".into() });
    assert_eq!(hung.pill.phase, PillPhase::Listening, "the context delays nothing");
    hung.talk(id, 900).up().end_capture(id).answer(id, SENTENCE);
    assert_eq!(hung.typed_texts().len(), 1, "typed at the caret even though the app never answered");
}

#[test]
fn context_that_arrives_after_the_release_still_counts() {
    let mut rig = Rig::new();
    rig.down();
    let id = rig.newest();
    rig.input(Input::CaptureStarted { id, mic: "m".into() }).talk(id, 900).up().end_capture(id);
    rig.input(Input::ContextReady { id, target: Target { elevated: true, ..chat() }, field: text_box() });
    rig.answer(id, SENTENCE);
    assert_eq!(rig.pill.message, PillMessage::Hold(HoldReason::Elevated));
}

#[test]
fn the_look_at_key_up_decides_where_the_text_goes() {
    let mut rig = Rig::new();
    let id = rig.begin_in(chat(), Field { state: FieldState::NotText, ..Field::default() });
    assert_eq!(rig.pill.message, PillMessage::Hold(HoldReason::NoTextField));
    // Hands-free: the user clicks into the mail they wanted while still talking.
    let mail = Target { hwnd: 31, exe: "olk.exe".into(), label: "Outlook".into(), kind: AppKind::Email, ..chat() };
    rig.up().talk(id, 1500).down().up().see(mail, text_box());
    assert_eq!(rig.pill.target, "Outlook");
    assert!(rig.did(|e| matches!(e, Effect::EngineContext { target: Some(t), .. } if t.exe == "olk.exe")));
    rig.end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.sent().map(|sent| sent.2), Some(31));
}

#[test]
fn a_look_that_sees_less_does_not_erase_what_was_known() {
    let password = Field { state: FieldState::Password, ..Field::default() };
    let nothing_focused = Target::default();
    let own = Target { hwnd: 50, kind: AppKind::Own, exe: "kalam.exe".into(), ..chat() };
    for (first, target, field, hwnd) in [
        (text_box(), chat(), Field::default(), Some(11)),
        (text_box(), nothing_focused, Field::default(), Some(11)),
        (text_box(), own, Field::default(), Some(11)),
        (password.clone(), chat(), Field::default(), None),
        (password, chat(), Field { runtime_id: vec![8], ..Field::default() }, Some(11)),
    ] {
        let mut rig = Rig::new();
        let id = rig.begin_in(chat(), first.clone());
        rig.talk(id, 900).up().see(target.clone(), field).end_capture(id).answer(id, SENTENCE);
        assert_eq!(rig.sent().map(|sent| sent.2), hwnd, "{:?} then {:?}", first.state, target.exe);
    }
}

#[test]
fn a_look_that_is_older_than_the_last_insert_is_brought_up_to_date() {
    let mut rig = Rig::new();
    let (a, b) = (rig.speak(), rig.speak());
    rig.answer(a, "Hello there.").typed(a);
    // Asked for at the key-up of b, answered from before a was typed.
    rig.input(Input::ContextReady { id: b, target: chat(), field: text_box() }).answer(b, "How are you?");
    let before = rig.last.iter().find_map(|e| match e {
        Effect::Insert { field, .. } => field.before.clone(),
        _ => None,
    });
    assert_eq!(before.as_deref(), Some("Hello there."));
}

#[test]
fn a_locked_screen_is_not_looked_at() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 900).input(Input::Interrupted);
    assert!(!rig.did(|e| matches!(e, Effect::ReadContext { .. })));
}

#[test]
fn new_ways_to_fail_are_held_like_the_others() {
    for reason in [HoldReason::TargetBusy, HoldReason::UserMovedOn, HoldReason::ModifiersHeld] {
        let mut rig = Rig::new();
        let id = rig.speak();
        rig.answer(id, SENTENCE).input(Input::Inserted { id, outcome: InsertOutcome::Held(reason), ms: 900.0 });
        assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Held, PillMessage::Hold(reason)));
        assert!(rig.pill.buttons.contains(&PillButton::InsertHere) && rig.pill.preview == SENTENCE);
    }
}

#[test]
fn the_worker_is_told_how_to_type() {
    let rule = AppRule { exe: "whatsapp.exe".into(), method: Some(InsertMethod::Type), ..AppRule::default() };
    let with_rule = Settings { app_rules: vec![rule], ..settings() };
    let paste = Settings { insert_method: InsertMethod::Paste, ..settings() };
    for (settings, expected) in
        [(settings(), InsertMethod::Auto), (with_rule, InsertMethod::Type), (paste, InsertMethod::Paste)]
    {
        let mut rig = Rig::with(settings);
        let id = rig.speak();
        rig.answer(id, SENTENCE);
        assert!(rig.did(|e| matches!(e, Effect::Insert { method, .. } if *method == expected)), "{expected:?}");
    }
}

#[test]
fn r2_a_window_that_is_gone_leaves_the_text_one_click_away() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.answer(id, SENTENCE);
    rig.input(Input::Inserted { id, outcome: InsertOutcome::Held(HoldReason::TargetGone), ms: 500.0 });
    assert_eq!((rig.pill.phase, rig.pill.preview.as_str()), (PillPhase::Held, SENTENCE));
    rig.click(PillButton::Copy);
    assert!(rig.did(|e| matches!(e, Effect::CopyToClipboard { text } if text == SENTENCE)));
    assert_eq!(rig.pill.message, PillMessage::Copied);
}

#[test]
fn a_held_text_waits_a_minute_and_a_new_dictation_does_not_drop_it() {
    let mut rig = Rig::new();
    let a = rig.begin_in(chat(), Field { state: FieldState::NotText, ..Field::default() });
    rig.talk(a, 900).up().end_capture(a).answer(a, SENTENCE).wait(10_000);
    let b = rig.speak();
    assert_eq!(rig.pill.phase, PillPhase::Working, "the newest thing is on top");
    rig.answer(b, SECOND).typed(b);
    assert_eq!(rig.pill.phase, PillPhase::Done);
    rig.wait(1700);
    assert_eq!(
        (rig.pill.phase, rig.pill.preview.as_str()),
        (PillPhase::Held, SENTENCE),
        "and then the held text again"
    );
    rig.wait(49_000);
    assert_eq!(rig.pill.phase, PillPhase::Held);
    rig.wait(1500);
    rig.assert_at_rest();
}

#[test]
fn dismiss_closes_a_message() {
    let mut rig = Rig::new();
    let id = rig.begin_in(chat(), Field { state: FieldState::Password, ..Field::default() });
    rig.talk(id, 900).up().end_capture(id).answer(id, SENTENCE).click(PillButton::Dismiss);
    rig.assert_at_rest();
}

#[test]
fn copy_only_copies() {
    let by_setting = Settings { insert_method: InsertMethod::CopyOnly, ..settings() };
    let rule = AppRule { exe: "WhatsApp.exe".into(), method: Some(InsertMethod::CopyOnly), ..AppRule::default() };
    let by_rule = Settings { app_rules: vec![rule], ..settings() };
    for settings in [by_setting, by_rule] {
        let mut rig = Rig::with(settings);
        let id = rig.speak();
        rig.answer(id, SENTENCE);
        assert!(rig.typed_texts().is_empty());
        assert!(rig.did(|e| matches!(e, Effect::CopyToClipboard { text } if text == SENTENCE)));
        assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Done, PillMessage::Copied));
        assert_eq!(rig.row(id).outcome, Some(InsertOutcome::Held(HoldReason::CopyOnly)));
        rig.wait(1700);
        rig.assert_at_rest();
    }
}

#[test]
fn kalams_own_window_gets_text_in_its_boxes_and_a_copy_otherwise() {
    let own = Target { kind: AppKind::Own, exe: "kalam.exe".into(), ..chat() };
    let mut rig = Rig::new();
    let id = rig.begin_in(own.clone(), Field { state: FieldState::Unknown, ..Field::default() });
    rig.talk(id, 900).up().end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.pill.message, PillMessage::Copied);
    let id = rig.begin_in(own, text_box());
    rig.talk(id, 900).up().end_capture(id).answer(id, SECOND);
    assert_eq!(rig.typed_texts().len(), 1);
}

#[test]
fn an_app_rule_can_change_the_mode() {
    let rule = AppRule { exe: "whatsapp.exe".into(), mode: Some(Mode::Exact), ..AppRule::default() };
    let mut rig = Rig::with(Settings { app_rules: vec![rule], app_context: false, ..settings() });
    let id = rig.begin();
    let told = rig.all.iter().any(
        |e| matches!(e, Effect::EngineContext { id: i, kind: JobKind::Dictate(Mode::Exact), target: None } if *i == id),
    );
    assert!(told, "the engine hears about the mode, but not about the app: that setting is off");
    assert_eq!(rig.pill.mode, Mode::Exact);
}

#[test]
fn the_app_name_stays_here_when_the_setting_is_off() {
    let mut rig = Rig::with(Settings { app_context: false, ..settings() });
    let id = rig.speak();
    rig.wait(5000).click(PillButton::Retry);
    let leaks = rig.count(|e| {
        matches!(
            e,
            Effect::EngineBegin { target: Some(_), .. }
                | Effect::EngineContext { .. }
                | Effect::EngineRetry { target: Some(_), .. }
        )
    });
    assert_eq!(leaks, 0);
    assert_eq!(rig.count(retries(id)), 1);
}

#[test]
fn r24_nothing_is_typed_while_a_combination_is_held_for_talking() {
    let mut rig = Rig::with(Settings { hotkey: "ctrl+space".into(), ..settings() });
    let a = rig.speak();
    let b = rig.begin();
    rig.talk(b, 800).answer(a, SENTENCE);
    assert!(rig.typed_texts().is_empty(), "Ctrl is down: this would arrive as shortcuts");
    rig.up();
    assert_eq!(rig.typed_texts(), [(a, SENTENCE.to_string())], "typed the moment the key is up");
}

// --- paste last, undo cleanup

#[test]
fn r5_paste_last_works_anywhere() {
    let mut rig = Rig::new();
    let paste = Input::HotkeyDown(HotkeyId::PasteLast);
    rig.input(paste.clone());
    assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Notice, PillMessage::NothingYet));
    rig.input(Input::HotkeyUp(HotkeyId::PasteLast)).wait(6100);

    let id = rig.speak();
    rig.answer(id, SENTENCE).typed(id).wait(5000).input(paste.clone()).see(chat(), text_box());
    for _ in 0..10 {
        rig.wait(40).input(paste.clone());
    }
    let texts = rig.typed_texts();
    assert_eq!(texts.len(), 2, "a held key pastes once");
    assert_eq!(texts[1].1, SENTENCE);
    assert_ne!(texts[1].0, id, "its own operation, so answers cannot be confused");
    let rows_before = rig.count(|e| matches!(e, Effect::Save(_)));
    rig.typed(texts[1].0);
    assert_eq!(rig.pill.phase, PillPhase::Done);
    assert_eq!(rig.count(|e| matches!(e, Effect::Save(_))), rows_before, "pasting again is no new dictation");
}

#[test]
fn pasting_looks_first_and_never_types_into_a_password() {
    let mut rig = Rig::new();
    rig.brain.set_last_text(SENTENCE.into());
    let paste = |rig: &mut Rig| {
        rig.input(Input::HotkeyDown(HotkeyId::PasteLast)).input(Input::HotkeyUp(HotkeyId::PasteLast));
    };
    paste(&mut rig);
    assert!(rig.typed_texts().is_empty(), "looks first");
    rig.wait(300);
    let (id, _, hwnd) = rig.sent().expect("an app that does not answer is not waited for");
    assert_eq!(hwnd, 0);
    rig.typed(id).wait(2000);

    rig.input(Input::HotkeyDown(HotkeyId::PasteLast));
    rig.see(chat(), Field { state: FieldState::Password, ..Field::default() });
    assert_eq!((rig.sent(), rig.pill.message.clone()), (None, PillMessage::Hold(HoldReason::Password)));
    let own = Target { kind: AppKind::Own, ..chat() };
    rig.click(PillButton::InsertHere).see(own, Field::default());
    assert_eq!((rig.sent(), rig.pill.message.clone()), (None, PillMessage::Hold(HoldReason::NoTextField)));
    rig.click(PillButton::InsertHere).see(chat(), text_box());
    assert_eq!(rig.sent().map(|sent| sent.1), Some(SENTENCE.into()), "the third place works");
}

#[test]
fn paste_works_for_people_who_chose_copy_only() {
    let mut rig = Rig::with(Settings { insert_method: InsertMethod::CopyOnly, ..settings() });
    rig.brain.set_last_text(SENTENCE.into());
    rig.input(Input::HotkeyDown(HotkeyId::PasteLast)).see(chat(), text_box());
    assert!(rig.did(|e| matches!(e, Effect::Insert { method: InsertMethod::Auto, .. })));
}

#[test]
fn paste_last_works_right_after_a_restart() {
    let mut rig = Rig::new();
    rig.brain.set_last_text(SENTENCE.into());
    rig.input(Input::HotkeyDown(HotkeyId::PasteLast)).see(chat(), text_box());
    assert_eq!(rig.typed_texts().len(), 1);
}

#[test]
fn paste_last_means_the_newest_text_even_if_it_was_not_typed() {
    let mut rig = Rig::new();
    let a = rig.speak();
    let b = rig.begin_in(chat(), Field { state: FieldState::NotText, ..Field::default() });
    rig.talk(b, 900).up().end_capture(b).answer(b, SECOND).answer(a, SENTENCE).typed(a);
    assert_eq!(rig.row(b).outcome, Some(InsertOutcome::Held(HoldReason::NoTextField)));
    rig.input(Input::HotkeyDown(HotkeyId::PasteLast)).see(chat(), text_box());
    assert_eq!(rig.typed_texts().last().map(|t| t.1.clone()), Some(SECOND.into()));
}

#[test]
fn r38_undo_cleanup_swaps_to_the_literal_words_and_back() {
    let mut rig = Rig::new();
    let id = rig.speak();
    let literal = "ابعت الفاتورة لا قصدي العقد للعميل النهارده";
    let clean = "ابعت العقد للعميل النهارده";
    let result = Transcript { literal: Some(literal.into()), ..transcript(clean) };
    rig.wait(300).input(Input::Transcribed { id, result }).typed(id);
    assert!(rig.pill.buttons.contains(&PillButton::UndoCleanup));
    rig.wait(3000);
    assert!(rig.pill.buttons.contains(&PillButton::UndoCleanup), "still there when the message is gone");

    let swap = |rig: &mut Rig| {
        rig.click(PillButton::UndoCleanup);
        let swap = rig.last.iter().find_map(|e| match e {
            Effect::Replace { id, old, text, target, .. } => Some((*id, old.clone(), text.clone(), target.hwnd)),
            _ => None,
        });
        let (operation, old, new, hwnd) = swap.expect("swapped");
        assert_eq!(hwnd, 11, "at the same place");
        rig.typed(operation);
        (old.trim().to_string(), new.trim().to_string())
    };
    assert_eq!(swap(&mut rig), (clean.to_string(), literal.to_string()));
    rig.wait(2000).input(Input::HotkeyDown(HotkeyId::PasteLast)).see(chat(), text_box());
    assert_eq!(
        rig.typed_texts().last().map(|t| t.1.clone()),
        Some(literal.into()),
        "paste last gives the wording chosen"
    );
    let paste = rig.typed_texts().last().map(|t| t.0).unwrap_or_default();
    rig.typed(paste);
    rig.click(PillButton::UndoCleanup);
    assert!(rig.did(|e| matches!(e, Effect::Replace { old, text, .. } if old == literal && text == clean)));
}

#[test]
fn no_undo_without_another_wording() {
    let mut rig = Rig::new();
    let id = rig.speak();
    let result = Transcript { literal: Some(SENTENCE.into()), ..transcript(SENTENCE) };
    rig.input(Input::Transcribed { id, result }).typed(id);
    assert!(!rig.pill.buttons.contains(&PillButton::UndoCleanup));
    rig.click(PillButton::UndoCleanup);
    assert!(!rig.did(|e| matches!(e, Effect::Replace { .. })));
}

#[test]
fn a_swap_that_did_not_work_keeps_the_literal_words_at_hand() {
    let mut rig = Rig::new();
    let id = rig.speak();
    let result = Transcript { literal: Some(SECOND.into()), ..transcript(SENTENCE) };
    rig.input(Input::Transcribed { id, result }).typed(id).click(PillButton::UndoCleanup);
    let operation = rig.last.iter().find_map(|e| match e {
        Effect::Replace { id, .. } => Some(*id),
        _ => None,
    });
    let held = InsertOutcome::Held(HoldReason::Error);
    rig.input(Input::Inserted { id: operation.expect("swapped"), outcome: held, ms: 9.0 });
    assert_eq!((rig.pill.phase, rig.pill.preview.as_str()), (PillPhase::Held, SECOND));
    assert_eq!(rig.row(id).outcome, Some(InsertOutcome::Verified), "the first insert is still what the row says");
}

// --- voice edit

fn edit(rig: &mut Rig, selection: Option<&str>) -> JobId {
    rig.input(Input::HotkeyDown(HotkeyId::EditSelection));
    let id = rig.newest();
    assert!(!rig.did(|e| matches!(e, Effect::StartCapture { .. })), "the selection is read first");
    let field = Field { selection: selection.map(String::from), ..text_box() };
    rig.wait(30).input(Input::ContextReady { id, target: chat(), field });
    id
}

#[test]
fn a_voice_edit_replaces_the_selection() {
    let mut rig = Rig::new();
    let id = edit(&mut rig, Some("يرجى العلم بأن الاجتماع قد تأجل"));
    let began = rig.last.iter().any(|e| {
        matches!(e, Effect::EngineBegin { kind: JobKind::EditSelection, source_text: Some(s), .. } if s.contains("الاجتماع"))
    });
    assert!(began && rig.did(|e| matches!(e, Effect::StartCapture { .. })));
    assert!(rig.pill.editing);
    rig.input(Input::CaptureStarted { id, mic: "m".into() }).talk(id, 900);
    rig.input(Input::HotkeyUp(HotkeyId::EditSelection)).end_capture(id).answer(id, "الميتنج اتأجل");
    assert!(rig.did(|e| matches!(e, Effect::Insert { replace_selection: true, text, .. } if text == "الميتنج اتأجل")));
    rig.typed(id).click(PillButton::UndoCleanup);
    let back = "يرجى العلم بأن الاجتماع قد تأجل";
    assert!(rig.did(|e| matches!(e, Effect::Replace { text, .. } if text == back)), "R51: the original comes back");
}

#[test]
fn a_voice_edit_stays_with_its_selection() {
    let run = |target: Target, selection: Option<&str>| {
        let mut rig = Rig::new();
        let id = edit(&mut rig, Some("النص الأصلي"));
        rig.input(Input::CaptureStarted { id, mic: "m".into() }).talk(id, 900);
        rig.input(Input::HotkeyUp(HotkeyId::EditSelection));
        rig.see(target, Field { selection: selection.map(String::from), ..text_box() });
        rig.end_capture(id).answer(id, "النص الجديد");
        rig
    };
    let elsewhere = Target { hwnd: 90, ..chat() };
    assert_eq!(run(chat(), Some("النص الأصلي")).sent().map(|s| s.2), Some(11));
    assert_eq!(run(chat(), None).sent().map(|s| s.2), Some(11), "the app does not say: assume it is still there");
    assert_eq!(run(elsewhere, Some("")).sent().map(|s| s.2), Some(11), "the edit belongs to the first window");
    for moved in ["", "نص تاني خالص"] {
        let rig = run(chat(), Some(moved));
        assert!(rig.typed_texts().is_empty(), "it would replace or split something else");
        assert_eq!((rig.pill.phase, rig.pill.preview.as_str()), (PillPhase::Held, "النص الجديد"));
    }
}

#[test]
fn a_voice_edit_without_a_selection_says_so_and_records_nothing() {
    for selection in [None, Some(""), Some("  \n")] {
        let mut rig = Rig::new();
        let id = edit(&mut rig, selection);
        assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Notice, PillMessage::NoSelection));
        assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 0);
        assert!(rig.row(id).status.is_none(), "nothing happened, so there is no row");
        rig.wait(6100);
        rig.assert_at_rest();
    }
    let mut hung = Rig::new();
    hung.input(Input::HotkeyDown(HotkeyId::EditSelection)).wait(1400);
    assert_eq!(hung.pill.message, PillMessage::NoSelection, "an app that never answers counts as no selection");
}

#[test]
fn only_the_start_of_a_voice_edit_may_copy_the_selection() {
    let looks = |rig: &Rig| -> Vec<bool> {
        let look = |e: &Effect| match e {
            Effect::ReadContext { selection, .. } => Some(*selection),
            _ => None,
        };
        rig.all.iter().filter_map(look).collect()
    };
    let mut dictation = Rig::new();
    let id = dictation.speak();
    dictation.answer(id, SENTENCE).typed(id).input(Input::HotkeyDown(HotkeyId::PasteLast));
    assert_eq!(looks(&dictation), [false, false, false], "key-down, key-up, paste last");

    let mut slow = Rig::new();
    slow.input(Input::HotkeyDown(HotkeyId::EditSelection)).wait(1000);
    let id = slow.newest();
    let field = Field { selection: Some("الاجتماع اتأجل".into()), ..text_box() };
    slow.input(Input::ContextReady { id, target: chat(), field });
    assert!(slow.did(|e| matches!(e, Effect::StartCapture { .. })), "copying took a whole second");
    slow.talk(id, 900).input(Input::HotkeyUp(HotkeyId::EditSelection));
    // This app never tells its selection, so the second look does not know it.
    slow.see(chat(), text_box()).end_capture(id).answer(id, "الميتنج اتأجل");
    assert!(slow.did(|e| matches!(e, Effect::Insert { replace_selection: true, .. })));
    assert_eq!(looks(&slow), [true, false]);
}

#[test]
fn letting_go_of_the_edit_key_before_the_selection_is_known_ends_it() {
    let mut rig = Rig::new();
    rig.input(Input::HotkeyDown(HotkeyId::EditSelection)).wait(500).input(Input::HotkeyUp(HotkeyId::EditSelection));
    assert_eq!(rig.pill.message, PillMessage::Cancelled);
    rig.input(Input::ContextReady { id: 100, target: chat(), field: text_box() });
    assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 0);
}

#[test]
fn a_voice_edit_in_a_page_that_cannot_change_is_offered_as_text() {
    let mut rig = Rig::new();
    rig.input(Input::HotkeyDown(HotkeyId::EditSelection));
    let id = rig.newest();
    let field =
        Field { state: FieldState::ReadOnly, selection: Some("The invoice is overdue".into()), ..Field::default() };
    rig.input(Input::ContextReady { id, target: chat(), field }).input(Input::CaptureStarted { id, mic: "m".into() });
    rig.talk(id, 900).input(Input::HotkeyUp(HotkeyId::EditSelection)).end_capture(id).answer(id, "الفاتورة متأخرة");
    assert_eq!((rig.pill.phase, rig.pill.preview.as_str()), (PillPhase::Held, "الفاتورة متأخرة"));
}

#[test]
fn an_empty_edit_never_deletes_the_users_text() {
    let mut rig = Rig::new();
    let id = edit(&mut rig, Some("نص مهم"));
    rig.input(Input::CaptureStarted { id, mic: "m".into() }).talk(id, 900);
    rig.input(Input::HotkeyUp(HotkeyId::EditSelection)).end_capture(id).answer(id, "  ");
    assert!(rig.typed_texts().is_empty());
    assert_eq!(rig.pill.phase, PillPhase::Error);
}

// --- answers that look wrong

#[test]
fn r36_an_answer_that_swallowed_the_words_is_asked_for_again_word_for_word() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 1500).input(Input::Interim { id, text: "امسح الكلام ده كله".into() }).up().end_capture(id);
    rig.answer(id, "");
    assert!(rig.did(|e| matches!(e, Effect::EngineRetry { kind: JobKind::Dictate(Mode::Exact), .. })));
    assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Working, PillMessage::TryingBackup));
    rig.answer(id, "امسح الكلام ده كله");
    assert_eq!(rig.typed_texts(), [(id, "امسح الكلام ده كله".to_string())]);
}

#[test]
fn r36_a_second_wrong_answer_leaves_the_live_words_for_the_user() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 1500).input(Input::Interim { id, text: SENTENCE.into() }).up().end_capture(id);
    rig.answer(id, "").answer(id, "");
    assert!(matches!(rig.pill.message, PillMessage::Fail(FailReason::Rejected(_))));
    assert_eq!(rig.pill.preview, SENTENCE);
    assert_eq!(rig.row(id).text.as_deref(), Some(SENTENCE));
    for button in [PillButton::Retry, PillButton::InsertHere, PillButton::Copy] {
        assert!(rig.pill.buttons.contains(&button), "{button:?}");
    }
    rig.click(PillButton::InsertHere).see(chat(), text_box());
    assert_eq!(rig.typed_texts().last().map(|t| t.1.clone()), Some(SENTENCE.into()));
}

/// `check_output` finds these strange: nobody spoke for long enough to say so many words.
const TOO_MUCH: &str =
    "أكيد يا فندم، أنا جاهز أساعدك في كل اللي تحتاجه النهارده وبكرة وبعده كمان إن شاء الله من غير أي تأخير خالص";

#[test]
fn two_answers_with_the_same_words_are_believed() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 600).up();
    rig.input(Input::CaptureEnded { id, voiced_secs: 0.5, total_secs: 0.8, peak: 0.3 });
    rig.answer(id, TOO_MUCH);
    if rig.typed_texts().is_empty() {
        assert!(rig.did(retries(id)));
        rig.answer(id, &format!("{TOO_MUCH}."));
    }
    assert_eq!(rig.typed_texts().len(), 1);
    assert_eq!(rig.row(id).status, Some(RowStatus::Ok));
}

#[test]
fn an_engine_that_gives_up_while_the_user_talks_gets_the_whole_clip_later() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 500).input(Input::TranscribeFailed { id, reason: FailReason::Offline });
    assert_eq!(rig.pill.phase, PillPhase::Listening, "the recording goes on");
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::Offline));
    rig.talk(id, 1500).up().end_capture(id);
    assert!(rig.did(retries(id)));
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);

    let mut bad_key = Rig::new();
    let id = bad_key.begin();
    bad_key.input(Input::TranscribeFailed { id, reason: FailReason::BadApiKey }).talk(id, 900).up().end_capture(id);
    assert_eq!(bad_key.pill.message, PillMessage::Fail(FailReason::BadApiKey));
    assert!(bad_key.pill.buttons.contains(&PillButton::Retry), "the audio waits for a good key");
    bad_key.click(PillButton::OpenWindow);
    assert!(bad_key.did(|e| matches!(e, Effect::OpenWindow { page } if page == "settings")));
}

#[test]
fn a_late_answer_is_offered_not_typed() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.wait(4500);
    assert_eq!(rig.pill.phase, PillPhase::Error);
    rig.answer(id, SENTENCE);
    assert!(rig.typed_texts().is_empty());
    assert_eq!((rig.pill.phase, rig.pill.preview.as_str()), (PillPhase::Held, SENTENCE));
    assert_eq!(rig.row(id).status, Some(RowStatus::Ok));
}

#[test]
fn repeated_messages_change_nothing() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.answer(id, SENTENCE).answer(id, SECOND).typed(id).typed(id).answer(id, THIRD);
    rig.input(Input::TranscribeFailed { id, reason: FailReason::Timeout });
    rig.input(Input::CaptureStarted { id, mic: "m".into() });
    rig.input(Input::CaptureEnded { id, voiced_secs: 1.0, total_secs: 1.0, peak: 0.1 });
    assert_eq!(rig.typed_texts(), [(id, SENTENCE.to_string())]);
    assert_eq!(rig.row(id).text.as_deref(), Some(SENTENCE));
    assert_eq!(
        rig.count(|e| matches!(e, Effect::Save(row) if matches!(row.status, Some(s) if s != RowStatus::Pending))),
        1
    );
}

// --- offline and quota

#[test]
fn an_offline_moment_is_repaired_as_if_nothing_happened() {
    let mut rig = Rig::new();
    let (a, b) = (rig.speak(), rig.speak());
    for id in [a, b] {
        rig.wait(200).input(Input::TranscribeFailed { id, reason: FailReason::Offline });
        assert_eq!((rig.row(id).status, rig.row(id).error), (Some(RowStatus::Pending), Some(FailReason::Offline)));
    }
    assert_eq!((rig.pill.phase, rig.pill.message.clone()), (PillPhase::Notice, PillMessage::SavedOffline));
    rig.wait(9000).input(Input::NetworkBack);
    assert!(rig.did(retries(a)) && !rig.did(retries(b)), "one at a time, oldest first");
    rig.answer(a, SENTENCE);
    assert!(rig.did(retries(b)));
    rig.answer(b, SECOND).typed(a).typed(b);
    assert_eq!(rig.typed_texts().iter().map(|t| t.0).collect::<Vec<_>>(), [a, b]);
    rig.wait(1700);
    rig.assert_at_rest();
}

#[test]
fn after_a_long_offline_spell_nothing_is_typed_by_itself() {
    let mut rig = Rig::new();
    let (a, b) = (rig.speak(), rig.speak());
    for id in [a, b] {
        rig.input(Input::TranscribeFailed { id, reason: FailReason::Offline });
    }
    rig.wait(600_000);
    rig.assert_at_rest();
    rig.input(Input::NetworkBack).answer(a, SENTENCE).answer(b, SECOND);
    assert!(rig.typed_texts().is_empty(), "ten minutes later the user is somewhere else");
    assert_eq!((rig.row(a).status, rig.row(b).status), (Some(RowStatus::Ok), Some(RowStatus::Ok)));
    assert_eq!((rig.pill.phase, rig.pill.preview.as_str()), (PillPhase::Held, SECOND), "the newest one is offered");
}

#[test]
fn a_network_that_is_not_really_back_does_not_loop() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.input(Input::TranscribeFailed { id, reason: FailReason::Offline });
    for _ in 0..5 {
        rig.wait(10_000).input(Input::NetworkBack);
        rig.wait(100).input(Input::TranscribeFailed { id, reason: FailReason::Offline });
        assert!(!rig.did(retries(id)), "waits for the next news about the network");
    }
    assert_eq!(rig.count(retries(id)), 5);
    assert_eq!(rig.row(id).status, Some(RowStatus::Pending));
    rig.wait(7000);
    rig.assert_at_rest();
}

#[test]
fn r48_a_used_up_quota_is_retried_when_an_engine_works_again() {
    let mut rig = Rig::new();
    let a = rig.speak();
    rig.input(Input::TranscribeFailed { id: a, reason: FailReason::RateLimited(30_000) });
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::RateLimited(30_000)));
    assert_eq!(rig.row(a).status, Some(RowStatus::Pending));
    rig.wait(60_000);
    let b = rig.speak();
    rig.answer(b, SECOND);
    assert!(rig.did(retries(a)));
    rig.typed(b).answer(a, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1, "the old one goes to the history only");
    assert_eq!((rig.row(a).status, rig.row(a).text), (Some(RowStatus::Ok), Some(SENTENCE.into())));
    rig.input(Input::HotkeyDown(HotkeyId::PasteLast)).see(chat(), text_box());
    assert!(rig.typed_texts().last().is_some_and(|t| t.1 == SECOND), "and does not become 'the last text'");
}

#[test]
fn r48_a_short_rate_limit_is_waited_out_a_few_times() {
    let mut rig = Rig::new();
    let id = rig.speak();
    let limited = Input::TranscribeFailed { id, reason: FailReason::RateLimited(12) };
    rig.input(limited.clone()).wait(11_900);
    assert_eq!(rig.count(retries(id)), 0);
    rig.wait(200);
    assert_eq!(rig.count(retries(id)), 1);
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1, "seconds later the user is still there");

    let mut stubborn = Rig::new();
    let id = stubborn.speak();
    for _ in 0..10 {
        stubborn.input(limited.clone()).wait(20_000);
    }
    assert_eq!(stubborn.count(retries(id)), 3, "then it waits for a better moment");
    stubborn.assert_at_rest();
    let mut whole_day = Rig::new();
    whole_day.speak();
    whole_day.input(Input::TranscribeFailed { id, reason: FailReason::RateLimited(30_000) }).wait(6100);
    whole_day.assert_at_rest();
}

#[test]
fn r15_rows_left_by_a_crash_are_finished_quietly() {
    let mut rig = Rig::new();
    for id in [41, 42, 43] {
        rig.input(Input::RetryRow { id, kind: JobKind::Dictate(Mode::Smart) });
    }
    assert_eq!(rig.count(|e| matches!(e, Effect::EngineRetry { .. })), 1, "one at a time");
    assert_eq!((rig.pill.phase, rig.pill.queued), (PillPhase::Idle, 1));
    rig.answer(41, SENTENCE);
    rig.wait(100).input(Input::TranscribeFailed { id: 42, reason: FailReason::Server("503".into()) });
    rig.answer(43, THIRD);
    assert_eq!(
        [41, 42, 43].map(|id| rig.row(id).status),
        [Some(RowStatus::Ok), Some(RowStatus::Failed), Some(RowStatus::Ok)]
    );
    assert!(rig.typed_texts().is_empty());
    rig.assert_at_rest();
    rig.input(Input::HotkeyDown(HotkeyId::Dictate));
    assert_eq!(rig.newest(), 100);
}

#[test]
fn a_long_recording_from_the_history_gets_time_and_a_fair_look() {
    let mut rig = Rig::new();
    rig.input(Input::RetryRow { id: 41, kind: JobKind::Dictate(Mode::Smart) }).wait(100_000);
    let long = "النهارده راجعنا الحسابات مع العميل واتفقنا على ميعاد التسليم الجديد، وبعدين كلمت أحمد عشان يبعت \
        الـ invoice بتاع شهر نوفمبر قبل ما المكتب يقفل. منى قالت إن البنك طلب ورق زيادة، فلازم نجهز صورة السجل التجاري \
        والبطاقة الضريبية ونبعتهم بكرة الصبح. وآخر حاجة، فكرني أراجع الـ trial balance مع الفريق يوم الأحد.";
    assert_eq!(rig.row(41).status, Some(RowStatus::Pending), "twenty minutes of speech take their time");
    rig.answer(41, long);
    assert_eq!((rig.row(41).status, rig.row(41).error), (Some(RowStatus::Ok), None));
    assert_eq!(rig.count(retries(41)), 1, "nobody knows how long the speech was, so length proves nothing");

    let mut silent = Rig::new();
    silent.input(Input::RetryRow { id: 41, kind: JobKind::Dictate(Mode::Smart) }).answer(41, "");
    assert_eq!(silent.row(41).status, Some(RowStatus::Empty));
}

#[test]
fn retry_on_the_history_page_only_changes_the_row() {
    let mut rig = Rig::new();
    let id = rig.speak();
    rig.wait(11_000);
    rig.assert_at_rest();
    rig.input(Input::RetryRow { id, kind: JobKind::Dictate(Mode::Smart) });
    assert!(rig.did(retries(id)));
    rig.answer(id, SENTENCE);
    assert_eq!(rig.row(id).status, Some(RowStatus::Ok));
    assert!(rig.typed_texts().is_empty());
    rig.input(Input::RetryRow { id, kind: JobKind::Dictate(Mode::Smart) });
    rig.wait(100).input(Input::TranscribeFailed { id, reason: FailReason::BadApiKey });
    assert_eq!((rig.row(id).status, rig.row(id).text), (Some(RowStatus::Ok), Some(SENTENCE.into())), "not made worse");
}

#[test]
fn an_old_voice_edit_is_retried_as_plain_words() {
    let mut rig = Rig::new();
    rig.input(Input::RetryRow { id: 7, kind: JobKind::EditSelection });
    assert!(rig.did(|e| matches!(e, Effect::EngineRetry { id: 7, kind: JobKind::Dictate(Mode::Exact), .. })));
}

// --- limits and interruptions

#[test]
fn r18_warns_a_minute_before_the_limit_and_then_finishes_normally() {
    let mut rig = Rig::with(Settings { max_minutes: 20, ..settings() });
    let id = rig.begin();
    rig.up();
    for _ in 0..18 * 60 + 59 {
        rig.ms += 1000;
        rig.input(Input::Level { id, level: 0.5, voiced: true });
    }
    rig.input(Input::Tick);
    assert_eq!(rig.pill.message, PillMessage::None);
    rig.talk(id, 1000);
    assert_eq!(rig.pill.message, PillMessage::LimitSoon(60));
    rig.talk(id, 30_000);
    assert_eq!(rig.pill.message, PillMessage::LimitSoon(30));
    rig.talk(id, 30_000);
    assert!(rig.count(wants_stop(id)) == 1);
    assert_eq!(rig.pill.phase, PillPhase::Working);
    rig.end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);
}

#[test]
fn silly_limits_do_not_break_recording() {
    for (minutes, runs_for) in [(0, 59_000), (1, 59_000), (u32::MAX, 600_000)] {
        let mut rig = Rig::with(Settings { max_minutes: minutes, ..settings() });
        let id = rig.begin();
        rig.up().hear(id, runs_for, 0.4, true);
        assert_eq!(rig.pill.phase, PillPhase::Listening, "{minutes} minutes");
    }
}

#[test]
fn r21_locking_the_pc_keeps_and_transcribes_what_was_said() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 1500).input(Input::Interrupted);
    assert!(rig.did(|e| matches!(e, Effect::StopCapture { tail, .. } if tail.is_zero())));
    rig.end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.row(id).text.as_deref(), Some(SENTENCE));
    // The key is still down behind the lock screen, and keeps repeating.
    rig.wait(100).down();
    assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 1);
    let mut idle = Rig::new();
    idle.input(Input::Interrupted);
    idle.assert_at_rest();
}

#[test]
fn a_microphone_unplugged_in_the_middle_keeps_the_first_half() {
    let mut rig = Rig::new();
    let id = rig.begin();
    rig.talk(id, 1500).input(Input::CaptureFailed { id, reason: FailReason::MicUnavailable("unplugged".into()) });
    assert!(rig.did(|e| matches!(e, Effect::EngineFinish { .. })));
    rig.answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1);
}

// --- settings and modes

#[test]
fn settings_changed_while_talking_are_for_the_next_dictation() {
    let mut rig = Rig::new();
    let id = rig.begin();
    let changed = Settings { mode: Mode::Exact, insert_method: InsertMethod::CopyOnly, ..settings() };
    rig.input(Input::SettingsChanged(Box::new(changed)));
    assert_eq!(rig.pill.mode, Mode::Smart);
    rig.talk(id, 900).up().end_capture(id).answer(id, SENTENCE);
    assert_eq!(rig.typed_texts().len(), 1, "this one is still typed");
    rig.typed(id).wait(1700);
    assert_eq!(rig.pill.mode, Mode::Exact);
    rig.down();
    assert!(rig.did(|e| matches!(e, Effect::EngineBegin { kind: JobKind::Dictate(Mode::Exact), .. })));
}

#[test]
fn next_mode_goes_round_and_is_saved() {
    let mut rig = Rig::new();
    let mut seen = vec![];
    for _ in 0..3 {
        rig.click(PillButton::NextMode);
        let patch = rig.last.iter().find_map(|e| match e {
            Effect::SaveSettings(patch) => Some(patch["mode"].as_str().unwrap_or_default().to_string()),
            _ => None,
        });
        seen.push((patch.unwrap_or_default(), rig.pill.mode));
    }
    let expected = [("exact", Mode::Exact), ("rewrite", Mode::Rewrite), ("smart", Mode::Smart)];
    assert_eq!(seen, expected.map(|(name, mode)| (name.to_string(), mode)));
}

#[test]
fn no_key_is_said_before_the_user_talks_for_nothing() {
    let mut rig = Rig::new();
    rig.input(Input::KeyMissing(true)).down();
    assert_eq!(rig.pill.message, PillMessage::Fail(FailReason::NoApiKey));
    assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 0);
    rig.click(PillButton::OpenWindow);
    assert!(rig.did(|e| matches!(e, Effect::OpenWindow { page } if page == "settings")));
    rig.up().input(Input::KeyMissing(false)).down();
    assert_eq!(rig.count(|e| matches!(e, Effect::StartCapture { .. })), 1);
}

#[test]
fn sounds_can_be_switched_off() {
    let mut rig = Rig::with(Settings { sounds: false, ..settings() });
    let id = rig.speak();
    rig.wait(5000);
    assert_eq!(rig.row(id).status, Some(RowStatus::Failed));
    assert_eq!(rig.count(|e| matches!(e, Effect::Sound(_))), 0);
}

#[test]
fn memory_does_not_grow_with_use() {
    let mut rig = Rig::new();
    for _ in 0..200 {
        let id = rig.speak();
        rig.answer(id, SENTENCE).typed(id);
    }
    assert!(rig.brain.jobs.len() <= REMEMBERED + 1, "{}", rig.brain.jobs.len());
    assert!(rig.brain.cards.len() <= 1);
}

#[test]
fn a_level_report_costs_next_to_nothing_and_says_nothing() {
    let mut rig = Rig::new();
    let id = rig.begin();
    let start = std::time::Instant::now();
    for i in 0..10_000u64 {
        let at = rig.now() + Duration::from_millis(i / 10);
        assert!(rig.brain.handle(at, Input::Level { id, level: 0.5, voiced: true }).is_empty());
    }
    let each = start.elapsed() / 10_000;
    println!("one level report: {each:?}");
    assert!(each < Duration::from_micros(500), "the UI thread has 5 ms: {each:?}");
}
