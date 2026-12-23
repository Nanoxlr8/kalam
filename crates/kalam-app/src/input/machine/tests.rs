use super::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use HotkeyId::{Dictate, EditSelection, PasteLast};
use InputEvent::*;

const F8: u16 = 0x77;
const F9: u16 = 0x78;
const LCTRL: u16 = 0xA2;
const LSHIFT: u16 = 0xA0;
const LALT: u16 = 0xA4;
const LWIN: u16 = 0x5B;

/// Windows as far as the hotkeys can see it.
#[derive(Default)]
struct Fake {
    down: HashSet<Key>,
    /// Keys some other program owns.
    taken: HashSet<(Mods, u16)>,
    ours: HashMap<i32, (Mods, u16)>,
    mouse: HashSet<(MouseButton, Mods)>,
    timers: HashMap<Timer, (Duration, Instant)>,
    clock: Rc<std::cell::Cell<Option<Instant>>>,
    hearing: bool,
    elevated: bool,
    masked: u32,
    known: [Known; 3],
}

impl Os for Fake {
    fn register(&mut self, id: i32, mods: Mods, vk: u16) -> bool {
        let free = !self.taken.contains(&(mods, vk)) && !self.ours.values().any(|key| *key == (mods, vk));
        if free {
            assert!(self.ours.insert(id, (mods, vk)).is_none(), "id {id} is used twice");
        }
        free
    }
    fn unregister(&mut self, id: i32) {
        self.ours.remove(&id);
    }
    fn hear_keyboard(&mut self, on: bool) {
        assert_ne!(self.hearing, on, "switched for nothing");
        self.hearing = on;
    }
    fn grab_mouse(&mut self, wanted: &[(MouseButton, Mods)]) {
        self.mouse = wanted.iter().copied().collect();
    }
    fn set_timer(&mut self, timer: Timer, every: Option<Duration>) {
        let now = self.clock.get().unwrap_or_else(Instant::now);
        match every {
            Some(every) => self.timers.insert(timer, (every, now + every)),
            None => self.timers.remove(&timer),
        };
    }
    fn is_down(&self, key: Key) -> bool {
        !self.elevated && self.down.contains(&key)
    }
    fn mods_down(&self) -> Mods {
        let mods = [(LCTRL, Mods::CTRL), (LSHIFT, Mods::SHIFT), (LALT, Mods::ALT), (LWIN, Mods::WIN)];
        let plain = mods.into_iter().filter(|(vk, _)| self.down.contains(&Key::Vk(*vk))).map(|(_, one)| one);
        plain.chain(self.down.contains(&Key::RightCtrl).then_some(Mods::CTRL)).fold(Mods::NONE, Mods::with)
    }
    fn front_is_elevated(&self) -> bool {
        self.elevated
    }
    fn tap_mask_key(&mut self) {
        self.masked += 1;
    }
    fn publish(&mut self, known: [Known; 3]) {
        self.known = known;
    }
}

type Heard = Rc<RefCell<Vec<InputEvent>>>;

struct Rig<E: FnMut(InputEvent)> {
    machine: Machine<Fake, E>,
    heard: Heard,
    now: Instant,
}

fn names(dictate: &str, paste_last: &str, edit_selection: &str) -> Hotkeys {
    Hotkeys { dictate: dictate.into(), paste_last: paste_last.into(), edit_selection: edit_selection.into() }
}

fn rig_with(os: Fake, hotkeys: Hotkeys) -> Rig<impl FnMut(InputEvent)> {
    let heard = Heard::default();
    let sink = heard.clone();
    let now = Instant::now();
    os.clock.set(Some(now));
    let mut rig = Rig { machine: Machine::new(os, move |e| sink.borrow_mut().push(e)), heard, now };
    rig.machine.set_hotkeys(now, hotkeys);
    rig
}

