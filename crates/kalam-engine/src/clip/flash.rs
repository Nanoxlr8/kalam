//! Google's small general models with our own prompt: the backup with the best control over wording, and the pass over
//! the text for Rewrite and voice edits.
use super::sse::Lines;
use super::{secret, send, unreadable, Collected, Generated, Input, Reply, Request};
use crate::context::Context;
use crate::errors::EngineError;
use crate::ids;
use crate::net::from_reqwest;
use base64::Engine as _;
use kalam_core::{JobKind, Mode};
use serde_json::{json, Value};
use std::rc::Rc;

/// Thinking only costs time here. Model generations disagree about how to say so; the first way that is accepted is kept.
const NO_THINKING: [Option<(&str, &str)>; 3] = [Some(("thinkingLevel", "minimal")), Some(("thinkingBudget", "0")), None];

pub(super) async fn ask(cx: &Rc<Context>, model: &str, request: Request) -> Result<Reply, EngineError> {
    let parts = parts(&request).await?;
    let url = format!("{}/v1beta/models/{model}:streamGenerateContent?alt=sse", request.config.endpoints.gemini_https);
    let mut response = loop {
        let way = cx.thinking.get().min(NO_THINKING.len() - 1);
        let mut settings = json!({ "maxOutputTokens": 8192 });
        if let Some((name, value)) = NO_THINKING[way] {
            let value = value.parse::<u32>().map_or_else(|_| json!(value), |n| json!(n));
            settings["thinkingConfig"] = json!({ name: value });
        }
        let mut body = json!({ "contents": [{ "role": "user", "parts": parts }], "generationConfig": settings });
        if !request.prompt.is_empty() {
            body["systemInstruction"] = json!({ "parts": [{ "text": &*request.prompt }] });
        }
        let post = request.http.post(&url).header("x-goog-api-key", secret(request.key(ids::GEMINI_FLASH))?).json(&body);
        match send(post).await {
            Err(EngineError::Refused(why)) if why.to_lowercase().contains("think") && way + 1 < NO_THINKING.len() => {
                cx.thinking.set(way + 1);
            }
            other => break other?,
        }
    };
    let (mut lines, mut answer) = (Lines::default(), Collected::default());
    let add = |answer: &mut Collected, data: Vec<u8>| -> Result<(), EngineError> {
        if answer.add(serde_json::from_slice::<Generated>(&data).map_err(unreadable)?)? {
            (request.progress)(&answer.text);
        }
        Ok(())
    };
    while let Some(bytes) = response.chunk().await.map_err(from_reqwest)? {
        for data in lines.push(&bytes) {
            add(&mut answer, data)?;
        }
    }
    if let Some(data) = lines.finish() {
        add(&mut answer, data)?;
    }
    let mut reply = answer.finish()?;
    reply.polished = matches!(request.kind, JobKind::Dictate(Mode::Rewrite) | JobKind::EditSelection);
    Ok(reply)
}

async fn parts(request: &Request) -> Result<Vec<Value>, EngineError> {
    let mut parts = Vec::new();
    if let Some(selected) = request.source_text.as_deref().filter(|_| request.kind == JobKind::EditSelection) {
        parts.push(json!({ "text": format!("The selected text:\n<selected>\n{selected}\n</selected>") }));
    }
    parts.push(match &request.input {
        Input::Sound(_) => {
            let sound = base64::engine::general_purpose::STANDARD.encode(&**request.ogg().await?);
            json!({ "inlineData": { "mimeType": "audio/ogg", "data": sound } })
        }
        Input::Words(words) => {
            json!({ "text": format!("Instead of the audio you get what was said in it, word for word:\n<audio>\n{words}\n</audio>") })
        }
    });
    Ok(parts)
}
