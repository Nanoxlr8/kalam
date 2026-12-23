//! Names of hotkeys: "f8", "ctrl+shift+f8", "ctrl+win+space", "right ctrl", "mouse4". The settings file, the page and
//! the hotkey thread all use these names. Kalam 1 names still work.
use super::KeyProblem;
use std::fmt;
use std::str::FromStr;

/// Ctrl, Alt, Shift and Win, in the order they are written. The bits are those of `RegisterHotKey`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods(u8);

impl Mods {
    pub const NONE: Mods = Mods(0);
    pub const ALT: Mods = Mods(1);
    pub const CTRL: Mods = Mods(2);
    pub const SHIFT: Mods = Mods(4);
    pub const WIN: Mods = Mods(8);
    const WRITTEN: [(Mods, &str); 4] =
        [(Mods::CTRL, "ctrl"), (Mods::ALT, "alt"), (Mods::SHIFT, "shift"), (Mods::WIN, "win")];

    pub fn all() -> impl Iterator<Item = Mods> {
        (0..16).map(Mods)
    }

    /// Only the lowest four bits count.
    pub fn from_bits(bits: u8) -> Mods {
        Mods(bits & 15)
    }

    pub fn bits(self) -> u8 {
        self.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn has(self, other: Mods) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn with(self, other: Mods) -> Mods {
        Mods(self.0 | other.0)
    }

    pub fn without(self, other: Mods) -> Mods {
        Mods(self.0 & !other.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Middle,
    /// The rear side button, "Back" in browsers.
    Back,
    Forward,
}

impl MouseButton {
    pub const ALL: [MouseButton; 3] = [MouseButton::Middle, MouseButton::Back, MouseButton::Forward];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A Windows virtual key code. It does not depend on the keyboard language.
    Vk(u16),
    /// The only modifier that works as a hotkey on its own.
    RightCtrl,
    Mouse(MouseButton),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub mods: Mods,
    pub key: Key,
}

pub(super) const VK_TAB: u16 = 0x09;
pub(super) const VK_ESC: u16 = 0x1B;
pub(super) const VK_SPACE: u16 = 0x20;
pub(super) const VK_INSERT: u16 = 0x2D;
pub(super) const VK_F4: u16 = 0x73;
pub(super) const VK_F12: u16 = 0x7B;
pub(super) const VK_RCTRL: u16 = 0xA3;
pub(super) const VK_RALT: u16 = 0xA5;

/// The first name of a code is the one we write; the others are understood.
const NAMES: &[(u16, &str)] = &[
    (0x03, "break"),
    (0x08, "backspace"),
    (VK_TAB, "tab"),
    (0x0C, "clear"),
    (0x0D, "enter"),
    (0x0D, "return"),
    (0x13, "pause"),
    (0x14, "caps lock"),
    (0x14, "capital"),
    (VK_ESC, "esc"),
    (VK_ESC, "escape"),
    (VK_SPACE, "space"),
    (0x21, "page up"),
    (0x21, "pgup"),
    (0x22, "page down"),
    (0x22, "pgdn"),
    (0x23, "end"),
    (0x24, "home"),
    (0x25, "left"),
    (0x26, "up"),
    (0x27, "right"),
    (0x28, "down"),
    (0x2C, "print screen"),
    (0x2C, "prtsc"),
    (VK_INSERT, "insert"),
    (VK_INSERT, "ins"),
    (0x2E, "delete"),
    (0x2E, "del"),
    (0x2F, "help"),
    (0x5D, "menu"),
    (0x5D, "apps"),
    (0x5F, "sleep"),
    (0x6A, "num multiply"),
    (0x6B, "num plus"),
    (0x6C, "num separator"),
    (0x6D, "num minus"),
    (0x6E, "num dot"),
    (0x6F, "num divide"),
    (0x90, "num lock"),
    (0x91, "scroll lock"),
    (0x91, "scroll"),
    (VK_RALT, "right alt"),
    (VK_RALT, "ralt"),
    (VK_RALT, "alt gr"),
    (0xA6, "browser back"),
    (0xA7, "browser forward"),
    (0xA8, "browser refresh"),
    (0xA9, "browser stop"),
    (0xAA, "browser search"),
    (0xAB, "browser favorites"),
    (0xAC, "browser home"),
    (0xAD, "volume mute"),
    (0xAE, "volume down"),
    (0xAF, "volume up"),
    (0xB0, "next track"),
    (0xB1, "previous track"),
    (0xB2, "stop media"),
    (0xB3, "play pause"),
    (0xB3, "play/pause media"),
    (0xB4, "mail"),
    (0xB5, "media select"),
    (0xB6, "app 1"),
    (0xB7, "app 2"),
    (0xBA, "semicolon"),
    (0xBB, "equals"),
    (0xBC, "comma"),
    (0xBD, "minus"),
    (0xBE, "period"),
    (0xBF, "slash"),
    (0xC0, "backtick"),
    (0xDB, "left bracket"),
    (0xDC, "backslash"),
    (0xDD, "right bracket"),
    (0xDE, "quote"),
    (0xE2, "less than"),
];

const MOUSE_NAMES: &[(MouseButton, &str)] = &[
    (MouseButton::Middle, "middle mouse"),
    (MouseButton::Middle, "mouse3"),
    (MouseButton::Back, "mouse4"),
    (MouseButton::Back, "x1"),
    (MouseButton::Back, "xbutton1"),
    (MouseButton::Forward, "mouse5"),
    (MouseButton::Forward, "x2"),
    (MouseButton::Forward, "xbutton2"),
];

/// Everything that is not a letter or a digit is ignored, so "Scroll Lock", "scroll_lock" and "scrolllock" are the same.
fn same_name(a: &str, b: &str) -> bool {
    let letters = |s: &str| -> Vec<char> { s.chars().filter(|c| c.is_ascii_alphanumeric()).collect() };
    letters(a) == letters(b)
}

fn mod_of(name: &str) -> Option<Mods> {
    let name = ["left", "right"].iter().find_map(|side| name.strip_prefix(side)).unwrap_or(name).trim();
    Some(match name {
        "ctrl" | "control" => Mods::CTRL,
        "alt" | "option" => Mods::ALT,
        "shift" => Mods::SHIFT,
        "win" | "windows" | "super" | "cmd" | "meta" => Mods::WIN,
        _ => return None,
    })
}

fn key_of(name: &str) -> Option<Key> {
    let bytes = name.as_bytes();
    if let [single] = bytes {
        return single.is_ascii_alphanumeric().then(|| Key::Vk(u16::from(single.to_ascii_uppercase())));
    }
    if ["rightctrl", "rightcontrol", "rctrl"].iter().any(|n| same_name(name, n)) {
        return Some(Key::RightCtrl);
    }
    let number = |prefix: &str| name.strip_prefix(prefix).and_then(|n| n.trim().parse::<u16>().ok());
    if let Some(n) = number("f").filter(|n| (1..=24).contains(n)) {
        return Some(Key::Vk(0x6F + n));
    }
    if let Some(n) = number("numpad").or_else(|| number("num")).filter(|n| *n <= 9) {
        return Some(Key::Vk(0x60 + n));
    }
    if let Some(code) = name.strip_prefix("key ").and_then(|hex| u16::from_str_radix(hex, 16).ok()) {
        return (1..0xFF).contains(&code).then_some(Key::Vk(code));
    }
    let mouse = MOUSE_NAMES.iter().find(|(_, n)| same_name(name, n)).map(|(button, _)| Key::Mouse(*button));
    mouse.or_else(|| NAMES.iter().find(|(_, n)| same_name(name, n)).map(|(vk, _)| Key::Vk(*vk)))
}

/// The name is not one of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownKey;

impl fmt::Display for UnknownKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no key has this name")
    }
}

impl std::error::Error for UnknownKey {}

impl FromStr for Hotkey {
    type Err = UnknownKey;

