//! User settings. File: %APPDATA%\Kalam\settings.json (same file as Kalam 1, so nothing is lost on upgrade).
//! API keys are NOT stored here; see `data::secrets`.
use crate::data::files::{read, sibling, write_atomic};
use crate::types::Mode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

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
    /// Loudness of those sounds, 0 to 100.
    pub sound_volume: u32,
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
            sound_volume: 50,
            autostart: true,
            onboarded: false,
            extra: Map::new(),
        }
    }
}

/// Where the settings came from, so the app can tell the user when something was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// No file yet: first start.
    Fresh,
    File,
    /// The file was damaged; the copy from the save before was used.
    Backup,
    /// Both were damaged; everything before the damage was kept.
    Salvaged,
    /// Nothing was readable.
    Reset,
}

pub struct Loaded {
    pub settings: Settings,
    pub source: Source,
    /// The file came from Kalam 1.
    pub migrated: bool,
    /// Kalam 1 kept the key here in plain text. Put it into the secret store, then save the settings to erase it.
    pub api_key: Option<String>,
}

/// Kalam 1 stored the key under this name.
const API_KEY: &str = "api_key";
/// Settings of Kalam 1 that the page may still change although they are not fields here.
const PATCHABLE_EXTRAS: [&str; 1] = ["limits"];
const DEFAULT_HOTKEY: &str = "f8";
const THEMES: [&str; 3] = ["dark", "light", "system"];
const LANGUAGES: [&str; 2] = ["en", "ar"];

impl Settings {
    /// Never fails: every field that cannot be read keeps its default, the others are used.
    pub fn load(path: &Path) -> Loaded {
        let (map, source) = read_best(path);
        let mut loaded = Settings::from_map(map);
        loaded.source = source;
        loaded
    }

    /// Reads settings from any JSON object, for example an imported file. `source` is `File`.
    pub fn from_map(mut map: Map<String, Value>) -> Loaded {
        let api_key = take_api_key(&mut map);
        let migrated = !map.is_empty() && map.get("version").and_then(Value::as_u64).unwrap_or(0) < 2;
        if migrated {
            migrate_v1(&mut map, api_key.is_some());
        }
        let mut settings = lenient(map);
        settings.sanitize();
        Loaded { settings, source: Source::File, migrated, api_key }
    }

    /// Atomic; the version before is kept next to it as `.bak`. Neither file ever contains an API key.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut map = to_map(self);
        map.remove(API_KEY);
        let backup = sibling(path, "bak");
        let mut previous = read_object(path).or_else(|| read_object(&backup)).unwrap_or_else(|| map.clone());
        previous.remove(API_KEY);
        // A backup that cannot be written is no reason to lose the change itself.
        let _ = write_atomic(&backup, &pretty(&previous)?);
        write_atomic(path, &pretty(&map)?)
    }

    /// Applies some changed fields from the page. All or nothing; the message names the field that was refused.
    pub fn apply_patch(&mut self, patch: &Value) -> Result<(), String> {
        let patch = patch.as_object().ok_or("the change must be an object")?;
        let known = to_map(&Settings::default());
        let mut map = to_map(self);
        for (name, value) in patch {
            if name == "version" {
                continue;
            }
            let extra = PATCHABLE_EXTRAS.contains(&name.as_str()) || self.extra.contains_key(name);
            if name == API_KEY || !(known.contains_key(name) || extra) {
                return Err(format!("unknown setting \"{name}\""));
            }
            let value = fitting(name, value).ok_or_else(|| format!("wrong value for \"{name}\""))?;
            map.insert(name.clone(), value);
        }
        let mut changed: Settings = serde_json::from_value(Value::Object(map)).map_err(|e| e.to_string())?;
        changed.check_hotkeys()?;
        changed.sanitize();
        *self = changed;
        Ok(())
    }

    /// Told to the user instead of being repaired silently, because they are choosing the key right now.
    fn check_hotkeys(&self) -> Result<(), String> {
        let [main, others @ ..] =
            [&self.hotkey, &self.hotkey_paste_last, &self.hotkey_edit].map(|key| clean_hotkey(key));
        let optional: Vec<_> = others.into_iter().filter(|key| !key.is_empty()).collect();
        if !usable_hotkey(&main) || !optional.iter().all(|key| usable_hotkey(key)) {
            return Err("this key cannot be used".into());
        }
        if optional.contains(&main) || (optional.len() == 2 && optional[0] == optional[1]) {
            return Err("this key is already used for something else".into());
        }
        Ok(())
    }

    /// Brings every value into the range the rest of the app relies on.
    fn sanitize(&mut self) {
        self.version = self.version.max(2);
        self.max_minutes = self.max_minutes.clamp(1, 60);
        self.keep_audio_days = self.keep_audio_days.min(365);
        self.sound_volume = self.sound_volume.min(100);
        self.sanitize_hotkeys();
        self.mic_id = self.mic_id.take().filter(|id| !id.trim().is_empty());
        self.mic_name = self.mic_name.take().filter(|name| !name.trim().is_empty());
        self.pill_pos = self.pill_pos.filter(|pos| pos.iter().all(|v| v.abs() <= 100_000));
        if !LANGUAGES.contains(&self.ui_lang.as_str()) {
            self.ui_lang = "en".into();
        }
        if !THEMES.contains(&self.ui_theme.as_str()) {
            self.ui_theme = "dark".into();
        }
        // Half-filled rows stay: the user may be typing the other half right now.
        for snippet in &mut self.snippets {
            snippet.trigger = snippet.trigger.trim().to_string();
        }
        self.snippets.retain(|s| *s != Snippet::default());
        for replacement in &mut self.replacements {
            replacement.from = replacement.from.trim().to_string();
        }
        self.replacements.retain(|r| *r != Replacement::default());
        for rule in &mut self.app_rules {
            rule.exe = clean_exe(&rule.exe);
        }
        self.app_rules.retain(|r| *r != AppRule::default());
        self.vocabulary = distinct(&self.vocabulary);
        self.engine_order = distinct(&self.engine_order);
    }

    fn sanitize_hotkeys(&mut self) {
        self.hotkey = clean_hotkey(&self.hotkey);
        if !usable_hotkey(&self.hotkey) {
            self.hotkey = DEFAULT_HOTKEY.into();
        }
        let mut taken = vec![self.hotkey.clone()];
        for key in [&mut self.hotkey_paste_last, &mut self.hotkey_edit] {
            *key = clean_hotkey(key);
            if !usable_hotkey(key) || taken.contains(key) {
                key.clear();
            }
            taken.push(key.clone());
        }
    }
}

