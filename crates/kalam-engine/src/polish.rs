//! Rewrite: a second pass over the text, which must never cost the dictation.
use crate::clip::{Input, Reply};
use crate::errors::EngineError;
use crate::ids;
use crate::race::{ask_clip, Job};
use futures_util::stream::{FuturesUnordered, StreamExt};
use kalam_core::text::Verdict;
use kalam_core::{JobKind, Mode, Usage};
use std::rc::Rc;
use tokio::time::{sleep_until, Instant};

/// None = keep the text as it is.
pub(crate) async fn polish(job: &Rc<Job>, text: &str, literal: Option<&str>) -> Option<(String, Usage)> {
    let t = &job.cx.tuning;
    let started = Instant::now();
    let mut waiting = job.plan().ready.into_iter().filter(|c| c.engine == ids::GEMINI_FLASH);
    let mut running = FuturesUnordered::new();
    let mut next_at = started;
    let kind = JobKind::Dictate(Mode::Rewrite);
    let good = |reply: Result<Reply, EngineError>| {
        let reply = reply.ok().filter(|r| !r.text.trim().is_empty())?;
        let verdict = (t.check)(&reply.text, Some(literal.unwrap_or(text)), -1.0, kind, &job.config.settings.vocabulary);
        (verdict == Verdict::Good).then_some((reply.text, reply.usage))
    };
    let mut more = true;
    loop {
        tokio::select! {
            Some(reply) = running.next() => match good(reply) {
                Some(done) => return Some(done),
                None => next_at = Instant::now(),
            },
            _ = sleep_until(next_at), if more => match waiting.next() {
                Some(who) => {
                    let (job, input) = (job.clone(), Input::Words(text.to_string()));
                    running.push(async move { ask_clip(&job, &who, input, 0.0, false, Box::new(|_| {})).await });
                    next_at = Instant::now() + t.next_backup;
                }
                None => more = false,
            },
            _ = sleep_until(started + t.second_pass) => return None,
        }
        if running.is_empty() && !more {
            return None;
        }
    }
}
