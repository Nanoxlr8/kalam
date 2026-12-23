//! Whisper on Groq, for emergencies: fast, but weak when two languages are mixed.
//!
//! With `"groq_cleanup": true` in the settings file a small language model tidies the words up afterwards
//! (`"groq_cleanup_model"` picks another one). If that fails or takes too long, the words are used as they are.
use super::{secret, send, unreadable, Reply, Request};
use crate::errors::EngineError;
use crate::ids;
use kalam_core::{JobKind, Mode, Usage};
use reqwest::multipart::{Form, Part};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;

const CLEANUP_MODEL: &str = "openai/gpt-oss-20b";
const CLEANUP_LIMIT: Duration = Duration::from_millis(1_200);

#[derive(serde::Deserialize)]
struct Answer {
    text: String,
}

pub(super) async fn ask(model: &str, request: Request) -> Result<Reply, EngineError> {
    let ogg = request.ogg().await?;
    // No prompt: with instructions in it Whisper has been seen to translate the Arabic.
    let form = Form::new()
        .text("model", model.to_string())
        .text("temperature", "0")
        .text("response_format", "json")
        .part("file", Part::bytes(ogg.to_vec()).file_name("speech.ogg"));
    let url = format!("{}/openai/v1/audio/transcriptions", request.config.endpoints.groq_https);
    let post = request.http.post(url).header("authorization", bearer(&request)?).multipart(form);
    let body = send(post).await?.bytes().await.map_err(crate::net::from_reqwest)?;
    let answer: Answer = serde_json::from_slice(&body).map_err(unreadable)?;
    let mut reply = Reply::new(answer.text.trim().to_string(), Usage::default());
    if let Some(cleanup_model) = cleanup_model(&request).filter(|_| !reply.text.is_empty()) {
        if let Ok(Ok(clean)) = timeout(CLEANUP_LIMIT, clean(&request, &cleanup_model, &reply.text)).await {
            reply.polished = request.kind == JobKind::Dictate(Mode::Rewrite);
            reply.text = clean;
        }
    }
    Ok(reply)
}

fn bearer(request: &Request) -> Result<reqwest::header::HeaderValue, EngineError> {
    secret(&format!("Bearer {}", request.key(ids::GROQ)))
}

fn cleanup_model(request: &Request) -> Option<String> {
    let extra = &request.config.settings.extra;
    let wanted = extra.get("groq_cleanup").and_then(|v| v.as_bool()) == Some(true);
    let useful = matches!(request.kind, JobKind::Dictate(Mode::Smart | Mode::Rewrite)) && !request.prompt.is_empty();
    let model = extra.get("groq_cleanup_model").and_then(|v| v.as_str()).filter(|m| !m.is_empty());
    (wanted && useful).then(|| model.unwrap_or(CLEANUP_MODEL).to_string())
}

async fn clean(request: &Request, model: &str, words: &str) -> Result<String, EngineError> {
    let ask = format!("Instead of the audio you get what was said in it, word for word:\n<audio>\n{words}\n</audio>");
    let body = json!({
        "model": model,
        "temperature": 0,
        "reasoning_effort": "low",
        "messages": [{ "role": "system", "content": &*request.prompt }, { "role": "user", "content": ask }],
    });
    let url = format!("{}/openai/v1/chat/completions", request.config.endpoints.groq_https);
    let post = request.http.post(url).header("authorization", bearer(request)?).json(&body);
    let answer: serde_json::Value = send(post).await?.json().await.map_err(unreadable)?;
    let choice = &answer["choices"][0];
    let text = choice["message"]["content"].as_str().map(str::trim).unwrap_or("");
    if text.is_empty() || choice["finish_reason"].as_str() != Some("stop") {
        return Err(EngineError::Cut("no complete answer".into()));
    }
    Ok(text.to_string())
}
