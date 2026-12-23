//! Who is asked, when, and whose answer counts.
mod common;
use common::*;
use kalam_core::data::AttemptStatus;
use kalam_core::settings::Dialect;
use kalam_core::{FailReason, Frame, JobId};
use kalam_engine::local::{LocalEngine, LocalError, LocalOptions, LocalReply, LocalText, OnPartial};
use kalam_engine::mock::{ClipPlan, End, Greeting, LivePlan, MockServer};
use kalam_engine::{ids, EngineEvent, LocalModelState};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const EVERYONE: [&str; 3] = ["gemini", "elevenlabs", "groq"];

fn live_stalls() -> LivePlan {
    LivePlan { end: End::Stall, ..LivePlan::default() }
}

fn no_live() -> LivePlan {
    LivePlan { greeting: Greeting::Close(1011, "Internal error encountered.".into()), ..LivePlan::default() }
}

fn when(rig: &Rig, model: &str) -> Instant {
    rig.mock.seen().iter().find(|s| s.model == model).unwrap_or_else(|| panic!("{model} was never asked")).at
}

#[test]
fn a_silent_live_engine_is_backed_up_after_a_second() {
    let rig = Rig::new(&EVERYONE);
    rig.mock.live(live_stalls());
    rig.begin(1, SMART);
    rig.talk(1, &speech(1.0));
    let up = Instant::now();
    rig.engine.finish(1, 1.0);
    let done = rig.end_of(1).unwrap();
    assert_eq!((done.route.engine.as_str(), done.route.live, done.route.backup), (ids::GEMINI_CLIP, false, true));
    let waited = when(&rig, CLIP) - up;
    assert!((ms(880)..ms(1_010)).contains(&waited), "{waited:?}");
    assert!(rig.has(|e| matches!(e, EngineEvent::Status { id: 1, backup: true })));
    let both = [(CLIP.to_string(), AttemptStatus::Ok), (LIVE.to_string(), AttemptStatus::Cancelled)];
    assert_eq!(rig.attempts(1), both);
    rig.wait_until(ms(1_000), "the loser's socket to close", |r| r.mock.open_live_sockets() <= 1);
}

#[test]
fn every_silent_engine_is_followed_by_another_model() {
    let rig = Rig::new(&EVERYONE);
    rig.mock.live(live_stalls());
    for model in [CLIP, SCRIBE, FLASH, FLASH_2] {
        rig.mock.clip(model, ClipPlan::stalls());
    }
    let start = Instant::now();
    let done = rig.dictate(1, SMART).unwrap();
    assert_eq!(done.route.engine, ids::GROQ);
    assert!(start.elapsed() < ms(4_300), "{:?}", start.elapsed());
    assert_eq!(rig.asked(), [LIVE, CLIP, SCRIBE, FLASH, FLASH_2, WHISPER], "each model once");
    // The losers are really called off, not just ignored.
    rig.wait_until(ms(1_000), "four abandoned requests", |r| r.mock.abandoned() == 4);
    rig.listen(ms(50));
    assert_eq!((rig.open_attempts(), rig.ends_of(1)), (0, 1));
}

#[test]
fn a_faster_live_answer_beats_a_backup_under_way() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { final_ms: 1_200, ..LivePlan::default() });
    rig.mock.clip(CLIP, ClipPlan { latency_ms: 1_500, ..ClipPlan::says("too late") });
    let done = rig.dictate(1, SMART).unwrap();
    assert_eq!((done.route.engine.as_str(), done.route.live, done.route.backup), (ids::GEMINI_LIVE, true, true));
    rig.wait_until(ms(1_000), "the backup to be called off", |r| r.mock.abandoned() == 1);
    rig.listen(ms(600));
    assert_eq!(rig.ends_of(1), 1);
}

#[test]
fn a_wrong_looking_answer_goes_to_another_engine_at_once() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { text: Some("INVENTED".into()), ..LivePlan::default() });
    rig.mock.clip(CLIP, ClipPlan::says("INVENTED too"));
    rig.mock.clip(FLASH, ClipPlan::says("what was said"));
    let start = Instant::now();
    let done = rig.dictate(1, SMART).unwrap();
    assert_eq!((done.text.as_str(), done.route.model.as_str()), ("what was said", FLASH));
    assert!(done.literal.is_some(), "the live words were complete");
    assert!(start.elapsed() < ms(1_200), "{:?}", start.elapsed());
}

