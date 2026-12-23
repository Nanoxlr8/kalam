//! A microphone that plays a file at the speed of speech, for the end-to-end test; see `rig`.
use super::recorder::{Report, Source};
use super::{wasapi, Message, Mic};
use kalam_core::SAMPLE_RATE;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_millis(10);

pub(super) enum Driver {
    Real(wasapi::Driver),
    Tape(Tape),
}

pub(super) struct Tape {
    capture: Sender<Message>,
    sound: Arc<Vec<i16>>,
    /// Number of the open stream, 0 = none.
    playing: Arc<AtomicU32>,
}

impl Driver {
    pub(super) fn new(capture: Sender<Message>) -> Self {
        match crate::rig::sound() {
            None => Driver::Real(wasapi::Driver::new(capture)),
            Some(sound) => Driver::Tape(Tape { capture, sound: Arc::new(sound), playing: Arc::default() }),
        }
    }
}

impl Source for Driver {
    fn prepare(&mut self, id: Option<&str>) {
        if let Driver::Real(driver) = self {
            driver.prepare(id);
        }
    }

    fn open(&mut self, stream: u32, id: Option<&str>) {
        match self {
            Driver::Real(driver) => driver.open(stream, id),
            Driver::Tape(tape) => tape.play(stream),
        }
    }

    fn close(&mut self) {
        match self {
            Driver::Real(driver) => driver.close(),
            Driver::Tape(tape) => tape.playing.store(0, Ordering::SeqCst),
        }
    }

    fn replace(&mut self) {
        match self {
            Driver::Real(driver) => driver.replace(),
            Driver::Tape(tape) => tape.playing.store(0, Ordering::SeqCst),
        }
    }
}

impl Tape {
    fn play(&self, stream: u32) {
        let (capture, sound, playing) = (self.capture.clone(), self.sound.clone(), self.playing.clone());
        playing.store(stream, Ordering::SeqCst);
        std::thread::spawn(move || {
            let mic = Mic { id: "tape".into(), name: "Tape".into(), is_default: true, bluetooth: false };
            let tell = |report| capture.send(Message::Mic(stream, report)).is_ok();
            let (start, mut played) = (Instant::now(), 0);
            let mut open = tell(Report::Opened(mic));
            while open && playing.load(Ordering::SeqCst) == stream {
                std::thread::sleep(EVERY);
                let due = (start.elapsed().as_secs_f64() * f64::from(SAMPLE_RATE)) as usize;
                let samples = (played..due).map(|at| sound.get(at).copied().unwrap_or(0)).collect();
                played = due;
                open = tell(Report::Sound(samples));
            }
        });
    }
}
