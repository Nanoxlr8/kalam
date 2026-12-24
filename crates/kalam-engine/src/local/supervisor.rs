//! The thread behind `LocalHandle`. It owns every job, starts and kills the helper, and answers exactly once per job.
//! Pure bookkeeping: everything that can block (pipes, disk, network) happens on other threads.
use super::install::{self, Installer};
use super::process::{HelperEvent, Order, Process, Samples};
use super::wire::{FromHelper, Problem, ToHelper};
use super::{LocalConfig, LocalError, LocalOptions, LocalText, OnPartial};
use crate::LocalModelState;
use kalam_core::{Frame, JobId, SAMPLE_RATE};
use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

type Answer = oneshot::Sender<Result<LocalText, LocalError>>;

/// Starting the process and reading about a gigabyte from a slow disk.
const LOAD_LIMIT: Duration = Duration::from_secs(60);
/// A helper that owes us something may be silent this long, plus twice the length of the phrase it works on.
const SILENCE_LIMIT: Duration = Duration::from_secs(10);
/// After two failures in a row nobody tries again for a while.
const TIME_OUT: Duration = Duration::from_secs(60);
/// A killed process is normally gone within milliseconds.
const EXIT_LIMIT: Duration = Duration::from_secs(5);
/// A whole clip is handed over in pieces of one second.
const PIECE: usize = SAMPLE_RATE as usize;

pub enum Command {
    Warm,
    Begin { id: JobId, options: LocalOptions, on_partial: Option<OnPartial> },
    Push { id: JobId, frame: Frame },
    Finish { id: JobId, answer: Answer },
    Cancel { id: JobId },
    Clip { id: JobId, options: LocalOptions, pcm: Arc<Vec<i16>>, answer: Answer },
    Download,
    Remove,
    Install(install::Event),
    Helper { number: u32, event: HelperEvent },
    Shutdown,
}

/// What the handle can answer without asking the thread.
pub struct Shared {
    state: Mutex<LocalModelState>,
    blocked_until: Mutex<Option<Instant>>,
    on_state: Box<dyn Fn(LocalModelState) + Send + Sync>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(state: LocalModelState, on_state: Box<dyn Fn(LocalModelState) + Send + Sync>) -> Shared {
        Shared { state: Mutex::new(state), blocked_until: Mutex::new(None), on_state }
    }

    pub fn state(&self) -> LocalModelState {
        lock(&self.state).clone()
    }

    pub fn available(&self) -> bool {
        self.installed() && lock(&self.blocked_until).is_none_or(|until| Instant::now() >= until)
    }

    fn installed(&self) -> bool {
        matches!(*lock(&self.state), LocalModelState::Ready)
    }

    pub fn set(&self, state: LocalModelState) {
        *lock(&self.state) = state.clone();
        (self.on_state)(state);
    }
}

struct Job {
    options: LocalOptions,
    live: bool,
    on_partial: Option<OnPartial>,
    /// Audio the helper has not finished yet, for a second helper if the first one dies.
    audio: VecDeque<Samples>,
    /// Position of the first of these samples in the job.
    audio_start: u64,
    /// Samples of the job that are done.
    done: u64,
    total: u64,
    text: LocalText,
    /// Set when the key went up.
    waiting: Option<(Answer, Instant)>,
    /// It cannot be done any more; told when the key goes up.
    failed: Option<LocalError>,
}

impl Job {
    fn new(options: LocalOptions, live: bool, on_partial: Option<OnPartial>) -> Job {
        Job {
            options,
            live,
            on_partial,
            audio: VecDeque::new(),
            audio_start: 0,
            done: 0,
            total: 0,
            text: LocalText::default(),
            waiting: None,
            failed: None,
        }
    }

    fn add(&mut self, samples: Samples) {
        self.total += samples.get().len() as u64;
        self.audio.push_back(samples);
    }

    fn phrase(&mut self, text: &str, end: u64, decode_ms: f32) {
        self.done = end.min(self.total);
        while let Some(first) = self.audio.front() {
            let after = self.audio_start + first.get().len() as u64;
            if after > self.done {
                break;
            }
            self.audio_start = after;
            self.audio.pop_front();
        }
        self.text.phrases += 1;
        self.text.decode_ms += decode_ms;
        if !text.is_empty() {
            join(&mut self.text.text, text);
            if let Some(tell) = &self.on_partial {
                tell(&self.text.text);
            }
        }
    }

