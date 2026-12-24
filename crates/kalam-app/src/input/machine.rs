//! What a key press means. Windows sits behind [`Os`], so lost releases, repeats, locking the PC in the middle of a word
//! and keys taken by other programs are all replayed in unit tests.
use super::keys::*;
use super::{Hotkeys, InputEvent, KeyProblem};
use kalam_core::orchestrator::HotkeyId;
use std::time::{Duration, Instant};

pub(super) const IDS: [HotkeyId; 3] = [HotkeyId::Dictate, HotkeyId::PasteLast, HotkeyId::EditSelection];

/// While a key is held, how often we look whether it still is. The safety net under every lost release.
const POLL: Duration = Duration::from_millis(15);
/// Another key this soon after Right Ctrl means it was a shortcut such as Ctrl+C.
const SHORTCUT: Duration = Duration::from_millis(250);
/// A held modifier repeats faster than this, so a longer gap is a new press.
const REPEAT: Duration = Duration::from_millis(1500);
/// How long the settings page waits for a key.
const CAPTURE: Duration = Duration::from_secs(10);
/// A key can be taken for a moment by a copy of Kalam that is just closing, so a refusal is checked before it is reported.
const RETRY: Duration = Duration::from_millis(700);
const RETRIES: u8 = 4;

const ESC: i32 = 10;
const ESC_WITH_MODS: i32 = 11;
const SHIELD: i32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Timer {
    Poll = 1,
    Retry = 2,
    Capture = 3,
}

/// One hotkey as the settings page needs to know it: what is set, and whether it really is ours.
pub(super) type Known = (Option<Hotkey>, bool);

pub(super) trait Os {
    /// Takes a key away from every other program. False when somebody else has it.
    fn register(&mut self, id: i32, mods: Mods, vk: u16) -> bool;
    fn unregister(&mut self, id: i32);
    /// Listen to every key (without holding it back) or to none.
    fn hear_keyboard(&mut self, on: bool);
    /// Take these mouse buttons away from every other program. Empty = leave the mouse alone.
    fn grab_mouse(&mut self, wanted: &[(MouseButton, Mods)]);
    fn set_timer(&mut self, timer: Timer, every: Option<Duration>);
    fn is_down(&self, key: Key) -> bool;
    fn mods_down(&self) -> Mods;
    /// The window in front runs as administrator and Windows hides its keys from us.
    fn front_is_elevated(&self) -> bool;
    /// Presses a key that does nothing, so that letting go of Alt does not open a menu.
    fn tap_mask_key(&mut self);
    fn publish(&mut self, known: [Known; 3]);
}

#[derive(Debug, Default)]
struct Slot {
    hotkey: Option<Hotkey>,
    problem: Option<KeyProblem>,
    /// The problem was told to the user.
    reported: bool,
    live: bool,
}

#[derive(Debug)]
struct Held {
    id: HotkeyId,
    hotkey: Hotkey,
    since: Instant,
}

#[derive(Debug, Default)]
struct Capture {
    chosen: Option<Hotkey>,
    /// Right Ctrl or Right Alt is down and nothing else has been pressed.
    lone: Option<u16>,
    /// Modifiers that went down and not up again, in the order of the events. The real key state would already have
    /// moved on after a quick press.
    mods: Vec<u16>,
}

pub(super) struct Machine<O: Os, E: FnMut(InputEvent)> {
    pub(super) os: O,
    emit: E,
    names: Hotkeys,
    slots: [Slot; 3],
    retries: u8,
    held: Vec<Held>,
    /// The last time Right Ctrl was seen down, None once it was let go.
    ctrl_seen: Option<Instant>,
    esc: bool,
    /// Somebody else owns Esc, so we listen for it instead.
    esc_by_ear: bool,
    capture: Option<Capture>,
    hearing: bool,
    /// The user switched the hotkeys off for a while.
    paused: bool,
    locked: bool,
    disconnected: bool,
}

