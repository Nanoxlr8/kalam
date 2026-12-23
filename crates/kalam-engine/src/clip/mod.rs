//! Engines that get the finished recording (or a text to work on) in one request.
mod elevenlabs;
pub(crate) mod flash;
mod gemini;
mod groq;
mod sse;

use crate::audio::Clip;
use crate::context::Context;
use crate::errors::{from_http, EngineError};
use crate::live::proto::UsageMetadata;
use crate::net::from_reqwest;
use crate::plan::Candidate;
use crate::{ids, EngineConfig};
use kalam_core::{JobKind, Usage};
use serde::Deserialize;
use std::rc::Rc;
use tokio::time::Instant;

pub(crate) enum Input {
    Sound(Rc<Clip>),
    /// The spoken words, already written down.
    Words(String),
}

pub(crate) struct Request {
    pub kind: JobKind,
    pub input: Input,
    pub source_text: Option<Rc<str>>,
    /// System prompt, for the engines that take one.
    pub prompt: Rc<str>,
    pub config: Rc<EngineConfig>,
    pub http: reqwest::Client,
    /// The text so far, from engines that stream.
    pub progress: Box<dyn Fn(&str)>,
}

#[derive(Debug)]
pub(crate) struct Reply {
    pub text: String,
    pub usage: Usage,
    /// Rewrite: the model already did the rewriting.
    pub polished: bool,
    pub first_at: Instant,
}

impl Reply {
    fn new(text: String, usage: Usage) -> Reply {
        Reply { text, usage, polished: false, first_at: Instant::now() }
    }
}

pub(crate) async fn ask(cx: &Rc<Context>, who: &Candidate, request: Request) -> Result<Reply, EngineError> {
    let reply = match who.engine {
        ids::GEMINI_CLIP => gemini::ask(&who.model, request).await,
        ids::GEMINI_FLASH => flash::ask(cx, &who.model, request).await,
        ids::ELEVENLABS => elevenlabs::ask(&who.model, request).await,
        ids::GROQ => groq::ask(&who.model, request).await,
        other => Err(EngineError::Refused(format!("{other} takes no finished recordings"))),
    };
    if !matches!(reply, Err(EngineError::Connect(_))) {
        cx.reached();
    }
    reply
}

impl Request {
    fn key(&self, engine: &str) -> &str {
        crate::plan::provider(engine).and_then(|p| self.config.keys.get(p)).unwrap_or("")
    }

    fn clip(&self) -> Result<&Rc<Clip>, EngineError> {
        match &self.input {
            Input::Sound(clip) => Ok(clip),
            Input::Words(_) => Err(EngineError::Refused("this engine needs sound".into())),
        }
    }

    async fn ogg(&self) -> Result<std::sync::Arc<Vec<u8>>, EngineError> {
        self.clip()?.ogg().await.map_err(|e| EngineError::Refused(format!("Opus: {e}")))
    }
}

/// Sends it and returns the response only if the service accepted.
pub(crate) async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, EngineError> {
    let response = request.send().await.map_err(from_reqwest)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
    let body = response.text().await.unwrap_or_default();
    Err(from_http(status.as_u16(), retry_after, &body))
}

/// A header with a key in it, or an error if the key cannot even be sent.
pub(crate) fn secret(value: &str) -> Result<reqwest::header::HeaderValue, EngineError> {
    let mut value = reqwest::header::HeaderValue::from_str(value)
        .map_err(|_| EngineError::BadKey("it contains characters no key has".into()))?;
    value.set_sensitive(true);
    Ok(value)
}

fn unreadable(e: impl std::fmt::Display) -> EngineError {
    EngineError::Server(format!("unreadable answer: {e}"))
}