#[test]
fn the_literal_words_are_better_than_nothing() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { literal: "all the words".into(), text: Some("INVENTED".into()), ..LivePlan::default() });
    for model in [CLIP, FLASH, FLASH_2] {
        rig.mock.clip(model, fails(503));
    }
    let done = rig.dictate(1, SMART).unwrap();
    assert_eq!((done.text.as_str(), done.route.engine.as_str()), ("all the words", ids::GEMINI_LIVE));
}

#[test]
fn if_everybody_invents_nothing_is_typed() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { text: Some("INVENTED".into()), literal: "INVENTED".into(), ..LivePlan::default() });
    rig.mock.clip(CLIP, ClipPlan::says("INVENTED"));
    rig.mock.clip(FLASH, ClipPlan::says("INVENTED"));
    assert_eq!(rig.dictate(1, SMART), Err(FailReason::Rejected("invented".into())));
}

#[test]
fn a_daily_limit_silences_a_model_and_teaches_the_real_numbers() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(no_live());
    rig.mock.clip(CLIP, ClipPlan::over_quota(true, 20));
    assert_eq!(rig.dictate(1, SMART).unwrap().route.model, FLASH);
    assert!(rig.has(|e| matches!(e, EngineEvent::QuotaLearned { model, rpd: Some(300), .. } if model == CLIP)));
    assert!(rig.attempts(1).contains(&(CLIP.to_string(), AttemptStatus::RateLimited)));
    rig.dictate(2, SMART).unwrap();
    assert_eq!(rig.asked().iter().filter(|m| *m == CLIP).count(), 1, "not asked again today");
    let health = rig.log.borrow().iter().rev().find_map(|(_, e)| match e {
        EngineEvent::Health(rows) => rows.iter().find(|r| r.engine == ids::GEMINI_CLIP).cloned(),
        _ => None,
    });
    let health = health.unwrap();
    assert!(health.cooldown_secs > 20 && health.last_error.unwrap().starts_with("daily limit"));
}

#[test]
fn a_minute_limit_ends_when_google_says() {
    let rig = Rig::with(&["gemini"], tuning(), None, |c| c.settings.engine_order = vec![ids::GEMINI_CLIP.into()]);
    rig.mock.next_clip(CLIP, ClipPlan::over_quota(false, 1));
    assert_eq!(rig.dictate(1, SMART), Err(FailReason::RateLimited(1)));
    assert!(matches!(rig.dictate(2, SMART), Err(FailReason::RateLimited(_))), "nobody is asked for nothing");
    assert_eq!(rig.asked().len(), 1);
    std::thread::sleep(ms(1_100));
    assert!(rig.dictate(3, SMART).is_ok());
}

#[test]
fn a_retired_model_is_skipped_for_good() {
    const STAND_IN: &str = "gemini-3.5-transcribe-live";
    // The refusal comes while the user talks, or after key-up.
    for talks in [true, false] {
        let rig = Rig::new(&["gemini"]);
        rig.mock.live(LivePlan { greeting: Greeting::Retired(LIVE.into()), ..LivePlan::default() });
        rig.begin(1, SMART);
        if talks {
            rig.talk(1, &speech(0.6));
        } else {
            rig.push(1, &speech(0.6));
        }
        rig.engine.finish(1, 0.6);
        let first = rig.end_of(1).unwrap();
        if talks {
            assert_eq!((first.route.model.as_str(), first.route.live), (STAND_IN, true), "it takes over at once");
        }
        let second = rig.dictate(2, SMART).unwrap();
        assert_eq!((second.route.model.as_str(), second.route.live), (STAND_IN, true));
    }
}

#[test]
fn a_bad_key_is_said_once_and_a_new_one_works_at_once() {
    let rig = Rig::with(&["gemini"], tuning(), None, |c| {
        c.keys.0.insert("gemini".into(), "wrong".into());
    });
    assert_eq!(rig.dictate(1, SMART), Err(FailReason::BadApiKey));
    assert_eq!(rig.dictate(2, SMART), Err(FailReason::BadApiKey));
    rig.engine.configure(rig.mock.config(&["gemini"]));
    assert!(rig.dictate(3, SMART).unwrap().route.live);
    let none = Rig::new(&[]);
    assert_eq!(none.dictate(1, SMART), Err(FailReason::NoApiKey));
}