impl<O: Os, E: FnMut(InputEvent)> Machine<O, E> {
    pub(super) fn new(os: O, emit: E) -> Self {
        Machine {
            os,
            emit,
            names: Hotkeys::default(),
            slots: Default::default(),
            retries: 0,
            held: vec![],
            ctrl_seen: None,
            esc: false,
            esc_by_ear: false,
            capture: None,
            hearing: false,
            paused: false,
            locked: false,
            disconnected: false,
        }
    }

    // ---- what the app asks for

    /// Same keys again: only those that did not work are tried once more.
    pub(super) fn set_hotkeys(&mut self, now: Instant, names: Hotkeys) {
        if names == self.names && self.slots.iter().all(|slot| slot.problem.is_none()) {
            return;
        }
        self.release_all(now);
        self.unbind();
        let wanted = [&names.dictate, &names.paste_last, &names.edit_selection];
        for (i, name) in wanted.into_iter().enumerate() {
            let parsed = name.parse::<Hotkey>();
            let same = parsed.ok() == self.slots[i].hotkey;
            let mut slot = Slot { hotkey: parsed.ok(), reported: same && self.slots[i].reported, ..Slot::default() };
            slot.problem = match parsed {
                _ if name.trim().is_empty() => None,
                Err(_) => Some(KeyProblem::Unknown),
                Ok(hotkey) if self.slots[..i].iter().any(|other| other.hotkey == Some(hotkey)) => {
                    Some(KeyProblem::Duplicate)
                }
                Ok(hotkey) => hotkey.problem(),
            };
            self.slots[i] = slot;
        }
        self.names = names;
        self.bind();
    }

    /// Gives all hotkeys back to the other programs until switched on again.
    pub(super) fn pause(&mut self, now: Instant, on: bool) {
        if on != self.paused {
            self.release_all(now);
            self.paused = on;
            self.unbind();
            self.bind();
        }
    }

    pub(super) fn grab_esc(&mut self, on: bool) {
        if on == self.esc {
            return;
        }
        self.esc = on;
        if on {
            self.esc_by_ear = !self.os.register(ESC, Mods::NONE, VK_ESC);
            // Esc pressed while the hotkey's own Ctrl is still down would be Ctrl+Esc: the Start menu.
            let mods = self.held.first().map_or(Mods::NONE, |held| match held.hotkey.key {
                Key::RightCtrl => Mods::CTRL,
                _ => held.hotkey.mods,
            });
            if !mods.is_empty() {
                self.os.register(ESC_WITH_MODS, mods, VK_ESC);
            }
        } else {
            self.os.unregister(ESC);
            self.os.unregister(ESC_WITH_MODS);
            self.esc_by_ear = false;
        }
        self.listen();
    }

    pub(super) fn start_capture(&mut self, now: Instant) {
        self.release_all(now);
        self.unbind();
        self.capture = Some(Capture::default());
        let any: Vec<_> = MouseButton::ALL.into_iter().flat_map(|b| Mods::all().map(move |mods| (b, mods))).collect();
        self.os.grab_mouse(&any);
        self.os.set_timer(Timer::Capture, Some(CAPTURE));
        self.listen();
    }

    pub(super) fn stop_capture(&mut self) {
        if self.capture.is_some() {
            self.finish_capture(None);
        }
    }

    // ---- what Windows reports

    pub(super) fn on_hotkey(&mut self, now: Instant, id: i32) {
        if self.capture.is_some() {
            return;
        }
        if id == ESC || id == ESC_WITH_MODS {
            if self.esc {
                (self.emit)(InputEvent::Esc);
            }
            return;
        }
        let slot = usize::try_from(id - 1).ok().filter(|slot| *slot < IDS.len());
        if let Some(slot) = slot.filter(|slot| self.slots[*slot].live) {
            self.press(now, slot);
        }
    }

    /// A key on any keyboard, seen in passing. `vk` tells left and right modifiers apart.
    pub(super) fn on_key(&mut self, now: Instant, vk: u16, up: bool) {
        if self.capture.is_some() {
            self.capture_key(vk, up);
        } else if up {
            self.key_up(now, vk);
        } else {
            self.key_down(now, vk);
        }
    }

