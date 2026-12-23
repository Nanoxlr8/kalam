//! The data thread: the only one that touches settings, keys, history and recordings after the start.
use crate::log;
use kalam_core::data::Store;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Sender};
use std::thread::JoinHandle;

type Job = Box<dyn FnOnce(&mut Store) + Send>;

/// Cheap to clone. Jobs run one after the other, in the order they were given.
#[derive(Clone)]
pub struct Disk {
    jobs: Sender<Job>,
}

impl Disk {
    pub fn spawn(mut store: Store) -> std::io::Result<(Disk, JoinHandle<()>)> {
        let (jobs, inbox) = channel::<Job>();
        let thread = std::thread::Builder::new().name("data".into()).spawn(move || {
            for job in inbox {
                if catch_unwind(AssertUnwindSafe(|| job(&mut store))).is_err() {
                    log!("a data job failed");
                }
            }
        })?;
        Ok((Disk { jobs }, thread))
    }

    /// Never blocks. The job reports back by itself, usually through the queue.
    pub fn run(&self, job: impl FnOnce(&mut Store) + Send + 'static) {
        // Fails only while the app is closing.
        let _ = self.jobs.send(Box::new(job));
    }
}
