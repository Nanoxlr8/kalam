use super::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
enum Call {
    Prepare,
    Open(u32, Option<String>),
    Close,
    Replace,
}

/// A microphone driver that does what the test says.
#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Vec<Call>>>);

impl Source for Fake {
    fn prepare(&mut self, _: Option<&str>) {
        self.0.borrow_mut().push(Call::Prepare);
    }
    fn open(&mut self, stream: u32, id: Option<&str>) {
        self.0.borrow_mut().push(Call::Open(stream, id.map(String::from)));
    }
    fn close(&mut self) {
        self.0.borrow_mut().push(Call::Close);
    }
    fn replace(&mut self) {
        self.0.borrow_mut().push(Call::Replace);
    }
}

type Events = Rc<RefCell<Vec<CaptureEvent>>>;

struct Rig<E: FnMut(CaptureEvent)> {
    recorder: Recorder<Fake, E>,
    calls: Fake,
    events: Events,
    now: Instant,
    /// Counts samples, so lost or repeated sound shows up.
    next_sample: i16,
}

fn mic(id: &str) -> Mic {
    Mic { id: id.into(), name: format!("{id} mic"), is_default: id == "laptop", bluetooth: id == "buds" }
}

fn rig_with(choice: MicChoice) -> Rig<impl FnMut(CaptureEvent)> {
    let events = Events::default();
    let sink = events.clone();
    let calls = Fake::default();
    let recorder = Recorder::new(calls.clone(), move |event| sink.borrow_mut().push(event), choice);
    Rig { recorder, calls, events, now: Instant::now(), next_sample: 1 }
}

fn rig() -> Rig<impl FnMut(CaptureEvent)> {
    rig_with(MicChoice { sound_volume: 50, ..MicChoice::default() })
}

fn warm() -> Rig<impl FnMut(CaptureEvent)> {
    let mut rig = rig_with(MicChoice { warm: true, ..MicChoice::default() });
    rig.recorder.on_mics(rig.now, vec![mic("laptop"), mic("usb")]);
    rig.opened("laptop").talk(1000);
    rig
}

impl<E: FnMut(CaptureEvent)> Rig<E> {
    fn stream(&self) -> u32 {
        self.recorder.streams
    }

    fn report(&mut self, report: Report) -> &mut Self {
        let stream = self.stream();
        self.recorder.on_report(self.now, stream, report);
        self
    }

    fn opened(&mut self, id: &str) -> &mut Self {
        self.report(Report::Opened(mic(id)))
    }

    /// Time passes and the microphone says nothing.
    fn wait(&mut self, ms: u64) -> &mut Self {
        let end = self.now + Duration::from_millis(ms);
        let mut looks = 0;
        while let Some(at) = self.recorder.deadline().filter(|at| *at <= end) {
            self.now = self.now.max(at);
            self.recorder.tick(self.now);
            looks += 1;
            assert!(looks < 200, "ticks without getting anywhere");
        }
        self.now = end;
        self
    }

    /// 10 ms at a time, as from a real device.
    fn sound(&mut self, ms: u64, mut sample: impl FnMut(&mut Self) -> i16) -> &mut Self {
        for _ in 0..ms / 10 {
            self.wait(10);
            let samples = (0..160).map(|_| sample(self)).collect();
            self.report(Report::Sound(samples));
            self.recorder.tick(self.now);
        }
        self
    }

    fn talk(&mut self, ms: u64) -> &mut Self {
        self.sound(ms, |rig| {
            rig.next_sample = rig.next_sample % 30_000 + 1;
            rig.next_sample
        })
    }

    fn zeros(&mut self, ms: u64) -> &mut Self {
        self.sound(ms, |_| 0)
    }

    fn start(&mut self, id: JobId) -> &mut Self {
        self.recorder.start(self.now, id);
        self
    }

    fn stop(&mut self, id: JobId, tail: u64) -> &mut Self {
        self.recorder.stop(self.now, id, Duration::from_millis(tail));
        self.recorder.tick(self.now);
        self
    }

