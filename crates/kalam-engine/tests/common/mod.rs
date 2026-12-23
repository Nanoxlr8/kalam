//! A real engine talking to the mock servers, and somebody who "speaks" into it.
#![allow(dead_code)] // every test file uses its own part of this
use kalam_core::data::AttemptStatus;
use kalam_core::text::Verdict;
use kalam_core::{FailReason, Frame, JobId, JobKind, Mode, Transcript};
use kalam_engine::local::LocalEngine;
use kalam_engine::mock::{ClipPlan, MockServer};
use kalam_engine::{Engine, EngineConfig, EngineEvent, JobSpec, Tuning};
use std::cell::RefCell;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const LIVE: &str = "gemini-transcribe-live-1";
pub const CLIP: &str = "gemini-transcribe-1";
pub const FLASH: &str = "gemini-3.5-flash-lite";
pub const FLASH_2: &str = "gemini-3.1-flash-lite";
pub const SCRIBE: &str = "scribe_v3";
pub const WHISPER: &str = "whisper-large-v3-turbo";

pub const SMART: JobKind = JobKind::Dictate(Mode::Smart);
pub const EXACT: JobKind = JobKind::Dictate(Mode::Exact);
pub const REWRITE: JobKind = JobKind::Dictate(Mode::Rewrite);

pub struct Rig {
    pub engine: Engine,
    pub mock: MockServer,
    events: Receiver<(Instant, EngineEvent)>,
    pub log: RefCell<Vec<(Instant, EngineEvent)>>,
}

/// Marks an answer as wrong, so that a test does not depend on the rules for real texts.
pub fn check(text: &str, _: Option<&str>, _: f32, _: JobKind, _: &[String]) -> Verdict {
    if text.contains("INVENTED") {
        Verdict::Suspicious("invented".into())
    } else {
        Verdict::Good
    }
}

pub fn tuning() -> Tuning {
    Tuning { check, ..Tuning::default() }
}

pub fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

impl Rig {
    pub fn new(providers: &[&str]) -> Rig {
        Rig::with(providers, tuning(), None, |_| {})
    }

    pub fn with(
        providers: &[&str],
        tuning: Tuning,
        local: Option<Arc<dyn LocalEngine>>,
        change: impl FnOnce(&mut EngineConfig),
    ) -> Rig {
        let mock = MockServer::start().unwrap();
        Rig::on(mock, providers, tuning, local, change)
    }

    pub fn on(
        mock: MockServer,
        providers: &[&str],
        tuning: Tuning,
        local: Option<Arc<dyn LocalEngine>>,
        change: impl FnOnce(&mut EngineConfig),
    ) -> Rig {
        let mut config = mock.config(providers);
        change(&mut config);
        let (sender, events) = channel();
        let engine = Engine::spawn_with(config, tuning, local, move |event| {
            let _ = sender.send((Instant::now(), event));
        });
        let rig = Rig { engine, mock, events, log: RefCell::default() };
        // On Linux the first start reads all certificates, which must not count as somebody's latency.
        rig.wait_for(ms(20_000), |e| matches!(e, EngineEvent::Health(_)).then_some(())).unwrap();
        rig
    }

    pub fn begin(&self, id: JobId, kind: JobKind) {
        self.engine.begin(spec(id, kind));
    }

    /// Speech that exists already: the engine has to hold it back.
    pub fn push(&self, id: JobId, pcm: &[i16]) {
        pcm.chunks(320).for_each(|f| self.engine.push(id, Frame::from(f)));
    }

    /// Speech at the speed of speech.
    pub fn talk(&self, id: JobId, pcm: &[i16]) {
        let start = Instant::now();
        for (i, frame) in pcm.chunks(320).enumerate() {
            std::thread::sleep((start + ms(20) * i as u32).saturating_duration_since(Instant::now()));
            self.engine.push(id, Frame::from(frame));
        }
    }

    /// A whole dictation of a second and a half, spoken in no time.
    pub fn dictate(&self, id: JobId, kind: JobKind) -> Result<Transcript, FailReason> {
        self.begin(id, kind);
        self.push(id, &speech(1.5));
        self.engine.finish(id, 1.5);
        self.end_of(id)
    }

    fn next(&self, until: Instant) -> Option<EngineEvent> {
        match self.events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(event) => {
                self.log.borrow_mut().push(event.clone());
                Some(event.1)
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => None,
        }
    }

