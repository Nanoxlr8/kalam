//! The offline engine from the outside: real processes, killed, hung and lying ones included.
//!
//! This program is its own helper, so it has its own `main`. Tests with the real model run when
//! `KALAM_LOCAL_TEST_DIR` names a folder for it (it is downloaded there if missing); `KALAM_LOCAL_TEST_CLIPS` may name a
//! JSON list of `{"wav", "hyp"}` whose transcripts must match.
use kalam_core::JobId;
use kalam_engine::local::*;
use kalam_engine::LocalModelState;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: usize = 16_000;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--local-engine") => {
            note_start(&args[2]);
            std::process::exit(kalam_engine::local_helper_main());
        }
        Some("--fake-helper") => {
            let start = note_start(&args[2]);
            fake_helper(&args[3], start);
        }
        filter => run_tests(filter.unwrap_or("")),
    }
}

/// Appends our process number to the file and says how many were there before.
fn note_start(file: &str) -> usize {
    let before = std::fs::read_to_string(file).map_or(0, |s| s.lines().count());
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
    writeln!(log, "{}", std::process::id()).unwrap();
    before
}

fn run_tests(filter: &str) {
    let mut tests: Vec<(&str, fn())> = vec![
        ("not_installed_is_said_at_once", not_installed_is_said_at_once),
        ("one_dictation", one_dictation),
        ("audio_waits_for_a_slow_start", audio_waits_for_a_slow_start),
        ("a_crash_costs_nothing", a_crash_costs_nothing),
        ("two_crashes_end_the_attempt", two_crashes_end_the_attempt),
        ("nonsense_on_the_pipe_is_a_crash", nonsense_on_the_pipe_is_a_crash),
        ("a_hanging_helper_is_replaced_once", a_hanging_helper_is_replaced_once),
        ("no_memory_is_said_once", no_memory_is_said_once),
        ("a_model_that_cannot_be_loaded_asks_for_a_new_download", cannot_be_loaded),
        ("an_idle_helper_goes_away", an_idle_helper_goes_away),
        ("cancel_and_unknown_jobs", cancel_and_unknown_jobs),
        ("shutdown_answers_everybody", shutdown_answers_everybody),
        ("remove_deletes_the_model", remove_deletes_the_model),
    ];
    if std::env::var_os("KALAM_LOCAL_TEST_DIR").is_some() {
        tests.extend([
            ("real_download", real_download as fn()),
            ("real_clip", real_clip),
            ("real_clips_match_the_reference", real_clips),
            ("real_time_dictation", real_time_dictation),
            ("real_two_jobs_live_first", real_two_jobs),
            ("real_cancel_mid_decode", real_cancel),
            ("real_kill_mid_decode", real_kill),
            ("real_helper_dies_with_its_parent", real_orphan),
        ]);
    }
    let mut failed = vec![];
    for (name, test) in tests.into_iter().filter(|(name, _)| name.contains(filter)) {
        let started = Instant::now();
        let result = std::panic::catch_unwind(test);
        println!("test {name} ... {} ({:.1} s)", if result.is_ok() { "ok" } else { "FAILED" }, started.elapsed().as_secs_f32());
        if result.is_err() {
            failed.push(name);
        }
    }
    if !failed.is_empty() {
        println!("failed: {failed:?}");
        std::process::exit(1);
    }
}

// ---- a helper that misbehaves on demand

fn read_frame() -> (u8, Vec<u8>) {
    let mut head = [0; 5];
    if std::io::stdin().read_exact(&mut head).is_err() {
        std::process::exit(0);
    }
    let mut body = vec![0; u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize - 1];
    std::io::stdin().read_exact(&mut body).unwrap();
    (head[4], body)
}

fn say(message: Value) {
    let body = message.to_string();
    let mut out = std::io::stdout().lock();
    out.write_all(&(body.len() as u32 + 1).to_le_bytes()).unwrap();
    out.write_all(&[0]).unwrap();
    out.write_all(body.as_bytes()).unwrap();
    out.flush().unwrap();
}

