//! Every decision about typing into other apps, as pure functions and tables. No Windows calls, tested on any OS.
use kalam_core::settings::InsertMethod;
use kalam_core::{AppKind, Field, FieldState, HoldReason, Target};
use std::time::Duration;

/// An insert is always answered within this time. After a `Held` nothing lands any more.
pub const ANSWER_WITHIN: Duration = Duration::from_millis(4500);
/// Longer texts are not typed letter by letter unless the user chose typing for this app.
pub const TYPE_LIMIT: usize = 200;

// ------------------------------------------------------------------ how an app wants its text

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Chord {
    CtrlV,
    ShiftInsert,
}

impl Chord {
    pub fn other(self) -> Chord {
        match self {
            Chord::CtrlV => Chord::ShiftInsert,
            Chord::ShiftInsert => Chord::CtrlV,
        }
    }
}

/// Who handles the keys: decides how long "nobody asked for the text" has to last before it means anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hands {
    /// The window's own thread. Once it answers pings, it has seen the keys.
    Own,
    /// Another process or thread (browsers, Electron, Java). The window answers while the page is still busy, so only the
    /// full waiting time proves anything.
    Elsewhere,
    /// Not known.
    Unknown,
}

impl Hands {
    /// Time the window must have been responsive without anyone reading the text.
    pub fn patience(self) -> Duration {
        match self {
            Hands::Own => Duration::from_millis(700),
            Hands::Unknown => Duration::from_millis(2000),
            Hands::Elsewhere => ANSWER_WITHIN,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
    CtrlZ,
    /// Ctrl+Z would suspend the running program.
    Backspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub chord: Chord,
    pub hands: Hands,
    /// Line breaks would run commands or spill into other cells.
    pub join_lines: bool,
    /// Enter sends the message, so a typed line break is Shift+Enter.
    pub enter_sends: bool,
    /// Cells: a leading `=`, `+`, `-` or `@` starts a formula, and each line would go to its own row.
    pub grid: bool,
    /// Forwards the clipboard to another machine before the paste key arrives.
    pub forwards_clipboard: bool,
    pub undo: Undo,
    /// Brackets are closed and words completed while one types.
    pub rewrites_typing: bool,
}

const PLAIN: Profile = Profile {
    chord: Chord::CtrlV,
    hands: Hands::Unknown,
    join_lines: false,
    enter_sends: false,
    grid: false,
    forwards_clipboard: false,
    undo: Undo::CtrlZ,
    rewrites_typing: false,
};

const VS_CODE_FAMILY: &[&str] = &[
    "code.exe", "code - insiders.exe", "vscodium.exe", "cursor.exe", "windsurf.exe", "antigravity.exe", "trae.exe", "kiro.exe",
    "positron.exe", "void.exe",
];
/// Terminals whose window belongs to a web page or paints elsewhere.
const WEB_TERMINALS: &[&str] = &["tabby.exe", "hyper.exe"];
/// Classes of windows that handle keys on the thread that owns them.
const OWN_HANDS: &[&str] = &[
    "Edit", "Scintilla", "_WwG", "EXCEL6", "EXCEL7", "ConsoleWindowClass", "mintty", "PuTTY", "VirtualConsoleClass", "RichEditD2DPT",
];

pub fn profile(target: &Target) -> Profile {
    let class = target.focus_class.as_str();
    let is_web = class.starts_with("Chrome_") || class.starts_with("MozillaWindowClass") || class.starts_with("SunAwt");
    let mut profile = PLAIN;
    profile.hands = if is_web || WEB_TERMINALS.contains(&target.exe.as_str()) {
        Hands::Elsewhere
    } else if OWN_HANDS.contains(&class) || is_edit_control(class) {
        Hands::Own
    } else {
        Hands::Unknown
    };
    match target.kind {
        AppKind::Terminal => {
            profile.chord = Chord::ShiftInsert;
            profile.join_lines = true;
            profile.undo = Undo::Backspace;
        }
        AppKind::RemoteDesktop => {
            profile.forwards_clipboard = true;
            profile.hands = Hands::Elsewhere;
        }
        AppKind::CodeEditor => {
            profile.rewrites_typing = true;
            // Works in the editor and in the built-in terminal, and Vim mode leaves it alone.
            if VS_CODE_FAMILY.contains(&target.exe.as_str()) {
                profile.chord = Chord::ShiftInsert;
                profile.hands = Hands::Elsewhere;
            }
        }
        AppKind::Chat => profile.enter_sends = true,
        AppKind::Spreadsheet => {
            profile.grid = class == "EXCEL7";
            // In a browser the grid cannot be told from an open cell, and lines pasted over the rows below are lost work.
            profile.join_lines = is_web;
        }
        _ => {}
    }
    profile
}

/// Controls that understand the edit messages: the system ones and the wrappers old toolkits put around them.
pub fn is_edit_control(class: &str) -> bool {
    let class = class.to_ascii_lowercase();
    matches!(
        class.as_str(),
        "edit" | "richedit" | "richedit20a" | "richedit20w" | "richedit50w" | "tedit" | "tmemo" | "trichedit" | "tntedit.unicodeclass"
    ) || class.starts_with("thunderrt6textbox")
        || class.starts_with("thunderrt5textbox")
        || (class.starts_with("windowsforms10.") && (class.contains(".edit.") || class.contains(".richedit")))
}

/// The rich variants count a line break as one position, plain ones as two.
pub fn is_rich_edit(class: &str) -> bool {
    class.to_ascii_lowercase().contains("richedit")
}

// ------------------------------------------------------------------ may we type here at all?

/// `insisted`: the user asked for this very place ("insert here"), or chose a method for this app. Then doubts about the field
/// do not count, but passwords and administrators still do.
pub fn refusal(target: &Target, field: &Field, method: InsertMethod, insisted: bool) -> Option<HoldReason> {
    if method == InsertMethod::CopyOnly {
        return Some(HoldReason::CopyOnly);
    }
    if target.elevated {
        return Some(HoldReason::Elevated);
    }
    match field.state {
        FieldState::Password => Some(HoldReason::Password),
        FieldState::ReadOnly if !insisted => Some(HoldReason::ReadOnly),
        FieldState::NotText if !insisted => Some(HoldReason::NoTextField),
        _ if target.hwnd == 0 => Some(HoldReason::NoTextField),
        _ => None,
    }
}

// ------------------------------------------------------------------ the user moved

/// Where the focus is now, compared with where the text belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Same,
    /// Same window, another control, and the original one still exists.
    OtherField,
    /// Same window, but the original field is gone: another browser tab, or the page replaced it.
    FieldGone,
    OtherWindow,
    WindowGone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    TypeHere,
    ReturnToField,
    /// Bring the window back, type, and return to where the user is now.
    ReturnToWindow,
    Hold(HoldReason),
}

/// `typing`: keys were pressed since the dictation began, so the user is at work somewhere. `same_page`: the window still
/// shows what it showed.
pub fn after_moving(place: Place, typing: bool, same_page: bool) -> Move {
    match place {
        Place::Same => Move::TypeHere,
        Place::WindowGone => Move::Hold(HoldReason::TargetGone),
        // Taking the focus from someone who types would send half their words to the wrong app.
        Place::OtherWindow | Place::OtherField if typing => Move::Hold(HoldReason::UserMovedOn),
        Place::OtherWindow => Move::ReturnToWindow,
        Place::OtherField => Move::ReturnToField,
        // Web apps rebuild their text box now and then; the caret is in the new one. A hidden tab cannot be reached.
        Place::FieldGone if same_page => Move::TypeHere,
        Place::FieldGone => Move::Hold(HoldReason::TargetGone),
    }
}

// ------------------------------------------------------------------ which way to put it in

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// `EM_REPLACESEL`: no clipboard, no keys, one undo step.
    Edit,
    Paste(Chord),
    Type,
}

