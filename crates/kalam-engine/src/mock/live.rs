//! `BidiGenerateContent` for the transcription models.
use super::{Count, Seen, Shared, KEY};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::time::sleep;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// What happens to the setup.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Greeting {
    #[default]
    Accept,
    /// Never answered.
    Silent,
    Close(u16, String),
    /// This model does not exist any more; all others do.
    Retired(String),
    /// Refused while it names languages or words.
    RefuseHints,
}

/// What happens after the end signal. The first four are all normal.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum End {
    /// Final, then `generationComplete`. `turnComplete` never comes, as with the real model.
    #[default]
    Generation,
    /// Final and `turnComplete` in one message.
    Turn,
    /// Final, and nothing after it.
    NoMark,
    /// Everything was final before the end signal; only the end mark comes.
    AlreadyFinal,
    /// The end mark of an earlier part comes first.
    EarlierMark,
    /// The final of an earlier part comes first.
    EarlierFinal,
    /// Nothing, for ever.
    Stall,
    Close(u16, String),
    /// The connection dies without a close frame.
    Drop,
}

/// How one live turn goes.
#[derive(Clone, Debug)]
pub struct LivePlan {
    pub greeting: Greeting,
    pub setup_ms: u64,
    /// End signal to final.
    pub final_ms: u64,
    pub end: End,
    /// The words as spoken, for the live guesses. Empty = what is being said.
    pub literal: String,
    /// The final. None = the same words.
    pub text: Option<String>,
    /// Break off after this much sound: close code, or 1006 for no close frame at all.
    pub break_after: Option<(Duration, u16, String)>,
    pub go_away_after: Option<Duration>,
    /// No live guesses.
    pub mute: bool,
}

impl Default for LivePlan {
    fn default() -> Self {
        LivePlan {
            greeting: Greeting::Accept,
            setup_ms: 20,
            final_ms: 60,
            end: End::Generation,
            literal: String::new(),
            text: None,
            break_after: None,
            go_away_after: None,
            mute: false,
        }
    }
}

/// The real server ends a turn here and ignores the rest.
const TURN_LIMIT: Duration = Duration::from_secs(220);
/// Faster than this and the session is closed. Real clients got away with 4 times real speed.
const MAX_SPEED: f64 = 4.4;
const HEAD_START: f64 = 1.0;

struct Session {
    ws: WebSocketStream<TcpStream>,
    shared: Arc<Shared>,
}

enum Gone {
    Closed,
}

type Step<T = ()> = Result<T, Gone>;

pub(super) async fn serve(stream: TcpStream, shared: Arc<Shared>) {
    let mut key = String::new();
    // The signature is fixed by the WebSocket library.
    #[allow(clippy::result_large_err)]
    let look = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        key = request.headers().get("x-goog-api-key").and_then(|k| k.to_str().ok()).unwrap_or("").to_string();
        Ok(response)
    };
    if shared.black_hole.load(Ordering::SeqCst) {
        return hang(stream).await;
    }
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, look).await else { return };
    let counter = shared.clone();
    let _count = Count::up(&counter.live_sockets);
    shared.dialled.fetch_add(1, Ordering::SeqCst);
    let _ = Session { ws, shared }.run(&key).await;
}

/// Holds the connection open without a word until the client gives up.
pub(super) async fn hang(stream: TcpStream) {
    let mut sink = [0u8; 4096];
    while stream.readable().await.is_ok() {
        match stream.try_read(&mut sink) {
            Ok(0) => return,
            Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => return,
            _ => {}
        }
    }
}

impl Session {
    /// JSON in a binary frame, as Google does it.
    async fn send(&mut self, message: Value) -> Step {
        self.ws.send(Message::binary(message.to_string().into_bytes())).await.map_err(|_| Gone::Closed)
    }

    async fn content(&mut self, content: Value) -> Step {
        self.send(json!({ "serverContent": content })).await
    }

    async fn close<T>(&mut self, code: u16, reason: &str) -> Step<T> {
        if code != 1006 {
            let _ = self.ws.close(Some(CloseFrame { code: code.into(), reason: reason.into() })).await;
        }
        Err(Gone::Closed)
    }

    async fn receive(&mut self) -> Step<Value> {
        loop {
            let bytes = match self.ws.next().await {
                Some(Ok(Message::Text(text))) => text.as_bytes().to_vec(),
                Some(Ok(Message::Binary(bytes))) => bytes.to_vec(),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => return Err(Gone::Closed),
            };
            match serde_json::from_slice(&bytes) {
                Ok(value) => return Ok(value),
                Err(_) => return self.close(1007, "Request contains an invalid argument.").await,
            }
        }
    }

