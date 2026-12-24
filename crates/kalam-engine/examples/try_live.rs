//! Speaks a recording into the real services, at the speed of speech, and shows everything that comes back.
//!
//!     GEMINI_API_KEY=... cargo run --release -p kalam-engine --example try_live -- clip.wav [smart|exact|rewrite] [engine]
//!
//! `engine` (for example gemini-live) asks only that one; otherwise the usual race is run.
mod common;
use kalam_core::text::{build_prompt, finish_text};
use kalam_core::{Frame, JobKind, Mode, Settings, FRAME_SAMPLES};
use kalam_engine::{Endpoints, Engine, EngineConfig, EngineEvent, JobSpec};
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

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
    let file = args.first().ok_or("usage: try_live <clip.wav|clip.ogg> [smart|exact|rewrite] [engine]")?;
    let mode = match args.get(1).map(String::as_str) {
        None | Some("smart") => Mode::Smart,
        Some("exact") => Mode::Exact,
        Some("rewrite") => Mode::Rewrite,
        Some(other) => return Err(format!("unknown mode {other}")),
    };
    let keys = common::keys();
    if keys.0.is_empty() {
        return Err("set GEMINI_API_KEY first".into());
    }
    let pcm = common::read(Path::new(file))?;
    let kind = JobKind::Dictate(mode);
    let settings = Settings { engine_order: args.get(2).cloned().into_iter().collect(), ..Settings::default() };
    let prompt = build_prompt(kind, &settings, None);
    let config = EngineConfig { settings: settings.clone(), keys, endpoints: Endpoints::default(), local_dir: Default::default() };
    let (sender, events) = channel();
    let engine = Engine::spawn(config, move |event| {
        let _ = sender.send((Instant::now(), event));
    });
    // The app has a socket ready long before the key goes down.
    std::thread::sleep(Duration::from_millis(1_500));
    engine.begin(JobSpec { id: 1, kind, source_text: None, prompt });
    let start = Instant::now();
    for (i, frame) in pcm.chunks(FRAME_SAMPLES).enumerate() {
        std::thread::sleep((start + Duration::from_millis(20) * i as u32).saturating_duration_since(Instant::now()));
        engine.push(1, Frame::from(frame));
    }
    let up = Instant::now();
    engine.finish(1, common::voiced_secs(&pcm));
    let mut failure = None;
    loop {
        let (at, event) = events.recv_timeout(Duration::from_secs(40)).map_err(|e| e.to_string())?;
        let clock = if at < up { format!("{:6.2} s", (at.max(start) - start).as_secs_f32()) } else { format!("+{:4} ms", (at - up).as_millis()) };
        match event {
            EngineEvent::Interim { text, .. } => println!("{clock}  … {text}"),
            EngineEvent::Status { .. } => println!("{clock}  asking a backup"),
            EngineEvent::Attempt { engine, model, end, .. } => match end {
                None => println!("{clock}  -> {engine} ({model})"),
                Some(end) => println!("{clock}  <- {engine} {:?} {}", end.status, end.error.unwrap_or_default()),
            },
            EngineEvent::Final { result, .. } => {
                println!("{clock}  FINAL by {} ({}), {:.0} ms, {:?}", result.route.engine, result.route.model, result.final_ms, result.usage);
                println!("  engine:  {}\n  typed:   {}", result.text, finish_text(&result.text, &settings, kind));
                println!("  literal: {}", result.literal.unwrap_or_default());
                return Ok(());
            }
            EngineEvent::Failed { reason, .. } => failure = Some(format!("{clock}  failed: {reason:?}")),
            // Comes after every dictation and knows what the services really said.
            EngineEvent::Health(rows) => {
                if let Some(mut why) = failure.take() {
                    let errors = rows.iter().filter_map(|r| Some((&r.engine, r.last_error.as_ref()?)));
                    errors.for_each(|(engine, error)| why += &format!("\n  {engine}: {error}"));
                    return Err(why);
                }
            }
            _ => {}
        }
    }
}
