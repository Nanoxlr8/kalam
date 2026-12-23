//! The app itself: one hidden window on the UI thread. Events come in through the queue, the orchestrator decides, and
//! this file hands its effects to the workers. Nothing here waits for anything.
use crate::capture::{CaptureEvent, CaptureThread, Mic, MicChoice};
use crate::context::{ContextReady, ContextThread};
use crate::input::{Hotkeys, InputEvent, InputThread};
use crate::insert::{InsertDone, InsertThread};
use crate::os::{self, clock, instance, Folders};
use crate::pill::Pill;
use crate::tray::{Tray, TrayCommand};
use crate::window::{Look, MainWindow, Placement, WindowEvent};
use crate::log;
use kalam_core::data::{HistoryRow, Store};
use kalam_core::orchestrator::{Input, Now, Orchestrator, PillButton, PillPhase};
use kalam_core::settings::Settings;
use kalam_core::JobId;
use kalam_engine::{Engine, EngineConfig, EngineEvent, EngineHealth, Keys, LocalModelState};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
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

const WEBVIEW_DOWNLOAD: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const TICK_TIMER: usize = 1;
const TICK_MS: u32 = 100;
const DAY_SECS: f64 = 86_400.0;

/// Everything that can happen, from every thread.
pub enum Event {
    Key(InputEvent),
    Capture(CaptureEvent),
    Context(ContextReady),
    Engine(EngineEvent),
    Inserted(InsertDone),
    Pill(PillButton),
    PillMoved([i32; 2]),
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
