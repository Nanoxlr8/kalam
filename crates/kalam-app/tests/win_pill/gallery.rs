//! Every state the orchestrator can ask for, in both languages and themes and three sizes.
use crate::shots::Sheet;
use kalam_app::pill::still::{Picture, Pose, Studio};
use kalam_core::orchestrator::PillButton::{self, *};
use kalam_core::orchestrator::{PillMessage, PillModel, PillPhase};
use kalam_core::{FailReason, HoldReason, Mode};

const MIXED: &str = "ابعت الـ invoice للـ client النهارده وقوله إن الـ VAT اتحسب على المبلغ كله";
const LONG: &str = "بص يا أحمد، الـ meeting بتاع بكرة اتأجل للساعة 3:30، فياريت تبعتلي الـ trial balance قبلها \
                    وتراجع الـ journal entries بتاعة شهر November عشان نلحق نقفل الـ month end في ميعاده";
const ENGLISH: &str =
    "Please send the updated invoice to the client today, and let them know the VAT was calculated on \
                       the full amount as we agreed in the last call";

fn pose(phase: PillPhase) -> Pose {
    let model = PillModel { phase, visible: true, target: "WhatsApp".into(), ..Default::default() };
    Pose { model, open: false, secs: 7, slow: false, levels: vec![], hot: None, from_top: false }
}

fn says(phase: PillPhase, message: PillMessage, buttons: &[PillButton]) -> Pose {
    let mut pose = pose(phase);
    pose.model.message = message;
    pose.model.buttons = buttons.to_vec();
    pose
}

/// Something like a sentence.
fn voice() -> Vec<f32> {
    let at = |i: usize| {
        let t = i as f32 / 60.0;
        ((t * 9.0).sin() * 0.35 + (t * 23.0).sin() * 0.25 + 0.55).clamp(0.05, 1.0)
    };
    (0..50).map(at).collect()
}

fn poses() -> Vec<(&'static str, Pose)> {
    use PillPhase::*;
    let idle = [Main, NextMode, OpenWindow];
    let talk = [Main, Cancel];
    let words = |text: &str| Pose { levels: voice(), ..says(Listening, PillMessage::None, &talk) }.preview(text);
    vec![
        ("idle", says(Idle, PillMessage::None, &idle)),
        ("idle queued", says(Idle, PillMessage::None, &idle).with(|p| p.model.queued = 2)),
        ("hover", says(Idle, PillMessage::None, &idle).with(|p| p.open = true)),
        ("hover undo tip", {
            says(Idle, PillMessage::None, &[Main, NextMode, OpenWindow, UndoCleanup]).with(|p| {
                p.open = true;
                p.hot = Some(NextMode);
                p.model.mode = Mode::Rewrite;
            })
        }),
        ("hover queued", says(Idle, PillMessage::None, &idle).with(|p| (p.open, p.model.queued) = (true, 1))),
        ("arming", says(Arming, PillMessage::None, &talk)),
        ("arming slow", says(Arming, PillMessage::None, &talk).with(|p| p.slow = true)),
        ("listening", words("")),
        ("listening silent", says(Listening, PillMessage::None, &talk)),
        ("hands-free", words("").with(|p| (p.model.locked, p.model.mode, p.secs) = (true, Mode::Exact, 754))),
        ("edit", words("").with(|p| (p.model.editing, p.model.target) = (true, "Microsoft Word".into()))),
        ("words 1", words("ابعت الـ invoice")),
        ("words 2", words(MIXED).with(|p| p.model.locked = true)),
        ("words long", words(LONG).with(|p| p.model.queued = 1)),
        ("words English", words(ENGLISH)),
        ("words from top", words(LONG).with(|p| p.from_top = true)),
        ("limit", words(MIXED).with(|p| p.model.message = PillMessage::LimitSoon(42))),
        ("mic silent", {
            let silent = FailReason::MicSilent("Headset (Bluetooth Hands-Free)".into());
            says(Listening, PillMessage::Fail(silent), &talk)
        }),
        ("will be held", words(MIXED).with(|p| p.model.message = PillMessage::Hold(HoldReason::Elevated))),
        ("working", says(Working, PillMessage::None, &talk).with(|p| p.levels = vec![0.0; 45])),
        ("working words", says(Working, PillMessage::None, &talk).preview(LONG).with(|p| p.levels = vec![0.0; 60])),
        ("backup", says(Working, PillMessage::TryingBackup, &talk).with(|p| p.levels = vec![0.0; 30])),
        ("done", says(Done, PillMessage::Inserted { words: 12, ms: 420.0, verified: true }, &[Main])),
        (
            "done sent",
            says(Done, PillMessage::Inserted { words: 3, ms: 1240.0, verified: false }, &[Main, UndoCleanup]),
        ),
        ("copied", says(Done, PillMessage::Copied, &[Main])),
        ("held", held(HoldReason::NoTextField, MIXED)),
        ("held long", held(HoldReason::ModifiersHeld, &LONG.repeat(3))),
        ("held English", held(HoldReason::UserMovedOn, ENGLISH)),
        ("cancelled", says(Notice, PillMessage::Cancelled, &[Restore, Dismiss])),
        ("no speech", says(Notice, PillMessage::Fail(FailReason::NoSpeech), &[Dismiss])),
        ("offline", says(Notice, PillMessage::SavedOffline, &[Dismiss])),
        ("no selection", says(Notice, PillMessage::NoSelection, &[Dismiss])),
        ("no key", says(Error, PillMessage::Fail(FailReason::NoApiKey), &[OpenWindow, Dismiss])),
        ("bad key", says(Error, PillMessage::Fail(FailReason::BadApiKey), &[Retry, OpenWindow, Dismiss])),
        ("limit reached", says(Error, PillMessage::Fail(FailReason::RateLimited(37)), &[Retry, Dismiss])),
        ("server", says(Error, PillMessage::Fail(FailReason::Server("503".into())), &[Retry, Dismiss])),
        ("mic gone", {
            let mic = FailReason::MicUnavailable("سماعة أحمد Pro 2 (Hands-Free AG Audio)".into());
            says(Error, PillMessage::Fail(mic), &[Dismiss])
        }),
        ("rejected", {
            let all = [Retry, InsertHere, Copy, Dismiss];
            says(Error, PillMessage::Fail(FailReason::Rejected(String::new())), &all).preview(MIXED)
        }),
    ]
}

