//! What the user does all day, from the key press to the row in the history.
use super::app::*;
use super::shots;
use super::support::*;
use kalam_app::context::win32;
use kalam_core::data::{HistoryRow, RowStatus};
use kalam_core::{FailReason, InsertOutcome, JobKind, Mode};
use kalam_engine::mock::LivePlan;
use std::process::Command;
use std::time::Instant;
use windows::core::{w, BSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

const LETTER: &str = "السلام عليكم يا Ahmed،\nالـ invoice رقم 1234 جاهزة.\nSee you بكرة إن شاء الله.";
const LETTER_IS_IN: &str = "14 words";

fn is_typed(row: &HistoryRow) -> bool {
    row.status == RowStatus::Ok && row.outcome.is_some()
}

#[test]
fn a_dictation_goes_from_the_key_to_the_history() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = (Helper::target(), App::start());
    user_copies_text("mine");
    for which in [EDIT, RICH, DRAWN] {
        target.clear();
        target.focus(which);
        app.mock.say(LETTER);
        app.mock.next_live(LivePlan { final_ms: 400, ..LivePlan::default() });
        let down = press(VK_F8);
        app.says(down, LISTENING, ms(1000));
        std::thread::sleep(ms(3500));
        if which == EDIT {
            app.shot("1-listening");
        }
        let up = release(VK_F8);
        app.says(up, WRITING, ms(500));
        if which == EDIT {
            app.shot("2-writing");
        }
        let done = app.says(up, LETTER_IS_IN, ms(4000));
        if which == EDIT {
            app.shot("3-done");
        }
        println!("control {which}: {:?} after the release, {:?}", done - up, app.diary_since(down));
        assert_eq!(target.text(which), LETTER);
        for other in [EDIT, RICH, ONE_LINE, DRAWN] {
            assert!(other == which || target.text(other).is_empty(), "control {other} got something, too");
        }
        assert_eq!(win32::focus_now().control, target.child(which), "the focus stays where it was");
        expect_clipboard("mine");

        let row = app.last_row("typed", ms(1000), is_typed);
        assert_eq!((row.text.as_deref(), row.words), (Some(LETTER), 14));
        assert_eq!(row.kind, JobKind::Dictate(Mode::Smart));
        assert_eq!((row.route.engine.as_str(), row.route.model.as_str()), ("gemini-live", LIVE));
        assert!(row.route.live && !row.route.backup);
        let outcome = if which == DRAWN { InsertOutcome::Delivered } else { InsertOutcome::Verified };
        assert_eq!(row.outcome, Some(outcome));
        let measured = (done - up).as_secs_f32() * 1000.0;
        assert!(row.total_ms.is_some_and(|ms| ms >= 600.0 && ms <= measured + 20.0), "measured {measured} ms: {row:?}");
        app.has_recording(row.id, 3.5..4.8);
        assert_eq!(app.rows().len(), app.recordings().len());

        // The next one goes behind it, with a space between them.
        app.mock.say("جملة رقم 2 تمام.");
        let (_, up) = hold(ms(600));
        app.says(up, "4 words", ms(4000));
        assert_eq!(target.text(which), format!("{LETTER} جملة رقم 2 تمام."));
    }
    assert_eq!(app.mock.violations(), Vec::<String>::new());
    let log = app.log();
    assert!(!log.contains("PANIC") && !log.contains("recording") && !log.contains("Ahmed"), "{log}");
}

#[test]
fn notepad_and_edge_get_the_text() {
    let Some(_desktop) = desktop() else { return };
    let app = App::start();
    user_copies_text("mine");
    app.mock.say(LETTER);

    let notepad = launch(&mut Command::new("notepad.exe"), w!("Notepad"));
    std::thread::sleep(ms(500));
    let (_, up) = hold(ms(3500));
    app.says(up, LETTER_IS_IN, ms(5000));
    let seen = Kalam::new().look(new_id());
    assert_eq!(seen.field.before.as_deref(), Some(LETTER), "{:?}", seen.target);
    assert_eq!(seen.target.hwnd, notepad.window);
    expect_clipboard("mine");
    let row = app.last_row("typed", ms(1000), is_typed);
    assert_eq!((row.app.as_str(), row.outcome), ("notepad.exe", Some(InsertOutcome::Verified)));
    drop(notepad);

    let edge = Edge::start("textarea").expect("Edge is installed");
    let (_, up) = hold(ms(3500));
    app.says(up, LETTER_IS_IN, ms(6000));
    edge.wait_for("textarea", LETTER);
    app.mock.say("جملة رقم 2 تمام.");
    let (_, up) = hold(ms(600));
    app.says(up, "4 words", ms(6000));
    edge.wait_for("textarea", &format!("{LETTER} جملة رقم 2 تمام."));
    assert_eq!(win32::focus_now().root, edge.program.window);
    expect_clipboard("mine");
    println!("in Edge: {:?}, now {:?}", app.rows().iter().map(|row| row.outcome.clone()).collect::<Vec<_>>(), Kalam::new().look(new_id()).field);
    let row = app.last_row("typed", ms(1000), is_typed);
    assert_eq!((row.app.as_str(), row.outcome), ("msedge.exe", Some(InsertOutcome::Verified)));
    assert_eq!(app.mock.violations(), Vec::<String>::new());
}

