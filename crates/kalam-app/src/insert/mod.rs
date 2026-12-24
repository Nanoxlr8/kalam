//! Puts text into the control the user was in: direct edit messages, clipboard transaction, typed characters. One at a time.
//!
//! * [`InsertThread::insert`] and [`InsertThread::replace`] are answered with exactly one [`InsertDone`], within about 4.5 s
//!   even when the target app is frozen. After `Held` nothing lands any more: a paste key that is still waiting in a frozen
//!   app finds the text withdrawn.
//! * The clipboard only ever hands the text to the target app, and gives the user's own content back afterwards.
//! * A worker thread does the work and a supervisor watches it. If another program manages to hang the worker, it is replaced.
mod clipboard;
pub mod keys;
pub mod rules;
mod worker;

use self::worker::{Event, Reply, Signals, Task, NO_JOB};
use kalam_core::settings::InsertMethod;
use kalam_core::{Field, HoldReason, InsertOutcome, JobId, Target};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct InsertRequest {
    pub id: JobId,
    pub text: String,
    pub target: Target,
    pub field: Field,
    pub method: InsertMethod,
    /// Paste into whatever is focused now instead of returning to `target` ("Insert here", "paste last").
    /// `target.hwnd == 0` means the same.
    pub at_current_focus: bool,
}

/// Take back `old`, which Kalam typed last at this place, and type `text` instead (nothing, when it is empty).
/// If `old` is not right before the caret any more, nothing changes and the answer is `Held(Error)`.
#[derive(Clone, Debug)]
pub struct ReplaceRequest {
    pub id: JobId,
    pub old: String,
    pub text: String,
    pub target: Target,
    pub field: Field,
    pub method: InsertMethod,
}

#[derive(Clone, Debug)]
pub struct InsertDone {
    pub id: JobId,
    pub outcome: InsertOutcome,
    /// From the request until the app had the text.
    pub ms: f32,
}

type OnSelection = Box<dyn FnOnce(Option<String>) + Send>;

enum Message {
    Do(Task),
    Selection(Box<Target>, Duration, OnSelection),
    Cancel(JobId),
    /// From the worker with this number.
    Reply(u64, Reply),
    Stop(Sender<()>),
}

/// Cheap to clone, callable from any thread, never blocks.
#[derive(Clone)]
pub struct InsertThread {
    inbox: Sender<Message>,
}

/// Lets the context thread borrow the clipboard worker, so that only one thread ever touches the clipboard.
static RUNNING: Mutex<Option<Sender<Message>>> = Mutex::new(None);

impl InsertThread {
    /// `on_done` is called on the insert thread.
    pub fn spawn(on_done: impl Fn(InsertDone) + Send + 'static) -> std::io::Result<InsertThread> {
        let (inbox, messages) = channel();
        let supervisor = Supervisor {
            on_done: Box::new(on_done),
            replies: inbox.clone(),
            queue: VecDeque::new(),
            worker: None,
            running: None,
            serial: 0,
        };
        std::thread::Builder::new().name("kalam-insert".into()).stack_size(256 * 1024).spawn(move || supervisor.run(&messages))?;
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = Some(inbox.clone());
        Ok(InsertThread { inbox })
    }

    /// Key-down: copy the user's clipboard while they talk. An insert need not follow.
    pub fn prepare(&self, _id: JobId) {
        let _ = self.inbox.send(Message::Do(Task::Prepare));
    }

    pub fn insert(&self, request: InsertRequest) {
        let _ = self.inbox.send(Message::Do(Task::Insert(Box::new(request), Instant::now())));
    }

    pub fn replace(&self, request: ReplaceRequest) {
        let _ = self.inbox.send(Message::Do(Task::Replace(Box::new(request), Instant::now())));
    }

    /// Do not type it any more. It is still answered: with `Held(Error)`, or with the truth if it had already arrived.
    pub fn cancel(&self, id: JobId) {
        let _ = self.inbox.send(Message::Cancel(id));
    }

    /// An ordinary copy that stays on the clipboard.
    pub fn copy(&self, text: String) {
        let _ = self.inbox.send(Message::Do(Task::Copy(text)));
    }

    /// The selected text of an app that does not show it otherwise: Ctrl+C, with the clipboard put back.
    /// Always answered within 700 ms.
    pub fn read_selection(&self, target: Target, done: impl FnOnce(Option<String>) + Send + 'static) {
        let _ = self.inbox.send(Message::Selection(Box::new(target), Duration::from_millis(650), Box::new(done)));
    }

    /// Before the program ends: gives the user their clipboard back. Waits for that, a second at most.
    pub fn shutdown(&self) {
        let (done, finished) = channel();
        if self.inbox.send(Message::Stop(done)).is_ok() {
            let _ = finished.recv_timeout(Duration::from_millis(1000));
        }
    }
}