fn rig() -> Rig<impl FnMut(InputEvent)> {
    rig_with(Fake::default(), names("f8", "shift+f8", "ctrl+f8"))
}

fn key_of(vk: u16) -> Key {
    if vk == VK_RCTRL {
        Key::RightCtrl
    } else {
        Key::Vk(vk)
    }
}

impl<E: FnMut(InputEvent)> Rig<E> {
    fn set_clock(&mut self, now: Instant) {
        self.now = now;
        self.machine.os.clock.set(Some(now));
    }

    fn wait(&mut self, ms: u64) -> &mut Self {
        let end = self.now + Duration::from_millis(ms);
        // Timers run, and repeat, as Windows would run them.
        while let Some((timer, due)) =
            self.machine.os.timers.iter().map(|(t, (_, due))| (*t, *due)).min_by_key(|(_, due)| *due)
        {
            if due > end {
                break;
            }
            self.set_clock(due);
            if let Some((every, next)) = self.machine.os.timers.get_mut(&timer) {
                *next += *every;
            }
            self.machine.on_timer(self.now, timer);
        }
        self.set_clock(end);
        self
    }

    /// What Windows does with a key press: our hotkeys take it, and raw input hears it.
    fn down(&mut self, vk: u16) -> &mut Self {
        self.machine.os.down.insert(key_of(vk));
        self.raw(vk, false);
        let mods = self.machine.os.mods_down();
        let hotkey = self.machine.os.ours.iter().find(|(_, key)| **key == (mods, vk)).map(|(id, _)| *id);
        if let Some(id) = hotkey.filter(|_| mod_of(vk).is_none()) {
            self.machine.on_hotkey(self.now, id);
        }
        self
    }

    fn up(&mut self, vk: u16) -> &mut Self {
        self.machine.os.down.remove(&key_of(vk));
        self.raw(vk, true)
    }

    fn raw(&mut self, vk: u16, up: bool) -> &mut Self {
        if self.machine.os.hearing {
            self.machine.on_key(self.now, vk, up);
        }
        self
    }

    /// The events since the last call.
    fn heard(&mut self) -> Vec<InputEvent> {
        self.heard.borrow_mut().drain(..).collect()
    }

    #[track_caller]
    fn expect(&mut self, wanted: &[fn(&InputEvent) -> bool]) -> &mut Self {
        let heard = self.heard();
        let fits = heard.len() == wanted.len() && heard.iter().zip(wanted).all(|(event, want)| want(event));
        assert!(fits, "{heard:?}");
        self
    }

    #[track_caller]
    fn assert_idle(&self) {
        let os = &self.machine.os;
        assert!(!os.hearing && os.timers.is_empty(), "idle means idle: {:?}", os.timers);
        assert!(os.ours.keys().all(|id| *id <= 3), "nothing extra is taken: {:?}", os.ours);
    }
}

macro_rules! is {
    ($($pattern:pat),* $(,)?) => { &[$(|event: &InputEvent| matches!(event, $pattern)),*] };
}

#[test]
fn hold_and_release_is_one_down_and_one_up_with_the_right_times() {
    let mut rig = rig();
    rig.assert_idle();
    let pressed = rig.now;
    rig.down(F8).wait(1000);
    assert_eq!(rig.heard(), [Down(Dictate, pressed)]);
    let released = rig.now;
    rig.up(F8);
    assert_eq!(rig.heard(), [Up(Dictate, released)]);
    rig.wait(5000).expect(is![]).assert_idle();
}

#[test]
fn modifiers_must_match_exactly() {
    let mut rig = rig();
    rig.down(LSHIFT).down(F8).up(F8).up(LSHIFT).expect(is![Down(PasteLast, _), Up(PasteLast, _)]);
    rig.down(LCTRL).down(F8).wait(500).up(LCTRL).expect(is![Down(EditSelection, _)]);
    rig.up(F8).expect(is![Up(EditSelection, _)]);
    rig.down(LCTRL).down(LSHIFT).down(F8).up(F8).up(LSHIFT).up(LCTRL).expect(is![]);
    rig.assert_idle();
}

