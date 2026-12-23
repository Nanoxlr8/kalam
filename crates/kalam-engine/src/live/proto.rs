//! The messages of Google's live endpoint. Field names were checked against its real schema.
use base64::Engine as _;
use kalam_core::Usage;
use serde::Deserialize;
use serde_json::{json, Value};

/// What a turn is asked to do. Sent as the first message of a socket.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Setup {
    pub model: String,
    /// SMART (cleaned) or VERBATIM.
    pub smart: bool,
    pub languages: Vec<&'static str>,
    pub vocabulary: Vec<String>,
    /// The text a spoken instruction applies to; needs SMART.
    pub source_text: Option<String>,
}

/// Google's limits for the two free-form fields.
pub(crate) const MAX_SOURCE_TEXT: usize = 64 * 1024;
const MAX_VOCABULARY: usize = 1_000;

impl Setup {
    /// `AudioTranscriptionConfig`: the same object for the live and the clip model.
    pub fn transcription(&self) -> Value {
        let mut config = json!({ "mode": if self.smart { "SMART" } else { "VERBATIM" } });
        if !self.languages.is_empty() {
            config["languageCodes"] = json!(self.languages);
        }
        if !self.vocabulary.is_empty() {
            config["customVocabulary"] = json!(self.vocabulary[..self.vocabulary.len().min(MAX_VOCABULARY)]);
        }
        if let Some(text) = &self.source_text {
            config["sourceText"] = json!(text);
        }
        config
    }

    pub fn message(&self) -> String {
        json!({ "setup": {
            "model": format!("models/{}", self.model),
            "generationConfig": { "responseModalities": ["TEXT"] },
            "inputAudioTranscription": self.transcription(),
            "realtimeInputConfig": { "automaticActivityDetection": { "disabled": true } },
        }})
        .to_string()
    }

    /// Without the hints an account or model may not accept.
    pub fn without_hints(&self) -> Option<Setup> {
        let has_hints = !self.languages.is_empty() || !self.vocabulary.is_empty();
        has_hints.then(|| Setup { languages: vec![], vocabulary: vec![], ..self.clone() })
    }
}

pub(crate) const ACTIVITY_START: &str = r#"{"realtimeInput":{"activityStart":{}}}"#;
pub(crate) const ACTIVITY_END: &str = r#"{"realtimeInput":{"activityEnd":{}}}"#;

pub(crate) fn audio(pcm: &[i16]) -> String {
    let mut message = String::with_capacity(pcm.len() * 8 / 3 + 96);
    message.push_str(r#"{"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":""#);
    base64::engine::general_purpose::STANDARD.encode_string(crate::audio::pcm_bytes(pcm), &mut message);
    message.push_str(r#""}}}"#);
    message
}

/// One server message. A single one may carry several of these; anything unknown is ignored.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ServerMessage {
    pub setup_complete: Option<Value>,
    pub server_content: Option<ServerContent>,
    pub voice_activity: Option<VoiceActivity>,
    pub usage_metadata: Option<UsageMetadata>,
    pub go_away: Option<Value>,
    pub error: Option<ServerError>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ServerContent {
    pub interim_input_transcription: Option<Words>,
    pub input_transcription: Option<Words>,
    pub generation_complete: bool,
    pub turn_complete: bool,
}

/// A missing text is an empty one ("delete everything"), not a missing answer.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Words {
    pub text: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct VoiceActivity {
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ServerError {
    pub code: Value,
    pub message: String,
}

/// Token counts, in the names of the live and of the ordinary endpoint.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct UsageMetadata {
    pub prompt_token_count: u32,
    pub response_token_count: u32,
    pub candidates_token_count: u32,
    pub thoughts_token_count: u32,
    pub prompt_tokens_details: Vec<Tokens>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Tokens {
    pub modality: String,
    pub token_count: u32,
}

impl UsageMetadata {
    pub fn usage(&self, all_audio: bool) -> Usage {
        let audio: u32 = self.prompt_tokens_details.iter().filter(|t| t.modality == "AUDIO").map(|t| t.token_count).sum();
        let detailed = !self.prompt_tokens_details.is_empty();
        let audio_tokens = if !detailed && all_audio { self.prompt_token_count } else { audio };
        Usage {
            audio_tokens,
            text_tokens: self.prompt_token_count.saturating_sub(audio_tokens),
            out_tokens: self.response_token_count + self.candidates_token_count + self.thoughts_token_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_and_audio_have_the_exact_shape_google_accepts() {
        let setup = Setup {
            model: "m".into(),
            smart: true,
            languages: vec!["ar-EG", "en-US"],
            vocabulary: vec!["VAT".into()],
            source_text: Some("hi".into()),
        };
        let sent: Value = serde_json::from_str(&setup.message()).unwrap();
        assert_eq!(
            sent,
            json!({"setup": {"model": "models/m", "generationConfig": {"responseModalities": ["TEXT"]},
                "inputAudioTranscription": {"mode": "SMART", "languageCodes": ["ar-EG", "en-US"], "customVocabulary": ["VAT"], "sourceText": "hi"},
                "realtimeInputConfig": {"automaticActivityDetection": {"disabled": true}}}})
        );
        let plain = setup.without_hints().unwrap();
        assert_eq!(plain.transcription(), json!({"mode": "SMART", "sourceText": "hi"}));
        assert!(plain.without_hints().is_none());
        let sent: Value = serde_json::from_str(&audio(&[1, -2])).unwrap();
        assert_eq!(sent, json!({"realtimeInput": {"audio": {"mimeType": "audio/pcm;rate=16000", "data": "AQD+/w=="}}}));
    }

    #[test]
    fn missing_and_unknown_fields_are_fine() {
        let m: ServerMessage = serde_json::from_str(r#"{"serverContent":{"inputTranscription":{},"x":1},"y":{}}"#).unwrap();
        let content = m.server_content.unwrap();
        assert_eq!(content.input_transcription.unwrap().text, "");
        assert!(content.interim_input_transcription.is_none() && !content.turn_complete);
    }
}