#[derive(Clone, Copy, Debug)]
pub struct Situation<'a> {
    pub text: &'a str,
    pub method: InsertMethod,
    pub edit_control: bool,
    /// Something proves that letters typed here become text: an editable field or a caret. Without it, letters may be
    /// keyboard shortcuts ("#" deletes a mail in Gmail).
    pub text_field: bool,
    /// The user's clipboard holds something that cannot be put back.
    pub lossy: bool,
    /// What worked in this app before.
    pub learned: Option<Step>,
}

/// The ways to try, in order. The next one is only tried when it is proven that the one before delivered nothing.
pub fn plan(profile: &Profile, now: &Situation) -> Vec<Step> {
    let paste = Step::Paste(profile.chord);
    let short_line = now.text.chars().count() <= TYPE_LIMIT && !now.text.contains('\n');
    let may_type = short_line && now.text_field && !profile.rewrites_typing && !profile.forwards_clipboard;
    let mut steps = match now.method {
        InsertMethod::Type => return vec![Step::Type],
        InsertMethod::Paste => vec![paste],
        InsertMethod::Auto | InsertMethod::CopyOnly => {
            if !now.edit_control && now.lossy && may_type {
                return vec![Step::Type];
            }
            let mut steps = if now.edit_control { vec![Step::Edit, paste] } else { vec![paste] };
            if may_type {
                steps.push(Step::Type);
            }
            steps
        }
    };
    // The keys wait in one queue there, so a second shortcut cannot overtake a first one that is still pending.
    if profile.hands == Hands::Own {
        let at = steps.iter().position(|step| *step == paste).map_or(steps.len(), |at| at + 1);
        steps.insert(at, Step::Paste(profile.chord.other()));
    }
    if let Some(at) = now.learned.and_then(|step| steps.iter().position(|other| *other == step)) {
        steps[..=at].rotate_right(1);
    }
    steps
}

