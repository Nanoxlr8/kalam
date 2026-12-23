//! What happened, told to the orchestrator and to the page.
use super::*;
use kalam_core::data::models::Limits;
use kalam_core::orchestrator::HotkeyId;
use serde_json::{json, Value};

const LEVEL_EVERY: Duration = Duration::from_millis(50);

impl App {
    pub(super) fn on_event(&mut self, event: Event) {
        match event {
            Event::Key(event) => self.on_key(event),
            Event::Capture(event) => self.on_capture(event),
            Event::Context(ready) => {
                self.pill.set_caret(ready.field.caret);
                self.feed(Input::ContextReady { id: ready.id, target: ready.target, field: ready.field });
            }
            Event::Engine(event) => self.on_engine(event),
            Event::Inserted(done) => self.feed(Input::Inserted { id: done.id, outcome: done.outcome, ms: done.ms }),
            Event::Pill(button) => self.feed(Input::PillClicked(button)),
            Event::PillMoved(moved) => {
                self.change_settings(json!({ "pill_pos": moved.pos, "pill_places": moved.places }), None);
            }
            Event::Tray(command) => self.on_tray(command),
            Event::Window(event) => self.on_window(event),
            Event::Feed(input) => self.feed(input),
            Event::Settings(settings) => self.on_settings(*settings),
            Event::Keys(keys) => self.on_keys(keys),
            Event::Row(row) => self.page.event("row", row),
            Event::Copy(text) => self.insert.copy(text),
        }
    }

    fn on_key(&mut self, event: InputEvent) {
        match event {
            InputEvent::Down(key, at) => self.feed_at(self.moment(at), Input::HotkeyDown(key)),
            InputEvent::Up(key, at) => self.feed_at(self.moment(at), Input::HotkeyUp(key)),
            InputEvent::TapOnly(key) => log!("hotkey {key:?}: the app in front runs as administrator, so this counts as a tap"),
            InputEvent::TakeBack(key) => self.feed(Input::HotkeyTakenBack(key)),
            InputEvent::Esc => self.feed(Input::Esc),
            InputEvent::Locked | InputEvent::Suspend => self.feed(Input::Interrupted),
            InputEvent::Unlocked => {}
            InputEvent::Resume => {
                self.engine.refresh_connections();
                self.capture.refresh();
            }
            InputEvent::Captured(name) => {
                if let Some(id) = self.capturing_key.take() {
                    self.page.reply(id, Ok(json!({ "name": name })));
                }
            }
            InputEvent::Unavailable(key, problem) => {
                log!("hotkey {key:?} is not available: {problem:?}");
                // Without its main key Kalam looks broken, so say it where it can be changed.
                if key == HotkeyId::Dictate {
                    self.show_window("settings");
                }
            }
        }
    }

    fn moment(&self, at: Instant) -> Now {
        at.saturating_duration_since(self.started)
    }

    fn on_capture(&mut self, event: CaptureEvent) {
        match event {
            CaptureEvent::Started { id, mic } => self.feed(Input::CaptureStarted { id, mic }),
            // Taken care of on the capture thread.
            CaptureEvent::Frame { .. } => {}
            CaptureEvent::Level { id, level, voiced } => {
                self.pill.set_level(level, voiced);
                if self.window_visible && self.last_level.elapsed() >= LEVEL_EVERY {
                    self.last_level = Instant::now();
                    self.page.event("level", json!({ "v": level }));
                }
                self.feed(Input::Level { id, level, voiced });
            }
            CaptureEvent::Ended { id, voiced_secs, total_secs, peak } => {
                self.disk.run(move |store| {
                    if let Err(error) = store.audio.finish(id) {
                        log!("recording {id}: {error}");
                    }
                });
                self.feed(Input::CaptureEnded { id, voiced_secs, total_secs, peak });
            }
            CaptureEvent::Failed { id, reason } => {
                log!("microphone: {reason:?}");
                self.feed(Input::CaptureFailed { id, reason });
            }
            CaptureEvent::Lost { id } => {
                log!("microphone lost during {id}");
                self.feed(Input::Interrupted);
            }
            CaptureEvent::Devices(mics) => {
                self.mics = mics;
                self.page.event("mics", &self.mics);
                self.refresh_tray();
            }
            CaptureEvent::TestLevel(level) => self.page.event("mic_level", json!({ "v": level })),
        }
    }

    fn on_engine(&mut self, event: EngineEvent) {
        match event {
            EngineEvent::Interim { id, text } => {
                if self.window_visible {
                    self.page.event("interim", json!({ "id": id, "text": text }));
                }
                self.feed(Input::Interim { id, text });
            }
            EngineEvent::Status { id, backup } => self.feed(Input::EngineStatus { id, backup }),
            EngineEvent::Final { id, result } => {
                log!("{id}: {} {} {:.0} ms", result.route.engine, result.route.model, result.final_ms);
                self.voiced.remove(&id);
                self.feed(Input::Transcribed { id, result });
            }
            EngineEvent::Failed { id, reason } => {
                log!("{id}: failed {reason:?}");
                self.feed(Input::TranscribeFailed { id, reason });
            }
            EngineEvent::Health(engines) => {
                self.engines = engines;
                self.page.event("engines", &self.engines);
            }
            EngineEvent::KeyTest { engine, ok, message, ms } => {
                self.page.event("key_test", json!({ "engine": engine, "ok": ok, "message": message, "ms": ms }));
            }
            EngineEvent::QuotaLearned { model, rpm, rpd, tpm } => {
                self.disk.run(move |store| {
                    let _ = store.history.learn_limits(&model, Limits { rpm, rpd, tpm });
                });
                self.send_limits();
            }
            EngineEvent::LocalModel(state) => {
                self.local_model = state;
                self.page.event("local_model", &self.local_model);
                self.tell_whether_a_key_is_missing();
            }
            EngineEvent::NetworkBack => self.feed(Input::NetworkBack),
            EngineEvent::Attempt { id, engine, model, audio_secs, end } => {
                let page = self.page.clone();
                self.disk.run(move |store| {
                    let now = clock::now();
                    let saved = match &end {
                        None => store.history.attempt_sent(now, id, &engine, &model, audio_secs),
                        Some(end) => store.history.attempt_ended(now, id, &engine, &model, audio_secs, end),
                    };
                    if let Err(error) = saved {
                        log!("attempt not saved: {error}");
                    }
                    if page.0.is_open() {
                        page.event("limits", store.limits(clock::now()).unwrap_or_default());
                    }
                });
            }
        }
    }

