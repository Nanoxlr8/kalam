//! Kalam must not vanish. Windows ends background programs for many reasons: an update, a crash, a cleaning tool, a lack
//! of memory. While "start with Windows" is on, a small task looks every five minutes, and brings Kalam back when it is
//! gone or has stopped answering. After Quit it stays away until the next sign-in or start by hand.
use super::instance;
use crate::log;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{w, Result, BSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Recovery::{RegisterApplicationRestart, REGISTER_APPLICATION_RESTART_FLAGS};
use windows::Win32::System::TaskScheduler::{
    ITaskService, TaskScheduler, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
};
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, CREATE_BREAKAWAY_FROM_JOB, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_NULL};

/// How the task starts Kalam.
pub const CHECK: &str = "--keep-alive";
const TASK: &str = "Kalam keep-alive";
const PATIENCE_MS: u32 = 10_000;

/// Written by Quit and by `Kalam.exe --quit`.
fn note(local: &Path) -> PathBuf {
    local.join("quit")
}

pub fn user_quit(local: &Path) {
    let _ = std::fs::write(note(local), b"");
}

/// Kalam is running because someone started it.
pub fn started(local: &Path) {
    let _ = std::fs::remove_file(note(local));
    // After a crash, a hang, or an update that restarts the PC, Windows itself starts us again.
    // SAFETY: a constant string.
    let registered = unsafe { RegisterApplicationRestart(w!("--hidden"), REGISTER_APPLICATION_RESTART_FLAGS(0)) };
    if let Err(error) = registered {
        log!("restart after a crash is off: {error}");
    }
}

/// Body of `Kalam.exe --keep-alive`.
pub fn check(local: &Path) {
    if note(local).exists() {
        return;
    }
    if let Some(window) = instance::running() {
        // Asked twice, so that a PC waking from sleep is not mistaken for a hang.
        if answers(window) || answers(window) {
            return;
        }
        log!("Kalam does not answer; starting it again");
        end(window);
    } else {
        log!("Kalam was gone; starting it again");
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let start = |flags: u32| Command::new(&exe).arg(super::autostart::HIDDEN).creation_flags(flags).spawn();
    // Out of the task's own group, otherwise Windows may end it together with the task.
    if let Err(error) = start(CREATE_BREAKAWAY_FROM_JOB.0).or_else(|_| start(0)) {
        log!("could not start Kalam: {error}");
    }
}

fn answers(window: HWND) -> bool {
    // SAFETY: a stale handle makes the call fail.
    unsafe {
        SendMessageTimeoutW(window, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, PATIENCE_MS, None).0 != 0
    }
}

fn end(window: HWND) {
    let mut pid = 0;
    // SAFETY: the handle is ours and closed here. The window's class name is Kalam's, so the process is, too.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        if let Ok(process) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) {
            let _ = TerminateProcess(process, 1);
            WaitForSingleObject(process, 3000);
            let _ = CloseHandle(process);
        }
    }
}

/// Adds or removes the task. Talks to a Windows service, so not on the UI thread.
pub fn set(on: bool) {
    // SAFETY: balanced below; everything made in between is dropped inside `register`.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    if let Err(error) = register(on) {
        log!("keep-alive task: {error}");
    }
    if com {
        // SAFETY: as above.
        unsafe { CoUninitialize() };
    }
}

fn register(on: bool) -> Result<()> {
    let nothing = VARIANT::default();
    // SAFETY: COM is initialised; all arguments live until the calls return.
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        service.Connect(&nothing, &nothing, &nothing, &nothing)?;
        let folder = service.GetFolder(&BSTR::from("\\"))?;
        if !on {
            // Not there is what we want.
            let _ = folder.DeleteTask(&BSTR::from(TASK), 0);
            return Ok(());
        }
        let exe = std::env::current_exe().unwrap_or_default();
        folder.RegisterTask(
            &BSTR::from(TASK),
            &BSTR::from(description(&exe.to_string_lossy())),
            TASK_CREATE_OR_UPDATE.0,
            &nothing,
            &nothing,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &nothing,
        )?;
    }
    Ok(())
}

/// By default Windows does not run tasks on battery and ends them after three days; both are switched off here.
fn description(exe: &str) -> String {
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts Kalam again if it stopped by itself. Switch it off in Kalam: Settings, Start with Windows.</Description></RegistrationInfo>
  <Triggers>
    <TimeTrigger>
      <Repetition><Interval>PT5M</Interval></Repetition>
      <StartBoundary>2026-01-01T00:00:00</StartBoundary>
    </TimeTrigger>
  </Triggers>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd></IdleSettings>
    <ExecutionTimeLimit>PT2M</ExecutionTimeLimit>
    <Priority>6</Priority>
  </Settings>
  <Actions><Exec><Command>{exe}</Command><Arguments>{CHECK}</Arguments></Exec></Actions>
</Task>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_can_be_added_and_removed() {
        // SAFETY: a test thread of its own.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        register(true).unwrap();
        register(true).unwrap();
        register(false).unwrap();
        register(false).unwrap();
    }
}
