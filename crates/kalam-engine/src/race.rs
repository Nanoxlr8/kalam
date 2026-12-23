//! One piece of speech, several engines, one answer: the first good one.
use crate::audio::Clip;
use crate::clip::{ask, Input, Reply, Request};
use crate::context::{Attempt, Context};
use crate::errors::EngineError;
use crate::live::{LiveEvent, LiveTurn};
use crate::offline::LocalRun;
use crate::plan::{fits_source_field, plan, setup, Candidate, Plan};
use crate::{EngineConfig, EngineEvent};
use futures_util::future::LocalBoxFuture;
use futures_util::stream::{FuturesUnordered, StreamExt};
use futures_util::FutureExt;
use kalam_core::text::Verdict;
use kalam_core::{FailReason, Frame, JobId, JobKind, Mode, Route, Usage};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use tokio::time::{sleep_until, Instant};

/// What all pieces of a dictation have in common.
pub(crate) struct Job {
    pub cx: Rc<Context>,
    pub id: JobId,
    pub config: Rc<EngineConfig>,
    pub source_text: Option<Rc<str>>,
    /// Both may change while the user talks, once the app in front is known.
    pub kind: Cell<JobKind>,
    pub prompt: RefCell<Rc<str>>,
    /// Retry: the recording existed before the job did.
    pub whole_clip: bool,
    /// Models whose answer to this recording was not good enough the last time.
    pub answered_before: Vec<String>,
    /// The words of every piece so far, for the preview.
    pub words: RefCell<Vec<String>>,
    pub told_backup: Cell<bool>,
    /// Google could not be reached a moment ago, by another way than the live socket.
    pub unreachable: Cell<bool>,
}

impl Job {
    pub fn show(&self, piece: usize, words: &str) {
        let mut all = self.words.borrow_mut();
        if all.len() <= piece {
            all.resize(piece + 1, String::new());
        }
        if all[piece] == words {
            return;
        }
        all[piece] = words.to_string();
        let text = all.iter().filter(|w| !w.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" ");
        drop(all);
        self.cx.emit(EngineEvent::Interim { id: self.id, text });
    }

    fn tell_backup(&self) {
        if !self.told_backup.replace(true) {
            self.cx.emit(EngineEvent::Status { id: self.id, backup: true });
        }
    }

    fn check(&self, text: &str, literal: Option<&str>, voiced: f32, kind: JobKind) -> Option<String> {
        match (self.cx.tuning.check)(text, literal, voiced, kind, &self.config.settings.vocabulary) {
            Verdict::Good => None,
            Verdict::Suspicious(why) => Some(why),
        }
    }

    pub fn plan(&self) -> Plan {
        let mut plan = plan(&self.cx, &self.config, self.kind.get(), self.source_text.as_deref(), self.whole_clip);
        // Asked again about the same recording: somebody else first.
        plan.ready.sort_by_key(|c| self.answered_before.contains(&c.model));
        plan
    }
}

/// A live turn that belongs to a job.
pub(crate) struct LiveRun {
    pub who: Candidate,
    pub turn: LiveTurn,
    pub attempt: Option<Attempt>,
    pub words: String,
    /// The setup asks for the selected text to be edited, or for cleaned text.
    kind: JobKind,
}

impl LiveRun {
    pub fn start(job: &Job, who: Candidate) -> LiveRun {
        let config = &job.config;
        let key = config.keys.get("gemini").unwrap_or("").to_string();
        let kind = job.kind.get();
        let setup = setup(&who.model, kind, job.source_text.as_deref(), &config.settings);
        let turn = LiveTurn::start(job.cx.clone(), key, config.endpoints.gemini_wss.clone(), setup);
        LiveRun { who, turn, attempt: None, words: String::new(), kind }
    }

    /// Everything recorded before this turn was started.
    pub fn replay(&self, pcm: &[i16]) {
        for part in pcm.chunks(1_600) {
            self.turn.push(Frame::from(part), true);
        }
    }