    async fn run(mut self, key: &str) -> Step {
        let first = self.receive().await?;
        if self.shared.black_hole.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let plan = self.shared.live_plan();
        if let Some(problem) = schema_problem(&first) {
            self.shared.violation(problem.clone());
            return self.close(1007, &problem).await;
        }
        if key != KEY {
            return self.close(1007, "API key not valid. Please pass a valid API key.").await;
        }
        let config = first["setup"]["inputAudioTranscription"].clone();
        let hints = config.get("languageCodes").is_some() || config.get("customVocabulary").is_some();
        match &plan.greeting {
            Greeting::Accept => {}
            Greeting::Silent => loop {
                self.receive().await?;
            },
            Greeting::Close(code, reason) => return self.close(*code, reason).await,
            Greeting::RefuseHints if hints => {
                return self.close(1007, "Unsupported language code 'ar-EG' for this model.").await;
            }
            Greeting::Retired(gone) if first["setup"]["model"] == format!("models/{gone}") => {
                return self.close(1008, &format!("models/{gone} is not found for API version v1beta")).await;
            }
            Greeting::Retired(_) | Greeting::RefuseHints => {}
        }
        // Real sessions were cancelled when sound came before this.
        tokio::select! {
            _ = sleep(Duration::from_millis(plan.setup_ms)) => {}
            early = self.receive() => {
                early?;
                self.shared.violation("sound before setupComplete");
                return self.close(1007, "Request contains an invalid argument.").await;
            }
        }
        self.send(json!({ "setupComplete": {} })).await?;
        let model = first["setup"]["model"].as_str().unwrap_or("").trim_start_matches("models/").to_string();
        let index = {
            let mut script = self.shared.script();
            script.seen.push(Seen { at: Instant::now(), model, body: first["setup"].clone(), audio_secs: 0.0 });
            script.seen.len() - 1
        };
        let smart = config["mode"] == "SMART";
        let mut session_text = String::new();
        loop {
            self.turn(&plan, smart, index, &mut session_text).await?;
            // A second turn on this socket would get the first one's text again.
        }
    }

