//! The helper process (`--local-engine`): one thread reads the app's messages and cuts phrases, the main thread runs the
//! model. When the app goes away, its end of the pipe closes and the helper is gone at once, whatever it was doing.
use super::model::Model;
use super::onnx::{SessionOptions, Stop};
use super::segment::{Phrase, Segmenter};
use super::wire::{self, FromHelper, Problem, ToHelper};
use super::{os, repair, LocalLang};
use std::collections::{HashMap, VecDeque};
use std::io::{stdin, stdout, BufReader};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// With less free memory than this the PC would start swapping, which helps nobody.
const MIN_MEMORY: u64 = 1_300 << 20;
/// With this much, the faster and larger layout of the weights is used.
const PLENTY_OF_MEMORY: u64 = 3_500 << 20;

struct Job {
    lang: LocalLang,
    live: bool,
    segments: Segmenter,
    /// The key is up: somebody is waiting.
    finishing: bool,
}

enum Work {
    Decode(Phrase),
    Done,
}

struct Task {
    job: u64,
    lang: LocalLang,
    work: Work,
}

#[derive(Default)]
struct Queue {
    jobs: HashMap<u64, Job>,
    /// Somebody is waiting for these.
    live: VecDeque<Task>,
    /// Retries and the offline queue: only when nothing live is waiting.
    later: VecDeque<Task>,
    running: Option<(u64, Arc<Stop>)>,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    news: Condvar,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Returns the exit code. Only comes back after a failure: normally the app ends this process.
pub fn run() -> i32 {
    os::refuse_power_saving();
    os::set_urgent(false);
    let mut input = BufReader::with_capacity(64 * 1024, stdin());
    let Ok(Some(ToHelper::Load { dir })) = wire::read_from_app(&mut input) else { return 2 };
    let shared = Arc::new(Shared::default());
    let listener = shared.clone();
    let listen = move || {
        while let Ok(Some(message)) = wire::read_from_app(&mut input) {
            listener.handle(message);
        }
        os::exit_now(0)
    };
    if std::thread::Builder::new().name("listen".into()).spawn(listen).is_err() {
        return 2;
    }
    let Err((problem, message)) = work(&dir, &shared);
    say(&FromHelper::Fatal { problem, message });
    1
}

fn say(message: &FromHelper) {
    if wire::write_message(&mut stdout().lock(), message).is_err() {
        os::exit_now(0);
    }
}

fn work(dir: &Path, shared: &Shared) -> Result<std::convert::Infallible, (Problem, String)> {
    let started = Instant::now();
    let memory = os::free_memory().unwrap_or(PLENTY_OF_MEMORY);
    if memory < MIN_MEMORY {
        return Err((Problem::Memory, format!("only {} MB of memory free", memory >> 20)));
    }
    let options = SessionOptions { threads: os::model_threads(), prepack: memory >= PLENTY_OF_MEMORY };
    let model = Model::load(dir, &options).map_err(|e| (Problem::Load, e))?;
    say(&FromHelper::Ready { load_ms: ms_since(started), runtime: model.runtime_version().into() });
    loop {
        let (task, stop) = shared.next(&model).map_err(|e| (Problem::Decode, e))?;
        let Task { job, lang, work } = task;
        match work {
            Work::Done => say(&FromHelper::Done { job }),
            Work::Decode(phrase) => {
                let started = Instant::now();
                say(&FromHelper::Working { secs: seconds(phrase.pcm.len()) });
                let text = repair::transcribe(&phrase, lang, |pcm, arabic| model.transcribe(pcm, arabic, &stop));
                if shared.finished_and_wanted(job) {
                    let text = text.map_err(|e| (Problem::Decode, e))?;
                    say(&FromHelper::Phrase { job, text, end: phrase.end, decode_ms: ms_since(started) });
                }
            }
        }
    }
}

impl Shared {
    fn handle(&self, message: ToHelper) {
        let queue = &mut *self.queue();
        match message {
            ToHelper::Load { .. } => {}
            ToHelper::Begin { job, lang, live, start } => {
                queue.jobs.insert(job, Job { lang, live, segments: Segmenter::new(start), finishing: false });
            }
            ToHelper::Audio { job: id, pcm } => {
                let Some(job) = queue.jobs.get_mut(&id) else { return };
                let (lang, tasks) = (job.lang, if job.live { &mut queue.live } else { &mut queue.later });
                let before = tasks.len();
                job.segments.push(&pcm, |phrase| tasks.push_back(Task { job: id, lang, work: Work::Decode(phrase) }));
                if tasks.len() > before {
                    self.news.notify_one();
                }
            }
            ToHelper::Finish { job: id } => {
                // A finished job stays known until its last answer is out, so that it can still be cancelled.
                let Some(job) = queue.jobs.get_mut(&id) else { return };
                let segments = std::mem::replace(&mut job.segments, Segmenter::new(0));
                let (lang, tasks) = (job.lang, if job.live { &mut queue.live } else { &mut queue.later });
                let rest = segments.finish().into_iter().map(Work::Decode).chain([Work::Done]);
                tasks.extend(rest.map(|work| Task { job: id, lang, work }));
                job.finishing = true;
                queue.set_priority();
                self.news.notify_one();
            }
            ToHelper::Cancel { job } => {
                queue.forget(job);
                if let Some((_, stop)) = queue.running.take_if(|(running, _)| *running == job) {
                    stop.stop();
                }
            }
        }
    }

    /// Waits for the next thing to do.
    fn next(&self, model: &Model) -> Result<(Task, Arc<Stop>), String> {
        let stop = Arc::new(model.stopper()?);
        let mut queue = self.queue();
        loop {
            if let Some(task) = queue.live.pop_front().or_else(|| queue.later.pop_front()) {
                match task.work {
                    Work::Done => queue.forget(task.job),
                    Work::Decode(_) => queue.running = Some((task.job, stop.clone())),
                }
                return Ok((task, stop));
            }
            queue = self.news.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// False when the job was cancelled while it was being decoded.
    fn finished_and_wanted(&self, job: u64) -> bool {
        self.queue().running.take().is_some_and(|(running, _)| running == job)
    }
}

impl Queue {
    fn forget(&mut self, id: u64) {
        self.jobs.remove(&id);
        self.live.retain(|t| t.job != id);
        self.later.retain(|t| t.job != id);
        self.set_priority();
    }

    fn set_priority(&self) {
        os::set_urgent(self.jobs.values().any(|job| job.finishing));
    }
}

fn seconds(samples: usize) -> f32 {
    samples as f32 / kalam_core::SAMPLE_RATE as f32
}

fn ms_since(start: Instant) -> f32 {
    start.elapsed().as_secs_f32() * 1000.0
}
