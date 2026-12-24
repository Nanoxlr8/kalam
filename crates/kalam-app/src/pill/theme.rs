//! Colours, the same as in the main window (`ui/app.css`): one accent that means "on, ready, yours", red only for recording
//! and failures, amber only for "look here".
use windows::core::{w, BOOL, PCSTR, PCWSTR};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_BTNFACE, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW,
    COLOR_WINDOWTEXT, SYS_COLOR_INDEX,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_THEMECHANGED,
};

/// Red, green, blue and opacity, 0.0 ..= 1.0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    const fn hex(rgb: u32) -> Color {
        const fn part(value: u32) -> f32 {
            (value & 0xFF) as f32 / 255.0
        }
        Color([part(rgb >> 16), part(rgb >> 8), part(rgb), 1.0])
    }

    /// As opaque as `alpha` says, whatever it was.
    pub const fn with_alpha(self, alpha: f32) -> Color {
        Color([self.0[0], self.0[1], self.0[2], alpha])
    }

    /// Fainter by this factor.
    pub fn faded(self, by: f32) -> Color {
        self.with_alpha(self.0[3] * by)
    }

    pub fn mix(self, other: Color, part: f32) -> Color {
        Color(std::array::from_fn(|i| self.0[i] + (other.0[i] - self.0[i]) * part))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub surface: Color,
    /// A quieter area on the surface, for quoted text.
    pub inset: Color,
    /// Buttons and key caps.
    pub control: Color,
    /// Laid over a button under the mouse, and while it is pressed.
    pub hover: Color,
    pub press: Color,
    /// The hairline around the pill.
    pub line: Color,
    pub ink: Color,
    pub ink_2: Color,
    pub ink_3: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub red: Color,
    pub amber: Color,
    pub shadow: f32,
    /// Windows high contrast: system colours, a strong outline, no shadow.
    pub contrast: bool,
}

const SHADE: Color = Color::hex(0x122622);
const GLOW: Color = Color::hex(0xE2F4EE);

pub const LIGHT: Palette = Palette {
    surface: Color::hex(0xFFFFFF),
    inset: Color::hex(0xF2F4F3),
    control: Color::hex(0xEEF1F0),
    hover: SHADE.with_alpha(0.07),
    press: SHADE.with_alpha(0.13),
    line: SHADE.with_alpha(0.17),
    ink: Color::hex(0x16201D),
    ink_2: Color::hex(0x4A5652),
    ink_3: Color::hex(0x64706C),
    accent: Color::hex(0x0A7A70),
    on_accent: Color::hex(0xFFFFFF),
    red: Color::hex(0xC02B20),
    amber: Color::hex(0x8F5600),
    shadow: 0.2,
    contrast: false,
};

pub const DARK: Palette = Palette {
    surface: Color::hex(0x222625),
    inset: Color::hex(0x1A1D1C),
    control: Color::hex(0x363D3B),
    hover: GLOW.with_alpha(0.09),
    press: GLOW.with_alpha(0.04),
    line: GLOW.with_alpha(0.19),
    ink: Color::hex(0xECF1EF),
    ink_2: Color::hex(0xAEB9B5),
    ink_3: Color::hex(0x98A4A0),
    accent: Color::hex(0x54CDBD),
    on_accent: Color::hex(0x05231F),
    red: Color::hex(0xFF8A7D),
    amber: Color::hex(0xF0BA5C),
    shadow: 0.42,
    contrast: false,
};

/// `Settings::ui_theme`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    /// As Windows is set.
    System,
    Light,
    #[default]
    Dark,
}

impl Theme {
    pub fn from_setting(name: &str) -> Theme {
        match name {
            "light" => Theme::Light,
            "system" => Theme::System,
            _ => Theme::Dark,
        }
    }

    pub fn is_dark(self) -> bool {
        match self {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => !windows_uses_light(Surface::Apps),
        }
    }