#[test]
fn r21_a_lost_release_is_found_within_one_look() {
    let mut rig = rig();
    rig.down(F8).wait(400).expect(is![Down(..)]);
    rig.machine.os.down.clear(); // Raw input never says so.
    rig.wait(15).expect(is![Up(Dictate, _)]).assert_idle();
}

#[test]
fn a_release_that_was_queued_behind_the_next_press_does_not_end_it() {
    let mut rig = rig();
    rig.down(F8).wait(5).expect(is![Down(..)]);
    // Up and down again before the thread got to run: WM_HOTKEY overtakes the raw release.
    rig.machine.on_hotkey(rig.now, 1);
    rig.raw(F8, true).expect(is![Up(..), Down(..)]);
    rig.wait(300).expect(is![]);
    rig.up(F8).expect(is![Up(..)]).assert_idle();
}

#[test]
fn two_hundred_quick_presses_are_two_hundred_pairs() {
    let mut rig = rig();
    for i in 0..200 {
        rig.down(F8).wait(i % 40).up(F8).wait(i % 7);
    }
    let heard = rig.heard();
    assert_eq!(heard.len(), 400);
    assert!(heard.chunks(2).all(|pair| matches!(pair, [Down(Dictate, a), Up(Dictate, b)] if a <= b)));
    rig.assert_idle();
}

#[test]
fn a_modifier_pressed_while_holding_does_not_start_another_job() {
    let mut rig = rig();
    rig.down(F8).down(LSHIFT).down(F8).wait(100).expect(is![Down(Dictate, _)]);
    rig.up(F8).expect(is![Up(Dictate, _)]);
}

#[test]
fn space_never_leaks_into_the_app_when_the_modifiers_go_up_first() {
    let mut rig = rig_with(Fake::default(), names("ctrl+win+space", "", ""));
    rig.down(LCTRL).down(LWIN).down(VK_SPACE).expect(is![Down(..)]);
    let taken: HashSet<_> = rig.machine.os.ours.values().copied().collect();
    assert!(Mods::all().all(|mods| taken.contains(&(mods, VK_SPACE))), "every repeat is ours: {taken:?}");
    rig.up(LCTRL).down(VK_SPACE).up(LWIN).down(VK_SPACE).expect(is![]);
    rig.up(VK_SPACE).expect(is![Up(..)]).assert_idle();
}

#[test]
fn letting_go_of_alt_opens_no_menu() {
    let mut rig = rig_with(Fake::default(), names("alt+f9", "ctrl+alt+f9", ""));
    rig.down(LALT).down(F9).up(F9);
    assert_eq!(rig.machine.os.masked, 1);
    rig.down(LCTRL).down(F9).up(F9);
    assert_eq!(rig.machine.os.masked, 1, "Ctrl+Alt never opens one");
}

#[test]
fn esc_is_only_ours_while_asked_for() {
    let mut rig = rig();
    rig.down(VK_ESC).up(VK_ESC).expect(is![]);
    rig.machine.grab_esc(true);
    rig.down(VK_ESC).up(VK_ESC).expect(is![Esc]);
    rig.machine.grab_esc(true);
    rig.machine.grab_esc(false);
    rig.down(VK_ESC).up(VK_ESC).expect(is![]).assert_idle();
}

#[test]
fn esc_works_with_the_hotkeys_own_modifier_down_and_when_another_app_owns_it() {
    let mut rig = rig();
    rig.down(LCTRL).down(F8);
    rig.machine.grab_esc(true);
    rig.down(VK_ESC).up(VK_ESC).expect(is![Down(EditSelection, _), Esc]);
    rig.machine.grab_esc(false);
    rig.up(F8).up(LCTRL).assert_idle();

    let mut rig = rig_with(Fake { taken: [(Mods::NONE, VK_ESC)].into(), ..Fake::default() }, names("f8", "", ""));
    rig.machine.grab_esc(true);
    rig.down(VK_ESC).up(VK_ESC).expect(is![Esc]);
    rig.machine.grab_esc(false);
    rig.assert_idle();
}

