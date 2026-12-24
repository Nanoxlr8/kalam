//! The small always-on-top pill. Drawn natively (Direct2D + DirectWrite into a layered window), never takes the focus,
//! no timer while idle.
//!
//! * `strings`, `theme`, `icons`: what it says and looks like
//! * `view`: what is shown for a model; `scene`: the movement from one view to the next; `canvas`, `shade`: the pixels
//! * `place`, `screens`: where it stands
//! * `clock`: when to draw
//!
//! Everything here lives on the UI thread, which `Pill::create` makes aware of the scaling of each monitor.
mod canvas;
mod clock;
mod icons;
mod motion;
mod place;
mod scene;
mod screens;
mod shade;
pub mod strings;
pub mod theme;
mod view;
mod wave;
mod words;

#[doc(hidden)]
pub mod still;

use canvas::Canvas;
use clock::Clock;
use kalam_core::orchestrator::{Now, PillButton, PillModel, PillPhase};
use kalam_core::settings::PillMode;
use place::{Grow, Screen, Spot};
use scene::Scene;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::time::{Duration, Instant};
use strings::{key_label, Lang};
use theme::Theme;
use view::{Facts, Look};
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetMessagePos, GetWindowLongPtrW, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassW, RegisterShellHookWindow, RegisterWindowMessageW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, UpdateLayeredWindow, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MOVESIZEEND, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_CONTEXTMENU, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use words::Words;

const WM_MOUSELEAVE: u32 = 0x02A3;
/// From the clock: draw the next picture.
const DRAW: u32 = WM_APP + 1;
/// The user went to another window, or a window changed in a way that may concern us.
const LOOK_AROUND: u32 = WM_APP + 2;

/// One-shot timers. None of them runs while nothing happens.
const TIP: usize = 1;
const HOVER: usize = 2;
const LOOK_AGAIN: usize = 3;
const SLOW_MIC: usize = 4;

const TIP_AFTER: u32 = 450;
const OPEN_AFTER: u32 = 70;
const CLOSE_AFTER: u32 = 280;
/// Windows that go into full screen first tell us and then do it.
const LOOK_AGAIN_AFTER: u32 = 350;
const SLOW_MIC_AFTER: u32 = 350;
/// A finger or a hand is never perfectly still during a click.
const DRAG_FROM: f32 = 4.0;
/// With reduced motion the wave follows the voice only this often.
const CALM_FRAME: Duration = Duration::from_millis(90);
/// Longer pauses between two pictures are not made up for.
const LONGEST_STEP: f32 = 0.05;
/// Keep this many lines of live words; what has scrolled away longer ago is dropped.
const KEEP_LINES: usize = 4;

/// Where the user put the pill, by monitor. As in `Settings::pill_places`.
pub type Places = BTreeMap<String, [f32; 2]>;

/// Everything about the pill that comes from the settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PillLook {
    /// `Settings::ui_lang`
    pub lang: String,
    /// `Settings::ui_theme`: "dark", "light" or "system". The pill follows Windows by itself.
    pub theme: String,
    /// `Settings::pill`
    pub mode: PillMode,
    /// `Settings::hotkey`
    pub hotkey: String,
    /// `Settings::pill_pos`: only used on a monitor without an entry in `places` (settings of Kalam 1).
    pub pos: Option<[i32; 2]>,
    /// `Settings::pill_places`
    pub places: Places,
}

/// The user dragged the pill. Both fields go into the settings as they are.
#[derive(Clone, Debug, PartialEq)]
pub struct Moved {
    /// Middle of the pill in screen pixels; None = it was dropped at its usual place. For `Settings::pill_pos`.
    pub pos: Option<[i32; 2]>,
    /// For `Settings::pill_places`.
    pub places: Places,
}

/// How much work the drawing was, for the log and the tests.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameStats {
    pub frames: u32,
    pub total_ms: f32,
    pub slowest_ms: f32,
}

pub struct Pill {
    inner: Rc<Inner>,
}

