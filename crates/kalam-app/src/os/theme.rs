//! Dark or light, as the user set it in Windows.
use windows::core::w;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

/// `theme` is the setting: "dark", "light" or "system".
pub fn is_dark(theme: &str) -> bool {
    match theme {
        "dark" => true,
        "light" => false,
        _ => !windows_is_light(),
    }
}

fn windows_is_light() -> bool {
    let (mut value, mut size) = (1u32, size_of::<u32>() as u32);
    // SAFETY: the value is four bytes, as `size` says. It is left as it is when the entry is missing.
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    value != 0
}