// ------------------------------------------------------------------ who gets the text from the clipboard

/// The text is handed out on demand, so each reader can be judged before it gets anything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Nothing on offer.
    #[default]
    Idle,
    /// Offered, but the paste key has not been sent. Whoever asks now is a clipboard manager.
    Offered,
    /// The paste key is on its way.
    Armed,
    /// Taken back. A paste key that arrives late gets nothing, so another method cannot double the text.
    Disarmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// The app we paste into, or a helper process of it.
    Target,
    /// Opened the clipboard without saying who it is.
    Nameless,
    /// Known to watch the clipboard.
    Watcher,
    Stranger,
}

/// `lenient`: the first try was refused to a stranger and the app got nothing, so the stranger may be its helper.
pub fn hands_over(stage: Stage, reader: Reader, forwards_clipboard: bool, lenient: bool) -> bool {
    match (stage, reader) {
        (Stage::Idle | Stage::Disarmed, _) | (_, Reader::Watcher) => false,
        (Stage::Offered, _) => forwards_clipboard,
        (Stage::Armed, Reader::Target | Reader::Nameless) => true,
        (Stage::Armed, Reader::Stranger) => forwards_clipboard || lenient,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proof {
    /// The target took the text after our key.
    Target,
    /// Someone took it, perhaps the target.
    Unknown,
    /// Nobody got it, so another way cannot double it.
    Nobody,
}

/// `(stage, reader)` of every read that was answered with the text.
pub fn proof(served: &[(Stage, Reader)]) -> Proof {
    if served.contains(&(Stage::Armed, Reader::Target)) {
        Proof::Target
    } else if served.is_empty() {
        Proof::Nobody
    } else {
        Proof::Unknown
    }
}

/// How long the text stays on the clipboard after the app took it. Some read it more than once, and browsers
/// (`fetches_late`) once in the window and again when the page gets to it.
pub fn linger(proof: Proof, verified: bool, watched_by_nameless: bool, fetches_late: bool) -> Duration {
    Duration::from_millis(match (proof, verified) {
        (_, true) => 120,
        (Proof::Target, _) if fetches_late => 1500,
        (Proof::Target, _) => 250,
        // Perhaps that was not the app, and it still has to come.
        _ if watched_by_nameless => 3000,
        _ => 1000,
    })
}

// ------------------------------------------------------------------ the text itself

/// Adapts the wording to what the place can hold. Never adds invisible marks.
pub fn shape(text: &str, profile: &Profile, field: &Field) -> String {
    let clean: String = text.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
    let mut text = if profile.join_lines || field.multiline == Some(false) {
        let lines: Vec<&str> = clean.split(['\n', '\t']).map(str::trim_end).filter(|line| !line.is_empty()).collect();
        // Keep the space that separates it from the words around the caret.
        let end = clean.trim_end_matches('\n');
        let tail = &end[end.trim_end().len()..];
        lines.join(" ") + if lines.is_empty() { "" } else { tail }
    } else {
        clean
    };
    if profile.grid && text.starts_with(['=', '+', '-', '@']) {
        text.insert(0, '\'');
    }
    text
}

/// Clipboard text and classic edit controls use Windows line breaks.
pub fn with_crlf(text: &str) -> String {
    text.replace('\n', "\r\n")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// One UTF-16 unit.
    Unit(u16),
    LineBreak,
    Tab,
}

/// Key presses in batches that never split a character.
pub fn presses(text: &str, batch: usize) -> Vec<Vec<Press>> {
    let mut batches: Vec<Vec<Press>> = vec![];
    for character in text.chars() {
        let mut units = [0u16; 2];
        let keys: Vec<Press> = match character {
            '\n' => vec![Press::LineBreak],
            '\t' => vec![Press::Tab],
            _ => character.encode_utf16(&mut units).iter().map(|unit| Press::Unit(*unit)).collect(),
        };
        match batches.last_mut().filter(|last| last.len() + keys.len() <= batch) {
            Some(last) => last.extend(keys),
            None => batches.push(keys),
        }
    }
    batches
}

/// How many Backspace presses remove it, or None when that is not certain (joined emoji go in one press in some apps and in
/// five in others).
pub fn backspaces(text: &str) -> Option<usize> {
    let joined = |c: char| matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{1f1e6}'..='\u{1f1ff}' | '\n');
    let count = text.chars().count();
    (count <= TYPE_LIMIT && !text.chars().any(joined)).then_some(count)
}

/// Apps change quotes, dashes and spaces, so only letters and digits are compared.
fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn tail(text: &str, count: usize) -> &str {
    text.char_indices().rev().nth(count - 1).map_or(text, |(start, _)| &text[start..])
}

/// The same characters in another order. Browsers show other programs a line that mixes Arabic with numbers or English in the
/// order it is painted, not the order it was written in.
pub fn is_reordered(found: &str, wanted: &str) -> bool {
    let sorted = |text: &str| {
        let mut all: Vec<char> = text.chars().collect();
        all.sort_unstable();
        all
    };
    wanted.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fefc}')) && sorted(found) == sorted(wanted)
}

/// Does `now`, the text before the caret, show that `text` was just added to `earlier`?
pub fn landed(now: &str, earlier: Option<&str>, text: &str) -> bool {
    const ENOUGH: usize = 40;
    let (now, added) = (letters(now), letters(text));
    if added.is_empty() {
        return false;
    }
    let end = tail(&added, ENOUGH);
    if !now.ends_with(end) {
        let end_of = |text: &str| is_reordered(tail(text, added.chars().count()), &added);
        // Within a line of both directions the new words can even stand between the old ones.
        return match earlier.map(letters) {
            Some(earlier) => (end_of(&now) && !end_of(&earlier)) || is_reordered(&now, &(earlier + &added)),
            None => end_of(&now),
        };
    }
    let Some(earlier) = earlier.map(letters) else { return true };
    // "no" after "no": only right if there are two of them now.
    !earlier.ends_with(end) || now.ends_with(tail(&(earlier + &added), ENOUGH + end.chars().count()))
}

/// Is `old` right before the caret, up to the changes apps make?
pub fn is_before_caret(before: &str, old: &str) -> bool {
    let (before, old) = (before.trim_end(), old.trim_end());
    if letters(old).is_empty() {
        return !old.is_empty() && before.ends_with(old);
    }
    // `before` may have been cut, so a long `old` is compared by its end.
    let (before, old) = (letters(before), letters(old));
    before.ends_with(&old) || is_reordered(tail(&before, old.chars().count()), &old) || (before.chars().count() >= 100 && old.ends_with(tail(&before, 100)))
}

// ------------------------------------------------------------------ the user's clipboard

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Copy the bytes of this format.
    Copy(u32),
    /// Windows or the owner makes it again from the others, or it means nothing without the owner.
    Skip,
    /// Cannot be copied; the clipboard will not be quite the same.
    Lose,
}

