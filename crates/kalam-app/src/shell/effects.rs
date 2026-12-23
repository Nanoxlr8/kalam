//! What the orchestrator wants, handed to the worker that does it.
use super::*;
use crate::context::ReadOptions;
use crate::insert::{InsertRequest, ReplaceRequest};
use kalam_core::orchestrator::{Effect, PillModel, SaveRow};
use kalam_core::text::build_prompt;
use kalam_core::{FailReason, JobId, JobKind, Target};
use kalam_engine::JobSpec;

/// Speech is rarely shorter than half of a recording; used only when the real figure is not known any more.
const LIKELY_SPEECH: f32 = 0.7;

impl App {
    pub(super) fn carry_out(&mut self, effect: Effect) {
        match effect {
            Effect::StartCapture { id } => {
                self.disk.run(move |store| {
                    if let Err(error) = store.audio.start(id) {
                        log!("recording {id}: {error}");
                    }
                });
                self.capture.start(id);
            }
            Effect::StopCapture { id, tail } => self.capture.stop(id, tail),
            Effect::AbortCapture { id } => self.capture.abort(id),
            Effect::Discard { id } => {
                self.voiced.remove(&id);
                self.disk.run(move |store| {
                    if let Err(error) = store.delete(id) {
                        log!("recording {id} not removed: {error}");
                    }
                });
            }
            Effect::ReadContext { id, selection } => self.context.read(id, self.read_options(selection)),
            Effect::PrepareInsert { id } => self.insert.prepare(id),

            Effect::EngineBegin { id, kind, source_text, target } => {
                self.engine.begin(self.job(id, kind, source_text, target.as_ref()));
            }
            Effect::EngineContext { id, kind, target } => {
                self.engine.update(self.job(id, kind, None, target.as_ref()));
            }
            Effect::EngineFinish { id, voiced_secs } => {
                self.voiced.insert(id, voiced_secs);
                self.engine.finish(id, voiced_secs);
            }
            Effect::EngineCancel { id } => self.engine.cancel(id),
            Effect::EngineRetry { id, kind, source_text, target } => {
                self.transcribe_again(self.job(id, kind, source_text, target.as_ref()));
            }

            Effect::Insert { id, text, target, field, method, replace_selection: _ } => {
                let at_current_focus = target.hwnd == 0;
                self.insert.insert(InsertRequest { id, text, target, field, method, at_current_focus });
            }
            Effect::Replace { id, old, text, target, field, method } => {
                self.insert.replace(ReplaceRequest { id, old, text, target, field, method });
            }
            Effect::CancelInsert { id } => self.insert.cancel(id),
            Effect::CopyToClipboard { text } => self.insert.copy(text),

            Effect::Save(row) => self.save_row(*row),
            Effect::Pill(model) => self.show_pill(&model),
            Effect::Sound(sound) => self.capture.play(sound),
            Effect::GrabEsc(on) => self.input.grab_esc(on),
            Effect::Ticking(on) => self.tick(on),
            Effect::OpenWindow { page } => self.show_window(&page),
            Effect::SaveSettings(patch) => self.change_settings(patch, None),
        }
    }

    fn job(&self, id: JobId, kind: JobKind, source_text: Option<String>, target: Option<&Target>) -> JobSpec {
        JobSpec { id, kind, source_text, prompt: build_prompt(kind, self.settings(), target) }
    }

    fn read_options(&self, selection: bool) -> ReadOptions {
        let settings = self.settings();
        let private = settings.app_rules.iter().filter(|rule| rule.private).map(|rule| rule.exe.clone()).collect();
        ReadOptions { text: settings.read_context, private, selection }
    }

    /// The whole recording again, from the disk.
    fn transcribe_again(&self, spec: JobSpec) {
        let (engine, queue) = (self.engine.clone(), self.queue.clone());
        let known = self.voiced.get(&spec.id).copied();
        self.disk.run(move |store| {
            let id = spec.id;
            match store.audio.load(id) {
                Ok(pcm) => {
                    let secs = pcm.len() as f32 / kalam_core::SAMPLE_RATE as f32;
                    engine.transcribe_clip(spec, Arc::new(pcm), known.unwrap_or(secs * LIKELY_SPEECH));
                }
                Err(error) => {
                    log!("recording {id} cannot be read: {error}");
                    let reason = FailReason::Internal("the recording is gone".into());
                    queue.send(Event::Feed(Input::TranscribeFailed { id, reason }));
                }
            }
        });
    }

    fn save_row(&mut self, row: SaveRow) {
        let (queue, id) = (self.queue.clone(), row.id);
        self.disk.run(move |store| match store.merge(&row, clock::now()) {
            Ok(Some(row)) => queue.send(Event::Row(Box::new(row))),
            // The user deleted it in the meantime.
            Ok(None) => {}
            Err(error) => log!("row {id} not saved: {error}"),
        });
        if self.housekept.elapsed() > DAY {
            self.housekept = Instant::now();
            self.housekeep();
        }
    }

    fn show_pill(&mut self, model: &PillModel) {
        self.pill.set_model(model, self.now());
        let phase = phase_name(model.phase);
        if phase != self.phase {
            self.phase = phase;
            self.refresh_tray();
            self.page.event("state", json!({ "phase": phase, "id": null }));
        }
    }

    fn tick(&self, on: bool) {
        // SAFETY: a timer of our own window.
        unsafe {
            if on {
                SetTimer(Some(self.hwnd), TICK_TIMER, TICK_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TICK_TIMER);
            }
        }
    }
}
