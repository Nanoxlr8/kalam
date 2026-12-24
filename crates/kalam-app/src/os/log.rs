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
    std::panic::set_hook(Box::new(|info| write(&crash(info))));
}

/// Where it happened, and why only if the reason is a fixed text: others can quote what was being worked on, such as
/// "byte index 3 is not a char boundary" with the dictated text behind it.
fn crash(info: &std::panic::PanicHookInfo) -> String {
    let place = info.location().map(ToString::to_string).unwrap_or_default();
    let reason = info.payload().downcast_ref::<&'static str>().copied().unwrap_or("");
    format!("PANIC {place} {reason}")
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_crash_is_logged_without_the_text_it_happened_on() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        std::panic::set_hook(Box::new(move |info| sink.lock().unwrap().push(crash(info))));
        let dictated = String::from("سر private words");
        let cut = dictated.clone();
        assert!(std::thread::spawn(move || cut[..1].len()).join().is_err());
        assert!(std::thread::spawn(|| panic!("a fixed reason")).join().is_err());
        let _ = std::panic::take_hook();
        let lines = lines.lock().unwrap().join("\n");
        assert!(lines.contains("log.rs"), "{lines}");
        assert!(lines.contains("a fixed reason"), "{lines}");
        assert!(!lines.contains("private words"), "{lines}");
    }
}
