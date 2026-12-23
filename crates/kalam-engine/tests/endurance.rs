//! Many dictations: none lost, none doubled, none late, nothing left behind.
mod common;
use common::*;
use kalam_core::data::AttemptStatus;
use kalam_engine::mock::{ClipPlan, End, Greeting, LivePlan};
use std::time::{Duration, Instant};

/// Always the same "chance", so a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn one_in(&mut self, n: u64) -> bool {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.is_multiple_of(n)
    }
}

/// 300 dictations while every fifth request to anybody is never answered.
#[test]
fn stalls_never_cost_a_dictation_or_more_than_four_seconds() {
    const EACH: u64 = 50;
    let people: Vec<_> = (1..=6u64)
        .map(|seed| {
            std::thread::spawn(move || {
                let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                let rig = Rig::new(&["gemini", "elevenlabs", "groq"]);
                let mut waits = Vec::new();
                for id in 1..=EACH {
                    let text = format!("dictation {seed} {id} goes here");
                    rig.mock.say(&text);
                    let end = if dice.one_in(5) { End::Stall } else { End::Generation };
                    rig.mock.live(LivePlan { end, final_ms: 150, ..LivePlan::default() });
                    for model in [CLIP, SCRIBE, FLASH, FLASH_2, WHISPER] {
                        rig.mock.clip(model, ClipPlan { stall: dice.one_in(5), latency_ms: 250, ..ClipPlan::default() });
                    }
                    rig.begin(id, SMART);
                    rig.push(id, &speech(0.6));
                    let up = Instant::now();
                    rig.engine.finish(id, 0.6);
                    let done = rig.end_of(id).unwrap_or_else(|e| panic!("lost {id}: {e:?}"));
                    waits.push(up.elapsed());
                    assert_eq!(done.text, text, "every dictation gets its own words");
                }
                rig.listen(ms(1_500));
                assert!((1..=EACH).all(|id| rig.ends_of(id) == 1), "exactly one end each");
                assert_eq!(rig.open_attempts(), 0);
                rig.assert_clean();
                waits
            })
        })
        .collect();
    let mut waits: Vec<Duration> = people.into_iter().flat_map(|p| p.join().unwrap()).collect();
    waits.sort();
    assert_eq!(waits.len(), 300);
    println!("p50 {:?}, p90 {:?}, p99 {:?}, slowest {:?}", waits[150], waits[270], waits[297], waits[299]);
    assert!(waits[299] < ms(4_000), "slowest: {:?}", waits[299]);
}

/// 2,000 dictations that end in every possible way at every possible moment.
#[test]
fn two_thousand_dictations_leave_nothing_behind() {
    let rig = Rig::new(&["gemini", "groq"]);
    rig.mock.live(LivePlan { setup_ms: 1, final_ms: 1, ..LivePlan::default() });
    rig.mock.clip(CLIP, ClipPlan { latency_ms: 1, ..ClipPlan::default() });
    let handles = || std::fs::read_dir("/proc/self/fd").map_or(0, |d| d.count());
    let mut before = 0;
    let mut dice = Dice(7);
    let sound = speech(0.1);
    let mut answered = 0;
    for id in 1..=2_000u64 {
        if dice.one_in(10) {
            rig.mock.next_live(LivePlan { greeting: Greeting::Close(1011, "Internal error encountered.".into()), ..LivePlan::default() });
        }
        rig.begin(id, SMART);
        rig.push(id, &sound);
        match id % 4 {
            0 => rig.engine.cancel(id),
            1 => {
                std::thread::sleep(ms(2));
                rig.engine.cancel(id);
            }
            2 => {
                rig.engine.finish(id, 0.1);
                rig.engine.cancel(id);
            }
            _ => {
                rig.engine.finish(id, 0.1);
                rig.end_of(id).unwrap();
                answered += 1;
            }
        }
        if id == 200 {
            rig.listen(ms(1_500));
            before = handles();
        }
    }
    assert_eq!(answered, 500);
    rig.listen(ms(1_500));
    assert_eq!(rig.mock.open_live_sockets(), 1, "only the spare");
    // The pool may keep a few idle connections for the next request.
    assert!(rig.mock.open_connections() <= 8, "{} connections", rig.mock.open_connections());
    let after = handles();
    assert!(after <= before + 8, "{before} handles before, {after} after");
    assert_eq!(rig.open_attempts(), 0);
    let doubled = (1..=2_000).filter(|id| rig.ends_of(*id) > 1).count();
    assert_eq!(doubled, 0);
    // Shutting down closes everything.
    rig.engine.shutdown();
    rig.wait_until(ms(2_000), "all connections to close", |r| r.mock.open_connections() == 0);
}

/// What the engine itself adds between key-up and the text.
#[test]
fn the_engine_adds_only_milliseconds() {
    const SERVER: u64 = 100;
    let rig = Rig::new(&["gemini"]);
    rig.mock.live(LivePlan { final_ms: SERVER, ..LivePlan::default() });
    let mut added = Vec::new();
    for id in 1..=30 {
        rig.wait_for_spare();
        rig.begin(id, SMART);
        rig.talk(id, &speech(0.6));
        let up = Instant::now();
        rig.engine.finish(id, 0.6);
        let done = rig.end_of(id).unwrap();
        assert!(!done.route.backup);
        added.push(up.elapsed().saturating_sub(ms(SERVER)));
    }
    added.sort();
    println!("added: p50 {:?}, p90 {:?}, worst {:?}", added[15], added[27], added[29]);
    assert!(added[15] < ms(15), "p50 {:?}", added[15]);
    assert_eq!(rig.attempts(1), [(LIVE.to_string(), AttemptStatus::Ok)]);
}