    pub(super) fn on_mouse(&mut self, now: Instant, button: MouseButton, mods: Mods, up: bool) {
        let hotkey = Hotkey { mods, key: Key::Mouse(button) };
        if let Some(capture) = &mut self.capture {
            if up {
                let chosen = capture.chosen;
                self.finish_capture(chosen);
            } else {
                capture.chosen.get_or_insert(hotkey);
            }
        } else if up {
            if let Some(i) = self.held.iter().position(|held| held.hotkey.key == hotkey.key) {
                self.release(now, i);
            }
        } else if let Some(slot) = self.live_slot(hotkey) {
            self.press(now, slot);
        }
    }

    pub(super) fn on_timer(&mut self, now: Instant, timer: Timer) {
        match timer {
            Timer::Poll => self.poll(now),
            Timer::Retry => self.retry(),
            Timer::Capture => {
                if let Some(capture) = &self.capture {
                    let chosen = capture.chosen;
                    self.finish_capture(chosen);
                }
            }
        }
    }

    pub(super) fn on_lock(&mut self, now: Instant, locked: bool) {
        self.away(now, |machine| machine.locked = locked);
    }

    /// Another user is at the screen, or a remote session closed.
    pub(super) fn on_disconnect(&mut self, now: Instant, disconnected: bool) {
        self.away(now, |machine| machine.disconnected = disconnected);
    }

    pub(super) fn on_suspend(&mut self, now: Instant) {
        self.release_all(now);
        self.stop_capture();
        (self.emit)(InputEvent::Suspend);
    }

    pub(super) fn on_resume(&mut self) {
        self.renew();
        (self.emit)(InputEvent::Resume);
    }

    // ---- taking the keys

    /// Takes every key again. After unlocking and waking up Windows may have dropped them.
    fn renew(&mut self) {
        self.ctrl_seen = None;
        if self.capture.is_none() {
            self.unbind();
            self.bind();
        }
    }

