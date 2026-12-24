//! What every job shares: connections, health, settings and the way to report things. Lives on the engine thread only.
use crate::errors::EngineError;
use crate::health::Health;
use crate::local::LocalEngine;
use crate::net::Net;
use crate::spare::Spares;
use crate::tuning::Tuning;
use crate::{EngineConfig, EngineEvent};
use kalam_core::data::{AttemptEnd, AttemptStatus};
use kalam_core::{JobId, Usage};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::time::Instant;

pub(crate) type Emit = Arc<dyn Fn(EngineEvent) + Send + Sync>;

const REMEMBERED: usize = 100;

pub(crate) struct Context {
    pub tuning: Tuning,
    pub net: Rc<Net>,
    pub spares: Spares,
    pub health: RefCell<Health>,
    pub config: RefCell<Rc<EngineConfig>>,
    pub local: Option<Arc<dyn LocalEngine>>,
    /// The account or model refused language or word hints, so they are left out from now on.
    pub hints_refused: Cell<bool>,
    /// Index into the ways to ask the flash models not to think, see `clip::flash`.
    pub thinking: Cell<usize>,
    pub offline: Cell<bool>,
    pub went_offline: Notify,
    /// Last use of the pooled HTTP connection to Google.
    pub warmed_at: Cell<Option<Instant>>,
    /// Which models answered which dictations lately.
    answered: RefCell<VecDeque<(JobId, String)>>,
    emit: Emit,
}

impl Context {
    pub fn new(config: EngineConfig, tuning: Tuning, local: Option<Arc<dyn LocalEngine>>, emit: Emit) -> Result<Context, String> {
        let net = Rc::new(Net::new(tuning.connect)?);
        Ok(Context {
            tuning,
            spares: Spares::new(net.clone(), tuning),
            net,
            health: RefCell::default(),
            config: RefCell::new(Rc::new(config)),
            local,
            hints_refused: Cell::new(false),
            thinking: Cell::new(0),
            offline: Cell::new(false),
            went_offline: Notify::new(),
            warmed_at: Cell::new(None),
            answered: RefCell::default(),
            emit,
        })
    }

    pub fn emit(&self, event: EngineEvent) {
        (self.emit)(event);
    }

    pub fn emitter(&self) -> Emit {
        self.emit.clone()
    }

    /// If the same recording comes back (the answer was not good enough), this model should not be the first choice again.
    pub fn remember_answer(&self, id: JobId, model: &str) {
        let mut answered = self.answered.borrow_mut();
        answered.push_back((id, model.to_string()));
        if answered.len() > REMEMBERED {
            answered.pop_front();
        }
    }

    pub fn answers_of(&self, id: JobId) -> Vec<String> {
        self.answered.borrow().iter().filter(|(i, _)| *i == id).map(|(_, m)| m.clone()).collect()
    }

    /// No service could be reached. Watched until one can.
    pub fn lost_network(&self) {
        if !self.offline.replace(true) {
            self.went_offline.notify_one();
        }
    }

    /// Some service was reached.
    pub fn reached(&self) {
        if self.offline.replace(false) {
            self.emit(EngineEvent::NetworkBack);
        }
    }

    pub fn local_ready(&self) -> Option<&Arc<dyn LocalEngine>> {
        self.local.as_ref().filter(|l| l.available())
    }

    pub fn note_failure(&self, model: &str, error: &EngineError) {
        self.health.borrow_mut().failed(model, error);
        if let EngineError::RateLimited { quota, .. } = error {
            if quota.rpm.or(quota.rpd).or(quota.tpm).is_some() {
                let (rpm, rpd, tpm) = (quota.rpm, quota.rpd, quota.tpm);
                self.emit(EngineEvent::QuotaLearned { model: model.into(), rpm, rpd, tpm });
            }
        }
    }
}

/// One request that really left. Reported when it starts and when it ends; dropping it means it was called off.
pub(crate) struct Attempt {
    cx: Rc<Context>,
    id: JobId,
    engine: &'static str,
    model: String,
    pub audio_secs: f32,
    open: bool,
}

impl Attempt {
    pub fn sent(cx: &Rc<Context>, id: JobId, engine: &'static str, model: &str, audio_secs: f32) -> Attempt {
        cx.emit(EngineEvent::Attempt { id, engine: engine.into(), model: model.into(), audio_secs, end: None });
        Attempt { cx: cx.clone(), id, engine, model: model.into(), audio_secs, open: true }
    }

    fn report(&mut self, end: AttemptEnd) {
        if std::mem::take(&mut self.open) {
            let (id, engine, model) = (self.id, self.engine.into(), self.model.clone());
            self.cx.emit(EngineEvent::Attempt { id, engine, model, audio_secs: self.audio_secs, end: Some(end) });
        }
    }

    pub fn answered(mut self, empty: bool, usage: Usage, first_ms: f32, final_ms: f32) {
        let status = if empty { AttemptStatus::Empty } else { AttemptStatus::Ok };
        self.report(AttemptEnd { status, usage, error: None, first_ms: Some(first_ms), final_ms: Some(final_ms) });
    }

    pub fn failed(mut self, error: &EngineError) {
        let limited = matches!(error, EngineError::RateLimited { .. });
        let status = if limited { AttemptStatus::RateLimited } else { AttemptStatus::Failed };
        let error = Some(error.to_string());
        self.report(AttemptEnd { status, usage: Usage::default(), error, first_ms: None, final_ms: None });
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let status = AttemptStatus::Cancelled;
        self.report(AttemptEnd { status, usage: Usage::default(), error: None, first_ms: None, final_ms: None });
    }
}
