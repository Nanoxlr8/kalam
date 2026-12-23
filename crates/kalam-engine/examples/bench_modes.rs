//! Scores a folder of clips across engines and modes: how fast, and how many English words stay in English letters.
//!
//!     GEMINI_API_KEY=... cargo run --release -p kalam-engine --example bench_modes -- <folder> [engine,engine,...]
//!
//! `clip.wav` (or `.ogg`) may have a `clip.txt` next to it with what was said. English words are then counted against that
//! text; without it only their number is shown. Everything stays on this PC except the clips, which go to the services.
mod common;
use kalam_core::text::{build_prompt, finish_text};
use kalam_core::{Frame, JobKind, Mode, Settings, Transcript, FRAME_SAMPLES};
use kalam_engine::{ids, Endpoints, Engine, EngineConfig, EngineEvent, JobSpec, Keys};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MODES: [(&str, Mode); 3] = [("smart", Mode::Smart), ("exact", Mode::Exact), ("rewrite", Mode::Rewrite)];
/// Between two requests, so the quota per minute of a free account is not the thing that is measured.
const REST: Duration = Duration::from_millis(2_500);

struct Clip {
    name: String,
    pcm: Arc<Vec<i16>>,
    said: Option<String>,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.first().ok_or("usage: bench_modes <folder> [engine,engine,...]")?;
    let keys = common::keys();
    let clips = clips(Path::new(folder))?;
    let all = [ids::GEMINI_LIVE, ids::GEMINI_CLIP, ids::GEMINI_FLASH, ids::ELEVENLABS, ids::GROQ];
    let engines: Vec<String> = match args.get(1) {
        Some(list) => list.split(',').map(String::from).collect(),
        None => all.iter().filter(|e| keys.get(e.split('-').next().unwrap_or(e)).is_some()).map(|e| e.to_string()).collect(),
    };
    if engines.is_empty() || clips.is_empty() {
        return Err("no API key is set, or the folder holds no clips".into());
    }
    let mut table = Vec::new();
    for engine in &engines {
        for (name, mode) in MODES {
            let (mut times, mut kept, mut wanted, mut failed) = (vec![], 0, 0, 0);
            for clip in &clips {
                std::thread::sleep(REST);
                match ask(engine, mode, clip, &keys) {
                    Ok(done) => {
                        let settings = Settings::default();
                        let text = finish_text(&done.text, &settings, JobKind::Dictate(mode));
                        let (have, of) = score(&text, clip.said.as_deref());
                        println!("{engine:<13} {name:<8} {:<20} {:>5.0} ms  {have}/{of}  {text}", clip.name, done.final_ms);
                        times.push(done.final_ms);
                        kept += have;
                        wanted += of;
                    }
                    Err(why) => {
                        println!("{engine:<13} {name:<8} {:<20} {why}", clip.name);
                        failed += 1;
                    }
                }
            }
            times.sort_by(f32::total_cmp);
            let at = |p: f32| times.get(((times.len().max(1) - 1) as f32 * p).round() as usize).copied().unwrap_or(f32::NAN);
            let share = 100.0 * kept as f32 / (wanted.max(1)) as f32;
            table.push(format!("{engine:<13} {name:<8} {:>6.0} {:>6.0} {share:>7.0} % {failed:>7}", at(0.5), at(0.95)));
        }
    }
    println!("\nengine        mode     p50 ms p95 ms  English  failed");
    table.iter().for_each(|row| println!("{row}"));
    Ok(())
}

fn clips(folder: &Path) -> Result<Vec<Clip>, String> {
    let entries = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let is_sound = |p: &PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("ogg"));
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(is_sound).collect();
    paths.sort();
    let load = |path: PathBuf| {
        Ok(Clip {
            name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            pcm: Arc::new(common::read(&path)?),
            said: std::fs::read_to_string(path.with_extension("txt")).ok(),
        })
    };
    paths.into_iter().map(load).collect()
}

/// One clip, one engine, nobody else. The live engine hears it at the speed of speech, as in the app.
fn ask(engine: &str, mode: Mode, clip: &Clip, keys: &Keys) -> Result<Transcript, String> {
    let settings = Settings { engine_order: vec![engine.to_string()], ..Settings::default() };
    let kind = JobKind::Dictate(mode);
    let prompt = build_prompt(kind, &settings, None);
    let config = EngineConfig { settings, keys: keys.clone(), endpoints: Endpoints::default(), local_dir: PathBuf::new() };
    let (sender, events) = channel();
    let running = Engine::spawn(config, move |event| {
        let _ = sender.send(event);
    });
    let (spec, voiced) = (JobSpec { id: 1, kind, source_text: None, prompt }, common::voiced_secs(&clip.pcm));
    if engine == ids::GEMINI_LIVE {
        std::thread::sleep(Duration::from_millis(1_000));
        running.begin(spec);
        let start = Instant::now();
        for (i, frame) in clip.pcm.chunks(FRAME_SAMPLES).enumerate() {
            std::thread::sleep((start + Duration::from_millis(20) * i as u32).saturating_duration_since(Instant::now()));
            running.push(1, Frame::from(frame));
        }
        running.finish(1, voiced);
    } else {
        running.transcribe_clip(spec, clip.pcm.clone(), voiced);
    }
    loop {
        match events.recv_timeout(Duration::from_secs(40)).map_err(|e| e.to_string())? {
            EngineEvent::Final { result, .. } => return Ok(result),
            EngineEvent::Failed { reason, .. } => return Err(format!("failed: {reason:?}")),
            _ => {}
        }
    }
}

/// English words found, and how many there should be.
fn score(text: &str, said: Option<&str>) -> (usize, usize) {
    let words = |t: &str| -> HashMap<String, usize> {
        let mut count = HashMap::new();
        let latin = t.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.chars().any(|c| c.is_ascii_alphabetic()));
        latin.for_each(|w| *count.entry(w.to_lowercase()).or_default() += 1);
        count
    };
    let have = words(text);
    match said.map(words) {
        Some(wanted) => {
            let kept = wanted.iter().map(|(word, n)| have.get(word).copied().unwrap_or(0).min(*n)).sum();
            (kept, wanted.values().sum())
        }
        None => (have.values().sum(), have.values().sum()),
    }
}
