//! How long it takes and what it costs, against a service that always takes the same time.
use super::app::*;
use super::support::*;
use kalam_engine::mock::LivePlan;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::*;

const SAID: &str = "ابعت الـ report بكرة";
const SERVICE: u64 = 60;

/// p50 and p90, in ms.
fn spread(what: &str, mut times: Vec<Duration>) -> (f32, f32) {
    times.sort();
    let at = |share: usize| times[(times.len() - 1) * share / 100].as_secs_f32() * 1000.0;
    println!("TIMING {what}: n={} p50={:.0} ms p90={:.0} ms max={:.0} ms", times.len(), at(50), at(90), at(100));
    (at(50), at(90))
}

#[test]
fn how_long_it_takes() {
    let Some(_desktop) = desktop() else { return };
    let target = Helper::target();
    // The recording goes on for a moment after the release: shorter when the user was already quiet.
    let quiet = [speech(0.75), vec![0; 16_000]].concat();
    for (what, sound, held, tail) in [("already quiet", quiet, 1200, 60), ("still talking", speech(10.0), 700, 250)] {
        let app = App::with(sound, |_| {});
        app.mock.say(SAID);
        app.mock.live(LivePlan { final_ms: SERVICE, ..LivePlan::default() });
        for (which, way) in [(EDIT, "edit control"), (DRAWN, "paste")] {
            target.focus(which);
            let (mut starts, mut ends) = (vec![], vec![]);
            for round in 0..25 {
                target.clear();
                let (down, up) = hold(ms(held));
                // Kalam cannot see that the painted field was emptied, so it puts a space before the next text.
                while target.text(which).trim_start() != SAID {
                    assert!(up.elapsed() < ms(4000), "round {round}: {:?} {:?}", target.text(which), app.diary_since(down));
                    std::thread::sleep(Duration::from_micros(500));
                }
                ends.push(up.elapsed());
                starts.push(app.says(down, LISTENING, ms(1000)) - down);
                app.says(up, "3 words", ms(1000));
                std::thread::sleep(ms(250));
            }
            let (_, slow_start) = spread(&format!("{what}, {way}: press to recording"), starts);
            let own = ends.iter().map(|time| time.saturating_sub(ms(tail + SERVICE))).collect();
            spread(&format!("{what}, {way}: release to text"), ends);
            let (_, slow_end) = spread(&format!("{what}, {way}: of that Kalam itself, without {tail} ms tail and {SERVICE} ms service"), own);
            assert!(slow_start < 100.0 && slow_end < 200.0, "too slow");
        }
    }
}

struct Cost {
    private_mb: f32,
    handles: u32,
    drawing: u32,
    windows: u32,
    processor: Duration,
}

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) }.unwrap();
    }
}

impl Process {
    fn open(pid: u32) -> Process {
        Process(unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) }.unwrap())
    }

    fn cost(&self, when: &str) -> Cost {
        let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of_val(&memory) as u32;
        let mut handles = 0;
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        let (drawing, windows) = unsafe {
            GetProcessMemoryInfo(self.0, (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>(), size).unwrap();
            GetProcessHandleCount(self.0, &mut handles).unwrap();
            GetProcessTimes(self.0, &mut start, &mut end, &mut kernel, &mut user).unwrap();
            (GetGuiResources(self.0, GR_GDIOBJECTS), GetGuiResources(self.0, GR_USEROBJECTS))
        };
        let ticks = |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        let processor = Duration::from_nanos((ticks(kernel) + ticks(user)) * 100);
        let cost = Cost { private_mb: memory.PrivateUsage as f32 / 1_048_576.0, handles, drawing, windows, processor };
        println!(
            "COST {when}: {:.1} MB private, {handles} handles, {drawing} GDI and {windows} USER objects, {:.2} s of processor time",
            cost.private_mb,
            processor.as_secs_f32()
        );
        cost
    }
}

#[test]
fn two_hundred_dictations_leave_nothing_behind() {
    let Some(_desktop) = desktop() else { return };
    let (target, app) = (Helper::target(), App::start());
    app.mock.say(SAID);
    let process = Process::open(app.pid());
    let idle = |when: &str| {
        // Until the pill rests and buffers that are kept for a moment are gone.
        std::thread::sleep(ms(6000));
        let before = process.cost(when);
        std::thread::sleep(ms(10_000));
        let used = process.cost(when).processor - before.processor;
        println!("COST {when}: {} ms of processor time in 10 s of rest", used.as_millis());
        assert!(used < ms(100), "{used:?} while nothing happens");
        before
    };
    idle("at the start");
    let mut warm = None;
    for round in 1..=200 {
        let which = if round % 2 == 0 { EDIT } else { DRAWN };
        target.focus(which);
        target.clear();
        let (_, up) = hold(ms(400));
        wait_for("the text", ms(5000), || target.text(which) == SAID);
        app.says(up, "3 words", ms(1000));
        if round == 20 {
            warm = Some(idle("after 20"));
        }
    }
    let (warm, end) = (warm.unwrap(), idle("after 200"));
    assert_eq!(app.rows().len(), 200);
    assert!(end.private_mb < warm.private_mb + 4.0, "memory grows");
    assert!(end.handles < warm.handles + 20 && end.drawing < warm.drawing + 10 && end.windows < warm.windows + 10, "handles grow");
    let started = Instant::now();
    drop(process);
    let mut app = app;
    app.quit();
    println!("COST the end takes {:?}", started.elapsed());
}