    /// The events since the last call as short words; frames are counted in milliseconds.
    fn heard(&mut self) -> String {
        let mut words: Vec<String> = vec![];
        let mut frames: Option<(JobId, u32)> = None;
        for event in self.events.borrow_mut().drain(..) {
            let word = match event {
                CaptureEvent::Frame { id, frame } => {
                    assert_eq!(frame.len(), 320);
                    let count = frames.filter(|(job, _)| *job == id).map_or(0, |(_, count)| count);
                    if count > 0 {
                        words.pop();
                    }
                    frames = Some((id, count + 20));
                    format!("frames({id},{})", count + 20)
                }
                CaptureEvent::Level { .. } => continue,
                CaptureEvent::Started { id, mic } => format!("started({id},{mic})"),
                CaptureEvent::Ended { id, total_secs, .. } => format!("ended({id},{:.0})", total_secs * 1000.0),
                CaptureEvent::Failed { id, reason } => format!("failed({id},{reason:?})"),
                CaptureEvent::Lost { id } => format!("lost({id})"),
                CaptureEvent::Devices(mics) => format!("devices({})", mics.len()),
                CaptureEvent::TestLevel(_) => "test".into(),
            };
            words.push(word);
        }
        words.join(" ")
    }

    fn samples(&self) -> Vec<i16> {
        let events = self.events.borrow();
        let frames = events.iter().filter_map(|event| match event {
            CaptureEvent::Frame { frame, .. } => Some(frame.iter().copied()),
            _ => None,
        });
        frames.flatten().collect()
    }

    fn calls(&mut self) -> Vec<Call> {
        self.calls.0.borrow_mut().drain(..).filter(|call| *call != Call::Prepare).collect()
    }
}

#[test]
fn a_normal_dictation_keeps_every_sample_and_closes_the_microphone() {
    let mut rig = rig();
    assert!(rig.recorder.deadline().is_none(), "idle means idle");
    rig.start(7).wait(60).opened("laptop");
    assert_eq!(rig.heard(), "", "nobody is told to speak before there is sound");
    rig.talk(1000).stop(7, 250).talk(500);
    let samples = rig.samples();
    assert!(samples.windows(2).all(|w| w[1] == w[0] % 30_000 + 1), "gap or repeat");
    assert_eq!(rig.heard(), "started(7,laptop mic) frames(7,1240) ended(7,1240)");
    assert_eq!(rig.calls(), [Call::Open(1, None), Call::Close]);
    assert!(rig.recorder.deadline().is_none());
}

#[test]
fn r30_the_tail_ends_even_if_the_microphone_stops_talking() {
    let mut rig = rig();
    rig.start(1).opened("laptop").talk(500).stop(1, 250).wait(249);
    assert!(!rig.heard().contains("ended"));
    rig.wait(1);
    assert_eq!(rig.heard(), "ended(1,500)");
}

#[test]
fn levels_come_25_times_a_second_and_are_zero_only_for_a_dead_microphone() {
    let mut rig = rig();
    let levels = |rig: &Rig<_>| -> Vec<f32> {
        let events: std::cell::Ref<Vec<CaptureEvent>> = rig.events.borrow();
        events
            .iter()
            .filter_map(|e| if let CaptureEvent::Level { level, .. } = e { Some(*level) } else { None })
            .collect()
    };
    fn typed<E: FnMut(CaptureEvent)>(rig: &mut Rig<E>) {
        rig.start(1).opened("laptop").talk(1000);
    }
    typed(&mut rig);
    assert_eq!(levels(&rig).len(), 25);
    assert!(levels(&rig).iter().all(|level| *level > 0.0));
    rig.stop(1, 0).heard();
    rig.start(2).opened("laptop").zeros(1000);
    assert!(levels(&rig).iter().all(|level| *level == 0.0));
    rig.stop(2, 0);
    let ended = rig.events.borrow().last().cloned();
    assert!(matches!(ended, Some(CaptureEvent::Ended { peak: 0.0, voiced_secs: 0.0, .. })), "{ended:?}");
}

#[test]
fn a_quick_press_on_a_slow_microphone_still_records_its_tail() {
    let mut rig = rig();
    rig.start(1).wait(100).stop(1, 250).wait(700).opened("usb").talk(400);
    assert_eq!(rig.heard(), "started(1,usb mic) frames(1,260) ended(1,260)");
}