#[test]
fn a_tap_is_hands_free_and_esc_cancels() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = (Helper::target(), App::start());
    target.focus(EDIT);
    app.mock.say("من غير إيد");
    let down = tap(VK_F8);
    app.says(down, "Hands-free", ms(1000));
    std::thread::sleep(ms(1200));
    app.shot("4-hands-free");
    assert!(app.pill().contains("Hands-free"), "it goes on after the key is up");
    let again = tap(VK_F8);
    app.says(again, "3 words", ms(4000));
    assert_eq!(target.text(EDIT), "من غير إيد");
    let first = app.last_row("typed", ms(1000), is_typed);

    let down = tap(VK_F8);
    app.says(down, "Hands-free", ms(1000));
    std::thread::sleep(ms(1700));
    let esc = tap(VK_ESCAPE);
    app.says(esc, "Cancelled", ms(500));
    app.shot("5-cancelled");
    std::thread::sleep(ms(1500));
    assert_eq!(target.text(EDIT), "من غير إيد", "nothing more is typed");
    let row = app.last_row("cancelled", ms(500), |row| row.status == RowStatus::Cancelled);
    assert!(row.id > first.id);
    app.has_recording(row.id, 1.4..2.2);

    // Held and cancelled: letting go afterwards must not type either.
    let down = press(VK_F8);
    app.says(down, LISTENING, ms(1000));
    std::thread::sleep(ms(800));
    tap(VK_ESCAPE);
    release(VK_F8);
    std::thread::sleep(ms(1500));
    assert_eq!(target.text(EDIT), "من غير إيد");
    let log = app.log();
    assert!(!log.contains("recording"), "{log}");
}

#[test]
fn paste_last_and_a_voice_edit() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = (Helper::target(), App::start());
    user_copies_text("mine");
    let paste_last = || {
        // The same words again are only heard again when the pill said something else in between.
        app.rests();
        press(VK_LSHIFT);
        let down = tap(VK_F8);
        release(VK_LSHIFT);
        down
    };
    target.focus(EDIT);
    let down = paste_last();
    app.says(down, "Nothing dictated yet", ms(1000));

    app.mock.say("أول جملة.");
    let (_, up) = hold(ms(700));
    app.says(up, "2 words", ms(4000));
    let down = paste_last();
    app.says(down, "2 words", ms(3000));
    assert_eq!(target.text(EDIT), "أول جملة. أول جملة.");
    target.focus(DRAWN);
    let down = paste_last();
    app.says(down, "2 words", ms(3000));
    assert_eq!(target.text(DRAWN), "أول جملة.");
    assert_eq!(app.rows().len(), 1, "pasting again is no dictation");

    let edit = |change: &str| {
        app.mock.next_live(LivePlan { literal: "اختصرها".into(), text: Some(change.into()), ..LivePlan::default() });
        press(VK_LCONTROL);
        let down = press(VK_F8);
        app.says(down, LISTENING, ms(2000));
        std::thread::sleep(ms(900));
        app.shot("6-edit");
        let up = release(VK_F8);
        release(VK_LCONTROL);
        up
    };
    target.focus(EDIT);
    target.select_all(EDIT);
    let up = edit("The short version.");
    app.says(up, "3 words", ms(6000));
    assert_eq!(target.text(EDIT), "The short version.");
    let row = app.last_row("typed", ms(1000), is_typed);
    assert_eq!((row.kind, row.text.as_deref()), (JobKind::EditSelection, Some("The short version.")));
    let asked = app.mock.seen().iter().any(|seen| seen.body.to_string().contains("أول جملة. أول جملة."));
    assert!(asked, "the service gets the selected text");
    expect_clipboard("mine");

    // Without a selection there is nothing to change.
    press(VK_LCONTROL);
    let down = tap(VK_F8);
    release(VK_LCONTROL);
    app.says(down, "Select some text first", ms(2500));
    app.shot("7-no-selection");
    assert_eq!(app.rows().len(), 2);
}

