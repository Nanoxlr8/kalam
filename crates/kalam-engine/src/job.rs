//! One dictation from key-down to the final text: records, cuts long speech into pieces, and puts the answers together.
use crate::audio::{length, may_cut, pieces, secs, Clip, Pauses, Recorder};
use crate::clip::join;
use crate::context::Context;
use crate::errors::EngineError;
use crate::live::LiveEvent;
use crate::offline::LocalRun;
use crate::plan::Candidate;
use crate::polish::polish;
use crate::race::{millis, race, Answer, Job, LiveRun, Piece};
use crate::JobSpec;
use futures_util::future::LocalBoxFuture;
use futures_util::stream::{FuturesUnordered, StreamExt};
use futures_util::FutureExt;
use kalam_core::{FailReason, Frame, JobKind, Mode, Transcript, FRAME_SAMPLES};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{sleep_until, Instant};

pub(crate) enum Order {
    Sound(Frame),
    Update { kind: JobKind, prompt: String },
    Finish { voiced_secs: f32 },
}

type Racing = FuturesUnordered<LocalBoxFuture<'static, (Piece, Result<Answer, FailReason>)>>;

/// After the live engine broke off, a new one starts at the next pause, but not for a word or two.
const NEW_LIVE_AFTER: Duration = Duration::from_secs(3);
const NEW_LIVE_PAUSE: Duration = Duration::from_millis(350);
/// The server announced that it will hang up.
const LEAVING_PAUSE: Duration = Duration::from_millis(200);
const LEAVING_LIMIT: Duration = Duration::from_secs(4);
/// Tries per dictation.
const LIVE_TRIES: u32 = 4;
const DIAL_AGAIN: Duration = Duration::from_secs(1);
/// The user is still talking, so nobody waits for this piece yet.
const NO_HURRY: Duration = Duration::from_secs(20);
/// Pieces of a saved recording sent at the same time.
const AT_ONCE: usize = 3;

fn job(cx: Rc<Context>, spec: JobSpec, whole_clip: bool) -> Rc<Job> {
    let config = cx.config.borrow().clone();
    Rc::new(Job {
        answered_before: cx.answers_of(spec.id),
        cx,
        id: spec.id,
        config,
        source_text: spec.source_text.filter(|t| !t.is_empty()).map(Rc::from),
        kind: Cell::new(spec.kind),
        prompt: RefCell::new(Rc::from(spec.prompt)),
        whole_clip,
        words: RefCell::default(),
        told_backup: Cell::new(false),
        unreachable: Cell::new(false),
    })
}

fn launch(racing: &Racing, job: &Rc<Job>, mut piece: Piece) {
    let job = job.clone();
    let run = async move {
        let result = race(job, &mut piece).await;
        (piece, result)
    };
    racing.push(run.boxed_local());
}

fn deadline(job: &Job, from: Instant, sound: f32) -> Instant {
    let t = &job.cx.tuning;
    from + (t.deadline + t.deadline_per_audio_sec.mul_f32(sound)).min(t.deadline_max)
}

/// A dictation that is being spoken. None = the orders stopped coming, so nobody wants an answer.
pub(crate) async fn dictate(
    cx: Rc<Context>,
    spec: JobSpec,
    mut orders: UnboundedReceiver<Order>,
) -> Option<Result<Transcript, FailReason>> {
    let job = job(cx, spec, false);
    let mut rec = Recording::start(job.clone());
    let mut racing = Racing::new();
    let mut results = Results::default();
    let warm = warm_up(&job);
    tokio::pin!(warm);
    let mut warming = true;
    let voiced_secs = loop {
        tokio::select! {
            order = orders.recv() => match order? {
                Order::Sound(frame) => {
                    if let Some(piece) = rec.hear(frame) {
                        launch(&racing, &job, piece);
                    }
                }
                Order::Update { kind, prompt } => {
                    job.kind.set(kind);
                    job.prompt.replace(Rc::from(prompt));
                }
                Order::Finish { voiced_secs } => break voiced_secs,
            },
            event = rec.live_event() => rec.on_live(event),
            _ = &mut warm, if warming => {
                warming = false;
                if job.unreachable.get() {
                    rec.start_local();
                }
            }
            Some((piece, result)) = racing.next() => results.add(piece, result),
        }
    };

    let released = Instant::now();
    let left = racing.len() + results.failed.len();
    let sound = rec.recorder.samples();
    if left == 0 && results.good.is_empty() && sound == 0 {
        return Some(Err(FailReason::NoSpeech));
    }
    let only = rec.index == 0;
    let until = deadline(&job, released, secs(sound));
    if sound > 0 {
        let mut piece = rec.close(released);
        if only {
            piece.voiced = voiced_secs;
            piece.spoken = if voiced_secs > 0.0 { voiced_secs } else { piece.spoken };
        }
        piece.deadline = until;
        launch(&racing, &job, piece);
    }
    // What nobody could write down while the user was talking gets a second chance now.
    for mut piece in std::mem::take(&mut results.failed) {
        (piece.asked, piece.lost, piece.deadline) = (vec![], None, until);
        launch(&racing, &job, piece);
    }
    Some(collect(&job, racing, results, vec![], released).await)
}