#[test]
fn right_ctrl_alone_is_a_hotkey_and_the_left_one_is_not() {
    let mut rig = rig_with(Fake::default(), names("right ctrl", "", ""));
    assert!(rig.machine.os.hearing && rig.machine.os.timers.is_empty(), "listens, but never polls while idle");
    rig.down(LCTRL).wait(500).up(LCTRL).expect(is![]);
    // A held key repeats.
    rig.down(VK_RCTRL).wait(500).down(VK_RCTRL).wait(33).down(VK_RCTRL).wait(33).expect(is![Down(Dictate, _)]);
    rig.up(VK_RCTRL).expect(is![Up(Dictate, _)]);
    rig.down(VK_RCTRL).wait(80).up(VK_RCTRL).expect(is![Down(..), Up(..)]);
}

#[test]
fn right_ctrl_in_a_shortcut_is_taken_back() {
    let mut rig = rig_with(Fake::default(), names("right ctrl", "", ""));
    rig.down(VK_RCTRL).wait(100).down(0x43).expect(is![Down(..), TakeBack(Dictate), Up(..)]);
    rig.up(0x43).down(VK_RCTRL).up(VK_RCTRL).expect(is![]); // still the same press
    rig.down(VK_RCTRL).wait(100);
    rig.machine.os.down.insert(Key::Vk(1)); // Ctrl+click
    rig.wait(20).expect(is![Down(..), TakeBack(_), Up(..)]);
    rig.machine.os.down.remove(&Key::Vk(1));
    rig.up(VK_RCTRL);
    // Later on it is somebody typing while they dictate.
    rig.down(VK_RCTRL).wait(300).down(0x43).up(0x43).expect(is![Down(..)]);
    rig.up(VK_RCTRL).expect(is![Up(..)]);
    rig.down(LSHIFT).down(VK_RCTRL).up(VK_RCTRL).up(LSHIFT).expect(is![]);
}

#[test]
fn right_ctrl_works_again_after_its_release_got_lost() {
    let mut rig = rig_with(Fake::default(), names("right ctrl", "", ""));
    rig.down(VK_RCTRL).wait(400);
    rig.machine.os.down.clear();
    rig.wait(3000).expect(is![Down(..), Up(..)]);
    rig.down(VK_RCTRL).wait(400).up(VK_RCTRL).expect(is![Down(..), Up(..)]);
}

#[test]
fn side_buttons_work_like_keys() {
    let mut rig = rig_with(Fake::default(), names("mouse4", "shift+mouse4", ""));
    assert_eq!(rig.machine.os.mouse, [(MouseButton::Back, Mods::NONE), (MouseButton::Back, Mods::SHIFT)].into());
    let key = Key::Mouse(MouseButton::Back);
    rig.machine.os.down.insert(key);
    rig.machine.on_mouse(rig.now, MouseButton::Back, Mods::NONE, false);
    rig.wait(500).expect(is![Down(Dictate, _)]);
    assert!(!rig.machine.os.hearing, "no reason to listen to the keyboard");
    rig.machine.on_mouse(rig.now, MouseButton::Back, Mods::NONE, true);
    rig.expect(is![Up(Dictate, _)]);
    rig.machine.on_mouse(rig.now, MouseButton::Back, Mods::SHIFT, false);
    rig.expect(is![Down(PasteLast, _)]);
    rig.machine.os.down.remove(&key); // The release happened behind an administrator prompt.
    rig.wait(20).expect(is![Up(PasteLast, _)]);
    rig.machine.on_mouse(rig.now, MouseButton::Back, Mods::NONE, true);
    rig.expect(is![]).assert_idle();
}

