//! Every request really sent to a speech service: the basis for quotas and for the usage page.
use super::history::{db_id, History};
use super::limits::Learned;
use super::Result;
use crate::types::{JobId, Usage};
use rusqlite::{params, OptionalExtension};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptStatus {
    /// On its way, or never answered.
    Sent,
    Ok,
    /// Answered, but there was nothing to write.
    Empty,
    Failed,
    /// Refused because of a quota; it does not count against that quota.
    RateLimited,
    /// Another engine was faster, or the user pressed Esc.
    Cancelled,
}

impl AttemptStatus {
    fn name(self) -> &'static str {
        match self {
            AttemptStatus::Sent => "sent",
            AttemptStatus::Ok => "ok",
            AttemptStatus::Empty => "empty",
            AttemptStatus::Failed => "failed",
            AttemptStatus::RateLimited => "rate_limited",
            AttemptStatus::Cancelled => "cancelled",
        }
    }
}

/// How a request ended.
#[derive(Clone, Debug)]
pub struct AttemptEnd {
    pub status: AttemptStatus,
    pub usage: Usage,
    pub error: Option<String>,
    pub first_ms: Option<f32>,
    pub final_ms: Option<f32>,
}

/// Longer messages are cut: some services send back a whole page.
const MAX_ERROR: usize = 300;
/// Nothing looks further back than a month; the rest is kept a while for bug reports.
const KEEP_SECS: f64 = 400.0 * 86_400.0;

impl History {
    /// Call when the request leaves, not when it is answered: it already counts against the quota.
    pub fn attempt_sent(&mut self, now: f64, job: JobId, engine: &str, model: &str, audio_secs: f32) -> Result<()> {
        self.db
            .prepare_cached("INSERT INTO attempts(ts, job, engine, model, status, audio_secs) VALUES(?1, ?2, ?3, ?4, 'sent', ?5)")?
            .execute(params![now, db_id(job)?, engine, model, real(audio_secs)])?;
        Ok(())
    }

    /// Closes the newest open request of this job, engine and model. One that was never announced is added.
    /// `audio_secs` is the final length; a live request starts at 0.
    pub fn attempt_ended(
        &mut self,
        now: f64,
        job: JobId,
        engine: &str,
        model: &str,
        audio_secs: f32,
        end: &AttemptEnd,
    ) -> Result<()> {
        let open = self
            .db
            .prepare_cached(
                "SELECT id FROM attempts WHERE job = ?1 AND engine = ?2 AND model = ?3 AND status = 'sent' ORDER BY id DESC",
            )?
            .query_row(params![db_id(job)?, engine, model], |row| row.get::<_, i64>(0))
            .optional()?;
        let id = match open {
            Some(id) => id,
            None => {
                self.attempt_sent(now, job, engine, model, audio_secs)?;
                self.db.last_insert_rowid()
            }
        };
        let error = end.error.as_ref().map(|text| text.chars().take(MAX_ERROR).collect::<String>());
        self.db
            .prepare_cached(
                "UPDATE attempts SET status = ?2, error = ?3, audio_secs = ?4, audio_tokens = ?5, text_tokens = ?6,
                 out_tokens = ?7, first_ms = ?8, final_ms = ?9 WHERE id = ?1",
            )?
            .execute(params![
                id,
                end.status.name(),
                error,
                real(audio_secs),
                end.usage.audio_tokens,
                end.usage.text_tokens,
                end.usage.out_tokens,
                end.first_ms,
                end.final_ms
            ])?;
        Ok(())
    }

    /// Real quota numbers from a refusal. Unknown ones keep their last value.
    pub fn learn_limits(&mut self, model: &str, learned: Learned) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO learned_limits(model, rpm, rpd, tpm) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(model) DO UPDATE SET rpm = coalesce(excluded.rpm, rpm), rpd = coalesce(excluded.rpd, rpd),
                 tpm = coalesce(excluded.tpm, tpm)",
            )?
            .execute(params![model, learned.rpm, learned.rpd, learned.tpm])?;
        Ok(())
    }

    pub fn forget_old_attempts(&mut self, now: f64) -> Result<()> {
        self.db.prepare_cached("DELETE FROM attempts WHERE ts < ?1")?.execute([now - KEEP_SECS])?;
        Ok(())
    }
}

/// NaN would become NULL, which the column refuses.
fn real(secs: f32) -> f32 {
    if secs.is_finite() {
        secs.max(0.0)
    } else {
        0.0
    }
}
