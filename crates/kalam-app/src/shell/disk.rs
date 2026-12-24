//! The data thread: the only one that touches settings, keys, history and recordings after the start.
use crate::log;
use kalam_core::data::Store;
use kalam_core::{Frame, JobId};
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
            // Kalam closes in the middle of a dictation: it is written down at the next start.
            store.audio.recording_ids().into_iter().for_each(|id| close(&mut store, id));
        })?;
        Ok((Disk { jobs }, thread))
    }

    /// Never blocks. The job reports back by itself, usually through the queue.
    pub fn run(&self, job: impl FnOnce(&mut Store) + Send + 'static) {
        // Fails only while the app is closing.
        let _ = self.jobs.send(Box::new(job));
    }

    pub fn start_recording(&self, id: JobId) {
        self.run(move |store| {
            if let Err(error) = store.audio.start(id) {
                log!("recording {id}: {error}");
            }
        });
    }

    /// Sound of a recording that is over is not wanted any more: it was still on its way when the user cancelled.
    pub fn record(&self, id: JobId, frame: Frame) {
        self.run(move |store| {
            if store.audio.is_recording(id) {
                if let Err(error) = store.audio.append(id, &frame) {
                    log!("recording {id}: {error}");
                }
            }
        });
    }

    pub fn end_recording(&self, id: JobId) {
        self.run(move |store| close(store, id));
    }
}

fn close(store: &mut Store, id: JobId) {
    if let Err(error) = store.audio.close(id) {
        log!("recording {id}: {error}");
    }
}
