//! Microphone capture (WASAPI) on its own thread, plus the start/stop sounds.
//!
//! `kalam-capture` decides, `kalam-mic` talks to the audio driver, `kalam-devices` keeps the list of microphones and
//! `kalam-sound` plays. Only the first one reports to the app, and it never touches a driver: if a dying device hangs
//! one of the others, that thread is left behind and the recording goes on with a new one.
mod devices;
mod recorder;
mod sounds;
#[cfg(feature = "rig")]
mod tape;
mod tone;
mod wasapi;

use kalam_core::orchestrator::Sound;
use kalam_core::{FailReason, Frame, JobId, Settings};
use recorder::Recorder;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
#[cfg(feature = "rig")]
use tape::Driver;
#[cfg(not(feature = "rig"))]
use wasapi::Driver;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Mic {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub bluetooth: bool,
}

#[derive(Clone, Debug)]
pub enum CaptureEvent {
    /// First real samples are in: the user may speak. `mic` is the one in use; it is not the chosen one when that is
    /// missing.
    Started {
        id: JobId,
        mic: String,
    },
    /// 20 ms, 16 kHz mono, in order, including any pre-roll.
    Frame {
        id: JobId,
        frame: Frame,
    },
    /// 25 times a second. 0.0 only when the microphone delivers nothing but zeros.
    Level {
        id: JobId,
        level: f32,
        voiced: bool,
    },
    /// Always the last event of a recording that started, unless it was aborted.
    Ended {
        id: JobId,
        voiced_secs: f32,
        total_secs: f32,
        peak: f32,
    },
    /// Nothing was recorded.
    Failed {
        id: JobId,
        reason: FailReason,
    },
    /// The microphone disappeared mid-recording. `Ended` follows with what was captured.
    Lost {
        id: JobId,
    },
    Devices(Vec<Mic>),
    TestLevel(f32),
}

/// What the settings say about the microphone and the sounds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MicChoice {
    /// None = the Windows default.
    pub id: Option<String>,
    /// How to call it when it cannot be found.
    pub name: Option<String>,
    /// Keep it open between dictations, with the last half second in memory.
    pub warm: bool,
    /// 0 (silent) to 100.
    pub sound_volume: u32,
}

impl From<&Settings> for MicChoice {
    fn from(settings: &Settings) -> Self {
        MicChoice {
            id: settings.mic_id.clone(),
            name: settings.mic_name.clone(),
            warm: settings.mic_warm,
            sound_volume: settings.sound_volume,
        }
    }
}

enum Order {
    SetMic(MicChoice),
    Start(JobId),
    Stop(JobId, Duration),
    Abort(JobId),
    Test(bool, Option<String>),
    Play(Sound),
    Refresh,
    Quit,
}

enum Message {
    Order(Order),
    /// From the driver thread, about the stream with this number.
    Mic(u32, recorder::Report),
    /// From the device thread.
    Mics(Vec<Mic>),
    Unplugged(String),
}

/// The capture thread. No method waits for it; dropping this closes the microphone and ends it.
pub struct CaptureThread {
    orders: Sender<Message>,
}

impl CaptureThread {
    /// `on_event` runs on the capture thread and must return at once. `Devices` comes first.
    pub fn spawn(
        choice: MicChoice,
        on_event: impl FnMut(CaptureEvent) + Send + 'static,
    ) -> std::io::Result<CaptureThread> {
        let (orders, inbox) = channel();
        let mailbox = orders.clone();
        let body = move || run(choice, &mailbox, &inbox, on_event);
        std::thread::Builder::new().name("kalam-capture".into()).stack_size(512 * 1024).spawn(body)?;
        Ok(CaptureThread { orders })
    }

    /// Cheap when nothing changed. A recording that is running keeps its microphone.
    pub fn set_mic(&self, choice: MicChoice) {
        self.send(Order::SetMic(choice));
    }

    /// Answered with `Started` or `Failed` within three seconds.
    pub fn start(&self, id: JobId) {
        self.send(Order::Start(id));
    }

    /// Records `tail` more, then `Ended` follows. A second call for the same recording replaces the first.
    pub fn stop(&self, id: JobId, tail: Duration) {
        self.send(Order::Stop(id, tail));
    }

    /// Ends the recording without another event.
    pub fn abort(&self, id: JobId) {
        self.send(Order::Abort(id));
    }

    /// `TestLevel` events for the settings page. A dictation that starts meanwhile ends the test.
    pub fn test(&self, on: bool, id: Option<String>) {
        self.send(Order::Test(on, id));
    }

    pub fn play(&self, sound: Sound) {
        self.send(Order::Play(sound));
    }

    /// After waking up or unlocking: look at the microphones again.
    pub fn refresh(&self) {
        self.send(Order::Refresh);
    }

    fn send(&self, order: Order) {
        // Fails only while the program is closing.
        let _ = self.orders.send(Message::Order(order));
    }
}

impl Drop for CaptureThread {
    fn drop(&mut self) {
        self.send(Order::Quit);
    }
}

fn run(
    choice: MicChoice,
    mailbox: &Sender<Message>,
    inbox: &Receiver<Message>,
    mut on_event: impl FnMut(CaptureEvent),
) {
    let devices = devices::Watcher::spawn(mailbox.clone());
    let sounds = sounds::Player::spawn();
    let mut recorder = Recorder::new(Driver::new(mailbox.clone()), &mut on_event, choice);
    loop {
        let message = match recorder.deadline() {
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        let now = Instant::now();
        let step = catch_unwind(AssertUnwindSafe(|| {
            match message {
                Err(RecvTimeoutError::Disconnected) | Ok(Message::Order(Order::Quit)) => return false,
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Message::Mic(stream, report)) => recorder.on_report(now, stream, report),
                Ok(Message::Mics(mics)) => recorder.on_mics(now, mics),
                Ok(Message::Unplugged(id)) => recorder.on_unplugged(now, &id),
                Ok(Message::Order(order)) => match order {
                    Order::SetMic(choice) => recorder.set_mic(now, choice),
                    Order::Start(id) => recorder.start(now, id),
                    Order::Stop(id, tail) => recorder.stop(now, id, tail),
                    Order::Abort(id) => recorder.abort(now, id),
                    Order::Test(on, id) => recorder.test(now, on.then_some(id)),
                    Order::Play(sound) => {
                        recorder.expect_tone(now);
                        sounds.play(sound, recorder.volume());
                    }
                    Order::Refresh => {
                        devices.look();
                        recorder.refresh(now);
                    }
                    Order::Quit => {}
                },
            }
            recorder.tick(now);
            true
        }));
        match step {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => drop(catch_unwind(AssertUnwindSafe(|| recorder.start_over(now)))),
        }
    }
}
