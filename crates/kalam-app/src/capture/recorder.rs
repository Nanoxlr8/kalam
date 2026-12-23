//! What happens to a recording, whatever the microphone does. No device in here: the driver sits behind [`Source`] and
//! time comes in as an argument, so unplugging, stalling and slow Bluetooth are replayed in unit tests.
use super::tone::ToneFilter;
use super::{CaptureEvent, Mic, MicChoice};
use kalam_core::audio::{FrameSlicer, LevelMeter, PreRoll, VoiceDetector};
use kalam_core::{FailReason, Frame, JobId, SAMPLE_RATE};
use std::time::{Duration, Instant};

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// The orchestrator waits three seconds for the first sound. The reason must be known before that.
const START_LIMIT: Duration = ms(2700);
/// An open microphone delivers every 10 ms. This long without anything means it stopped.
const STALL: Duration = ms(300);
/// The very first sound may take longer, and much longer until a headset has switched to its hands-free link.
const FIRST_SOUND: Duration = ms(1000);
const FIRST_SOUND_BLUETOOTH: Duration = ms(2500);
/// Until that link is up a headset sends zeros. After this it counts as open and the user is told that it is silent.
const BLUETOOTH_WAKE: Duration = ms(2000);
/// And the last words are still in the air when the key goes up.
const BLUETOOTH_TAIL: Duration = ms(150);
/// Without sound for this long, in spite of reopening, the recording ends with what it has.
const LOST: Duration = ms(2300);
/// A cold microphone stays open this much longer, for the next recording that follows without a gap.
const LINGER: Duration = ms(150);
const REOPEN_PAUSE: Duration = ms(100);
/// Much less sound than time passed: the stream is broken although it delivers.
const RATE_WINDOW: Duration = ms(2000);
const LOWEST_RATE: f32 = 0.7;
const RATE_REPAIRS: u8 = 2;
/// How long after a start or stop sound its echo can still arrive.
const TONE_ECHO: Duration = ms(800);

/// Opens microphones. Nothing here waits; results come back as [`Report`]s with the number of the stream.
pub(super) trait Source {
    /// The devices changed or another one was chosen: look this one up, so that opening it is quick.
    fn prepare(&mut self, id: Option<&str>);
    /// Closes what is open and opens this microphone, or the default one if it is missing.
    fn open(&mut self, stream: u32, id: Option<&str>);
    fn close(&mut self);
    /// The driver does not answer: leave it behind and go on with a new one.
    fn replace(&mut self);
}

pub(super) enum Report {
    Opened(Mic),
    /// 16 kHz mono.
    Sound(Vec<i16>),
    /// It could not be opened, or it broke. The stream is closed.
    Failed(Fault),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Fault {
    NoDevice,
    Blocked,
    /// The name of the microphone, as in all that follow.
    Busy(String),
    /// Anything that may work a moment later.
    Broken(String),
}

struct Stream {
    number: u32,
    wanted: Option<String>,
    asked: Instant,
    opened: Option<(Instant, Mic)>,
    /// When the last sound came in.
    sound: Option<Instant>,
}

impl Stream {
    fn is_bluetooth(&self) -> bool {
        self.opened.as_ref().is_some_and(|(_, mic)| mic.bluetooth)
    }

