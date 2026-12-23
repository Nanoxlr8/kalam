//! The live engine against a server that is as strict and as moody as the real one.
mod common;
use common::*;
use kalam_core::data::AttemptStatus;
use kalam_core::{FailReason, JobKind};
use kalam_engine::mock::{ClipPlan, End, Greeting, LivePlan};
use kalam_engine::{ids, EngineEvent, Tuning};
use std::time::{Duration, Instant};

fn ends(end: End) -> LivePlan {
    LivePlan { end, ..LivePlan::default() }
}

#[test]
fn a_dictation_arrives_with_its_literal_words() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { literal: "امم عندنا meeting بكرة".into(), text: Some("عندنا meeting بكرة.".into()), ..LivePlan::default() });
    let done = rig.dictate(1, SMART).unwrap();
    assert_eq!(done.text, "عندنا meeting بكرة.");
    assert_eq!(done.literal.as_deref(), Some("امم عندنا meeting بكرة"));
    assert_eq!((done.route.engine.as_str(), done.route.live, done.route.backup), (ids::GEMINI_LIVE, true, false));
    assert!(done.usage.audio_tokens > 0 && done.usage.out_tokens == 9);
    let interims = rig.interims(1);
    assert!(interims.len() >= 2 && interims.last().unwrap() == "امم عندنا meeting بكرة", "{interims:?}");
    assert_eq!(rig.attempts(1), [(LIVE.to_string(), AttemptStatus::Ok)]);
    // 1.5 s of speech plus the 200 ms of silence that protect the last syllable.
    assert!((rig.mock.seen()[0].audio_secs - 1.7).abs() < 0.03, "{}", rig.mock.seen()[0].audio_secs);
    rig.assert_clean();
}

#[test]
fn every_known_end_of_a_turn_is_understood() {
    for end in [End::Generation, End::Turn, End::NoMark, End::AlreadyFinal, End::EarlierMark, End::EarlierFinal] {
        for kind in [SMART, EXACT] {
            let rig = Rig::new(&["gemini"]);
            rig.mock.say("one two three four five six seven eight nine ten");
            rig.mock.live(ends(end.clone()));
            let start = Instant::now();
            let done = rig.dictate(1, kind).unwrap();
            // In VERBATIM the final of an earlier part is a part of the text.
            let doubled = end == End::EarlierFinal && kind == EXACT;
            let expected = if doubled { "one two one two three four five six seven eight nine ten" } else { "one two three four five six seven eight nine ten" };
            assert_eq!(done.text, expected, "{end:?} {kind:?}");
            assert!(!done.route.backup && start.elapsed() < Duration::from_millis(1_500), "{end:?} {kind:?} {:?}", start.elapsed());
            rig.assert_clean();
        }
    }
}

#[test]
fn modes_are_asked_for_in_googles_words() {
    let rig = Rig::new(&["gemini"]);
    rig.dictate(1, SMART).unwrap();
    rig.dictate(2, EXACT).unwrap();
    rig.engine.begin(edit(3, "a long text"));
    rig.mock.next_live(LivePlan { literal: "make it shorter".into(), text: Some("a text".into()), ..LivePlan::default() });
    rig.push(3, &speech(1.0));
    rig.engine.finish(3, 1.0);
    assert_eq!(rig.end_of(3).unwrap().text, "a text");
    let setups: Vec<_> = rig.mock.seen().into_iter().map(|s| s.body["inputAudioTranscription"].clone()).collect();
    let languages = serde_json::json!(["ar-EG", "en-US"]);
    assert_eq!(setups[0], serde_json::json!({"mode": "SMART", "languageCodes": languages}));
    let words = serde_json::json!(["ZATCA", "VAT", "trial balance", "invoice", "journal entry"]);
    assert_eq!(setups[1], serde_json::json!({"mode": "VERBATIM", "languageCodes": languages, "customVocabulary": words}));
    assert_eq!(setups[2], serde_json::json!({"mode": "SMART", "languageCodes": languages, "sourceText": "a long text"}));
    // One socket each: the cleaning mode would repeat the text before.
    assert!(rig.mock.dialled() >= 3);
    rig.assert_clean();
}