    fn from_str(text: &str) -> Result<Self, UnknownKey> {
        let text = text.trim().to_lowercase();
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop().and_then(key_of).ok_or(UnknownKey)?;
        let mods = parts.into_iter().try_fold(Mods::NONE, |mods, part| Some(mods.with(mod_of(part)?)));
        let hotkey = Hotkey { mods: mods.ok_or(UnknownKey)?, key };
        if key == Key::RightCtrl && !hotkey.mods.is_empty() {
            return Err(UnknownKey);
        }
        Ok(hotkey)
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (_, name) in Mods::WRITTEN.iter().filter(|(one, _)| self.mods.has(*one)) {
            write!(f, "{name}+")?;
        }
        match self.key {
            Key::RightCtrl => f.write_str("right ctrl"),
            Key::Mouse(button) => {
                f.write_str(MOUSE_NAMES.iter().find(|(b, _)| *b == button).map_or("", |(_, name)| name))
            }
            Key::Vk(vk @ 0x70..=0x87) => write!(f, "f{}", vk - 0x6F),
            Key::Vk(vk @ 0x60..=0x69) => write!(f, "num {}", vk - 0x60),
            Key::Vk(vk @ (0x30..=0x39 | 0x41..=0x5A)) => write!(f, "{}", char::from(vk as u8).to_ascii_lowercase()),
            Key::Vk(vk) => match NAMES.iter().find(|(code, _)| *code == vk) {
                Some((_, name)) => f.write_str(name),
                None => write!(f, "key {vk:x}"),
            },
        }
    }
}

/// Ctrl plus one of these is a shortcut people use in every program.
const EVERYDAY_CTRL: &[u8] = b"ABCFINOPSTUVWXYZ\t\r\x08";

impl Hotkey {
    /// What is wrong with this key, no matter what other programs do.
    pub fn problem(self) -> Option<KeyProblem> {
        let Key::Vk(vk) = self.key else { return None };
        if self.belongs_to_windows(vk) {
            return Some(KeyProblem::Reserved);
        }
        let plain = self.mods.without(Mods::SHIFT).is_empty();
        (plain && types_text(vk)).then_some(KeyProblem::TypesText)
    }

