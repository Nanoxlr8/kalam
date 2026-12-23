//! Everything that goes wrong on a bad day. Each case ends with a clear word from the pill, and with the recording on disk.
use super::app::*;
use super::support::*;
use kalam_app::context::win32;
use kalam_app::os::dpapi::Dpapi;
use kalam_core::data::{HistoryRow, RowStatus, Store};
use kalam_core::{FailReason, HoldReason, InsertOutcome};
use kalam_engine::mock::{ClipPlan, End, Greeting, LivePlan};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const SAID: &str = "ابعت الـ report بكرة";
const SAID_IS_IN: &str = "3 words";
const QUOTA: &str = "Resource has been exhausted (e.g. check quota).";

fn is_ok(row: &HistoryRow) -> bool {
    row.status == RowStatus::Ok
}

fn start() -> (Helper, App) {
    let (target, app) = (Helper::target(), App::start());
    target.focus(EDIT);
    user_copies_text("mine");
    app.mock.say(SAID);
    (target, app)
}

fn backups(app: &App, plan: &ClipPlan) {
    BACKUPS.iter().for_each(|model| app.mock.clip(model, plan.clone()));
}

fn broken_after(time: Duration, code: u16) -> LivePlan {
    LivePlan { break_after: Some((time, code, "Internal error encountered.".into())), ..LivePlan::default() }
}

#[test]
fn another_engine_steps_in_when_the_live_one_fails() {
    let Some(_desktop) = desktop() else { return };
    let cases = [
        ("stalls after the end", LivePlan { end: End::Stall, ..LivePlan::default() }),
        ("never says hello", LivePlan { greeting: Greeting::Silent, ..LivePlan::default() }),
        ("dies half-way", broken_after(ms(600), 1006)),
        ("closes half-way", broken_after(ms(600), 1011)),
        ("dies after the end", LivePlan { end: End::Drop, ..LivePlan::default() }),
        ("is over its quota", LivePlan { greeting: Greeting::Close(1011, QUOTA.into()), ..LivePlan::default() }),
    ];
    for (what, plan) in cases {
        let (target, app) = start();
        app.mock.live(plan);
        let (_, up) = hold(ms(1500));
        let done = app.says(up, SAID_IS_IN, ms(8000));
        println!("the service {what}: typed {:?} after the release, {:?}", done - up, app.diary_since(up));
        assert_eq!(target.text(EDIT), SAID, "{what}");
        let row = app.last_row("typed", ms(1000), is_ok);
        assert!(row.route.backup && row.route.engine != "gemini-live", "{what}: {row:?}");
        app.has_recording(row.id, 1.4..2.0);
        std::thread::sleep(ms(1000));
        assert_eq!(target.text(EDIT), SAID, "{what}: typed once");
    }
}

#[test]
fn when_nobody_can_answer_the_pill_says_why() {
    let Some(_desktop) = desktop() else { return };
    let problem = r#"{"error":{"code":500,"message":"Internal error encountered."}}"#;
    let stall = LivePlan { end: End::Stall, ..LivePlan::default() };
    let cases = [
        ("10-timeout", stall, ClipPlan::stalls(), "No answer in time. The recording is safe.", FailReason::Timeout),
        ("11-server", broken_after(ms(600), 1011), ClipPlan::fails(500, problem), "The speech service had a problem.", FailReason::Server(String::new())),
    ];
    for (name, live, clips, words, reason) in cases {
        let (target, app) = start();
        app.mock.live(live);
        backups(&app, &clips);
        let (_, up) = hold(ms(1500));
        let told = app.says(up, words, ms(15_000));
        println!("{name}: told {:?} after the release, {:?}", told - up, app.diary_since(up));
        app.shot(name);
        assert_eq!(target.text(EDIT), "");
        let row = app.last_row("failed", ms(1000), |row| row.status == RowStatus::Failed);
        let same = row.error.as_ref().is_some_and(|error| std::mem::discriminant(error) == std::mem::discriminant(&reason));
        assert!(same, "{name}: {row:?}");
        app.has_recording(row.id, 1.4..2.0);
    }
}

#[test]
fn a_refused_key_is_said_at_once() {
    let Some(_desktop) = desktop() else { return };
    let mut app = App::new(|_| {});
    let (mut store, _) = Store::open(&app.home.join("data"), Box::new(Dpapi)).unwrap();
    store.secrets.save("gemini", "an-old-key").unwrap();
    drop(store);
    let sound: Vec<u8> = speech(30.0).iter().flat_map(|sample| sample.to_le_bytes()).collect();
    std::fs::write(app.home.join("mic.pcm"), sound).unwrap();
    app.launch();
    let target = Helper::target();
    target.focus(EDIT);
    let (_, up) = hold(ms(1500));
    let told = app.says(up, "The key was refused", ms(5000));
    println!("told {:?} after the release", told - up);
    app.shot("12-key-refused");
    let row = app.last_row("failed", ms(1000), |row| row.status == RowStatus::Failed);
    assert_eq!(row.error, Some(FailReason::BadApiKey));
    app.has_recording(row.id, 1.4..2.0);
}

