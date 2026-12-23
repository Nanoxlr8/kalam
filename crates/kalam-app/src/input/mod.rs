//! Global hotkeys and system events, on one thread with a message-only window. No keyboard hook.
//!
//! The press comes from `RegisterHotKey`, which costs other programs nothing and cannot silently stop working. The
//! release comes from raw input or from a look at the real key state every 15 ms, whichever is first; both run only
//! while a key is held. The thread does nothing else, so keys are never delayed.
mod keys;
mod machine;
mod mouse;
mod thread;

pub use keys::{Hotkey, Key, Mods, MouseButton, UnknownKey};

use kalam_core::orchestrator::HotkeyId;
use kalam_core::Settings;
use machine::IDS;
use std::sync::Arc;
use std::time::Instant;
use thread::{Link, Order};

/// `dwExtraInfo` of every key Kalam presses itself. The hotkey thread ignores those.
pub const OWN_KEYS: usize = 0x4B41_4C4D;

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Down(HotkeyId, Instant),
    /// Always follows `Down`, even when Windows loses the release.
    Up(HotkeyId, Instant),
    /// Between `Down` and `Up`, which follows at once: the window in front runs as administrator, so Windows hides the
    /// release and this press can only count as a tap.
    TapOnly(HotkeyId),
    /// Between `Down` and `Up`, which follows at once: this was a shortcut such as Ctrl+C with the right Ctrl key.
    /// Forget the press without a word.
    TakeBack(HotkeyId),
    Esc,
    /// Win+L or fast user switching.
    Locked,
    Unlocked,
    Suspend,
    Resume,
    /// Result of `capture_next`: the key name, or None on Esc / timeout.
    Captured(Option<String>),
    /// A hotkey could not be registered.
    Unavailable(HotkeyId, KeyProblem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyProblem {
    /// Another program owns it.
    InUse,
    /// Windows keeps it (F12).
    Reserved,
    /// Would swallow a key people type with.
    TypesText,
    Duplicate,
    Unknown,
}

/// The key names from the settings. Empty = off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hotkeys {
    pub dictate: String,
    pub paste_last: String,
    pub edit_selection: String,
}

impl From<&Settings> for Hotkeys {
    fn from(settings: &Settings) -> Self {
        Hotkeys {
            dictate: settings.hotkey.clone(),
            paste_last: settings.hotkey_paste_last.clone(),
            edit_selection: settings.hotkey_edit.clone(),
        }
    }
}

/// The hotkey thread. No method waits for it; dropping this lets go of all keys and ends it.
pub struct InputThread {
    link: Arc<Link>,
}

impl InputThread {
    /// `on_event` runs on the hotkey thread and must return at once: post a message and leave.
    pub fn spawn(hotkeys: Hotkeys, on_event: impl FnMut(InputEvent) + Send + 'static) -> std::io::Result<InputThread> {
        let link = Arc::new(Link::new(hotkeys));
        thread::spawn(link.clone(), Box::new(on_event))?;
        Ok(InputThread { link })
    }

    /// Cheap when nothing changed, so it can be called after every change of the settings.
    pub fn set_hotkeys(&self, hotkeys: Hotkeys) {
        self.link.set_hotkeys(hotkeys);
    }

    /// Gives all hotkeys back to the other programs until switched on again. A key that is held counts as let go.
    pub fn pause(&self, on: bool) {
        self.link.pause(on);
    }

    /// Esc belongs to the app in front, except while this is on.
    pub fn grab_esc(&self, on: bool) {
        self.link.send(Order::GrabEsc(on));
    }

    /// The next key or mouse button the user presses is not acted upon but reported as `Captured`. The hotkeys rest
    /// until then.
    pub fn capture_next(&self) {
        self.link.send(Order::StartCapture);
    }

    /// The settings page closed: `Captured(None)` follows if a capture was running.
    pub fn stop_capture(&self) {
        self.link.send(Order::StopCapture);
    }

    /// Would `name` work as the hotkey for `field`? None = yes. Takes some microseconds; may run on any thread.
    pub fn check(&self, name: &str, field: HotkeyId) -> Option<KeyProblem> {
        let Ok(hotkey) = name.parse::<Hotkey>() else { return Some(KeyProblem::Unknown) };
        if let Some(problem) = hotkey.problem() {
            return Some(problem);
        }
        for ((known, live), id) in self.link.known().into_iter().zip(IDS) {
            if known == Some(hotkey) && id != field {
                return Some(KeyProblem::Duplicate);
            }
            if known == Some(hotkey) && live {
                return None;
            }
        }
        match hotkey.key {
            Key::Vk(vk) if !thread::is_free(hotkey.mods, vk) => {
                Some(if hotkey.mods == Mods::WIN { KeyProblem::Reserved } else { KeyProblem::InUse })
            }
            _ => None,
        }
    }
}

impl Drop for InputThread {
    fn drop(&mut self) {
        self.link.send(Order::Quit);
    }
}