pub const CF_DIB: u32 = 8;
pub const CF_UNICODETEXT: u32 = 13;
const TEXTS: [u32; 3] = [1, 7, 13];
const PICTURES: [u32; 3] = [2, 8, 17];

/// `kept` holds the formats already copied, in the order the owner listed them (its own first, derived ones last).
pub fn keep(format: u32, name: &str, kept: &[u32]) -> Keep {
    let has_any = |group: &[u32]| group.iter().any(|f| kept.contains(f));
    match format {
        f if TEXTS.contains(&f) => if has_any(&TEXTS) { Keep::Skip } else { Keep::Copy(f) },
        // A bitmap handle is not memory; its twin is.
        f if PICTURES.contains(&f) => if has_any(&PICTURES) { Keep::Skip } else { Keep::Copy(if f == 2 { CF_DIB } else { f }) },
        // Palette: only for 256-colour screens.
        9 => Keep::Skip,
        // Metafiles, owner-drawn and private data are handles that only the owner understands.
        3 | 14 | 0x80..=0x8E | 0x200..=0x3FF => Keep::Lose,
        _ => match name {
            // Pointers into the living source app. Everything they stand for is also there as plain data.
            "DataObject" | "Ole Private Data" => Keep::Skip,
            "Embedded Object" | "Embed Source" | "Link Source" | "Link Source Descriptor" | "ObjectLink" | "OwnerLink" | "FileContents" => Keep::Lose,
            _ => Keep::Copy(format),
        },
    }
}