#[test]
fn over_an_elevated_window_a_press_is_a_tap() {
    let mut rig = rig();
    rig.machine.os.elevated = true;
    rig.down(F8);
    let now = rig.now;
    assert_eq!(rig.heard(), [Down(Dictate, now), TapOnly(Dictate), Up(Dictate, now)]);
    rig.assert_idle();
}

#[test]
fn a_key_that_stays_taken_is_reported_once() {
    let mut rig = rig_with(Fake { taken: [(Mods::NONE, F8)].into(), ..Fake::default() }, names("f8", "f9", ""));
    rig.expect(is![]);
    rig.wait(10_000);
    assert_eq!(rig.heard(), [Unavailable(Dictate, KeyProblem::InUse)]);
    rig.assert_idle();
    rig.machine.set_hotkeys(rig.now, names("f8", "f9", ""));
    rig.machine.on_resume();
    rig.wait(10_000).expect(is![Resume]);
    // The other program is gone.
    rig.machine.os.taken.clear();
    rig.machine.on_resume();
    rig.down(F8).up(F8).expect(is![Resume, Down(Dictate, _), Up(..)]);
}

#[test]
fn a_shortcut_of_windows_is_not_blamed_on_another_program() {
    let taken = [(Mods::CTRL.with(Mods::WIN), VK_SPACE)].into();
    let mut rig = rig_with(Fake { taken, ..Fake::default() }, names("ctrl+win+space", "", ""));
    rig.wait(10_000);
    assert_eq!(rig.heard(), [Unavailable(Dictate, KeyProblem::Reserved)]);
}

#[test]
fn a_key_that_is_free_a_moment_later_is_never_reported() {
    let mut rig = rig_with(Fake { taken: [(Mods::NONE, F8)].into(), ..Fake::default() }, names("f8", "", ""));
    rig.wait(1000);
    rig.machine.os.taken.clear();
    rig.wait(5000).down(F8).up(F8).expect(is![Down(..), Up(..)]).assert_idle();
}

#[test]
fn keys_that_cannot_work_are_refused_with_the_reason() {
    let mut rig = rig_with(Fake::default(), names("f12", "space", "nonsense"));
    assert_eq!(
        rig.heard(),
        [
            Unavailable(Dictate, KeyProblem::Reserved),
            Unavailable(PasteLast, KeyProblem::TypesText),
            Unavailable(EditSelection, KeyProblem::Unknown)
        ]
    );
    assert!(rig.machine.os.ours.is_empty());
    rig.machine.set_hotkeys(rig.now, names("f8", "F8", ""));
    assert_eq!(rig.heard(), [Unavailable(PasteLast, KeyProblem::Duplicate)]);
    rig.down(F8).up(F8).expect(is![Down(Dictate, _), Up(..)]);
}

#[test]
fn changing_the_keys_ends_a_hold_and_frees_the_old_key() {
    let mut rig = rig();
    rig.down(F8).expect(is![Down(..)]);
    rig.machine.set_hotkeys(rig.now, names("f9", "", ""));
    rig.expect(is![Up(..)]);
    assert_eq!(rig.machine.os.ours.values().collect::<Vec<_>>(), [&(Mods::NONE, F9)]);
    rig.up(F8).assert_idle();
    rig.down(F9).expect(is![Down(..)]);
    rig.machine.set_hotkeys(rig.now, names("f9", "", ""));
    rig.wait(100).expect(is![]); // Nothing changed, so saving the settings must not cut the recording.
}

