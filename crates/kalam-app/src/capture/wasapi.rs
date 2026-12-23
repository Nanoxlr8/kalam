//! The audio driver, on a thread that is thrown away if the driver hangs.
use super::devices::{activate, default_mic, describe, enumerator, id_of, Com, NOT_FOUND};
use super::recorder::{Fault, Report, Source};
use super::{Message, Mic};
use kalam_core::audio::Resampler;
use kalam_core::SAMPLE_RATE;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use windows::core::{w, Error, Interface, Result, HRESULT, HSTRING};
use windows::Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::*;

/// Half a second, in units of 100 ns. We take the sound every 10 ms; this is for the day the PC is too busy.
const BUFFER: i64 = 5_000_000;

enum Ask {
    Prepare(Option<String>),
    Open(u32, Option<String>),
    Close,
}

pub(super) struct Driver {
    capture: Sender<Message>,
    worker: Option<Worker>,
    /// Which microphone the next worker should look up.
    prepared: Option<String>,
}

struct Worker {
    asks: Sender<Ask>,
    wake: Arc<Signal>,
}

impl Driver {
    pub(super) fn new(capture: Sender<Message>) -> Self {
        Driver { capture, worker: None, prepared: None }
    }

    /// False when there is no thread to ask.
    fn ask(&mut self, ask: Ask) -> bool {
        if self.worker.is_none() {
            self.worker = Worker::spawn(self.capture.clone(), self.prepared.clone());
        }
        let Some(worker) = &self.worker else { return false };
        if worker.asks.send(ask).is_err() {
            self.worker = None; // It panicked. The next call gets a new one.
            return false;
        }
        worker.wake.set();
        true
    }
}

impl Source for Driver {
    fn prepare(&mut self, id: Option<&str>) {
        self.prepared = id.map(String::from);
        self.ask(Ask::Prepare(self.prepared.clone()));
    }

    fn open(&mut self, stream: u32, id: Option<&str>) {
        let ask = || Ask::Open(stream, id.map(String::from));
        if !self.ask(ask()) && !self.ask(ask()) {
            let fault = Fault::Broken(String::new());
            let _ = self.capture.send(Message::Mic(stream, Report::Failed(fault)));
        }
    }

    fn close(&mut self) {
        self.ask(Ask::Close);
    }

    fn replace(&mut self) {
        self.worker = None;
    }
}

impl Worker {
    fn spawn(capture: Sender<Message>, prepared: Option<String>) -> Option<Worker> {
        let (asks, asked) = channel();
        let wake = Arc::new(Signal::new().ok()?);
        let bell = wake.clone();
        let body = move || {
            let _com = Com::start();
            let mut room = Room { capture, enumerator: None, endpoint: None };
            room.prepare(prepared);
            room.run(&asked, &bell);
        };
        std::thread::Builder::new().name("kalam-mic".into()).stack_size(512 * 1024).spawn(body).ok()?;
        Some(Worker { asks, wake })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // The thread wakes up, finds that nobody asks any more, and ends; if it hangs in a driver, whenever that lets go.
        self.asks = channel().0;
        self.wake.set();
    }
}

/// An auto-reset event.
struct Signal(OwnedHandle);