    /// Keeps the books. Returns what the job has to react to.
    pub fn on_event(&mut self, job: &Job, piece: usize, event: LiveEvent) -> Option<LiveEvent> {
        match event {
            LiveEvent::Started => {
                self.attempt = Some(Attempt::sent(&job.cx, job.id, self.who.engine, &self.who.model, 0.0));
                None
            }
            LiveEvent::Heard(words) => {
                job.show(piece, &words);
                self.words = words;
                None
            }
            LiveEvent::Failed(e) => {
                job.cx.note_failure(&self.who.model, &e);
                if let Some(attempt) = self.attempt.take() {
                    attempt.failed(&e);
                }
                Some(LiveEvent::Failed(e))
            }
            other => Some(other),
        }
    }
}

/// Speech that is complete.
pub(crate) struct Piece {
    pub index: usize,
    pub clip: Rc<Clip>,
    pub live: Option<LiveRun>,
    /// Why the live engine did not make it.
    pub lost: Option<EngineError>,
    /// Models that got this sound already.
    pub asked: Vec<String>,
    pub local: Option<LocalRun>,
    /// Seconds of speech for the check of the answer; negative = unknown.
    pub voiced: f32,
    /// Our own estimate, for the timers.
    pub spoken: f32,
    pub closed_at: Instant,
    pub deadline: Instant,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Answer {
    pub text: String,
    pub literal: Option<String>,
    pub polished: bool,
    pub route: Route,
    pub usage: Usage,
    pub first_at: Option<Instant>,
}

/// The live words, and whether they cover everything that was said.
#[derive(Default)]
struct Heard {
    words: String,
    complete: bool,
}

type Running = LocalBoxFuture<'static, (Candidate, Result<Reply, EngineError>)>;

enum Judged {
    Take(Answer),
    Stop(FailReason),
    AskNext,
}

struct Race<'a> {
    job: Rc<Job>,
    piece: &'a mut Piece,
    plan: Plan,
    running: FuturesUnordered<Running>,
    /// Who is still at it, and since when.
    busy: Vec<(Candidate, Instant)>,
    heard: Rc<RefCell<Heard>>,
    /// The live engine of this piece and what it was asked for.
    live: Option<(Candidate, JobKind)>,
    started: u32,
    next_at: Option<Instant>,
    doubts: Vec<String>,
    empties: u32,
    errors: Vec<EngineError>,
}

pub(crate) async fn race(job: Rc<Job>, piece: &mut Piece) -> Result<Answer, FailReason> {
    let mut plan = job.plan();
    plan.ready.retain(|c| !piece.asked.contains(&c.model));
    let mut race = Race {
        plan,
        running: FuturesUnordered::new(),
        busy: vec![],
        heard: Rc::default(),
        live: None,
        started: 0,
        next_at: None,
        doubts: vec![],
        empties: 0,
        errors: piece.lost.iter().cloned().collect(),
        job,
        piece,
    };
    let result = race.run().await;
    if result.is_ok() {
        race.note_the_late_ones();
    }
    result
}

