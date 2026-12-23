//! What we know about every model: how fast it is, whether it works, and when to try it again.
use crate::errors::EngineError;
use kalam_core::data::days::pacific_day;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

/// Answers remembered per model.
const SAMPLES: usize = 60;
/// Fewer than this say nothing about the slowest ones.
const ENOUGH: usize = 20;
const GONE_FOR: Duration = Duration::from_secs(12 * 3600);
/// Without a time from the service. Minute quotas slide, so half a minute usually helps.
const LIMITED_FOR: Duration = Duration::from_secs(30);
const TROUBLE_FOR: Duration = Duration::from_secs(15);
const TROUBLE_MAX: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// A quota is used up.
    Limited,
    Gone,
    BadKey,
    /// It failed several times in a row. Still better than nothing if nothing else is left.
    Trouble,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pause {
    pub until: Instant,
    pub why: Why,
}

#[derive(Default)]
struct Model {
    pause: Option<Pause>,
    strikes: u32,
    /// Key-up to final in ms, less the share that grows with the length of the speech.
    times: VecDeque<f32>,
    last_error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Health {
    models: HashMap<String, Model>,
}

impl Health {
    fn model(&mut self, model: &str) -> &mut Model {
        self.models.entry(model.to_string()).or_default()
    }

    pub fn pause(&self, model: &str) -> Option<Pause> {
        self.models.get(model)?.pause.filter(|p| p.until > Instant::now())
    }

    pub fn last_error(&self, model: &str) -> Option<String> {
        self.models.get(model)?.last_error.clone()
    }

    pub fn succeeded(&mut self, model: &str, ms: f32) {
        let model = self.model(model);
        model.pause = None;
        model.strikes = 0;
        model.last_error = None;
        model.times.push_back(ms.max(0.0));
        if model.times.len() > SAMPLES {
            model.times.pop_front();
        }
    }

    /// It would have been too late, or it said nothing at all.
    pub fn was_late(&mut self, model: &str) {
        self.strike(model, "no answer in time".into());
    }

    fn strike(&mut self, name: &str, message: String) {
        let model = self.model(name);
        model.strikes += 1;
        model.last_error = Some(message);
        // One hiccup is normal. Two in a row are not.
        if model.strikes >= 2 {
            let pause = (TROUBLE_FOR * 2u32.saturating_pow(model.strikes - 2)).min(TROUBLE_MAX);
            model.pause = Some(Pause { until: Instant::now() + pause, why: Why::Trouble });
        }
    }

    pub fn failed(&mut self, name: &str, error: &EngineError) {
        let (why, pause) = match error {
            // Our own line, not their fault.
            EngineError::Connect(_) => return,
            // About this one recording.
            EngineError::Refused(_) | EngineError::Blocked(_) | EngineError::Cut(_) => {
                self.model(name).last_error = Some(error.to_string());
                return;
            }
            EngineError::Dropped(_) | EngineError::Stalled(_) | EngineError::Server(_) => {
                return self.strike(name, error.to_string());
            }
            EngineError::BadKey(_) => (Why::BadKey, GONE_FOR),
            EngineError::ModelGone(_) => (Why::Gone, GONE_FOR),
            EngineError::RateLimited { per_day: true, .. } => (Why::Limited, until_pacific_midnight(SystemTime::now())),
            EngineError::RateLimited { retry, .. } => (Why::Limited, retry.unwrap_or(LIMITED_FOR).max(Duration::from_secs(1))),
        };
        let model = self.model(name);
        model.last_error = Some(error.to_string());
        model.pause = Some(Pause { until: Instant::now() + pause, why });
    }

    /// 0..=1. None until there are enough answers.
    pub fn percentile(&self, model: &str, p: f32) -> Option<f32> {
        let times = &self.models.get(model)?.times;
        if times.len() < ENOUGH {
            return None;
        }
        self.rough_percentile(model, p)
    }

    /// For showing, from the first answer on.
    pub fn rough_percentile(&self, model: &str, p: f32) -> Option<f32> {
        let mut times: Vec<f32> = self.models.get(model)?.times.iter().copied().collect();
        times.sort_by(f32::total_cmp);
        let last = times.len().checked_sub(1)?;
        times.get((last as f32 * p).ceil() as usize).copied()
    }

    /// New keys deserve a new chance.
    pub fn forgive(&mut self) {
        for model in self.models.values_mut() {
            model.pause = None;
            model.strikes = 0;
            model.last_error = None;
        }
    }
}

/// Google renews its daily quotas then.
fn until_pacific_midnight(now: SystemTime) -> Duration {
    let now = now.duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    Duration::from_secs(u64::try_from(pacific_day(now).1 - now).unwrap_or(0) + 5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::Quota;

    fn limited(per_day: bool, retry: Option<u64>) -> EngineError {
        EngineError::RateLimited { per_day, retry: retry.map(Duration::from_secs), quota: Quota::default(), message: String::new() }
    }

    fn left(health: &Health, model: &str) -> u64 {
        health.pause(model).map_or(0, |p| (p.until - Instant::now()).as_secs_f32().round() as u64)
    }

    #[test]
    fn a_daily_limit_lasts_until_midnight_in_california() {
        // 2026-12-23 12:00 UTC is 4:00 there; summer time in July.
        let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
        assert_eq!(until_pacific_midnight(at(1_798_027_200)).as_secs(), 20 * 3600 + 5);
        assert_eq!(until_pacific_midnight(at(1_784_116_800)).as_secs(), 19 * 3600 + 5);
        let mut health = Health::default();
        health.failed("m", &limited(true, Some(30)));
        assert!(left(&health, "m") > 30 || until_pacific_midnight(SystemTime::now()).as_secs() <= 30);
    }

    #[test]
    fn a_minute_limit_lasts_as_long_as_the_service_says() {
        let mut health = Health::default();
        health.failed("a", &limited(false, Some(12)));
        health.failed("b", &limited(false, None));
        assert_eq!((left(&health, "a"), left(&health, "b")), (12, 30));
    }

    #[test]
    fn trouble_needs_two_strikes_and_grows() {
        let mut health = Health::default();
        health.was_late("m");
        assert!(health.pause("m").is_none());
        health.failed("m", &EngineError::Server("503".into()));
        assert_eq!(left(&health, "m"), 15);
        health.was_late("m");
        assert_eq!(left(&health, "m"), 30);
        health.succeeded("m", 400.0);
        assert!(health.pause("m").is_none() && health.last_error("m").is_none());
        health.failed("m", &EngineError::Connect("offline".into()));
        assert!(health.last_error("m").is_none());
    }

    #[test]
    fn percentiles_need_enough_answers() {
        let mut health = Health::default();
        for i in 1..=19 {
            health.succeeded("m", i as f32);
        }
        assert_eq!(health.percentile("m", 0.95), None);
        assert_eq!(health.rough_percentile("m", 0.5), Some(10.0));
        health.succeeded("m", 20.0);
        assert_eq!(health.percentile("m", 0.95), Some(20.0));
        assert_eq!(health.rough_percentile("x", 0.5), None);
    }
}