/// `generateContent`, whole or in pieces.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Generated {
    candidates: Vec<GeneratedCandidate>,
    prompt_feedback: Option<PromptFeedback>,
    usage_metadata: Option<UsageMetadata>,
    error: Option<serde_json::Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GeneratedCandidate {
    content: Content,
    finish_reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Content {
    parts: Vec<Part>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Part {
    text: Option<String>,
    thought: bool,
    audio_transcription: Option<Transcription>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Transcription {
    text: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PromptFeedback {
    block_reason: Option<String>,
}

/// Collects an answer of `generateContent`, however many messages it comes in.
#[derive(Default)]
struct Collected {
    text: String,
    finish: Option<String>,
    usage: UsageMetadata,
    first_at: Option<Instant>,
}

impl Collected {
    /// True when there is new text.
    fn add(&mut self, piece: Generated) -> Result<bool, EngineError> {
        if let Some(error) = piece.error {
            let status = error["code"].as_u64().and_then(|c| u16::try_from(c).ok()).unwrap_or(500);
            return Err(from_http(status, None, &serde_json::json!({ "error": error }).to_string()));
        }
        if let Some(reason) = piece.prompt_feedback.and_then(|f| f.block_reason) {
            return Err(EngineError::Blocked(reason));
        }
        if let Some(usage) = piece.usage_metadata {
            self.usage = usage;
        }
        let before = self.text.len();
        if let Some(candidate) = piece.candidates.into_iter().next() {
            for part in candidate.content.parts.into_iter().filter(|p| !p.thought) {
                match (part.audio_transcription, part.text) {
                    // One part per language or speaker, without the space between them.
                    (Some(words), _) => join(&mut self.text, &words.text),
                    (None, Some(text)) => self.text.push_str(&text),
                    (None, None) => {}
                }
            }
            self.finish = candidate.finish_reason.or(self.finish.take());
        }
        let grown = self.text.len() > before;
        if grown {
            self.first_at.get_or_insert_with(Instant::now);
        }
        Ok(grown)
    }

    fn finish(self) -> Result<Reply, EngineError> {
        match self.finish.as_deref() {
            Some("STOP") => {}
            // Without a reason the stream broke off. An empty answer without one is Google's way to say "nothing heard".
            None if self.text.is_empty() => {}
            None => return Err(EngineError::Cut("the answer broke off".into())),
            Some("MAX_TOKENS") => return Err(EngineError::Cut("the answer was too long for the model".into())),
            Some(other) => return Err(EngineError::Blocked(other.to_string())),
        }
        let first_at = self.first_at.unwrap_or_else(Instant::now);
        Ok(Reply { text: self.text.trim().to_string(), usage: self.usage.usage(false), polished: false, first_at })
    }
}

/// Appends with one space in between, unless there is white space already.
pub(crate) fn join(text: &mut String, more: &str) {
    if text.is_empty() || more.is_empty() {
        text.push_str(more);
        return;
    }
    if !text.ends_with(char::is_whitespace) && !more.starts_with(char::is_whitespace) {
        text.push(' ');
    }
    text.push_str(more);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(pieces: &[&str]) -> Result<Reply, EngineError> {
        let mut all = Collected::default();
        for piece in pieces {
            all.add(serde_json::from_str(piece).unwrap())?;
        }
        all.finish()
    }

    #[test]
    fn all_parts_are_read_and_joined() {
        let split = r#"{"candidates":[{"content":{"parts":[{"audioTranscription":{"text":"عندنا"}},{"audioTranscription":{"text":"meeting"}},
            {"audioTranscription":{"text":"بكرة"}}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":60,"candidatesTokenCount":7,
            "promptTokensDetails":[{"modality":"AUDIO","tokenCount":50}]}}"#;
        let reply = collect(&[split]).unwrap();
        assert_eq!(reply.text, "عندنا meeting بكرة");
        assert_eq!(reply.usage, Usage { audio_tokens: 50, text_tokens: 10, out_tokens: 7 });
    }

    #[test]
    fn streamed_pieces_are_glued_exactly_and_thoughts_left_out() {
        let reply = collect(&[
            r#"{"candidates":[{"content":{"parts":[{"text":"hmm","thought":true},{"text":"Hel"}]}}]}"#,
            r#"{"candidates":[{"content":{"parts":[{"text":"lo there"}]},"finishReason":"STOP"}]}"#,
        ]);
        assert_eq!(reply.unwrap().text, "Hello there");
    }

    #[test]
    fn a_cut_or_blocked_answer_is_no_answer() {
        let with = |reason: &str| format!(r#"{{"candidates":[{{"content":{{"parts":[{{"text":"a"}}]}},"finishReason":"{reason}"}}]}}"#);
        assert!(matches!(collect(&[&with("MAX_TOKENS")]), Err(EngineError::Cut(_))));
        assert!(matches!(collect(&[&with("SAFETY")]), Err(EngineError::Blocked(_))));
        assert!(matches!(collect(&[r#"{"promptFeedback":{"blockReason":"OTHER"}}"#]), Err(EngineError::Blocked(_))));
        assert!(matches!(collect(&[r#"{"candidates":[{"content":{"parts":[{"text":"a"}]}}]}"#]), Err(EngineError::Cut(_))));
        assert!(matches!(collect(&[r#"{"error":{"code":503,"message":"overloaded"}}"#]), Err(EngineError::Server(_))));
        assert_eq!(collect(&[r#"{"candidates":[{"finishReason":"STOP"}]}"#]).unwrap().text, "");
    }
}