/// "Ctrl + F8" -> "ctrl+f8"
fn clean_hotkey(raw: &str) -> String {
    let parts = raw.split('+').map(|part| part.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase());
    parts.filter(|part| !part.is_empty()).collect::<Vec<_>>().join("+")
}

/// Right Alt is AltGr on many layouts and makes text boxes lose focus (R22). Windows keeps F12 for debuggers.
fn usable_hotkey(key: &str) -> bool {
    !key.is_empty() && !key.split('+').any(|part| matches!(part, "right alt" | "alt gr" | "altgr" | "f12"))
}

/// "C:\Apps\WhatsApp" -> "whatsapp.exe", the form `Target::exe` has.
fn clean_exe(raw: &str) -> String {
    let name = raw.trim().rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase();
    if name.is_empty() || name.ends_with(".exe") {
        name
    } else {
        format!("{name}.exe")
    }
}

/// Trimmed, without blanks and without repeats (case does not count).
fn distinct(words: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let trimmed = words.iter().map(|word| word.trim()).filter(|word| !word.is_empty());
    trimmed.filter(|word| seen.insert(word.to_lowercase())).map(String::from).collect()
}

fn take_api_key(map: &mut Map<String, Value>) -> Option<String> {
    let key = map.remove(API_KEY)?.as_str()?.trim().to_string();
    (!key.is_empty()).then_some(key)
}

/// Kalam 1 -> 2. Fields with the same name and meaning (mode, dialect, hotkey, pill_pos, sounds, snippets, vocabulary,
/// replacements, app_context, ui_lang, ui_theme) need no work. The rest stays readable in `extra`.
fn migrate_v1(map: &mut Map<String, Value>, had_key: bool) {
    if map.remove("auto_paste") == Some(Value::Bool(false)) {
        map.entry("insert_method").or_insert_with(|| "copy_only".into());
    }
    // The pill is always there now.
    map.remove("overlay_idle");
    if had_key {
        map.entry("onboarded").or_insert(Value::Bool(true));
    }
}

/// Fills in what can be read, field by field.
fn lenient(map: Map<String, Value>) -> Settings {
    let known = to_map(&Settings::default());
    let mut good = Map::new();
    for (name, value) in map {
        let value = if known.contains_key(&name) { readable(&name, value) } else { Some(value) };
        if let Some(value) = value {
            good.insert(name, value);
        }
    }
    serde_json::from_value(Value::Object(good)).unwrap_or_default()
}