#[test]
fn the_spare_socket_saves_the_dial() {
    let rig = Rig::new(&["gemini"]);
    rig.wait_for_spare();
    assert_eq!(rig.mock.seen().len(), 0, "nothing is sent on it");
    rig.begin(1, SMART);
    rig.wait_until(ms(500), "the setup", |r| r.mock.seen().len() == 1);
    assert_eq!(rig.mock.dialled(), 1);
    rig.push(1, &speech(0.5));
    rig.engine.finish(1, 0.5);
    rig.end_of(1).unwrap();
    // The old socket is closed and a new spare waits.
    rig.wait_until(ms(1_000), "a new spare", |r| r.mock.dialled() == 2 && r.mock.open_live_sockets() == 1);
}

#[test]
fn the_spare_is_renewed_and_given_up_when_nobody_dictates() {
    let tuning = Tuning { spare_age: ms(150), spare_idle: ms(1_000), ..tuning() };
    let rig = Rig::with(&["gemini"], tuning, None, |_| {});
    std::thread::sleep(ms(550));
    assert!((2..=4).contains(&rig.mock.dialled()), "{}", rig.mock.dialled());
    assert_eq!(rig.mock.open_live_sockets(), 1);
    rig.wait_until(ms(2_000), "the spare to be given up", |r| r.mock.open_live_sockets() == 0);
    std::thread::sleep(ms(100));
    let dialled = rig.mock.dialled();
    assert_eq!(rig.mock.open_live_sockets(), 0);
    std::thread::sleep(ms(400));
    assert_eq!(rig.mock.dialled(), dialled, "idle means idle");
    rig.dictate(1, SMART).unwrap();
}

#[test]
fn a_spare_that_died_without_a_word_costs_little() {
    let rig = Rig::new(&["gemini"]);
    rig.wait_for_spare();
    // The connection looks fine but nobody is there any more.
    rig.mock.next_live(LivePlan { greeting: Greeting::Silent, ..LivePlan::default() });
    let start = Instant::now();
    let done = rig.dictate(1, SMART).unwrap();
    assert!(done.route.engine == ids::GEMINI_LIVE || done.route.engine == ids::GEMINI_CLIP);
    assert!(start.elapsed() < ms(1_600), "{:?}", start.elapsed());
    rig.assert_clean();
}

#[test]
fn sound_waits_for_the_setup_and_catches_up_at_four_times_speed() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.next_live(LivePlan { setup_ms: 400, ..LivePlan::default() });
    let mut pcm = speech(6.0);
    let start = Instant::now();
    rig.begin(1, SMART);
    rig.push(1, &std::mem::take(&mut pcm));
    // Long enough for the held-back sound: the key goes up when a real one would.
    std::thread::sleep(ms(2_000));
    rig.engine.finish(1, 6.0);
    let done = rig.end_of(1).unwrap();
    assert!(done.route.live && !done.route.backup);
    assert!(start.elapsed() > ms(1_700), "faster than the server allows");
    rig.assert_clean();
}

#[test]
fn hints_the_model_refuses_are_left_out_from_then_on() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { greeting: Greeting::RefuseHints, ..LivePlan::default() });
    let done = rig.dictate(1, EXACT).unwrap();
    assert!(done.route.live && !done.route.backup);
    rig.dictate(2, EXACT).unwrap();
    let bodies = rig.mock.seen();
    assert_eq!(bodies.len(), 2);
    assert!(bodies.iter().all(|s| s.body["inputAudioTranscription"] == serde_json::json!({"mode": "VERBATIM"})));
}

#[test]
fn an_empty_final_is_an_answer() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { text: Some(String::new()), mute: true, ..LivePlan::default() });
    rig.begin(1, SMART);
    rig.push(1, &silence(0.6));
    rig.engine.finish(1, 0.0);
    assert_eq!(rig.end_of(1), Err(FailReason::NoSpeech));
    assert_eq!(rig.asked(), [LIVE], "nobody else is asked about silence");
    // The same after real speech is not believed so easily.
    let done = rig.dictate(2, SMART).unwrap();
    assert_eq!((done.route.engine.as_str(), done.route.backup), (ids::GEMINI_CLIP, true));
}

