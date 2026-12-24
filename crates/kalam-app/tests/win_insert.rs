//! Typing into other programs, for real: every test looks at what arrived there.
//! The decision tables are pure, so they are also tested where the rest of the crate does not compile.
#[cfg(not(windows))]
#[path = "../src/insert/rules.rs"]
#[allow(dead_code)]
mod rules;

#[cfg(windows)]
mod support;

#[cfg(windows)]
#[test]
fn helper_process() {
    support::helper_main();
}

#[cfg(windows)]
mod gui {
    use super::support::*;
    use kalam_app::context::win32;
    use kalam_app::insert::InsertRequest;
    use kalam_core::settings::InsertMethod;
    use kalam_core::{AppKind, FieldState, HoldReason, InsertOutcome};
    use std::process::Command;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::UI::Input::KeyboardAndMouse::*;

    const MIXED: &str = "السلام عليكم يا Ahmed، الـ invoice رقم 1234 جاهزة 😀 تمام?";

    fn texts() -> Vec<String> {
        vec![
            MIXED.into(),
            "hello".into(),
            "سطر أول\nsecond line\n\n٣- third 👨‍👩‍👧".into(),
            "كلام طويل with English جواه 12345. ".repeat(60),
        ]
    }

    #[test]
    fn edit_controls_get_the_exact_text_in_one_undo_step() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        user_copies_text("mine");
        for which in [EDIT, RICH] {
            let mut times = vec![];
            for text in texts().iter().cycle().take(20) {
                target.clear();
                target.focus(which);
                assert!(arrived(&kalam.dictate("قبل. ")));
                let done = kalam.dictate(text);
                assert_eq!(done.outcome, InsertOutcome::Verified, "control {which}");
                assert_eq!(target.text(which), format!("قبل. {text}"));
                times.push(done.ms);
                win32::ask(target.child(which), 0xC7, 0, 0, ms(1000));
                assert_eq!(target.text(which), "قبل. ", "one undo step");
            }
            report(if which == EDIT { "Edit, direct" } else { "RichEdit, direct" }, &times);
        }
        assert_eq!(clipboard_now().as_deref(), Some("mine"), "never touched");
    }

    #[test]
    fn pasting_is_exact_and_gives_the_clipboard_back() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for which in [DRAWN, EDIT, RICH] {
            target.focus(which);
            let mut times = vec![];
            for (round, text) in texts().iter().cycle().take(20).enumerate() {
                target.clear();
                user_copies_text(&format!("mine {round}"));
                let done = kalam.put_by(&kalam.talk(), text, InsertMethod::Paste);
                assert!(arrived(&done), "{done:?}");
                if which == DRAWN {
                    // Nothing to read back, but the app itself came for the text.
                    assert_eq!(done.outcome, InsertOutcome::Delivered);
                }
                wait_for("the pasted text", ms(1000), || target.text(which) == *text);
                expect_clipboard(&format!("mine {round}"));
                times.push(done.ms);
            }
            report(["Edit, paste", "RichEdit, paste", "", "", "", "own control, paste"][which], &times);
        }
    }

    #[test]
    fn fifty_pastes_with_rude_watchers_arrive_exactly_once() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for nameless in [false, true] {
            let watcher = Helper::watcher(nameless);
            to_front(target.window);
            target.clear();
            target.focus(DRAWN);
            user_copies_text("mine");
            let mut times = vec![];
            let mut wanted = String::new();
            for round in 0..50 {
                let text = format!("<{round} كلمة>");
                let done = kalam.put(&kalam.look(new_id()), &text);
                assert!(arrived(&done), "{round}: {done:?}");
                wanted += &text;
                times.push(done.ms);
                if !nameless {
                    // Nobody dictates faster than this; without the pause the time to put the clipboard back is counted too.
                    std::thread::sleep(ms(350));
                }
            }
            wait_for("all fifty", ms(3000), || target.text(DRAWN).len() >= wanted.len());
            assert_eq!(target.text(DRAWN), wanted);
            expect_clipboard("mine");
            report(if nameless { "paste, nameless watcher" } else { "paste, watcher" }, &times);
            println!("the watcher got a text {} times in 50 pastes (its own reads of the user's clipboard)", watcher.count());
        }
    }

    #[test]
    fn every_clipboard_format_survives() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(DRAWN);
        // A 2x2 picture, and a list of two files.
        let mut picture = vec![40, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 1, 0, 32, 0];
        picture.resize(40, 0);
        picture.extend((0..16).map(|i| i * 13));
        let mut files = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
        files.extend(utf16("C:\\a\\فاتورة.pdf\0C:\\b.txt\0"));
        let formats = [
            (13, utf16("النص نفسه")),
            (format_named("HTML Format"), b"Version:0.9\r\nStartHTML:00\r\n<b>x</b>\0".to_vec()),
            (format_named("Rich Text Format"), b"{\\rtf1 x}\0".to_vec()),
            (8, picture),
            (15, files),
            (format_named("Preferred DropEffect"), vec![2, 0, 0, 0]),
            (format_named("Kalam test format"), (0..5000).map(|i| (i % 251) as u8).collect()),
        ];
        user_copies(&formats);
        for text in ["one", "two\nlines"] {
            assert!(arrived(&kalam.dictate(text)));
            wait_for("the clipboard", ms(3000), || clipboard_bytes(13).as_deref().is_some_and(|b| b.starts_with(&formats[0].1)));
            for (format, bytes) in &formats {
                let now = clipboard_bytes(*format).unwrap_or_default();
                // Windows may round a block up.
                assert!(now.starts_with(bytes) && now.len() < bytes.len() + 32, "format {format} changed");
            }
        }
        assert_eq!(target.text(DRAWN), "onetwo\r\nlines".replace("\r\n", "\n"));
    }

    #[test]
    fn what_the_user_copies_meanwhile_wins() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(DRAWN);
        user_copies_text("old");
        assert!(arrived(&kalam.dictate("text")));
        user_copies_text("copied right after");
        std::thread::sleep(ms(1500));
        assert_eq!(clipboard_now().as_deref(), Some("copied right after"));
    }

    #[test]
    fn a_frozen_app_gets_the_text_late_or_not_at_all() {
        let Some(_desktop) = desktop() else { return };
        for which in [EDIT, DRAWN] {
            for (frozen, slow) in [(3000, 0), (10_000, 0), (0, 3000), (0, 7000)] {
                if which == EDIT && slow > 0 {
                    continue;
                }
                let (target, kalam) = (Helper::target(), Kalam::new());
                target.focus(which);
                target.slow_paste(ms(slow));
                user_copies_text("the old clipboard");
                let place = kalam.talk();
                target.freeze(ms(frozen));
                let started = Instant::now();
                let done = kalam.put(&place, "النص");
                let took = started.elapsed();
                assert!(took < ms(5000), "answered after {took:?}");
                println!("frozen {frozen} ms, slow {slow} ms, control {which}: {:?} after {took:?}", done.outcome);
                // Let it wake up and do whatever is still in its queue.
                std::thread::sleep(ms((frozen + slow).max(1) + 1500).saturating_sub(started.elapsed()));
                let text = target.text(which);
                if arrived(&done) {
                    assert_eq!(text, "النص");
                } else {
                    assert_eq!(done.outcome, InsertOutcome::Held(HoldReason::TargetBusy));
                    assert_eq!(text, "", "held means that it does not land later");
                }
                assert!(frozen + slow > 4000 || arrived(&done), "three seconds are no reason to give up");
                expect_clipboard("the old clipboard");
                kalam.no_more_answers();
            }
        }
    }

    #[test]
    fn the_text_follows_the_field_not_the_focus() {
        let Some(_desktop) = desktop() else { return };
        let (first, second, kalam) = (Helper::target(), Helper::target(), Kalam::new());
        for which in [EDIT, DRAWN] {
            first.clear();
            second.clear();
            to_front(second.window);
            second.focus(EDIT);
            to_front(first.window);
            first.focus(which);
            let place = kalam.talk();
            // Alt+Tab while the text is being worked on.
            to_front(second.window);
            let done = kalam.put(&place, MIXED);
            assert!(arrived(&done), "{done:?}");
            wait_for("the text in the first window", ms(1000), || first.text(which) == MIXED);
            assert_eq!(second.text(EDIT), "");
            wait_for("the window the user went to", ms(1500), || win32::focus_now().root == second.window);
            println!("went back, typed and returned in {:.0} ms", done.ms);

            // The same, but the user is writing in the other window.
            to_front(first.window);
            first.focus(which);
            let place = kalam.talk();
            assert_eq!(place.target.hwnd, first.window, "the visit is over; nobody pulls the user back");
            to_front(second.window);
            second.focus(EDIT);
            user_types("abc");
            wait_for("the letters", ms(1000), || second.text(EDIT).eq_ignore_ascii_case("abc"));
            let done = kalam.put(&place, "x");
            assert_eq!(done.outcome, InsertOutcome::Held(HoldReason::UserMovedOn));
            assert_eq!(win32::focus_now().root, second.window, "the focus is never stolen from someone who types");
        }

        // Another field of the same window.
        to_front(first.window);
        first.clear();
        first.focus(EDIT);
        let place = kalam.talk();
        first.focus(DRAWN);
        let done = kalam.put(&place, "first field");
        assert!(arrived(&done), "{done:?}");
        assert_eq!((first.text(EDIT).as_str(), first.text(DRAWN).as_str()), ("first field", ""));

        // The window is closed before the text is ready.
        first.focus(DRAWN);
        let place = kalam.talk();
        drop(first);
        assert_eq!(kalam.put(&place, "x").outcome, InsertOutcome::Held(HoldReason::TargetGone));
        // "Insert here"
        to_front(second.window);
        second.clear();
        second.focus(DRAWN);
        kalam.insert.insert(InsertRequest { at_current_focus: true, ..kalam.request(&place, "here") });
        assert!(arrived(&kalam.wait_done(place.id)));
        assert_eq!(second.text(DRAWN), "here");
    }

    #[test]
    fn some_fields_are_refused() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for (which, reason) in [(PASSWORD, HoldReason::Password), (READ_ONLY, HoldReason::ReadOnly), (BUTTON, HoldReason::NoTextField)] {
            target.focus(which);
            let place = kalam.talk();
            assert_eq!(kalam.put(&place, "secret").outcome, InsertOutcome::Held(reason), "{:?}", place.field);
            assert_eq!(target.text(which), "");
        }
        target.focus(PASSWORD);
        let place = kalam.look(new_id());
        for request in [
            InsertRequest { at_current_focus: true, ..kalam.request(&place, "secret") },
            InsertRequest { target: Default::default(), field: Default::default(), ..kalam.request(&place, "secret") },
        ] {
            kalam.insert.insert(request);
            assert_eq!(kalam.wait_done(place.id).outcome, InsertOutcome::Held(HoldReason::Password));
        }
        assert_eq!(target.text(PASSWORD), "");
        target.focus(EDIT);
        let done = kalam.put_by(&kalam.look(new_id()), "x", InsertMethod::CopyOnly);
        assert_eq!(done.outcome, InsertOutcome::Held(HoldReason::CopyOnly));
    }

    #[test]
    fn a_field_with_one_line_gets_one_line() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(ONE_LINE);
        assert_eq!(kalam.dictate("one\ntwo\n").outcome, InsertOutcome::Verified);
        assert_eq!(target.text(ONE_LINE), "one two");
    }

    #[test]
    fn held_modifiers_do_no_harm() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for which in [DRAWN, EDIT] {
            target.focus(which);
            for held in [&[VK_LSHIFT][..], &[VK_LCONTROL], &[VK_LMENU], &[VK_LWIN], &[VK_RCONTROL], &[VK_LCONTROL, VK_LSHIFT], &[VK_LMENU, VK_LSHIFT]] {
                target.clear();
                let place = kalam.talk();
                user_presses(&held.iter().map(|vk| (*vk, false)).collect::<Vec<_>>());
                let done = kalam.put_by(&place, "كلمة", InsertMethod::Paste);
                release_all();
                assert!(arrived(&done), "{held:?}: {done:?}");
                wait_for("the text", ms(1000), || target.text(which) == "كلمة");
                std::thread::sleep(ms(100));
                assert_eq!(target.menus(), 0, "{held:?} opened a menu");
                assert_eq!(win32::focus_now().root, target.window, "{held:?} opened the Start menu");
            }
        }
    }

    #[test]
    fn the_arabic_keyboard_layout_changes_nothing() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        assert_ne!(target.use_layout(0x401), 0, "the Arabic layout cannot be loaded");
        for which in [DRAWN, EDIT, RICH] {
            for method in [InsertMethod::Paste, InsertMethod::Type] {
                target.clear();
                target.focus(which);
                // The drawn control takes typed letters one unit at a time, so no emoji for it.
                let text = if which == DRAWN { "الـ invoice رقم 12?" } else { MIXED };
                let done = kalam.put_by(&kalam.talk(), text, method);
                assert!(arrived(&done), "{done:?}");
                wait_for("the text", ms(2000), || target.text(which) == text);
            }
        }
        target.use_layout(0x409);
    }

    #[test]
    fn typing_letter_by_letter_is_exact() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for which in [EDIT, RICH] {
            for text in texts() {
                target.clear();
                target.focus(which);
                let done = kalam.put_by(&kalam.talk(), &text, InsertMethod::Type);
                assert!(arrived(&done), "{done:?}");
                wait_for("the text", ms(8000), || target.text(which) == text);
                println!("{} characters typed in {:.0} ms", text.chars().count(), done.ms);
            }
        }
    }

    #[test]
    fn an_app_that_reads_without_a_name_is_served() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(DRAWN);
        target.nameless(true);
        user_copies_text("mine");
        assert_eq!(kalam.dictate("one").outcome, InsertOutcome::Sent, "someone took it, and that is all we know");
        wait_for("the text", ms(1000), || target.text(DRAWN) == "one");
        expect_clipboard("mine");
    }

    #[test]
    fn a_cancelled_insert_does_not_land() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(DRAWN);
        let place = kalam.talk();
        target.freeze(ms(2000));
        kalam.insert.insert(kalam.request(&place, "no"));
        std::thread::sleep(ms(300));
        kalam.insert.cancel(place.id);
        let started = Instant::now();
        assert_eq!(kalam.wait_done(place.id).outcome, InsertOutcome::Held(HoldReason::Error));
        assert!(started.elapsed() < ms(500));
        std::thread::sleep(ms(2500));
        assert_eq!(target.text(DRAWN), "");
        kalam.no_more_answers();
    }

    #[test]
    fn the_last_text_can_be_swapped_or_removed() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for which in [EDIT, RICH, DRAWN] {
            target.clear();
            target.focus(which);
            assert!(arrived(&kalam.dictate("قبل ")));
            assert!(arrived(&kalam.dictate("cleaned\ntext")));
            let done = kalam.swap("cleaned\ntext", "يعني literal words");
            assert!(arrived(&done), "{which}: {done:?}");
            wait_for("the other wording", ms(1000), || target.text(which) == "قبل يعني literal words");
            let done = kalam.swap("يعني literal words", "");
            assert!(arrived(&done), "{which}: {done:?}");
            wait_for("nothing but the start", ms(1000), || target.text(which) == "قبل ");
            // It is not there any more, so nothing may happen.
            let done = kalam.swap("يعني literal words", "x");
            assert_eq!(done.outcome, InsertOutcome::Held(HoldReason::Error));
            assert_eq!(target.text(which), "قبل ");
        }
        // The user went on writing: Ctrl+Z would now take back their letters.
        assert!(arrived(&kalam.dictate("ours")));
        user_types("mine");
        wait_for("the letters", ms(1000), || target.text(DRAWN).to_lowercase().ends_with("oursmine"));
        assert_eq!(kalam.swap("ours", "x").outcome, InsertOutcome::Held(HoldReason::Error));
    }

    #[test]
    fn a_selection_is_read_and_the_clipboard_put_back() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        user_copies_text("mine");
        let read = || {
            let (answer, answers) = channel();
            let started = Instant::now();
            kalam.insert.read_selection(kalam_app::context::target_now(), move |text| drop(answer.send(text)));
            let text = answers.recv_timeout(ms(1000)).expect("always answered");
            assert!(started.elapsed() < ms(700), "{:?}", started.elapsed());
            text
        };
        target.focus(DRAWN);
        assert_eq!(read().as_deref(), Some("the drawn selection"));
        expect_clipboard("mine");
        target.focus(EDIT);
        assert!(arrived(&kalam.dictate("النص المختار")));
        assert_eq!(read(), None);
        target.select_all(EDIT);
        assert_eq!(read().as_deref(), Some("النص المختار"));
        target.focus(BUTTON);
        assert_eq!(read(), None, "nothing to copy there");
        target.freeze(ms(1500));
        assert_eq!(read(), None);
        std::thread::sleep(ms(1600));

        // A voice edit gets it with the context.
        target.focus(DRAWN);
        let place = kalam.look_with(new_id(), kalam_app::context::ReadOptions { text: true, selection: true, ..Default::default() });
        assert_eq!(place.field.selection.as_deref(), Some("the drawn selection"));
        expect_clipboard("mine");
    }

    #[test]
    fn leaving_the_program_gives_the_clipboard_back() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(DRAWN);
        user_copies_text("mine");
        kalam.insert.insert(kalam.request(&kalam.talk(), "last words"));
        kalam.insert.shutdown();
        assert_eq!(target.text(DRAWN), "last words");
        assert_eq!(clipboard_now().as_deref(), Some("mine"));
    }

    /// The texts in the Win+V list, or why it cannot be read here.
    fn clipboard_history() -> Result<String, String> {
        const SCRIPT: &str = r#"
Add-Type -AssemblyName System.Runtime.WindowsRuntime
[Windows.ApplicationModel.DataTransfer.Clipboard, Windows.ApplicationModel.DataTransfer, ContentType=WindowsRuntime] | Out-Null
[Windows.ApplicationModel.DataTransfer.ClipboardHistoryItemsResult, Windows.ApplicationModel.DataTransfer, ContentType=WindowsRuntime] | Out-Null
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
function Await($operation, $type) { $t = $asTask.MakeGenericMethod($type).Invoke($null, @($operation)); if (-not $t.Wait(8000)) { throw 'timeout' }; $t.Result }
$result = Await ([Windows.ApplicationModel.DataTransfer.Clipboard]::GetHistoryItemsAsync()) ([Windows.ApplicationModel.DataTransfer.ClipboardHistoryItemsResult])
"status=$($result.Status)"
foreach ($item in $result.Items) { "item=" + (Await ($item.Content.GetTextAsync()) ([string])) }
"#;
        let script = temp_folder("history").join("history.ps1");
        std::fs::write(&script, SCRIPT).map_err(|e| e.to_string())?;
        let mut command = Command::new("powershell.exe");
        let output = command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).output().map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if text.contains("status=Success") { Ok(text) } else { Err(format!("{text} {}", String::from_utf8_lossy(&output.stderr))) }
    }

    #[test]
    fn a_dictation_is_not_in_the_clipboard_history() {
        let Some(_desktop) = desktop() else { return };
        let key = r"HKCU\Software\Microsoft\Clipboard";
        let _ = Command::new("reg").args(["add", key, "/v", "EnableClipboardHistory", "/t", "REG_DWORD", "/d", "1", "/f"]).output();
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(DRAWN);
        std::thread::sleep(ms(1500));
        user_copies_text("copied by the user");
        std::thread::sleep(ms(1500));
        assert!(arrived(&kalam.dictate("dictated words")));
        std::thread::sleep(ms(1500));
        kalam.insert.copy("copied on purpose".into());
        std::thread::sleep(ms(1500));
        match clipboard_history() {
            Ok(history) => {
                println!("history: {history}");
                assert!(!history.contains("dictated words"));
                assert!(history.contains("copied on purpose") && history.contains("copied by the user"), "the list works");
                assert_eq!(history.matches("copied by the user").count(), 1, "giving it back does not list it again");
            }
            Err(why) => println!("the history cannot be read here: {why}"),
        }
    }

    #[test]
    fn being_idle_costs_nothing_and_nothing_leaks() {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount, GetProcessTimes};
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        target.focus(DRAWN);
        let handles = || {
            let mut count = 0;
            unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }.unwrap();
            count
        };
        let busy = || {
            let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user) }.unwrap();
            (u64::from(kernel.dwLowDateTime) + u64::from(user.dwLowDateTime)) as f64 / 10_000.0
        };
        let spent_in = |seconds: u64| {
            let start = busy();
            std::thread::sleep(Duration::from_secs(seconds));
            busy() - start
        };
        std::thread::sleep(ms(500));
        let idle = spent_in(5);
        println!("{idle:.1} ms of processor time in 5 idle seconds");
        assert!(idle < 20.0);
        let round = || assert!(arrived(&kalam.put(&kalam.look(new_id()), "x")));
        (0..10).for_each(|_| round());
        std::thread::sleep(ms(1500));
        let before = handles();
        (0..60).for_each(|_| round());
        std::thread::sleep(ms(1500));
        let after = handles();
        println!("handles: {before} before, {after} after 60 inserts");
        assert!(after <= before + 5, "handles leak: {before} -> {after}");
        // For a minute the keys are watched, in case the text is to be taken back.
        let watching = spent_in(10);
        println!("{watching:.1} ms of processor time in 10 seconds after a dictation");
        assert!(watching < 100.0);
    }

    // ------------------------------------------------------------------ real programs

    #[test]
    fn notepad() {
        let Some(_desktop) = desktop() else { return };
        let kalam = Kalam::new();
        let program = launch(&mut Command::new("notepad.exe"), w!("Notepad"));
        std::thread::sleep(ms(500));
        let place = kalam.talk();
        println!("Notepad: {:?} {:?}", place.target, place.field);
        user_copies_text("mine");
        let done = kalam.put(&place, MIXED);
        assert_eq!(done.outcome, InsertOutcome::Verified);
        let again = kalam.talk();
        assert_eq!(again.field.before.as_deref(), Some(MIXED));
        expect_clipboard("mine");
        drop(program);
    }

    #[test]
    fn edge() {
        let Some(_desktop) = desktop() else { return };
        let Some(edge) = Edge::start("textarea") else { return println!("Edge is not installed") };
        let kalam = Kalam::new();
        user_copies_text("mine");
        let text = "السلام عليكم يا Ahmed\nsecond line 😀";
        // Edge itself can stand still for a moment, as when its graphics process dies. Kalam then cannot read
        // the field in time, but the text has to arrive all the same.
        let mut late = 0;
        for field in ["textarea", "rich"] {
            if field != "textarea" {
                edge.open(field);
            }
            let mut wanted = String::new();
            let mut times = vec![];
            for round in 0..12 {
                let more = if round == 0 { text.to_string() } else { format!(" [{round} كلمة]") };
                let place = kalam.talk();
                let answered = place.field.state != FieldState::Unknown;
                late += usize::from(!answered);
                assert!(late <= 1, "{field} {round}: {:?}", place.field);
                assert!(!answered || place.field.state == FieldState::Editable, "{field} {round}: {:?}", place.field);
                let done = kalam.put(&place, &more);
                println!("Edge {field} {round}: {:?} {:.1} ms", done.outcome, done.ms);
                if done.outcome != InsertOutcome::Verified {
                    println!("before: {:?}\nnow: {:?}", place.field, kalam.look(new_id()).field);
                }
                assert!(arrived(&done), "{field} {round}: {done:?} {:?}", place.field);
                wanted += &more;
                edge.wait_for(field, &wanted);
                if round > 0 && answered {
                    assert_eq!(done.outcome, InsertOutcome::Verified, "{field} {round}");
                }
                times.push(done.ms);
            }
            expect_clipboard("mine");
            report(&format!("Edge {field}"), &times);
            let last = " [11 كلمة]";
            let done = kalam.swap(last, " نهاية");
            assert!(arrived(&done), "{done:?}");
            edge.wait_for(field, &(wanted.strip_suffix(last).unwrap().to_string() + " نهاية"));
        }

        edge.open("line");
        assert!(arrived(&kalam.dictate("one\ntwo")));
        edge.wait_for("line", "one two");

        // The page is busy for 2.5 s after Ctrl+V; the window itself answers all the time.
        edge.open("busy");
        let done = kalam.dictate("patience");
        assert!(arrived(&done), "{done:?}");
        edge.wait_for("busy", "patience");
        println!("busy page: {:?} after {:.0} ms", done.outcome, done.ms);
        expect_clipboard("mine");

        for (field, reason) in [("password", HoldReason::Password), ("readonly", HoldReason::ReadOnly), ("button", HoldReason::NoTextField)]
        {
            edge.open(field);
            let place = kalam.talk();
            println!("{field}: {:?}", place.field);
            let done = kalam.put(&place, "x");
            assert_eq!(done.outcome, InsertOutcome::Held(reason), "{field}: {:?}", place.field);
        }
        // A page without a text box looks like one that draws its own (Google Docs), so it is tried, but never called a success.
        edge.open("nothing");
        let done = kalam.dictate("x");
        assert!(matches!(done.outcome, InsertOutcome::Sent | InsertOutcome::Held(HoldReason::NoTextField)), "{done:?}");
    }

    #[test]
    fn edge_goes_back_to_the_field_but_not_to_a_hidden_tab() {
        let Some(_desktop) = desktop() else { return };
        let Some(edge) = Edge::start("textarea") else { return println!("Edge is not installed") };
        let (other, kalam) = (Helper::target(), Kalam::new());
        other.focus(EDIT);
        to_front(edge.program.window);
        kalam.talk();
        let place = kalam.talk();
        // Tab: the next field of the same page.
        user_presses(&[(VK_TAB, false), (VK_TAB, true)]);
        std::thread::sleep(ms(200));
        let done = kalam.put(&place, "first");
        assert!(arrived(&done), "{done:?}");
        edge.wait_for("textarea", "first");
        // Another window.
        let place = kalam.talk();
        to_front(other.window);
        let done = kalam.put(&place, " second");
        assert!(arrived(&done), "{done:?}");
        edge.wait_for("textarea", "first second");
        assert_eq!(other.text(EDIT), "");
        // Another tab.
        to_front(edge.program.window);
        let place = kalam.talk();
        edge.open("rich");
        let done = kalam.put(&place, "lost");
        assert_eq!(done.outcome, InsertOutcome::Held(HoldReason::TargetGone));
        assert!(!win32::title_of(edge.program.window).contains("lost"));
    }

    #[test]
    fn terminals() {
        let Some(_desktop) = desktop() else { return };
        let mut hosts = vec![("conhost.exe".to_string(), w!("ConsoleWindowClass"))];
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        match [format!(r"{local}\Microsoft\WindowsApps\wt.exe"), r"C:\Program Files\WindowsApps\wt.exe".into()].into_iter().find(|exe| std::path::Path::new(exe).exists()) {
            Some(exe) => hosts.push((exe, w!("CASCADIA_HOSTING_WINDOW_CLASS"))),
            None => println!("Windows Terminal is not installed"),
        }
        for (i, (host, class)) in hosts.into_iter().enumerate() {
            let file = temp_folder("terminal").join(format!("{i}.txt"));
            // Waits for one line and writes it to a file. Read-Host reads Unicode like every shell does; programs that read
            // bytes get "?" for Arabic from a console with an old code page, whoever types it.
            let script = temp_folder("terminal").join("read.ps1");
            std::fs::write(&script, "$x = Read-Host; [IO.File]::WriteAllText($args[0], $x)").unwrap();
            let line = format!("powershell.exe -NoProfile -ExecutionPolicy Bypass -File {} {}", script.display(), file.display());
            let program = launch_from_shell(&host, &line, class);
            std::thread::sleep(ms(5000));
            to_front(program.window);
            let kalam = Kalam::new();
            user_copies_text("mine");
            let place = kalam.talk();
            assert_eq!(place.target.kind, AppKind::Terminal, "{:?}", place.target);
            let done = kalam.put(&place, "1. echo one\n2. فاتورة two\n");
            println!("{host}: {:?} after {:.1} ms, {:?}", done.outcome, done.ms, place.target);
            assert!(arrived(&done), "{done:?}");
            expect_clipboard("mine");
            std::thread::sleep(ms(500));
            assert!(!file.exists(), "nothing may be executed");
            user_presses(&[(VK_RETURN, false), (VK_RETURN, true)]);
            wait_for("the line", ms(5000), || std::fs::read_to_string(&file).is_ok_and(|text| !text.is_empty()));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "1. echo one 2. فاتورة two");
        }
    }

    #[test]
    fn a_window_of_an_administrator_is_left_alone() {
        let Some(_desktop) = desktop() else { return };
        let target = Helper::target();
        target.focus(EDIT);
        let answer = temp_folder("rights").join("answer.txt");
        if as_normal_user("normal user", &[("KALAM_ANSWER", &answer.to_string_lossy())]).is_none() {
            return println!("cannot start a process with fewer rights here");
        }
        let answer = std::fs::read_to_string(&answer).expect("the normal user answered");
        assert_eq!(answer, "elevated=true outcome=Held(Elevated)");
        assert_eq!(target.text(EDIT), "");
    }
}