    fn send_limits(&self) {
        let page = self.page.clone();
        self.disk.run(move |store| page.event("limits", store.limits(clock::now()).unwrap_or_default()));
    }

    fn on_tray(&mut self, command: TrayCommand) {
        match command {
            TrayCommand::Toggle => self.feed(Input::PillClicked(PillButton::Main)),
            TrayCommand::SetMode(mode) => self.change_settings(json!({ "mode": mode }), None),
            TrayCommand::SetMic(id) => {
                let name = self.mics.iter().find(|mic| Some(&mic.id) == id.as_ref()).map(|mic| mic.name.clone());
                self.change_settings(json!({ "mic_id": id, "mic_name": name }), None);
            }
            TrayCommand::PasteLast => {
                self.feed(Input::HotkeyDown(HotkeyId::PasteLast));
                self.feed(Input::HotkeyUp(HotkeyId::PasteLast));
            }
            TrayCommand::Open(page) => self.show_window(page),
            TrayCommand::Pause(on) => {
                self.paused = on;
                self.input.pause(on);
                self.refresh_tray();
            }
            TrayCommand::Autostart(on) => self.change_settings(json!({ "autostart": on }), None),
            TrayCommand::ResetPill => {
                self.pill.reset_position();
                self.change_settings(json!({ "pill_pos": null, "pill_places": {} }), None);
            }
            TrayCommand::Quit => self.quit(),
        }
    }

    fn on_window(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::Message(message) => self.on_page(&message),
            WindowEvent::Visible(visible) => self.window_visible = visible,
            WindowEvent::Closed(place) => {
                self.window_visible = false;
                self.input.stop_capture();
                self.capture.test(false, None);
                self.disk.run(move |store| {
                    store.settings.extra.insert(WINDOW_PLACE.into(), json!(place));
                    let _ = store.save_settings();
                });
                self.brain.settings.extra.insert(WINDOW_PLACE.into(), json!(place));
            }
            WindowEvent::Failed(message) => {
                self.page.0.close();
                offer_web_view(message, self.settings().ui_lang == "ar");
            }
        }
    }

    fn on_settings(&mut self, settings: Settings) {
        self.feed(Input::SettingsChanged(Box::new(settings)));
        let settings = self.settings();
        self.input.set_hotkeys(Hotkeys::from(settings));
        self.capture.set_mic(MicChoice::from(settings));
        self.engine.configure(engine_config(settings, &self.keys, &self.folders));
        let on = settings.autostart;
        std::thread::spawn(move || {
            if let Err(error) = os::autostart::set(on) {
                log!("start with Windows: {error}");
            }
            keepalive::set(on);
        });
        self.refresh_look();
    }

    fn on_keys(&mut self, keys: Keys) {
        self.keys = keys;
        self.engine.configure(engine_config(self.settings(), &self.keys, &self.folders));
        self.tell_whether_a_key_is_missing();
    }

    fn tell_whether_a_key_is_missing(&mut self) {
        let any = ["gemini", "elevenlabs", "groq"].iter().any(|provider| self.keys.get(provider).is_some());
        let offline = matches!(self.local_model, LocalModelState::Ready);
        self.feed(Input::KeyMissing(!any && !offline));
    }

    pub(super) fn capture_key(&mut self, id: CallId) {
        self.capturing_key = Some(id);
        self.input.capture_next();
    }

    pub(super) fn copy(&self, text: String) {
        self.insert.copy(text);
    }

    pub(super) fn test_mic(&self, on: bool, id: Option<String>) {
        self.capture.test(on, id);
    }
}

/// The window needs WebView2, which Windows 11 always has and Windows 10 nearly always. Dictation works without it.
fn offer_web_view(problem: String, arabic: bool) {
    std::thread::spawn(move || {
        let text = if arabic {
            "نافذة كلام محتاجة مكوّن WebView2 من مايكروسوفت، ومش شغّال على الجهاز ده.\n\nالإملاء نفسه شغّال عادي. تفتح صفحة التحميل؟"
        } else {
            "Kalam's window needs Microsoft's WebView2, which does not work on this PC.\n\nDictation itself keeps working. Open the download page?"
        };
        let text = windows::core::HSTRING::from(format!("{text}\n\n({problem})"));
        // SAFETY: a message box without owner, on a thread of its own.
        let answer = unsafe { MessageBoxW(None, &text, w!("Kalam"), MB_YESNO | MB_ICONINFORMATION | MB_SETFOREGROUND) };
        if answer == IDYES {
            os::open(WEBVIEW_DOWNLOAD);
        }
    });
}
