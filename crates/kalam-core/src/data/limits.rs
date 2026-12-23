//! How much of each model's quota is used, counted from our own requests: no service has a call to ask for it.
use super::days::pacific_day;
use super::history::History;
use super::models::{self, Limits, MODELS, TOKENS_PER_AUDIO_SEC};
use super::Result;
use crate::settings::Settings;
use rusqlite::params;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub type Learned = Limits;

const DAY: f64 = 86_400.0;
/// `kalam_engine::ids::LOCAL`: runs on this PC and has no quota.
const LOCAL_ENGINE: &str = "local";
/// Kalam 1 sometimes filed a daily token quota (a million) under requests a day. No free tier is that generous.
const MAX_BELIEVABLE_RPD: u64 = 100_000;

/// One entry of the page's `limits`: `[used, limit]`, limit null = none published.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct ModelLimits {
    pub rpm: (u32, Option<u32>),
    pub rpd: (u32, Option<u32>),
    pub tpm: (u32, Option<u32>),
    /// Seconds until the daily count drops.
    pub reset_in: u32,
}

#[derive(Default)]
struct Used {
    minute: u32,
    minute_tokens: u32,
    pacific_day: u32,
    last_24_hours: u32,
    oldest: Option<f64>,
}

impl History {
    /// Every current model, and any other one used in the last day or known from a refusal.
    pub fn limits(&self, now: f64, settings: &Settings) -> Result<BTreeMap<String, ModelLimits>> {
        let used = self.used(now)?;
        let learned = self.learned()?;
        let current = MODELS.iter().filter(|m| m.current).map(|m| m.model);
        let names = current.chain(used.keys().map(String::as_str)).chain(learned.keys().map(String::as_str));
        Ok(names
            .map(|model| {
                let limits = limits_of(model, settings, learned.get(model));
                (model.to_string(), describe(model, limits, used.get(model), now))
            })
            .collect())
    }