#[test]
fn split_parts_are_put_together_and_a_cut_answer_does_not_count() {
    let rig = Rig::with(&["gemini"], tuning(), None, |c| c.settings.engine_order = vec![ids::GEMINI_CLIP.into(), ids::GEMINI_FLASH.into()]);
    rig.mock.next_clip(CLIP, ClipPlan { parts: ["عندنا", "meeting", "بكرة"].map(String::from).to_vec(), ..ClipPlan::default() });
    let done = rig.dictate(1, SMART).unwrap();
    assert_eq!((done.text.as_str(), done.usage.audio_tokens, done.route.backup), ("عندنا meeting بكرة", 100, false));
    for (id, finish) in [(2, Some("MAX_TOKENS")), (3, Some("SAFETY")), (4, None)] {
        rig.mock.next_clip(CLIP, ClipPlan { finish: finish.map(String::from), ..ClipPlan::says("half of") });
        assert_eq!(rig.dictate(id, SMART).unwrap().route.model, FLASH, "{finish:?}");
    }
}

#[test]
fn unicode_line_separators_and_thinking_settings_do_not_break_flash() {
    let rig = Rig::with(&["gemini"], tuning(), None, |c| c.settings.engine_order = vec![ids::GEMINI_FLASH.into()]);
    let text = "first\u{2028}second\u{2029}third\u{85}fourth, and more to have several pieces";
    rig.mock.clip(FLASH, ClipPlan { hates_thinking_config: true, ..ClipPlan::says(text) });
    assert_eq!(rig.dictate(1, SMART).unwrap().text, text);
    let asked = rig.asked().len();
    rig.dictate(2, SMART).unwrap();
    assert_eq!(rig.asked().len(), asked + 1, "the way that works is remembered");
    let body = rig.mock.seen().pop().unwrap().body;
    assert_eq!(body["systemInstruction"]["parts"][0]["text"], "PROMPT");
    assert!(rig.interims(1).len() > 1, "streamed");
}

#[test]
fn a_slow_drip_does_not_hold_anybody_up() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(no_live());
    rig.mock.clip(CLIP, ClipPlan { drip_ms: Some(500), latency_ms: 1, ..ClipPlan::default() });
    let start = Instant::now();
    assert_eq!(rig.dictate(1, SMART).unwrap().route.model, FLASH);
    assert!(start.elapsed() < ms(1_800), "{:?}", start.elapsed());
}

#[test]
fn the_second_company_gets_what_its_service_wants() {
    let rig = Rig::with(&["elevenlabs", "groq"], tuning(), None, |c| c.settings.engine_order = vec![ids::ELEVENLABS.into(), ids::GROQ.into()]);
    assert_eq!(rig.dictate(1, SMART).unwrap().route.model, SCRIBE);
    rig.dictate(2, EXACT).unwrap();
    rig.mock.clip(SCRIBE, fails(500));
    assert_eq!(rig.dictate(3, SMART).unwrap().route.model, WHISPER);
    let seen = rig.mock.seen();
    let expected = serde_json::json!({"model_id": "scribe_v3", "language_code": "ar", "secondary_language_codes": "en",
        "file_format": "pcm_s16le_16", "no_verbatim": "true", "tag_audio_events": "false", "timestamps_granularity": "none", "temperature": "0"});
    assert_eq!(seen[0].body, expected);
    assert_eq!(seen[1].body["no_verbatim"], "false");
    assert_eq!(seen[3].body, serde_json::json!({"model": WHISPER, "temperature": "0", "response_format": "json"}));
    assert!(seen.iter().all(|s| (s.audio_secs - 1.5).abs() < 0.03));
}

#[test]
fn whisper_can_be_tidied_up_if_the_user_wants_that() {
    let rig = Rig::with(&["groq"], tuning(), None, |c| {
        c.settings.extra.insert("groq_cleanup".into(), true.into());
        c.settings.dialect = Dialect::Auto;
    });
    rig.mock.clip(WHISPER, ClipPlan::says("um raw"));
    rig.mock.clip("openai/gpt-oss-20b", ClipPlan::says("Clean."));
    assert_eq!(rig.dictate(1, SMART).unwrap().text, "Clean.");
    rig.mock.clip("openai/gpt-oss-20b", ClipPlan::stalls());
    assert_eq!(rig.dictate(2, SMART).unwrap().text, "um raw");
    assert_eq!(rig.dictate(3, EXACT).unwrap().text, "um raw");
}