#[test]
fn the_window_shows_the_row() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = (Helper::target(), App::start());
    target.focus(EDIT);
    app.mock.say("قبل ما الشباك يفتح");
    let (_, up) = hold(ms(700));
    app.says(up, "4 words", ms(4000));

    let window = app.open_window();
    wait_for("the page", ms(20_000), || shows(window, "قبل ما الشباك يفتح"));
    std::thread::sleep(ms(500));
    shots::screen(0, 0, 1024, 768).send("8-window");

    // It hears about the next one while it is open, and keeps out of the way.
    to_front(target.window);
    app.mock.say("والشباك مفتوح دلوقتي");
    let (_, up) = hold(ms(700));
    app.says(up, "3 words", ms(4000));
    assert_eq!(target.text(EDIT), "قبل ما الشباك يفتح والشباك مفتوح دلوقتي");
    assert_eq!(win32::focus_now().root, target.window);
    wait_for("the new row in the page", ms(5000), || shows(window, "والشباك مفتوح دلوقتي"));

    unsafe { PostMessageW(Some(win32::hwnd(window)), WM_CLOSE, Default::default(), Default::default()) }.unwrap();
    wait_for("the window to close", ms(5000), || find_window(w!("Kalam.Window"), app.pid()).is_none());
    app.mock.say("ولسه شغال");
    let (_, up) = hold(ms(700));
    app.says(up, "2 words", ms(4000));
}

/// Whether the page has this text, asked the way a screen reader asks.
fn shows(window: isize, text: &str) -> bool {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
        let named = VARIANT::from(BSTR::from(text));
        let wanted = uia.CreatePropertyConditionEx(UIA_NamePropertyId, &named, PropertyConditionFlags_MatchSubstring).unwrap();
        let Ok(root) = uia.ElementFromHandle(win32::hwnd(window)) else { return false };
        root.FindFirst(TreeScope_Descendants, &wanted).is_ok()
    }
}

#[test]
fn a_shortcut_with_the_hotkey_leaves_nothing_behind() {
    let Some(_desktop) = desktop() else { return };
    let app = App::with(speech(30.0), |settings| settings.hotkey = "right ctrl".into());
    let target = Helper::target();
    target.focus(EDIT);
    for _ in 0..10 {
        press(VK_RCONTROL);
        std::thread::sleep(ms(120));
        tap(VK_C);
        release(VK_RCONTROL);
        std::thread::sleep(ms(150));
    }
    std::thread::sleep(ms(500));
    assert_eq!(app.rows().len(), 0);
    assert_eq!(app.recordings(), Vec::<u64>::new());
    let log = app.log();
    assert!(!log.contains("recording") && !log.contains("PANIC"), "{log}");
    assert!(app.pill().starts_with("Kalam: hold"), "{}", app.pill());

    app.mock.say("ودي بجد");
    let down = press(VK_RCONTROL);
    app.says(down, LISTENING, ms(1000));
    std::thread::sleep(ms(700));
    let up = release(VK_RCONTROL);
    app.says(up, "2 words", ms(4000));
    assert_eq!(target.text(EDIT), "ودي بجد");
    app.has_recording(app.last_row("typed", ms(500), is_typed).id, 0.6..1.4);
}

#[test]
fn without_a_microphone_nothing_is_left_lying_around() {
    let Some(_desktop) = desktop() else { return };
    let mut app = App::new(|_| {});
    app.launch();
    let target = Helper::target();
    target.focus(EDIT);
    let (down, _) = hold(ms(700));
    if app.said(down, LISTENING).is_some() {
        return println!("this PC has a microphone");
    }
    app.says(down, "Could not open the microphone", ms(4000));
    app.shot("9-no-microphone");
    let row = app.last_row("failed", ms(500), |row| row.status == RowStatus::Failed);
    assert!(matches!(row.error, Some(FailReason::MicUnavailable(_))), "{row:?}");
    assert_eq!(app.recordings(), Vec::<u64>::new(), "no empty file");
    let started = Instant::now();
    app.quit();
    assert!(started.elapsed() < ms(4000));
}
