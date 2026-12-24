//! A Kalam.exe of our own, with its own folder, speech service and microphone, seen from the outside only.
use super::shots;
use super::support::*;
use kalam_app::context::win32;
use kalam_app::os::dpapi::Dpapi;
use kalam_core::data::audio_store::AudioStore;
use kalam_core::data::{History, HistoryRow, ListQuery, Store};
use kalam_core::{JobId, Settings};
use kalam_engine::mock::{MockServer, KEY};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

pub const LIVE: &str = "gemini-transcribe-live-1";
/// Everything the free key can fall back to when the live engine fails.
pub const BACKUPS: [&str; 3] = ["gemini-transcribe-1", "gemini-3.5-flash-lite", "gemini-3.1-flash-lite"];
pub const RESTING: &str = "Kalam: hold F8 and talk";
pub const LISTENING: &str = "Kalam: listening";
pub const WRITING: &str = "Kalam: Writing…";

/// What the pill said, and when. It is the name that screen readers read, so it is never behind what is drawn.
#[derive(Clone, Default)]
struct Diary {
    pill: Arc<AtomicIsize>,
    said: Arc<Mutex<Vec<(Instant, String)>>>,
    over: Arc<AtomicBool>,
}

pub struct App {
    pub mock: MockServer,
    pub home: PathBuf,
    child: Option<Child>,
    diary: Diary,
}

impl App {
    pub fn start() -> App {
        App::with(speech(30.0), |_| {})
    }

    /// `sound`: what the microphone hears after each opening.
    pub fn with(sound: Vec<i16>, change: impl FnOnce(&mut Settings)) -> App {
        let mut app = App::new(change);
        let bytes: Vec<u8> = sound.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        std::fs::write(app.home.join("mic.pcm"), bytes).unwrap();
        app.launch();
        app
    }

    /// Not started yet, and without a microphone.
    pub fn new(change: impl FnOnce(&mut Settings)) -> App {
        let home = temp_folder(&format!("home-{}", new_id()));
        let (mut store, _) = Store::open(&home.join("data"), Box::new(Dpapi)).unwrap();
        (store.settings.onboarded, store.settings.autostart) = (true, false);
        change(&mut store.settings);
        store.save_settings().unwrap();
        store.secrets.save("gemini", KEY).unwrap();
        let diary = Diary::default();
        let writer = diary.clone();
        std::thread::spawn(move || writer.write());
        App { mock: MockServer::start().unwrap(), home, child: None, diary }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_Kalam"));
        let server = self.mock.endpoints().gemini_https.replace("http://", "");
        command.env("KALAM_HOME", &self.home).env("KALAM_RIG_SERVER", server);
        let mic = self.home.join("mic.pcm");
        if mic.exists() {
            command.env("KALAM_RIG_MIC", mic);
        }
        command
    }

    /// Until it is ready for a dictation.
    pub fn launch(&mut self) {
        let dialled = self.mock.dialled();
        let started = Instant::now();
        let child = self.command().arg("--hidden").spawn().unwrap();
        let pid = child.id();
        self.child = Some(child);
        wait_for("the pill", ms(15_000), || {
            let pill = find_window(w!("KalamPill"), pid).unwrap_or(0);
            self.diary.pill.store(pill, Ordering::SeqCst);
            pill != 0
        });
        wait_for("the resting pill", ms(5000), || self.pill().starts_with("Kalam: hold"));
        println!("Kalam is there after {:?}", started.elapsed());
        // Its spare connection comes last. When the service is down on purpose, there is none.
        let until = Instant::now() + ms(3000);
        while self.mock.dialled() == dialled && Instant::now() < until {
            std::thread::sleep(ms(10));
        }
        std::thread::sleep(ms(300));
    }

    pub fn pid(&self) -> u32 {
        self.child.as_ref().map_or(0, Child::id)
    }

    /// As from the installer; waits until it is gone.
    pub fn quit(&mut self) {
        let started = Instant::now();
        assert!(self.command().arg("--quit").status().unwrap().success());
        self.wait_gone(ms(10_000));
        println!("quit in {:?}", started.elapsed());
    }

    pub fn kill(&mut self) {
        self.child.as_mut().unwrap().kill().unwrap();
        self.wait_gone(ms(5000));
    }

    fn wait_gone(&mut self, within: Duration) {
        let child = self.child.as_mut().unwrap();
        wait_for("the end of Kalam", within, || child.try_wait().unwrap().is_some());
        self.diary.pill.store(0, Ordering::SeqCst);
        self.child = None;
    }

    /// Starting it a second time opens the window of the one that runs.
    pub fn open_window(&self) -> isize {
        assert!(self.command().status().unwrap().success());
        let mut window = 0;
        wait_for("the main window", ms(15_000), || {
            window = find_window(w!("Kalam.Window"), self.pid()).unwrap_or(0);
            window != 0
        });
        window
    }

    // ---- what the user sees

    pub fn pill(&self) -> String {
        win32::title_of(self.diary.pill.load(Ordering::SeqCst))
    }