#[test]
fn rewrite_polishes_the_live_text_and_never_loses_it() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { literal: "امم raw words".into(), text: Some("raw words".into()), ..LivePlan::default() });
    rig.mock.clip(FLASH, ClipPlan::says("Polished words."));
    let done = rig.dictate(1, REWRITE).unwrap();
    assert_eq!((done.text.as_str(), done.literal.as_deref(), done.route.live), ("Polished words.", Some("امم raw words"), true));
    let pass = rig.mock.seen().pop().unwrap();
    assert!(pass.audio_secs == 0.0 && pass.body["contents"][0]["parts"][0]["text"].as_str().unwrap().contains("raw words"));
    // A silent model is followed by the other one, then the text stays as it is.
    rig.mock.clip(FLASH, ClipPlan::stalls());
    rig.mock.clip(FLASH_2, ClipPlan::says("Polished later."));
    assert_eq!(rig.dictate(2, REWRITE).unwrap().text, "Polished later.");
    rig.mock.clip(FLASH, ClipPlan::says("INVENTED"));
    rig.mock.clip(FLASH_2, fails(503));
    assert_eq!(rig.dictate(3, REWRITE).unwrap().text, "raw words");
}

/// Windows knocks three more times, every 500 ms, before it believes that a port of this very PC is closed. A PC without
/// internet does not have that delay: there is no way to the address at all.
const REFUSAL: Duration = Duration::from_millis(if cfg!(windows) { 2_100 } else { 0 });

#[test]
fn a_network_that_dies_under_the_open_connection_counts_as_offline() {
    let rig = Rig::new(&["gemini"]);
    rig.wait_for_spare();
    rig.mock.listen(false);
    rig.mock.black_hole(true);
    rig.begin(1, SMART);
    rig.push(1, &speech(1.0));
    rig.engine.finish(1, 1.0);
    assert_eq!(rig.end_of(1), Err(FailReason::Offline));
    rig.mock.black_hole(false);
    rig.mock.listen(true);
    rig.wait_for(ms(5_000), |e| matches!(e, EngineEvent::NetworkBack).then_some(())).expect("told that it is back");
}

#[test]
fn without_a_network_the_failure_is_immediate() {
    // Nothing can be connected to port 0; every system says so at once.
    let rig = Rig::with(&EVERYONE, tuning(), None, |c| {
        let e = &mut c.endpoints;
        for address in [&mut e.gemini_https, &mut e.elevenlabs_https, &mut e.groq_https] {
            *address = "http://127.0.0.1:0".into();
        }
        e.gemini_wss = "ws://127.0.0.1:0".into();
    });
    for id in [1, 2] {
        rig.begin(id, SMART);
        rig.push(id, &speech(1.0));
        std::thread::sleep(ms(300));
        let up = Instant::now();
        rig.engine.finish(id, 1.0);
        assert_eq!(rig.end_of(id), Err(FailReason::Offline));
        assert!(up.elapsed() < ms(300), "{:?}", up.elapsed());
    }
}

#[test]
fn the_return_of_the_network_is_reported_once() {
    let rig = Rig::new(&EVERYONE);
    rig.wait_for_spare();
    rig.dictate(1, SMART).unwrap();
    rig.mock.listen(false);
    std::thread::sleep(ms(50));
    rig.engine.refresh_connections();
    std::thread::sleep(ms(50));
    for id in [2, 3] {
        rig.begin(id, SMART);
        rig.push(id, &speech(1.0));
        std::thread::sleep(REFUSAL + ms(300));
        let up = Instant::now();
        rig.engine.finish(id, 1.0);
        assert_eq!(rig.end_of(id), Err(FailReason::Offline));
        assert!(up.elapsed() < REFUSAL * 3 + ms(300), "{:?}", up.elapsed());
    }
    rig.listen(ms(300));
    assert!(!rig.has(|e| matches!(e, EngineEvent::NetworkBack)));
    rig.mock.listen(true);
    assert!(rig.wait_for(REFUSAL + ms(4_000), |e| matches!(e, EngineEvent::NetworkBack).then_some(())).is_some());
    assert!(rig.dictate(4, SMART).unwrap().route.live);
    let back = rig.log.borrow().iter().filter(|(_, e)| matches!(e, EngineEvent::NetworkBack)).count();
    assert_eq!(back, 1);
}