/// Would the user notice? Rich text and files survive without their live links; cells copied in Excel do not.
pub fn is_lossy(kept: &[String], lost: &[String]) -> bool {
    let kept_has = |name: &str| kept.iter().any(|k| k == name);
    if kept_has("Biff12") || kept_has("Biff8") || kept_has("XML Spreadsheet") {
        return true;
    }
    let rich = kept_has("Rich Text Format") || kept_has("HTML Format") || kept_has("CF_HDROP");
    !lost.is_empty() && !rich
}

/// "Copy" with nothing selected takes the whole line in code editors. That is not a selection.
pub fn is_whole_line_copy(kind: AppKind, text: &str, formats: &[String], editor_data: &str) -> bool {
    kind == AppKind::CodeEditor
        && (formats.iter().any(|f| f == "MSDEVLineSelect")
            || editor_data.contains("\"isFromEmptySelection\":true")
            || (!editor_data.contains("isFromEmptySelection") && text.ends_with('\n') && text.trim_end().lines().count() <= 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(exe: &str, class: &str, kind: AppKind) -> Target {
        Target { hwnd: 1, exe: exe.into(), focus_class: class.into(), kind, ..Target::default() }
    }

    fn situation(text: &str) -> Situation<'_> {
        Situation { text, method: InsertMethod::Auto, edit_control: false, text_field: true, lossy: false, learned: None }
    }

    #[test]
    fn profiles() {
        let code = profile(&target("cursor.exe", "Chrome_RenderWidgetHostHWND", AppKind::CodeEditor));
        assert_eq!((code.chord, code.hands, code.rewrites_typing), (Chord::ShiftInsert, Hands::Elsewhere, true));
        let studio = profile(&target("devenv.exe", "HwndWrapper[x]", AppKind::CodeEditor));
        assert_eq!((studio.chord, studio.hands), (Chord::CtrlV, Hands::Unknown));
        let console = profile(&target("cmd.exe", "ConsoleWindowClass", AppKind::Terminal));
        assert_eq!((console.chord, console.join_lines, console.undo, console.hands), (Chord::ShiftInsert, true, Undo::Backspace, Hands::Own));
        let grid = profile(&target("excel.exe", "EXCEL7", AppKind::Spreadsheet));
        assert!(grid.grid && !grid.join_lines);
        assert!(!profile(&target("excel.exe", "EXCEL6", AppKind::Spreadsheet)).grid, "inside a cell");
        let sheets = profile(&target("chrome.exe", "Chrome_RenderWidgetHostHWND", AppKind::Spreadsheet));
        assert!(sheets.join_lines && !sheets.grid);
        assert!(profile(&target("mstsc.exe", "IHWindowClass", AppKind::RemoteDesktop)).forwards_clipboard);
        assert!(profile(&target("whatsapp.exe", "Chrome_WidgetWin_0", AppKind::Chat)).enter_sends);
        assert_eq!(profile(&target("notepad.exe", "Edit", AppKind::Document)).hands, Hands::Own);
    }

    #[test]
    fn edit_controls_and_their_wrappers() {
        for class in ["Edit", "RichEdit20W", "RICHEDIT50W", "WindowsForms10.EDIT.app.0.141b42a_r6_ad1", "ThunderRT6TextBox", "TMemo"] {
            assert!(is_edit_control(class), "{class}");
        }
        for class in ["RichEditD2DPT", "Scintilla", "Chrome_RenderWidgetHostHWND", "_WwG", "", "WindowsForms10.Window.8.app"] {
            assert!(!is_edit_control(class), "{class}");
        }
        assert!(is_rich_edit("RICHEDIT50W") && !is_rich_edit("Edit"));
    }

    #[test]
    fn refusals() {
        let (here, field) = (target("a.exe", "X", AppKind::Generic), |state| Field { state, ..Field::default() });
        let check = |t: &Target, state, insisted| refusal(t, &field(state), InsertMethod::Auto, insisted);
        assert_eq!(check(&here, FieldState::Unknown, false), None);
        assert_eq!(check(&here, FieldState::ReadOnly, false), Some(HoldReason::ReadOnly));
        assert_eq!(check(&here, FieldState::NotText, false), Some(HoldReason::NoTextField));
        assert_eq!(check(&here, FieldState::NotText, true), None);
        assert_eq!(check(&here, FieldState::Password, true), Some(HoldReason::Password));
        let admin = Target { elevated: true, ..here.clone() };
        assert_eq!(check(&admin, FieldState::Editable, true), Some(HoldReason::Elevated));
        assert_eq!(check(&Target::default(), FieldState::Unknown, true), Some(HoldReason::NoTextField));
        assert_eq!(refusal(&here, &field(FieldState::Editable), InsertMethod::CopyOnly, true), Some(HoldReason::CopyOnly));
    }

    #[test]
    fn move_away_table() {
        use Place::*;
        for typing in [false, true] {
            for same_page in [false, true] {
                assert_eq!(after_moving(Same, typing, same_page), Move::TypeHere);
                assert_eq!(after_moving(WindowGone, typing, same_page), Move::Hold(HoldReason::TargetGone));
            }
        }
        assert_eq!(after_moving(OtherWindow, false, true), Move::ReturnToWindow);
        assert_eq!(after_moving(OtherWindow, true, true), Move::Hold(HoldReason::UserMovedOn));
        assert_eq!(after_moving(OtherField, false, true), Move::ReturnToField);
        assert_eq!(after_moving(OtherField, true, true), Move::Hold(HoldReason::UserMovedOn));
        assert_eq!(after_moving(FieldGone, false, true), Move::TypeHere);
        assert_eq!(after_moving(FieldGone, false, false), Move::Hold(HoldReason::TargetGone));
    }

    #[test]
    fn plans() {
        use Step::*;
        let paste = Paste(Chord::CtrlV);
        let insert = Paste(Chord::ShiftInsert);
        let native = Profile { hands: Hands::Own, ..PLAIN };
        assert_eq!(plan(&PLAIN, &situation("hi")), [paste, Type]);
        assert_eq!(plan(&PLAIN, &Situation { text_field: false, ..situation("hi") }), [paste], "letters could be shortcuts");
        assert_eq!(plan(&PLAIN, &situation("a\nb")), [paste], "Enter could send the message");
        assert_eq!(plan(&PLAIN, &situation(&"a".repeat(201))), [paste]);
        assert_eq!(plan(&native, &Situation { edit_control: true, ..situation("hi") }), [Edit, paste, insert, Type]);
        assert_eq!(plan(&PLAIN, &Situation { lossy: true, ..situation("hi") }), [Type], "copied cells stay on the clipboard");
        assert_eq!(plan(&PLAIN, &Situation { lossy: true, ..situation("a\nb") }), [paste]);
        assert_eq!(plan(&native, &Situation { lossy: true, edit_control: true, ..situation("x") })[0], Edit);
        let editor = Profile { rewrites_typing: true, ..PLAIN };
        assert_eq!(plan(&editor, &Situation { lossy: true, ..situation("f(x") }), [paste]);
        assert_eq!(plan(&PLAIN, &Situation { method: InsertMethod::Type, ..situation("a\nb") }), [Type]);
        assert_eq!(plan(&native, &Situation { method: InsertMethod::Paste, edit_control: true, ..situation("a") }), [paste, insert]);
        assert_eq!(plan(&native, &Situation { learned: Some(insert), ..situation("hi") }), [insert, paste, Type]);
        assert_eq!(plan(&native, &Situation { learned: Some(Edit), ..situation("hi") }), [paste, insert, Type]);
    }

    #[test]
    fn only_the_target_gets_the_text() {
        use Reader::*;
        for reader in [Target, Nameless, Watcher, Stranger] {
            for stage in [Stage::Idle, Stage::Disarmed] {
                assert!(!hands_over(stage, reader, true, true));
            }
            assert!(!hands_over(Stage::Offered, reader, false, true), "{reader:?} before the paste key");
        }
        assert!(hands_over(Stage::Armed, Target, false, false));
        assert!(hands_over(Stage::Armed, Nameless, false, false));
        assert!(!hands_over(Stage::Armed, Stranger, false, false));
        assert!(hands_over(Stage::Armed, Stranger, false, true));
        assert!(!hands_over(Stage::Armed, Watcher, true, true));
        assert!(hands_over(Stage::Offered, Stranger, true, false), "remote desktops fetch it early");
    }

    #[test]
    fn proof_table() {
        use Reader::*;
        assert_eq!(proof(&[]), Proof::Nobody);
        assert_eq!(proof(&[(Stage::Armed, Target)]), Proof::Target);
        assert_eq!(proof(&[(Stage::Armed, Nameless), (Stage::Armed, Target)]), Proof::Target);
        assert_eq!(proof(&[(Stage::Armed, Nameless)]), Proof::Unknown);
        assert_eq!(proof(&[(Stage::Offered, Target)]), Proof::Unknown, "a remote desktop fetched it, but has it been pasted?");
        assert!(linger(Proof::Target, true, false, false) < linger(Proof::Target, false, false, false));
        assert!(linger(Proof::Target, false, false, true) > linger(Proof::Target, false, false, false));
        assert!(linger(Proof::Unknown, false, true, false) > linger(Proof::Unknown, false, false, false));
    }

    #[test]
    fn text_is_shaped_for_the_place() {
        let any = Field::default();
        let terminal = Profile { join_lines: true, ..PLAIN };
        assert_eq!(shape("1. one\r\n2. two\n", &terminal, &any), "1. one 2. two");
        assert_eq!(shape("ls ", &terminal, &any), "ls ");
        assert_eq!(shape(" more\n", &terminal, &any), " more");
        assert_eq!(shape("\n", &terminal, &any), "");
        assert_eq!(shape("a\r\nb\u{1b}[31m\u{0}", &PLAIN, &any), "a\nb[31m");
        assert_eq!(shape("a\nb", &PLAIN, &Field { multiline: Some(false), ..Field::default() }), "a b");
        let grid = Profile { grid: true, ..PLAIN };
        assert_eq!(shape("=1+1", &grid, &any), "'=1+1");
        assert_eq!(shape("+966 5", &grid, &any), "'+966 5");
        assert_eq!(shape("عشرة", &grid, &any), "عشرة");
        assert_eq!(with_crlf("a\nb"), "a\r\nb");
    }

    #[test]
    fn characters_are_never_split() {
        let batches = presses("ab😀c\n", 3);
        assert_eq!(batches[0], [Press::Unit(97), Press::Unit(98)]);
        assert_eq!(batches[1].len(), 3);
        assert_eq!(batches[2], [Press::LineBreak]);
        assert!(presses("", 3).is_empty());
        assert_eq!((backspaces("سلام"), backspaces("👨‍👩‍👧"), backspaces("a\nb"), backspaces(&"a".repeat(999))), (Some(4), None, None, None));
    }

    #[test]
    fn reading_back() {
        assert!(landed("قلت له \u{201c}اعمل invoice\u{201d}", None, "اعمل \"invoice\""));
        assert!(!landed("something else", None, "hello"));
        assert!(!landed("anything", None, "..."), "nothing to compare");
        assert!(!landed("yes no", Some("yes no"), "no"), "it was there before");
        assert!(landed("yes no no", Some("yes no"), "no"));
        assert!(landed("fresh text", Some("selected"), "fresh text"), "a selection was replaced");
        assert!(landed("نص [ كلمة2]", Some("نص"), " [2 كلمة]"), "painted order");
        assert!(!landed("نص [ كلمة2]", Some("نص [ كلمة2]"), " [2 كلمة]"));
        let (line, longer) = ("الـ invoice  جاهزة1234رقم .\nSee you بكرة إن شاء الله.", "الـ invoice  جاهزة1234رقم .\nSee you  تمام2بكرة إن شاء الله. جملة رقم .");
        assert!(landed(longer, Some(line), " جملة رقم 2 تمام."), "between the old words");
        assert!(!landed(line, Some(line), " جملة رقم 2 تمام.") && !landed(longer, Some(longer), " جملة رقم 2 تمام."));
        assert!(!landed("نص [ كلمة3]", Some("نص"), " [2 كلمة]") && !landed("on", None, "no"));
        assert!(is_before_caret("نص [ كلمة2]", " [2 كلمة]"));
        assert!(is_before_caret("I said Hello, world. ", "Hello, world."));
        assert!(!is_before_caret("I said Hello, world. And", "Hello, world."));
        assert!(is_before_caret("ok 😀", "😀") && !is_before_caret("ok", "😀") && !is_before_caret("ok", ""));
        let long = "كلمة ".repeat(100);
        assert!(is_before_caret(tail(&long, 200), &long));
    }

    #[test]
    fn formats() {
        assert_eq!(keep(13, "", &[]), Keep::Copy(13));
        assert_eq!(keep(1, "", &[13]), Keep::Skip);
        assert_eq!(keep(2, "", &[]), Keep::Copy(8));
        assert_eq!(keep(17, "", &[8]), Keep::Skip);
        assert_eq!(keep(15, "CF_HDROP", &[13]), Keep::Copy(15));
        assert_eq!(keep(14, "", &[]), Keep::Lose);
        assert_eq!(keep(0x210, "", &[]), Keep::Lose);
        assert_eq!(keep(0xC123, "HTML Format", &[]), Keep::Copy(0xC123));
        assert_eq!(keep(0xC124, "DataObject", &[]), Keep::Skip);
        assert_eq!(keep(0xC125, "Embed Source", &[]), Keep::Lose);
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!is_lossy(&names(&["HTML Format", "Rich Text Format"]), &names(&["Embed Source"])), "Word");
        assert!(is_lossy(&names(&["Biff12", "HTML Format"]), &[]), "Excel");
        assert!(is_lossy(&names(&["FileGroupDescriptorW"]), &names(&["FileContents"])), "a mail attachment");
        assert!(!is_lossy(&[], &[]));
    }

    #[test]
    fn a_copied_line_is_not_a_selection() {
        let none: &[String] = &[];
        let code = AppKind::CodeEditor;
        assert!(is_whole_line_copy(code, "let x;\n", none, "{\"isFromEmptySelection\":true}"));
        assert!(!is_whole_line_copy(code, "let x;\n", none, "{\"isFromEmptySelection\":false}"));
        assert!(is_whole_line_copy(code, "let x;\r\n", none, ""));
        assert!(!is_whole_line_copy(code, "x;\ny;\n", none, "") && !is_whole_line_copy(code, "x", none, ""));
        assert!(is_whole_line_copy(code, "x", &["MSDEVLineSelect".into()], ""));
        assert!(!is_whole_line_copy(AppKind::Document, "x\n", none, ""));
    }
}