    fn belongs_to_windows(self, vk: u16) -> bool {
        let everyday = u8::try_from(vk).is_ok_and(|vk| EVERYDAY_CTRL.contains(&vk));
        match vk {
            // F12 is the debugger's. Esc cancels. Right Alt opens menus and types characters on some keyboards.
            VK_F12 | VK_ESC | VK_RALT => true,
            VK_F4 | VK_TAB | VK_SPACE if self.mods.has(Mods::ALT) => true,
            VK_INSERT => self.mods == Mods::SHIFT || self.mods == Mods::CTRL,
            _ => self.mods == Mods::CTRL && (everyday || moves_the_caret(vk)),
        }
    }

    /// Why Windows refused to give us this key. With the Win key it is nearly always Windows itself that uses it, such as
    /// Ctrl+Win+Space for the keyboard language.
    pub(super) fn refusal(self) -> KeyProblem {
        if self.mods.has(Mods::WIN) {
            KeyProblem::Reserved
        } else {
            KeyProblem::InUse
        }
    }

    /// Holding this key down types something, or would if a modifier were let go first.
    pub(super) fn repeats_text(self) -> bool {
        matches!(self.key, Key::Vk(vk) if types_text(vk))
    }
}

fn moves_the_caret(vk: u16) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2E)
}