struct Inner {
    window: HWND,
    clock: Clock,
    state: RefCell<State>,
    on_button: Box<dyn Fn(PillButton)>,
    on_moved: Box<dyn Fn(Moved)>,
    hooks: [HWINEVENTHOOK; 2],
    shell_message: u32,
}

/// What the owner has to be told, after the state is free again.
enum News {
    Button(PillButton),
    Moved(Moved),
    Menu(i32, i32),
}

struct Press {
    /// Inner None = beside the buttons.
    on: Option<PillButton>,
    from: POINT,
    /// From the mouse to the middle of the resting pill.
    grip: [i32; 2],
    dragging: bool,
}

struct State {
    canvas: Canvas,
    scene: Scene,
    look: Look,
    settings: PillLook,
    model: PillModel,
    words: Words,
    /// When listening began, on our own clock.
    since: Option<Instant>,
    secs: u32,
    slow_mic: bool,
    /// The mouse is over the pill, and has been long enough.
    inside: bool,
    open: bool,
    press: Option<Press>,
    caret: Option<[i32; 4]>,
    full_screen: bool,
    /// The window is on the screen (it may still be fading out).
    on_screen: bool,
    title: String,
    drawn_at: Instant,
    stats: FrameStats,
}

thread_local! {
    /// For the system-wide events, which carry no context.
    static PILL_WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

impl Pill {
    /// On the UI thread. Shows nothing until the first `set_model` with `visible`.
    pub fn create(
        look: PillLook,
        on_button: impl Fn(PillButton) + 'static,
        on_moved: impl Fn(Moved) + 'static,
    ) -> Result<Pill> {
        // SAFETY: plain call. It stays this way: all positions of the pill are real pixels.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let state = State::new(look)?;
        let window = create_window()?;
        PILL_WINDOW.set(window);
        let clock = Clock::new(window, DRAW)?;
        let watch = |event| {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            // SAFETY: the callback is a plain function and comes through this thread's message loop.
            unsafe { SetWinEventHook(event, event, None, Some(on_system_event), 0, 0, flags) }
        };
        let inner = Rc::new(Inner {
            window,
            clock,
            state: RefCell::new(state),
            on_button: Box::new(on_button),
            on_moved: Box::new(on_moved),
            hooks: [watch(EVENT_SYSTEM_FOREGROUND), watch(EVENT_SYSTEM_MOVESIZEEND)],
            // SAFETY: plain calls. The shell tells its hook windows when a program goes into full screen.
            shell_message: unsafe {
                let _ = RegisterShellHookWindow(window);
                RegisterWindowMessageW(w!("SHELLHOOK"))
            },
        });
        // SAFETY: `Drop` takes the pointer out of the window before `inner` goes away.
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&inner) as isize) };
        Ok(Pill { inner })
    }

    pub fn set_model(&self, model: &PillModel, now: Now) {
        self.inner.with(|state, inner| state.set_model(model, now, inner));
    }

    /// The live microphone level, 0.0 ..= 1.0, as often as it comes.
    pub fn set_level(&self, level: f32, voiced: bool) {
        self.inner.with(|state, inner| state.set_level(level, voiced, inner));
    }

    pub fn set_look(&self, look: PillLook) {
        self.inner.with(|state, inner| state.set_look(look, inner));
    }

    /// Back to the bottom centre, on every monitor.
    pub fn reset_position(&self) {
        self.inner.with(|state, inner| {
            state.settings.places.clear();
            state.settings.pos = None;
            state.look_around(inner);
        });
    }

    /// Where the user writes, in screen pixels. The pill makes way for it until the dictation is over.
    pub fn set_caret(&self, caret: Option<[i32; 4]>) {
        self.inner.with(|state, inner| {
            state.caret = caret;
            state.stand(inner);
        });
    }

    pub fn window(&self) -> HWND {
        self.inner.window
    }

    /// Since the last call.
    pub fn take_stats(&self) -> FrameStats {
        self.inner.state.try_borrow_mut().map(|mut state| std::mem::take(&mut state.stats)).unwrap_or_default()
    }
}