    async fn turn(&mut self, plan: &LivePlan, smart: bool, index: usize, session_text: &mut String) -> Step {
        let start = self.receive().await?;
        if start["realtimeInput"].get("activityStart").is_none() {
            self.shared.violation(format!("expected activityStart, got {}", brief(&start)));
            return self.close(1007, "Explicit activity control is enabled: activityStart expected.").await;
        }
        if !session_text.is_empty() {
            self.shared.violation("a second turn on the same socket");
        }
        let words: Vec<&str> = plan.literal.split_whitespace().collect();
        let halves = words.split_at(words.len() / 2);
        let (first_half, second_half) = (halves.0.join(" "), halves.1.join(" "));
        let split = matches!(plan.end, End::EarlierMark);
        let started = Instant::now();
        let (mut samples, mut told, mut away) = (0usize, 0, false);
        loop {
            let message = self.receive().await?;
            let input = &message["realtimeInput"];
            if input.get("activityEnd").is_some() {
                break;
            }
            let Some(data) = input["audio"]["data"].as_str() else {
                self.shared.violation(format!("expected sound, got {}", brief(&message)));
                return self.close(1007, "Request contains an invalid argument.").await;
            };
            if input["audio"]["mimeType"] != "audio/pcm;rate=16000" {
                self.shared.violation("wrong mime type");
            }
            samples += data.len() * 3 / 4 / 2;
            let sound = crate::audio::length(samples);
            if sound > TURN_LIMIT {
                self.shared.violation("a turn longer than 220 s");
                continue;
            }
            if sound.as_secs_f64() > started.elapsed().as_secs_f64() * MAX_SPEED + HEAD_START {
                self.shared.violation("sound came too fast");
                return self.close(1011, "Resource has been exhausted (e.g. check quota).").await;
            }
            self.shared.script().seen[index].audio_secs = sound.as_secs_f32();
            if let Some((after, code, reason)) = &plan.break_after {
                if sound >= *after {
                    return self.close(*code, reason).await;
                }
            }
            if !away && plan.go_away_after.is_some_and(|after| sound >= after) {
                away = true;
                self.send(json!({ "goAway": { "timeLeft": "10s" } })).await?;
            }
            // A new word every 200 ms.
            let heard = (samples / 3_200).min(words.len());
            if heard > told && !plan.mute {
                told = heard;
                let guess = if split && heard > halves.0.len() { words[halves.0.len()..heard].join(" ") } else { words[..heard].join(" ") };
                if split && heard == halves.0.len() + 1 {
                    self.content(json!({ "inputTranscription": { "text": first_half } })).await?;
                }
                self.content(json!({ "interimInputTranscription": { "text": guess } })).await?;
            }
        }
        if samples == 0 {
            self.shared.violation("an empty turn");
            return self.close(1007, "No audio present in the turn.").await;
        }
        let text = plan.text.clone().unwrap_or_else(|| plan.literal.clone());
        // Every guess is out before the final, also for speech shorter than its words.
        if !plan.mute && told < words.len() && !matches!(plan.end, End::AlreadyFinal) {
            let guess = if split { second_half.clone() } else { plan.literal.clone() };
            if split && told <= halves.0.len() {
                self.content(json!({ "inputTranscription": { "text": first_half } })).await?;
            }
            self.content(json!({ "interimInputTranscription": { "text": guess } })).await?;
        }
        if plan.end == End::AlreadyFinal {
            self.content(json!({ "inputTranscription": { "text": text } })).await?;
            sleep(Duration::from_millis(5)).await;
            *session_text = text;
            return self.send(json!({ "voiceActivity": { "type": "ACTIVITY_END", "audioOffset": "3.2s" } })).await;
        }
        self.send(json!({ "voiceActivity": { "type": "ACTIVITY_END", "audioOffset": "3.2s" } })).await?;
        match &plan.end {
            End::Stall => loop {
                self.receive().await?;
            },
            End::Close(code, reason) => return self.close(*code, reason).await,
            End::Drop => return Err(Gone::Closed),
            End::EarlierMark => self.content(json!({ "generationComplete": true })).await?,
            End::EarlierFinal => {
                let first: String = words[..words.len().min(2)].join(" ");
                self.content(json!({ "inputTranscription": { "text": first }, "generationComplete": true })).await?;
            }
            _ => {}
        }
        sleep(Duration::from_millis(plan.final_ms)).await;
        let text = if smart {
            let mut whole = std::mem::take(session_text);
            crate::clip::join(&mut whole, &text);
            session_text.clone_from(&whole);
            whole
        } else if split {
            second_half
        } else {
            text
        };
        let mut content = json!({ "inputTranscription": { "text": text, "languageCode": "ar-EG" } });
        if text.is_empty() {
            content = json!({ "inputTranscription": {} });
        }
        if plan.end == End::Turn {
            content["turnComplete"] = json!(true);
        }
        let tokens = (samples / 640) as u64;
        self.send(json!({ "usageMetadata": { "promptTokenCount": tokens, "responseTokenCount": 9, "totalTokenCount": tokens + 9 } })).await?;
        self.content(content).await?;
        if !matches!(plan.end, End::Turn | End::NoMark) {
            self.content(json!({ "generationComplete": true })).await?;
        }
        Ok(())
    }
}

fn brief(message: &Value) -> String {
    message.to_string().chars().take(120).collect()
}

/// The fields the real server knows, for as much as this client may ever send.
fn schema_problem(first: &Value) -> Option<String> {
    let unknown = |object: &Value, at: &str, known: &[&str]| {
        let keys = object.as_object()?.keys();
        let odd = keys.into_iter().find(|k| !known.contains(&k.as_str()))?;
        Some(format!("Invalid JSON payload received. Unknown name \"{odd}\" at '{at}': Cannot find field."))
    };
    let setup = &first["setup"];
    if !setup.is_object() {
        return Some("setup must be the first message".into());
    }
    let config = &setup["inputAudioTranscription"];
    let known = ["mode", "languageCodes", "customVocabulary", "sourceText"];
    unknown(first, "", &["setup"])
        .or_else(|| unknown(setup, "setup", &["model", "generationConfig", "inputAudioTranscription", "realtimeInputConfig"]))
        .or_else(|| unknown(config, "setup.input_audio_transcription", &known))
        .or_else(|| (!["SMART", "VERBATIM"].contains(&config["mode"].as_str()?)).then(|| "Invalid value at 'mode'".into()))
        .or_else(|| (config["mode"] != "SMART" && config.get("sourceText").is_some()).then(|| "source_text needs SMART".into()))
        .or_else(|| (setup["realtimeInputConfig"]["automaticActivityDetection"]["disabled"] != true).then(|| "manual turns expected".into()))
}
