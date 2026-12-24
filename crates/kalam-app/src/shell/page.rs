//! The page's commands, as in docs/BRIDGE.md. Whatever needs the disk is answered from the data thread, so a long
//! history can never slow down a dictation.
use super::{App, Event};
use crate::os::{self, clock};
use crate::window::MainWindow;
use base64::prelude::{Engine as _, BASE64_STANDARD};
use kalam_core::data::{self, ListQuery, Period, Store};
use kalam_core::orchestrator::{HotkeyId, Input, PillButton};
use kalam_core::settings::Settings;
use kalam_core::text::corrections;
use kalam_core::JobId;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

/// Number the page gave to its question.
pub type CallId = u64;
type Answer = Result<Value, String>;

#[derive(Deserialize)]
struct Call {
    id: CallId,
    cmd: String,
    #[serde(default)]
    args: Value,
}

/// The way back to the page. Works from any thread; without a window it does nothing.
#[derive(Clone)]
pub struct Page(pub Arc<MainWindow>);

impl Page {
    pub fn reply(&self, id: CallId, answer: Answer) {
        let message = match answer {
            Ok(data) => json!({ "id": id, "ok": true, "data": data }),
            Err(error) => json!({ "id": id, "ok": false, "error": error }),
        };
        self.0.post(message.to_string());
    }

    pub fn event(&self, name: &str, data: impl Serialize) {
        if self.0.is_open() {
            self.0.post(json!({ "event": name, "data": data }).to_string());
        }
    }
}

impl App {
    pub(super) fn on_page(&mut self, message: &str) {
        let Ok(Call { id, cmd, args }) = serde_json::from_str::<Call>(message) else { return };
        // None: the answer comes later, from another thread.
        if let Some(answer) = self.answer(id, &cmd, args).unwrap_or_else(|error| Some(Err(error))) {
            self.page.reply(id, answer);
        }
    }

    fn answer(&mut self, id: CallId, cmd: &str, args: Value) -> Result<Option<Answer>, String> {
        match cmd {
            "init" => self.init(id),
            "settings.set" => self.change_settings(arg(&args, "patch")?, Some(id)),

            "key.save" => self.save_key(id, arg(&args, "engine")?, arg::<String>(&args, "key")?),
            "key.remove" => self.save_key(id, arg(&args, "engine")?, String::new()),
            "key.test" => self.test_key(arg(&args, "engine")?, arg::<Option<String>>(&args, "key")?),

            "hotkey.capture" => self.capture_key(id),
            "hotkey.check" => return self.check_key(&arg::<String>(&args, "name")?, arg(&args, "field")?).map(|a| Some(Ok(a))),
            "dictation.toggle" => self.feed(Input::PillClicked(PillButton::Main)),
            "dictation.cancel" => self.feed(Input::PillClicked(PillButton::Cancel)),

            "history.list" => {
                let query: ListQuery = serde_json::from_value(args).map_err(|e| e.to_string())?;
                self.ask_disk(id, move |store| to_json(store.list(&query)?));
            }
            "history.copy" => self.copy_row(id, arg(&args, "id")?, arg(&args, "literal")?),
            "history.delete" => {
                let row: JobId = arg(&args, "id")?;
                self.ask_disk(id, move |store| store.delete(row).map(|()| Value::Null));
            }
            "history.clear" => self.ask_disk(id, |store| store.clear().map(|()| Value::Null)),
            "history.retry" => self.retry_row(id, arg(&args, "id")?),
            "history.audio" => {
                let row: JobId = arg(&args, "id")?;
                self.ask_disk(id, move |store| {
                    let sound = BASE64_STANDARD.encode(store.audio.ogg_bytes(row)?);
                    Ok(json!({ "mime": "audio/ogg", "base64": sound }))
                });
            }
            "history.correct" => {
                let (row, text): (JobId, String) = (arg(&args, "id")?, arg(&args, "text")?);
                self.ask_disk(id, move |store| {
                    let old = store.row(row)?.and_then(|row| row.text).ok_or(data::Error::NotFound)?;
                    store.history.correct(row, &text)?;
                    Ok(json!({ "suggestions": corrections::suggest(&old, &text) }))
                });
            }

            "stats.home" => self.ask_disk(id, |store| to_json(store.stats_home(clock::now(), &clock::utc_offset)?)),
            "stats.usage" => {
                let period: Period = arg(&args, "period")?;
                self.ask_disk(id, move |store| to_json(store.stats_usage(period, clock::now(), &clock::utc_offset)?));
            }

            "copy" => self.copy(arg(&args, "text")?),
            "open" => self.open(&arg::<String>(&args, "what")?)?,
            "local.download" => self.engine.download_local_model(),
            "local.remove" => self.engine.remove_local_model(),
            "mic.test" => self.test_mic(arg(&args, "on")?, arg(&args, "id")?),
            "data.export" => self.export(id),
            "data.import" => self.import(id),
            _ => return Err(format!("unknown command {cmd}")),
        }
        let later = matches!(
            cmd,
            "init" | "settings.set" | "key.save" | "key.remove" | "hotkey.capture" | "data.export" | "data.import"
        ) || cmd.starts_with("history.")
            || cmd.starts_with("stats.");
        Ok((!later).then_some(Ok(Value::Null)))
    }