fn held(reason: HoldReason, text: &str) -> Pose {
    says(PillPhase::Held, PillMessage::Hold(reason), &[InsertHere, Copy, Dismiss]).preview(text)
}

trait Change {
    fn preview(self, text: &str) -> Pose;
    fn with<T>(self, change: impl FnOnce(&mut Pose) -> T) -> Pose;
}

impl Change for Pose {
    fn preview(self, text: &str) -> Pose {
        self.with(|pose| pose.model.preview = text.into())
    }

    fn with<T>(mut self, change: impl FnOnce(&mut Pose) -> T) -> Pose {
        change(&mut self);
        self
    }
}

/// Two columns, one on paper and one on a dark desktop.
fn sheet(pictures: &[(&str, Picture)]) -> Sheet {
    const GAP: usize = 6;
    let column = pictures.iter().map(|(_, p)| p.width).max().unwrap_or(0) + 2 * GAP;
    let mut places = vec![];
    let mut feet = [GAP; 2];
    for (index, (_, picture)) in pictures.iter().enumerate() {
        let side = usize::from(feet[1] < feet[0]);
        places.push((index, side, feet[side]));
        feet[side] += picture.height + GAP;
    }
    let height = feet[0].max(feet[1]);
    let mut sheet = Sheet::new(2 * column, height, |x, y| {
        let line = y / 9 % 3 == 0 && x / 40 % 4 != 3;
        match (x < column, line) {
            (true, false) => 0xF6F7F7,
            (true, true) => 0xEEF0F0,
            (false, false) => 0x1F2937,
            (false, true) => 0x263243,
        }
    });
    for (index, side, top) in places {
        let picture = &pictures[index].1;
        sheet.lay(picture, side * column + (column - picture.width) / 2, top);
    }
    sheet
}

#[test]
fn gallery_of_every_state() {
    let mut studio = Studio::open().expect("Direct2D");
    for (size, scale) in [("100", 1.0), ("150", 1.5), ("200", 2.0)] {
        for lang in ["en", "ar"] {
            for (theme, dark) in [("dark", true), ("light", false)] {
                let mut pictures = vec![];
                for (name, pose) in poses() {
                    let picture = studio.take(&pose, lang, dark, scale).expect(name);
                    let drawn = picture.pixels.iter().filter(|p| **p >> 24 == 255).count();
                    assert!(drawn > 100, "{name} is empty");
                    assert!(picture.width as f32 / scale < 560.0, "{name} is too wide in {lang}: {}", picture.width);
                    pictures.push((name, picture));
                }
                // Every size is drawn and checked; the log only gets what differs to the eye.
                if size != "200" || (lang == "ar") == dark {
                    sheet(&pictures).send(&format!("pill-{lang}-{theme}-{size}"));
                }
            }
        }
    }
}

/// The way from rest to listening with words, to writing, to done.
#[test]
fn gallery_of_the_movement() {
    let mut studio = Studio::open().expect("Direct2D");
    let mut strip = vec![];
    let states: Vec<_> = poses();
    let find = |name: &str| states.iter().position(|(n, _)| *n == name).expect("state");
    for (from, to) in [("idle", "hover"), ("idle", "listening"), ("listening", "words 2"), ("words 2", "done")] {
        for ms in [20, 60, 110, 180, 280] {
            let (from, to) = (&states[find(from)].1, &states[find(to)].1);
            strip.push(("", studio.between(from, to, ms as f32 / 1000.0, "ar", true, 1.5).expect("frame")));
        }
    }
    sheet(&strip).send("pill-movement");
}
