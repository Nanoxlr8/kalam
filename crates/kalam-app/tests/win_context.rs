//! What Kalam sees of the window in front, checked against windows whose content we know.
#[cfg(not(windows))]
#[path = "../src/context/apps.rs"]
#[allow(dead_code)]
mod apps;
#[cfg(not(windows))]
#[path = "../src/context/field.rs"]
#[allow(dead_code)]
mod field;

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
    use kalam_app::context::{target_now, ReadOptions};
    use kalam_core::{AppKind, FieldState};
    use std::process::Command;
    use std::time::Instant;
    use windows::core::w;
    use windows::Win32::UI::Input::KeyboardAndMouse::*;

    #[test]
    fn the_window_in_front() {
        let Some(_desktop) = desktop() else { return };
        let target = Helper::target();
        target.focus(EDIT);
        let seen = target_now();
        assert_eq!((seen.hwnd, seen.focus_hwnd), (target.window, target.child(EDIT)));
        assert_eq!((seen.focus_class.as_str(), seen.title.as_str()), ("Edit", "Kalam test target"));
        assert_eq!(seen.pid, seen.focus_pid);
        assert!(seen.exe.starts_with("win_context") && !seen.elevated && !seen.label.is_empty(), "{seen:?}");
        let times: Vec<f32> = (0..300)
            .map(|_| {
                let started = Instant::now();
                target_now();
                started.elapsed().as_secs_f32() * 1000.0
            })
            .collect();
        report("window facts", &times);
    }

    #[test]
    fn classic_controls() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for which in [EDIT, RICH] {
            target.focus(which);
            assert!(arrived(&kalam.dictate("سطر أول\nhello world")));
            for _ in 0..5 {
                user_presses(&[(VK_LEFT, false), (VK_LEFT, true)]);
            }
            std::thread::sleep(ms(100));
            let field = kalam.look(new_id()).field;
            assert_eq!(field.state, FieldState::Editable);
            assert_eq!((field.before.as_deref(), field.after.as_deref()), (Some("سطر أول\nhello "), Some("world")), "{which}");
            assert_eq!((field.multiline, field.selection.as_deref()), (Some(true), None));
            let caret = field.caret.expect("a caret");
            assert!(caret[0] > 40 && caret[1] > 40 && caret[3] > caret[1], "{caret:?}");
            target.select_all(which);
            let field = kalam.look(new_id()).field;
            assert_eq!(field.selection.as_deref().map(str::trim_end), Some("سطر أول\nhello world"));
        }
        for (which, state) in [
            (PASSWORD, FieldState::Password),
            (READ_ONLY, FieldState::ReadOnly),
            (ONE_LINE, FieldState::Editable),
            (DRAWN, FieldState::Unknown),
            (BUTTON, FieldState::NotText),
        ] {
            target.focus(which);
            let field = kalam.look(new_id()).field;
            assert_eq!(field.state, state, "{which}: {field:?}");
        }
        // Nothing is read where the user does not want it.
        target.focus(EDIT);
        let exe = target_now().exe;
        for options in [ReadOptions::default(), ReadOptions { text: true, private: vec![exe.to_uppercase()], selection: false }] {
            let field = kalam.look_with(new_id(), options).field;
            assert_eq!((field.before, field.after, field.selection), (None, None, None));
        }
    }

    #[test]
    fn an_app_that_hangs_costs_nothing() {
        let Some(_desktop) = desktop() else { return };
        let (target, kalam) = (Helper::target(), Kalam::new());
        for which in [EDIT, DRAWN] {
            target.focus(which);
            target.freeze(ms(2500));
            for _ in 0..2 {
                let started = Instant::now();
                let place = kalam.look(new_id());
                assert!(started.elapsed() < ms(900), "{:?}", started.elapsed());
                assert_eq!(place.target.hwnd, target.window, "the window is known all the same");
            }
            std::thread::sleep(ms(2600));
        }
        // It answers pings but not UI Automation.
        target.focus(DRAWN);
        target.stuck_for_uia(ms(3000));
        for round in 0..4 {
            let started = Instant::now();
            let place = kalam.look(new_id());
            println!("stuck in UI Automation, question {round}: {:?}", started.elapsed());
            assert!(started.elapsed() < ms(900));
            assert_eq!(place.field.state, FieldState::Unknown, "not knowing never blocks");
        }
        target.stuck_for_uia(ms(0));
    }

    #[test]
    fn known_programs_have_names_and_kinds() {
        let Some(_desktop) = desktop() else { return };
        let kalam = Kalam::new();
        {
            let _program = launch(&mut Command::new("notepad.exe"), w!("Notepad"));
            let place = kalam.talk();
            assert_eq!((place.target.label.as_str(), place.target.kind), ("Notepad", AppKind::Document));
            assert_eq!((place.field.state, place.field.before.as_deref()), (FieldState::Editable, Some("")));
        }
        {
            let _program = launch_from_shell("conhost.exe", "cmd.exe /k", w!("ConsoleWindowClass"));
            let place = kalam.talk();
            assert_eq!(place.target.kind, AppKind::Terminal, "{:?}", place.target);
        }
    }

    #[test]
    fn fields_of_a_web_page() {
        let Some(_desktop) = desktop() else { return };
        let Some(edge) = Edge::start("textarea") else { return println!("Edge is not installed") };
        let kalam = Kalam::new();
        let mut times = vec![];
        for field in ["textarea", "rich"] {
            if field != "textarea" {
                edge.open(field);
            }
            let first = kalam.look(new_id());
            println!("{field}, first look: {:?}", first.field);
            if field == "textarea" {
                assert_eq!((first.field.before.as_deref(), first.field.after.as_deref()), (Some(""), Some("")), "the label is not text");
            }
            assert_eq!((first.target.label.as_str(), first.target.kind), ("Edge", AppKind::Browser));
            assert!(arrived(&kalam.dictate("hello عالم world")));
            for _ in 0..5 {
                user_presses(&[(VK_LEFT, false), (VK_LEFT, true)]);
            }
            std::thread::sleep(ms(400));
            for _ in 0..10 {
                let started = Instant::now();
                let place = kalam.look(new_id());
                times.push(started.elapsed().as_secs_f32() * 1000.0);
                assert_eq!(place.field.state, FieldState::Editable);
                assert_eq!((place.field.before.as_deref(), place.field.after.as_deref()), (Some("hello عالم "), Some("world")));
                assert!(place.field.caret.is_some(), "{:?}", place.field);
            }
            assert_eq!(kalam.look(new_id()).field.multiline, Some(true), "{field}");
            user_presses(&[(VK_LCONTROL, false), (VK_A, false), (VK_A, true), (VK_LCONTROL, true)]);
            std::thread::sleep(ms(300));
            assert_eq!(kalam.look(new_id()).field.selection.as_deref().map(str::trim), Some("hello عالم world"));
        }
        report("Edge, full look", &times);
    }
}