/// As [`InsertThread::read_selection`], for the context thread.
pub(crate) fn copy_selection(target: Target, within: Duration, done: impl FnOnce(Option<String>) + Send + 'static) {
    let inbox = RUNNING.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let message = Message::Selection(Box::new(target), within, Box::new(done));
    let Some(inbox) = inbox else { return refuse(message) };
    if let Err(unsent) = inbox.send(message) {
        refuse(unsent.0);
    }
}

fn refuse(message: Message) {
    if let Message::Selection(_, _, done) = message {
        done(None);
    }
}

// ------------------------------------------------------------------ the supervisor

/// A worker that is this late is stuck in another program.
const STUCK: Duration = Duration::from_millis(300);
/// Copying a clipboard and putting it back.
const TIDYING: Duration = Duration::from_secs(5);

struct WorkerHandle {
    thread: JoinHandle<()>,
    number: u64,
    tasks: Sender<Task>,
    signals: Arc<Signals>,
}

/// Who still waits for an answer.
enum Asker {
    Nobody,
    Insert(JobId, Instant),
    Selection(OnSelection),
}

struct Running {
    asker: Asker,
    /// The asker gets an answer by then, whatever happens.
    until: Instant,
}

enum Waiting {
    Task(Task),
    Selection(Box<Target>, Instant, OnSelection),
}

struct Supervisor {
    on_done: Box<dyn Fn(InsertDone) + Send>,
    replies: Sender<Message>,
    queue: VecDeque<Waiting>,
    worker: Option<WorkerHandle>,
    running: Option<Running>,
    serial: u64,
}