#[test]
fn a_network_that_swallows_everything_ends_in_a_failure_with_a_deadline() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.black_hole(true);
    rig.engine.refresh_connections();
    let start = Instant::now();
    let failed = rig.dictate(1, SMART).unwrap_err();
    assert_eq!(failed, FailReason::Timeout);
    assert!(start.elapsed() < ms(8_600), "{:?}", start.elapsed());
    rig.mock.black_hole(false);
    rig.engine.refresh_connections();
    std::thread::sleep(ms(100));
    assert!(rig.dictate(2, SMART).is_ok());
}

#[test]
fn a_saved_recording_is_sent_in_pieces_and_comes_back_in_order() {
    let mut tuning = tuning();
    (tuning.cut_after, tuning.cut_at) = (ms(3_000), ms(5_000));
    let rig = Rig::with(&["gemini"], tuning, None, |_| {});
    for (latency_ms, text) in [(300, "one"), (100, "two"), (10, "three"), (10, "four")] {
        rig.mock.next_clip(CLIP, ClipPlan { latency_ms, ..ClipPlan::says(text) });
    }
    let piece = [speech(3.1), silence(0.5)].concat();
    let pcm = Arc::new([piece.clone(), piece.clone(), piece, speech(1.0)].concat());
    rig.engine.transcribe_clip(spec(1, SMART), pcm, 9.0);
    let done = rig.end_of(1).unwrap();
    assert_eq!(done.text.split(' ').count(), 4);
    assert!(!done.route.live && !done.route.backup);
    let sound: f32 = rig.mock.seen().iter().map(|s| s.audio_secs).sum();
    assert!((sound - 11.8).abs() < 0.1, "{sound}");
}

#[test]
fn asked_again_about_a_recording_another_model_goes_first() {
    let rig = Rig::new(&["gemini"]);
    rig.engine.transcribe_clip(spec(1, SMART), Arc::new(speech(1.0)), 1.0);
    assert_eq!(rig.end_of(1).unwrap().route.model, CLIP);
    rig.engine.transcribe_clip(spec(1, EXACT), Arc::new(speech(1.0)), 1.0);
    let second = rig.wait_for(ms(3_000), |e| match e {
        EngineEvent::Final { result, .. } => Some(result.route.model.clone()),
        _ => None,
    });
    assert_eq!(second.unwrap(), FLASH);
    // The live engine is the last resort for a recording.
    for model in [CLIP, FLASH, FLASH_2] {
        rig.mock.clip(model, fails(503));
    }
    rig.engine.transcribe_clip(spec(2, SMART), Arc::new(speech(2.0)), 2.0);
    assert_eq!(rig.end_of(2).unwrap().route.model, LIVE);
    rig.assert_clean();
}

#[test]
fn keys_are_tested_without_using_quota() {
    let rig = Rig::new(&["gemini"]);
    for (service, key, good) in [("gemini", "", true), ("gemini", "x", false), ("groq", "", false), ("groq", "x", false), ("elevenlabs", "mock-key", true)] {
        rig.engine.test_key(service, key);
        let (ok, message) = rig
            .wait_for(ms(3_000), |e| match e {
                EngineEvent::KeyTest { engine, ok, message, .. } if engine == service => Some((*ok, message.clone())),
                _ => None,
            })
            .unwrap();
        assert_eq!(ok, good, "{service} {key}: {message}");
    }
    assert!(rig.asked().is_empty());
}

#[test]
fn two_dictations_at_once_do_not_mix() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.next_live(LivePlan { literal: "first".into(), final_ms: 600, ..LivePlan::default() });
    rig.mock.next_live(LivePlan { literal: "second".into(), final_ms: 50, ..LivePlan::default() });
    rig.begin(1, SMART);
    rig.push(1, &speech(1.0));
    rig.wait_until(ms(1_000), "the first setup", |r| r.mock.seen().len() == 1);
    rig.engine.finish(1, 1.0);
    rig.begin(2, SMART);
    rig.push(2, &speech(0.5));
    rig.engine.finish(2, 0.5);
    let mut texts = BTreeMap::new();
    while texts.len() < 2 {
        let (id, text) = rig.wait_for(ms(5_000), |e| match e {
            EngineEvent::Final { id, result } => Some((*id, result.text.clone())),
            _ => None,
        }).unwrap();
        texts.insert(id, text);
    }
    assert_eq!(texts, BTreeMap::from([(1, "first".to_string()), (2, "second".to_string())]));
}

