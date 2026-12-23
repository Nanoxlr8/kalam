//! What the offline engine needs from the operating system.
#[cfg(not(windows))]
pub use other::*;
#[cfg(windows)]
pub use windows_only::*;

/// Threads for the model: more than four gain little, and small PCs keep one core for everything else.
pub fn model_threads() -> usize {
    match std::thread::available_parallelism().map_or(2, |n| n.get()) {
        n @ 1..=2 => n,
        3..=6 => 3,
        _ => 4,
    }
}

#[cfg(windows)]
mod windows_only {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation, TerminateProcess,
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    };

    /// Loading the model must not make the PC stutter; the text the user is waiting for may use the whole CPU.
    pub fn set_urgent(urgent: bool) {
        let class = if urgent { NORMAL_PRIORITY_CLASS } else { BELOW_NORMAL_PRIORITY_CLASS };
        // SAFETY: the pseudo handle of this process is always valid. Failure only means a different priority.
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), class) };
    }

    /// Windows 11 runs processes without a window on slow cores to save power. Not this one: it works for seconds only.
    pub fn refuse_power_saving() {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        // SAFETY: pointer and size describe `state`. Older Windows refuses the call, which is fine.
        let _ = unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&raw const state).cast::<c_void>(),
                std::mem::size_of_val(&state) as u32,
            )
        };
    }

    /// Bytes that can still be allocated without pushing other programs out of memory. None = unknown.
    pub fn free_memory() -> Option<u64> {
        let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: the length field tells Windows how large the structure is.
        unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
        Some(status.ullAvailPhys.min(status.ullAvailPageFile))
    }

    /// Bytes the user may still write to the disk that holds `dir`, which must exist. None = unknown.
    pub fn free_disk(dir: &Path) -> Option<u64> {
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0;
        // SAFETY: `wide` ends with a zero and outlives the call.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.ok()?;
        Some(free)
    }

    /// Leave at once, without waiting for the model's threads or running any library's exit code.
    pub fn exit_now(code: i32) -> ! {
        // SAFETY: ends this very process.
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
        std::process::abort()
    }

    pub fn prepare(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0);
    }

    /// Windows ends the helper when this is dropped, and also when Kalam ends in any way.
    pub struct Leash(#[expect(dead_code, reason = "held for its drop")] OwnedHandle);

    impl Leash {
        pub fn tie(child: &Child) -> Option<Leash> {
            // SAFETY: a new job object, owned from here on; the structure and its size match; the child is alive or at
            // least not yet reaped, because `Child` holds its handle.
            unsafe {
                let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
                let leash = Leash(OwnedHandle::from_raw_handle(job.0));
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast::<c_void>(),
                    std::mem::size_of_val(&limits) as u32,
                )
                .ok()?;
                AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())).ok()?;
                Some(leash)
            }
        }
    }
}

/// Everything but the Windows app itself also runs on other systems, for development and tests.
#[cfg(not(windows))]
mod other {
    use std::path::Path;
    use std::process::{Child, Command};

    pub fn set_urgent(_urgent: bool) {}

    pub fn refuse_power_saving() {}

    pub fn free_memory() -> Option<u64> {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = info.lines().find(|l| l.starts_with("MemAvailable:"))?;
        Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? * 1024)
    }

    pub fn free_disk(dir: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: a zeroed structure is valid for the call to fill in; `path` outlives the call.
        unsafe {
            let mut stat: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(path.as_ptr(), &mut stat) == 0).then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
        }
    }

    pub fn exit_now(code: i32) -> ! {
        // SAFETY: ends this very process.
        unsafe { libc::_exit(code) }
    }

    pub fn prepare(_command: &mut Command) {}

    /// The helper also ends by itself when its input closes; there is nothing more to do here.
    pub struct Leash;

    impl Leash {
        pub fn tie(_child: &Child) -> Option<Leash> {
            Some(Leash)
        }
    }
}
