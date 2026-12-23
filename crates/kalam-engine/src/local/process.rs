//! A running helper as the app sees it: a queue in, events out. Pipes are only touched by two threads of their own, so a
//! helper that stops reading or writing cannot hold up anything else.
use super::wire::{self, FromHelper, ToHelper};
use super::{os, LocalLang};
use kalam_core::Frame;
use std::ops::Range;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Audio of a job, shared with whoever else keeps it.
#[derive(Clone)]
pub enum Samples {
    Frame(Frame),
    Clip(Arc<Vec<i16>>, Range<usize>),
}

impl Samples {
    pub fn get(&self) -> &[i16] {
        match self {
            Samples::Frame(frame) => frame,
            Samples::Clip(pcm, range) => &pcm[range.clone()],
        }
    }
}

pub enum Order {
    Message(ToHelper),
    Audio { job: u64, samples: Samples, skip: usize },
}

pub enum HelperEvent {
    Said(FromHelper),
    /// The process ended, or talks nonsense. Nothing comes after this.
    Gone(String),
}

pub struct Process {
    child: Option<Child>,
    orders: Sender<Order>,
    _leash: Option<os::Leash>,
}

impl Process {
    /// `on_event` is called on the reader thread.
    pub fn start(
        (program, args): &(PathBuf, Vec<String>),
        dir: PathBuf,
        on_event: impl Fn(HelperEvent) + Send + 'static,
    ) -> std::io::Result<Process> {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        os::prepare(&mut command);
        let mut child = command.spawn()?;
        let leash = os::Leash::tie(&child);
        let (orders, queue) = channel();
        let pipes = child.stdin.take().zip(child.stdout.take());
        let mut process = Process { child: Some(child), orders, _leash: leash };
        // From here on a failure drops `process`, which ends the child.
        let (mut input, mut output) = pipes.ok_or(std::io::ErrorKind::BrokenPipe)?;
        process.child_thread("kalam-local-write", move || write(&queue, &mut input))?;
        process.child_thread("kalam-local-read", move || {
            on_event(loop {
                match wire::read_from_helper(&mut output) {
                    Ok(Some(message)) => on_event(HelperEvent::Said(message)),
                    Ok(None) => break HelperEvent::Gone("the helper ended".into()),
                    Err(e) => break HelperEvent::Gone(format!("the helper broke off: {e}")),
                }
            })
        })?;
        process.say(ToHelper::Load { dir });
        Ok(process)
    }

    fn child_thread(&mut self, name: &str, body: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
        thread::Builder::new().name(name.into()).stack_size(128 * 1024).spawn(body).map(drop)
    }

    pub fn say(&self, message: ToHelper) {
        self.order(Order::Message(message));
    }

    pub fn begin(&self, job: u64, lang: LocalLang, live: bool, start: u64) {
        self.say(ToHelper::Begin { job, lang, live, start });
    }

    /// Kills the process and waits until it is really gone: before that, Windows does not let go of its files.
    /// Gives up after `limit`.
    pub fn end(mut self, limit: Duration) {
        let deadline = Instant::now() + limit;
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Never blocks. When the writer is gone, so is the helper, and the reader says so.
    pub fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        // Fails only when it has ended already.
        let _ = child.kill();
        if !matches!(child.try_wait(), Ok(Some(_))) {
            // A process stuck inside a driver can take its time to go. Nobody waits for it here.
            let _ = thread::Builder::new().stack_size(64 * 1024).spawn(move || child.wait());
        }
    }
}

fn write(queue: &Receiver<Order>, input: &mut impl std::io::Write) {
    while let Ok(order) = queue.recv() {
        let written = match &order {
            Order::Message(message) => wire::write_message(input, message),
            Order::Audio { job, samples, skip } => {
                wire::write_audio(input, *job, samples.get().get(*skip..).unwrap_or_default())
            }
        };
        if written.is_err() {
            return;
        }
    }
}
