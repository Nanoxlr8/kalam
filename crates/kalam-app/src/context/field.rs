//! Is this a text field, and what stands around the caret? Pure rules over facts that `win32` and `uia` collected.
use kalam_core::FieldState;

/// Characters kept on each side of the caret.
pub const BEFORE: usize = 200;
pub const AFTER: usize = 60;
/// A longer selection counts as unknown: cutting it would lose the user's text in a voice edit.
pub const MAX_SELECTION: usize = 60_000;

/// What UI Automation said about the focused element. `None` = it did not say.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// `UIA_*ControlTypeId`, 0 = not asked.
    pub control_type: i32,
    pub password: bool,
    /// Value pattern: may the value be set?
    pub value_read_only: Option<bool>,
    /// Text attribute at the caret. More reliable than the value pattern, where an app has it.
    pub caret_read_only: Option<bool>,
    /// The app reported a caret or a selection.
    pub has_caret: bool,
    /// Chrome, Edge and everything built on them.
    pub chromium: bool,
}

mod control {
    pub const COMBO_BOX: i32 = 50003;
    pub const EDIT: i32 = 50004;
    pub const LIST_ITEM: i32 = 50007;
    pub const MENU_ITEM: i32 = 50011;
    pub const TREE_ITEM: i32 = 50024;
    pub const DOCUMENT: i32 = 50030;
    pub const PANE: i32 = 50033;
    /// Button, calendar, check box, link, image, list, menu, menu bar, progress bar, radio button, scroll bar, slider,
    /// status bar, tab, tab item, tool bar, tool tip, tree, thumb, split button, header, header item, title bar, separator.
    pub const NEVER_TEXT: &[i32] = &[
        50000, 50001, 50002, 50005, 50006, 50008, 50009, 50010, 50012, 50013, 50014, 50015, 50017, 50018, 50019, 50021, 50022,
        50023, 50027, 50031, 50034, 50035, 50037, 50038,
    ];
}

impl Facts {
    /// The page itself rather than something in it.
    pub fn is_whole_page(&self) -> bool {
        matches!(self.control_type, control::DOCUMENT | control::PANE)
    }
}

/// From the ARIA properties a browser passes on: "readonly=false;multiline=true;...".
pub fn multiline(aria: &str) -> Option<bool> {
    aria.split(';').find_map(|pair| pair.strip_prefix("multiline=")).and_then(|value| value.parse().ok())
}

/// Refusing a good field is worse than typing into a bad one, so everything that is not certain stays `Unknown`.
pub fn classify(facts: &Facts) -> FieldState {
    if facts.password {
        return FieldState::Password;
    }
    if facts.caret_read_only == Some(false) && facts.has_caret {
        return FieldState::Editable;
    }
    let kind = facts.control_type;
    if control::NEVER_TEXT.contains(&kind) {
        return if facts.has_caret || facts.value_read_only == Some(false) { FieldState::Unknown } else { FieldState::NotText };
    }
    match kind {
        // In a browser the "focused" item can be a suggestion while the user types in the box above it.
        control::LIST_ITEM | control::MENU_ITEM | control::TREE_ITEM if !facts.chromium && !facts.has_caret => FieldState::NotText,
        control::EDIT | control::COMBO_BOX => match (facts.value_read_only, facts.caret_read_only) {
            (Some(true), Some(true)) => FieldState::ReadOnly,
            // Without a caret there is nothing to contradict the claim.
            (Some(true), None) if !facts.has_caret => FieldState::ReadOnly,
            (Some(true), _) => FieldState::Unknown,
            _ => FieldState::Editable,
        },
        control::DOCUMENT => match (facts.value_read_only, facts.caret_read_only) {
            (Some(false), _) => FieldState::Editable,
            // A web page with nothing focused in it. Typing there would press its keyboard shortcuts.
            (Some(true), Some(true)) if facts.chromium => FieldState::NotText,
            (Some(true), Some(true)) => FieldState::ReadOnly,
            _ => FieldState::Unknown,
        },
        _ if facts.value_read_only == Some(false) => FieldState::Editable,
        _ => FieldState::Unknown,
    }
}

/// Windows, Word and browsers each have their own idea of a line break, and web pages mark embedded objects in the text.
pub fn tidy(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").replace(['\u{fffc}', '\0'], "")
}

pub fn last_chars(text: &str, count: usize) -> &str {
    match text.char_indices().rev().nth(count.saturating_sub(1)) {
        Some((start, _)) if count > 0 => &text[start..],
        _ if count == 0 => "",
        _ => text,
    }
}

