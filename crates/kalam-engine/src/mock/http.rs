//! The services that take a whole recording: just enough HTTP/1.1 for them.
use super::{Seen, Shared, KEY};
use base64::Engine as _;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::sleep;

/// How a model answers.
#[derive(Clone, Debug)]
pub struct ClipPlan {
    pub latency_ms: u64,
    pub status: u16,
    /// The body of a refusal.
    pub error: String,
    pub retry_after: Option<u64>,
    /// The answer, split the way Google splits mixed languages. Empty = what is being said.
    pub parts: Vec<String>,
    /// None = the answer breaks off without one.
    pub finish: Option<String>,
    /// Accepts the request and never answers.
    pub stall: bool,
    /// Sends the headers at once and then this much between small pieces of the body.
    pub drip_ms: Option<u64>,
    /// Refuses every way of switching the thinking off but the last.
    pub hates_thinking_config: bool,
}

impl Default for ClipPlan {
    fn default() -> Self {
        ClipPlan {
            latency_ms: 80,
            status: 200,
            error: String::new(),
            retry_after: None,
            parts: vec![],
            finish: Some("STOP".into()),
            stall: false,
            drip_ms: None,
            hates_thinking_config: false,
        }
    }
}

impl ClipPlan {
    pub fn says(text: &str) -> ClipPlan {
        ClipPlan { parts: vec![text.into()], ..ClipPlan::default() }
    }

    pub fn stalls() -> ClipPlan {
        ClipPlan { stall: true, ..ClipPlan::default() }
    }

    pub fn fails(status: u16, error: &str) -> ClipPlan {
        ClipPlan { status, error: error.into(), latency_ms: 5, ..ClipPlan::default() }
    }

    /// A refusal exactly as Google words it.
    pub fn over_quota(per_day: bool, retry_secs: u64) -> ClipPlan {
        let (what, value) = if per_day { ("PerDay", "300") } else { ("PerMinute", "30") };
        let error = json!({ "error": {
            "code": 429,
            "message": "You exceeded your current quota, please check your plan and billing details.\nFor more information, see the docs.",
            "status": "RESOURCE_EXHAUSTED",
            "details": [
                { "@type": "type.googleapis.com/google.rpc.QuotaFailure", "violations": [{
                    "quotaMetric": "generativelanguage.googleapis.com/generate_content_free_tier_requests",
                    "quotaId": format!("GenerateRequests{what}PerProjectPerModel-FreeTier"),
                    "quotaValue": value,
                }] },
                { "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": format!("{retry_secs}s") },
            ],
        }});
        ClipPlan::fails(429, &error.to_string())
    }
}

struct Asked {
    method: String,
    path: String,
    key: String,
    content_type: String,
    body: Vec<u8>,
}

pub(super) async fn serve(mut stream: TcpStream, shared: Arc<Shared>) {
    if shared.black_hole.load(Ordering::SeqCst) {
        return super::live::hang(stream).await;
    }
    let mut buffer = Vec::new();
    while let Some(asked) = read(&mut stream, &mut buffer).await {
        if shared.black_hole.load(Ordering::SeqCst) {
            return super::live::hang(stream).await;
        }
        if answer(&mut stream, &shared, asked).await.is_none() {
            return;
        }
    }
}