#[test]
fn a_rate_limit_is_waited_out() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = start();
    app.mock.live(LivePlan { greeting: Greeting::Close(1011, QUOTA.into()), ..LivePlan::default() });
    backups(&app, &ClipPlan::over_quota(false, 6));
    let (_, up) = hold(ms(1500));
    let told = app.says(up, "Free limit reached", ms(8000));
    println!("told {:?} after the release", told - up);
    app.shot("13-limit");
    let row = app.last_row("waiting", ms(1000), |row| row.status == RowStatus::Pending);
    app.has_recording(row.id, 1.4..2.0);
    app.mock.live(LivePlan::default());
    backups(&app, &ClipPlan::default());
    let done = app.says(up, SAID_IS_IN, ms(75_000));
    println!("typed {:?} after the release", done - up);
    assert_eq!(target.text(EDIT), SAID);
    assert_eq!(app.last_row("typed", ms(1000), is_ok).id, row.id);
}

#[test]
fn a_late_answer_is_typed_and_a_much_too_late_one_is_not() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = start();
    backups(&app, &ClipPlan::stalls());
    app.mock.next_live(LivePlan { final_ms: 5000, ..LivePlan::default() });
    let (_, up) = hold(ms(1500));
    std::thread::sleep(ms(2500));
    app.shot("14-another-engine");
    let done = app.says(up, SAID_IS_IN, ms(9000));
    println!("typed {:?} after the release", done - up);
    assert_eq!(target.text(EDIT), SAID);
    target.clear();

    app.mock.next_live(LivePlan { final_ms: 16_000, ..LivePlan::default() });
    let (_, up) = hold(ms(1500));
    app.says(up, "No answer in time", ms(15_000));
    std::thread::sleep(ms(18_000).saturating_sub(up.elapsed()));
    assert_eq!(target.text(EDIT), "", "the user has long moved on");
    let row = app.last_row("failed", ms(1000), |row| row.status == RowStatus::Failed);
    app.has_recording(row.id, 1.4..2.0);
}

#[test]
fn dictations_without_a_network_are_written_when_it_is_back() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = start();
    app.mock.listen(false);
    app.mock.black_hole(true);
    let (_, first) = hold(ms(1500));
    let told = app.says(first, "No internet", ms(12_000));
    println!("told {:?} after the release, {:?}", told - first, app.diary_since(first));
    app.shot("15-offline");
    let row = app.last_row("waiting", ms(1000), |row| row.status == RowStatus::Pending);
    app.has_recording(row.id, 1.4..2.0);
    let (_, second) = hold(ms(800));
    app.says(second, "No internet", ms(12_000));
    assert_eq!(target.text(EDIT), "");

    app.mock.black_hole(false);
    app.mock.listen(true);
    let back = Instant::now();
    app.says(back, SAID_IS_IN, ms(20_000));
    println!("typed {:?} after the network came back", back.elapsed());
    let both = format!("{SAID} {SAID}");
    wait_for("both texts", ms(10_000), || target.text(EDIT) == both);
    assert!(app.rows().iter().all(is_ok), "{:#?}", app.rows());
    std::thread::sleep(ms(1000));
    assert_eq!(target.text(EDIT), both);
}

#[test]
fn the_user_goes_to_another_window_while_waiting() {
    let Some(_desktop) = desktop() else { return };
    let (first, app) = start();
    let second = Helper::target();
    second.focus(EDIT);
    for user_writes in [false, true] {
        to_front(first.window);
        first.focus(EDIT);
        first.clear();
        app.mock.next_live(LivePlan { final_ms: 1200, ..LivePlan::default() });
        let (_, up) = hold(ms(1000));
        std::thread::sleep(ms(500));
        to_front(second.window);
        if user_writes {
            println!("in the other window {:?} after the release", up.elapsed());
            user_types("abc");
            println!("wrote until {:?} after the release", up.elapsed());
            std::thread::sleep(ms(2500));
            println!("first {:?}, second {:?}", first.text(EDIT), second.text(EDIT));
            app.says(up, "Not typed: you had moved on", ms(5000));
            app.shot("16-moved-on");
            assert_eq!(first.text(EDIT), "");
            let row = app.last_row("held", ms(1000), |row| row.outcome.is_some());
            assert_eq!((row.outcome, row.text.as_deref()), (Some(InsertOutcome::Held(HoldReason::UserMovedOn)), Some(SAID)));
            assert_eq!(second.text(EDIT).to_lowercase(), "abc");
        } else {
            app.says(up, SAID_IS_IN, ms(5000));
            assert_eq!((first.text(EDIT).as_str(), second.text(EDIT).as_str()), (SAID, ""));
        }
        wait_for("the window the user went to", ms(1000), || win32::focus_now().root == second.window);
    }
}