impl Supervisor {
    fn run(mut self, messages: &Receiver<Message>) {
        loop {
            let message = match self.next_deadline() {
                Some(until) => messages.recv_timeout(until.saturating_duration_since(Instant::now())),
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(Message::Do(task)) => self.queue.push_back(Waiting::Task(task)),
                Ok(Message::Selection(target, within, done)) => {
                    self.queue.push_back(Waiting::Selection(target, Instant::now() + within, done));
                }
                Ok(Message::Cancel(id)) => self.cancel(id),
                Ok(Message::Reply(number, reply)) => {
                    if self.worker.as_ref().is_some_and(|worker| worker.number == number) {
                        self.on_reply(reply);
                    }
                }
                Ok(Message::Stop(done)) => {
                    self.stop(messages);
                    let _ = done.send(());
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.enforce_deadlines();
            self.start_next();
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        let queued = self.queue.iter().filter_map(|waiting| match waiting {
            Waiting::Selection(_, until, _) => Some(*until),
            Waiting::Task(_) => None,
        });
        queued.chain(self.running.as_ref().map(|running| running.until)).min()
    }

    fn enforce_deadlines(&mut self) {
        let now = Instant::now();
        // An answer that comes too late is worth nothing to a voice edit.
        let (late, rest): (VecDeque<_>, VecDeque<_>) =
            self.queue.drain(..).partition(|waiting| matches!(waiting, Waiting::Selection(_, until, _) if *until <= now));
        self.queue = rest;
        late.into_iter().for_each(|waiting| refuse_waiting(waiting, &self.on_done));
        let is_late = self.running.as_ref().is_some_and(|running| running.until <= now);
        if !is_late {
            return;
        }
        match self.running.take() {
            // The copy may still be on its way back; the worker gets time to finish.
            Some(Running { asker: Asker::Selection(done), .. }) => {
                done(None);
                self.running = Some(Running { asker: Asker::Nobody, until: now + TIDYING });
            }
            Some(running) => {
                self.abandon();
                self.fail(running.asker, HoldReason::TargetBusy);
            }
            None => {}
        }
    }

    /// The other program keeps the thread. It stops as soon as it is let go, and touches nothing on the way out.
    fn abandon(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.signals.abandoned.store(true, Ordering::SeqCst);
            worker.signals.wake.set();
        }
    }

    fn fail(&self, asker: Asker, reason: HoldReason) {
        match asker {
            Asker::Nobody => {}
            Asker::Insert(id, since) => {
                let ms = since.elapsed().as_secs_f32() * 1000.0;
                (self.on_done)(InsertDone { id, outcome: InsertOutcome::Held(reason), ms });
            }
            Asker::Selection(done) => done(None),
        }
    }

    fn cancel(&mut self, id: JobId) {
        let is_it = |waiting: &Waiting| match waiting {
            Waiting::Task(Task::Insert(request, _)) => request.id == id,
            Waiting::Task(Task::Replace(request, _)) => request.id == id,
            _ => false,
        };
        if let Some(waiting) = self.queue.iter().position(is_it).and_then(|at| self.queue.remove(at)) {
            refuse_waiting(waiting, &self.on_done);
            return;
        }
        let is_running = matches!(&self.running, Some(Running { asker: Asker::Insert(running, _), .. }) if *running == id);
        if let Some(worker) = self.worker.as_ref().filter(|_| is_running) {
            worker.signals.cancelled.store(id, Ordering::SeqCst);
            worker.signals.wake.set();
        }
    }

    fn on_reply(&mut self, reply: Reply) {
        match reply {
            Reply::Inserted(done) => {
                if let Some(running) = &mut self.running {
                    (running.asker, running.until) = (Asker::Nobody, Instant::now() + TIDYING);
                }
                (self.on_done)(done);
            }
            Reply::Selection(selection) => {
                if let Some(running) = &mut self.running {
                    let asker = std::mem::replace(&mut running.asker, Asker::Nobody);
                    running.until = Instant::now() + TIDYING;
                    if let Asker::Selection(done) = asker {
                        done(selection);
                    }
                }
            }
            Reply::Free => self.running = None,
            Reply::Broken => {
                self.worker = None;
                if let Some(running) = self.running.take() {
                    self.fail(running.asker, HoldReason::Error);
                }
            }
        }
    }

    fn start_next(&mut self) {
        while self.running.is_none() {
            let Some(waiting) = self.queue.pop_front() else { return };
            let now = Instant::now();
            let (task, asker, until) = match waiting {
                Waiting::Selection(target, until, done) => (Task::Selection(target, until - STUCK / 6), Asker::Selection(done), until),
                Waiting::Task(task) => {
                    let (asker, until) = match &task {
                        Task::Insert(request, since) => (Asker::Insert(request.id, *since), *since + rules::ANSWER_WITHIN + STUCK),
                        Task::Replace(request, since) => (Asker::Insert(request.id, *since), *since + rules::ANSWER_WITHIN + STUCK),
                        _ => (Asker::Nobody, now + Duration::from_secs(2)),
                    };
                    (task, asker, until)
                }
            };
            if self.hand_over(task) {
                self.running = Some(Running { asker, until });
            } else {
                self.fail(asker, HoldReason::Error);
            }
        }
    }

    /// Starts a worker if there is none, or if the last one ended after a panic.
    fn hand_over(&mut self, mut task: Task) -> bool {
        for _ in 0..2 {
            if self.worker.is_none() {
                self.worker = self.start_worker();
            }
            let Some(worker) = &self.worker else { return false };
            worker.signals.cancelled.store(NO_JOB, Ordering::SeqCst);
            match worker.tasks.send(task) {
                Ok(()) => {
                    worker.signals.wake.set();
                    return true;
                }
                Err(unsent) => {
                    task = unsent.0;
                    self.worker = None;
                }
            }
        }
        false
    }

    fn start_worker(&mut self) -> Option<WorkerHandle> {
        self.serial += 1;
        let (number, replies) = (self.serial, self.replies.clone());
        let (tasks, inbox) = channel();
        let signals = Arc::new(Signals {
            wake: Event::new().ok()?,
            abandoned: AtomicBool::new(false),
            cancelled: AtomicU64::new(NO_JOB),
        });
        let own = signals.clone();
        let body = move || worker::run(own, &inbox, |reply| drop(replies.send(Message::Reply(number, reply))));
        let thread = std::thread::Builder::new().name("kalam-typing".into()).stack_size(512 * 1024).spawn(body).ok()?;
        Some(WorkerHandle { thread, number, tasks, signals })
    }

    /// Lets the current insert finish, then ends the worker, which puts the clipboard back on its way out.
    fn stop(&mut self, messages: &Receiver<Message>) {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.queue.drain(..).for_each(|waiting| refuse_waiting(waiting, &self.on_done));
        let until = Instant::now() + Duration::from_millis(600);
        while self.running.is_some() {
            match messages.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Message::Reply(_, reply)) => self.on_reply(reply),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if let Some(worker) = self.worker.take() {
            drop(worker.tasks);
            worker.signals.wake.set();
            while !worker.thread.is_finished() && Instant::now() < until + STUCK {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

fn refuse_waiting(waiting: Waiting, on_done: &dyn Fn(InsertDone)) {
    let held = |id, since: Instant| {
        on_done(InsertDone { id, outcome: InsertOutcome::Held(HoldReason::Error), ms: since.elapsed().as_secs_f32() * 1000.0 });
    };
    match waiting {
        Waiting::Selection(_, _, done) => done(None),
        Waiting::Task(Task::Insert(request, since)) => held(request.id, since),
        Waiting::Task(Task::Replace(request, since)) => held(request.id, since),
        Waiting::Task(_) => {}
    }
}
