//! "Start with Windows": one value under the user's Run key.
use super::wide;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ,
    RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where Task Manager keeps its on/off switch for startup apps.
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const NAME: PCWSTR = w!("Kalam");
/// Starts in the tray, without the window.
pub const HIDDEN: &str = "--hidden";

pub fn set(on: bool) -> windows::core::Result<()> {
    if !on {
        // SAFETY: constant strings.
        let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) };
        return if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { result.ok() };
    }
    let command = wide(&command()?);
    if read(RUN, RRF_RT_REG_SZ).is_some_and(|old| old == bytes(&command)) {
        return Ok(());
    }
    let mut key = HKEY::default();
    // SAFETY: `key` is closed below; the value is a null-terminated string with its size in bytes.
    unsafe {
        RegCreateKeyW(HKEY_CURRENT_USER, RUN, &mut key).ok()?;
        let result = RegSetValueExW(key, NAME, None, REG_SZ, Some(&bytes(&command)));
        let _ = RegCloseKey(key);
        result.ok()
    }
}

/// The user switched Kalam off in Task Manager; only they can switch it on again there.
pub fn blocked() -> bool {
    read(APPROVED, RRF_RT_REG_BINARY).is_some_and(|state| state.first().is_some_and(|flags| flags & 1 == 1))
}

fn command() -> windows::core::Result<String> {
    let exe = std::env::current_exe().map_err(|e| windows::core::Error::from(WIN32_ERROR(e.raw_os_error().unwrap_or(1) as u32)))?;
    Ok(format!("\"{}\" {HIDDEN}", exe.display()))
}

fn bytes(text: &[u16]) -> Vec<u8> {
    text.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn read(key: PCWSTR, kind: windows::Win32::System::Registry::REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let mut data = vec![0u8; 4096];
    let mut size = data.len() as u32;
    // SAFETY: `size` is the size of `data` and is updated to what was written.
    let result =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, key, NAME, kind, None, Some(data.as_mut_ptr().cast()), Some(&mut size)) };
    result.is_ok().then(|| {
        data.truncate(size as usize);
        data
    })
}