impl Race<'_> {
    async fn run(&mut self) -> Result<Answer, FailReason> {
        if self.surely_offline() {
            return Err(FailReason::Offline);
        }
        match self.piece.live.take() {
            Some(live) => {
                // Still dialling, and another way to Google failed already: the offline engine heard everything, so ask it now.
                let hopeless = live.attempt.is_none() && self.job.unreachable.get() && self.piece.local.is_some();
                self.follow_live(live);
                if hopeless {
                    self.start_next();
                }
            }
            None => {
                self.start_next();
            }
        }
        loop {
            if self.running.is_empty() && !self.start_next() {
                return self.give_up(false);
            }
            let next_at = self.next_at.filter(|_| !self.plan.ready.is_empty());
            tokio::select! {
                biased;
                Some((who, result)) = self.running.next() => {
                    self.busy.retain(|(busy, _)| *busy != who);
                    match self.judge(&who, result) {
                        Judged::Take(answer) => return Ok(answer),
                        Judged::Stop(reason) => return Err(reason),
                        Judged::AskNext => { self.start_next(); }
                    }
                }
                _ = sleep_until(self.piece.deadline) => return self.give_up(true),
                _ = sleep_until(next_at.unwrap_or(self.piece.deadline)), if next_at.is_some() => { self.start_next(); }
            }
        }
    }

    /// Two ways to Google failed while the user was talking, and there is nobody else to ask.
    fn surely_offline(&self) -> bool {
        let (job, lost) = (&self.job, matches!(self.piece.lost, Some(EngineError::Connect(_))));
        let only_google = self.plan.ready.iter().all(|c| crate::plan::provider(c.engine) == Some("gemini"));
        let offline = lost && only_google && (job.unreachable.get() || job.cx.offline.get());
        if offline {
            job.cx.lost_network();
        }
        offline
    }

    fn follow_live(&mut self, mut live: LiveRun) {
        let t = &self.job.cx.tuning;
        let now = Instant::now();
        let patience = if !self.job.config.settings.race_backup {
            t.deadline / 2
        } else if live.turn.seems_deaf() {
            t.backup_bounds.0 / 2
        } else {
            let usual = self.usual(&live.who).unwrap_or(t.backup_after).clamp(t.backup_bounds.0, t.backup_bounds.1);
            usual + self.length_share()
        };
        self.next_at = Some(self.piece.closed_at + patience);
        self.started = 1;
        self.busy.push((live.who.clone(), now));
        self.live = Some((live.who.clone(), live.kind));
        self.heard.borrow_mut().words = live.words.clone();
        let (job, heard, index) = (self.job.clone(), self.heard.clone(), self.piece.index);
        let (closed_at, spoken, secs) = (self.piece.closed_at, self.piece.spoken, self.piece.clip.secs());
        let follow = async move {
            loop {
                let event = live.turn.next().await;
                let event = live.on_event(&job, index, event);
                heard.borrow_mut().words.clone_from(&live.words);
                match event {
                    Some(LiveEvent::Done(done)) => {
                        let ms = millis(closed_at.elapsed());
                        if let Some(mut attempt) = live.attempt.take() {
                            attempt.audio_secs = secs;
                            attempt.answered(done.text.is_empty(), done.usage, ms, ms);
                        }
                        note_success(&job, &live.who, ms, spoken);
                        *heard.borrow_mut() =
                            Heard { words: done.literal.unwrap_or_else(|| done.text.clone()), complete: true };
                        let reply = Reply { text: done.text, usage: done.usage, polished: false, first_at: Instant::now() };
                        return (live.who, Ok(reply));
                    }
                    Some(LiveEvent::Failed(e)) => return (live.who, Err(e)),
                    _ => {}
                }
            }
        };
        self.running.push(follow.boxed_local());
    }

    /// The slowest usual answer of this model.
    fn usual(&self, who: &Candidate) -> Option<Duration> {
        let ms = self.job.cx.health.borrow().percentile(&who.model, 0.95)?;
        Some(Duration::from_secs_f32(ms * 1.1 / 1000.0))
    }

    /// More speech takes every engine a little longer.
    fn length_share(&self) -> Duration {
        self.job.cx.tuning.backup_per_voiced_sec.mul_f32(self.piece.spoken.max(0.0))
    }

    /// Asks the next engine in line. False if there is none.
    fn start_next(&mut self) -> bool {
        let edit = self.job.kind.get() == JobKind::EditSelection;
        let words = Some(self.heard.borrow()).filter(|h| edit && h.complete && !h.words.is_empty()).map(|h| h.words.clone());
        let health = self.job.cx.health.borrow();
        let blocked = |c: &Candidate| health.pause(&c.model).is_some_and(|p| p.why != crate::health::Why::Trouble);
        self.plan.ready.retain(|c| !blocked(c));
        drop(health);
        let ready = &self.plan.ready;
        let unreachable = matches!(self.errors.last(), Some(EngineError::Connect(_))) || (self.errors.is_empty() && self.job.unreachable.get());
        let last = self.busy.last().map(|(c, _)| c.clone());
        let better = if words.is_some() {
            // The instruction is known: carrying it out needs no sound.
            ready.iter().position(|c| c.engine == crate::ids::GEMINI_FLASH)
        } else if unreachable {
            // Rather somebody at another address.
            ready.iter().position(|c| !c.same_host(&Candidate { engine: crate::ids::GEMINI_CLIP, model: String::new() }))
        } else {
            None
        };
        if ready.is_empty() {
            return false;
        }
        let who = self.plan.ready.remove(better.unwrap_or(0));
        let first = self.started == 0 && self.piece.lost.is_none();
        self.started += 1;
        if !first {
            self.job.tell_backup();
        }
        let step = self.usual(&who).unwrap_or(self.job.cx.tuning.next_backup);
        let bounds = self.job.cx.tuning.backup_bounds;
        // The longer the user has waited, the less patience with the next one.
        let hurry = [1.0, 1.0, 1.0, 0.7, 0.5][(self.started as usize).min(4)];
        let patience = if self.job.config.settings.race_backup {
            step.clamp(bounds.0, bounds.1).mul_f32(hurry) + self.length_share()
        } else {
            self.job.cx.tuning.deadline / 2
        };
        self.next_at = Some(Instant::now() + patience);
        self.busy.push((who.clone(), Instant::now()));
        // The last request to the same servers is still silent, so its connection may be dead.
        let stuck = last.is_some_and(|l| !l.is_live() && l.same_host(&who));
        let running = self.request(who, words, stuck);
        self.running.push(running);
        true
    }

    fn request(&mut self, who: Candidate, words: Option<String>, stuck: bool) -> Running {
        let (job, clip) = (self.job.clone(), self.piece.clip.clone());
        let (index, spoken, voiced) = (self.piece.index, self.piece.spoken, self.piece.voiced);
        if who.is_local() {
            let listening = self.piece.local.take();
            return async move {
                let result = ask_local(&job, &who, index, listening, &clip).await;
                (who, result)
            }
            .boxed_local();
        }
        if who.is_live() {
            return async move {
                let result = stream_clip(&job, who.clone(), index, &clip).await;
                (who, result)
            }
            .boxed_local();
        }
        // Shown only when the user has not seen any words yet, and never while it is rewriting.
        let show = job.kind.get() != JobKind::EditSelection && job.kind.get() != JobKind::Dictate(Mode::Rewrite);
        let (shown_by, silent) = (job.clone(), self.heard.borrow().words.is_empty() && show && voiced >= 0.0);
        let progress = Box::new(move |text: &str| {
            if silent {
                shown_by.show(index, text);
            }
        });
        let input = words.map_or(Input::Sound(clip), Input::Words);
        async move {
            let result = ask_clip(&job, &who, input, spoken, stuck, progress).await;
            (who, result)
        }
        .boxed_local()
    }

    fn judge(&mut self, who: &Candidate, result: Result<Reply, EngineError>) -> Judged {
        let reply = match result {
            Ok(reply) => reply,
            Err(e) => {
                self.errors.push(e);
                return Judged::AskNext;
            }
        };
        self.job.cx.remember_answer(self.job.id, &who.model);
        let kind = self.job.kind.get();
        let heard = self.heard.borrow();
        let literal = Some(heard.words.as_str()).filter(|w| !w.trim().is_empty());
        let edit = kind == JobKind::EditSelection;
        if edit && who.is_live() && !fits_source_field(self.job.source_text.as_deref()) {
            // Too long for the live engine: it only wrote down what to do.
            return Judged::AskNext;
        }
        let voiced = self.piece.voiced;
        if reply.text.trim().is_empty() && !(edit && literal.is_some()) {
            self.empties += 1;
            let spoken = if voiced < 0.0 { self.piece.spoken } else { voiced };
            // Two engines agree, or nobody heard anything in the first place.
            if literal.is_none() && (self.empties >= 2 || spoken < 0.5) {
                return Judged::Stop(FailReason::NoSpeech);
            }
            return Judged::AskNext;
        }
        // What this engine was asked for; rewriting comes later.
        let asked = match kind {
            JobKind::Dictate(Mode::Rewrite) if !reply.polished => JobKind::Dictate(Mode::Smart),
            _ if who.is_live() => self.live.as_ref().map_or(kind, |(_, asked)| *asked),
            other => other,
        };
        let echoed = edit && literal.is_some_and(|l| same_words(l, &reply.text));
        let doubt = if echoed {
            Some("wrote the instruction down instead of following it".to_string())
        } else {
            self.job.check(&reply.text, literal, voiced, asked)
        };
        if let Some(why) = doubt {
            self.doubts.push(why);
            // Three engines cannot all be wrong in the same way; asking more only costs time.
            return if self.doubts.len() >= 3 { Judged::Stop(self.rejected()) } else { Judged::AskNext };
        }
        let smart = matches!(asked, JobKind::Dictate(Mode::Smart | Mode::Rewrite));
        let literal = heard.complete.then(|| heard.words.trim().to_string()).filter(|w| smart && !w.is_empty());
        let backup = self.started > 1 || self.piece.lost.is_some();
        Judged::Take(Answer {
            text: reply.text,
            literal,
            polished: reply.polished,
            route: Route { engine: who.engine.into(), model: who.model.clone(), live: self.live.is_some() && who.is_live(), backup },
            usage: reply.usage,
            first_at: Some(reply.first_at),
        })
    }

    fn rejected(&self) -> FailReason {
        FailReason::Rejected(self.doubts.first().cloned().unwrap_or_default())
    }

    /// Nobody gave a good answer.
    fn give_up(&mut self, out_of_time: bool) -> Result<Answer, FailReason> {
        if let Some(answer) = self.literal_answer() {
            return Ok(answer);
        }
        if !self.doubts.is_empty() {
            return Err(self.rejected());
        }
        if self.empties > 0 {
            return Err(FailReason::NoSpeech);
        }
        // A network that dies leaves the open live connection silent; only new ones are refused.
        let refused = self.errors.iter().any(|e| matches!(e, EngineError::Connect(_)));
        if refused && self.errors.iter().all(EngineError::is_transport) && self.running.is_empty() {
            self.job.cx.lost_network();
            return Err(FailReason::Offline);
        }
        if out_of_time {
            return Err(FailReason::Timeout);
        }
        let limited = |e: &EngineError| matches!(e, EngineError::RateLimited { .. });
        Err(match self.errors.iter().rev().find(|e| !limited(e) && !matches!(e, EngineError::Connect(_))) {
            // Fresh numbers: the refusals of this very race count too.
            None => self.job.plan().reason(),
            Some(EngineError::BadKey(_)) => FailReason::BadApiKey,
            Some(EngineError::Stalled(_)) => FailReason::Timeout,
            Some(other) => FailReason::Server(other.to_string()),
        })
    }

    /// The cleaned text looked wrong and nobody else could help, but the literal words of the same turn are complete.
    fn literal_answer(&self) -> Option<Answer> {
        let (who, _) = self.live.as_ref()?;
        let heard = self.heard.borrow();
        let dictation = matches!(self.job.kind.get(), JobKind::Dictate(_));
        if !dictation || !heard.complete || heard.words.trim().is_empty() {
            return None;
        }
        let good = self.job.check(&heard.words, None, self.piece.voiced, JobKind::Dictate(Mode::Exact)).is_none();
        good.then(|| Answer {
            text: heard.words.trim().to_string(),
            route: Route { engine: who.engine.into(), model: who.model.clone(), live: true, backup: self.started > 1 },
            ..Answer::default()
        })
    }

    /// Somebody else was faster. Those who had more than their usual time get a bad mark.
    fn note_the_late_ones(&self) {
        let t = &self.job.cx.tuning;
        for (who, since) in &self.busy {
            let usual = self.usual(who).unwrap_or(t.next_backup).max(t.next_backup);
            if since.elapsed() > usual + self.length_share() {
                self.job.cx.health.borrow_mut().was_late(&who.model);
            }
        }
    }
}