#[test]
fn stop_now_does_not_wait_and_the_next_recording_follows_without_a_gap() {
    let mut rig = rig();
    rig.start(1).opened("laptop").talk(500).stop(1, 250).talk(100);
    rig.stop(1, 0).start(2).talk(200).stop(2, 0);
    let samples = rig.samples();
    assert!(samples.len() == 320 * 40 && samples.windows(2).all(|w| w[1] == w[0] % 30_000 + 1));
    assert_eq!(
        rig.heard(),
        "started(1,laptop mic) frames(1,600) ended(1,600) started(2,laptop mic) frames(2,200) ended(2,200)"
    );
    // Even without the stop.
    rig.wait(1000).start(3).opened("laptop").talk(100).start(4).wait(10);
    assert_eq!(rig.heard(), "started(3,laptop mic) frames(3,100) ended(3,100) started(4,laptop mic)");
}

#[test]
fn stopping_before_the_microphone_opened_ends_with_nothing() {
    let mut rig = rig();
    rig.start(1).wait(50).stop(1, 0);
    assert_eq!(rig.heard(), "ended(1,0)");
    rig.stop(1, 0).stop(99, 100).wait(5000);
    assert_eq!(rig.heard(), "");
}

#[test]
fn abort_is_silent_and_final() {
    let mut rig = rig();
    rig.start(1).opened("laptop").talk(500).heard();
    rig.recorder.abort(rig.now, 1);
    rig.stop(1, 250).talk(100).wait(5000);
    assert_eq!(rig.heard(), "");
    assert_eq!(rig.calls(), [Call::Open(1, None), Call::Close]);
}

#[test]
fn r28_a_warm_microphone_gives_the_half_second_before_the_key() {
    let mut rig = warm();
    assert_eq!(rig.heard(), "devices(2)");
    rig.start(1);
    assert_eq!(rig.heard(), "started(1,laptop mic) frames(1,500)", "at once, without waiting for the device");
    rig.talk(300).stop(1, 100).talk(200);
    rig.start(2);
    assert_eq!(
        rig.heard(),
        "frames(1,400) ended(1,900) started(2,laptop mic) frames(2,100)",
        "sound that belongs to the last dictation is not repeated"
    );
    assert_eq!(rig.calls(), [Call::Open(1, None)], "opened once and kept");
}

#[test]
fn a_warm_microphone_that_died_quietly_is_opened_again_for_the_recording() {
    let mut rig = warm();
    rig.heard();
    rig.now += Duration::from_secs(3600); // The PC slept; no timer ran.
    rig.start(1);
    rig.recorder.tick(rig.now);
    assert_eq!(rig.heard(), "", "old sound from before is not used");
    rig.wait(50).opened("laptop").talk(200).stop(1, 0);
    assert_eq!(rig.heard(), "started(1,laptop mic) frames(1,200) ended(1,200)");
}

#[test]
fn a_warm_microphone_that_keeps_failing_is_left_alone_until_something_changes() {
    let mut rig = warm();
    rig.calls();
    rig.wait(60_000);
    assert_eq!(rig.calls(), [Call::Open(2, None), Call::Replace], "one more try, then rest");
    assert!(rig.recorder.deadline().is_none());
    rig.recorder.refresh(rig.now);
    assert_eq!(rig.calls(), [Call::Open(3, None)]);
    rig.report(Report::Failed(Fault::NoDevice)).wait(60_000);
    assert_eq!(rig.calls(), []);
    rig.recorder.on_mics(rig.now, vec![mic("laptop")]);
    assert_eq!(rig.calls(), [Call::Open(4, None)]);
}

#[test]
fn switching_warm_mode_on_and_off_opens_and_closes() {
    let mut rig = rig();
    rig.recorder.set_mic(rig.now, MicChoice { warm: true, ..MicChoice::default() });
    rig.recorder.set_mic(rig.now, MicChoice { warm: true, id: Some("usb".into()), ..MicChoice::default() });
    rig.recorder.set_mic(rig.now, MicChoice { warm: true, id: Some("usb".into()), ..MicChoice::default() });
    rig.recorder.set_mic(rig.now, MicChoice::default());
    assert_eq!(rig.calls(), [Call::Open(1, None), Call::Close, Call::Open(2, Some("usb".into())), Call::Close]);
}

#[test]
fn a_warm_microphone_follows_the_default_device() {
    let mut rig = warm();
    rig.calls();
    let usb = Mic { is_default: true, ..mic("usb") };
    rig.recorder.on_mics(rig.now, vec![usb, Mic { is_default: false, ..mic("laptop") }]);
    assert_eq!(rig.calls(), [Call::Close, Call::Open(2, None)]);
}