    /// When it is late with what it owes us.
    fn late_at(&self) -> Instant {
        match (&self.opened, self.sound) {
            (_, Some(sound)) => sound + STALL,
            (Some((opened, mic)), None) if mic.bluetooth => *opened + FIRST_SOUND_BLUETOOTH,
            (Some((opened, _)), None) => *opened + FIRST_SOUND,
            (None, None) => self.asked + START_LIMIT,
        }
    }
}

struct Job {
    id: JobId,
    asked: Instant,
    /// Set by the first sound.
    started: Option<Started>,
    stop: Option<(Instant, Duration)>,
    detector: VoiceDetector,
    meter: LevelMeter,
    /// A frame whose level has not been reported yet.
    pending: Option<bool>,
}

struct Started {
    at: Instant,
    mic: String,
    bluetooth: bool,
    sound: Instant,
    /// Start of the current window, and the samples that came in since.
    window: (Instant, usize),
    repairs: u8,
}

pub(super) struct Recorder<S: Source, E: FnMut(CaptureEvent)> {
    source: S,
    emit: E,
    choice: MicChoice,
    mics: Option<Vec<Mic>>,
    streams: u32,
    stream: Option<Stream>,
    reopen_at: Option<Instant>,
    close_at: Option<Instant>,
    job: Option<Job>,
    /// The microphone being tested in the settings.
    testing: Option<Option<String>>,
    test_meter: LevelMeter,
    test_half: bool,
    /// The warm microphone did not work. Try again when something changes, not all the time.
    resting: bool,
    slicer: FrameSlicer,
    pre_roll: PreRoll,
    tone: ToneFilter,
    tone_until: Option<Instant>,
}

impl<S: Source, E: FnMut(CaptureEvent)> Recorder<S, E> {
    pub(super) fn new(source: S, emit: E, choice: MicChoice) -> Self {
        Recorder {
            source,
            emit,
            choice,
            mics: None,
            streams: 0,
            stream: None,
            reopen_at: None,
            close_at: None,
            job: None,
            testing: None,
            test_meter: LevelMeter::new(),
            test_half: false,
            resting: false,
            slicer: FrameSlicer::new(),
            pre_roll: PreRoll::new(),
            tone: ToneFilter::new(),
            tone_until: None,
        }
    }

    pub(super) fn volume(&self) -> u32 {
        self.choice.sound_volume
    }

    // ---- orders

    pub(super) fn set_mic(&mut self, now: Instant, choice: MicChoice) {
        if choice != self.choice {
            self.choice = choice;
            self.resting = false;
            self.source.prepare(self.choice.id.as_deref());
            self.settle(now);
        }
    }

    pub(super) fn start(&mut self, now: Instant, id: JobId) {
        if self.job.as_ref().is_some_and(|job| job.id == id) {
            return;
        }
        self.finish();
        self.testing = None;
        self.resting = false;
        self.job = Some(Job {
            id,
            asked: now,
            started: None,
            stop: None,
            detector: VoiceDetector::new(),
            meter: LevelMeter::new(),
            pending: None,
        });
        self.settle(now);
        // A stream that is already running, because it is warm or was still recording a tail, needs no opening.
        let running = self.stream.as_ref().filter(|stream| stream.sound.is_some() && now < stream.late_at());
        if running.is_some() {
            self.begin(now);
            let heard: Vec<Frame> = self.pre_roll.take().collect();
            heard.into_iter().for_each(|frame| self.record(frame));
        }
    }

    pub(super) fn stop(&mut self, now: Instant, id: JobId, tail: Duration) {
        if let Some(job) = self.job.as_mut().filter(|job| job.id == id) {
            job.stop = Some((now, tail));
        }
    }

    pub(super) fn abort(&mut self, now: Instant, id: JobId) {
        if self.job.as_ref().is_some_and(|job| job.id == id) {
            self.job = None;
            self.slicer = FrameSlicer::new();
            self.settle(now);
        }
    }

    pub(super) fn test(&mut self, now: Instant, mic: Option<Option<String>>) {
        if self.job.is_none() {
            self.testing = mic;
            self.test_meter.reset();
            self.settle(now);
        }
    }

    /// The PC woke up: whatever was open may be dead without saying so.
    pub(super) fn refresh(&mut self, now: Instant) {
        self.resting = false;
        if self.job.is_none() {
            self.close();
            self.source.prepare(self.choice.id.as_deref());
            self.settle(now);
        }
    }

    /// Kalam is about to play a sound that the microphone will hear.
    pub(super) fn expect_tone(&mut self, now: Instant) {
        if self.stream.is_some() && self.volume() > 0 {
            self.tone = ToneFilter::new();
            self.tone_until = Some(now + TONE_ECHO);
        }
    }

    /// After a bug: keep what was recorded and begin with a clean state.
    pub(super) fn start_over(&mut self, now: Instant) {
        self.source.replace();
        self.stream = None;
        self.reopen_at = None;
        self.testing = None;
        self.slicer = FrameSlicer::new();
        self.pre_roll.clear();
        match self.job.take() {
            Some(job) if job.started.is_some() => (self.emit)(ended(&job)),
            Some(job) => {
                let reason = FailReason::Internal("the capture thread had to start over".into());
                (self.emit)(CaptureEvent::Failed { id: job.id, reason });
            }
            None => {}
        }
        self.settle(now);
    }

