//! What providers publish about the models Kalam uses: free-tier limits and paid prices.
//! Read on 2026-12-23. The limits are replaced by the real numbers as soon as a provider reports them in a refusal.

/// None = the provider publishes no such limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Requests a minute and a day, input tokens a minute.
    pub rpm: Option<u32>,
    pub rpd: Option<u32>,
    pub tpm: Option<u32>,
}

/// US dollars on the paid tier.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Price {
    /// Per million tokens.
    pub audio: f64,
    pub text: f64,
    pub out: f64,
    /// For services that bill by time and not by token.
    pub per_audio_hour: f64,
}

pub struct ModelInfo {
    pub model: &'static str,
    pub limits: Limits,
    pub price: Price,
    /// Still offered. Others are only here for the history of Kalam 1.
    pub current: bool,
}

const fn limits(rpm: u32, rpd: u32, tpm: u32) -> Limits {
    Limits { rpm: Some(rpm), rpd: Some(rpd), tpm: Some(tpm) }
}

const fn tokens(audio: f64, text: f64, out: f64) -> Price {
    Price { audio, text, out, per_audio_hour: 0.0 }
}

const fn hourly(per_audio_hour: f64) -> Price {
    Price { audio: 0.0, text: 0.0, out: 0.0, per_audio_hour }
}

const GROQ: Limits = Limits { rpm: Some(20), rpd: Some(2_000), tpm: None };

pub const MODELS: &[ModelInfo] = &[
    ModelInfo {
        model: "gemini-transcribe-live-1",
        limits: Limits { rpm: None, rpd: None, tpm: Some(50_000) },
        price: tokens(2.50, 2.50, 15.00),
        current: true,
    },
    ModelInfo { model: "gemini-transcribe-1", limits: limits(30, 300, 100_000), price: tokens(1.25, 1.25, 7.50), current: true },
    ModelInfo { model: "gemini-3.5-flash-lite", limits: limits(15, 500, 250_000), price: tokens(0.30, 0.30, 2.50), current: true },
    ModelInfo { model: "gemini-3.1-flash-lite", limits: limits(15, 500, 250_000), price: tokens(0.50, 0.25, 1.50), current: true },
    ModelInfo { model: "whisper-large-v3-turbo", limits: GROQ, price: hourly(0.04), current: true },
    // ElevenLabs gives hours a month instead of requests a day.
    ModelInfo { model: "scribe_v3", limits: Limits { rpm: None, rpd: None, tpm: None }, price: hourly(0.20), current: true },
    ModelInfo { model: "whisper-large-v3", limits: GROQ, price: hourly(0.111), current: true },
    ModelInfo { model: "gemini-flash-lite-latest", limits: limits(15, 500, 250_000), price: tokens(0.30, 0.30, 2.50), current: false },
    ModelInfo { model: "gemini-3.8-flash", limits: limits(10, 20, 250_000), price: tokens(0.75, 0.75, 3.75), current: false },
];

/// Google counts 25 tokens for a second of sound; used when an answer came without token numbers.
pub const TOKENS_PER_AUDIO_SEC: f64 = 25.0;

pub fn info(model: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|m| m.model == model)
}

impl Price {
    pub fn cost(&self, audio_tokens: f64, text_tokens: f64, out_tokens: f64, audio_secs: f64) -> f64 {
        let by_token = audio_tokens * self.audio + text_tokens * self.text + out_tokens * self.out;
        by_token / 1e6 + audio_secs / 3600.0 * self.per_audio_hour
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_match_what_the_providers_quote_per_minute() {
        // Google quotes about $0.0064 a minute for live and $0.0032 for the clip model (175 tokens written a minute).
        let minute = |model: &str| info(model).unwrap().price.cost(60.0 * TOKENS_PER_AUDIO_SEC, 0.0, 175.0, 60.0);
        assert!((minute("gemini-transcribe-live-1") - 0.0064).abs() < 1e-4);
        assert!((minute("gemini-transcribe-1") - 0.0032).abs() < 1e-4);
        assert!((minute("whisper-large-v3-turbo") - 0.04 / 60.0).abs() < 1e-6);
        assert!((minute("scribe_v3") - 0.20 / 60.0).abs() < 1e-6);
        assert!(info("unknown").is_none());
    }
}