#[test]
fn long_speech_is_cut_at_a_pause_and_every_piece_gets_its_own_socket() {
    let tuning = Tuning { cut_after: ms(3_000), cut_at: ms(5_000), ..tuning() };
    let rig = Rig::with(&["gemini"], tuning, None, |_| {});
    for words in ["part one", "part two", "part three"] {
        rig.mock.next_live(LivePlan { literal: words.into(), text: Some(words.to_uppercase()), ..LivePlan::default() });
    }
    rig.begin(1, SMART);
    // A pause after 3.2 s; then none until the limit forces a cut.
    let sound: Vec<i16> = [speech(3.2), silence(0.6), loud(5.4), speech(0.6)].concat();
    rig.talk(1, &sound);
    rig.engine.finish(1, 8.0);
    let done = rig.end_of(1).unwrap();
    assert_eq!(done.text, "PART ONE PART TWO PART THREE");
    assert_eq!(done.literal.as_deref(), Some("part one part two part three"));
    assert!(done.route.live && !done.route.backup);
    let heard: Vec<f32> = rig.mock.seen().iter().map(|s| s.audio_secs).collect();
    assert_eq!(heard.len(), 3, "{heard:?}");
    assert!(heard[0] > 3.4 && heard[0] < 4.2, "cut in the pause: {heard:?}");
    assert!((heard[1] - 5.2).abs() < 0.1, "cut at the limit: {heard:?}");
    // Nothing is lost at the cuts: 200 ms of silence are added to every piece.
    assert!((heard.iter().sum::<f32>() - 0.6 - 9.8).abs() < 0.1, "{heard:?}");
    rig.assert_clean();
}

/// Fast speech: 40 ms between words.
fn loud(secs: f32) -> Vec<i16> {
    (0..(secs * 16_000.0) as usize).map(|i| if i % 6_400 < 640 { 0 } else { ((i as f32 * 0.09).sin() * 6_000.0) as i16 }).collect()
}

#[test]
fn a_farewell_from_the_server_moves_the_speech_to_a_new_socket() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.next_live(LivePlan { literal: "first".into(), go_away_after: Some(ms(800)), ..LivePlan::default() });
    rig.mock.next_live(LivePlan { literal: "second".into(), ..LivePlan::default() });
    rig.begin(1, SMART);
    rig.talk(1, &[speech(1.2), silence(0.4), speech(0.8)].concat());
    rig.engine.finish(1, 1.8);
    let done = rig.end_of(1).unwrap();
    assert_eq!((done.text.as_str(), done.route.backup), ("first second", false));
    rig.assert_clean();
}

#[test]
fn a_connection_lost_while_talking_costs_no_words() {
    for (code, reason) in [(1006, ""), (1008, "The operation was aborted."), (1011, "Internal error encountered.")] {
        let rig = Rig::new(&["gemini"]);
        let broken = LivePlan { break_after: Some((ms(1_000), code, reason.into())), ..LivePlan::default() };
        rig.mock.next_live(broken);
        rig.mock.next_live(LivePlan { literal: "the rest".into(), ..LivePlan::default() });
        rig.mock.next_clip(CLIP, ClipPlan::says("the beginning"));
        rig.begin(1, SMART);
        rig.talk(1, &[speech(3.2), silence(0.5), speech(1.0)].concat());
        rig.engine.finish(1, 4.0);
        let done = rig.end_of(1).unwrap();
        assert_eq!(done.text, "the beginning the rest", "{code}");
        assert!(done.route.backup);
        // The live model never got the same sound twice.
        let heard: f32 = rig.mock.seen().iter().filter(|s| s.model == LIVE).map(|s| s.audio_secs).sum();
        assert!(heard < 3.5, "{heard}");
        rig.assert_clean();
    }
}

#[test]
fn a_connection_lost_in_a_short_dictation_is_replaced_at_key_up() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.next_live(LivePlan { break_after: Some((ms(500), 1006, String::new())), ..LivePlan::default() });
    rig.begin(1, SMART);
    rig.talk(1, &speech(1.2));
    let up = Instant::now();
    rig.engine.finish(1, 1.2);
    let done = rig.end_of(1).unwrap();
    assert_eq!(done.route.engine, ids::GEMINI_CLIP);
    assert!(up.elapsed() < ms(400), "the backup starts at once, not after a wait: {:?}", up.elapsed());
}

