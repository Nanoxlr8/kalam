//! The app itself: one hidden window on the UI thread. Events come in through the queue, the orchestrator decides, and
//! this module hands its effects to the workers. Nothing here waits for anything.
use crate::capture::{CaptureEvent, CaptureThread, Mic, MicChoice};
use crate::context::{ContextReady, ContextThread};
use crate::input::{Hotkeys, InputEvent, InputThread};
use crate::insert::{InsertDone, InsertThread};
use crate::log;
use crate::os::{self, clock, instance, keepalive, theme, Folders};
use crate::pill::{Moved, Pill, PillLook};
use crate::tray::{Tray, TrayCommand, TrayLook};
use crate::window::{Look, MainWindow, Placement, WindowEvent};
use kalam_core::data::{HistoryRow, Store};
use kalam_core::orchestrator::{Input, Now, Orchestrator, PillButton, PillPhase};
use kalam_core::settings::Settings;
use kalam_engine::{Engine, EngineConfig, EngineEvent, EngineHealth, Keys, LocalModelState};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

mod disk;
mod effects;
mod events;
mod page;
mod queue;

use disk::Disk;
use page::{CallId, Page};
use queue::{Queue, WM_QUEUE};

type Error = Box<dyn std::error::Error>;

/// For the workers to finish when Kalam quits.
const PATIENCE: Duration = Duration::from_secs(8);
const WEBVIEW_DOWNLOAD: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const TICK_TIMER: usize = 1;
const TICK_MS: u32 = 100;
const DAY: Duration = Duration::from_secs(86_400);
/// Where the main window was, kept among the settings.
const WINDOW_PLACE: &str = "window";

/// Everything that can happen, from every thread.
pub enum Event {
    Key(InputEvent),
    Capture(CaptureEvent),
    Context(ContextReady),
    Engine(EngineEvent),
    Inserted(InsertDone),
    Pill(PillButton),
    PillMoved(Moved),
    Tray(TrayCommand),
    Window(WindowEvent),
    /// Straight to the orchestrator.
    Feed(Input),
    /// Saved; the new settings are in force from now on.
    Settings(Box<Settings>),
    Keys(Keys),
    Row(Box<HistoryRow>),
    Copy(String),
}

pub struct App {
    hwnd: HWND,
    started: Instant,
    folders: Folders,
    queue: Queue<Event>,
    brain: Orchestrator,
    /// Texts from around the caret stay out of here: only what the prompts need.
    keys: Keys,
    input: InputThread,
    capture: CaptureThread,
    context: ContextThread,
    insert: InsertThread,
    engine: Engine,
    disk: Disk,
    page: Page,
    pill: Pill,
    tray: Tray,
    // --- what the page asks for
    mics: Vec<Mic>,
    engines: Vec<EngineHealth>,
    local_model: LocalModelState,
    phase: &'static str,
    /// The page to show as soon as the window has loaded.
    goto: Option<String>,
    /// The page is waiting for a key press.
    capturing_key: Option<CallId>,
    window_visible: bool,
    last_level: Instant,
    paused: bool,
    /// "Start with Windows", for the thread that sets it up.
    autostart: Sender<bool>,
    housekept: Instant,
    /// Speech seconds of recordings, for "Retry".
    voiced: HashMap<u64, f32>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// A message came while the app was busy with another one.
    static MISSED: Cell<bool> = const { Cell::new(false) };
}