    fn answer(mut self, error: Option<LocalError>) {
        let Some((answer, since)) = self.waiting.take() else { return };
        self.text.wait_ms = since.elapsed().as_secs_f32() * 1000.0;
        self.text.audio_secs = self.total as f32 / SAMPLE_RATE as f32;
        // The router may have stopped waiting; then nobody needs the answer.
        let _ = answer.send(error.map_or(Ok(self.text), Err));
    }

    /// Tells a helper everything it needs to know about this job.
    fn hand_over(&self, id: JobId, helper: &Helper) {
        helper.process.begin(id, self.options.lang, self.live, self.done);
        let mut skip = (self.done - self.audio_start) as usize;
        for samples in &self.audio {
            helper.process.order(Order::Audio { job: id, samples: samples.clone(), skip });
            skip = 0;
        }
        if self.waiting.is_some() {
            helper.process.say(ToHelper::Finish { job: id });
        }
    }
}

/// The model ends every phrase like a sentence. When the next one goes on in small letters, it was only a pause.
fn join(text: &mut String, next: &str) {
    let goes_on = next.starts_with(|c: char| c.is_ascii_lowercase());
    if goes_on && text.ends_with('.') && !text.ends_with("..") {
        text.pop();
    }
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(next);
}

struct Helper {
    process: Process,
    /// Tells its events from those of an earlier helper.
    number: u32,
    ready: bool,
    /// Length of the phrase it is working on.
    working: Option<f32>,
    last_sign: Instant,
}

pub struct Supervisor {
    config: LocalConfig,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    jobs: BTreeMap<JobId, Job>,
    helper: Option<Helper>,
    helpers: u32,
    /// Helpers lost in a row.
    losses: u32,
    last_use: Instant,
    installer: Option<Installer>,
    remove_next: bool,
}

impl Supervisor {
    pub fn new(config: LocalConfig, shared: Arc<Shared>, commands: Sender<Command>) -> Supervisor {
        Supervisor {
            config,
            shared,
            commands,
            jobs: BTreeMap::new(),
            helper: None,
            helpers: 0,
            losses: 0,
            last_use: Instant::now(),
            installer: None,
            remove_next: false,
        }
    }

    pub fn run(mut self, inbox: &Receiver<Command>) {
        loop {
            let next = match self.deadline() {
                Some(at) => match inbox.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match inbox.recv() {
                    Ok(command) => Some(command),
                    Err(_) => break,
                },
            };
            match next {
                Some(Command::Shutdown) => break,
                Some(command) => self.handle(command),
                None => self.time_is_up(),
            }
        }
        self.helper = None;
        self.fail_all(&LocalError::Cancelled);
        if let Some(installer) = self.installer.take() {
            installer.cancel();
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Warm => {
                self.last_use = Instant::now();
                self.need_helper();
            }
            Command::Begin { id, options, on_partial } => self.begin(id, Job::new(options, true, on_partial)),
            Command::Push { id, frame } => self.push(id, Samples::Frame(frame)),
            Command::Finish { id, answer } => self.finish(id, answer),
            Command::Cancel { id } => self.cancel(id),
            Command::Clip { id, options, pcm, answer } => {
                self.begin(id, Job::new(options, false, None));
                for from in (0..pcm.len()).step_by(PIECE) {
                    self.push(id, Samples::Clip(pcm.clone(), from..(from + PIECE).min(pcm.len())));
                }
                self.finish(id, answer);
            }
            Command::Download => self.download(),
            Command::Remove => self.remove(),
            Command::Install(event) => self.installer_says(event),
            Command::Helper { number, event } => self.helper_says(number, event),
            Command::Shutdown => {}
        }
    }

    // ---- jobs

    fn begin(&mut self, id: JobId, mut job: Job) {
        self.last_use = Instant::now();
        // An id is never reused; if it is, the newer job counts.
        self.cancel(id);
        if !self.shared.installed() {
            job.failed = Some(LocalError::NotInstalled);
        } else if !self.shared.available() {
            job.failed = Some(LocalError::Helper("it failed twice a moment ago".into()));
        }
        let usable = job.failed.is_none();
        let already_running = self.helper.is_some();
        self.jobs.insert(id, job);
        if usable {
            self.need_helper();
        }
        if already_running {
            if let (Some(helper), Some(job)) = (&self.helper, self.jobs.get(&id)) {
                job.hand_over(id, helper);
            }
        }
    }