/// The value itself, or for a list the entries that make sense. None = nothing usable.
fn readable(name: &str, value: Value) -> Option<Value> {
    if let Some(value) = fitting(name, &value) {
        return Some(value);
    }
    let Value::Array(items) = value else { return None };
    let good = items.iter().filter_map(|item| match fitting(name, &Value::Array(vec![item.clone()]))? {
        Value::Array(one) => one.into_iter().next(),
        _ => None,
    });
    fitting(name, &good.collect())
}

/// The value in a form the field accepts. JavaScript has no integers, so 7.0, 7.4 and -3 can arrive where a count is
/// expected.
fn fitting(name: &str, value: &Value) -> Option<Value> {
    if accepts(name, value) {
        return Some(value.clone());
    }
    let whole = |value: &Value| value.as_f64().map_or(value.clone(), |f| Value::from(f.round() as i64));
    let rounded = match value {
        Value::Number(_) => Value::from(value.as_f64()?.round().clamp(0.0, f64::from(u32::MAX)) as i64),
        Value::Array(items) => items.iter().map(whole).collect(),
        _ => return None,
    };
    accepts(name, &rounded).then_some(rounded)
}

fn accepts(name: &str, value: &Value) -> bool {
    let only: Map<String, Value> = [(name.to_string(), value.clone())].into_iter().collect();
    serde_json::from_value::<Settings>(Value::Object(only)).is_ok()
}

fn read_best(path: &Path) -> (Map<String, Value>, Source) {
    if let Some(map) = read_object(path) {
        return (map, Source::File);
    }
    if let Some(map) = read_object(&sibling(path, "bak")) {
        return (map, Source::Backup);
    }
    match read(path) {
        Ok(damaged) => salvage(&damaged).map_or((Map::new(), Source::Reset), |map| (map, Source::Salvaged)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Map::new(), Source::Fresh),
        Err(_) => (Map::new(), Source::Reset),
    }
}

fn read_object(path: &Path) -> Option<Map<String, Value>> {
    let bytes = read(path).ok()?;
    serde_json::from_slice(without_bom(&bytes)).ok()
}

/// Windows Notepad may add it when the user edits the file by hand.
fn without_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

/// A file that was cut off in the middle: keeps every top-level field that is complete.
fn salvage(bytes: &[u8]) -> Option<Map<String, Value>> {
    let bytes = without_bom(bytes);
    let (mut depth, mut in_string, mut escaped) = (0u32, false, false);
    let mut last_comma = None;
    for (at, &byte) in bytes.iter().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            _ if in_string => {}
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b',' if depth == 1 => last_comma = Some(at),
            _ => {}
        }
    }
    let mut kept = bytes[..last_comma?].to_vec();
    kept.push(b'}');
    serde_json::from_slice(&kept).ok().filter(|map: &Map<String, Value>| !map.is_empty())
}

