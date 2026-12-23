//! The offline engine as the router sees it: one more candidate, which may already be listening.
use crate::context::Context;
use crate::errors::EngineError;
use crate::local::{LocalEngine, LocalError, LocalLang, LocalOptions, LocalReply, LocalText};
use crate::EngineEvent;
use kalam_core::settings::Dialect;
use kalam_core::{Frame, JobId, Settings};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// One recording given to the offline engine. Dropping it calls the work off.
pub(crate) struct LocalRun {
    local: Arc<dyn LocalEngine>,
    id: JobId,
    open: Arc<AtomicBool>,
}

fn options(settings: &Settings) -> LocalOptions {
    LocalOptions { lang: if settings.dialect == Dialect::Auto { LocalLang::Auto } else { LocalLang::Arabic } }
}

/// Pieces of one long dictation are jobs of their own there.
fn local_id(id: JobId, piece: usize) -> JobId {
    id ^ ((piece as u64) << 48)
}

impl LocalRun {
    fn new(cx: &Context, id: JobId, piece: usize) -> Option<LocalRun> {
        let local = cx.local_ready()?.clone();
        Some(LocalRun { local, id: local_id(id, piece), open: Arc::new(AtomicBool::new(true)) })
    }

    /// Listens from now on, phrase by phrase.
    pub fn listen(cx: &Rc<Context>, id: JobId, piece: usize, settings: &Settings) -> Option<LocalRun> {
        let run = LocalRun::new(cx, id, piece)?;
        let (open, emit) = (run.open.clone(), cx.emitter());
        let partial = move |text: &str| {
            if open.load(Ordering::Relaxed) {
                emit(EngineEvent::Interim { id, text: text.to_string() });
            }
        };
        // Only the first piece can show its words by itself; later ones would hide the text before them.
        run.local.begin(run.id, options(settings), (piece == 0).then(|| Box::new(partial) as _));
        Some(run)
    }

    /// Gets the whole recording at once.
    pub fn transcribe(cx: &Rc<Context>, id: JobId, piece: usize, settings: &Settings, pcm: Arc<Vec<i16>>) -> Option<(LocalRun, LocalReply)> {
        let run = LocalRun::new(cx, id, piece)?;
        let reply = run.local.transcribe(run.id, options(settings), pcm);
        Some((run, reply))
    }

    pub fn push(&self, frame: Frame) {
        self.local.push(self.id, frame);
    }

    pub fn finish(&self) -> LocalReply {
        self.local.finish(self.id)
    }

    pub async fn answer(self, reply: LocalReply) -> Result<LocalText, EngineError> {
        match reply.await {
            Ok(Ok(text)) => Ok(text),
            Ok(Err(LocalError::NotInstalled)) => Err(EngineError::ModelGone(LocalError::NotInstalled.to_string())),
            Ok(Err(e)) => Err(EngineError::Server(e.to_string())),
            Err(_) => Err(EngineError::Server("the offline engine stopped".into())),
        }
    }
}

impl Drop for LocalRun {
    fn drop(&mut self) {
        self.open.store(false, Ordering::Relaxed);
        self.local.cancel(self.id);
    }
}
