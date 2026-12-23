//! The main window: a normal window with the page of `ui/` in a web view. It lives on a thread of its own, so a slow web
//! view can never make the pill stutter. Closing it ends the thread, the web view and its processes: the memory goes
//! back to Windows.
use crate::log;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

mod files;
mod host;
mod web;

#[derive(Clone, Debug)]
pub enum WindowEvent {
    /// JSON from the page, see docs/BRIDGE.md.
    Message(String),
    /// Shown, minimised (false) or restored.
    Visible(bool),
    /// About to close; the place and size for next time.
    Closed(Placement),
    /// The web view of Windows is missing or broken.
    Failed(String),
}

/// Outer rectangle in physical pixels: left, top, width, height.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Placement {
    pub rect: [i32; 4],
    pub maximized: bool,
}

/// Everything needed so that the first frame already has the right colours.
#[derive(Clone, Debug)]
pub struct Look {
    pub dark: bool,
    /// "en" or "ar"
    pub lang: String,
    /// "dark", "light" or "system"
    pub theme: String,
}

type OnEvent = Arc<dyn Fn(WindowEvent) + Send + Sync>;

enum Command {
    Show,
    Post(String),
    Look(Look),
    Close,
}

/// Cheap calls only: every method just leaves a note for the window's thread.
pub struct MainWindow {
    cache: PathBuf,
    on_event: OnEvent,
    live: Arc<Mutex<Option<host::Remote>>>,
}

impl MainWindow {
    pub fn new(cache: PathBuf, on_event: impl Fn(WindowEvent) + Send + Sync + 'static) -> MainWindow {
        MainWindow { cache, on_event: Arc::new(on_event), live: Arc::default() }
    }

    /// Opens the window, or brings it to the front.
    pub fn open(&self, look: Look, placement: Option<Placement>) {
        let mut live = lock(&self.live);
        if let Some(remote) = live.as_ref() {
            remote.send(Command::Show);
            return;
        }
        let remote = host::Remote::default();
        *live = Some(remote.clone());
        let setup = host::Setup {
            look,
            placement,
            cache: self.cache.clone(),
            on_event: self.on_event.clone(),
            live: self.live.clone(),
        };
        let started = std::thread::Builder::new().name("window".into()).spawn(move || host::run(setup, remote));
        if let Err(error) = started {
            log!("window thread: {error}");
            *live = None;
        }
    }

    /// Sends an event or a reply to the page. Dropped when no window is open: the page asks for everything at start.
    pub fn post(&self, json: String) {
        self.send(Command::Post(json));
    }

    pub fn set_look(&self, look: Look) {
        self.send(Command::Look(look));
    }

    pub fn close(&self) {
        self.send(Command::Close);
    }

    pub fn is_open(&self) -> bool {
        lock(&self.live).is_some()
    }

    /// Owner for file dialogs. 0 = not open.
    pub fn handle(&self) -> isize {
        lock(&self.live).as_ref().map_or(0, host::Remote::handle)
    }

    fn send(&self, command: Command) {
        if let Some(remote) = lock(&self.live).as_ref() {
            remote.send(command);
        }
    }
}

/// The data behind these locks is valid at every moment, so a panic elsewhere is no reason to give up.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