fn same_words(a: &str, b: &str) -> bool {
    let words = |t: &str| t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>();
    words(a) == words(b)
}

pub(crate) fn millis(time: Duration) -> f32 {
    time.as_secs_f32() * 1000.0
}

fn note_success(job: &Job, who: &Candidate, ms: f32, spoken: f32) {
    let share = millis(job.cx.tuning.backup_per_voiced_sec) * spoken.max(0.0);
    job.cx.health.borrow_mut().succeeded(&who.model, ms - share);
}

/// One request to a service that takes finished recordings (or a text), with its bookkeeping.
pub(crate) async fn ask_clip(
    job: &Rc<Job>,
    who: &Candidate,
    input: Input,
    spoken: f32,
    fresh_connection: bool,
    progress: Box<dyn Fn(&str)>,
) -> Result<Reply, EngineError> {
    let secs = match &input {
        Input::Sound(clip) => {
            // Usually done long ago. An error shows up again, and counts, where the file is really needed.
            let _ = clip.ogg().await;
            clip.secs()
        }
        Input::Words(_) => 0.0,
    };
    let cx = &job.cx;
    let request = Request {
        kind: job.kind.get(),
        input,
        source_text: job.source_text.clone(),
        prompt: job.prompt.borrow().clone(),
        config: job.config.clone(),
        http: if fresh_connection { cx.net.fresh_http() } else { cx.net.http() },
        progress,
    };
    let started = Instant::now();
    let attempt = Attempt::sent(cx, job.id, who.engine, &who.model, secs);
    let result = ask(cx, who, request).await;
    match &result {
        Ok(reply) => {
            let ms = millis(started.elapsed());
            attempt.answered(reply.text.is_empty(), reply.usage, millis(reply.first_at - started), ms);
            note_success(job, who, ms, spoken);
        }
        Err(e) => {
            attempt.failed(e);
            cx.note_failure(&who.model, e);
        }
    }
    result
}

