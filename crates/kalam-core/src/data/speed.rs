//! Speed promises, measured on a history of 100,000 dictations. Run with:
//! cargo test --release -p kalam-core -- --ignored --nocapture speed
use super::attempts::{AttemptEnd, AttemptStatus};
use super::audio_store::AudioStore;
use super::testing::{save_ok, speech, TempDir};
use super::{opus, Filter, History, ListQuery, Period, RowStatus};
use crate::orchestrator::SaveRow;
use crate::settings::Settings;
use crate::types::*;
use std::path::Path;
use std::time::{Duration, Instant};

const ROWS: u64 = 100_000;
const DAY: f64 = 86_400.0;
/// 250 dictations a day, every day, for more than a year.
const PER_DAY: f64 = 250.0;
const NOW: f64 = 1_798_000_000.0;
const WORDS: [&str; 16] = [
    "بكره", "عندنا", "meeting", "مع", "العميل", "عشان", "نراجع", "الـ", "invoice", "والـ", "report", "قبل", "المعاد",
    "please", "review", "دلوقتي",
];

fn text(id: u64) -> String {
    (0..10 + id % 50).map(|n| WORDS[((id * 7 + n * n + n) % 16) as usize]).collect::<Vec<_>>().join(" ")
}

fn when(id: u64) -> f64 {
    NOW - (ROWS - id) as f64 * DAY / PER_DAY
}

fn fill(path: &Path) {
    let mut history = History::open(path).unwrap();
    // One transaction and no waiting for the disk: this part is not what is measured.
    history.db.pragma_update(None, "synchronous", "OFF").unwrap();
    let route = Route { engine: "gemini-live".into(), model: "gemini-transcribe-live-1".into(), live: true, backup: false };
    let usage = Usage { audio_tokens: 250, text_tokens: 0, out_tokens: 40 };
    for id in 1..=ROWS {
        let status = if id % 40 == 0 { RowStatus::Failed } else { RowStatus::Ok };
        let transcript = Transcript { route: route.clone(), usage, final_ms: 400.0, ..Transcript::default() };
        let save = SaveRow {
            status: Some(status),
            transcript: Some(transcript),
            audio_secs: Some(10.0),
            total_ms: Some(400.0 + (id % 500) as f32),
            outcome: Some(InsertOutcome::Verified),
            ..save_ok(id, &text(id))
        };
        history.merge(&save, when(id), true).unwrap();
        let end = AttemptEnd { status: AttemptStatus::Ok, usage, error: None, first_ms: Some(200.0), final_ms: Some(400.0) };
        history.attempt_ended(when(id), id, &route.engine, &route.model, 10.0, &end).unwrap();
    }
}

/// The best of 9 runs decides: the others only show how busy the computer was.
fn measure<T>(name: &str, limit_ms: f64, mut action: impl FnMut() -> T) {
    let mut times: Vec<f64> = (0..9)
        .map(|_| {
            let start = Instant::now();
            action();
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!("{name:<44} best {:8.2} ms   median {:8.2} ms   limit {limit_ms} ms", times[0], times[4]);
    assert!(times[0] < limit_ms, "{name} takes {} ms", times[0]);
}

#[test]
#[ignore = "measures speed, needs --release"]
fn speed_of_the_codec() {
    let pcm = speech(60.0);
    measure("encode 60 s of speech", 250.0, || opus::encode(&pcm).unwrap());
    let ogg = opus::encode(&pcm).unwrap();
    measure("decode 60 s of speech", 150.0, || opus::decode(&ogg).unwrap());
    let mut store = AudioStore::open(TempDir::new().path()).unwrap();
    store.start(1).unwrap();
    measure("append one second while recording", 10.0, || store.append(1, &pcm[..16_000]).unwrap());
}

#[test]
#[ignore = "measures speed, needs --release"]
fn speed_of_100_000_rows() {
    let dir = TempDir::new();
    let path = dir.join("kalam.db");
    fill(&path);
    println!("file: {} MB", std::fs::metadata(&path).unwrap().len() / 1_000_000);

    measure("open", 50.0, || History::open(&path).unwrap());
    let mut history = History::open(&path).unwrap();
    let list = |search: &str, before: Option<u64>, filter: Filter| {
        let query = ListQuery { search: search.into(), before, limit: 50, filter };
        history.list(&query).unwrap().rows.len()
    };
    measure("list: newest page", 5.0, || list("", None, Filter::All));
    measure("list: a page in the middle", 5.0, || list("", Some(ROWS / 2), Filter::All));
    measure("list: failed only", 5.0, || list("", None, Filter::Failed));
    measure("search: common word", 5.0, || list("invoice", None, Filter::All));
    measure("search: two letters", 5.0, || list("مع", None, Filter::All));
    measure("search: one letter", 5.0, || list("ر", None, Filter::All));
    measure("search: not there, whole history read", 100.0, || list("قاموس", None, Filter::All));
    measure("search: not there, two letters", 100.0, || list("zq", None, Filter::All));
    let cairo = |_: i64| 2 * 3600;
    measure("stats.home", 20.0, || history.stats_home(NOW, &cairo).unwrap());
    let settings = Settings::default();
    measure("stats.usage today", 20.0, || history.stats_usage(Period::Today, NOW, &cairo, &settings).unwrap());
    measure("stats.usage 30 days (7,500 dictations)", 20.0, || history.stats_usage(Period::Month, NOW, &cairo, &settings).unwrap());
    measure("limits", 5.0, || history.limits(NOW, &settings).unwrap());

    let mut id = ROWS;
    measure("save a dictation", 10.0, || {
        id += 1;
        history.merge(&save_ok(id, "بكره عندنا meeting"), NOW, true).unwrap()
    });
    measure("delete a dictation", 30.0, || {
        id -= 1;
        history.delete(id).unwrap()
    });
    let start = Instant::now();
    history.clear(&[]).unwrap();
    println!("clear all: {:?}", start.elapsed());
    assert!(start.elapsed() < Duration::from_secs(5));
}