pub fn first_chars(text: &str, count: usize) -> &str {
    text.char_indices().nth(count).map_or(text, |(end, _)| &text[..end])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Around {
    pub before: String,
    pub after: String,
    pub selection: Option<String>,
}

/// Cuts the text of a classic edit control at its selection. Positions are UTF-16 units into `text`.
pub fn around(text: &[u16], start: usize, end: usize) -> Option<Around> {
    if start > end || end > text.len() {
        return None;
    }
    // Two units per character is the most there can be.
    let before = String::from_utf16_lossy(&text[start.saturating_sub(BEFORE * 2)..start]);
    let after = String::from_utf16_lossy(&text[end..text.len().min(end + AFTER * 2)]);
    let selection = (start < end && end - start <= MAX_SELECTION).then(|| tidy(&String::from_utf16_lossy(&text[start..end])));
    Some(Around {
        before: last_chars(&tidy(&before), BEFORE).to_string(),
        after: first_chars(&tidy(&after), AFTER).to_string(),
        selection,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(control_type: i32) -> Facts {
        Facts { control_type, ..Facts::default() }
    }

    #[test]
    fn unknown_never_blocks() {
        for kind in [0, 50025, 50026, 50033, 50029, 50036, control::DOCUMENT] {
            assert_eq!(classify(&facts(kind)), FieldState::Unknown, "{kind}");
        }
        // An app that calls its editor read-only while showing a caret in it (seen in the wild) is not refused.
        let claims = Facts { value_read_only: Some(true), has_caret: true, ..facts(control::EDIT) };
        assert_eq!(classify(&claims), FieldState::Unknown);
    }

    #[test]
    fn text_fields_are_found_whatever_they_call_themselves() {
        assert_eq!(classify(&facts(control::EDIT)), FieldState::Editable);
        assert_eq!(classify(&facts(control::COMBO_BOX)), FieldState::Editable);
        let rich = Facts { caret_read_only: Some(false), has_caret: true, value_read_only: Some(true), ..facts(50026) };
        assert_eq!(classify(&rich), FieldState::Editable, "a contenteditable is a group");
        assert_eq!(classify(&Facts { value_read_only: Some(false), ..facts(50025) }), FieldState::Editable);
    }

    #[test]
    fn certain_refusals() {
        assert_eq!(classify(&Facts { password: true, ..facts(control::EDIT) }), FieldState::Password);
        assert_eq!(classify(&facts(50000)), FieldState::NotText);
        assert_eq!(classify(&facts(control::LIST_ITEM)), FieldState::NotText);
        let read_only = Facts { value_read_only: Some(true), caret_read_only: Some(true), has_caret: true, ..facts(control::EDIT) };
        assert_eq!(classify(&read_only), FieldState::ReadOnly);
        assert_eq!(classify(&Facts { value_read_only: Some(true), ..facts(control::EDIT) }), FieldState::ReadOnly);
        let page = Facts { value_read_only: Some(true), caret_read_only: Some(true), chromium: true, ..facts(control::DOCUMENT) };
        assert_eq!(classify(&page), FieldState::NotText);
        assert_eq!(classify(&Facts { chromium: false, ..page }), FieldState::ReadOnly, "a protected document");
    }

    #[test]
    fn a_suggestion_list_in_a_browser_does_not_hide_the_box() {
        assert_eq!(classify(&Facts { chromium: true, ..facts(control::LIST_ITEM) }), FieldState::Unknown);
        assert_eq!(classify(&Facts { has_caret: true, ..facts(50000) }), FieldState::Unknown);
    }

    #[test]
    fn what_aria_says_about_lines() {
        assert_eq!(multiline("readonly=false;multiline=true;required=false"), Some(true));
        assert_eq!(multiline("multiline=false"), Some(false));
        assert_eq!(multiline("readonly=false"), None);
        assert!(facts(control::DOCUMENT).is_whole_page() && !facts(control::EDIT).is_whole_page());
    }

    #[test]
    fn text_is_cut_around_the_caret() {
        let text: Vec<u16> = "السلام\r\nhi 😀 there".encode_utf16().collect();
        let caret = "السلام\r\nhi 😀".encode_utf16().count();
        let got = around(&text, caret, caret);
        assert_eq!(got, Some(Around { before: "السلام\nhi 😀".into(), after: " there".into(), selection: None }));
        let selected = around(&text, 0, 6).and_then(|a| a.selection);
        assert_eq!(selected.as_deref(), Some("السلام"));
        assert_eq!(around(&text, 5, 2), None);
        assert_eq!(around(&text, 0, 999), None);
        assert_eq!(around(&[], 0, 0), Some(Around { before: String::new(), after: String::new(), selection: None }));
    }

    #[test]
    fn long_text_is_trimmed_by_characters() {
        let text: Vec<u16> = "ا".repeat(500).encode_utf16().collect();
        let got = around(&text, 250, 250).map(|a| (a.before.chars().count(), a.after.chars().count()));
        assert_eq!(got, Some((BEFORE, AFTER)));
        assert_eq!((last_chars("abc", 2), last_chars("abc", 9), last_chars("abc", 0)), ("bc", "abc", ""));
        assert_eq!((first_chars("abc", 2), first_chars("abc", 9), first_chars("", 1)), ("ab", "abc", ""));
    }
}