#[test]
fn unplugging_reports_it_and_keeps_what_was_said() {
    let mut rig = rig();
    rig.start(1).opened("usb").talk(700);
    rig.recorder.on_unplugged(rig.now, "laptop");
    rig.recorder.on_unplugged(rig.now, "usb");
    assert_eq!(rig.heard(), "started(1,usb mic) frames(1,700) lost(1) ended(1,700)");
    // Or the driver notices first, and Windows has only another microphone to offer.
    rig.start(2).opened("usb").talk(700).report(Report::Failed(Fault::Broken("usb mic".into())));
    rig.wait(100).opened("laptop");
    assert_eq!(rig.heard(), "started(2,usb mic) frames(2,700) lost(2) ended(2,700)");
    rig.start(3).opened("usb").talk(100).report(Report::Failed(Fault::Broken(String::new())));
    rig.wait(100).report(Report::Failed(Fault::NoDevice));
    assert_eq!(rig.heard(), "started(3,usb mic) frames(3,100) lost(3) ended(3,100)");
    assert!(rig.recorder.deadline().is_none());
}

#[test]
fn a_stalled_microphone_is_reopened_and_the_recording_goes_on() {
    let mut rig = rig();
    rig.start(1).opened("laptop").talk(500).wait(299);
    assert_eq!(rig.calls().len(), 1);
    rig.wait(1);
    assert_eq!(rig.calls(), [Call::Open(2, None)]);
    rig.wait(80).opened("laptop").talk(500).stop(1, 0);
    assert_eq!(rig.heard(), "started(1,laptop mic) frames(1,1000) ended(1,1000)");
}

#[test]
fn sound_from_a_stream_that_was_given_up_is_ignored() {
    let mut rig = rig();
    rig.start(1).opened("laptop").talk(100).wait(300);
    rig.recorder.on_report(rig.now, 1, Report::Sound(vec![9; 1600]));
    rig.recorder.on_report(rig.now, 1, Report::Failed(Fault::NoDevice));
    rig.opened("laptop").talk(100).stop(1, 0);
    assert_eq!(rig.heard(), "started(1,laptop mic) frames(1,200) ended(1,200)");
}

#[test]
fn a_microphone_that_never_comes_back_ends_the_recording_before_the_app_gives_up() {
    for opens in [false, true] {
        let mut rig = rig();
        rig.start(1).opened("laptop").talk(500);
        rig.heard();
        for _ in 0..29 {
            rig.wait(100);
            if opens && rig.recorder.stream.as_ref().is_some_and(|stream| stream.opened.is_none()) {
                rig.opened("laptop");
            }
        }
        assert_eq!(rig.heard(), "lost(1) ended(1,500)", "within the three seconds the orchestrator waits");
        assert_eq!(rig.calls().contains(&Call::Replace), !opens, "a driver that hangs is left behind");
        rig.wait(60_000);
        assert!(rig.recorder.deadline().is_none());
    }
}

#[test]
fn r32_a_stream_with_half_the_sound_missing_is_reopened_but_not_for_ever() {
    let mut rig = rig();
    rig.start(1).opened("laptop");
    for _ in 0..1000 {
        rig.wait(10).talk(10);
        if rig.recorder.stream.as_ref().is_some_and(|stream| stream.opened.is_none()) {
            rig.opened("laptop");
        }
    }
    assert_eq!(rig.calls().len(), 3);
    rig.stop(1, 0);
    assert!(rig.heard().ends_with(" ended(1,10000)"), "nothing that did arrive is lost");
}

#[test]
fn problems_with_opening_have_a_useful_reason() {
    let failing = |faults: Vec<Fault>| {
        let mut rig = rig();
        rig.start(1);
        for fault in faults {
            rig.report(Report::Failed(fault)).wait(100);
        }
        rig.wait(5000);
        assert!(rig.recorder.deadline().is_none());
        rig.heard()
    };
    let broken = || Fault::Broken("usb mic".into());
    assert_eq!(failing(vec![Fault::NoDevice]), "failed(1,MicUnavailable(\"\"))");
    assert_eq!(failing(vec![Fault::Blocked]), "failed(1,MicBlocked)");
    assert_eq!(failing(vec![Fault::Busy("usb mic".into())]), "failed(1,MicBusy(\"usb mic\"))");
    assert_eq!(failing(vec![broken(); 20]), "failed(1,MicUnavailable(\"usb mic\"))");
}

