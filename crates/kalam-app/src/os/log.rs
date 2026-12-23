//! A small log for bug reports: what happened and how long it took. Never what was said, never a key.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const MAX_BYTES: u64 = 1_000_000;

struct Log {
    path: PathBuf,
    file: Option<File>,
    written: u64,
    started: Instant,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

/// Opens `kalam.log`, and writes panics into it too.
pub fn start(folder: &Path) {
    let path = folder.join("kalam.log");
    let mut log = Log { path, file: None, written: 0, started: Instant::now() };
    log.open();
    if LOG.set(Mutex::new(log)).is_err() {
        return;
    }
    std::panic::set_hook(Box::new(|info| write(&format!("PANIC {info}"))));
}

pub fn write(line: &str) {
    // A poisoned lock only means that another thread panicked while writing a line.
    if let Some(log) = LOG.get() {
        log.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).line(line);
    }
}

#[macro_export]
macro_rules! log {
    ($($part:tt)*) => { $crate::os::log::write(&format!($($part)*)) };
}

impl Log {
    fn open(&mut self) {
        self.file = OpenOptions::new().create(true).append(true).open(&self.path).ok();
        self.written = self.file.as_ref().and_then(|file| file.metadata().ok()).map_or(0, |meta| meta.len());
    }

    fn line(&mut self, text: &str) {
        if self.written > MAX_BYTES {
            self.file = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("old.log"));
            self.open();
        }
        let line = format!("{:.0} {:9.3} {text}\n", super::clock::now(), self.started.elapsed().as_secs_f64());
        if let Some(file) = &mut self.file {
            let _ = file.write_all(line.as_bytes());
        }
        self.written += line.len() as u64;
    }
}