    /// The moment the pill began to say something like this, from `since` on.
    #[track_caller]
    pub fn says(&self, since: Instant, words: &str, within: Duration) -> Instant {
        let until = Instant::now() + within;
        loop {
            if let Some(at) = self.said(since, words) {
                return at;
            }
            assert!(Instant::now() < until, "the pill never said {words:?}, but {:#?}", self.diary_since(since));
            std::thread::sleep(ms(1));
        }
    }

    /// Unread messages show one after the other, those about an untyped text for a minute each.
    #[track_caller]
    pub fn rests(&self) {
        let since = Instant::now();
        while !self.pill().starts_with(RESTING) {
            assert!(since.elapsed() < ms(150_000), "the pill never rests: {:?}", self.diary_since(since - ms(10_000)));
            std::thread::sleep(ms(20));
        }
    }

    pub fn said(&self, since: Instant, words: &str) -> Option<Instant> {
        let said = self.diary.said.lock().unwrap();
        said.iter().find(|(at, text)| *at >= since && text.contains(words)).map(|(at, _)| *at)
    }

    pub fn diary_since(&self, since: Instant) -> Vec<(u128, String)> {
        let said = self.diary.said.lock().unwrap();
        said.iter().filter(|(at, _)| *at >= since).map(|(at, text)| ((*at - since).as_millis(), text.clone())).collect()
    }

    /// The pill and what is around it, once its movement is over.
    pub fn shot(&self, name: &str) {
        std::thread::sleep(ms(350));
        let mut area = RECT::default();
        let pill = win32::hwnd(self.diary.pill.load(Ordering::SeqCst));
        unsafe { GetWindowRect(pill, &mut area) }.unwrap();
        println!("{name}: {:?} {area:?}", self.pill());
        let (left, top) = ((area.left - 20).max(0), (area.top - 20).max(0));
        shots::screen(left, top, area.right - left + 20, area.bottom - top + 20).send(name);
    }

    // ---- what is on the disk

    /// Newest first.
    pub fn rows(&self) -> Vec<HistoryRow> {
        let history = History::open(&self.home.join("data/kalam.db")).unwrap();
        history.list(&ListQuery { limit: 500, ..ListQuery::default() }).unwrap().rows
    }

    #[track_caller]
    pub fn last_row(&self, what: &str, within: Duration, wanted: impl Fn(&HistoryRow) -> bool) -> HistoryRow {
        let until = Instant::now() + within;
        loop {
            let row = self.rows().into_iter().next();
            if let Some(row) = row.clone().filter(&wanted) {
                return row;
            }
            assert!(Instant::now() < until, "the last row is not {what}: {row:#?}\n{}", self.log());
            std::thread::sleep(ms(20));
        }
    }

    pub fn recordings(&self) -> Vec<JobId> {
        self.audio().ids()
    }

    fn audio(&self) -> AudioStore {
        AudioStore::open(&self.home.join("data/audio")).unwrap()
    }

    /// The recording is there, complete, about this long, and not silent.
    #[track_caller]
    pub fn has_recording(&self, id: JobId, secs: std::ops::Range<f32>) {
        let (audio, file) = (self.audio(), self.home.join(format!("data/audio/{id}.ogg")));
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(kalam_core::data::opus::is_complete(&bytes), "{} is not finished", file.display());
        let pcm = audio.load(id).unwrap();
        let length = pcm.len() as f32 / 16_000.0;
        let peak = pcm.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0);
        assert!(secs.contains(&length) && peak > 3000, "recording {id}: {length} s, peak {peak}");
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.home.join("local/logs/kalam.log")).unwrap_or_default()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        release_all();
        self.diary.over.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if std::thread::panicking() {
            shots::screen(0, 0, 1024, 768).send(&format!("failed-{}", std::process::id()));
            println!("--- log\n{}---", self.log());
            println!("--- the service\n{:#?}\n{:?}\n---", self.mock.seen(), self.mock.violations());
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Diary {
    fn write(self) {
        let mut last = String::new();
        while !self.over.load(Ordering::SeqCst) {
            let pill = self.pill.load(Ordering::SeqCst);
            let now = if pill == 0 { String::new() } else { win32::title_of(pill) };
            if now != last {
                self.said.lock().unwrap().push((Instant::now(), now.clone()));
                last = now;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
    }
}

// ------------------------------------------------------------------ the user

pub fn press(key: VIRTUAL_KEY) -> Instant {
    let now = Instant::now();
    user_presses(&[(key, false)]);
    now
}

pub fn release(key: VIRTUAL_KEY) -> Instant {
    let now = Instant::now();
    user_presses(&[(key, true)]);
    now
}

/// Holds the key while talking. The moments of the press and the release.
pub fn hold(time: Duration) -> (Instant, Instant) {
    let down = press(VK_F8);
    std::thread::sleep(time);
    (down, release(VK_F8))
}

pub fn tap(key: VIRTUAL_KEY) -> Instant {
    let down = press(key);
    std::thread::sleep(ms(60));
    release(key);
    down
}

/// Something with syllables, two a second.
pub fn speech(secs: f32) -> Vec<i16> {
    let sample = |i: usize| {
        let t = i as f32 / 16_000.0;
        let syllable = (t * 4.0 * std::f32::consts::PI).sin().max(0.0);
        ((t * 1_400.0).sin() * syllable * 9_000.0) as i16
    };
    (0..(secs * 16_000.0) as usize).map(sample).collect()
}