    fn push(&mut self, id: JobId, samples: Samples) {
        self.last_use = Instant::now();
        let Some(job) = self.jobs.get_mut(&id).filter(|job| job.failed.is_none() && job.waiting.is_none()) else { return };
        job.add(samples.clone());
        if let Some(helper) = &self.helper {
            helper.process.order(Order::Audio { job: id, samples, skip: 0 });
        }
    }

    fn finish(&mut self, id: JobId, answer: Answer) {
        let now = Instant::now();
        self.last_use = now;
        let Some(job) = self.jobs.get_mut(&id).filter(|job| job.waiting.is_none()) else {
            let _ = answer.send(Err(LocalError::Cancelled));
            return;
        };
        job.waiting = Some((answer, now));
        if let Some(error) = job.failed.take() {
            self.answer(id, Some(error));
        } else if let Some(helper) = &mut self.helper {
            helper.last_sign = now;
            helper.process.say(ToHelper::Finish { job: id });
        }
    }

    fn cancel(&mut self, id: JobId) {
        if let Some(job) = self.jobs.remove(&id) {
            job.answer(Some(LocalError::Cancelled));
            if let Some(helper) = &self.helper {
                helper.process.say(ToHelper::Cancel { job: id });
            }
        }
    }

    fn answer(&mut self, id: JobId, error: Option<LocalError>) {
        if let Some(job) = self.jobs.remove(&id) {
            job.answer(error);
        }
    }

    /// Jobs whose key is still down learn it when it goes up.
    fn fail_all(&mut self, error: &LocalError) {
        for job in self.jobs.values_mut() {
            job.failed = Some(error.clone());
            job.audio.clear();
        }
        let waiting: Vec<JobId> = self.jobs.iter().filter(|(_, job)| job.waiting.is_some()).map(|(id, _)| *id).collect();
        for id in waiting {
            self.answer(id, Some(error.clone()));
        }
    }

    // ---- the helper process

    /// Starts a helper if there is none and gives it all open jobs.
    fn need_helper(&mut self) {
        if self.helper.is_some() || !self.shared.available() {
            return;
        }
        self.helpers += 1;
        let number = self.helpers;
        let commands = self.commands.clone();
        let tell = move |event| {
            let _ = commands.send(Command::Helper { number, event });
        };
        let started = self
            .config
            .helper_program()
            .and_then(|program| Process::start(&program, install::model_dir(&self.config.dir), tell));
        match started {
            Ok(process) => {
                let helper = Helper { process, number, ready: false, working: None, last_sign: Instant::now() };
                for (id, job) in self.jobs.iter().filter(|(_, job)| job.failed.is_none()) {
                    job.hand_over(*id, &helper);
                }
                self.helper = Some(helper);
            }
            Err(e) => self.give_up(&LocalError::Helper(format!("cannot start the helper: {e}"))),
        }
    }

    fn helper_says(&mut self, number: u32, event: HelperEvent) {
        let Some(helper) = self.helper.as_mut().filter(|helper| helper.number == number) else { return };
        helper.last_sign = Instant::now();
        match event {
            HelperEvent::Said(FromHelper::Ready { .. }) => helper.ready = true,
            HelperEvent::Said(FromHelper::Working { secs }) => helper.working = Some(secs),
            HelperEvent::Said(FromHelper::Phrase { job, text, end, decode_ms }) => {
                helper.working = None;
                self.losses = 0;
                self.last_use = Instant::now();
                if let Some(job) = self.jobs.get_mut(&job) {
                    job.phrase(&text, end, decode_ms);
                }
            }
            HelperEvent::Said(FromHelper::Done { job }) => {
                self.losses = 0;
                self.last_use = Instant::now();
                self.answer(job, None);
            }
            HelperEvent::Said(FromHelper::Fatal { problem: Problem::Memory, .. }) => self.give_up(&LocalError::NoMemory),
            HelperEvent::Said(FromHelper::Fatal { problem, message }) => {
                self.lost_helper(message, problem == Problem::Load);
            }
            HelperEvent::Gone(why) => self.lost_helper(why, false),
        }
    }

    fn lost_helper(&mut self, why: String, cannot_load: bool) {
        self.helper = None;
        self.losses += 1;
        for job in self.jobs.values_mut() {
            job.text.restarted = true;
        }
        if self.losses < 2 {
            if !self.jobs.is_empty() {
                self.need_helper();
            }
        } else {
            self.give_up(&LocalError::Helper(why));
            if cannot_load {
                let message = "The offline engine cannot be started. Download it again.".into();
                self.shared.set(LocalModelState::Failed { message });
            }
        }
    }