/// A recording that exists already.
pub(crate) async fn transcribe(cx: Rc<Context>, spec: JobSpec, pcm: Arc<Vec<i16>>, voiced_secs: f32) -> Result<Transcript, FailReason> {
    let started = Instant::now();
    if pcm.is_empty() {
        return Err(FailReason::NoSpeech);
    }
    let job = job(cx, spec, true);
    let cuts = pieces(&pcm, job.cx.tuning.cut_after, job.cx.tuning.cut_at);
    let until = deadline(&job, started, secs(pcm.len()));
    let only = cuts.len() == 1;
    let mut waiting: Vec<Piece> = cuts.into_iter().enumerate().map(|(index, range)| {
        let clip = Clip::new(pcm.clone(), range);
        let voiced = if only { voiced_secs } else { -1.0 };
        Piece {
            index,
            spoken: if voiced > 0.0 { voiced } else { clip.secs() },
            clip: Rc::new(clip),
            live: None,
            lost: None,
            asked: vec![],
            local: None,
            voiced,
            closed_at: started,
            deadline: until,
        }
    }).collect();
    waiting.reverse();
    collect(&job, Racing::new(), Results::default(), waiting, started).await
}

#[derive(Default)]
struct Results {
    good: Vec<(usize, Answer)>,
    failed: Vec<Piece>,
}

impl Results {
    fn add(&mut self, piece: Piece, result: Result<Answer, FailReason>) {
        match result {
            Ok(answer) => self.good.push((piece.index, answer)),
            // A long pause, cut out on both sides.
            Err(FailReason::NoSpeech) => {}
            Err(_) => self.failed.push(piece),
        }
    }
}

/// Waits for all pieces, then makes one text of them.
async fn collect(
    job: &Rc<Job>,
    mut racing: Racing,
    mut results: Results,
    mut waiting: Vec<Piece>,
    released: Instant,
) -> Result<Transcript, FailReason> {
    loop {
        while racing.len() < AT_ONCE {
            let Some(piece) = waiting.pop() else { break };
            launch(&racing, job, piece);
        }
        let Some((piece, result)) = racing.next().await else { break };
        if let Err(reason) = &result {
            if *reason != FailReason::NoSpeech {
                return Err(reason.clone());
            }
        }
        if let Ok(answer) = &result {
            // From now on the preview shows what will be typed.
            if waiting.len() + racing.len() > 0 {
                job.show(piece.index, &answer.text);
            }
        }
        results.add(piece, result);
    }
    results.good.sort_by_key(|(index, _)| *index);
    let answers: Vec<Answer> = results.good.into_iter().map(|(_, answer)| answer).collect();
    let mut last = answers.last().cloned().ok_or(FailReason::NoSpeech)?;
    let mut text = String::new();
    let mut literal = String::new();
    let mut usage = kalam_core::Usage::default();
    for answer in &answers {
        join(&mut text, &answer.text);
        join(&mut literal, answer.literal.as_deref().unwrap_or(&answer.text));
        usage.audio_tokens += answer.usage.audio_tokens;
        usage.text_tokens += answer.usage.text_tokens;
        usage.out_tokens += answer.usage.out_tokens;
    }
    let literal = answers.iter().any(|a| a.literal.is_some()).then_some(literal);
    last.route.backup = answers.iter().any(|a| a.route.backup);
    last.route.live = answers.iter().all(|a| a.route.live);
    let first_at = answers.iter().filter_map(|a| a.first_at).min().unwrap_or(released);

    let rewrite = job.kind.get() == JobKind::Dictate(Mode::Rewrite) && !answers.iter().all(|a| a.polished);
    let mut literal = literal;
    if rewrite {
        if let Some((polished, spent)) = polish(job, &text, literal.as_deref()).await {
            literal = literal.or(Some(std::mem::replace(&mut text, polished)));
            usage.audio_tokens += spent.audio_tokens;
            usage.text_tokens += spent.text_tokens;
            usage.out_tokens += spent.out_tokens;
        }
    }
    let first_ms = if job.words.borrow().iter().any(|w| !w.is_empty()) && !job.whole_clip {
        0.0
    } else {
        millis(first_at.saturating_duration_since(released))
    };
    Ok(Transcript { text, literal, route: last.route, usage, first_ms, final_ms: millis(released.elapsed()) })
}