/// One request. None when the client hung up.
async fn read(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Option<Asked> {
    let head_end = loop {
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if stream.read_buf(buffer).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
    let header = |name: &str| {
        head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
    };
    let length: usize = header("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    while buffer.len() < head_end + length {
        if stream.read_buf(buffer).await.ok()? == 0 {
            return None;
        }
    }
    let body = buffer[head_end..head_end + length].to_vec();
    buffer.drain(..head_end + length);
    let mut first = head.lines().next()?.split(' ');
    let key = header("x-goog-api-key").or(header("xi-api-key")).or(header("authorization")).unwrap_or_default();
    Some(Asked {
        method: first.next()?.to_string(),
        path: first.next()?.to_string(),
        key: key.trim_start_matches("Bearer ").to_string(),
        content_type: header("content-type").unwrap_or_default(),
        body,
    })
}

async fn answer(stream: &mut TcpStream, shared: &Arc<Shared>, asked: Asked) -> Option<()> {
    let google = asked.path.starts_with("/v1beta/");
    if asked.key != KEY {
        let (status, body) = if google {
            (400, r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"API_KEY_INVALID"}]}}"#)
        } else if asked.path.starts_with("/openai") {
            (401, r#"{"error":{"message":"Invalid API Key","type":"invalid_request_error","code":"invalid_api_key"}}"#)
        } else {
            (401, r#"{"detail":{"status":"invalid_api_key","message":"Invalid API key"}}"#)
        };
        return write(stream, status, None, body.as_bytes()).await;
    }
    if asked.method == "GET" {
        shared.lookups.fetch_add(1, Ordering::SeqCst);
        return write(stream, 200, None, br#"{"displayName":"Mock"}"#).await;
    }
    let (body, audio_secs) = match describe(&asked) {
        Ok(described) => described,
        Err(problem) => {
            shared.violation(problem.clone());
            return write(stream, 400, None, json!({ "error": { "code": 400, "message": problem } }).to_string().as_bytes()).await;
        }
    };
    let model = match asked.path.strip_prefix("/v1beta/models/") {
        Some(rest) => rest.split(':').next().unwrap_or("").to_string(),
        None => body["model_id"].as_str().or(body["model"].as_str()).unwrap_or("").to_string(),
    };
    let thinking = !body["generationConfig"]["thinkingConfig"].is_null();
    shared.script().seen.push(Seen { at: Instant::now(), model: model.clone(), body, audio_secs });
    let plan = shared.clip_plan(&model);
    let patience = if plan.stall { Duration::from_secs(3600) } else { Duration::from_millis(plan.latency_ms) };
    let mut byte = [0u8; 1];
    tokio::select! {
        _ = sleep(patience) => {}
        // Nothing more is expected from this client, so readable means gone.
        _ = stream.peek(&mut byte) => {
            shared.abandoned.fetch_add(1, Ordering::SeqCst);
            return None;
        }
    }
    if plan.hates_thinking_config && thinking {
        let body = br#"{"error":{"code":400,"message":"Thinking level is not supported for this model."}}"#;
        return write(stream, 400, None, body).await;
    }
    if plan.status != 200 {
        return write(stream, plan.status, plan.retry_after, plan.error.as_bytes()).await;
    }
    let body = if asked.path.contains(":streamGenerateContent") {
        streamed(&plan)
    } else if google {
        let parts: Vec<Value> = plan.parts.iter().map(|t| json!({ "audioTranscription": { "text": t } })).collect();
        let mut candidate = json!({ "content": { "role": "model", "parts": parts } });
        if let Some(reason) = &plan.finish {
            candidate["finishReason"] = json!(reason);
        }
        json!({ "candidates": [candidate], "usageMetadata": usage() }).to_string()
    } else if asked.path.ends_with("/chat/completions") {
        json!({ "choices": [{ "message": { "content": plan.parts.concat() }, "finish_reason": plan.finish.as_deref().unwrap_or("").to_lowercase() }] }).to_string()
    } else {
        json!({ "text": plan.parts.join(" "), "language_code": "ar" }).to_string()
    };
    match plan.drip_ms {
        None => write(stream, 200, None, body.as_bytes()).await,
        Some(pause) => {
            head(stream, 200, None, body.len()).await?;
            for piece in body.as_bytes().chunks(16) {
                sleep(Duration::from_millis(pause)).await;
                if stream.write_all(piece).await.is_err() {
                    shared.abandoned.fetch_add(1, Ordering::SeqCst);
                    return None;
                }
            }
            Some(())
        }
    }
}

fn usage() -> Value {
    json!({ "promptTokenCount": 110, "candidatesTokenCount": 9, "promptTokensDetails": [
        { "modality": "AUDIO", "tokenCount": 100 }, { "modality": "TEXT", "tokenCount": 10 }] })
}

/// Server-sent events, a few letters each, with the line separators of Unicode left as they are.
fn streamed(plan: &ClipPlan) -> String {
    let letters: Vec<char> = plan.parts.concat().chars().collect();
    let mut events: Vec<Value> = letters
        .chunks(12)
        .map(|c| json!({ "candidates": [{ "content": { "parts": [{ "text": c.iter().collect::<String>() }] } }] }))
        .collect();
    if let Some(reason) = &plan.finish {
        events.push(json!({ "candidates": [{ "content": { "parts": [] }, "finishReason": reason }], "usageMetadata": usage() }));
    }
    events.iter().map(|e| format!("data: {e}\r\n\r\n")).collect()
}

async fn head(stream: &mut TcpStream, status: u16, retry_after: Option<u64>, length: usize) -> Option<()> {
    let retry = retry_after.map(|s| format!("retry-after: {s}\r\n")).unwrap_or_default();
    let head = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{retry}content-length: {length}\r\n\r\n");
    stream.write_all(head.as_bytes()).await.ok()
}

async fn write(stream: &mut TcpStream, status: u16, retry_after: Option<u64>, body: &[u8]) -> Option<()> {
    head(stream, status, retry_after, body.len()).await?;
    stream.write_all(body).await.ok()
}

/// The request without its sound, and how long the sound is. Checks what the real service would check.
fn describe(asked: &Asked) -> Result<(Value, f32), String> {
    if let Some(boundary) = asked.content_type.split("boundary=").nth(1) {
        return Ok(form(&asked.body, boundary));
    }
    let mut body: Value = serde_json::from_slice(&asked.body).map_err(|e| format!("not JSON: {e}"))?;
    let mut secs = 0.0;
    if let Some(parts) = body.pointer_mut("/contents/0/parts").and_then(Value::as_array_mut) {
        for part in parts {
            let Some(data) = part["inlineData"]["data"].as_str() else { continue };
            let ogg = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
            if part["inlineData"]["mimeType"] != "audio/ogg" || !kalam_core::data::opus::is_complete(&ogg) {
                return Err("not a complete Ogg file".into());
            }
            secs = kalam_core::data::opus::duration(&ogg).map_err(|e| e.to_string())?;
            part["inlineData"]["data"] = json!("(sound)");
        }
    }
    Ok((body, secs))
}

/// `multipart/form-data`: the text fields, and the length of the file.
fn form(body: &[u8], boundary: &str) -> (Value, f32) {
    let (mut fields, mut secs) = (json!({}), 0.0);
    let mark = format!("--{}", boundary.trim_matches('"')).into_bytes();
    let starts: Vec<usize> = body.windows(mark.len()).enumerate().filter(|(_, w)| *w == mark).map(|(i, _)| i).collect();
    for pair in starts.windows(2) {
        let part = &body[pair[0] + mark.len() + 2..pair[1]];
        let Some(at) = part.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&part[..at]);
        let content = &part[at + 4..part.len().saturating_sub(2)];
        let name = head.split("name=\"").nth(1).and_then(|n| n.split('"').next()).unwrap_or("").to_string();
        if name == "file" {
            secs = kalam_core::data::opus::duration(content).unwrap_or(content.len() as f32 / 32_000.0);
        } else {
            fields[name] = json!(String::from_utf8_lossy(content));
        }
    }
    (fields, secs)
}
