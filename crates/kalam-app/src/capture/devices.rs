//! Which microphones there are, and word of every change.
use super::{Message, Mic};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;
use windows::core::{implement, Interface, Result, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_EnumeratorName, PKEY_Device_FriendlyName};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

/// Plugging in a headset causes a burst of messages. The list is read once they stop.
const QUIET: Duration = Duration::from_millis(250);

/// COM for the calling thread, until dropped.
pub(super) struct Com(bool);

impl Com {
    pub(super) fn start() -> Com {
        // SAFETY: balanced by CoUninitialize in `drop`, on the same thread.
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: CoInitializeEx succeeded on this thread, and all objects made since are gone by now.
            unsafe { CoUninitialize() };
        }
    }
}

pub(super) fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: a documented class of Windows, asked for an interface it has.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// The microphone Windows uses when nobody says which. A headset that is the default for calls only comes second.
pub(super) fn default_mic(enumerator: &IMMDeviceEnumerator) -> Result<IMMDevice> {
    // SAFETY: plain COM calls.
    unsafe {
        let main = enumerator.GetDefaultAudioEndpoint(eCapture, eConsole);
        main.or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications))
    }
}

/// Takes over a string that Windows allocated.
fn owned(text: PWSTR) -> String {
    // SAFETY: a valid string from the COM allocator that nobody else frees.
    unsafe {
        let copy = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        copy
    }
}

pub(super) fn id_of(device: &IMMDevice) -> Result<String> {
    // SAFETY: plain COM call; the string is ours.
    unsafe { device.GetId() }.map(owned)
}

fn property(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: plain COM calls; the value outlives the conversion and the string is ours.
    let text = unsafe { store.GetValue(key).and_then(|value| PropVariantToStringAlloc(&value)) };
    text.ok().map(owned).filter(|text| !text.is_empty())
}

pub(super) fn describe(device: &IMMDevice, default: Option<&str>) -> Result<Mic> {
    let id = id_of(device)?;
    // SAFETY: plain COM call.
    let store = unsafe { device.OpenPropertyStore(STGM_READ) }?;
    let bus = property(&store, &PKEY_Device_EnumeratorName).or_else(|| connected_to(device));
    Ok(Mic {
        name: property(&store, &PKEY_Device_FriendlyName).unwrap_or_else(|| "Microphone".into()),
        is_default: default == Some(id.as_str()),
        // BTHENUM, BTHHFENUM, BTHLEDevice and what comes next.
        bluetooth: bus.is_some_and(|bus| bus.to_lowercase().contains("bth")),
        id,
    })
}

/// The device behind the microphone, for example `{2}.\\?\bthhfenum#...`.
fn connected_to(device: &IMMDevice) -> Option<String> {
    // SAFETY: plain COM calls; the string is ours.
    unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).ok()?;
        topology.GetConnector(0).ok()?.GetDeviceIdConnectedTo().ok().map(owned)
    }
}

pub(super) fn list(enumerator: &IMMDeviceEnumerator) -> Result<Vec<Mic>> {
    let default = default_mic(enumerator).and_then(|device| id_of(&device)).ok();
    // SAFETY: plain COM calls; the index stays below the count.
    unsafe {
        let all = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        // One that disappears while we look is left out.
        let mics = (0..all.GetCount()?).filter_map(|i| describe(&all.Item(i).ok()?, default.as_deref()).ok());
        Ok(mics.collect())
    }
}

/// Windows calls this on a thread of its own, which must not wait.
#[implement(IMMNotificationClient)]
struct Listener {
    ask: Sender<Ask>,
    capture: Sender<Message>,
}

impl Listener {
    fn changed(&self) -> Result<()> {
        // Fails only while the program is closing.
        let _ = self.ask.send(Ask::Look);
        Ok(())
    }

    fn gone(&self, id: &PCWSTR) -> Result<()> {
        // SAFETY: Windows passes a valid string.
        if let Ok(id) = unsafe { id.to_string() } {
            let _ = self.capture.send(Message::Unplugged(id));
        }
        self.changed()
    }
}

impl IMMNotificationClient_Impl for Listener_Impl {
    fn OnDeviceStateChanged(&self, id: &PCWSTR, state: DEVICE_STATE) -> Result<()> {
        if state == DEVICE_STATE_ACTIVE {
            self.changed()
        } else {
            self.gone(id)
        }
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.changed()
    }
    fn OnDeviceRemoved(&self, id: &PCWSTR) -> Result<()> {
        self.gone(id)
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender {
            Ok(())
        } else {
            self.changed()
        }
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, key: &PROPERTYKEY) -> Result<()> {
        // Volume meters and the like change properties all the time. Only a new name matters.
        if *key == PKEY_Device_FriendlyName {
            self.changed()
        } else {
            Ok(())
        }
    }
}

#[derive(PartialEq)]
enum Ask {
    Look,
    Quit,
}

pub(super) struct Watcher {
    ask: Sender<Ask>,
}

impl Watcher {
    /// Reports the list at once and after every change. If the thread cannot start, the default microphone still works.
    pub(super) fn spawn(capture: Sender<Message>) -> Watcher {
        let (ask, asked) = channel();
        let listener = Listener { ask: ask.clone(), capture: capture.clone() };
        let body = move || watch(&capture, listener, &asked);
        drop(std::thread::Builder::new().name("kalam-devices".into()).stack_size(256 * 1024).spawn(body));
        Watcher { ask }
    }

    pub(super) fn look(&self) {
        let _ = self.ask.send(Ask::Look);
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        let _ = self.ask.send(Ask::Quit);
    }
}

fn watch(capture: &Sender<Message>, listener: Listener, asked: &Receiver<Ask>) {
    /// The audio service can still be starting when Kalam starts with Windows.
    const AGAIN: Duration = Duration::from_secs(2);
    const TRIES: u32 = 30;
    let _com = Com::start();
    let listener: IMMNotificationClient = listener.into();
    let mut open: Option<IMMDeviceEnumerator> = None;
    let mut failed = 0;
    loop {
        let found = look(&mut open, &listener);
        failed = if found.is_ok() { 0 } else { failed + 1 };
        if capture.send(Message::Mics(found.unwrap_or_default())).is_err() {
            break;
        }
        let patience = if (1..TRIES).contains(&failed) { AGAIN } else { Duration::MAX };
        let mut next = asked.recv_timeout(patience);
        while next == Ok(Ask::Look) {
            next = asked.recv_timeout(QUIET);
        }
        if matches!(next, Ok(Ask::Quit) | Err(RecvTimeoutError::Disconnected)) {
            break;
        }
    }
    if let Some(enumerator) = open {
        // SAFETY: registered in `look`.
        let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&listener) };
    }
}

fn look(open: &mut Option<IMMDeviceEnumerator>, listener: &IMMNotificationClient) -> Result<Vec<Mic>> {
    let enumerator = match open {
        Some(enumerator) => enumerator,
        None => {
            let new = enumerator()?;
            // SAFETY: the listener lives until it is unregistered at the end of `watch`.
            unsafe { new.RegisterEndpointNotificationCallback(listener) }?;
            open.insert(new)
        }
    };
    list(enumerator)
}

/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`: there is no microphone.
pub(super) const NOT_FOUND: HRESULT = HRESULT(0x8007_0490_u32 as i32);

/// The audio client of a microphone, not yet opened.
pub(super) fn activate<T: Interface>(device: &IMMDevice) -> Result<T> {
    // SAFETY: plain COM call; None = no activation parameters.
    unsafe { device.Activate(CLSCTX_ALL, None) }
}