    // ---- what the devices report

    pub(super) fn on_mics(&mut self, now: Instant, mics: Vec<Mic>) {
        if self.mics.as_ref() == Some(&mics) {
            return;
        }
        (self.emit)(CaptureEvent::Devices(mics.clone()));
        self.mics = Some(mics);
        self.resting = false;
        self.source.prepare(self.choice.id.as_deref());
        let open = self.stream.as_ref().and_then(|stream| stream.opened.as_ref()).map(|(_, mic)| mic.id.clone());
        if self.job.is_none() && open.is_some() && open != self.best() {
            self.close();
        }
        self.settle(now);
    }

    pub(super) fn on_unplugged(&mut self, now: Instant, id: &str) {
        let open = self.stream.as_ref().and_then(|stream| stream.opened.as_ref());
        if !open.is_some_and(|(_, mic)| mic.id == id) {
            return;
        }
        self.close();
        if self.job.as_ref().is_some_and(|job| job.started.is_some()) {
            self.lose();
        }
        self.settle(now);
    }

    pub(super) fn on_report(&mut self, now: Instant, number: u32, report: Report) {
        let Some(stream) = self.stream.as_mut().filter(|stream| stream.number == number) else { return };
        match report {
            Report::Opened(mic) => {
                let other = self.job.as_ref().and_then(|job| job.started.as_ref()).is_some_and(|s| s.mic != mic.name);
                stream.opened = Some((now, mic));
                if other {
                    // Ours is gone and Windows offers another one, which may be in another room.
                    self.lose();
                    self.settle(now);
                }
            }
            Report::Sound(samples) => self.on_sound(now, samples),
            Report::Failed(fault) => {
                self.stream = None;
                self.on_fault(now, fault);
            }
        }
    }

    fn on_sound(&mut self, now: Instant, mut samples: Vec<i16>) {
        let Some(stream) = &mut self.stream else { return };
        let Some((opened, mic)) = &stream.opened else { return };
        if stream.sound.is_none() && mic.bluetooth && now < *opened + BLUETOOTH_WAKE && samples.iter().all(|s| *s == 0)
        {
            let patient = self.job.as_ref().is_none_or(|job| now < job.asked + START_LIMIT - ms(100));
            if patient {
                return;
            }
        }
        stream.sound = Some(now);
        self.resting = false;
        if self.tone_until.is_some_and(|until| now < until) {
            self.tone.clean(&mut samples);
        } else {
            self.tone_until = None;
        }
        self.begin(now);
        if let Some(started) = self.job.as_mut().and_then(|job| job.started.as_mut()) {
            started.sound = now;
            started.window.1 += samples.len();
        }
        let mut frames = vec![];
        self.slicer.push(&samples, |frame| frames.push(frame));
        frames.into_iter().for_each(|frame| self.record(frame));
        self.check_rate(now);
    }

    fn on_fault(&mut self, now: Instant, fault: Fault) {
        let retry = matches!(fault, Fault::Broken(_));
        match &self.job {
            Some(job) if job.started.is_some() => {
                if retry {
                    self.reopen_at = Some(now + REOPEN_PAUSE);
                } else {
                    self.lose();
                    self.settle(now);
                }
            }
            Some(job) if retry && now + REOPEN_PAUSE < job.asked + START_LIMIT / 2 => {
                self.reopen_at = Some(now + REOPEN_PAUSE);
            }
            Some(_) => self.fail(now, fault),
            None => {
                self.testing = None;
                self.resting = true;
            }
        }
    }

    // ---- time

    /// When `tick` has something to do. None = wait for the next message, however long it takes.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let stream = self.stream.as_ref().map(Stream::late_at);
        let job = self.job.as_ref().map(|job| match &job.started {
            Some(started) => started.sound + LOST,
            None => job.asked + START_LIMIT,
        });
        [stream, job, self.reopen_at, self.close_at, self.job.as_ref().and_then(stop_at)].into_iter().flatten().min()
    }