#[test]
fn a_server_that_stopped_listening_is_noticed() {
    let tuning = Tuning { deaf_after: ms(1_000), ..tuning() };
    let rig = Rig::with(&["gemini"], tuning, None, |_| {});
    rig.mock.next_live(LivePlan { mute: true, end: End::Stall, ..LivePlan::default() });
    rig.begin(1, SMART);
    rig.talk(1, &speech(2.5));
    let up = Instant::now();
    rig.engine.finish(1, 2.5);
    assert_eq!(rig.end_of(1).unwrap().route.engine, ids::GEMINI_CLIP);
    assert!(up.elapsed() < ms(400), "{:?}", up.elapsed());
}

#[test]
fn the_app_in_front_can_change_the_prompt_while_the_user_talks() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(ends(End::Drop));
    rig.mock.clip(CLIP, fails(503));
    rig.begin(1, SMART);
    let mut later = spec(1, EXACT);
    later.prompt = "NEW PROMPT".into();
    rig.engine.update(later);
    rig.push(1, &speech(1.0));
    rig.engine.finish(1, 1.0);
    assert_eq!(rig.end_of(1).unwrap().route.model, FLASH);
    let seen = rig.mock.seen();
    assert_eq!(seen.iter().filter(|s| s.model == LIVE).count(), 1, "the live socket is kept");
    assert_eq!(seen[1].body["generationConfig"]["audioTranscriptionConfig"]["mode"], "VERBATIM");
    assert_eq!(seen[2].body["systemInstruction"]["parts"][0]["text"], "NEW PROMPT");
}

#[test]
fn a_voice_edit_that_only_wrote_the_instruction_down_is_done_by_flash() {
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { literal: "make it shorter".into(), text: Some("Make it shorter.".into()), ..LivePlan::default() });
    rig.mock.clip(FLASH, ClipPlan::says("short"));
    let run = |id, selected: &str| {
        rig.engine.begin(edit(id, selected));
        rig.push(id, &speech(1.0));
        rig.engine.finish(id, 1.0);
        rig.end_of(id).unwrap()
    };
    assert_eq!(run(1, "a long text").text, "short");
    // The instruction goes there as text, so the sound is not sent again.
    let asked = rig.mock.seen().pop().unwrap();
    assert_eq!((asked.model.as_str(), asked.audio_secs), (FLASH, 0.0));
    let parts = asked.body["contents"][0]["parts"].to_string();
    assert!(parts.contains("a long text") && parts.contains("make it shorter"), "{parts}");
    // Too long for the live engine's own field: it is asked to write the instruction down.
    assert_eq!(run(2, &"long ".repeat(20_000)).text, "short");
    let setup = rig.mock.seen().into_iter().filter(|s| s.model == LIVE).next_back().unwrap();
    assert_eq!(setup.body["inputAudioTranscription"]["mode"], "VERBATIM");
    // "Delete everything" is a real answer.
    rig.mock.live(LivePlan { literal: "delete everything".into(), text: Some(String::new()), ..LivePlan::default() });
    assert_eq!(run(3, "a text").text, "");
    assert_eq!(rig.log.borrow().iter().filter(|(_, e)| matches!(e, EngineEvent::Failed { .. })).count(), 0);
}

#[test]
fn a_dictation_that_is_called_off_closes_its_socket() {
    let rig = Rig::new(&["gemini"]);
    rig.wait_for_spare();
    rig.begin(1, SMART);
    rig.push(1, &speech(1.0));
    rig.wait_until(ms(1_000), "the live turn", |r| r.mock.seen().len() == 1);
    std::thread::sleep(ms(100));
    rig.engine.cancel(1);
    rig.wait_until(ms(1_000), "one spare and nothing else", |r| r.mock.dialled() == 2 && r.mock.open_live_sockets() == 1);
    rig.listen(ms(100));
    assert_eq!(rig.ends_of(1), 0);
    assert_eq!(rig.attempts(1), [(LIVE.to_string(), AttemptStatus::Cancelled)]);
}

#[test]
fn nothing_recorded_is_no_speech() {
    let rig = Rig::new(&["gemini"]);
    rig.begin(1, JobKind::EditSelection);
    rig.engine.finish(1, 0.0);
    assert_eq!(rig.end_of(1), Err(FailReason::NoSpeech));
}