impl Drop for Pill {
    fn drop(&mut self) {
        // SAFETY: the window belongs to this thread; without the pointer its messages do nothing.
        unsafe {
            for hook in self.inner.hooks {
                let _ = UnhookWinEvent(hook);
            }
            SetWindowLongPtrW(self.inner.window, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.inner.window);
        }
        PILL_WINDOW.set(HWND::default());
    }
}

fn create_window() -> Result<HWND> {
    let class = w!("KalamPill");
    // SAFETY: plain calls with static strings. Registering the class a second time fails, which is fine.
    unsafe {
        let program = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: program.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Kalam"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(program.into()),
            None,
        )
    }
}

unsafe extern "system" fn on_system_event(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let window = PILL_WINDOW.get();
    if !window.is_invalid() {
        // SAFETY: posting to our own window.
        let _ = unsafe { PostMessageW(Some(window), LOOK_AROUND, WPARAM(0), LPARAM(0)) };
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the pointer comes from `Pill::create` and is taken back before the object goes away. Counting it once more
    // keeps the object alive even if a callback drops the pill.
    let inner = unsafe {
        let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Inner;
        (!pointer.is_null()).then(|| {
            Rc::increment_strong_count(pointer);
            Rc::from_raw(pointer)
        })
    };
    // A bug in here must not take the program down: Windows would end the process.
    let answer = inner.and_then(|inner| catch_unwind(AssertUnwindSafe(|| inner.handle(message, w, l))).ok().flatten());
    // SAFETY: what we do not know goes to Windows.
    answer.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, w, l) })
}

impl Inner {
    /// Windows can call us back in the middle of our own calls. Such a message finds the state in use and is not needed.
    fn with<T>(&self, act: impl FnOnce(&mut State, &Inner) -> T) -> Option<T> {
        let mut state = self.state.try_borrow_mut().ok()?;
        Some(act(&mut state, self))
    }

    fn handle(&self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let done = Some(LRESULT(0));
        match message {
            DRAW => {
                self.clock.arrived();
                self.with(|state, inner| state.next_frame(inner));
            }
            LOOK_AROUND => {
                self.with(|state, inner| state.look_around(inner));
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.with(|state, inner| state.look_around(inner));
                self.timer(LOOK_AGAIN, LOOK_AGAIN_AFTER);
            }
            _ if message == self.shell_message => {
                self.with(|state, inner| state.look_around(inner));
                self.timer(LOOK_AGAIN, LOOK_AGAIN_AFTER);
            }
            _ if theme::is_look_change(message) => {
                self.with(|state, inner| state.restyle(inner));
                return None;
            }
            WM_TIMER => {
                self.stop_timer(w.0);
                self.with(|state, inner| state.on_timer(w.0, inner));
            }
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_MOUSEMOVE => {
                self.with(|state, inner| state.on_mouse_move(inner));
            }
            WM_MOUSELEAVE => {
                self.with(|state, inner| state.on_mouse_leave(inner));
            }
            WM_LBUTTONDOWN => {
                self.with(|state, inner| state.on_press(message_point(), inner));
            }
            WM_LBUTTONUP => {
                let news = self.with(|state, inner| state.on_release(message_point(), inner)).flatten();
                self.tell(news);
            }
            WM_CAPTURECHANGED => {
                self.with(|state, inner| state.on_capture_lost(inner));
            }
            WM_CONTEXTMENU => {
                // The place in the message is (-1, -1) for a key; the pill has no keys, but be safe.
                let (x, y) = (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
                self.tell(Some(News::Menu(x, y)));
            }
            // Tools that "tidy up" windows close whatever they find. The pill stays.
            WM_CLOSE => {}
            _ => return None,
        }
        done
    }

    fn tell(&self, news: Option<News>) {
        match news {
            Some(News::Button(button)) => (self.on_button)(button),
            Some(News::Moved(moved)) => (self.on_moved)(moved),
            Some(News::Menu(x, y)) => crate::tray::open_menu(x, y),
            None => {}
        }
    }

    /// Once, after this many milliseconds. Asking again starts over.
    fn timer(&self, id: usize, after: u32) {
        // SAFETY: a timer of our own window.
        unsafe { SetTimer(Some(self.window), id, after, None) };
    }

    fn stop_timer(&self, id: usize) {
        // SAFETY: a timer of our own window, which may not be running.
        let _ = unsafe { KillTimer(Some(self.window), id) };
    }
}

fn cursor() -> POINT {
    let mut at = POINT::default();
    // SAFETY: fills one POINT; on the lock screen it fails and the mouse is "nowhere".
    let _ = unsafe { GetCursorPos(&mut at) };
    at
}

/// Where the mouse was when the current message was sent. After a quick press it is already somewhere else.
fn message_point() -> POINT {
    // SAFETY: plain call.
    let at = unsafe { GetMessagePos() };
    POINT { x: i32::from(at as i16), y: i32::from((at >> 16) as i16) }
}

fn new_look(settings: &PillLook) -> Look {
    Look {
        palette: Theme::from_setting(&settings.theme).palette(),
        lang: Lang::from_setting(&settings.lang),
        key: key_label(&settings.hotkey),
    }
}

impl State {
    fn new(settings: PillLook) -> Result<State> {
        let mut canvas = Canvas::new()?;
        let look = new_look(&settings);
        let model = PillModel::default();
        let words = Words::default();
        let facts = Facts { model: &model, open: false, secs: 0, slow: false, words: &words, grow: Grow::Up };
        let view = view::build(&mut canvas, &look, &facts)?;
        let screen = screens::workplace().screen.or_else(screens::main_screen).unwrap_or_else(no_screen);
        let spot = screen.home();
        let mut scene = Scene::new(view, screen, spot);
        scene.still = !theme::animations_on();
        Ok(State {
            canvas,
            scene,
            look,
            settings,
            model,
            words,
            since: None,
            secs: 0,
            slow_mic: false,
            inside: false,
            open: false,
            press: None,
            caret: None,
            full_screen: false,
            on_screen: false,
            title: String::new(),
            drawn_at: Instant::now(),
            stats: FrameStats::default(),
        })
    }