    pub(super) fn tick(&mut self, now: Instant) {
        if self.job.as_ref().and_then(stop_at).is_some_and(|at| at <= now) {
            self.finish();
            self.close_at = Some(now + LINGER);
        }
        if self.close_at.is_some_and(|at| at <= now) {
            self.settle(now);
        }
        match &self.job {
            Some(job) if job.started.as_ref().is_some_and(|started| started.sound + LOST <= now) => {
                self.give_up_stream();
                self.lose();
                self.settle(now);
            }
            Some(job) if job.started.is_none() && job.asked + START_LIMIT <= now => {
                let name = self.open_name();
                self.give_up_stream();
                self.fail(now, Fault::Broken(name));
            }
            _ => {}
        }
        if let Some(stream) = self.stream.as_ref().filter(|stream| stream.late_at() <= now) {
            let hangs = stream.opened.is_none();
            if hangs {
                self.give_up_stream();
            }
            if self.job.is_some() {
                self.reopen(now);
            } else if hangs || self.resting {
                self.give_up_stream();
                self.testing = None;
                self.resting = true;
                self.settle(now);
            } else {
                // One more try, the last one until something changes.
                self.resting = true;
                self.reopen_same(now);
            }
        }
        if self.reopen_at.is_some_and(|at| at <= now) {
            self.reopen(now);
        }
    }

    // ---- the stream

    /// The microphone the present situation asks for.
    fn wanted(&self) -> Option<Option<String>> {
        match (&self.job, &self.testing) {
            (Some(_), _) => Some(self.choice.id.clone()),
            (None, Some(mic)) => Some(mic.clone()),
            (None, None) => (self.choice.warm && !self.resting).then(|| self.choice.id.clone()),
        }
    }

    /// The id of the microphone that `wanted` leads to with the devices we know.
    fn best(&self) -> Option<String> {
        let mics = self.mics.as_ref()?;
        let wanted = self.wanted()?;
        let chosen = mics.iter().find(|mic| Some(&mic.id) == wanted.as_ref());
        chosen.or_else(|| mics.iter().find(|mic| mic.is_default)).map(|mic| mic.id.clone())
    }

    /// Opens or closes, so that what is open is what is needed. A running recording keeps its stream.
    fn settle(&mut self, now: Instant) {
        self.close_at = None;
        if self.job.as_ref().is_some_and(|job| job.started.is_some()) {
            return;
        }
        let wanted = self.wanted();
        if self.stream.as_ref().map(|stream| &stream.wanted) == wanted.as_ref() {
            return;
        }
        self.close();
        if let Some(id) = wanted {
            self.open(now, id);
        }
    }

    fn open(&mut self, now: Instant, id: Option<String>) {
        self.streams = self.streams.wrapping_add(1);
        self.reopen_at = None;
        self.source.open(self.streams, id.as_deref());
        self.stream = Some(Stream { number: self.streams, wanted: id, asked: now, opened: None, sound: None });
    }

    fn reopen(&mut self, now: Instant) {
        self.pre_roll.clear();
        match self.wanted() {
            Some(id) => self.open(now, id),
            None => self.close(),
        }
    }

    fn reopen_same(&mut self, now: Instant) {
        self.pre_roll.clear();
        if let Some(stream) = self.stream.take() {
            self.open(now, stream.wanted);
        }
    }

    fn close(&mut self) {
        self.reopen_at = None;
        if self.stream.take().is_some() {
            self.source.close();
        }
        self.pre_roll.clear();
        if self.job.as_ref().is_none_or(|job| job.started.is_none()) {
            self.slicer = FrameSlicer::new();
        }
    }

    /// Closes it, and abandons the driver if that is what does not answer.
    fn give_up_stream(&mut self) {
        if self.stream.as_ref().is_some_and(|stream| stream.opened.is_none()) {
            self.source.replace();
            self.stream = None;
        }
        self.close();
    }