#[test]
fn r20_locking_ends_the_hold_and_unlocking_takes_the_keys_again() {
    let mut rig = rig();
    for _ in 0..50 {
        rig.down(F8).wait(300);
        rig.machine.on_lock(rig.now, true);
        rig.expect(is![Down(..), Up(..), Locked]);
        rig.machine.os.down.clear();
        rig.machine.os.ours.clear(); // Windows forgot them.
        rig.machine.on_lock(rig.now, false);
        rig.expect(is![Unlocked]).assert_idle();
        rig.down(F8).up(F8).expect(is![Down(..), Up(..)]);
    }
    for _ in 0..10 {
        rig.down(F8);
        rig.machine.on_suspend(rig.now);
        rig.machine.os.down.clear();
        rig.machine.on_resume();
        rig.expect(is![Down(..), Up(..), Suspend, Resume]);
        rig.down(F8).up(F8).expect(is![Down(..), Up(..)]);
    }
}

#[test]
fn switching_users_reports_one_lock_and_one_unlock() {
    let mut rig = rig();
    rig.machine.on_lock(rig.now, true);
    rig.machine.on_disconnect(rig.now, true);
    rig.machine.on_disconnect(rig.now, false);
    rig.expect(is![Locked]);
    rig.machine.on_lock(rig.now, false);
    rig.expect(is![Unlocked]);
}

#[test]
fn pausing_gives_every_key_back_until_it_is_switched_on_again() {
    let mut rig = rig_with(Fake::default(), names("f8", "right ctrl", "mouse4"));
    rig.down(F8);
    rig.machine.pause(rig.now, true);
    rig.expect(is![Down(..), Up(..)]).up(F8);
    let nothing_taken = |os: &Fake| os.ours.is_empty() && os.mouse.is_empty() && !os.hearing && os.timers.is_empty();
    assert!(nothing_taken(&rig.machine.os));
    // Neither unlocking nor new settings nor choosing a key may bring them back.
    rig.machine.on_lock(rig.now, true);
    rig.machine.on_lock(rig.now, false);
    rig.machine.on_resume();
    rig.machine.start_capture(rig.now);
    rig.down(F9).up(F9);
    rig.machine.set_hotkeys(rig.now, names("f9", "right ctrl", "mouse4"));
    rig.heard();
    assert!(nothing_taken(&rig.machine.os));
    rig.down(F9).up(F9).expect(is![]);
    rig.machine.pause(rig.now, false);
    rig.down(F9).up(F9).expect(is![Down(Dictate, _), Up(..)]);
    assert!(rig.machine.os.hearing && !rig.machine.os.mouse.is_empty());
}

#[test]
fn r22_the_settings_page_gets_the_next_key() {
    fn captured<E: FnMut(InputEvent)>(rig: &mut Rig<E>, name: Option<&str>) {
        assert_eq!(rig.heard(), [Captured(name.map(String::from))]);
        rig.assert_idle();
        assert_eq!(rig.machine.os.ours.len(), 3, "the hotkeys work again");
        rig.machine.start_capture(rig.now);
    }
    let mut rig = rig();
    rig.machine.start_capture(rig.now);
    assert!(rig.machine.os.ours.is_empty(), "F8 itself can be chosen again");
    rig.down(F8).expect(is![]);
    rig.up(F8);
    assert_eq!(rig.machine.os.known[0], ("f8".parse().ok(), true), "check() already knows that F8 is ours again");
    captured(&mut rig, Some("f8"));
    rig.down(LCTRL).down(LSHIFT).down(0x44).up(LSHIFT).up(LCTRL).up(0x44);
    captured(&mut rig, Some("ctrl+shift+d"));
    rig.down(VK_RCTRL).up(VK_RCTRL);
    captured(&mut rig, Some("right ctrl"));
    rig.down(LCTRL).down(VK_RALT).up(VK_RALT).up(LCTRL); // AltGr brings a left Ctrl along
    captured(&mut rig, Some("right alt"));
    rig.machine.on_mouse(rig.now, MouseButton::Forward, Mods::NONE, false);
    rig.machine.on_mouse(rig.now, MouseButton::Forward, Mods::NONE, true);
    captured(&mut rig, Some("mouse5"));
    rig.down(LSHIFT).up(LSHIFT).down(VK_ESC).up(VK_ESC);
    captured(&mut rig, None);
    rig.wait(9_900).expect(is![]).wait(200);
    captured(&mut rig, None);
    rig.machine.stop_capture();
    rig.machine.stop_capture();
    captured(&mut rig, None);
    rig.machine.stop_capture();
    rig.heard();
    rig.down(F8).up(F8).expect(is![Down(..), Up(..)]);
}