async fn ask_local(
    job: &Rc<Job>,
    who: &Candidate,
    index: usize,
    listening: Option<LocalRun>,
    clip: &Clip,
) -> Result<Reply, EngineError> {
    let started = Instant::now();
    let attempt = Attempt::sent(&job.cx, job.id, who.engine, &who.model, clip.secs());
    let work = match listening {
        Some(run) => {
            let reply = run.finish();
            Some((run, reply))
        }
        None => LocalRun::transcribe(&job.cx, job.id, index, &job.config.settings, clip.shared_pcm()),
    };
    let result = match work {
        Some((run, reply)) => run.answer(reply).await,
        None => Err(EngineError::ModelGone("the offline model is not installed".into())),
    };
    match result {
        Ok(done) => {
            let ms = millis(started.elapsed());
            attempt.answered(done.text.is_empty(), Usage::default(), ms, ms);
            note_success(job, who, ms, clip.secs());
            Ok(Reply { text: done.text, usage: Usage::default(), polished: false, first_at: Instant::now() })
        }
        Err(e) => {
            attempt.failed(&e);
            job.cx.note_failure(&who.model, &e);
            Err(e)
        }
    }
}

/// A finished recording through the live engine, at a few times real speed.
async fn stream_clip(job: &Rc<Job>, who: Candidate, index: usize, clip: &Clip) -> Result<Reply, EngineError> {
    let mut live = LiveRun::start(job, who);
    live.replay(clip.pcm());
    live.turn.end();
    let started = Instant::now();
    loop {
        let event = live.turn.next().await;
        match live.on_event(job, index, event) {
            Some(LiveEvent::Done(done)) => {
                if let Some(mut attempt) = live.attempt.take() {
                    attempt.audio_secs = clip.secs();
                    let ms = millis(started.elapsed());
                    attempt.answered(done.text.is_empty(), done.usage, ms, ms);
                }
                return Ok(Reply { text: done.text, usage: done.usage, polished: false, first_at: Instant::now() });
            }
            Some(LiveEvent::Failed(e)) => return Err(e),
            _ => {}
        }
    }
}