    /// Runs on the data thread and answers from there.
    fn ask_disk(&self, id: CallId, job: impl FnOnce(&mut Store) -> data::Result<Value> + Send + 'static) {
        let page = self.page.clone();
        self.disk.run(move |store| page.reply(id, job(store).map_err(|e| e.to_string())));
    }

    fn init(&mut self, id: CallId) {
        let known = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "mics": self.mics,
            "engines": self.engines,
            "local_model": self.local_model,
            "state": { "phase": self.phase, "id": null },
            "data_dir": self.folders.data.display().to_string(),
            "autostart_blocked": os::autostart::blocked(),
        });
        let goto = self.goto.take();
        let page = self.page.clone();
        self.disk.run(move |store| {
            let mut answer = known;
            answer["settings"] = json!(store.settings);
            answer["keys"] = json!(store.secrets.states());
            answer["limits"] = json!(store.limits(clock::now()).unwrap_or_default());
            page.reply(id, Ok(answer));
            if let Some(name) = goto {
                page.event("goto", json!({ "page": name }));
            }
        });
    }

    /// Everything that depends on settings hears about the change through `Event::Settings`, also when the disk is full:
    /// it is then in force until Kalam closes.
    pub(super) fn change_settings(&self, patch: Value, reply_to: Option<CallId>) {
        let (page, queue) = (self.page.clone(), self.queue.clone());
        self.disk.run(move |store| {
            let answer = store.patch_settings(&patch).map(|settings| json!(settings)).map_err(|error| error.to_string());
            queue.send(Event::Settings(Box::new(store.settings.clone())));
            match reply_to {
                Some(id) => page.reply(id, answer),
                // From the pill or the tray: the page has not seen it yet.
                None => page.event("settings", json!(store.settings)),
            }
        });
    }

    fn save_key(&self, id: CallId, provider: String, key: String) {
        let queue = self.queue.clone();
        self.ask_disk(id, move |store| {
            let saved = match key.trim() {
                "" => store.secrets.remove(&provider),
                key => store.secrets.save(&provider, key),
            };
            // A key that could not be written down still works until Kalam closes.
            queue.send(Event::Keys(super::keys_of(store)));
            saved?;
            Ok(json!(store.secrets.states()))
        });
    }

    fn test_key(&self, provider: String, key: Option<String>) {
        let engine = self.engine.clone();
        self.disk.run(move |store| {
            let key = key.filter(|key| !key.trim().is_empty());
            let key = key.or_else(|| store.secrets.get(&provider).map(String::from)).unwrap_or_default();
            engine.test_key(&provider, key.trim());
        });
    }

    fn copy_row(&self, id: CallId, row: JobId, literal: bool) {
        let queue = self.queue.clone();
        self.ask_disk(id, move |store| {
            let row = store.row(row)?.ok_or(data::Error::NotFound)?;
            let text = if literal { row.literal.or(row.text) } else { row.text };
            queue.send(Event::Copy(text.ok_or(data::Error::NotFound)?));
            Ok(Value::Null)
        });
    }

    fn retry_row(&self, id: CallId, row: JobId) {
        let queue = self.queue.clone();
        self.ask_disk(id, move |store| {
            let row = store.row(row)?.ok_or(data::Error::NotFound)?;
            queue.send(Event::Feed(Input::RetryRow { id: row.id, kind: row.kind }));
            Ok(Value::Null)
        });
    }

    fn open(&self, what: &str) -> Result<(), String> {
        match what {
            "data_dir" => os::open_folder(&self.folders.data),
            "logs" => os::open_folder(&self.folders.logs()),
            "gemini_key" => os::open("https://aistudio.google.com/apikey"),
            "elevenlabs_key" => os::open("https://elevenlabs.io/app/settings/api-keys"),
            "groq_key" => os::open("https://console.groq.com/keys"),
            "mic_privacy" => os::open("ms-settings:privacy-microphone"),
            "webview" => os::open(super::WEBVIEW_DOWNLOAD),
            _ => return Err(format!("cannot open {what}")),
        }
        Ok(())
    }

    /// Settings, dictionary and snippets. Keys never leave this PC.
    fn export(&self, id: CallId) {
        let (page, disk, owner) = (self.page.clone(), self.disk.clone(), self.page.0.handle());
        std::thread::spawn(move || {
            let Some(path) = os::dialogs::save_as(owner, "Kalam.json") else {
                return page.reply(id, Ok(json!({ "saved": false })));
            };
            disk.run(move |store| {
                let saved = store.settings.save(&path);
                // The writer keeps a copy of the file it replaces; next to an export that is only litter.
                let _ = std::fs::remove_file(path.with_extension("json.bak"));
                page.reply(id, saved.map(|()| json!({ "saved": true })).map_err(|e| e.to_string()));
            });
        });
    }

    fn import(&self, id: CallId) {
        let (page, disk, queue, owner) = (self.page.clone(), self.disk.clone(), self.queue.clone(), self.page.0.handle());
        std::thread::spawn(move || {
            let Some(path) = os::dialogs::open(owner) else { return page.reply(id, Ok(Value::Null)) };
            let read = std::fs::read(&path).map_err(|e| e.to_string());
            let file = read.and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()));
            disk.run(move |store| {
                let answer = file.and_then(|map| {
                    let loaded = Settings::from_map(map);
                    // What belongs to this PC stays.
                    let own = &store.settings;
                    let settings = Settings {
                        mic_id: own.mic_id.clone(),
                        mic_name: own.mic_name.clone(),
                        pill_pos: own.pill_pos,
                        pill_places: own.pill_places.clone(),
                        autostart: own.autostart,
                        onboarded: own.onboarded,
                        ..loaded.settings
                    };
                    let old = std::mem::replace(&mut store.settings, settings);
                    if let Err(error) = store.save_settings() {
                        store.settings = old;
                        return Err(error.to_string());
                    }
                    queue.send(Event::Settings(Box::new(store.settings.clone())));
                    Ok(json!(store.settings))
                });
                page.reply(id, answer);
            });
        });
    }

    fn check_key(&self, name: &str, field: Hotkey) -> Answer {
        let problem = self.input.check(name, field.id());
        Ok(json!({ "ok": problem.is_none(), "problem": problem }))
    }
}

/// The three key settings, by their names in the settings file.
#[derive(Clone, Copy, Deserialize)]
enum Hotkey {
    #[serde(rename = "hotkey")]
    Dictate,
    #[serde(rename = "hotkey_paste_last")]
    PasteLast,
    #[serde(rename = "hotkey_edit")]
    Edit,
}

impl Hotkey {
    fn id(self) -> HotkeyId {
        match self {
            Hotkey::Dictate => HotkeyId::Dictate,
            Hotkey::PasteLast => HotkeyId::PasteLast,
            Hotkey::Edit => HotkeyId::EditSelection,
        }
    }
}

/// One argument of a call. A missing one counts as null, so optional ones may be left out.
fn arg<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    let value = args.get(name).cloned().unwrap_or(Value::Null);
    serde_json::from_value(value).map_err(|error| format!("{name}: {error}"))
}

fn to_json(value: impl Serialize) -> data::Result<Value> {
    serde_json::to_value(value).map_err(|error| data::Error::Invalid(error.to_string()))
}
