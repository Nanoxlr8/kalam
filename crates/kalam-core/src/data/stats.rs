//! Numbers for the Home and Usage pages, in the shapes of docs/BRIDGE.md.
use super::days::{day_of, label, start_of, UtcOffset};
use super::history::{Filter, History, ListQuery};
use super::models::{self, Price, TOKENS_PER_AUDIO_SEC};
use super::{HistoryRow, Result};
use crate::settings::Settings;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const TYPING_WORDS_PER_MIN: f64 = 40.0;
/// The latency figures cover this many dictations, so they follow a change of network or engine quickly.
const RECENT: u32 = 30;
const HOME_DAYS: i64 = 14;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct TodayStats {
    pub dictations: u32,
    pub words: u64,
    pub audio_secs: u64,
    /// Compared with typing the same words.
    pub saved_secs: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct TotalStats {
    pub dictations: u32,
    pub words: u64,
    pub saved_secs: u64,
}

/// Key-up to text on screen, in milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Latency {
    pub last_ms: Option<f32>,
    pub p50: Option<f32>,
    pub p90: Option<f32>,
    /// Oldest first.
    pub recent: Vec<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DayStats {
    /// "2026-12-23"
    pub day: String,
    pub dictations: u32,
    pub words: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct HomeStats {
    pub today: TodayStats,
    pub streak_days: u32,
    pub total: TotalStats,
    pub latency: Latency,
    pub last: Option<HistoryRow>,
    pub pending: u32,
    /// The last 14 days, oldest first.
    pub days: Vec<DayStats>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Period {
    #[serde(rename = "today")]
    Today,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UsageRow {
    pub engine: String,
    pub model: String,
    pub ok: u32,
    pub failed: u32,
    pub audio_secs: u64,
    pub tokens: u64,
    pub words: u64,
    pub p50: Option<f32>,
    pub p90: Option<f32>,
    /// What the same use would cost on the paid tier.
    pub paid_cost_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UsageStats {
    pub rows: Vec<UsageRow>,
    pub days: Vec<DayStats>,
    pub total_paid_cost_usd: f64,
}

#[derive(Clone, Copy, Default)]
struct Sum {
    dictations: u32,
    words: u64,
    audio_secs: f64,
}

/// (engine, model)
type Route = (String, String);

#[derive(Default)]
struct Delivered {
    dictations: u32,
    words: u64,
    audio_secs: f64,
    latencies: Vec<f32>,
}

impl History {
    pub fn stats_home(&self, now: f64, offset: UtcOffset) -> Result<HomeStats> {
        let today = day_of(now as i64, offset);
        let day = self.sum(start_of(today, offset), start_of(today + 1, offset))?;
        let total = self.sum(i64::MIN, i64::MAX)?;
        let last = ListQuery { limit: 1, ..ListQuery::default() };
        Ok(HomeStats {
            today: TodayStats {
                dictations: day.dictations,
                words: day.words,
                audio_secs: day.audio_secs.round() as u64,
                saved_secs: saved(day),
            },
            streak_days: self.streak(today, offset)?,
            total: TotalStats { dictations: total.dictations, words: total.words, saved_secs: saved(total) },
            latency: self.latency()?,
            last: self.last_with_text(last)?,
            pending: self.pending()?.len() as u32,
            days: self.days(today, HOME_DAYS, offset)?,
        })
    }

    pub fn stats_usage(&self, period: Period, now: f64, offset: UtcOffset, settings: &Settings) -> Result<UsageStats> {
        let count = match period {
            Period::Today => 1,
            Period::Week => 7,
            Period::Month => 30,
        };
        let today = day_of(now as i64, offset);
        let since = start_of(today - count + 1, offset);
        let rows = self.usage_rows(since, settings)?;
        Ok(UsageStats {
            total_paid_cost_usd: rows.iter().map(|row| row.paid_cost_usd).sum(),
            rows,
            days: self.days(today, count, offset)?,
        })
    }

    /// Finished dictations from `start` up to `end`, answered from the index alone.
    fn sum(&self, start: i64, end: i64) -> Result<Sum> {
        let mut query = self.db.prepare_cached(
            "SELECT count(*), coalesce(sum(words), 0), coalesce(sum(audio_secs), 0.0) FROM history
             WHERE status = 'ok' AND ts >= ?1 AND ts < ?2",
        )?;
        Ok(query.query_row(params![start as f64, end as f64], |row| {
            Ok(Sum { dictations: row.get(0)?, words: row.get::<_, i64>(1)?.max(0) as u64, audio_secs: row.get(2)? })
        })?)
    }

    fn days(&self, today: i64, count: i64, offset: UtcOffset) -> Result<Vec<DayStats>> {
        let mut start = start_of(today - count + 1, offset);
        let mut days = Vec::with_capacity(count as usize);
        for day in today - count + 1..=today {
            let end = start_of(day + 1, offset);
            let Sum { dictations, words, .. } = self.sum(start, end)?;
            days.push(DayStats { day: label(day), dictations, words });
            start = end;
        }
        Ok(days)
    }

    /// Days in a row with at least one dictation. Today does not break it: the day is not over yet.
    fn streak(&self, today: i64, offset: UtcOffset) -> Result<u32> {
        let mut query = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM history WHERE status = 'ok' AND ts >= ?1 AND ts < ?2)")?;
        let mut used = |day: i64| -> Result<bool> {
            let range = params![start_of(day, offset) as f64, start_of(day + 1, offset) as f64];
            Ok(query.query_row(range, |row| row.get(0))?)
        };
        let mut streak = u32::from(used(today)?);
        let mut day = today - 1;
        while used(day)? {
            streak += 1;
            day -= 1;
        }
        Ok(streak)
    }

    fn latency(&self) -> Result<Latency> {
        let mut query = self.db.prepare_cached(
            // Without the hint SQLite sorts all dictations to find the last few.
            "SELECT coalesce(total_ms, final_ms) AS ms FROM history NOT INDEXED
             WHERE status = 'ok' AND coalesce(total_ms, final_ms) IS NOT NULL ORDER BY id DESC LIMIT ?1",
        )?;
        let mut recent: Vec<f32> = query.query_map([RECENT], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        recent.reverse();
        Ok(Latency {
            last_ms: recent.last().copied(),
            p50: percentile(&recent, 0.5),
            p90: percentile(&recent, 0.9),
            recent,
        })
    }

    /// The newest dictation that has words; failed ones in between are skipped.
    fn last_with_text(&self, mut query: ListQuery) -> Result<Option<HistoryRow>> {
        query.filter = Filter::All;
        loop {
            let page = self.list(&query)?;
            query.before = page.rows.last().map(|row| row.id);
            query.limit = 20;
            if let Some(row) = page.rows.into_iter().find(|row| row.text.is_some()) {
                return Ok(Some(row));
            }
            if !page.more {
                return Ok(None);
            }
        }
    }

    fn usage_rows(&self, since: i64, settings: &Settings) -> Result<Vec<UsageRow>> {
        let mut rows = self.requests(since, settings)?;
        for ((engine, model), done) in self.delivered(since)? {
            let row = rows.entry((engine.clone(), model.clone())).or_insert(UsageRow { engine, model, ..UsageRow::default() });
            // An engine on this PC answers without sending a request.
            row.ok = row.ok.max(done.dictations);
            row.audio_secs = row.audio_secs.max(done.audio_secs.round() as u64);
            row.words = done.words;
            row.p50 = percentile(&done.latencies, 0.5);
            row.p90 = percentile(&done.latencies, 0.9);
        }
        let mut rows: Vec<_> = rows.into_values().collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.ok + row.failed));
        Ok(rows)
    }

    fn requests(&self, since: i64, settings: &Settings) -> Result<BTreeMap<Route, UsageRow>> {
        let mut query = self.db.prepare_cached(
            "SELECT engine, model, sum(status IN ('ok', 'empty')), sum(status IN ('failed', 'rate_limited')),
                    sum(CASE WHEN status IN ('ok', 'empty') THEN audio_secs ELSE 0.0 END),
                    sum(audio_tokens), sum(text_tokens), sum(out_tokens),
                    sum(CASE WHEN status IN ('ok', 'empty') AND audio_tokens + text_tokens = 0 THEN audio_secs ELSE 0.0 END)
             FROM attempts WHERE ts >= ?1 GROUP BY engine, model",
        )?;
        let rows = query.query_map([since as f64], |row| {
            let (engine, model): Route = (row.get(0)?, row.get(1)?);
            let (audio, text, out): (f64, f64, f64) = (row.get(5)?, row.get(6)?, row.get(7)?);
            let audio_secs: f64 = row.get(4)?;
            // Some answers carry no token numbers; their sound still has a price.
            let uncounted = row.get::<_, f64>(8)? * TOKENS_PER_AUDIO_SEC;
            let usage = UsageRow {
                ok: row.get(2)?,
                failed: row.get(3)?,
                audio_secs: audio_secs.round() as u64,
                tokens: (audio + text + out) as u64,
                paid_cost_usd: price_of(&model, settings).cost(audio + uncounted, text, out, audio_secs),
                engine: engine.clone(),
                model: model.clone(),
                ..UsageRow::default()
            };
            Ok(((engine, model), usage))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn delivered(&self, since: i64) -> Result<BTreeMap<Route, Delivered>> {
        let mut query = self.db.prepare_cached(
            "SELECT engine, model, words, audio_secs, coalesce(total_ms, final_ms) FROM history
             WHERE status = 'ok' AND ts >= ?1",
        )?;
        let mut rows = query.query([since as f64])?;
        let mut done: BTreeMap<Route, Delivered> = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let entry = done.entry((row.get(0)?, row.get(1)?)).or_default();
            entry.dictations += 1;
            entry.words += row.get::<_, i64>(2)?.max(0) as u64;
            entry.audio_secs += row.get::<_, f64>(3)?;
            entry.latencies.extend(row.get::<_, Option<f32>>(4)?);
        }
        Ok(done)
    }
}

/// Published price, with the user's own numbers from Kalam 1 on top.
fn price_of(model: &str, settings: &Settings) -> Price {
    let mut price = models::info(model).map(|m| m.price).unwrap_or_default();
    let own = |name: &str| settings.extra.get("prices")?.get(model)?.get(name)?.as_f64();
    price.audio = own("audio").unwrap_or(price.audio);
    price.text = own("text").unwrap_or(price.text);
    price.out = own("out").unwrap_or(price.out);
    price
}

fn saved(sum: Sum) -> u64 {
    (sum.words as f64 * 60.0 / TYPING_WORDS_PER_MIN - sum.audio_secs).max(0.0).round() as u64
}

/// Interpolates between the two nearest values, so a handful of dictations already gives a steady number.
fn percentile(values: &[f32], share: f32) -> Option<f32> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let position = sorted.len().checked_sub(1)? as f32 * share;
    let (low, high) = (sorted[position.floor() as usize], sorted[position.ceil() as usize]);
    Some(low + (high - low) * position.fract())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::attempts::{AttemptEnd, AttemptStatus};
    use crate::data::days::tests::{cairo, utc};
    use crate::data::testing::save_ok;
    use crate::data::RowStatus;
    use crate::orchestrator::SaveRow;
    use crate::types::{JobId, Route, Transcript, Usage};
    use serde_json::json;

    /// `words` words said in `secs` seconds, on screen after `ms`.
    fn dictate(history: &mut History, id: JobId, ts: i64, words: usize, secs: f32, ms: f32) {
        dictate_with(history, id, ts, words, secs, ms, ("gemini-live", "gemini-transcribe-live-1"));
    }

    fn dictate_with(history: &mut History, id: JobId, ts: i64, words: usize, secs: f32, ms: f32, route: (&str, &str)) {
        let route = Route { engine: route.0.into(), model: route.1.into(), ..Route::default() };
        let save = SaveRow {
            transcript: Some(Transcript { route, ..Transcript::default() }),
            audio_secs: Some(secs),
            total_ms: Some(ms),
            ..save_ok(id, &"كلمة ".repeat(words))
        };
        history.merge(&save, ts as f64, true).unwrap();
    }

    #[test]
    fn an_empty_history_gives_zeros_in_the_documented_shape() {
        let history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 11) as f64;
        let stats = serde_json::to_value(history.stats_home(now, &cairo).unwrap()).unwrap();
        assert_eq!(stats["today"], json!({"dictations": 0, "words": 0, "audio_secs": 0, "saved_secs": 0}));
        assert_eq!(stats["total"], json!({"dictations": 0, "words": 0, "saved_secs": 0}));
        assert_eq!(stats["latency"], json!({"last_ms": null, "p50": null, "p90": null, "recent": []}));
        assert_eq!((&stats["streak_days"], &stats["last"], &stats["pending"]), (&json!(0), &json!(null), &json!(0)));
        let days = stats["days"].as_array().unwrap();
        assert_eq!(days.len(), 14);
        assert_eq!(days[0], json!({"day": "2026-12-10", "dictations": 0, "words": 0}));
        assert_eq!(days[13]["day"], "2026-12-23");

        let usage = history.stats_usage(Period::Today, now, &cairo, &Settings::default()).unwrap();
        let usage = serde_json::to_value(usage).unwrap();
        assert_eq!(usage["rows"], json!([]));
        assert_eq!(usage["days"].as_array().unwrap().len(), 1);
        assert_eq!(usage["total_paid_cost_usd"], 0.0);
    }

    #[test]
    fn today_starts_at_local_midnight() {
        let mut history = History::open_in_memory().unwrap();
        let midnight = utc(2026, 12, 22, 22); // 00:00 on the 23rd in Cairo
        dictate(&mut history, 1, midnight - 1, 10, 5.0, 400.0);
        dictate(&mut history, 2, midnight, 600, 300.0, 500.0);
        dictate(&mut history, 3, midnight + 80_000, 240, 110.0, 600.0);
        let stats = history.stats_home((midnight + 80_001) as f64, &cairo).unwrap();
        // The example of docs/BRIDGE.md: 840 words typed at 40 a minute take 1260 s.
        assert_eq!(stats.today, TodayStats { dictations: 2, words: 840, audio_secs: 410, saved_secs: 850 });
        assert_eq!((stats.total.dictations, stats.total.words, stats.total.saved_secs), (3, 850, 860));
        assert_eq!(stats.days[12], DayStats { day: "2026-12-22".into(), dictations: 1, words: 10 });
        assert_eq!(stats.days[13], DayStats { day: "2026-12-23".into(), dictations: 2, words: 840 });
        assert_eq!(stats.last.unwrap().id, 3);
    }

    #[test]
    fn talking_slowly_never_shows_negative_savings() {
        let mut history = History::open_in_memory().unwrap();
        dictate(&mut history, 1, 100, 1, 60.0, 1.0);
        assert_eq!(history.stats_home(100.0, &|_| 0).unwrap().today.saved_secs, 0);
    }

    #[test]
    fn the_streak_counts_days_in_a_row_also_across_clock_changes() {
        let mut history = History::open_in_memory().unwrap();
        // One dictation at 00:30 local time each day around the end of summer time, 26 October to 2 November.
        for (i, day) in (0..8).enumerate() {
            let offset = if day < 4 { 3 } else { 2 };
            let ts = utc(2026, 10, 26, 0) + day * 86_400 + 1_800 - offset * 3600;
            dictate(&mut history, i as JobId + 1, ts, 1, 1.0, 1.0);
        }
        let streak = |now: i64| history.stats_home(now as f64, &cairo).unwrap().streak_days;
        assert_eq!(streak(utc(2026, 11, 2, 12)), 8);
        assert_eq!(streak(utc(2026, 11, 3, 12)), 8, "today is not over yet");
        assert_eq!(streak(utc(2026, 11, 4, 12)), 0);
        assert_eq!(streak(utc(2026, 10, 30, 12)), 5);
    }

    #[test]
    fn failed_and_empty_dictations_do_not_count() {
        let mut history = History::open_in_memory().unwrap();
        dictate(&mut history, 1, 100, 5, 2.0, 400.0);
        for (id, status) in [(2, RowStatus::Failed), (3, RowStatus::Empty), (4, RowStatus::Cancelled), (5, RowStatus::Pending)] {
            let save = SaveRow { id, status: Some(status), audio_secs: Some(100.0), total_ms: Some(9_999.0), ..SaveRow::default() };
            history.merge(&save, 101.0, true).unwrap();
        }
        let stats = history.stats_home(102.0, &|_| 0).unwrap();
        assert_eq!((stats.today.dictations, stats.today.audio_secs, stats.pending), (1, 2, 1));
        assert_eq!(stats.latency.recent, [400.0]);
        assert_eq!(stats.last.unwrap().id, 1, "a failure does not blank the last dictation");
    }

    #[test]
    fn latency_covers_the_last_30_oldest_first() {
        let mut history = History::open_in_memory().unwrap();
        for id in 1..=40 {
            dictate(&mut history, id, 100, 1, 1.0, id as f32 * 10.0);
        }
        let latency = history.stats_home(100.0, &|_| 0).unwrap().latency;
        assert_eq!((latency.recent.len(), latency.recent[0], latency.last_ms), (30, 110.0, Some(400.0)));
        assert_eq!((latency.p50, latency.p90), (Some(255.0), Some(371.0)));
    }

    #[test]
    fn percentiles_of_few_values() {
        assert_eq!(percentile(&[], 0.5), None);
        assert_eq!(percentile(&[7.0], 0.9), Some(7.0));
        assert_eq!(percentile(&[300.0, 100.0, 200.0], 0.5), Some(200.0));
        assert_eq!(percentile(&[100.0, 200.0], 0.9), Some(190.0));
    }

    fn request(history: &mut History, ts: i64, route: (&str, &str), status: AttemptStatus, usage: Usage) {
        let end = AttemptEnd { status, usage, error: None, first_ms: None, final_ms: None };
        history.attempt_ended(ts as f64, 1, route.0, route.1, 60.0, &end).unwrap();
    }

    #[test]
    fn usage_shows_requests_words_speed_and_price_per_model() {
        let mut history = History::open_in_memory().unwrap();
        let now = utc(2026, 12, 23, 11);
        let live = ("gemini-live", "gemini-transcribe-live-1");
        let clip = ("gemini-clip", "gemini-transcribe-1");
        let groq = ("groq", "whisper-large-v3-turbo");
        let tokens = Usage { audio_tokens: 1_500, text_tokens: 0, out_tokens: 175 };
        request(&mut history, now, live, AttemptStatus::Ok, tokens);
        request(&mut history, now, live, AttemptStatus::Ok, Usage::default());
        request(&mut history, now, live, AttemptStatus::Failed, Usage::default());
        request(&mut history, now, clip, AttemptStatus::RateLimited, Usage::default());
        request(&mut history, now, clip, AttemptStatus::Cancelled, Usage::default());
        request(&mut history, now, groq, AttemptStatus::Ok, Usage::default());
        request(&mut history, now - 8 * 86_400, groq, AttemptStatus::Ok, Usage::default());
        dictate_with(&mut history, 1, now, 10, 60.0, 400.0, live);
        dictate_with(&mut history, 2, now, 20, 60.0, 500.0, live);
        dictate_with(&mut history, 3, now, 30, 45.0, 900.0, ("local", "whisper-small"));

        let stats = history.stats_usage(Period::Week, now as f64, &cairo, &Settings::default()).unwrap();
        let row = |engine: &str| stats.rows.iter().find(|row| row.engine == engine).unwrap();
        let got = row("gemini-live");
        assert_eq!((got.ok, got.failed, got.audio_secs, got.tokens, got.words), (2, 1, 120, 1_675, 30));
        assert_eq!((got.p50, got.p90), (Some(450.0), Some(490.0)));
        // A counted minute ($0.0064) and one without token numbers (only its sound, $0.00375).
        assert!((got.paid_cost_usd - (0.006_375 + 0.003_75)).abs() < 1e-9, "{}", got.paid_cost_usd);
        assert_eq!((row("gemini-clip").ok, row("gemini-clip").failed, row("gemini-clip").audio_secs), (0, 1, 0));
        assert_eq!(row("groq").ok, 1, "last week's request is outside the period");
        assert!((row("groq").paid_cost_usd - 0.04 / 60.0).abs() < 1e-9);
        let local = row("local");
        assert_eq!((local.ok, local.words, local.audio_secs, local.paid_cost_usd), (1, 30, 45, 0.0));
        assert_eq!(stats.days.len(), 7);
        assert_eq!((stats.days[6].dictations, stats.days[6].words), (3, 60));
        let sum: f64 = stats.rows.iter().map(|row| row.paid_cost_usd).sum();
        assert_eq!(stats.total_paid_cost_usd, sum);

        let month = history.stats_usage(Period::Month, now as f64, &cairo, &Settings::default()).unwrap();
        assert_eq!(month.rows.iter().find(|row| row.engine == "groq").unwrap().ok, 2);
        assert_eq!(month.days.len(), 30);
    }

    #[test]
    fn own_prices_from_kalam_1_are_used() {
        let mut settings = Settings::default();
        settings.extra.insert("prices".into(), json!({"gemini-3.5-flash-lite": {"audio": 1.0, "out": "x"}}));
        let price = price_of("gemini-3.5-flash-lite", &settings);
        assert_eq!((price.audio, price.text, price.out), (1.0, 0.30, 2.50));
        assert_eq!(price_of("unknown", &settings), Price::default());
    }

    #[test]
    fn periods_use_the_names_of_the_page() {
        for (name, period) in [("today", Period::Today), ("7d", Period::Week), ("30d", Period::Month)] {
            assert_eq!(serde_json::from_value::<Period>(json!(name)).unwrap(), period);
        }
    }
}
