//! ElevenLabs Scribe, the second company in the race.
use super::{secret, send, unreadable, Reply, Request};
use crate::audio::pcm_bytes;
use crate::errors::EngineError;
use crate::ids;
use kalam_core::settings::Dialect;
use kalam_core::{JobKind, Mode, Usage};
use reqwest::multipart::{Form, Part};

/// Raw sound is answered faster, but it is ten times the size: beyond this many seconds the upload costs more.
const RAW_UP_TO_SECS: f32 = 12.0;

#[derive(serde::Deserialize)]
struct Answer {
    text: String,
}

pub(super) async fn ask(model: &str, request: Request) -> Result<Reply, EngineError> {
    let clip = request.clip()?;
    let (format, name, bytes) = if clip.secs() <= RAW_UP_TO_SECS {
        ("pcm_s16le_16", "speech.pcm", pcm_bytes(clip.pcm()))
    } else {
        ("other", "speech.ogg", request.ogg().await?.to_vec())
    };
    let word_for_word = request.kind == JobKind::Dictate(Mode::Exact);
    let mut form = Form::new()
        .text("model_id", model.to_string())
        .text("file_format", format)
        .text("tag_audio_events", "false")
        .text("timestamps_granularity", "none")
        .text("temperature", "0")
        .text("no_verbatim", (!word_for_word).to_string());
    if request.config.settings.dialect != Dialect::Auto {
        form = form.text("language_code", "ar");
        // Only the third generation can be told that a second language is mixed in.
        if model.starts_with("scribe_v3") {
            form = form.text("secondary_language_codes", "en");
        }
    }
    let form = form.part("file", Part::bytes(bytes).file_name(name));
    let url = format!("{}/v1/speech-to-text", request.config.endpoints.elevenlabs_https);
    let post = request.http.post(url).header("xi-api-key", secret(request.key(ids::ELEVENLABS))?).multipart(form);
    let body = send(post).await?.bytes().await.map_err(crate::net::from_reqwest)?;
    let answer: Answer = serde_json::from_slice(&body).map_err(unreadable)?;
    Ok(Reply::new(answer.text.trim().to_string(), Usage::default()))
}