    fn open_name(&self) -> String {
        let open = self.stream.as_ref().and_then(|stream| stream.opened.as_ref()).map(|(_, mic)| mic.name.clone());
        open.or_else(|| {
            let best = self.best()?;
            self.mics.iter().flatten().find(|mic| mic.id == best).map(|mic| mic.name.clone())
        })
        .or_else(|| self.choice.name.clone())
        .unwrap_or_default()
    }

    /// R32: a stream that delivers only part of the sound is as broken as a silent one.
    fn check_rate(&mut self, now: Instant) {
        let Some(started) = self.job.as_mut().and_then(|job| job.started.as_mut()) else { return };
        let (since, samples) = started.window;
        let passed = now.duration_since(since);
        if passed < RATE_WINDOW {
            return;
        }
        started.window = (now, 0);
        let share = samples as f32 / (passed.as_secs_f32() * SAMPLE_RATE as f32);
        if share < LOWEST_RATE && started.repairs < RATE_REPAIRS {
            started.repairs += 1;
            self.reopen(now);
        }
    }

    // ---- the recording

    /// The first sound is here: from now on the user is heard.
    fn begin(&mut self, now: Instant) {
        let Some(job) = self.job.as_mut().filter(|job| job.started.is_none()) else { return };
        let Some(stream) = &self.stream else { return };
        let mic = stream.opened.as_ref().map(|(_, mic)| mic.name.clone()).unwrap_or_default();
        let bluetooth = stream.is_bluetooth();
        (self.emit)(CaptureEvent::Started { id: job.id, mic: mic.clone() });
        job.started = Some(Started { at: now, mic, bluetooth, sound: now, window: (now, 0), repairs: 0 });
    }

    fn record(&mut self, frame: Frame) {
        if let Some(job) = &mut self.job {
            let id = job.id;
            let voiced = job.detector.push(&frame).voiced;
            let level = job.meter.push(&frame);
            (self.emit)(CaptureEvent::Frame { id, frame });
            job.pending = match job.pending {
                None => Some(voiced),
                Some(before) => {
                    (self.emit)(CaptureEvent::Level { id, level, voiced: voiced || before });
                    None
                }
            };
        } else if self.testing.is_some() {
            let level = self.test_meter.push(&frame);
            self.test_half = !self.test_half;
            if self.test_half {
                (self.emit)(CaptureEvent::TestLevel(level));
            }
        } else {
            self.pre_roll.push(frame);
        }
    }

    /// The recording is complete. The stream stays open; `settle` decides about it.
    fn finish(&mut self) {
        if let Some(frame) = self.slicer.finish() {
            if self.job.is_some() {
                self.record(frame);
            }
        }
        if let Some(job) = self.job.take() {
            (self.emit)(ended(&job));
        }
    }

    fn lose(&mut self) {
        if let Some(job) = &self.job {
            (self.emit)(CaptureEvent::Lost { id: job.id });
            self.finish();
        }
    }

    fn fail(&mut self, now: Instant, fault: Fault) {
        let Some(job) = self.job.take() else { return };
        let reason = match fault {
            Fault::NoDevice => FailReason::MicUnavailable(String::new()),
            Fault::Blocked => FailReason::MicBlocked,
            Fault::Busy(name) => FailReason::MicBusy(name),
            Fault::Broken(name) => FailReason::MicUnavailable(name),
        };
        (self.emit)(CaptureEvent::Failed { id: job.id, reason });
        self.resting = true;
        self.settle(now);
    }
}

/// When the tail is over. A stop that comes before the microphone is open waits for it, so that a quick press on a slow
/// microphone still records something; "stop now" does not wait.
fn stop_at(job: &Job) -> Option<Instant> {
    let (asked, tail) = job.stop?;
    if tail.is_zero() {
        return Some(asked);
    }
    let started = job.started.as_ref()?;
    let link = if started.bluetooth { BLUETOOTH_TAIL } else { Duration::ZERO };
    Some(asked.max(started.at) + tail + link)
}

fn ended(job: &Job) -> CaptureEvent {
    let (voiced_secs, total_secs) = (job.detector.voiced_secs(), job.detector.total_secs());
    CaptureEvent::Ended { id: job.id, voiced_secs, total_secs, peak: job.detector.peak() }
}

#[cfg(test)]
mod tests;