#[test]
fn a_key_of_another_program_is_chosen_by_its_release_alone() {
    let mut rig = rig();
    rig.machine.start_capture(rig.now);
    rig.raw(0x0D, true).expect(is![]); // The Enter that started it.
    rig.down(LCTRL).raw(F9, true);
    assert_eq!(rig.heard(), [Captured(Some("ctrl+f9".into()))]);
}

#[test]
fn locking_or_new_settings_during_a_capture_leave_working_keys() {
    let mut rig = rig();
    rig.machine.start_capture(rig.now);
    rig.machine.set_hotkeys(rig.now, names("f9", "", ""));
    rig.machine.on_lock(rig.now, true);
    rig.expect(is![Captured(None), Locked]);
    rig.machine.on_lock(rig.now, false);
    rig.down(F9).up(F9).expect(is![Unlocked, Down(..), Up(..)]).assert_idle();
}

/// Whatever happens in whatever order: every Down gets its Up, and at rest nothing is left on.
#[test]
fn random_input_never_leaves_a_key_stuck() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let layouts = [
        names("f8", "shift+f8", "ctrl+f8"),
        names("right ctrl", "ctrl+win+space", "f9"),
        names("mouse4", "alt+f8", "right ctrl"),
    ];
    let keys = [F8, F9, LCTRL, LSHIFT, LWIN, LALT, VK_RCTRL, VK_SPACE, VK_ESC, 0x43];
    for round in 0..300 {
        let mut rig = rig_with(Fake::default(), layouts[round % 3].clone());
        for _ in 0..200 {
            let key = keys[random(keys.len() as u64) as usize];
            let button = MouseButton::ALL[random(3) as usize];
            match random(17) {
                0..=4 => _ = rig.down(key),
                5..=8 => _ = rig.up(key),
                9 => _ = rig.machine.os.down.remove(&key_of(key)),
                10 => rig.machine.on_mouse(rig.now, button, Mods::NONE, random(2) == 0),
                11 => rig.machine.on_lock(rig.now, random(2) == 0),
                12 => rig.machine.grab_esc(random(2) == 0),
                13 if random(5) == 0 => rig.machine.start_capture(rig.now),
                14 => rig.machine.on_hotkey(rig.now, random(120) as i32),
                15 => rig.machine.os.elevated = random(4) == 0,
                16 => rig.machine.pause(rig.now, random(3) == 0),
                _ => _ = rig.wait(random(400)),
            }
        }
        rig.machine.os.down.clear();
        rig.machine.on_lock(rig.now, false);
        rig.machine.grab_esc(false);
        rig.machine.pause(rig.now, false);
        rig.wait(11_000);
        let mut open = vec![];
        for event in rig.heard() {
            match event {
                Down(id, _) => {
                    assert!(!open.contains(&id), "round {round}: {id:?} went down twice");
                    open.push(id);
                }
                Up(id, _) => {
                    assert!(open.contains(&id), "round {round}: {id:?} went up without a down");
                    open.retain(|other| *other != id);
                }
                _ => {}
            }
        }
        assert!(open.is_empty(), "round {round}: stuck {open:?}");
        let os = &rig.machine.os;
        assert!(os.timers.is_empty() && os.hearing == (round % 3 != 0), "round {round}: {:?}", os.timers);
        assert!(os.ours.keys().all(|id| *id <= 3), "round {round}: {:?}", os.ours);
    }
}