#[test]
fn a_crash_in_one_dictation_ends_in_a_failure_and_the_engine_goes_on() {
    let mut tuning = tuning();
    tuning.check = |text, _, _, _, _| {
        assert!(!text.contains("BOOM"), "on purpose");
        kalam_core::text::Verdict::Good
    };
    let rig = Rig::with(&["gemini"], tuning, None, |_| {});
    rig.mock.next_live(LivePlan { text: Some("BOOM".into()), ..LivePlan::default() });
    assert!(matches!(rig.dictate(1, SMART), Err(FailReason::Internal(_))));
    assert!(rig.dictate(2, SMART).is_ok());
}

/// Answers "offline words" after it was asked.
#[derive(Default)]
struct FakeLocal {
    missing: AtomicBool,
    log: Mutex<Vec<String>>,
    heard: Mutex<usize>,
}

impl FakeLocal {
    fn note(&self, what: impl Into<String>) {
        self.log.lock().unwrap().push(what.into());
    }

    fn reply(&self) -> LocalReply {
        let (sender, reply) = oneshot::channel();
        let _ = sender.send(Ok::<_, LocalError>(LocalText { text: "offline words".into(), ..LocalText::default() }));
        reply
    }
}

impl LocalEngine for FakeLocal {
    fn available(&self) -> bool {
        !self.missing.load(Ordering::SeqCst)
    }
    fn state(&self) -> LocalModelState {
        LocalModelState::Ready
    }
    fn warm(&self) {}
    fn begin(&self, id: JobId, _: LocalOptions, on_partial: Option<OnPartial>) {
        self.note(format!("begin {id}"));
        if let Some(tell) = on_partial {
            tell("offline");
        }
    }
    fn push(&self, _: JobId, frame: Frame) {
        *self.heard.lock().unwrap() += frame.len();
    }
    fn finish(&self, id: JobId) -> LocalReply {
        self.note(format!("finish {id}"));
        self.reply()
    }
    fn cancel(&self, id: JobId) {
        self.note(format!("cancel {id}"));
    }
    fn transcribe(&self, id: JobId, _: LocalOptions, pcm: Arc<Vec<i16>>) -> LocalReply {
        self.note(format!("transcribe {id} {}", pcm.len()));
        self.reply()
    }
    fn download(&self) {}
    fn remove(&self) {}
    fn shutdown(&self) {
        self.note("shutdown");
    }
}

#[test]
fn the_offline_engine_listens_only_when_the_others_cannot() {
    let local = Arc::new(FakeLocal::default());
    let rig = Rig::with(&["gemini"], tuning(), Some(local.clone()), |_| {});
    rig.dictate(1, SMART).unwrap();
    assert!(local.log.lock().unwrap().is_empty(), "it needs a gigabyte of memory");
    // Everybody else fails: it gets the recording.
    rig.mock.live(no_live());
    for model in [CLIP, FLASH, FLASH_2] {
        rig.mock.clip(model, fails(503));
    }
    let done = rig.dictate(2, SMART).unwrap();
    assert_eq!((done.text.as_str(), done.route.engine.as_str()), ("offline words", ids::LOCAL));
    assert!(local.log.lock().unwrap().contains(&"transcribe 2 24000".to_string()));
    // Offline: it listens while the user talks, and everything reaches it.
    rig.mock.listen(false);
    rig.engine.refresh_connections();
    std::thread::sleep(ms(50));
    rig.begin(3, SMART);
    rig.push(3, &speech(1.0));
    std::thread::sleep(REFUSAL + ms(300));
    let up = Instant::now();
    rig.engine.finish(3, 1.0);
    let done = rig.end_of(3).unwrap();
    assert_eq!(done.route.engine, ids::LOCAL);
    assert!(up.elapsed() < ms(200), "{:?}", up.elapsed());
    let log = local.log.lock().unwrap().clone();
    assert!(log.contains(&"begin 3".to_string()) && log.contains(&"finish 3".to_string()), "{log:?}");
    assert_eq!(*local.heard.lock().unwrap(), 16_000);
    assert_eq!(rig.interims(3).first().map(String::as_str), Some("offline"));
}