impl Signal {
    fn new() -> Result<Signal> {
        // SAFETY: a new, unnamed event that nobody else closes.
        unsafe { CreateEventW(None, false, false, None).map(|event| Signal(OwnedHandle::from_raw_handle(event.0))) }
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    fn set(&self) {
        // SAFETY: the handle is open as long as `self` lives.
        let _ = unsafe { SetEvent(self.handle()) };
    }
}

struct Endpoint {
    /// What was asked for; None = the default.
    wanted: Option<String>,
    device: IMMDevice,
    mic: Mic,
}

/// Everything the driver thread owns.
struct Room {
    capture: Sender<Message>,
    enumerator: Option<IMMDeviceEnumerator>,
    endpoint: Option<Endpoint>,
}

impl Room {
    fn run(&mut self, asked: &Receiver<Ask>, wake: &Signal) {
        let mut live: Option<(u32, Live)> = None;
        loop {
            match asked.try_recv() {
                Ok(Ask::Prepare(id)) => {
                    self.prepare(id);
                    continue;
                }
                Ok(Ask::Open(stream, id)) => {
                    drop(live.take());
                    live = self.open(id).map(|(open, mic)| (stream, open, mic)).map_or_else(
                        |fault| {
                            self.report(stream, Report::Failed(fault));
                            None
                        },
                        |(stream, open, mic)| {
                            self.report(stream, Report::Opened(mic));
                            Some((stream, open))
                        },
                    );
                    continue;
                }
                Ok(Ask::Close) => {
                    live = None;
                    continue;
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            let mut events = vec![wake.handle()];
            events.extend(live.as_ref().map(|(_, open)| open.ready.handle()));
            // SAFETY: both events live longer than the wait.
            unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
            let Some((stream, open)) = &mut live else { continue };
            let mut samples = vec![];
            let result = open.drain(&mut samples);
            if !samples.is_empty() {
                let report = Report::Sound(samples);
                let _ = self.capture.send(Message::Mic(*stream, report));
            }
            if let Err(error) = result {
                let fault = fault_of(&error, self.name());
                self.report(*stream, Report::Failed(fault));
                self.endpoint = None;
                live = None;
            }
        }
    }

    fn report(&self, stream: u32, report: Report) {
        let _ = self.capture.send(Message::Mic(stream, report));
    }

    fn name(&self) -> String {
        self.endpoint.as_ref().map(|endpoint| endpoint.mic.name.clone()).unwrap_or_default()
    }

    fn prepare(&mut self, id: Option<String>) {
        self.endpoint = self.look_up(id).ok();
    }

    fn look_up(&mut self, wanted: Option<String>) -> Result<Endpoint> {
        let enumerator = match &self.enumerator {
            Some(enumerator) => enumerator,
            None => self.enumerator.insert(enumerator()?),
        };
        // SAFETY: plain COM calls; the string outlives them.
        let chosen = wanted.as_ref().and_then(|id| unsafe {
            let device = enumerator.GetDevice(&HSTRING::from(id)).ok()?;
            (device.GetState().ok()? == DEVICE_STATE_ACTIVE).then_some(device)
        });
        let default = default_mic(enumerator);
        let default_id = default.as_ref().ok().and_then(|device| id_of(device).ok());
        let device = chosen.map_or(default, Ok)?;
        let mic = describe(&device, default_id.as_deref())?;
        Ok(Endpoint { wanted, device, mic })
    }

    fn open(&mut self, id: Option<String>) -> std::result::Result<(Live, Mic), Fault> {
        // What was looked up earlier saves some milliseconds, and may be out of date.
        if let Some(endpoint) = self.endpoint.as_ref().filter(|endpoint| endpoint.wanted == id) {
            if let Ok(live) = Live::open(&endpoint.device) {
                return Ok((live, endpoint.mic.clone()));
            }
        }
        self.endpoint = None;
        let endpoint = self.look_up(id).map_err(|error| fault_of(&error, String::new()))?;
        let live = Live::open(&endpoint.device).map_err(|error| fault_of(&error, endpoint.mic.name.clone()));
        let mic = endpoint.mic.clone();
        self.endpoint = Some(endpoint);
        Ok((live?, mic))
    }
}

fn fault_of(error: &Error, name: String) -> Fault {
    match error.code() {
        NOT_FOUND => Fault::NoDevice,
        E_ACCESSDENIED => Fault::Blocked,
        AUDCLNT_E_DEVICE_IN_USE => Fault::Busy(name),
        _ => Fault::Broken(name),
    }
}

/// How the bytes of the device become 16 kHz mono.
enum Convert {
    /// Windows already did it.
    Ready,
    Float(Resampler),
    Int(Resampler),
}

/// A microphone that is recording.
struct Live {
    client: IAudioClient,
    reader: IAudioCaptureClient,
    ready: Signal,
    convert: Convert,
    frame_bytes: usize,
    _priority: Priority,
}

impl Live {
    fn open(device: &IMMDevice) -> Result<Live> {
        const BITS: u16 = 16;
        let speech = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: BITS,
            cbSize: 0,
        };
        let client = new_client(device)?;
        let converted = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        match initialize(&client, converted, &speech) {
            Ok(()) => Live::start(client, Convert::Ready, 2),
            Err(error) if is_about_the_format(error.code()) => {
                // A client can only be initialised once.
                let client = new_client(device)?;
                // SAFETY: plain COM call; the format is ours to free.
                let mix = unsafe { client.GetMixFormat() }?;
                // SAFETY: a valid format that is not used after it is freed below.
                let opened = unsafe {
                    let known = converter(mix);
                    known.and_then(|convert| initialize(&client, 0, mix).map(|()| (convert, (*mix).nBlockAlign.into())))
                };
                // SAFETY: from the COM allocator, freed once.
                unsafe { CoTaskMemFree(Some(mix.cast())) };
                let (convert, frame_bytes) = opened?;
                Live::start(client, convert, frame_bytes)
            }
            Err(error) => Err(error),
        }
    }

    fn start(client: IAudioClient, convert: Convert, frame_bytes: usize) -> Result<Live> {
        let ready = Signal::new()?;
        // SAFETY: the event lives as long as the client, both are in `Live`.
        let reader = unsafe {
            client.SetEventHandle(ready.handle())?;
            client.GetService()?
        };
        let priority = Priority::raise();
        // SAFETY: plain COM call on an initialised client.
        unsafe { client.Start() }?;
        Ok(Live { client, reader, ready, convert, frame_bytes, _priority: priority })
    }

    /// Everything that has arrived, as 16 kHz mono.
    fn drain(&mut self, out: &mut Vec<i16>) -> Result<()> {
        // SAFETY: plain COM call.
        while unsafe { self.reader.GetNextPacketSize() }? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            // SAFETY: Windows fills in all three; the data is valid until ReleaseBuffer.
            unsafe { self.reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }?;
            let size = frames as usize * self.frame_bytes;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                self.convert.push(&vec![0; size], out);
            } else {
                // SAFETY: the packet holds `frames` frames of the format we agreed on, until it is released below.
                self.convert.push(unsafe { std::slice::from_raw_parts(data, size) }, out);
            }
            // SAFETY: gives back exactly what GetBuffer handed out.
            unsafe { self.reader.ReleaseBuffer(frames) }?;
        }
        Ok(())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // SAFETY: plain COM call. A dead device answers with an error, and that is fine.
        let _ = unsafe { self.client.Stop() };
    }
}

