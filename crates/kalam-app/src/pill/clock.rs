//! The frame clock: tells the window "draw now" in step with the screen, at most about 75 times a second, and only between
//! `start` and `stop`. Stopped, its thread sleeps for good and costs nothing.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Screens faster than this get every second or third picture.
const SHORTEST: Duration = Duration::from_micros(12_500);
/// A wait for the screen that ends sooner did not wait: no screen, or the desktop is locked.
const NO_WAIT: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Sleep,
    Run,
    Quit,
}

struct Shared {
    order: Mutex<Order>,
    changed: Condvar,
    /// A "draw now" is on its way. No second one is sent before it is handled, however slow the window is.
    pending: AtomicBool,
}

pub struct Clock {
    shared: Arc<Shared>,
}

impl Clock {
    /// Posts `message` to `window`.
    pub fn new(window: HWND, message: u32) -> std::io::Result<Clock> {
        let shared = Arc::new(Shared {
            order: Mutex::new(Order::Sleep),
            changed: Condvar::new(),
            pending: AtomicBool::new(false),
        });
        let (theirs, window) = (shared.clone(), window.0 as isize);
        std::thread::Builder::new()
            .name("pill clock".into())
            .stack_size(64 * 1024)
            .spawn(move || run(&theirs, window, message))?;
        Ok(Clock { shared })
    }

    pub fn start(&self) {
        self.order(Order::Run);
    }

    pub fn stop(&self) {
        self.order(Order::Sleep);
    }

    /// To be called first thing when the message is handled.
    pub fn arrived(&self) {
        self.shared.pending.store(false, Ordering::Release);
    }

    fn order(&self, order: Order) {
        let mut current = self.shared.order.lock().unwrap_or_else(PoisonError::into_inner);
        if *current != order {
            *current = order;
            self.shared.changed.notify_one();
        }
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        self.order(Order::Quit);
    }
}

fn run(shared: &Shared, window: isize, message: u32) {
    let nap = Nap::new();
    let mut last = Instant::now();
    loop {
        {
            let mut order = shared.order.lock().unwrap_or_else(PoisonError::into_inner);
            while *order == Order::Sleep {
                order = shared.changed.wait(order).unwrap_or_else(PoisonError::into_inner);
            }
            if *order == Order::Quit {
                return;
            }
        }
        while last.elapsed() < SHORTEST {
            let asked = Instant::now();
            // SAFETY: no arguments; blocks until the next picture is on the screen.
            let waited = unsafe { DwmFlush() }.is_ok() && asked.elapsed() >= NO_WAIT;
            if !waited {
                nap.sleep(Duration::from_millis(16).saturating_sub(last.elapsed()).max(NO_WAIT));
            }
        }
        last = Instant::now();
        if !shared.pending.swap(true, Ordering::AcqRel) {
            // SAFETY: posting to a window that is gone fails harmlessly.
            let posted = unsafe { PostMessageW(Some(HWND(window as *mut _)), message, WPARAM(0), LPARAM(0)) };
            if posted.is_err() {
                shared.pending.store(false, Ordering::Release);
            }
        }
    }
}

/// Sleeps for a few milliseconds without rounding them up to 15.6.
struct Nap(Option<HANDLE>);

impl Nap {
    fn new() -> Nap {
        // SAFETY: plain call; before Windows 10 1803 it fails and we use the ordinary sleep.
        let timer = unsafe {
            CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
        };
        Nap(timer.ok())
    }

    fn sleep(&self, time: Duration) {
        if let Some(timer) = self.0 {
            // Negative: from now on, in steps of 100 ns.
            let due = -(time.as_nanos() as i64 / 100);
            // SAFETY: the timer is ours; the wait ends at the latest after 100 ms.
            unsafe {
                if SetWaitableTimer(timer, &due, 0, None, None, false).is_ok() {
                    WaitForSingleObject(timer, 100);
                    return;
                }
            }
        }
        std::thread::sleep(time);
    }
}

impl Drop for Nap {
    fn drop(&mut self) {
        if let Some(timer) = self.0 {
            // SAFETY: ours, and nobody waits for it any more.
            let _ = unsafe { CloseHandle(timer) };
        }
    }
}