/// Runs Kalam until the user quits. `hidden`: started by Windows, so without the main window.
pub fn run(folders: Folders, hidden: bool) -> Result<(), Error> {
    let started = Instant::now();
    let (store, opened) = Store::open(&folders.data, Box::new(os::dpapi::Dpapi))?;
    log!("start {} settings {:?} migrated {}", env!("CARGO_PKG_VERSION"), opened.settings, opened.migrated);
    if !matches!(opened.history, kalam_core::data::HistoryCondition::Fine) {
        log!("history: {:?}", opened.history);
    }
    let first_run = !store.settings.onboarded;
    let hwnd = hidden_window()?;
    let (app, data_thread) = App::new(hwnd, started, folders, store)?;
    let queue = app.queue.clone();
    APP.with(|slot| *slot.borrow_mut() = Some(app));
    queue.attach(hwnd);
    if !hidden || first_run {
        with_app(|app| app.show_window("home"));
    }
    log!("ready after {} ms", started.elapsed().as_millis());
    let mut message = MSG::default();
    // SAFETY: the usual message loop.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    // Nobody reads its messages any more, so a new start must not find it: it waits for us instead.
    // SAFETY: made above, on this thread.
    let _ = unsafe { DestroyWindow(hwnd) };
    // Whatever a driver or another program does, quitting ends.
    std::thread::spawn(|| {
        std::thread::sleep(PATIENCE);
        log!("a worker did not stop; leaving anyway");
        std::process::exit(0);
    });
    // Dropping the app stops the workers and closes the queue of the data thread, which then finishes what it has.
    let app = APP.with(|slot| slot.borrow_mut().take());
    if let Some(app) = app {
        // Gives the user's clipboard back.
        app.insert.shutdown();
        app.engine.shutdown();
        app.page.0.close();
    }
    let _ = data_thread.join();
    log!("end");
    Ok(())
}