fn to_map(settings: &Settings) -> Map<String, Value> {
    match serde_json::to_value(settings) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn pretty(map: &Map<String, Value>) -> std::io::Result<Vec<u8>> {
    Ok(serde_json::to_vec_pretty(map)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testing::TempDir;
    use serde_json::json;
    use std::fs;

    fn from(value: Value) -> Loaded {
        Settings::from_map(value.as_object().unwrap().clone())
    }

    /// A real Kalam 1 file, every key of its DEFAULT_SETTINGS changed.
    fn v1_file() -> Value {
        json!({
            "api_key": " AIzaSyOldKeyOldKeyOldKeyOldKeyOldK ",
            "model": "gemini-3.5-flash-lite", "fallback_model": "gemini-3.1-flash-lite", "use_fallback": true,
            "mode": "rewrite", "dialect": "gulf", "hotkey": "right alt", "mic": 3,
            "auto_paste": false, "restore_clipboard": true, "app_context": false, "trim_silence": true,
            "overlay_idle": false, "pill_pos": [812, 990], "sounds": false,
            "snippets": [{"trigger": "ايميلي", "text": "mona.ali@example.com"}, {"trigger": "توقيع", "text": "مع تحياتي،\nمنى\nCompany"}],
            "vocabulary": ["ZATCA", "شركة النور"],
            "replacements": [{"from": "path", "to": "C:\\Users\\me"}],
            "limits": {"gemini-3.5-flash-lite": {"rpd": 1000}}, "prices": {"m": {"audio": 0.3}},
            "learned": {"gemini-3.5-flash-lite": {"rpm": 10}},
            "ui_lang": "ar", "ui_theme": "light"
        })
    }

    #[test]
    fn a_kalam_1_file_moves_over_completely() {
        let loaded = from(v1_file());
        let s = loaded.settings;
        assert!(loaded.migrated);
        assert_eq!(loaded.api_key.as_deref(), Some("AIzaSyOldKeyOldKeyOldKeyOldKeyOldK"));
        assert_eq!((s.version, s.mode, s.dialect), (2, Mode::Rewrite, Dialect::Gulf));
        assert_eq!(s.hotkey, "f8", "Right Alt breaks text boxes (R22)");
        assert_eq!(s.insert_method, InsertMethod::CopyOnly);
        assert_eq!(s.pill, PillMode::Always);
        assert_eq!(s.pill_pos, Some([812, 990]));
        assert!(!s.sounds && !s.app_context && s.onboarded);
        assert_eq!(s.snippets[1].text, "مع تحياتي،\nمنى\nCompany");
        assert_eq!(s.vocabulary, ["ZATCA", "شركة النور"]);
        assert_eq!(s.replacements[0].to, "C:\\Users\\me");
        assert_eq!((s.ui_lang.as_str(), s.ui_theme.as_str()), ("ar", "light"));
        for kept in ["limits", "prices", "learned", "model", "mic"] {
            assert_eq!(s.extra[kept], v1_file()[kept], "{kept}");
        }
        for gone in ["api_key", "auto_paste", "overlay_idle"] {
            assert!(!s.extra.contains_key(gone), "{gone}");
        }
        assert_eq!((s.keep_audio_days, s.max_minutes), (7, 20), "new fields start with their defaults");
    }

    #[test]
    fn a_plain_kalam_1_file_keeps_typing_and_its_hotkey() {
        let s = from(json!({"auto_paste": true, "hotkey": "right ctrl", "api_key": ""}));
        assert_eq!(s.settings.insert_method, InsertMethod::Auto);
        assert_eq!(s.settings.hotkey, "right ctrl");
        assert_eq!(s.api_key, None);
        assert!(!s.settings.onboarded, "nobody finished the setup without a key");
        assert!(s.settings.autostart && Settings::default().autostart);
        assert!(!from(json!({"version": 2, "autostart": false})).settings.autostart, "a choice is kept");
    }

    #[test]
    fn migrating_happens_once() {
        let mut first = from(v1_file()).settings;
        first.apply_patch(&json!({"insert_method": "auto"})).unwrap();
        let again = from(serde_json::to_value(&first).unwrap());
        assert!(!again.migrated);
        assert_eq!(again.settings, first);
    }

    #[test]
    fn the_api_key_leaves_both_files_r46() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        fs::write(&path, v1_file().to_string()).unwrap();
        fs::write(dir.join("settings.json.bak"), v1_file().to_string()).unwrap();
        let mut settings = Settings::load(&path).settings;
        settings.extra.insert("api_key".into(), "AIzaSomewhereElse".into());
        settings.save(&path).unwrap();
        for entry in fs::read_dir(dir.path()).unwrap() {
            let text = fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!text.contains("AIza") && !text.contains("api_key"));
        }
    }

    #[test]
    fn a_damaged_main_file_does_not_bring_the_key_back_from_the_backup() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        fs::write(&path, "{\"mode\": \"exa").unwrap();
        fs::write(dir.join("settings.json.bak"), v1_file().to_string()).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.source, Source::Backup);
        assert!(loaded.api_key.is_some());
        loaded.settings.save(&path).unwrap();
        assert!(!fs::read_to_string(dir.join("settings.json.bak")).unwrap().contains("AIza"));
    }

    #[test]
    fn one_wrong_field_never_costs_the_others() {
        let s = from(json!({
            "version": 2, "mode": "shouting", "dialect": 7, "hotkey": ["f9"], "sounds": "yes", "max_minutes": "ten",
            "vocabulary": ["VAT", 5, null, "فاتورة"], "snippets": [{"trigger": "a", "text": "b"}, "junk", {"trigger": 1}],
            "replacements": {"from": "x"}, "pill_pos": [1, 2, 3], "app_rules": null, "keep_audio_days": 14.0,
            "ui_lang": "ar", "mic_id": "{0.0.1}.x", "extra": {"nested": true}
        }))
        .settings;
        let d = Settings::default();
        assert_eq!((s.mode, s.dialect, s.hotkey, s.sounds), (d.mode, d.dialect, d.hotkey, d.sounds));
        assert_eq!((s.max_minutes, s.pill_pos, s.replacements), (d.max_minutes, None, vec![]));
        assert_eq!(s.vocabulary, ["VAT", "فاتورة"]);
        assert_eq!(s.snippets, [Snippet { trigger: "a".into(), text: "b".into() }]);
        assert_eq!((s.keep_audio_days, s.ui_lang.as_str()), (14, "ar"));
        assert_eq!(s.mic_id.as_deref(), Some("{0.0.1}.x"));
        assert_eq!(s.extra["extra"], json!({"nested": true}));
    }

    #[test]
    fn every_field_survives_save_and_load() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        let mut s = from(v1_file()).settings;
        s.mic_id = Some("{0.0.1.00000000}.{abc}".into());
        s.mic_name = Some("سماعة AirPods 🎧".into());
        s.app_rules = vec![AppRule { exe: "excel.exe".into(), mode: Some(Mode::Exact), ..AppRule::default() }];
        s.extra.insert("from_the_future".into(), json!({"a": [1.5, null]}));
        s.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!((loaded.source, loaded.migrated, loaded.api_key), (Source::File, false, None));
        assert_eq!(loaded.settings, s);
    }

    #[test]
    fn a_newer_version_is_not_downgraded() {
        let s = from(json!({"version": 9, "new_thing": 1})).settings;
        assert_eq!((s.version, &s.extra["new_thing"]), (9, &json!(1)));
    }

    #[test]
    fn a_truncated_file_falls_back_to_the_backup() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        let mut s = Settings { ui_lang: "ar".into(), ..Settings::default() };
        s.save(&path).unwrap();
        assert!(dir.join("settings.json.bak").exists(), "the first save already leaves a copy");
        s.sounds = false;
        s.save(&path).unwrap();
        let full = fs::read(&path).unwrap();
        for cut in [0, 1, full.len() / 2, full.len() - 1] {
            fs::write(&path, &full[..cut]).unwrap();
            let loaded = Settings::load(&path);
            assert_eq!((loaded.source, loaded.settings.ui_lang.as_str()), (Source::Backup, "ar"), "cut at {cut}");
        }
        fs::write(&path, vec![0u8; 4096]).unwrap();
        assert_eq!(Settings::load(&path).source, Source::Backup);
        // Saving on top of a damaged file must not replace the good backup with rubbish.
        s.save(&path).unwrap();
        fs::write(&path, "").unwrap();
        assert_eq!(Settings::load(&path).settings.ui_lang, "ar");
    }

    #[test]
    fn a_truncated_kalam_1_file_without_backup_is_salvaged() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        let text = v1_file().to_string();
        let cut = text.find("\"ui_theme\"").unwrap() + 4;
        fs::write(&path, &text.as_bytes()[..cut]).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!((loaded.source, loaded.migrated), (Source::Salvaged, true));
        assert!(loaded.api_key.is_some());
        assert_eq!(loaded.settings.snippets.len(), 2);
        assert_eq!(loaded.settings.ui_lang, "ar");
        // Any other cut: no panic, and whatever comes back is usable.
        for cut in 0..text.len() {
            fs::write(&path, &text.as_bytes()[..cut]).unwrap();
            assert!(!Settings::load(&path).settings.hotkey.is_empty());
        }
    }

    #[test]
    fn missing_and_hopeless_files_give_defaults() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        let loaded = Settings::load(&path);
        assert_eq!((loaded.source, loaded.settings), (Source::Fresh, Settings::default()));
        for junk in ["", "null", "[]", "42", "\u{feff}", "<html>", "{,}"] {
            fs::write(&path, junk).unwrap();
            let loaded = Settings::load(&path);
            assert_eq!((loaded.source, loaded.settings), (Source::Reset, Settings::default()), "{junk:?}");
        }
    }

    #[test]
    fn a_byte_order_mark_from_notepad_is_fine() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        fs::write(&path, "\u{feff}{\"version\": 2, \"ui_lang\": \"ar\"}").unwrap();
        assert_eq!(Settings::load(&path).settings.ui_lang, "ar");
    }

    #[test]
    fn values_are_brought_into_range() {
        let s = from(json!({
            "version": 2, "max_minutes": 0, "keep_audio_days": 99_999, "pill_pos": [5, 2_000_000], "mic_id": " ",
            "ui_lang": "fr", "ui_theme": "pink", "engine_order": ["groq", "groq", " ", "local"],
            "vocabulary": [" VAT ", "vat", "", "الـ VAT"],
            "app_rules": [{"exe": "C:\\Program Files\\WhatsApp"}, {"exe": "EXCEL.EXE"}, {}],
            "snippets": [{"trigger": "", "text": "half done"}, {"trigger": " x ", "text": " keep my spaces\n"}, {}]
        }))
        .settings;
        assert_eq!((s.max_minutes, s.keep_audio_days, s.pill_pos, s.mic_id), (1, 365, None, None));
        assert_eq!((s.ui_lang.as_str(), s.ui_theme.as_str()), ("en", "dark"));
        assert_eq!(s.engine_order, ["groq", "local"]);
        assert_eq!(s.vocabulary, ["VAT", "الـ VAT"]);
        assert_eq!(s.app_rules.iter().map(|r| r.exe.as_str()).collect::<Vec<_>>(), ["whatsapp.exe", "excel.exe"]);
        assert_eq!(s.snippets.len(), 2);
        assert_eq!(s.snippets[1], Snippet { trigger: "x".into(), text: " keep my spaces\n".into() });
    }

    #[test]
    fn hotkeys_are_tidied_and_never_clash_r22() {
        for (main, paste, edit, expected) in [
            ("F9", "Shift + F9", "", ["f9", "shift+f9", ""]),
            ("", "shift+f8", "ctrl+f8", ["f8", "shift+f8", "ctrl+f8"]),
            ("f9", "f9", "f9", ["f9", "", ""]),
            ("alt gr", "right alt+v", "Scroll  Lock", ["f8", "", "scroll lock"]),
            ("f7", "f8", "f8", ["f7", "f8", ""]),
            ("right alt", "f8", "", ["f8", "", ""]),
        ] {
            let s = from(json!({"version": 2, "hotkey": main, "hotkey_paste_last": paste, "hotkey_edit": edit})).settings;
            assert_eq!([s.hotkey, s.hotkey_paste_last, s.hotkey_edit], expected, "{main} {paste} {edit}");
        }
    }

    #[test]
    fn patches_change_only_what_they_name() {
        let mut s = from(v1_file()).settings;
        let before = s.clone();
        s.apply_patch(&json!({"mode": "exact", "keep_audio_days": 7.4, "max_minutes": -5, "mic_id": null})).unwrap();
        let expected = Settings { mode: Mode::Exact, keep_audio_days: 7, max_minutes: 1, ..before };
        assert_eq!(s, expected);
        s.apply_patch(&json!({})).unwrap();
        s.apply_patch(&json!({"version": 1})).unwrap();
        assert_eq!(s, expected);
        s.apply_patch(&json!({"limits": {"m": {"rpd": 5}}, "prices": {"m": {"audio": 0.3}}})).unwrap();
        assert_eq!((&s.extra["limits"], &s.extra["prices"]), (&json!({"m": {"rpd": 5}}), &json!({"m": {"audio": 0.3}})));
    }

    #[test]
    fn bad_patches_change_nothing_and_say_why() {
        let mut s = Settings::default();
        for (patch, reason) in [
            (json!([]), "object"),
            (json!("mode"), "object"),
            (json!({"sounds": false, "mode": "loud"}), "mode"),
            (json!({"sounds": false, "nonsense": 1}), "nonsense"),
            (json!({"api_key": "AIza"}), "api_key"),
            (json!({"vocabulary": "VAT"}), "vocabulary"),
            (json!({"vocabulary": ["VAT", 3]}), "vocabulary"),
            (json!({"sounds": null}), "sounds"),
            (json!({"hotkey": ""}), "cannot be used"),
            (json!({"hotkey": "Right Alt"}), "cannot be used"),
            (json!({"hotkey_edit": "altgr+e"}), "cannot be used"),
            (json!({"hotkey": "shift + F8"}), "already used"),
            (json!({"hotkey_edit": "shift+f8"}), "already used"),
        ] {
            let error = s.apply_patch(&patch).unwrap_err();
            assert!(error.contains(reason), "{patch}: {error}");
            assert!(!error.contains("AIza"));
            assert_eq!(s, Settings::default(), "{patch}");
        }
    }

    #[test]
    fn a_huge_dictionary_loads_quickly() {
        let words: Vec<String> = (0..20_000).map(|i| format!("كلمة {i}")).collect();
        let start = std::time::Instant::now();
        let s = from(json!({"version": 2, "vocabulary": words})).settings;
        assert_eq!(s.vocabulary.len(), 20_000);
        assert!(start.elapsed().as_secs() < 2);
    }
}