    fn give_up(&mut self, error: &LocalError) {
        self.helper = None;
        self.losses = 0;
        *lock(&self.shared.blocked_until) = Some(Instant::now() + TIME_OUT);
        self.fail_all(error);
    }

    // ---- time

    fn deadline(&self) -> Option<Instant> {
        let helper = self.helper.as_ref()?;
        let owes = helper.working.is_some() || self.jobs.values().any(|job| job.waiting.is_some());
        Some(match (helper.ready, owes) {
            (false, _) => helper.last_sign + LOAD_LIMIT,
            (true, true) => {
                helper.last_sign + SILENCE_LIMIT + Duration::from_secs_f32(2.0 * helper.working.unwrap_or(0.0).max(0.0))
            }
            (true, false) => self.last_use + self.config.idle,
        })
    }

    fn time_is_up(&mut self) {
        if self.deadline().is_none_or(|at| Instant::now() < at) {
            return;
        }
        let Some(helper) = &self.helper else { return };
        if !helper.ready {
            self.lost_helper("loading the model took too long".into(), false);
        } else if helper.working.is_some() || self.jobs.values().any(|job| job.waiting.is_some()) {
            self.lost_helper("the helper stopped answering".into(), false);
        } else {
            // Nobody spoke for a while. Jobs still open now were forgotten by their owner.
            self.helper = None;
            self.jobs.clear();
        }
    }

    // ---- the files

    fn download(&mut self) {
        self.remove_next = false;
        if self.installer.is_some() || self.shared.installed() {
            return;
        }
        *lock(&self.shared.blocked_until) = None;
        let commands = self.commands.clone();
        let tell = move |event| {
            let _ = commands.send(Command::Install(event));
        };
        match Installer::start(&self.config, tell) {
            Ok(installer) => {
                self.installer = Some(installer);
                self.shared.set(LocalModelState::Downloading { percent: 0.0 });
            }
            Err(e) => self.shared.set(LocalModelState::Failed { message: format!("Could not start the download: {e}") }),
        }
    }

    fn remove(&mut self) {
        self.fail_all(&LocalError::NotInstalled);
        if let Some(helper) = self.helper.take() {
            helper.process.end(EXIT_LIMIT);
        }
        if let Some(installer) = &self.installer {
            installer.cancel();
            self.remove_next = true;
            return;
        }
        self.remove_next = false;
        self.shared.set(match install::remove(&self.config.dir) {
            Ok(()) => install::state(&self.config.dir),
            Err(e) => LocalModelState::Failed { message: format!("Could not delete the offline engine: {e}") },
        });
    }

    fn installer_says(&mut self, event: install::Event) {
        match event {
            install::Event::Progress(percent) => {
                if !self.remove_next {
                    self.shared.set(LocalModelState::Downloading { percent });
                }
            }
            install::Event::Ended(result) => {
                self.installer = None;
                if self.remove_next {
                    self.remove();
                } else {
                    self.shared.set(match result {
                        Ok(()) => LocalModelState::Ready,
                        Err(message) => LocalModelState::Failed { message },
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_inside_a_sentence_leaves_no_full_stop() {
        let mut text = String::new();
        for next in ["The bug came from the hospital.", "and two were health workers.", "Then what?", "nothing...", "ok"] {
            join(&mut text, next);
        }
        assert_eq!(text, "The bug came from the hospital and two were health workers. Then what? nothing... ok");
        let mut text = "\u{62a}\u{645}\u{627}\u{645}.".to_string();
        join(&mut text, "\u{628}\u{643}\u{631}\u{629}.");
        assert_eq!(text, "\u{62a}\u{645}\u{627}\u{645}. \u{628}\u{643}\u{631}\u{629}.");
    }

    #[test]
    fn finished_audio_is_let_go_and_the_rest_is_kept() {
        let mut job = Job::new(LocalOptions::default(), true, None);
        (0..5).for_each(|_| job.add(Samples::Frame(vec![0; 320].into())));
        job.phrase("a", 700, 1.0);
        assert_eq!((job.audio.len(), job.audio_start, job.done), (3, 640, 700));
        job.phrase("b", 9_999, 1.0);
        assert_eq!((job.audio.len(), job.audio_start, job.done), (0, 1600, 1600));
        assert_eq!((job.text.text.as_str(), job.text.phrases), ("a b", 2));
    }
}