impl Convert {
    fn push(&mut self, bytes: &[u8], out: &mut Vec<i16>) {
        let ints = || bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]));
        match self {
            Convert::Ready => out.extend(ints()),
            Convert::Int(resampler) => resampler.push_i16(&ints().collect::<Vec<_>>(), out),
            Convert::Float(resampler) => {
                let floats = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                resampler.push_f32(&floats.collect::<Vec<_>>(), out);
            }
        }
    }
}

fn new_client(device: &IMMDevice) -> Result<IAudioClient> {
    let client: IAudioClient = activate(device)?;
    if let Ok(client) = client.cast::<IAudioClient2>() {
        // Speech settings of the driver (echo and noise removal), not "raw".
        let wish = AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            eCategory: AudioCategory_Communications,
            Options: AUDCLNT_STREAMOPTIONS_NONE,
            ..Default::default()
        };
        // SAFETY: a complete struct. Drivers that do not know it record without.
        let _ = unsafe { client.SetClientProperties(&wish) };
    }
    Ok(client)
}

fn initialize(client: &IAudioClient, flags: u32, format: *const WAVEFORMATEX) -> Result<()> {
    let flags = flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_NOPERSIST;
    // SAFETY: the callers pass a valid format; None = the audio session of this program.
    unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, format, None) }
}

fn is_about_the_format(code: HRESULT) -> bool {
    matches!(code, AUDCLNT_E_UNSUPPORTED_FORMAT | AUDCLNT_E_INVALID_STREAM_FLAG | E_INVALIDARG)
}

/// # Safety
/// `format` points to a complete format, including the part announced by `cbSize`.
unsafe fn converter(format: *const WAVEFORMATEX) -> Result<Convert> {
    // SAFETY: valid by contract. The struct is packed, so it is read by value.
    let base = unsafe { format.read_unaligned() };
    let mut tag = u32::from(base.wFormatTag);
    if tag == WAVE_FORMAT_EXTENSIBLE && base.cbSize >= 22 {
        // SAFETY: tag and size say that the longer struct is there.
        let kind = unsafe { format.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() }.SubFormat;
        if kind == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
            tag = WAVE_FORMAT_IEEE_FLOAT;
        } else if kind == KSDATAFORMAT_SUBTYPE_PCM {
            tag = WAVE_FORMAT_PCM;
        }
    }
    let resampler = Resampler::new(base.nSamplesPerSec, base.nChannels);
    let convert = match (resampler, tag, base.wBitsPerSample) {
        (Some(resampler), WAVE_FORMAT_IEEE_FLOAT, 32) => Some(Convert::Float(resampler)),
        (Some(resampler), WAVE_FORMAT_PCM, 16) => Some(Convert::Int(resampler)),
        _ => None,
    };
    convert.ok_or_else(|| Error::from_hresult(AUDCLNT_E_UNSUPPORTED_FORMAT))
}

/// Windows gives this thread its time on schedule, as long as it records.
struct Priority(Option<HANDLE>);

impl Priority {
    fn raise() -> Priority {
        let mut task = 0;
        // SAFETY: static names and a number that outlives the calls. Without it recording still works.
        let raised = unsafe {
            AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task)
                .or_else(|_| AvSetMmThreadCharacteristicsW(w!("Capture"), &mut task))
        };
        Priority(raised.ok())
    }
}

impl Drop for Priority {
    fn drop(&mut self) {
        if let Some(task) = self.0 {
            // SAFETY: from AvSetMmThreadCharacteristicsW on this same thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(task) };
        }
    }
}