fn hidden_window() -> windows::core::Result<HWND> {
    // SAFETY: a window class of our own with a matching callback.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: instance::WINDOW_CLASS,
            ..Default::default()
        });
        // A normal window that is never shown, not a message-only one: only those hear that Windows is shutting down.
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            instance::WINDOW_CLASS,
            w!("Kalam"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

/// Skipped when the app is busy with another message, which happens when Windows delivers one in the middle of a call.
/// The queue is then looked at again right after.
fn with_app(job: impl FnOnce(&mut App)) {
    APP.with(|slot| match slot.try_borrow_mut() {
        Ok(mut app) => {
            if let Some(app) = app.as_mut() {
                job(app);
                if MISSED.take() {
                    app.queue.attach(app.hwnd);
                }
            }
        }
        Err(_) => MISSED.set(true),
    });
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_QUEUE => {
            with_app(App::drain);
        }
        WM_TIMER if wparam.0 == TICK_TIMER => {
            with_app(|app| app.feed(Input::Tick));
        }
        WM_SETTINGCHANGE => {
            with_app(App::refresh_look);
        }
        WM_QUERYENDSESSION => return LRESULT(1),
        WM_ENDSESSION if wparam.0 != 0 => {
            log!("Windows is ending the session");
            // SAFETY: ends the loop in `run`.
            unsafe { PostQuitMessage(0) };
        }
        WM_CLOSE => {
            // An installer, or a tool that closes programs. The keep-alive check brings Kalam back if it was not wanted.
            log!("asked to close from outside");
            // SAFETY: as above.
            unsafe { PostQuitMessage(0) };
        }
        _ if message == instance::message() => {
            if wparam.0 == 1 {
                log!("asked to quit from outside: --quit");
                // SAFETY: as above.
                unsafe { PostQuitMessage(0) };
            } else {
                with_app(|app| app.show_window("home"));
            }
        }
        // SAFETY: passing on what Windows gave us.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn keys_of(store: &Store) -> Keys {
    Keys(store.secrets.all())
}

/// Turns a worker's reports into events of the queue.
fn report<T: 'static>(queue: &Queue<Event>, wrap: fn(T) -> Event) -> impl Fn(T) + Send + Sync + 'static {
    let queue = queue.clone();
    move |event| queue.send(wrap(event))
}

impl App {
    fn new(
        hwnd: HWND,
        started: Instant,
        folders: Folders,
        mut store: Store,
    ) -> Result<(App, JoinHandle<()>), Error> {
        let queue = Queue::<Event>::default();
        let settings = store.settings.clone();
        let keys = keys_of(&store);
        let mut brain = Orchestrator::new(settings.clone(), store.next_id()?);
        if let Ok(stats) = store.stats_home(clock::now(), &clock::utc_offset) {
            if let Some(text) = stats.last.and_then(|row| row.text) {
                brain.set_last_text(text);
            }
        }
        let waiting = store.recover(clock::now()).unwrap_or_default();
        for id in waiting {
            if let Ok(Some(row)) = store.row(id) {
                queue.send(Event::Feed(Input::RetryRow { id, kind: row.kind }));
            }
        }
        let (disk, data_thread) = Disk::spawn(store)?;

        let engine = Engine::spawn(engine_config(&settings, &keys, &folders), report(&queue, Event::Engine));
        let capture = {
            let (queue, engine, disk) = (queue.clone(), engine.clone(), disk.clone());
            // Sound goes straight to the disk and the engine, not through the UI thread.
            CaptureThread::spawn(MicChoice::from(&settings), move |event| match event {
                CaptureEvent::Frame { id, frame } => {
                    engine.push(id, frame.clone());
                    disk.record(id, frame);
                }
                event => queue.send(Event::Capture(event)),
            })?
        };
        let page = Page(Arc::new(MainWindow::new(folders.web_cache(), report(&queue, Event::Window))));
        let app = App {
            hwnd,
            started,
            input: InputThread::spawn(Hotkeys::from(&settings), report(&queue, Event::Key))?,
            context: ContextThread::spawn(report(&queue, Event::Context))?,
            insert: InsertThread::spawn(report(&queue, Event::Inserted))?,
            pill: Pill::create(pill_look(&settings), report(&queue, Event::Pill), report(&queue, Event::PillMoved))?,
            tray: Tray::create(tray_look(&settings, &[], false, false), report(&queue, Event::Tray))?,
            folders,
            brain,
            keys,
            capture,
            engine,
            disk,
            page,
            mics: vec![],
            engines: vec![],
            local_model: LocalModelState::NotInstalled { download_mb: 0 },
            phase: "idle",
            goto: None,
            capturing_key: None,
            window_visible: false,
            last_level: started,
            paused: false,
            autostart: latest(set_autostart),
            housekept: started,
            voiced: HashMap::new(),
            queue,
        };
        app.queue.send(Event::Settings(Box::new(settings)));
        app.queue.send(Event::Keys(app.keys.clone()));
        app.housekeep();
        Ok((app, data_thread))
    }

    fn drain(&mut self) {
        for event in self.queue.take() {
            self.on_event(event);
        }
    }

    fn now(&self) -> Now {
        self.started.elapsed()
    }

    fn settings(&self) -> &Settings {
        &self.brain.settings
    }

    /// Lets the orchestrator decide, and carries out what it wants.
    fn feed(&mut self, input: Input) {
        self.feed_at(self.now(), input);
    }

    fn feed_at(&mut self, at: Now, input: Input) {
        for effect in self.brain.handle(at, input) {
            self.carry_out(effect);
        }
    }

    fn show_window(&mut self, name: &str) {
        let place = self.settings().extra.get(WINDOW_PLACE).cloned();
        let place = place.and_then(|value| serde_json::from_value::<Placement>(value).ok());
        if self.page.0.is_open() {
            self.page.event("goto", json!({ "page": name }));
        } else {
            self.goto = Some(name.into());
        }
        self.page.0.open(self.look(), place);
        self.window_visible = true;
    }

    fn look(&self) -> Look {
        let settings = self.settings();
        Look {
            dark: theme::is_dark(&settings.ui_theme),
            lang: settings.ui_lang.clone(),
            theme: settings.ui_theme.clone(),
        }
    }

    /// Colours, language and menus follow the settings.
    fn refresh_look(&mut self) {
        self.page.0.set_look(self.look());
        self.pill.set_look(pill_look(self.settings()));
        self.refresh_tray();
    }

    fn refresh_tray(&mut self) {
        let recording = matches!(self.phase, "arming" | "listening");
        self.tray.set(tray_look(self.settings(), &self.mics, self.paused, recording));
    }

    /// Deletes recordings that are old enough. At start and once a day, along with other work, so no timer is needed.
    fn housekeep(&self) {
        self.disk.run(|store| {
            if let Err(error) = store.housekeep(clock::now()) {
                log!("housekeeping: {error}");
            }
        });
    }

    fn quit(&self) {
        log!("the user quit");
        keepalive::user_quit(&self.folders.local);
        // SAFETY: ends the loop in `run`.
        unsafe { PostQuitMessage(0) };
    }
}

/// Writes to the registry and talks to a Windows service, which can take a while.
fn set_autostart(on: bool) {
    if let Err(error) = os::autostart::set(on) {
        log!("start with Windows: {error}");
    }
    keepalive::set(on);
}

/// A thread that brings something to the value it was last sent. Values that are out of date or change nothing are
/// skipped, and two are never worked on at the same time.
fn latest<T: Clone + PartialEq + Send + 'static>(apply: impl Fn(T) + Send + 'static) -> Sender<T> {
    let (sender, values) = channel::<T>();
    std::thread::spawn(move || {
        let mut now = None;
        while let Ok(value) = values.recv() {
            let value = values.try_iter().last().unwrap_or(value);
            if now.as_ref() != Some(&value) {
                apply(value.clone());
                now = Some(value);
            }
        }
    });
    sender
}

