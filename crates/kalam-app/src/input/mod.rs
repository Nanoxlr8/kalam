//! Global hotkeys and system events, on one thread with a message-only window. No keyboard hook.
use kalam_core::orchestrator::HotkeyId;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Down(HotkeyId, Instant),
    /// Always follows `Down`, even when Windows loses the release.
    Up(HotkeyId, Instant),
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