/// Gets the ordinary connection to Google ready, in case a backup is needed. The question costs no quota and also tells
/// early that the key or the model is no good.
async fn warm_up(job: &Rc<Job>) {
    const STILL_WARM: Duration = Duration::from_secs(50);
    let cx = &job.cx;
    let Some(who) = job.plan().ready.into_iter().find(|c| c.engine == crate::ids::GEMINI_CLIP) else { return };
    let Some(key) = job.config.keys.get("gemini") else { return };
    if cx.warmed_at.get().is_some_and(|at| at.elapsed() < STILL_WARM) {
        return;
    }
    match crate::keytest::ask_gemini(&cx.net, &job.config.endpoints.gemini_https, key, &who.model).await {
        Err(EngineError::Connect(_)) => job.unreachable.set(true),
        Err(e @ (EngineError::BadKey(_) | EngineError::ModelGone(_))) => cx.note_failure(&who.model, &e),
        _ => cx.warmed_at.set(Some(Instant::now())),
    }
}

/// The piece that is being spoken right now.
struct Recording {
    job: Rc<Job>,
    index: usize,
    recorder: Recorder,
    pauses: Pauses,
    spoken: usize,
    live: Option<LiveRun>,
    lost: Option<EngineError>,
    asked: Vec<String>,
    local: Option<LocalRun>,
    live_tries: u32,
    dial_again_at: Option<Instant>,
    leaving_since: Option<Instant>,
}

impl Recording {
    fn start(job: Rc<Job>) -> Recording {
        let mut rec = Recording {
            job,
            index: 0,
            recorder: Recorder::new(),
            pauses: Pauses::new(),
            spoken: 0,
            live: None,
            lost: None,
            asked: vec![],
            local: None,
            live_tries: 0,
            dial_again_at: None,
            leaving_since: None,
        };
        rec.engage();
        rec
    }

    /// Starts whoever can listen while the user talks.
    fn engage(&mut self) {
        let ready = self.job.plan().ready;
        // Another engine at the top of the user's list is asked first, so nothing is streamed.
        if let Some(who) = ready.first().filter(|c| c.is_live()) {
            self.start_live(who.clone());
        }
        // The offline engine needs a gigabyte, so it only comes when the others look bad.
        if ready.first().is_none_or(Candidate::is_local) || self.job.cx.offline.get() {
            self.start_local();
        }
    }

    fn start_live(&mut self, who: Candidate) {
        if self.live_tries >= LIVE_TRIES {
            return;
        }
        self.live_tries += 1;
        let live = LiveRun::start(&self.job, who);
        live.replay(self.recorder.pcm());
        self.live = Some(live);
        self.lost = None;
    }

    fn start_local(&mut self) {
        if self.local.is_some() {
            return;
        }
        self.local = LocalRun::listen(&self.job.cx, self.job.id, self.index, &self.job.config.settings);
        if let Some(local) = &self.local {
            self.recorder.pcm().chunks(FRAME_SAMPLES).for_each(|f| local.push(Frame::from(f)));
        }
    }

    /// Returns the finished piece when the speech was cut here.
    fn hear(&mut self, frame: Frame) -> Option<Piece> {
        let voiced = self.pauses.hear(&frame);
        self.spoken += if voiced { frame.len() } else { 0 };
        self.recorder.push(&frame);
        if let Some(local) = &self.local {
            local.push(frame.clone());
        }
        if let Some(live) = &self.live {
            live.turn.push(frame, voiced);
        }
        let (t, long, quiet) = (&self.job.cx.tuning, length(self.recorder.samples()), self.pauses.quiet());
        let too_long = may_cut(long, quiet, t.cut_after, t.cut_at);
        let leaving = self.leaving_since.is_some_and(|at| quiet >= LEAVING_PAUSE || at.elapsed() >= LEAVING_LIMIT);
        let new_live = self.wants_new_live() && long >= NEW_LIVE_AFTER && quiet >= NEW_LIVE_PAUSE;
        (too_long || leaving || new_live).then(|| {
            let mut piece = self.close(Instant::now());
            piece.deadline = piece.closed_at + NO_HURRY;
            self.engage();
            piece
        })
    }