    // --- from the owner

    fn set_model(&mut self, model: &PillModel, now: Now, inner: &Inner) {
        let before = std::mem::replace(&mut self.model, model.clone());
        let talks = |phase| matches!(phase, PillPhase::Arming | PillPhase::Listening);
        if talks(model.phase) && !talks(before.phase) {
            // A new dictation: other words, maybe another window.
            self.words = Words::default();
            self.caret = None;
            self.look_around(inner);
        }
        if matches!(model.phase, PillPhase::Listening | PillPhase::Working) {
            self.words.update(&model.preview);
        }
        if model.phase == PillPhase::Idle && before.phase != PillPhase::Idle {
            self.words = Words::default();
            self.caret = None;
            self.open = false;
        }
        if model.since != before.since || self.since.is_none() {
            let ago = model.since.map(|since| now.saturating_sub(since));
            self.since = ago.and_then(|ago| Instant::now().checked_sub(ago));
        }
        if model.phase != before.phase {
            self.slow_mic = false;
            if model.phase == PillPhase::Arming {
                inner.timer(SLOW_MIC, SLOW_MIC_AFTER);
            }
        }
        self.stand(inner);
        self.refresh(inner);
        self.show_or_hide(inner);
    }

    fn set_level(&mut self, level: f32, voiced: bool, inner: &Inner) {
        if self.model.phase != PillPhase::Listening {
            return;
        }
        self.scene.wave.hear(level, voiced);
        if self.scene.still {
            if self.drawn_at.elapsed() >= CALM_FRAME {
                self.scene.wave.finish();
                self.count_seconds(inner);
                self.paint(inner);
            }
        } else {
            self.wake(inner);
        }
    }

    fn set_look(&mut self, settings: PillLook, inner: &Inner) {
        if settings != self.settings {
            self.settings = settings;
            self.restyle(inner);
        }
    }

    // --- from Windows

    /// Colours, language, sizes or movement may be different now.
    fn restyle(&mut self, inner: &Inner) {
        self.look = new_look(&self.settings);
        self.scene.still = !theme::animations_on();
        self.look_around(inner);
        self.refresh(inner);
        self.paint(inner);
    }