#[test]
fn a_window_that_closes_or_hangs() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = start();
    app.mock.live(LivePlan { final_ms: 800, ..LivePlan::default() });
    let (_, up) = hold(ms(1000));
    std::thread::sleep(ms(300));
    drop(target);
    app.says(up, "Not typed: the window was closed", ms(5000));
    app.shot("17-window-closed");
    let row = app.last_row("held", ms(1000), |row| row.outcome.is_some());
    assert_eq!((row.outcome, row.text.as_deref()), (Some(InsertOutcome::Held(HoldReason::TargetGone)), Some(SAID)));
    app.has_recording(row.id, 0.9..1.5);

    let target = Helper::target();
    target.focus(EDIT);
    let paste_last = || {
        app.rests();
        press(VK_LSHIFT);
        let down = tap(VK_F8);
        release(VK_LSHIFT);
        app.says(down, SAID_IS_IN, ms(3000));
    };
    paste_last();
    assert_eq!(target.text(EDIT), SAID, "nothing is lost");

    for (which, frozen, words) in [(EDIT, 2500, SAID_IS_IN), (EDIT, 9000, "that app was frozen"), (DRAWN, 9000, "that app was frozen")] {
        target.clear();
        target.focus(which);
        let (_, up) = hold(ms(1000));
        std::thread::sleep(ms(100));
        let frozen_at = Instant::now();
        target.freeze(ms(frozen));
        let told = app.says(up, words, ms(8000));
        println!("frozen for {frozen} ms: told {:?} after the release", told - up);
        if which == DRAWN {
            app.shot("18-frozen");
        }
        std::thread::sleep(ms(frozen + 1500).saturating_sub(frozen_at.elapsed()));
        assert_eq!(target.text(which), if words == SAID_IS_IN { SAID } else { "" }, "held means that it does not land later");
        expect_clipboard("mine");
    }
    paste_last();
    assert_eq!(target.text(DRAWN), SAID);
}

#[test]
fn two_presses_in_a_tenth_of_a_second() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = start();
    for round in 0..5 {
        target.clear();
        let first = press(VK_F8);
        std::thread::sleep(ms(40));
        release(VK_F8);
        std::thread::sleep(ms(100).saturating_sub(first.elapsed()));
        tap(VK_F8);
        app.says(first, RESTING, ms(12_000));
        println!("round {round}: {:?} {:?}", app.diary_since(first), target.text(EDIT));
        assert!(["", SAID].contains(&target.text(EDIT).as_str()));
        assert_eq!(app.rows().len(), round + 1);
    }
    target.clear();
    let (_, up) = hold(ms(700));
    app.says(up, SAID_IS_IN, ms(4000));
    assert_eq!(target.text(EDIT), SAID);
}

#[test]
fn sixty_dictations_one_right_after_the_other() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = start();
    let texts: Vec<String> = (1..=60).map(|n| format!("رقم {n}.")).collect();
    for text in &texts {
        app.mock.next_live(LivePlan { literal: text.clone(), ..LivePlan::default() });
        hold(ms(420));
        std::thread::sleep(ms(30));
    }
    let up = Instant::now();
    let wanted = texts.join(" ");
    let until = up + ms(20_000);
    while target.text(EDIT).len() < wanted.len() && Instant::now() < until {
        std::thread::sleep(ms(5));
    }
    println!("the last text was there {:?} after the last release", up.elapsed());
    assert_eq!(target.text(EDIT), wanted);
    app.says(up, RESTING, ms(5000));
    let rows = app.rows();
    assert_eq!(rows.len(), 60);
    let heard: Vec<_> = rows.iter().rev().map(|row| row.text.clone().unwrap_or_default()).collect();
    assert_eq!(heard, texts);
    println!("{} of them needed a second engine", rows.iter().filter(|row| row.route.backup).count());
    rows.iter().for_each(|row| app.has_recording(row.id, 0.3..1.0));
}

#[test]
fn quit_or_killed_while_recording() {
    let Some(_desktop) = desktop() else { return };
    let (target, mut app) = start();
    let mut finished = 0;
    for by_force in [false, true] {
        let down = press(VK_F8);
        app.says(down, LISTENING, ms(1000));
        std::thread::sleep(ms(2600));
        if by_force {
            app.kill();
        } else {
            app.quit();
        }
        release(VK_F8);
        app.launch();
        let row = app.last_row("written after the restart", ms(10_000), is_ok);
        assert_eq!(row.text.as_deref(), Some(SAID));
        assert!(row.id > finished);
        finished = row.id;
        // A crash costs the second that was not on disk yet, a normal end costs nothing.
        assert!(row.audio_secs > if by_force { 1.4 } else { 2.4 }, "{} s are left", row.audio_secs);
        println!("by force {by_force}: {} s were kept", row.audio_secs);
        assert_eq!(target.text(EDIT), "", "old words are not typed into a new day");
    }
    let (_, up) = hold(ms(700));
    app.says(up, SAID_IS_IN, ms(4000));
    assert_eq!(target.text(EDIT), SAID);
}