    fn used(&self, now: f64) -> Result<BTreeMap<String, Used>> {
        let (pacific_start, _) = pacific_day(now as i64);
        let day_ago = now - DAY;
        let mut query = self.db.prepare_cached(
            "SELECT model, sum(ts > ?1),
                    sum(CASE WHEN ts > ?1 THEN max(audio_tokens + text_tokens, audio_secs * ?5) ELSE 0 END),
                    sum(ts >= ?2), sum(ts > ?3), min(CASE WHEN ts > ?3 THEN ts END)
             FROM attempts
             WHERE ts >= min(?2, ?3) AND ts <= ?4 AND status <> 'rate_limited' AND engine <> ?6 GROUP BY model",
        )?;
        // A row from "the future" was written before the PC clock was set back.
        let values = params![now - 60.0, pacific_start as f64, day_ago, now + 1.0, TOKENS_PER_AUDIO_SEC, LOCAL_ENGINE];
        let rows = query.query_map(values, |row| {
            let used = Used {
                minute: row.get(1)?,
                minute_tokens: row.get::<_, f64>(2)? as u32,
                pacific_day: row.get(3)?,
                last_24_hours: row.get(4)?,
                oldest: row.get(5)?,
            };
            Ok((row.get(0)?, used))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn learned(&self) -> Result<BTreeMap<String, Learned>> {
        let mut query = self.db.prepare_cached("SELECT model, rpm, rpd, tpm FROM learned_limits")?;
        let rows = query
            .query_map([], |row| Ok((row.get(0)?, Limits { rpm: row.get(1)?, rpd: row.get(2)?, tpm: row.get(3)? })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn describe(model: &str, limits: Limits, used: Option<&Used>, now: f64) -> ModelLimits {
    let nothing = Used::default();
    let used = used.unwrap_or(&nothing);
    // Google starts a new day at midnight Pacific time; the others count the last 24 hours.
    let (today, reset_at) = if model.starts_with("gemini") {
        (used.pacific_day, pacific_day(now as i64).1 as f64)
    } else {
        (used.last_24_hours, used.oldest.map_or(now, |oldest| oldest + DAY))
    };
    ModelLimits {
        rpm: (used.minute, limits.rpm),
        rpd: (today, limits.rpd),
        tpm: (used.minute_tokens, limits.tpm),
        reset_in: (reset_at - now).max(0.0).ceil() as u32,
    }
}

/// The user's own numbers win, then what a refusal told us, then what is published.
fn limits_of(model: &str, settings: &Settings, learned: Option<&Learned>) -> Limits {
    let saved = |list: &str, name: &str| -> Option<u32> {
        let value = settings.extra.get(list)?.get(model)?.get(name).and_then(Value::as_u64)?;
        let believable = value > 0 && !(list == "learned" && name == "rpd" && value > MAX_BELIEVABLE_RPD);
        u32::try_from(value).ok().filter(|_| believable)
    };
    let published = models::info(model).map(|m| m.limits).unwrap_or_default();
    let pick = |name: &str, learned: Option<u32>, published: Option<u32>| {
        saved("limits", name).or(learned).or_else(|| saved("learned", name)).or(published)
    };
    let learned = learned.copied().unwrap_or_default();
    Limits {
        rpm: pick("rpm", learned.rpm, published.rpm),
        rpd: pick("rpd", learned.rpd, published.rpd),
        tpm: pick("tpm", learned.tpm, published.tpm),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::attempts::{AttemptEnd, AttemptStatus};
    use crate::data::days::tests::utc;
    use crate::types::Usage;
    use serde_json::json;

    const LIVE: &str = "gemini-transcribe-live-1";
    const LITE: &str = "gemini-3.5-flash-lite";
    const GROQ: &str = "whisper-large-v3-turbo";

    fn log(history: &mut History, ts: f64, model: &str, status: AttemptStatus, tokens: u32) {
        let usage = Usage { audio_tokens: tokens, text_tokens: 0, out_tokens: 1_000 };
        let end = AttemptEnd { status, usage, error: None, first_ms: None, final_ms: None };
        history.attempt_ended(ts, 1, "e", model, 4.0, &end).unwrap();
    }

    fn rpd(history: &History, now: f64, model: &str) -> u32 {
        history.limits(now, &Settings::default()).unwrap()[model].rpd.0
    }

    #[test]
    fn a_new_user_sees_the_published_limits_and_no_use() {
        let history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 11) as f64;
        let limits = history.limits(now, &Settings::default()).unwrap();
        let json = serde_json::to_value(limits[LIVE]).unwrap();
        assert_eq!(json, json!({"rpm": [0, null], "rpd": [0, null], "tpm": [0, 50_000], "reset_in": 21 * 3600}));
        assert_eq!(limits[LITE].rpd, (0, Some(500)));
        assert_eq!(limits[GROQ].reset_in, 0);
        assert!(!limits.contains_key("gemini-3.8-flash"));
    }

    #[test]
    fn the_minute_rolls_and_refused_requests_do_not_count() {
        let mut history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 11) as f64;
        for (age, status, tokens) in [
            (61.0, AttemptStatus::Ok, 5_000),
            (60.0, AttemptStatus::Ok, 5_000),
            (59.0, AttemptStatus::Ok, 700),
            (30.0, AttemptStatus::Cancelled, 0),
            (20.0, AttemptStatus::Failed, 20),
            (10.0, AttemptStatus::RateLimited, 9_000),
        ] {
            log(&mut history, now - age, LITE, status, tokens);
        }
        let got = history.limits(now, &Settings::default()).unwrap()[LITE];
        // Four seconds of sound are 100 tokens even when the answer did not say so.
        assert_eq!((got.rpm, got.tpm, got.rpd), ((3, Some(15)), (900, Some(250_000)), (5, Some(500))));
        assert_eq!(history.limits(now + 60.0, &Settings::default()).unwrap()[LITE].rpm.0, 0);
    }

    #[test]
    fn a_request_counts_from_the_moment_it_is_sent_and_only_once() {
        let mut history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 11) as f64;
        history.attempt_sent(now, 7, "e", LIVE, 0.0).unwrap();
        assert_eq!(rpd(&history, now, LIVE), 1);
        let end = AttemptEnd {
            status: AttemptStatus::Ok,
            usage: Usage { audio_tokens: 50, text_tokens: 2, out_tokens: 9 },
            error: Some("é".repeat(1_000)),
            first_ms: Some(1.0),
            final_ms: Some(2.0),
        };
        history.attempt_ended(now + 1.0, 7, "e", LIVE, 2.0, &end).unwrap();
        assert_eq!(rpd(&history, now + 1.0, LIVE), 1);
        // A second answer for a closed request is a request we were not told about.
        history.attempt_ended(now + 2.0, 7, "e", LIVE, 2.0, &end).unwrap();
        assert_eq!(rpd(&history, now + 2.0, LIVE), 2);
    }

    #[test]
    fn googles_day_ends_at_pacific_midnight_also_when_the_clocks_change() {
        for (name, start, end) in [
            ("winter", utc(2026, 12, 23, 8), utc(2026, 12, 24, 8)),
            ("summer", utc(2026, 7, 1, 7), utc(2026, 7, 2, 7)),
            ("23 hours", utc(2026, 3, 8, 8), utc(2026, 3, 9, 7)),
            ("25 hours", utc(2026, 11, 1, 7), utc(2026, 11, 2, 8)),
        ] {
            let mut history = History::open_in_memory().unwrap();
            log(&mut history, start as f64 - 1.0, LITE, AttemptStatus::Ok, 1);
            log(&mut history, start as f64, LITE, AttemptStatus::Ok, 1);
            log(&mut history, end as f64 - 1.0, LITE, AttemptStatus::Ok, 1);
            let before_midnight = history.limits(end as f64 - 0.5, &Settings::default()).unwrap()[LITE];
            assert_eq!((before_midnight.rpd.0, before_midnight.reset_in), (2, 1), "{name}");
            assert_eq!(rpd(&history, end as f64, LITE), 0, "{name}");
        }
    }

    #[test]
    fn other_services_count_the_last_24_hours() {
        let mut history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 9) as f64;
        log(&mut history, now - 86_401.0, GROQ, AttemptStatus::Ok, 0);
        log(&mut history, now - 80_000.0, GROQ, AttemptStatus::Ok, 0);
        log(&mut history, now - 10.0, GROQ, AttemptStatus::Ok, 0);
        let got = history.limits(now, &Settings::default()).unwrap()[GROQ];
        assert_eq!((got.rpd, got.reset_in), ((2, Some(2_000)), 6_400));
    }

    #[test]
    fn a_clock_that_was_wrong_does_not_block_the_quota_for_ever() {
        let mut history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 9) as f64;
        log(&mut history, now + 1e8, LITE, AttemptStatus::Ok, 1);
        assert_eq!(rpd(&history, now, LITE), 0);
    }

    #[test]
    fn the_users_numbers_win_then_the_learned_then_the_published() {
        let mut history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 9) as f64;
        let mut settings = Settings::default();
        settings.extra.insert(
            "learned".into(),
            json!({LITE: {"rpm": 12, "rpd": 1_000_000}, "gemini-3.1-flash-lite": {"rpd": 200, "rpm": "x"}}),
        );
        let limits = history.limits(now, &settings).unwrap();
        assert_eq!((limits[LITE].rpm.1, limits[LITE].rpd.1), (Some(12), Some(500)), "a million a day was a misreading");
        assert_eq!((limits["gemini-3.1-flash-lite"].rpd.1, limits["gemini-3.1-flash-lite"].rpm.1), (Some(200), Some(15)));

        history.learn_limits(LITE, Limits { rpm: Some(10), rpd: None, tpm: None }).unwrap();
        history.learn_limits(LITE, Limits { rpm: None, rpd: Some(1_500), tpm: None }).unwrap();
        history.learn_limits("brand-new-model", Limits { rpm: Some(2), ..Limits::default() }).unwrap();
        let limits = history.limits(now, &settings).unwrap();
        assert_eq!((limits[LITE].rpm.1, limits[LITE].rpd.1, limits[LITE].tpm.1), (Some(10), Some(1_500), Some(250_000)));
        assert_eq!(limits["brand-new-model"].rpm, (0, Some(2)));

        settings.extra.insert("limits".into(), json!({LITE: {"rpm": 99, "rpd": 0}}));
        let limits = history.limits(now, &settings).unwrap();
        assert_eq!((limits[LITE].rpm.1, limits[LITE].rpd.1), (Some(99), Some(1_500)), "0 means not set");
    }

    #[test]
    fn old_requests_are_forgotten() {
        let mut history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 9) as f64;
        log(&mut history, now - 401.0 * DAY, LITE, AttemptStatus::Ok, 1);
        log(&mut history, now - 399.0 * DAY, LITE, AttemptStatus::Ok, 1);
        history.forget_old_attempts(now).unwrap();
        let left: i64 = history.db.query_row("SELECT count(*) FROM attempts", [], |row| row.get(0)).unwrap();
        assert_eq!(left, 1);
    }
}