    fn unbind(&mut self) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if std::mem::take(&mut slot.live) && matches!(slot.hotkey, Some(Hotkey { key: Key::Vk(_), .. })) {
                self.os.unregister(i as i32 + 1);
            }
        }
        self.os.grab_mouse(&[]);
        self.os.set_timer(Timer::Retry, None);
        self.publish();
        self.listen();
    }

    fn bind(&mut self) {
        if self.paused || self.capture.is_some() {
            return;
        }
        self.retries = RETRIES;
        self.bind_missing();
        let mouse: Vec<_> = self
            .slots
            .iter()
            .filter(|slot| slot.live)
            .filter_map(|slot| match slot.hotkey {
                Some(Hotkey { mods, key: Key::Mouse(button) }) => Some((button, mods)),
                _ => None,
            })
            .collect();
        self.os.grab_mouse(&mouse);
        self.listen();
    }

    fn bind_missing(&mut self) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let Some(hotkey) = slot.hotkey.filter(|_| !slot.live) else { continue };
            if !matches!(slot.problem, None | Some(KeyProblem::InUse)) {
                continue;
            }
            slot.live = match hotkey.key {
                Key::Vk(vk) => self.os.register(i as i32 + 1, hotkey.mods, vk),
                Key::RightCtrl | Key::Mouse(_) => true,
            };
            slot.problem = (!slot.live).then_some(KeyProblem::InUse);
        }
        self.publish();
        self.report();
    }

    fn retry(&mut self) {
        self.retries = self.retries.saturating_sub(1);
        if !self.paused && self.capture.is_none() {
            self.bind_missing();
        }
    }

    fn report(&mut self) {
        let mut waiting = false;
        for (slot, id) in self.slots.iter_mut().zip(IDS) {
            let Some(problem) = slot.problem else { continue };
            if problem == KeyProblem::InUse && self.retries > 0 {
                waiting = true;
            } else if !std::mem::replace(&mut slot.reported, true) {
                let refusal = slot.hotkey.filter(|_| problem == KeyProblem::InUse).map(Hotkey::refusal);
                (self.emit)(InputEvent::Unavailable(id, refusal.unwrap_or(problem)));
            }
        }
        self.os.set_timer(Timer::Retry, waiting.then_some(RETRY));
    }

    fn publish(&mut self) {
        let known = |slot: &Slot| (slot.hotkey, slot.live);
        let [a, b, c] = &self.slots;
        self.os.publish([known(a), known(b), known(c)]);
    }

    fn live_slot(&self, hotkey: Hotkey) -> Option<usize> {
        self.slots.iter().position(|slot| slot.live && slot.hotkey == Some(hotkey))
    }

    /// Listens to the whole keyboard only while there is something to hear.
    fn listen(&mut self) {
        let right_ctrl = Hotkey { mods: Mods::NONE, key: Key::RightCtrl };
        let holding = self.held.iter().any(|held| !matches!(held.hotkey.key, Key::Mouse(_)));
        let on = holding || self.esc_by_ear || self.capture.is_some() || self.live_slot(right_ctrl).is_some();
        if on != self.hearing {
            self.hearing = on;
            self.os.hear_keyboard(on);
        }
    }

    // ---- press and release

    fn press(&mut self, now: Instant, slot: usize) {
        let Some(hotkey) = self.slots[slot].hotkey else { return };
        let id = IDS[slot];
        if let Some(i) = self.held.iter().position(|held| held.hotkey.key == hotkey.key) {
            if self.held[i].id != id {
                return; // The same key, held while a modifier changed.
            }
            // Repeats are not reported, so this is a new press and the release got lost.
            self.release(now, i);
        }
        self.held.push(Held { id, hotkey, since: now });
        (self.emit)(InputEvent::Down(id, now));
        self.os.set_timer(Timer::Poll, Some(POLL));
        self.listen();
        if hotkey.mods.has(Mods::ALT) && !hotkey.mods.has(Mods::CTRL) {
            self.os.tap_mask_key();
        }
        self.shield(hotkey, true);
        if self.os.front_is_elevated() && !self.os.is_down(hotkey.key) {
            (self.emit)(InputEvent::TapOnly(id));
            if let Some(i) = self.held.iter().position(|held| held.id == id) {
                self.release(now, i);
            }
        }
    }

    fn release(&mut self, now: Instant, held: usize) {
        let held = self.held.remove(held);
        (self.emit)(InputEvent::Up(held.id, now));
        self.shield(held.hotkey, false);
        if self.held.is_empty() {
            self.os.set_timer(Timer::Poll, None);
        }
        self.listen();
    }

    fn release_all(&mut self, now: Instant) {
        while !self.held.is_empty() {
            self.release(now, 0);
        }
    }

    /// Whoever lets go of Ctrl+Win+Space releases Ctrl first, and the space still held would type itself into the app.
    /// So until it is up, that key is ours with every other set of modifiers too.
    fn shield(&mut self, hotkey: Hotkey, on: bool) {
        let Key::Vk(vk) = hotkey.key else { return };
        if !hotkey.repeats_text() {
            return;
        }
        for mods in Mods::all().filter(|mods| *mods != hotkey.mods) {
            let id = SHIELD + i32::from(mods.bits());
            if on {
                self.os.register(id, mods, vk);
            } else {
                self.os.unregister(id);
            }
        }
    }

    fn poll(&mut self, now: Instant) {
        const BUTTONS: [Key; 3] = [Key::Vk(1), Key::Vk(2), Key::Vk(4)];
        if self.fresh_right_ctrl(now).is_some() && BUTTONS.iter().any(|button| self.os.is_down(*button)) {
            self.take_back(now);
        }
        while let Some(i) = self.held.iter().position(|held| !self.os.is_down(held.hotkey.key)) {
            self.release(now, i);
        }
    }

    fn key_up(&mut self, now: Instant, vk: u16) {
        let key = if vk == VK_RCTRL { Key::RightCtrl } else { Key::Vk(vk) };
        if vk == VK_RCTRL {
            self.ctrl_seen = None;
        }
        // An old release can arrive after the next press; the real state of the key tells them apart.
        let held = self.held.iter().position(|held| held.hotkey.key == key);
        if let Some(i) = held.filter(|_| !self.os.is_down(key)) {
            self.release(now, i);
        }
    }

    fn key_down(&mut self, now: Instant, vk: u16) {
        if vk == VK_RCTRL {
            let repeat = self.ctrl_seen.replace(now).is_some_and(|last| now.duration_since(last) < REPEAT);
            let alone = self.os.mods_down().without(Mods::CTRL).is_empty();
            if let Some(slot) = self.live_slot(Hotkey { mods: Mods::NONE, key: Key::RightCtrl }) {
                if !repeat && alone {
                    self.press(now, slot);
                }
            }
            return;
        }
        if vk == VK_ESC && self.esc_by_ear {
            (self.emit)(InputEvent::Esc);
        }
        self.take_back(now);
    }

    fn fresh_right_ctrl(&self, now: Instant) -> Option<usize> {
        let fresh = |held: &Held| held.hotkey.key == Key::RightCtrl && now.duration_since(held.since) < SHORTCUT;
        self.held.iter().position(fresh)
    }

    /// Right Ctrl turned out to be part of a shortcut.
    fn take_back(&mut self, now: Instant) {
        if let Some(i) = self.fresh_right_ctrl(now) {
            (self.emit)(InputEvent::TakeBack(self.held[i].id));
            self.release(now, i);
        }
    }

    // ---- choosing a new key

    fn capture_key(&mut self, vk: u16, up: bool) {
        let Some(capture) = &mut self.capture else { return };
        if up {
            capture.mods.retain(|other| *other != vk);
            if capture.lone == Some(vk) {
                let key = if vk == VK_RCTRL { Key::RightCtrl } else { Key::Vk(vk) };
                self.finish_capture(Some(Hotkey { mods: Mods::NONE, key }));
            } else if let Some(chosen) = capture.chosen.filter(|chosen| chosen.key == Key::Vk(vk)) {
                // Only now, so that the key still being down cannot start a dictation.
                self.finish_capture(Some(chosen));
            } else if capture.chosen.is_none() && mod_of(vk).is_none() {
                // Windows hides the press of a key that another program registered, but not its release. The release of
                // the Enter or Space that clicked "change" on the settings page is not meant.
                let mods = capture.mods.iter().filter_map(|vk| mod_of(*vk)).fold(Mods::NONE, Mods::with);
                let hotkey = Hotkey { mods, key: Key::Vk(vk) };
                if hotkey.problem() != Some(KeyProblem::TypesText) {
                    self.finish_capture(Some(hotkey));
                }
            }
            return;
        }
        if mod_of(vk).is_some() {
            capture.mods.retain(|other| *other != vk);
            // AltGr comes with a left Ctrl of its own.
            let alone = capture.mods.is_empty() || vk == VK_RALT;
            capture.lone = (matches!(vk, VK_RALT | VK_RCTRL) && alone).then_some(vk);
            capture.mods.push(vk);
            return;
        }
        capture.lone = None;
        let mods = capture.mods.iter().filter_map(|vk| mod_of(*vk)).fold(Mods::NONE, Mods::with);
        let hotkey = Hotkey { mods, key: Key::Vk(vk) };
        if vk == VK_ESC && mods.is_empty() {
            self.finish_capture(None);
        } else {
            capture.chosen.get_or_insert(hotkey);
        }
    }

    fn finish_capture(&mut self, chosen: Option<Hotkey>) {
        self.capture = None;
        self.os.set_timer(Timer::Capture, None);
        self.renew();
        (self.emit)(InputEvent::Captured(chosen.map(|hotkey| hotkey.to_string())));
    }

    // ---- the user leaves and comes back

    fn away(&mut self, now: Instant, change: impl FnOnce(&mut Self)) {
        let before = self.locked || self.disconnected;
        change(self);
        let after = self.locked || self.disconnected;
        if after {
            self.release_all(now);
            self.stop_capture();
        } else {
            self.renew();
        }
        if after != before {
            (self.emit)(if after { InputEvent::Locked } else { InputEvent::Unlocked });
        }
    }
}

fn mod_of(vk: u16) -> Option<Mods> {
    Some(match vk {
        0xA0 | 0xA1 => Mods::SHIFT,
        0xA2 | VK_RCTRL => Mods::CTRL,
        0xA4 | VK_RALT => Mods::ALT,
        0x5B | 0x5C => Mods::WIN,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