    /// Follows the user to the window they work in, gives way to full screen, and gets back on top.
    fn look_around(&mut self, inner: &Inner) {
        let dragging = self.press.as_ref().is_some_and(|press| press.dragging);
        if dragging {
            return;
        }
        let place = screens::workplace();
        self.full_screen = place.full_screen;
        let here = place.screen.or_else(|| {
            // The monitor we are on may have changed or gone.
            let [x, y] = self.scene.screen.middle(self.scene.spot);
            screens::screen_at(x, y)
        });
        if let Some(screen) = here {
            self.stand_on(screen, inner);
        }
        self.show_or_hide(inner);
        if self.on_screen && self.wanted() {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
            // SAFETY: our own window.
            let _ = unsafe { SetWindowPos(inner.window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
        }
    }

    fn on_timer(&mut self, id: usize, inner: &Inner) {
        match id {
            TIP => {
                if self.scene.show_tip(&mut self.canvas, &self.look).is_ok() {
                    self.wake(inner);
                }
            }
            HOVER if self.open != self.inside => {
                self.open = self.inside;
                self.refresh(inner);
            }
            LOOK_AGAIN => self.look_around(inner),
            SLOW_MIC if self.model.phase == PillPhase::Arming => {
                self.slow_mic = true;
                self.refresh(inner);
            }
            _ => {}
        }
    }

    // --- the mouse

    fn on_mouse_move(&mut self, inner: &Inner) {
        let at = cursor();
        if self.press.is_some() {
            self.drag(at, inner);
            return;
        }
        let hit = self.scene.hit(at.x, at.y);
        if hit.is_none() {
            self.leave(inner);
            return;
        }
        if !self.inside {
            self.inside = true;
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: inner.window,
                dwHoverTime: 0,
            };
            // SAFETY: a filled-in structure for our own window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            inner.timer(HOVER, OPEN_AFTER);
        }
        self.point_at(hit.flatten(), false, inner);
    }

    fn point_at(&mut self, button: Option<PillButton>, pressed: bool, inner: &Inner) {
        if button != self.scene.hot() {
            match button {
                Some(_) => inner.timer(TIP, TIP_AFTER),
                None => inner.stop_timer(TIP),
            }
        }
        self.scene.point_at(button, pressed);
        self.wake(inner);
    }

    fn on_mouse_leave(&mut self, inner: &Inner) {
        self.leave(inner);
    }

    fn leave(&mut self, inner: &Inner) {
        if self.inside {
            self.inside = false;
            inner.timer(HOVER, CLOSE_AFTER);
            self.point_at(None, false, inner);
        }
    }

    fn on_press(&mut self, at: POINT, inner: &Inner) {
        // The shadow around the pill belongs to the window, but not to the pill.
        let Some(on) = self.scene.hit(at.x, at.y) else { return };
        let [x, y] = self.scene.screen.middle(self.scene.spot);
        self.press = Some(Press { on, from: at, grip: [x - at.x, y - at.y], dragging: false });
        // SAFETY: our own window. Without the capture a quick drag would lose the pill.
        unsafe { SetCapture(inner.window) };
        inner.stop_timer(TIP);
        self.scene.hide_tip();
        self.scene.point_at(on, true);
        self.wake(inner);
    }

    fn drag(&mut self, at: POINT, inner: &Inner) {
        let scale = self.scene.screen.scale;
        let grow = self.scene.spot.grow;
        let Some(press) = &mut self.press else { return };
        let far = (at.x - press.from.x).abs().max((at.y - press.from.y).abs()) as f32;
        if !press.dragging {
            if far < DRAG_FROM * scale {
                return;
            }
            press.dragging = true;
            self.scene.point_at(None, false);
        }
        let grip = press.grip;
        let Some(screen) = screens::screen_at(at.x, at.y) else { return };
        let spot = screen.spot_growing(at.x + grip[0], at.y + grip[1], grow);
        let spot = if screen.is_near_home(spot) { screen.home() } else { spot };
        self.scene.carry_to(screen, spot);
        self.paint(inner);
        self.wake(inner);
    }

    fn on_release(&mut self, at: POINT, inner: &Inner) -> Option<News> {
        // The last movement may not have arrived: it belongs where the button was let go.
        self.drag(at, inner);
        let press = self.press.take()?;
        // SAFETY: we have the capture.
        let _ = unsafe { ReleaseCapture() };
        if press.dragging {
            return Some(self.drop_here(inner));
        }
        let hit = self.scene.hit(at.x, at.y);
        self.point_at(hit.flatten(), false, inner);
        inner.stop_timer(TIP);
        if hit != Some(press.on) {
            return None;
        }
        let button = press.on.or_else(|| {
            let starts_or_stops = !matches!(self.model.phase, PillPhase::Held | PillPhase::Notice | PillPhase::Error);
            (starts_or_stops && self.model.buttons.contains(&PillButton::Main)).then_some(PillButton::Main)
        });
        button.map(News::Button)
    }

    fn drop_here(&mut self, inner: &Inner) -> News {
        let screen = self.scene.screen.clone();
        let [x, y] = screen.middle(self.scene.spot);
        let spot = screen.spot_around(x, y);
        let home = screen.is_near_home(spot);
        if home {
            self.settings.places.remove(&screen.key);
        } else {
            self.settings.places.insert(screen.key.clone(), screen.place_of(spot));
        }
        self.settings.pos = (!home).then(|| screen.middle(spot));
        self.stand(inner);
        News::Moved(Moved { pos: self.settings.pos, places: self.settings.places.clone() })
    }

    /// Something else took the mouse away in the middle of a click or a drag.
    fn on_capture_lost(&mut self, inner: &Inner) {
        if let Some(press) = self.press.take() {
            self.scene.point_at(None, false);
            if press.dragging {
                self.stand(inner);
            }
            self.wake(inner);
        }
    }

    // --- place

    fn stand(&mut self, inner: &Inner) {
        self.stand_on(self.scene.screen.clone(), inner);
    }

    fn stand_on(&mut self, screen: Screen, inner: &Inner) {
        if self.press.as_ref().is_some_and(|press| press.dragging) {
            return;
        }
        let spot = screen.away_from(self.chosen_spot(&screen), self.caret);
        let turned = spot.grow != self.scene.spot.grow;
        if screen == self.scene.screen && spot == self.scene.spot {
            return;
        }
        let rescaled = screen.scale != self.scene.screen.scale;
        self.scene.stand(screen, spot);
        if turned || rescaled {
            self.refresh(inner);
        } else {
            self.wake(inner);
        }
    }

    fn chosen_spot(&self, screen: &Screen) -> Spot {
        if let Some(place) = self.settings.places.get(&screen.key) {
            return screen.spot_at(*place);
        }
        match self.settings.pos {
            Some([x, y]) if self.settings.places.is_empty() && screen.bounds.holds(x, y) => screen.spot_around(x, y),
            _ => screen.home(),
        }
    }

    // --- showing

    fn wanted(&self) -> bool {
        let idle = self.model.phase == PillPhase::Idle;
        let asked_for = self.model.visible && !(idle && self.settings.mode == PillMode::WhileDictating);
        asked_for && !(self.full_screen && (idle || screens::must_not_be_covered()))
    }

    fn show_or_hide(&mut self, inner: &Inner) {
        let wanted = self.wanted();
        if wanted && !self.on_screen {
            self.on_screen = true;
            self.scene.opacity.jump(0.0);
            self.scene.opacity.to(1.0, 0.16);
            if self.scene.still {
                self.scene.finish();
            }
            self.paint(inner);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
            // SAFETY: our own window; the first picture is already in it.
            let _ = unsafe { SetWindowPos(inner.window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
            self.wake(inner);
        } else if wanted {
            self.scene.opacity.to(1.0, 0.12);
            self.wake(inner);
        } else if self.on_screen {
            if self.full_screen || self.scene.still {
                self.hide(inner);
            } else {
                self.scene.opacity.to(0.0, 0.14);
                self.wake(inner);
            }
        }
    }

    fn hide(&mut self, inner: &Inner) {
        self.on_screen = false;
        self.scene.finish();
        self.scene.opacity.jump(0.0);
        inner.clock.stop();
        // SAFETY: our own window.
        let _ = unsafe { ShowWindow(inner.window, SW_HIDE) };
        self.canvas.trim();
    }

    /// Works out the view anew and goes to it.
    fn refresh(&mut self, inner: &Inner) {
        let Ok(mut view) = self.build() else { return };
        // Long dictations: drop lines nobody sees any more, at a line break, so that nothing moves.
        let breaks = view.words.as_ref().map(|w| w.text.line_starts.clone()).unwrap_or_default();
        if breaks.len() > 2 * KEEP_LINES {
            let gone = breaks.len() - KEEP_LINES;
            self.words.forget_before(breaks[gone]);
            if let Ok(shorter) = self.build() {
                self.scene.forget_lines(gone);
                view = shorter;
            }
        }
        if view.title != self.title {
            self.title.clone_from(&view.title);
            // SAFETY: our own window. Screen readers read this name.
            let _ = unsafe { SetWindowTextW(inner.window, &HSTRING::from(self.title.as_str())) };
        }
        self.scene.set_view(view);
        if self.scene.is_moving() {
            self.wake(inner);
        } else {
            self.paint(inner);
        }
    }

    fn build(&mut self) -> Result<view::View> {
        self.secs = self.since.map_or(0, |since| since.elapsed().as_secs() as u32);
        let facts = Facts {
            model: &self.model,
            open: self.open,
            secs: self.secs,
            slow: self.slow_mic,
            words: &self.words,
            grow: self.scene.spot.grow,
        };
        view::build(&mut self.canvas, &self.look, &facts)
    }

    fn count_seconds(&mut self, inner: &Inner) {
        let listening = self.model.phase == PillPhase::Listening;
        if listening && self.since.is_some_and(|since| since.elapsed().as_secs() as u32 != self.secs) {
            self.refresh(inner);
        }
    }

    /// Makes sure that what is moving gets drawn.
    fn wake(&mut self, inner: &Inner) {
        if self.on_screen && self.scene.is_moving() {
            if self.drawn_at.elapsed().as_secs_f32() > LONGEST_STEP {
                self.drawn_at = Instant::now();
            }
            inner.clock.start();
        } else if self.on_screen {
            self.paint(inner);
        }
    }

    fn next_frame(&mut self, inner: &Inner) {
        if !self.on_screen {
            inner.clock.stop();
            return;
        }
        let step = self.drawn_at.elapsed().as_secs_f32().min(LONGEST_STEP);
        self.scene.step(step);
        self.count_seconds(inner);
        if !self.scene.is_moving() {
            inner.clock.stop();
            if self.scene.opacity.value() == 0.0 {
                self.hide(inner);
                return;
            }
        }
        self.paint(inner);
        if !self.scene.is_moving() {
            self.canvas.trim();
        }
    }

    fn paint(&mut self, inner: &Inner) {
        if !self.on_screen {
            return;
        }
        let begin = Instant::now();
        self.drawn_at = begin;
        // A picture that failed is simply missing; the next one gets a fresh target.
        let Ok(window) = self.scene.draw(&mut self.canvas, &self.look) else { return };
        let at = POINT { x: window.left, y: window.top };
        let size = SIZE { cx: window.width(), cy: window.height() };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (self.scene.opacity.value() * 255.0).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the picture in the canvas is at least `size` pixels large. Fails harmlessly on the lock screen.
        let _ = unsafe {
            UpdateLayeredWindow(
                inner.window,
                None,
                Some(&at),
                Some(&size),
                Some(self.canvas.dc()),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
        let ms = begin.elapsed().as_secs_f32() * 1000.0;
        self.stats.frames += 1;
        self.stats.total_ms += ms;
        self.stats.slowest_ms = self.stats.slowest_ms.max(ms);
    }
}

/// While no monitor is connected at all.
fn no_screen() -> Screen {
    let area = place::Rect { left: 0, top: 0, right: 1280, bottom: 720 };
    Screen { key: String::new(), bounds: area, work: area, scale: 1.0 }
}