    pub fn palette(self) -> Palette {
        if high_contrast() {
            contrast_palette()
        } else if self.is_dark() {
            DARK
        } else {
            LIGHT
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Apps,
    Taskbar,
}

/// Windows has one switch for apps and one for the taskbar.
pub fn windows_uses_light(surface: Surface) -> bool {
    let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let (name, default) = match surface {
        Surface::Apps => (w!("AppsUseLightTheme"), true),
        // Up to Windows 10 1809 the switch does not exist and the taskbar is dark.
        Surface::Taskbar => (w!("SystemUsesLightTheme"), false),
    };
    read_dword(path, name).map_or(default, |value| value != 0)
}

/// "Make text bigger" in the accessibility settings, 1.0 ..= 1.6. The pill grows as a whole.
pub fn text_scale() -> f32 {
    let percent = read_dword(w!("Software\\Microsoft\\Accessibility"), w!("TextScaleFactor")).unwrap_or(100);
    (percent as f32 / 100.0).clamp(1.0, 1.6)
}

fn read_dword(path: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let out = Some((&mut value as *mut u32).cast());
    // SAFETY: `out` points to 4 writable bytes and `size` says so.
    let result = unsafe { RegGetValueW(HKEY_CURRENT_USER, path, name, RRF_RT_REG_DWORD, None, out, Some(&mut size)) };
    result.is_ok().then_some(value)
}

pub fn animations_on() -> bool {
    let mut on = BOOL(1);
    let out = Some((&mut on as *mut BOOL).cast());
    // SAFETY: this query writes one BOOL.
    let asked = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, out, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default())
    };
    asked.is_err() || on.as_bool()
}

fn high_contrast() -> bool {
    let size = size_of::<HIGHCONTRASTW>() as u32;
    let mut state = HIGHCONTRASTW { cbSize: size, ..Default::default() };
    let out = Some((&mut state as *mut HIGHCONTRASTW).cast());
    // SAFETY: this query fills the structure whose size is given twice.
    let asked = unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, out, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default())
    };
    asked.is_ok() && state.dwFlags.contains(HCF_HIGHCONTRASTON)
}

fn contrast_palette() -> Palette {
    let system = |index: SYS_COLOR_INDEX| {
        // SAFETY: no pointers; an unknown index gives black.
        let bgr = unsafe { GetSysColor(index) };
        Color::hex((bgr & 0xFF) << 16 | (bgr & 0xFF00) | (bgr >> 16) & 0xFF)
    };
    let (back, text) = (system(COLOR_WINDOW), system(COLOR_WINDOWTEXT));
    Palette {
        surface: back,
        inset: back,
        control: system(COLOR_BTNFACE),
        hover: text.with_alpha(0.2),
        press: text.with_alpha(0.35),
        line: text,
        ink: text,
        ink_2: text,
        ink_3: system(COLOR_GRAYTEXT),
        accent: system(COLOR_HIGHLIGHT),
        on_accent: system(COLOR_HIGHLIGHTTEXT),
        red: system(COLOR_HOTLIGHT),
        amber: system(COLOR_HOTLIGHT),
        shadow: 0.0,
        contrast: true,
    }
}

/// Tells Windows to draw the menus of this program in the same theme. Not documented, but the same in every Windows since
/// 10 1809 (where it can only follow the Windows setting). Where it is missing, menus stay light.
pub fn theme_menus(theme: Theme) {
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemes = unsafe extern "system" fn();
    let mode = match theme {
        Theme::System => 1,
        Theme::Dark => 2,
        Theme::Light => 3,
    };
    let by_number = |number: usize| PCSTR(number as *const u8);
    // SAFETY: uxtheme.dll stays loaded, and these two numbers have these signatures wherever they exist.
    unsafe {
        let Ok(library) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let set = GetProcAddress(library, by_number(135));
        let flush = GetProcAddress(library, by_number(136));
        if let (Some(set), Some(flush)) = (set, flush) {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, SetPreferredAppMode>(set)(mode);
            std::mem::transmute::<unsafe extern "system" fn() -> isize, FlushMenuThemes>(flush)();
        }
    }
}

/// Windows tells every top-level window when one of the things above may have changed.
pub fn is_look_change(message: u32) -> bool {
    matches!(message, WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color) -> f32 {
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(c.0[0]) + 0.7152 * linear(c.0[1]) + 0.0722 * linear(c.0[2])
    }

    #[test]
    fn all_text_is_readable() {
        for palette in [LIGHT, DARK] {
            let on = |text: Color, back: Color| {
                let (a, b) = (luminance(text), luminance(back));
                (a.max(b) + 0.05) / (a.min(b) + 0.05)
            };
            for text in [palette.ink, palette.ink_2, palette.ink_3, palette.red, palette.amber, palette.accent] {
                assert!(on(text, palette.surface) >= 4.5, "{text:?}");
            }
            assert!(on(palette.on_accent, palette.accent) >= 4.5);
            assert!(on(palette.ink, palette.control) >= 7.0);
        }
    }
}
