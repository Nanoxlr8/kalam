//! The capture thread against the real audio system of the PC it runs on, whatever that has: without a microphone it
//! must say so at once, with one it must record.
#![cfg(windows)]
use kalam_app::capture::{CaptureEvent, CaptureThread, Mic, MicChoice};
use kalam_core::orchestrator::Sound;
use kalam_core::FailReason;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

struct Rig {
    capture: CaptureThread,
    events: Receiver<(Instant, CaptureEvent)>,
    mics: Vec<Mic>,
}

fn rig(warm: bool) -> Rig {
    let (tell, events) = channel();
    let choice = MicChoice { warm, sound_volume: 30, ..MicChoice::default() };
    let spawned = Instant::now();
    let capture = CaptureThread::spawn(choice, move |event| drop(tell.send((Instant::now(), event)))).unwrap();
    assert!(spawned.elapsed() < Duration::from_millis(50), "spawning must not wait for the audio system");
    match events.recv_timeout(Duration::from_secs(15)) {
        Ok((_, CaptureEvent::Devices(mics))) => {
            println!("microphones: {mics:#?}");
            Rig { capture, events, mics }
        }
        other => panic!("the list of microphones comes first, not {other:?}"),
    }
}

impl Rig {
    /// Everything about one recording up to its last event.
    fn until_over(&self) -> Vec<(Instant, CaptureEvent)> {
        let mut all = vec![];
        loop {
            let (at, event) = self.events.recv_timeout(Duration::from_secs(8)).expect("an answer in time");
            let over = matches!(event, CaptureEvent::Ended { .. } | CaptureEvent::Failed { .. });
            all.push((at, event));
            if over {
                return all;
            }
        }
    }
}

#[test]
fn a_recording_works_or_fails_fast_with_the_reason() {
    let rig = rig(false);
    for round in 1..=5u64 {
        std::thread::sleep(Duration::from_millis(400)); // Long enough for the microphone to be closed again.
        let pressed = Instant::now();
        rig.capture.start(round);
        if rig.mics.is_empty() {
            let events = rig.until_over();
            let [(at, CaptureEvent::Failed { id, reason })] = &events[..] else { panic!("{events:?}") };
            println!("no microphone: {reason:?} after {:?}", *at - pressed);
            assert_eq!((*id, reason), (round, &FailReason::MicUnavailable(String::new())));
            assert!(*at - pressed < Duration::from_millis(500));
            continue;
        }
        let (at, first) = rig.events.recv_timeout(Duration::from_secs(3)).unwrap();
        let CaptureEvent::Started { mic, .. } = &first else { panic!("{first:?}") };
        println!("round {round}: {mic} is live after {:?}", at - pressed);
        assert!(rig.mics.iter().any(|known| known.name == *mic));
        rig.capture.play(Sound::Start);
        std::thread::sleep(Duration::from_millis(1000));
        let released = Instant::now();
        rig.capture.stop(round, Duration::from_millis(250));
        let events = rig.until_over();
        let (at, last) = &events[events.len() - 1];
        let CaptureEvent::Ended { total_secs, peak, .. } = last else { panic!("{last:?}") };
        println!("over {:?} after the release: {total_secs} s, peak {peak}", *at - released);
        // Virtual devices hand over what they had buffered, up to half a second.
        assert!((1.0..1.8).contains(total_secs), "{total_secs}");
        let frames = events.iter().filter(|(_, event)| matches!(event, CaptureEvent::Frame { .. })).count();
        assert_eq!(frames, (total_secs * 50.0).round() as usize);
        assert!(*at - released < Duration::from_millis(400));
    }
}

#[test]
fn a_warm_microphone_starts_at_once() {
    let rig = rig(true);
    if rig.mics.is_empty() {
        rig.capture.start(1);
        assert!(matches!(rig.until_over()[..], [(_, CaptureEvent::Failed { .. })]));
        return;
    }
    std::thread::sleep(Duration::from_millis(1500));
    let pressed = Instant::now();
    rig.capture.start(1);
    let (at, first) = rig.events.recv_timeout(Duration::from_secs(3)).unwrap();
    println!("warm: {first:?} after {:?}", at - pressed);
    assert!(matches!(first, CaptureEvent::Started { .. }) && at - pressed < Duration::from_millis(30));
    std::thread::sleep(Duration::from_millis(500));
    rig.capture.stop(1, Duration::ZERO);
    let events = rig.until_over();
    let Some((_, CaptureEvent::Ended { total_secs, .. })) = events.last() else { panic!("{events:?}") };
    assert!((0.9..1.2).contains(total_secs), "half a second from before the key: {total_secs}");
}

#[test]
fn a_missing_microphone_falls_back_to_the_default_one() {
    let rig = rig(false);
    let choice = MicChoice { id: Some("{0.0.1.00000000}.{gone}".into()), ..MicChoice::default() };
    rig.capture.set_mic(choice);
    rig.capture.start(1);
    let (_, first) = rig.events.recv_timeout(Duration::from_secs(4)).unwrap();
    match first {
        CaptureEvent::Started { mic, .. } => {
            let default = rig.mics.iter().find(|mic| mic.is_default).or(rig.mics.first());
            assert_eq!(Some(&mic), default.map(|mic| &mic.name));
        }
        CaptureEvent::Failed { reason, .. } => {
            assert!(rig.mics.is_empty() && reason == FailReason::MicUnavailable(String::new()), "{reason:?}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn starting_and_dropping_in_a_hurry_never_waits() {
    let begun = Instant::now();
    for round in 0..20u64 {
        let capture = CaptureThread::spawn(MicChoice::default(), |_| {}).unwrap();
        capture.start(round);
        capture.play(Sound::Stop);
        capture.stop(round, Duration::ZERO);
        capture.abort(round);
    }
    assert!(begun.elapsed() < Duration::from_secs(2));
}