fn engine_config(settings: &Settings, keys: &Keys, folders: &Folders) -> EngineConfig {
    #[cfg(not(feature = "rig"))]
    let endpoints = kalam_engine::Endpoints::default();
    #[cfg(feature = "rig")]
    let endpoints = crate::rig::endpoints();
    EngineConfig {
        settings: settings.clone(),
        keys: keys.clone(),
        endpoints,
        local_dir: folders.local_model(),
    }
}

fn pill_look(settings: &Settings) -> PillLook {
    PillLook {
        lang: settings.ui_lang.clone(),
        theme: settings.ui_theme.clone(),
        mode: settings.pill,
        hotkey: settings.hotkey.clone(),
        pos: settings.pill_pos,
        places: settings.pill_places.clone(),
    }
}

fn tray_look(settings: &Settings, mics: &[Mic], paused: bool, recording: bool) -> TrayLook {
    TrayLook {
        lang: settings.ui_lang.clone(),
        theme: settings.ui_theme.clone(),
        hotkey: settings.hotkey.clone(),
        mode: settings.mode,
        mics: mics.to_vec(),
        mic_id: settings.mic_id.clone(),
        mic_name: settings.mic_name.clone(),
        autostart: settings.autostart,
        paused,
        recording,
    }
}

/// Name of the phase for the page.
fn phase_name(phase: PillPhase) -> &'static str {
    match phase {
        PillPhase::Idle => "idle",
        PillPhase::Arming => "arming",
        PillPhase::Listening => "listening",
        PillPhase::Working => "working",
        PillPhase::Done => "done",
        PillPhase::Held => "held",
        PillPhase::Notice => "notice",
        PillPhase::Error => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_flipped_quickly_ends_where_the_user_left_it() {
        let (done, applied) = channel();
        let (go, wait) = channel();
        let switch = latest(move |on: bool| {
            wait.recv().unwrap();
            done.send(on).unwrap();
        });
        let next = || applied.recv_timeout(Duration::from_secs(5)).unwrap();
        switch.send(true).unwrap();
        go.send(()).unwrap();
        assert!(next());
        switch.send(false).unwrap();
        // It is busy with "off" by now; what comes meanwhile is settled in one step, or none.
        std::thread::sleep(Duration::from_millis(100));
        [true, false, true].into_iter().for_each(|on| switch.send(on).unwrap());
        (0..3).for_each(|_| go.send(()).unwrap());
        assert_eq!((next(), next()), (false, true));
        switch.send(true).unwrap();
        assert!(applied.recv_timeout(Duration::from_millis(200)).is_err(), "nothing changed, nothing to do");
    }
}