#[test]
fn no_microphone_fails_at_once() {
    let mut rig = rig();
    rig.start(1).report(Report::Failed(Fault::NoDevice));
    assert_eq!(rig.heard(), "failed(1,MicUnavailable(\"\"))");
}

#[test]
fn a_driver_that_fails_once_gets_a_second_chance() {
    let mut rig = rig();
    rig.start(1).report(Report::Failed(Fault::Broken("laptop mic".into()))).wait(100);
    rig.opened("laptop").talk(100).stop(1, 0);
    assert_eq!(rig.heard(), "started(1,laptop mic) frames(1,100) ended(1,100)");
}

#[test]
fn a_driver_that_hangs_is_replaced_and_the_next_dictation_works() {
    let mut rig = rig();
    rig.recorder.on_mics(rig.now, vec![mic("laptop")]);
    rig.start(1).wait(2999);
    assert_eq!(rig.heard(), "devices(1) failed(1,MicUnavailable(\"laptop mic\"))");
    assert_eq!(rig.calls(), [Call::Open(1, None), Call::Replace]);
    rig.start(2).opened("laptop").talk(100).stop(2, 0);
    assert_eq!(rig.heard(), "started(2,laptop mic) frames(2,100) ended(2,100)");
}

#[test]
fn a_warm_driver_that_was_already_hanging_does_not_cost_the_dictation() {
    let mut rig = rig_with(MicChoice { warm: true, ..MicChoice::default() });
    rig.recorder.on_mics(rig.now, vec![mic("laptop")]);
    rig.wait(2000).start(1).wait(800);
    assert_eq!(rig.calls(), [Call::Open(1, None), Call::Replace, Call::Open(2, None)]);
    rig.opened("laptop").talk(100).stop(1, 0);
    assert_eq!(rig.heard(), "devices(1) started(1,laptop mic) frames(1,100) ended(1,100)");
}

#[test]
fn r31_bluetooth_is_ready_only_when_its_link_is_up() {
    let mut rig = rig();
    rig.start(1).wait(300).opened("buds").zeros(1200);
    assert_eq!(rig.heard(), "", "zeros from a sleeping headset are not a ready microphone");
    rig.talk(600).stop(1, 250).talk(500);
    assert_eq!(rig.heard(), "started(1,buds mic) frames(1,1000) ended(1,1000)", "with a longer tail");
}

#[test]
fn a_muted_headset_still_starts_in_time_and_shows_silence() {
    for delay in [0, 300, 1500, 2400] {
        let mut rig = rig();
        rig.start(1).wait(delay).opened("buds").zeros(2900 - delay);
        assert!(rig.heard().starts_with("started(1,buds mic) frames"), "after {delay} ms");
    }
}

#[test]
fn the_level_test_runs_until_it_is_stopped_or_somebody_dictates() {
    let mut rig = rig();
    rig.recorder.test(rig.now, Some(Some("usb".into())));
    rig.opened("usb").talk(400);
    assert_eq!(rig.heard(), "test ".repeat(10).trim_end());
    rig.recorder.test(rig.now, None);
    rig.talk(400);
    assert_eq!(rig.heard(), "");
    assert_eq!(rig.calls(), [Call::Open(1, Some("usb".into())), Call::Close]);

    rig.recorder.test(rig.now, Some(Some("usb".into())));
    rig.opened("usb").talk(100).heard();
    rig.start(1).opened("laptop").talk(100).stop(1, 0).wait(5000);
    assert_eq!(rig.heard(), "started(1,laptop mic) frames(1,100) ended(1,100)");
    assert_eq!(rig.calls().last(), Some(&Call::Close));
    assert!(rig.recorder.deadline().is_none());
}

#[test]
fn the_level_test_of_a_warm_microphone_hands_it_back() {
    let mut rig = warm();
    rig.recorder.test(rig.now, Some(None));
    rig.talk(100);
    rig.recorder.test(rig.now, None);
    rig.talk(600).heard();
    rig.start(1);
    assert_eq!(rig.heard(), "started(1,laptop mic) frames(1,500)");
    assert_eq!(rig.calls(), [Call::Open(1, None)]);
}

