//! Small Windows helpers that belong to no worker.
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_SETFOREGROUND, SW_SHOWNORMAL};

pub mod autostart;
pub mod clock;
pub mod dialogs;
pub mod dpapi;
pub mod instance;
pub mod keepalive;
pub mod log;
pub mod theme;

/// Null-terminated UTF-16, for the structures that take a raw pointer.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Up to the first null.
pub fn from_wide(text: &[u16]) -> String {
    let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// Where Kalam keeps its files.
#[derive(Clone, Debug)]
pub struct Folders {
    /// Settings, history, recordings, keys. The folder Kalam 1 used.
    pub data: PathBuf,
    /// Things that can be downloaded or rebuilt: the offline model, the web view's cache, logs.
    pub local: PathBuf,
}

impl Folders {
    /// `KALAM_HOME` puts everything into one folder: tests, or a copy on a USB stick.
    pub fn find() -> Folders {
        if let Some(home) = std::env::var_os("KALAM_HOME").map(PathBuf::from).filter(|path| path.is_absolute()) {
            return Folders { data: home.join("data"), local: home.join("local") };
        }
        let base = |name: &str| {
            std::env::var_os(name).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Kalam")
        };
        Folders { data: base("APPDATA"), local: base("LOCALAPPDATA") }
    }

    pub fn create(&self) -> std::io::Result<()> {
        [&self.data, &self.local, &self.logs()].into_iter().try_for_each(std::fs::create_dir_all)
    }

    pub fn logs(&self) -> PathBuf {
        self.local.join("logs")
    }

    pub fn web_cache(&self) -> PathBuf {
        self.local.join("webview")
    }

    pub fn local_model(&self) -> PathBuf {
        self.local.join("offline")
    }
}

/// Opens a folder or a web address the way a double click would.
pub fn open(what: &str) {
    let (verb, what) = (HSTRING::from("open"), HSTRING::from(what));
    // SAFETY: both strings outlive the call.
    unsafe { ShellExecuteW(None, &verb, &what, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

pub fn open_folder(path: &Path) {
    open(&path.to_string_lossy());
}

/// For the few problems that keep Kalam from starting at all.
pub fn alert(text: &str) {
    // SAFETY: the strings outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Kalam"), MB_ICONERROR | MB_SETFOREGROUND) };
}