/// Answers "[from-to]" for the samples it was given. Reports a phrase for every full second.
fn fake_helper(mode: &str, earlier: usize) {
    let fatal = |problem: &str| {
        say(json!({"Fatal": {"problem": problem, "message": "told to fail"}}));
        std::process::exit(1);
    };
    match mode {
        "no-memory" => fatal("Memory"),
        "bad-model" => fatal("Load"),
        "garbage" => {
            println!("Hello, I am a library that prints");
            std::thread::sleep(Duration::from_secs(60));
        }
        "slow-start" => std::thread::sleep(Duration::from_secs(2)),
        _ => {}
    }
    say(json!({"Ready": {"load_ms": 1.0, "runtime": "fake"}}));
    let mut jobs = std::collections::BTreeMap::<u64, (u64, u64)>::new();
    let phrase = |job: u64, from: u64, to: u64| {
        say(json!({"Phrase": {"job": job, "text": format!("[{from}-{to}]"), "end": to, "decode_ms": 1.0}}));
    };
    loop {
        let (kind, body) = read_frame();
        if kind == 1 {
            let id = u64::from_le_bytes(body[..8].try_into().unwrap());
            let Some((from, to)) = jobs.get_mut(&id) else { continue };
            *to += (body.len() as u64 - 8) / 2;
            if *to - *from >= RATE as u64 {
                phrase(id, *from, *to);
                *from = *to;
                if mode == "crash-once" && earlier == 0 {
                    std::process::exit(3);
                }
            }
            continue;
        }
        let message: Value = serde_json::from_slice(&body).unwrap();
        if let Some(begin) = message.get("Begin") {
            let start = begin["start"].as_u64().unwrap();
            jobs.insert(begin["job"].as_u64().unwrap(), (start, start));
        } else if let Some(finish) = message.get("Finish") {
            match mode {
                "crash" => std::process::exit(3),
                "hang" => std::thread::sleep(Duration::from_secs(600)),
                _ => {}
            }
            let id = finish["job"].as_u64().unwrap();
            let (from, to) = jobs.remove(&id).unwrap();
            if to > from {
                phrase(id, from, to);
            }
            say(json!({"Done": {"job": id}}));
        } else if let Some(cancel) = message.get("Cancel") {
            jobs.remove(&cancel["job"].as_u64().unwrap());
        }
    }
}

// ---- tools

struct Rig {
    engine: LocalHandle,
    starts: PathBuf,
    dir: PathBuf,
    states: Arc<Mutex<Vec<LocalModelState>>>,
    real: bool,
}

impl Rig {
    fn fake(mode: &str, change: impl FnOnce(&mut LocalConfig)) -> Rig {
        let dir = scratch();
        let model = dir.join("cohere-nano-2.0-int8");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("complete.json"), "{}").unwrap();
        Rig::new(dir, "--fake-helper", mode, false, change)
    }

    fn real(change: impl FnOnce(&mut LocalConfig)) -> Rig {
        let dir = PathBuf::from(std::env::var_os("KALAM_LOCAL_TEST_DIR").unwrap());
        Rig::new(dir, "--local-engine", "", true, change)
    }

    fn new(dir: PathBuf, kind: &str, mode: &str, real: bool, change: impl FnOnce(&mut LocalConfig)) -> Rig {
        let starts = scratch().with_extension("starts");
        let mut config = LocalConfig::new(&dir, "https://github.com");
        let args = [kind, starts.to_str().unwrap(), mode].map(String::from).to_vec();
        config.helper = Some((std::env::current_exe().unwrap(), args));
        change(&mut config);
        let states = Arc::new(Mutex::new(vec![]));
        let seen = states.clone();
        let engine = LocalHandle::new(config, move |state| seen.lock().unwrap().push(state));
        Rig { engine, starts, dir, states, real }
    }

    fn pids(&self) -> Vec<u32> {
        let text = std::fs::read_to_string(&self.starts).unwrap_or_default();
        text.lines().filter_map(|l| l.parse().ok()).collect()
    }

    fn feed(&self, id: JobId, pcm: &[i16]) {
        pcm.chunks(320).for_each(|frame| self.engine.push(id, frame.into()));
    }

    fn dictate(&self, id: JobId, pcm: &[i16]) -> Result<LocalText, LocalError> {
        self.engine.begin(id, LocalOptions::default(), None);
        self.feed(id, pcm);
        self.engine.finish(id).blocking_recv().unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.engine.shutdown();
        let _ = std::fs::remove_file(&self.starts);
        if !self.real {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn scratch() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("kalam-local-{}-{n}", std::process::id()))
}

