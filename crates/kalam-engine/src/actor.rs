//! The engine thread: takes orders, runs all dictations side by side, and never lets a failure in one of them out.
use crate::context::{Context, Emit};
use crate::job::{dictate, transcribe, Order};
use crate::local::LocalEngine;
use crate::plan::{health_report, plan, provider};
use crate::tuning::Tuning;
use crate::{ids, EngineConfig, EngineEvent, JobSpec};
use futures_util::future::{AbortHandle, Abortable, LocalBoxFuture};
use futures_util::stream::{FuturesUnordered, StreamExt};
use futures_util::FutureExt;
use kalam_core::{FailReason, Frame, JobId, JobKind, Mode, Transcript};
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::{sleep, Instant};

pub(crate) enum Command {
    Configure(Box<EngineConfig>),
    Refresh,
    Begin(JobSpec),
    Update(JobSpec),
    Push(JobId, Frame),
    Finish(JobId, f32),
    Cancel(JobId),
    Clip(JobSpec, Arc<Vec<i16>>, f32),
    TestKey { engine: String, key: String },
    Shutdown,
}

/// None = nobody wants an answer.
type Outcome = Option<Result<Transcript, FailReason>>;
type Work = LocalBoxFuture<'static, Done>;

enum Done {
    /// The number tells a job from an earlier one with the same id.
    Job(JobId, u64, Outcome),
    KeyTest(EngineEvent),
}

struct Running {
    number: u64,
    orders: Option<UnboundedSender<Order>>,
    stop: AbortHandle,
}

struct Actor {
    cx: Rc<Context>,
    jobs: HashMap<JobId, Running>,
    work: FuturesUnordered<Work>,
    count: u64,
}