    pub fn wait_for<T>(&self, limit: Duration, mut wanted: impl FnMut(&EngineEvent) -> Option<T>) -> Option<T> {
        let until = Instant::now() + limit;
        while let Some(event) = self.next(until) {
            if let Some(found) = wanted(&event) {
                return Some(found);
            }
        }
        None
    }

    pub fn end_of(&self, wanted: JobId) -> Result<Transcript, FailReason> {
        self.wait_for(ms(30_000), |event| match event {
            EngineEvent::Final { id, result } if *id == wanted => Some(Ok(result.clone())),
            EngineEvent::Failed { id, reason } if *id == wanted => Some(Err(reason.clone())),
            _ => None,
        })
        .expect("neither a final nor a failure")
    }

    /// Collects whatever still arrives for a while.
    pub fn listen(&self, time: Duration) {
        let _ = self.wait_for(time, |_| None::<()>);
    }

    /// How often each kind of end was reported for a job.
    pub fn ends_of(&self, wanted: JobId) -> usize {
        let is_end = |e: &EngineEvent| matches!(e, EngineEvent::Final { id, .. } | EngineEvent::Failed { id, .. } if *id == wanted);
        self.log.borrow().iter().filter(|(_, e)| is_end(e)).count()
    }

    /// (model, how it ended) of every finished request of a job, in the order in which they ended.
    pub fn attempts(&self, wanted: JobId) -> Vec<(String, AttemptStatus)> {
        let log = self.log.borrow();
        let ended = log.iter().filter_map(|(_, e)| match e {
            EngineEvent::Attempt { id, model, end: Some(end), .. } if *id == wanted => Some((model.clone(), end.status)),
            _ => None,
        });
        ended.collect()
    }

    /// Requests announced but never closed.
    pub fn open_attempts(&self) -> i64 {
        let count = |e: &EngineEvent| match e {
            EngineEvent::Attempt { end: None, .. } => 1,
            EngineEvent::Attempt { end: Some(_), .. } => -1,
            _ => 0,
        };
        self.log.borrow().iter().map(|(_, e)| count(e)).sum()
    }

    pub fn interims(&self, wanted: JobId) -> Vec<String> {
        let log = self.log.borrow();
        let texts = log.iter().filter_map(|(_, e)| match e {
            EngineEvent::Interim { id, text } if *id == wanted => Some(text.clone()),
            _ => None,
        });
        texts.collect()
    }

    pub fn has(&self, wanted: impl Fn(&EngineEvent) -> bool) -> bool {
        self.log.borrow().iter().any(|(_, e)| wanted(e))
    }

    /// The models that were asked, in order.
    pub fn asked(&self) -> Vec<String> {
        self.mock.seen().into_iter().map(|s| s.model).collect()
    }

    pub fn wait_until(&self, limit: Duration, what: &str, done: impl Fn(&Rig) -> bool) {
        let until = Instant::now() + limit;
        while !done(self) {
            assert!(Instant::now() < until, "gave up waiting: {what}");
            std::thread::sleep(ms(5));
        }
    }

    /// The spare socket is connected.
    pub fn wait_for_spare(&self) {
        self.wait_until(ms(3_000), "a spare socket", |r| r.mock.open_live_sockets() == 1);
        std::thread::sleep(ms(10));
    }

    pub fn assert_clean(&self) {
        assert_eq!(self.mock.violations(), Vec::<String>::new());
    }
}

pub fn spec(id: JobId, kind: JobKind) -> JobSpec {
    JobSpec { id, kind, source_text: None, prompt: "PROMPT".into() }
}

pub fn edit(id: JobId, selected: &str) -> JobSpec {
    JobSpec { id, kind: JobKind::EditSelection, source_text: Some(selected.into()), prompt: "EDIT".into() }
}

pub fn fails(status: u16) -> ClipPlan {
    ClipPlan::fails(status, r#"{"error":{"code":1,"message":"went wrong"}}"#)
}

/// Something with syllables: loud and quiet several times a second.
pub fn speech(secs: f32) -> Vec<i16> {
    let sample = |i: usize| {
        let t = i as f32 / 16_000.0;
        let syllable = (t * 4.0 * std::f32::consts::PI).sin().max(0.0);
        ((t * 1_400.0).sin() * syllable * 9_000.0) as i16
    };
    (0..(secs * 16_000.0) as usize).map(sample).collect()
}

pub fn silence(secs: f32) -> Vec<i16> {
    vec![0; (secs * 16_000.0) as usize]
}
