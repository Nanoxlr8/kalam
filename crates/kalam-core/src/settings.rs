//! User settings. File: %APPDATA%\Kalam\settings.json (same file as Kalam 1, so nothing is lost on upgrade).
//! API keys are NOT stored here; see `data::secrets`.
use crate::types::Mode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    #[default]
    Egyptian,
    Gulf,
    Levantine,
    Msa,
    Auto,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InsertMethod {
    /// Pick per app: paste where paste is safe, type where it is not.
    #[default]
    Auto,
    Paste,
    Type,
    CopyOnly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PillMode {
    /// Always on screen, tiny when idle.
    #[default]
    Always,
    /// Only while dictating.
    WhileDictating,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub trigger: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Replacement {
    pub from: String,
    pub to: String,
}

/// Per-app override, matched on the exe name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppRule {
    pub exe: String,
    pub mode: Option<Mode>,
    pub method: Option<InsertMethod>,
    /// Free-text style note for Rewrite, for example "short and friendly".
    pub style: String,
    /// Never read the text around the caret in this app.
    pub private: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    // --- dictation
    pub mode: Mode,
    pub dialect: Dialect,
    /// Key name, see `kalam-app/src/input/keys.rs`. Default "f8".
    pub hotkey: String,
    /// Pastes the last dictation again, anywhere. Empty = off.
    pub hotkey_paste_last: String,
    /// Voice-edits the selected text. Empty = off.
    pub hotkey_edit: String,
    /// Stable endpoint id of the microphone; None = Windows default.
    pub mic_id: Option<String>,
    /// Name shown when that microphone is missing.
    pub mic_name: Option<String>,
    /// Keep the microphone open between dictations so the first syllable is never lost.
    pub mic_warm: bool,
    pub max_minutes: u32,
    // --- typing into apps
    pub insert_method: InsertMethod,
    pub smart_spacing: bool,
    /// Read a little text around the caret (stays on this PC) for spacing and capitals.
    pub read_context: bool,
    /// Tell the engine which kind of app this is (name only).
    pub app_context: bool,
    pub app_rules: Vec<AppRule>,
    // --- text
    pub snippets: Vec<Snippet>,
    pub vocabulary: Vec<String>,
    pub replacements: Vec<Replacement>,
    /// "ميتنج" -> "meeting" and friends.
    pub latinize_loanwords: bool,
    // --- engines: ids in the order they are tried; the router skips what has no key or is cooling down
    pub engine_order: Vec<String>,
    pub race_backup: bool,
    // --- history
    pub keep_audio_days: u32,
    pub keep_history: bool,
    // --- look
    pub ui_lang: String,
    pub ui_theme: String,
    pub pill: PillMode,
    /// Saved pill position per monitor layout: [x, y] in physical pixels.
    pub pill_pos: Option<[i32; 2]>,
    /// Where the pill was dragged to, per monitor (stable device id): its place inside the work area, 0.0 ..= 1.0 each way.
    pub pill_places: BTreeMap<String, [f32; 2]>,
    pub sounds: bool,
    pub autostart: bool,
    pub onboarded: bool,
    /// Anything we do not know, kept as it was: v1 keys (limits, prices, learned, model, ...) and future ones.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: 2,
            mode: Mode::Smart,
            dialect: Dialect::Egyptian,
            hotkey: "f8".into(),
            hotkey_paste_last: "shift+f8".into(),
            hotkey_edit: "ctrl+f8".into(),
            mic_id: None,
            mic_name: None,
            mic_warm: false,
            max_minutes: 20,
            insert_method: InsertMethod::Auto,
            smart_spacing: true,
            read_context: true,
            app_context: true,
            app_rules: vec![],
            snippets: vec![],
            vocabulary: ["ZATCA", "VAT", "trial balance", "invoice", "journal entry"].map(String::from).to_vec(),
            replacements: vec![],
            latinize_loanwords: true,
            engine_order: vec![],
            race_backup: true,
            keep_audio_days: 7,
            keep_history: true,
            ui_lang: "en".into(),
            ui_theme: "dark".into(),
            pill: PillMode::Always,
            pill_pos: None,
            pill_places: BTreeMap::new(),
            sounds: true,
            autostart: false,
            onboarded: false,
            extra: Map::new(),
        }
    }
}