/// Runs until `Shutdown`, or until every `Engine` is gone.
pub(crate) fn thread_main(
    mut config: EngineConfig,
    tuning: Tuning,
    local: Option<Arc<dyn LocalEngine>>,
    mut commands: UnboundedReceiver<Command>,
    emit: Emit,
) {
    // A dictation that fails only takes itself down. This loop is for the rest: start over rather than go silent.
    loop {
        let mut open: Vec<JobId> = Vec::new();
        let run = AssertUnwindSafe(|| run(&mut config, tuning, local.clone(), &mut commands, emit.clone(), &mut open));
        let problem = match std::panic::catch_unwind(run) {
            Ok(Ok(())) => return,
            Ok(Err(why)) => why,
            Err(_) => "the engine had to be restarted".to_string(),
        };
        for id in open {
            emit(EngineEvent::Failed { id, reason: FailReason::Internal(problem.clone()) });
        }
        // Should starting itself be the problem, do not spin.
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn run(
    config: &mut EngineConfig,
    tuning: Tuning,
    local: Option<Arc<dyn LocalEngine>>,
    commands: &mut UnboundedReceiver<Command>,
    emit: Emit,
    open: &mut Vec<JobId>,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let result = runtime.block_on(async {
        let cx = Rc::new(Context::new(config.clone(), tuning, local, emit)?);
        let actor = Actor { cx: cx.clone(), jobs: HashMap::new(), work: FuturesUnordered::new(), count: 0 };
        actor.aim_spare();
        actor.cx.emit(EngineEvent::Health(health_report(&cx)));
        tokio::select! {
            _ = actor.serve(commands, config, open) => {}
            _ = cx.spares.keep() => {}
            _ = watch_network(&cx) => {}
        }
        Ok(())
    });
    // A name lookup may hang for many seconds; nobody waits for it.
    runtime.shutdown_background();
    result
}

impl Actor {
    async fn serve(mut self, commands: &mut UnboundedReceiver<Command>, config: &mut EngineConfig, open: &mut Vec<JobId>) {
        loop {
            tokio::select! {
                command = commands.recv() => {
                    let Some(command) = command else { return };
                    match command {
                        Command::Shutdown => return,
                        Command::Configure(new) => {
                            *config = (*new).clone();
                            self.configure(*new);
                        }
                        other => self.on_command(other),
                    }
                }
                Some(done) = self.work.next() => self.on_done(done),
            }
            open.clear();
            open.extend(self.jobs.keys());
        }
    }

    fn on_command(&mut self, command: Command) {
        match command {
            Command::Begin(spec) => {
                let (orders, inbox) = unbounded_channel();
                let (cx, id) = (self.cx.clone(), spec.id);
                self.start(id, Some(orders), dictate(cx, spec, inbox).boxed_local());
            }
            Command::Clip(spec, pcm, voiced_secs) => {
                let (cx, id) = (self.cx.clone(), spec.id);
                self.start(id, None, transcribe(cx, spec, pcm, voiced_secs).map(Some).boxed_local());
            }
            Command::Push(id, frame) => self.order(id, Order::Sound(frame)),
            Command::Update(spec) => self.order(spec.id, Order::Update { kind: spec.kind, prompt: spec.prompt }),
            Command::Finish(id, voiced_secs) => {
                self.order(id, Order::Finish { voiced_secs });
                // The next key press may come any moment.
                self.cx.spares.dial();
            }
            Command::Cancel(id) => {
                if let Some(job) = self.jobs.remove(&id) {
                    job.stop.abort();
                    self.cx.spares.dial();
                }
            }
            Command::Refresh => {
                self.cx.net.renew();
                self.cx.warmed_at.set(None);
                self.cx.spares.renew();
                self.cx.went_offline.notify_one();
            }
            Command::TestKey { engine, key } => self.test_key(engine, key),
            Command::Configure(_) | Command::Shutdown => {}
        }
    }

    fn order(&self, id: JobId, order: Order) {
        if let Some(orders) = self.jobs.get(&id).and_then(|job| job.orders.as_ref()) {
            // A job that ended a moment ago needs nothing any more.
            let _ = orders.send(order);
        }
    }

    fn start(&mut self, id: JobId, orders: Option<UnboundedSender<Order>>, job: LocalBoxFuture<'static, Outcome>) {
        self.count += 1;
        let number = self.count;
        let (stop, stopped) = AbortHandle::new_pair();
        if let Some(old) = self.jobs.insert(id, Running { number, orders, stop }) {
            old.stop.abort();
        }
        let guarded = AssertUnwindSafe(job).catch_unwind();
        let work = Abortable::new(guarded, stopped).map(move |end| {
            let outcome = match end {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(_)) => Some(Err(FailReason::Internal("the dictation crashed".into()))),
                Err(_) => None,
            };
            Done::Job(id, number, outcome)
        });
        self.work.push(work.boxed_local());
    }

    fn on_done(&mut self, done: Done) {
        let (id, outcome) = match done {
            Done::KeyTest(event) => return self.cx.emit(event),
            // Not the newest job of that id, or cancelled: nobody waits for it.
            Done::Job(id, number, _) if self.jobs.get(&id).is_none_or(|j| j.number != number) => return,
            Done::Job(id, _, outcome) => (id, outcome),
        };
        self.jobs.remove(&id);
        match outcome {
            Some(Ok(result)) => self.cx.emit(EngineEvent::Final { id, result }),
            Some(Err(reason)) => self.cx.emit(EngineEvent::Failed { id, reason }),
            None => {}
        }
        self.cx.emit(EngineEvent::Health(health_report(&self.cx)));
    }

    fn configure(&mut self, new: EngineConfig) {
        let keys_changed = self.cx.config.borrow().keys.0 != new.keys.0;
        self.cx.config.replace(Rc::new(new));
        if keys_changed {
            self.cx.health.borrow_mut().forgive();
            self.cx.hints_refused.set(false);
            self.cx.warmed_at.set(None);
        }
        self.aim_spare();
        self.cx.emit(EngineEvent::Health(health_report(&self.cx)));
    }

    /// A spare socket is only worth it if dictations start on the live engine.
    fn aim_spare(&self) {
        let config = self.cx.config.borrow().clone();
        let first = plan(&self.cx, &config, JobKind::Dictate(Mode::Smart), None, false).ready.into_iter().next();
        let key = config.keys.get("gemini").filter(|_| first.is_some_and(|c| c.is_live()));
        self.cx.spares.aim(key.map(|key| (config.endpoints.gemini_wss.as_str(), key)));
    }

    /// `engine` is a provider ("gemini") or one of its engines. An empty key means the saved one.
    fn test_key(&mut self, engine: String, key: String) {
        let config = self.cx.config.borrow().clone();
        let service = provider(&engine).unwrap_or(&engine).to_string();
        let key = if key.trim().is_empty() { config.keys.get(&service).unwrap_or("").to_string() } else { key.trim().to_string() };
        let net = self.cx.net.clone();
        let model = health_report(&self.cx).into_iter().find(|h| h.engine == ids::GEMINI_LIVE).map_or(String::new(), |h| h.model);
        let work = async move {
            let started = Instant::now();
            let result = crate::keytest::test(&net, &config.endpoints, &service, &key, &model).await;
            let (ok, message) = result.map_or_else(|e| (false, e), |m| (true, m));
            Done::KeyTest(EngineEvent::KeyTest { engine, ok, message, ms: started.elapsed().as_secs_f32() * 1000.0 })
        };
        self.work.push(work.boxed_local());
    }
}

/// After a dictation failed for lack of a network: looks for it, less and less often, until it is back. Otherwise asleep.
async fn watch_network(cx: &Rc<Context>) {
    let mut pause = cx.tuning.probe_first;
    let mut back_at: Option<Instant> = None;
    loop {
        cx.went_offline.notified().await;
        // Back and gone again within a minute: go on where we were, or a flaky network would be asked every second.
        if back_at.is_none_or(|at| at.elapsed() > cx.tuning.probe_max) {
            pause = cx.tuning.probe_first;
        }
        while cx.offline.get() {
            tokio::select! {
                _ = sleep(pause) => pause = (pause * 2).min(cx.tuning.probe_max),
                // Windows says something changed.
                _ = cx.went_offline.notified() => {}
            }
            let config = cx.config.borrow().clone();
            let bases = [
                ("gemini", &config.endpoints.gemini_https),
                ("elevenlabs", &config.endpoints.elevenlabs_https),
                ("groq", &config.endpoints.groq_https),
            ];
            let Some((_, base)) = bases.into_iter().find(|(p, _)| config.keys.get(p).is_some()) else { continue };
            // Up to and including TLS, so the login page of a hotel does not count as the internet.
            if cx.offline.get() && cx.net.connect(base).await.is_ok() {
                cx.net.renew();
                cx.spares.renew();
                cx.reached();
                back_at = Some(Instant::now());
            }
        }
    }
}