fn until(what: &str, limit_secs: u64, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(limit_secs);
    while !check() {
        assert!(Instant::now() < deadline, "waited too long for: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let list = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
        String::from_utf8_lossy(&list.stdout).contains(&format!(" {pid} "))
    } else {
        // A dead child that nobody waited for yet is still listed, as a zombie.
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        !status.is_empty() && !status.contains("State:\tZ")
    }
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    let done = if cfg!(windows) {
        Command::new("taskkill").args(["/F", "/PID", &pid]).output()
    } else {
        Command::new("kill").args(["-9", &pid]).output()
    };
    assert!(done.unwrap().status.success());
}

/// Memory of a process in MB: now, and the most it ever used.
fn memory(pid: u32) -> (u64, u64) {
    if cfg!(windows) {
        let script = format!("$p = Get-Process -Id {pid}; \"$($p.WorkingSet64) $($p.PeakWorkingSet64)\"");
        let out = Command::new("powershell").args(["-NoProfile", "-Command", &script]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut numbers = text.split_whitespace().map(|n| n.parse::<u64>().unwrap() >> 20);
        (numbers.next().unwrap(), numbers.next().unwrap())
    } else {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let field = |name: &str| {
            let line = status.lines().find(|l| l.starts_with(name)).unwrap();
            line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() >> 10
        };
        (field("VmRSS:"), field("VmHWM:"))
    }
}

/// 16-bit mono WAV.
fn wav(path: &Path) -> Vec<i16> {
    let bytes = std::fs::read(path).unwrap();
    let mut at = 12;
    loop {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        if &bytes[at..at + 4] == b"data" {
            return bytes[at + 8..at + 8 + size].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        }
        at += 8 + size + size % 2;
    }
}

// ---- with the fake helper

fn not_installed_is_said_at_once() {
    let rig = Rig::fake("good", |config| config.dir = scratch());
    assert!(!rig.engine.available());
    assert!(matches!(rig.engine.state(), LocalModelState::NotInstalled { download_mb: 522 }));
    assert_eq!(rig.dictate(1, &[0; 640]), Err(LocalError::NotInstalled));
    let clip = rig.engine.transcribe(2, LocalOptions::default(), Arc::new(vec![0; 640]));
    assert_eq!(clip.blocking_recv().unwrap(), Err(LocalError::NotInstalled));
    assert!(rig.pids().is_empty());
}

fn one_dictation() {
    let rig = Rig::fake("good", |_| {});
    assert!(rig.engine.available() && rig.pids().is_empty());
    let partials = Arc::new(Mutex::new(vec![]));
    let seen = partials.clone();
    rig.engine.begin(1, LocalOptions::default(), Some(Box::new(move |text| seen.lock().unwrap().push(text.to_string()))));
    rig.feed(1, &[1; 2 * RATE + 100]);
    let text = rig.engine.finish(1).blocking_recv().unwrap().unwrap();
    assert_eq!(text.text, "[0-16000] [16000-32000] [32000-32100]");
    assert_eq!((text.phrases, text.restarted), (3, false));
    assert!((text.audio_secs - 2.006).abs() < 0.01 && text.wait_ms > 0.0);
    assert_eq!(partials.lock().unwrap()[1], "[0-16000] [16000-32000]");
    let clip = rig.engine.transcribe(2, LocalOptions::default(), Arc::new(vec![1; RATE + 7]));
    assert_eq!(clip.blocking_recv().unwrap().unwrap().text, "[0-16000] [16000-16007]");
    assert_eq!(rig.pids().len(), 1, "one helper serves both");
}

fn audio_waits_for_a_slow_start() {
    let rig = Rig::fake("slow-start", |_| {});
    let started = Instant::now();
    rig.engine.begin(1, LocalOptions::default(), None);
    rig.feed(1, &[1; 5 * RATE]);
    let reply = rig.engine.finish(1);
    assert!(started.elapsed() < Duration::from_millis(200), "nothing here may wait");
    assert_eq!(reply.blocking_recv().unwrap().unwrap().phrases, 5);
}

fn a_crash_costs_nothing() {
    let rig = Rig::fake("crash-once", |_| {});
    rig.engine.begin(1, LocalOptions::default(), None);
    rig.feed(1, &[1; RATE]);
    until("the second helper", 10, || rig.pids().len() == 2);
    rig.feed(1, &[1; RATE / 2]);
    let text = rig.engine.finish(1).blocking_recv().unwrap().unwrap();
    assert_eq!(text.text, "[0-16000] [16000-24000]", "only the unfinished part is sent again");
    assert!(text.restarted && rig.engine.available());
}

fn two_crashes_end_the_attempt() {
    let rig = Rig::fake("crash", |_| {});
    let error = rig.dictate(1, &[1; 320]).unwrap_err();
    assert!(matches!(error, LocalError::Helper(_)), "{error}");
    assert_eq!(rig.pids().len(), 2, "started again once, not more");
    assert!(!rig.engine.available(), "left alone for a while");
    assert!(rig.dictate(2, &[1; 320]).is_err());
    rig.engine.warm();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(rig.pids().len(), 2);
}

fn nonsense_on_the_pipe_is_a_crash() {
    let rig = Rig::fake("garbage", |_| {});
    let started = Instant::now();
    assert!(rig.dictate(1, &[1; 320]).is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    until("both to be gone", 5, || !rig.pids().into_iter().any(alive));
}

fn a_hanging_helper_is_replaced_once() {
    let rig = Rig::fake("hang", |_| {});
    let started = Instant::now();
    assert!(rig.dictate(1, &[1; 320]).is_err());
    assert!((18..30).contains(&started.elapsed().as_secs()), "{:?}", started.elapsed());
    assert_eq!(rig.pids().len(), 2);
    until("both to be gone", 5, || !rig.pids().into_iter().any(alive));
}

fn no_memory_is_said_once() {
    let rig = Rig::fake("no-memory", |_| {});
    assert_eq!(rig.dictate(1, &[1; 320]), Err(LocalError::NoMemory));
    assert_eq!(rig.pids().len(), 1);
    assert!(matches!(rig.engine.state(), LocalModelState::Ready));
}

fn cannot_be_loaded() {
    let rig = Rig::fake("bad-model", |_| {});
    assert!(rig.dictate(1, &[1; 320]).is_err());
    until("the state", 5, || matches!(rig.states.lock().unwrap().last(), Some(LocalModelState::Failed { .. })));
    assert!(!rig.engine.available());
}

fn an_idle_helper_goes_away() {
    let rig = Rig::fake("good", |config| config.idle = Duration::from_millis(700));
    rig.engine.warm();
    until("a helper", 10, || rig.pids().len() == 1);
    // A dictation longer than the idle time keeps it.
    rig.engine.begin(1, LocalOptions::default(), None);
    for _ in 0..12 {
        rig.engine.push(1, vec![1; 320].into());
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(rig.engine.finish(1).blocking_recv().unwrap().is_ok());
    assert!(alive(rig.pids()[0]));
    until("it to go", 5, || !alive(rig.pids()[0]));
    assert!(rig.dictate(2, &[1; 320]).is_ok(), "and it comes back when needed");
    assert_eq!(rig.pids().len(), 2);
}

fn cancel_and_unknown_jobs() {
    let rig = Rig::fake("good", |_| {});
    rig.engine.cancel(99);
    rig.engine.push(99, vec![1; 320].into());
    assert_eq!(rig.engine.finish(99).blocking_recv().unwrap(), Err(LocalError::Cancelled));
    rig.engine.begin(1, LocalOptions::default(), None);
    rig.engine.cancel(1);
    assert_eq!(rig.engine.finish(1).blocking_recv().unwrap(), Err(LocalError::Cancelled));
    assert!(rig.dictate(2, &[1; 320]).is_ok());
    drop(rig.engine.transcribe(3, LocalOptions::default(), Arc::new(vec![1; RATE])));
    assert!(rig.dictate(4, &[1; 320]).is_ok(), "nobody waiting for an answer is fine");
}

fn shutdown_answers_everybody() {
    let rig = Rig::fake("hang", |_| {});
    rig.engine.begin(1, LocalOptions::default(), None);
    let reply = rig.engine.finish(1);
    until("a helper", 10, || rig.pids().len() == 1);
    rig.engine.shutdown();
    assert_eq!(reply.blocking_recv().unwrap(), Err(LocalError::Cancelled));
    until("it to go", 5, || !alive(rig.pids()[0]));
    assert!(rig.engine.finish(2).blocking_recv().is_err(), "the thread is gone");
}

fn remove_deletes_the_model() {
    let rig = Rig::fake("hang", |_| {});
    rig.engine.begin(1, LocalOptions::default(), None);
    let reply = rig.engine.finish(1);
    until("a helper", 10, || rig.pids().len() == 1);
    rig.engine.remove();
    assert_eq!(reply.blocking_recv().unwrap(), Err(LocalError::NotInstalled));
    until("the state", 10, || matches!(rig.engine.state(), LocalModelState::NotInstalled { .. }));
    assert!(!rig.dir.exists() && !alive(rig.pids()[0]));
}

// ---- with the real model

fn gym() -> Vec<i16> {
    wav(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gym.wav"))
}

fn is_gym(text: &str) {
    for word in ["\u{639}\u{627}\u{64a}\u{632}", "\u{627}\u{644}\u{62c}\u{64a}\u{645}", "\u{628}\u{639}\u{62f}"] {
        assert!(text.contains(word), "{text}");
    }
}

fn real_download() {
    let rig = Rig::real(|_| {});
    if rig.engine.available() {
        println!("already installed");
        return;
    }
    let started = Instant::now();
    rig.engine.download();
    until("the download", 1500, || {
        matches!(rig.states.lock().unwrap().last(), Some(LocalModelState::Ready | LocalModelState::Failed { .. }))
    });
    println!("downloaded and installed in {:?}: {:?}", started.elapsed(), rig.engine.state());
    assert!(rig.engine.available());
}

fn real_clip() {
    let rig = Rig::real(|_| {});
    let pcm = gym();
    let cold = rig.dictate(1, &pcm).unwrap();
    is_gym(&cold.text);
    let warm = rig.dictate(2, &pcm).unwrap();
    println!("{}", warm.text);
    println!("{:.1} s of speech; with loading {:.0} ms, warm {:.0} ms", warm.audio_secs, cold.wait_ms, warm.wait_ms);
    println!("helper memory now / peak: {:?} MB", memory(rig.pids()[0]));
    let quiet = rig.dictate(3, &vec![0; 3 * RATE]).unwrap();
    assert_eq!((quiet.text.as_str(), quiet.phrases), ("", 0));
}

fn real_clips() {
    let Some(list) = std::env::var_os("KALAM_LOCAL_TEST_CLIPS") else { return };
    let list: Vec<Value> = serde_json::from_slice(&std::fs::read(list).unwrap()).unwrap();
    let rig = Rig::real(|_| {});
    rig.dictate(0, &gym()).unwrap();
    let (mut same, mut letters, mut wrong, mut audio, mut decode) = (0, 0, 0, 0.0, 0.0);
    for (i, clip) in list.iter().enumerate() {
        let pcm = Arc::new(wav(Path::new(clip["wav"].as_str().unwrap())));
        let text = rig.engine.transcribe(i as u64 + 1, LocalOptions::default(), pcm).blocking_recv().unwrap().unwrap();
        audio += text.audio_secs;
        decode += text.decode_ms / 1000.0;
        // The reference decodes the raw clip; we trim silence and cut at pauses first, so near-ties can fall either way.
        let (got, want) = (plain(&text.text), plain(clip["hyp"].as_str().unwrap()));
        same += usize::from(text.text == clip["hyp"].as_str().unwrap());
        letters += want.len();
        let distance = distance(&got, &want);
        wrong += distance;
        if distance > 0 {
            println!("  got  {}\n  want {}", text.text, clip["hyp"]);
        }
    }
    println!("{same} of {} clips identical to the byte; {wrong} of {letters} letters differ", list.len());
    println!("RTF {:.3} over {audio:.0} s; helper memory now / peak: {:?} MB", decode / audio, memory(rig.pids()[0]));
    assert!(wrong * 100 <= letters * 3);
}

fn plain(text: &str) -> Vec<char> {
    text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let best = (corner + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            corner = std::mem::replace(&mut row[j + 1], best);
        }
    }
    row[b.len()]
}

/// Speaks two sentences in real time from a cold start and measures what is left to wait for at the end.
fn real_time_dictation() {
    let rig = Rig::real(|_| {});
    let pcm = [gym(), vec![0; RATE * 7 / 10], gym(), vec![0; RATE * 7 / 10], gym(), vec![0; RATE / 4]].concat();
    rig.engine.begin(1, LocalOptions::default(), None);
    let started = Instant::now();
    for (i, frame) in pcm.chunks(320).enumerate() {
        std::thread::sleep((started + Duration::from_millis(20 * i as u64)).saturating_duration_since(Instant::now()));
        rig.engine.push(1, frame.into());
    }
    let text = rig.engine.finish(1).blocking_recv().unwrap().unwrap();
    println!("{:.1} s spoken from a cold start, {} phrases, {:.0} ms wait", text.audio_secs, text.phrases, text.wait_ms);
    assert_eq!((text.phrases, text.text.matches("\u{627}\u{644}\u{62c}\u{64a}\u{645}").count()), (3, 3), "{}", text.text);
}

fn real_two_jobs() {
    let rig = Rig::real(|_| {});
    let gap = vec![0; RATE * 7 / 10];
    let long = std::iter::repeat_n([gym(), gap].concat(), 8).flatten().collect::<Vec<_>>();
    rig.dictate(0, &gym()).unwrap();
    let mut retry = rig.engine.transcribe(1, LocalOptions::default(), Arc::new(long));
    std::thread::sleep(Duration::from_millis(50));
    let live = rig.dictate(2, &gym()).unwrap();
    is_gym(&live.text);
    assert!(retry.try_recv().is_err(), "the live one does not queue behind a long retry");
    let retry = retry.blocking_recv().unwrap().unwrap();
    println!("live {:.0} ms while a {:.0} s retry took {:.0} ms", live.wait_ms, retry.audio_secs, retry.wait_ms);
    assert_eq!(retry.phrases, 8);
}

fn real_cancel() {
    let rig = Rig::real(|_| {});
    rig.dictate(0, &gym()).unwrap();
    let long = std::iter::repeat_n(gym(), 4).flatten().collect::<Vec<_>>();
    let reply = rig.engine.transcribe(1, LocalOptions::default(), Arc::new(long));
    std::thread::sleep(Duration::from_millis(300));
    rig.engine.cancel(1);
    assert_eq!(reply.blocking_recv().unwrap(), Err(LocalError::Cancelled));
    let next = rig.dictate(2, &gym()).unwrap();
    is_gym(&next.text);
    println!("next one after a cancel mid-decode: {:.0} ms (alone it decodes in {:.0} ms)", next.wait_ms, next.decode_ms);
    assert!(!next.restarted && rig.pids().len() == 1);
}

fn real_kill() {
    let rig = Rig::real(|_| {});
    rig.dictate(0, &gym()).unwrap();
    let reply = rig.engine.transcribe(1, LocalOptions::default(), Arc::new(gym()));
    std::thread::sleep(Duration::from_millis(150));
    kill(rig.pids()[0]);
    let text = reply.blocking_recv().unwrap().unwrap();
    is_gym(&text.text);
    println!("killed mid-decode, answered by a new helper after {:.0} ms", text.wait_ms);
    assert!(text.restarted && rig.pids().len() == 2);
}

/// The helper must not outlive the app, even in the middle of loading a gigabyte.
fn real_orphan() {
    let starts = scratch().with_extension("starts");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--local-engine", starts.to_str().unwrap()])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let model = PathBuf::from(std::env::var_os("KALAM_LOCAL_TEST_DIR").unwrap()).join("cohere-nano-2.0-int8");
    let load = json!({"Load": {"dir": model}}).to_string();
    let mut input = child.stdin.take().unwrap();
    input.write_all(&[&(load.len() as u32 + 1).to_le_bytes()[..], &[0], load.as_bytes()].concat()).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    drop(input);
    let started = Instant::now();
    child.wait().unwrap();
    println!("gone {:?} after its parent", started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(1));
    let _ = std::fs::remove_file(starts);
}