    /// The live engine broke off after it had heard something. The sound up to here goes to another engine, and a new
    /// socket takes over at the next pause; so no model gets the same sound twice.
    fn wants_new_live(&self) -> bool {
        self.live.is_none()
            && self.dial_again_at.is_none()
            && self.live_tries < LIVE_TRIES
            && self.lost.as_ref().is_some_and(|e| e.is_transport() || matches!(e, EngineError::Server(_)))
    }

    /// Hands over the piece spoken so far and starts an empty one.
    fn close(&mut self, now: Instant) -> Piece {
        let live = self.live.take();
        if let Some(live) = &live {
            live.turn.end();
            self.asked.push(live.who.model.clone());
        }
        let clip = std::mem::replace(&mut self.recorder, Recorder::new()).finish();
        let piece = Piece {
            index: self.index,
            clip: Rc::new(clip),
            live,
            lost: self.lost.take(),
            asked: std::mem::take(&mut self.asked),
            local: self.local.take(),
            voiced: -1.0,
            spoken: secs(std::mem::take(&mut self.spoken)),
            closed_at: now,
            deadline: now,
        };
        self.index += 1;
        self.dial_again_at = None;
        self.leaving_since = None;
        piece
    }

    /// What the live engine reports, or None when it is time to dial again. Waits forever if there is nothing to wait for.
    async fn live_event(&mut self) -> Option<LiveEvent> {
        match (&mut self.live, self.dial_again_at) {
            (Some(live), _) => Some(live.turn.next().await),
            (None, Some(at)) => {
                sleep_until(at).await;
                None
            }
            (None, None) => std::future::pending().await,
        }
    }

    fn on_live(&mut self, event: Option<LiveEvent>) {
        let Some(event) = event else {
            self.dial_again_at = None;
            if let Some(who) = self.job.plan().ready.into_iter().find(Candidate::is_live) {
                self.start_live(who);
            }
            return;
        };
        let Some(live) = &mut self.live else { return };
        let had_started = live.attempt.is_some();
        match live.on_event(&self.job, self.index, event) {
            Some(LiveEvent::GoAway) => {
                self.leaving_since.get_or_insert_with(Instant::now);
            }
            Some(LiveEvent::Failed(e)) => {
                if had_started {
                    self.asked.push(live.who.model.clone());
                } else if matches!(e, EngineError::ModelGone(_)) {
                    // The next live model can take over from the first word.
                    self.dial_again_at = Some(Instant::now());
                } else if e.is_transport() && self.live_tries < LIVE_TRIES {
                    // It never got any sound, so it can simply be tried again.
                    self.dial_again_at = Some(Instant::now() + DIAL_AGAIN);
                }
                if matches!(e, EngineError::Connect(_)) || !self.job.plan().ready.iter().any(|c| !c.is_local()) {
                    self.start_local();
                }
                self.lost = Some(e);
                self.live = None;
            }
            // Over before the end signal: the server gave up on this turn. Another engine writes it down.
            Some(LiveEvent::Done(_)) => {
                self.asked.push(live.who.model.clone());
                self.lost = Some(EngineError::Dropped("the live turn ended early".into()));
                self.live = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_that_was_cut_out_is_no_failure() {
        let mut results = Results::default();
        let piece = |index| Piece {
            index,
            clip: Rc::new(Clip::new(Arc::new(vec![0; 320]), 0..320)),
            live: None,
            lost: None,
            asked: vec![],
            local: None,
            voiced: -1.0,
            spoken: 0.0,
            closed_at: Instant::now(),
            deadline: Instant::now(),
        };
        results.add(piece(0), Err(FailReason::NoSpeech));
        results.add(piece(1), Err(FailReason::Timeout));
        results.add(piece(2), Ok(Answer::default()));
        assert_eq!((results.good.len(), results.failed.len()), (1, 1));
    }
}