fn types_text(vk: u16) -> bool {
    let named = matches!(vk, 0x08 | VK_TAB | 0x0D | 0x14 | VK_SPACE | 0x90);
    let letters = matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F);
    let punctuation = matches!(vk, 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2);
    named || letters || punctuation || moves_the_caret(vk)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> Hotkey {
        name.parse().unwrap_or_else(|_| panic!("{name} is a key"))
    }

    #[test]
    fn every_name_survives_a_round_trip() {
        let plain = (1..0xFFu16).map(Key::Vk).chain([Key::RightCtrl]).chain(MouseButton::ALL.map(Key::Mouse));
        for key in plain {
            if matches!(key, Key::Vk(1..=6 | 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA4)) && key != Key::Vk(3) {
                continue; // mouse buttons and modifiers are not named by their code
            }
            for mods in Mods::all().filter(|mods| mods.is_empty() || key != Key::RightCtrl) {
                let hotkey = Hotkey { mods, key };
                assert_eq!(hotkey.to_string().parse(), Ok(hotkey), "{hotkey}");
            }
        }
    }

    #[test]
    fn writes_the_names_the_settings_page_shows() {
        for name in
            ["f8", "shift+f8", "ctrl+f8", "ctrl+shift+f8", "ctrl+win+space", "ctrl+alt+shift+win+d", "right ctrl"]
        {
            assert_eq!(key(name).to_string(), name);
        }
        for name in ["pause", "scroll lock", "insert", "mouse4", "mouse5", "middle mouse", "num 0", "f24", "ctrl+7"] {
            assert_eq!(key(name).to_string(), name);
        }
        assert_eq!(key("Win + CTRL+ Space").to_string(), "ctrl+win+space");
    }

    #[test]
    fn names_of_kalam_1_and_other_spellings_work() {
        for name in ["f6", "f7", "f8", "f9", "f10", "f12", "pause", "scroll lock", "insert", "right alt", "right ctrl"]
        {
            assert_eq!(key(name).to_string(), name, "Kalam 1 offered it");
        }
        assert_eq!(key("ScrollLock"), key("scroll_lock"));
        assert_eq!(key("Right Control"), key("right ctrl"));
        assert_eq!(key("control+windows+space"), key("ctrl+win+space"));
        assert_eq!(key("right ctrl+f9"), key("ctrl+f9"));
        assert_eq!(key("XButton1"), key("mouse4"));
        assert_eq!(key("numpad 5"), key("num5"));
        assert_eq!(key("PgUp"), key("page up"));
    }

    #[test]
    fn nonsense_is_refused() {
        for name in [
            "",
            " ",
            "+",
            "f0",
            "f25",
            "f8+f9",
            "ctrl",
            "shift+ctrl",
            "ctrl+",
            "ف8",
            "num 12",
            "key ff",
            "key 0",
            "blah",
            "hyper+f8",
            "shift+right ctrl",
        ] {
            assert_eq!(name.parse::<Hotkey>(), Err(UnknownKey), "{name:?}");
        }
    }

    #[test]
    fn r22_keys_people_type_with_and_keys_of_windows_are_refused() {
        let is =
            |names: &[&str], problem| names.iter().for_each(|name| assert_eq!(key(name).problem(), problem, "{name}"));
        is(
            &[
                "a",
                "shift+a",
                "7",
                "space",
                "enter",
                "backspace",
                "delete",
                "left",
                "shift+home",
                "comma",
                "num 5",
                "caps lock",
            ],
            Some(KeyProblem::TypesText),
        );
        is(
            &[
                "f12",
                "ctrl+f12",
                "esc",
                "right alt",
                "alt+f4",
                "alt+tab",
                "alt+space",
                "ctrl+c",
                "ctrl+v",
                "ctrl+left",
                "shift+insert",
            ],
            Some(KeyProblem::Reserved),
        );
        is(
            &[
                "f8",
                "shift+f8",
                "ctrl+f8",
                "ctrl+shift+f8",
                "ctrl+win+space",
                "ctrl+alt+d",
                "alt+a",
                "ctrl+shift+v",
                "pause",
                "scroll lock",
                "insert",
                "f13",
                "right ctrl",
                "mouse4",
                "middle mouse",
                "ctrl+space",
                "ctrl+backtick",
                "play pause",
            ],
            None,
        );
    }
}
