//! Google's transcription model for finished recordings.
use super::{secret, send, unreadable, Collected, Generated, Reply, Request};
use crate::errors::EngineError;
use crate::ids;
use base64::Engine as _;
use serde_json::json;

pub(super) async fn ask(model: &str, request: Request) -> Result<Reply, EngineError> {
    let ogg = request.ogg().await?;
    let config = &request.config;
    let setup = crate::plan::setup(model, request.kind, request.source_text.as_deref(), &config.settings);
    let sound = base64::engine::general_purpose::STANDARD.encode(&**ogg);
    let url = format!("{}/v1beta/models/{model}:generateContent", config.endpoints.gemini_https);
    let post = |transcription| -> Result<_, EngineError> {
        let body = json!({
            "store": false,
            "contents": [{ "role": "user", "parts": [{ "inlineData": { "mimeType": "audio/ogg", "data": sound } }] }],
            "generationConfig": { "audioTranscriptionConfig": transcription },
        });
        Ok(request.http.post(&url).header("x-goog-api-key", secret(request.key(ids::GEMINI_CLIP))?).json(&body))
    };
    let response = match send(post(setup.transcription())?).await {
        // Nothing was transcribed yet: ask again without the hints it may not like.
        Err(EngineError::Refused(why)) => {
            let plain = setup.without_hints().ok_or(EngineError::Refused(why))?;
            send(post(plain.transcription())?).await?
        }
        other => other?,
    };
    let body = response.bytes().await.map_err(crate::net::from_reqwest)?;
    let mut answer = Collected::default();
    answer.add(serde_json::from_slice::<Generated>(&body).map_err(unreadable)?)?;
    answer.finish()
}