#[test]
fn the_same_list_of_microphones_is_reported_once() {
    let mut rig = rig();
    for _ in 0..3 {
        rig.recorder.on_mics(rig.now, vec![]);
    }
    rig.recorder.on_mics(rig.now, vec![mic("usb")]);
    assert_eq!(rig.heard(), "devices(0) devices(1)");
}

#[test]
fn the_start_sound_is_taken_out_of_the_recording() {
    let mut rig = rig();
    rig.start(1).opened("laptop").zeros(100);
    rig.events.borrow_mut().clear();
    rig.recorder.expect_tone(rig.now);
    let mut i = 0;
    rig.sound(600, |_| {
        i += 1;
        ((i as f32 * 660.0 / 16_000.0 * std::f32::consts::TAU).sin() * 3000.0) as i16
    });
    let late = rig.samples();
    let loudest = late[3200..].iter().map(|s| s.unsigned_abs()).max();
    assert!(loudest < Some(100), "{loudest:?}");
}

#[test]
fn after_a_bug_the_recording_is_kept_and_the_next_one_works() {
    let mut rig = rig();
    rig.start(1).opened("laptop").talk(300);
    rig.recorder.start_over(rig.now);
    rig.start(2);
    rig.recorder.start_over(rig.now);
    rig.start(3).opened("laptop").talk(100).stop(3, 0);
    let heard = rig.heard();
    assert!(heard.starts_with("started(1,laptop mic) frames(1,300) ended(1,300) failed(2,Internal("), "{heard}");
    assert!(heard.ends_with("started(3,laptop mic) frames(3,100) ended(3,100)"), "{heard}");
}

/// Whatever the user and the device do: every recording is answered in time, in order, and at rest nothing is open.
#[test]
fn random_devices_never_leave_a_recording_open() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let ids = ["laptop", "usb", "buds"];
    for round in 0..400 {
        let mut rig = rig_with(MicChoice { warm: round % 2 == 0, ..MicChoice::default() });
        rig.recorder.on_mics(rig.now, ids.map(mic).to_vec());
        let mut job = 0;
        for _ in 0..80 {
            let id = ids[random(3) as usize];
            match random(14) {
                0 | 1 => {
                    job += 1;
                    rig.start(job);
                }
                2 => _ = rig.stop(job, [0, 60, 250][random(3) as usize]),
                3 => rig.recorder.abort(rig.now, job),
                4 | 5 => _ = rig.opened(id),
                6..=8 => _ = rig.talk(random(80) * 10),
                9 => _ = rig.zeros(random(80) * 10),
                10 => _ = rig.wait(random(3500)),
                11 => {
                    let faults = [Fault::NoDevice, Fault::Blocked, Fault::Broken(String::new())];
                    rig.report(Report::Failed(faults[random(3) as usize].clone()));
                }
                12 => rig.recorder.on_unplugged(rig.now, id),
                _ => rig.recorder.test(rig.now, (random(2) == 0).then(|| Some(id.into()))),
            }
        }
        rig.recorder.test(rig.now, None);
        rig.stop(job, 250).wait(3000);
        rig.recorder.set_mic(rig.now, MicChoice { sound_volume: 1, ..MicChoice::default() });
        assert!(rig.recorder.deadline().is_none() && rig.recorder.stream.is_none(), "round {round}");
        let mut open: Option<JobId> = None;
        for event in rig.events.borrow().iter() {
            match event {
                CaptureEvent::Started { id, .. } => {
                    assert!(open.is_none_or(|before| before < *id), "round {round}");
                    open = Some(*id);
                }
                CaptureEvent::Frame { id, .. } | CaptureEvent::Level { id, .. } | CaptureEvent::Lost { id } => {
                    assert_eq!(open, Some(*id), "round {round}");
                }
                CaptureEvent::Ended { id, total_secs, .. } => {
                    assert!(open == Some(*id) || *total_secs == 0.0, "round {round}");
                    open = None;
                }
                CaptureEvent::Failed { id, .. } => assert_ne!(open, Some(*id), "round {round}"),
                CaptureEvent::Devices(_) | CaptureEvent::TestLevel(_) => {}
            }
        }
    }
}