/// A proxy like the ones of companies: it only knows CONNECT.
#[test]
fn live_sockets_go_through_the_proxy_of_the_system() {
    use std::io::{Read, Write};
    let mock = MockServer::start().unwrap();
    let target = mock.endpoints().gemini_wss.trim_start_matches("ws://").to_string();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = listener.local_addr().unwrap();
    let tunnels = Arc::new(Mutex::new(Vec::new()));
    let seen = tunnels.clone();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let (target, seen) = (target.clone(), seen.clone());
            std::thread::spawn(move || {
                let mut client = client;
                let (mut head, mut byte) = (Vec::new(), [0u8]);
                while !head.ends_with(b"\r\n\r\n") && client.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                seen.lock().unwrap().push(String::from_utf8_lossy(&head).to_string());
                let mut server = std::net::TcpStream::connect(target).unwrap();
                client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap();
                let (mut a, mut b) = (client.try_clone().unwrap(), server.try_clone().unwrap());
                std::thread::spawn(move || std::io::copy(&mut a, &mut b));
                let _ = std::io::copy(&mut server, &mut client);
            });
        }
    });
    // The variables are read when the engine starts; only this process of only this test sees them.
    let exe = std::env::current_exe().unwrap();
    if std::env::var_os("KALAM_PROXY_CHILD").is_none() {
        let status = std::process::Command::new(exe)
            .args(["--exact", "live_sockets_go_through_the_proxy_of_the_system", "--nocapture"])
            .env("KALAM_PROXY_CHILD", "1")
            .env("http_proxy", format!("http://user:pass@{proxy}"))
            .env("KALAM_PROXY_MARK", proxy.port().to_string())
            .env_remove("no_proxy")
            .env_remove("NO_PROXY")
            .status()
            .unwrap();
        assert!(status.success());
        let tunnels = tunnels.lock().unwrap();
        assert!(!tunnels.is_empty(), "the proxy was not used");
        assert!(tunnels[0].starts_with("CONNECT kalam.test:80 HTTP/1.1\r\n"), "{}", tunnels[0]);
        assert!(tunnels[0].contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
        return;
    }
    // The child: a name only the proxy knows.
    let rig = Rig::on(mock, &["gemini"], tuning(), None, |c| {
        c.endpoints.gemini_wss = "ws://kalam.test".into();
        c.settings.engine_order = vec![ids::GEMINI_LIVE.into()];
    });
    assert!(rig.dictate(1, SMART).unwrap().route.live);
}

/// With the rules the app really uses.
#[test]
fn a_cleaned_text_that_dropped_sentences_or_answered_is_not_typed() {
    let rig = Rig::with(&["gemini"], kalam_engine::Tuning::default(), None, |_| {});
    let said = "كلمت العميل امبارح وقال إن الـ invoice متأخرة ولازم نبعت الـ statement قبل يوم الخميس وكمان نراجع الـ balance مع المدير";
    rig.mock.live(LivePlan { literal: said.into(), text: Some("كلمت العميل امبارح".into()), ..LivePlan::default() });
    rig.mock.clip(CLIP, ClipPlan::says(said));
    let run = |id: u64, secs: f32| {
        rig.begin(id, SMART);
        rig.push(id, &speech(1.0));
        rig.engine.finish(id, secs);
        rig.end_of(id).unwrap()
    };
    let done = run(1, 9.0);
    assert_eq!((done.text.as_str(), done.route.model.as_str(), done.route.backup), (said, CLIP, true));
    // A question is written down, not answered.
    rig.mock.live(LivePlan {
        literal: "ليه السما زرقا".into(),
        text: Some("Sure! Here is the answer: the sky is blue because of Rayleigh scattering of sunlight in the atmosphere.".into()),
        ..LivePlan::default()
    });
    rig.mock.clip(CLIP, ClipPlan::says("ليه السما زرقا؟"));
    assert_eq!(run(2, 1.5).text, "ليه السما زرقا؟");
}
