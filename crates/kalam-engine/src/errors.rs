//! What can go wrong with one request, and what each kind means for the router.
use std::fmt;
use std::time::Duration;

/// Quota numbers a refusal told us about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Quota {
    pub rpm: Option<u32>,
    pub rpd: Option<u32>,
    pub tpm: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EngineError {
    /// The server was never reached: no route, no DNS, refused, or no TLS.
    Connect(String),
    /// The connection died on the way.
    Dropped(String),
    /// Connected, but nothing came back in time.
    Stalled(String),
    BadKey(String),
    RateLimited { per_day: bool, retry: Option<Duration>, quota: Quota, message: String },
    /// The model does not exist (any more), or this account may not use it.
    ModelGone(String),
    /// The request itself is wrong; sending it again changes nothing.
    Refused(String),
    Server(String),
    /// The service refuses to write this down.
    Blocked(String),
    /// The answer stops before the end of the speech.
    Cut(String),
}

impl EngineError {
    /// The network's fault, not the service's.
    pub fn is_transport(&self) -> bool {
        matches!(self, EngineError::Connect(_) | EngineError::Dropped(_) | EngineError::Stalled(_))
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Connect(why) => write!(f, "no connection: {why}"),
            EngineError::Dropped(why) => write!(f, "connection lost: {why}"),
            EngineError::Stalled(why) => write!(f, "no answer: {why}"),
            EngineError::BadKey(why) => write!(f, "API key refused: {why}"),
            EngineError::RateLimited { per_day: true, message, .. } => write!(f, "daily limit: {message}"),
            EngineError::RateLimited { message, .. } => write!(f, "rate limit: {message}"),
            EngineError::ModelGone(why) => write!(f, "model not available: {why}"),
            EngineError::Refused(why) => write!(f, "request refused: {why}"),
            EngineError::Server(why) => write!(f, "server error: {why}"),
            EngineError::Blocked(why) => write!(f, "blocked: {why}"),
            EngineError::Cut(why) => write!(f, "answer cut off: {why}"),
        }
    }
}

/// One line, short enough for a history row.
pub(crate) fn brief(message: &str) -> String {
    let line = message.split(['\n', '\r']).map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let mut out: String = line.chars().take(200).collect();
    if out.len() < line.len() {
        out.push('…');
    }
    out
}

/// Turns a refusal of any of the services into an `EngineError`. `retry_after` is the header of that name, in seconds.
pub(crate) fn from_http(status: u16, retry_after: Option<u64>, body: &str) -> EngineError {
    let json: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let message = message_of(&json).unwrap_or_else(|| {
        let text = brief(body);
        // The HTML page of a proxy or a hotel network says nothing useful.
        if text.is_empty() || text.starts_with('<') || text.starts_with('{') {
            format!("HTTP {status}")
        } else {
            text
        }
    });
    let low = message.to_lowercase();
    let reason = reason_of(&json).to_lowercase();
    let key_problem = low.contains("api key") || low.contains("api_key") || reason.contains("api_key");
    match status {
        // ElevenLabs reports an empty account as 401.
        401 | 402 if reason.contains("quota") || low.contains("quota") => {
            EngineError::RateLimited { per_day: true, retry: None, quota: Quota::default(), message }
        }
        429 => {
            let (per_day, retry, quota) = limits_of(&json);
            EngineError::RateLimited { per_day, retry: retry.or(retry_after.map(Duration::from_secs)), quota, message }
        }
        401 => EngineError::BadKey(message),
        400 | 403 if key_problem => EngineError::BadKey(message),
        403 | 404 | 410 => EngineError::ModelGone(message),
        407 => EngineError::Connect(format!("the proxy wants a password ({message})")),
        408 | 500..=599 => EngineError::Server(format!("{status} {message}")),
        _ => EngineError::Refused(format!("{status} {message}")),
    }
}

/// `{"error": {"message"}}` (Google, Groq), `{"detail": {"message"}}` or `{"detail": "text"}` (ElevenLabs).
fn message_of(json: &serde_json::Value) -> Option<String> {
    let text = [&json["error"]["message"], &json["detail"]["message"], &json["detail"], &json["error"]]
        .into_iter()
        .find_map(|v| v.as_str())
        .map(brief)?;
    (!text.is_empty()).then_some(text)
}

/// The machine-readable name of the problem, wherever the service puts it.
fn reason_of(json: &serde_json::Value) -> String {
    let mut found: Vec<&str> =
        [&json["detail"]["status"], &json["error"]["code"]].into_iter().filter_map(|v| v.as_str()).collect();
    found.extend(details(json).filter_map(|d| d["reason"].as_str()));
    found.join(" ")
}

fn details(json: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
    json["error"]["details"].as_array().into_iter().flatten()
}

/// Google says in the details which quota it was, how big it is and when to come back.
fn limits_of(json: &serde_json::Value) -> (bool, Option<Duration>, Quota) {
    let (mut per_day, mut retry, mut quota) = (false, None, Quota::default());
    for detail in details(json) {
        let kind = detail["@type"].as_str().unwrap_or("");
        if kind.ends_with("RetryInfo") {
            let secs = detail["retryDelay"].as_str().and_then(|s| s.trim_end_matches('s').parse::<f64>().ok());
            retry = secs.and_then(|s| Duration::try_from_secs_f64(s).ok());
        }
        if !kind.ends_with("QuotaFailure") {
            continue;
        }
        for violation in detail["violations"].as_array().into_iter().flatten() {
            let id = violation["quotaId"].as_str().unwrap_or("");
            per_day |= id.contains("PerDay");
            let value = match &violation["quotaValue"] {
                serde_json::Value::String(s) => s.parse().ok(),
                other => other.as_u64().and_then(|n| u32::try_from(n).ok()),
            };
            // "Token" first: a daily token quota is not a number of requests.
            let slot = match (id.contains("Token"), id.contains("PerDay"), id.contains("PerMinute")) {
                (true, false, true) => &mut quota.tpm,
                (false, true, _) => &mut quota.rpd,
                (false, false, true) => &mut quota.rpm,
                _ => continue,
            };
            *slot = value.or(*slot);
        }
    }
    (per_day, retry, quota)
}

/// A WebSocket that Google closed. The reasons are the ones its live endpoint really sends.
pub(crate) fn from_close(code: u16, reason: &str) -> EngineError {
    let low = reason.to_lowercase();
    let message = if reason.is_empty() { format!("closed with {code}") } else { brief(reason) };
    if low.contains("exhausted") || low.contains("quota") || low.contains("429") {
        let per_day = low.contains("per day") || low.contains("perday") || low.contains("daily");
        return EngineError::RateLimited { per_day, retry: None, quota: Quota::default(), message };
    }
    match code {
        1007 | 1008 if low.contains("api key") => EngineError::BadKey(message),
        1007 | 1008 if low.contains("not found") || low.contains("not supported") || low.contains("permission") => {
            EngineError::ModelGone(message)
        }
        1002 | 1003 | 1007 => EngineError::Refused(message),
        1008 | 1011..=1014 => EngineError::Server(message),
        _ => EngineError::Dropped(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAILY: &str = r#"{"error":{"code":429,"message":"You exceeded your current quota.\nMore text","status":"RESOURCE_EXHAUSTED","details":[
        {"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[
          {"quotaId":"GenerateRequestsPerDayPerProjectPerModel-FreeTier","quotaValue":"300"},
          {"quotaId":"GenerateContentInputTokensPerDay-FreeTier","quotaValue":"1000000"},
          {"quotaId":"GenerateContentInputTokensPerModelPerMinute-FreeTier","quotaValue":"100000"}]},
        {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"34.5s"}]}}"#;

    #[test]
    fn a_429_tells_which_quota_and_how_long() {
        let EngineError::RateLimited { per_day, retry, quota, message } = from_http(429, None, DAILY) else { panic!() };
        assert!(per_day);
        assert_eq!(retry, Some(Duration::from_millis(34_500)));
        assert_eq!(quota, Quota { rpm: None, rpd: Some(300), tpm: Some(100_000) });
        assert_eq!(message, "You exceeded your current quota.");
    }

    #[test]
    fn a_minute_quota_is_not_a_daily_one() {
        let body = DAILY.replace("PerDay", "PerMinute");
        let EngineError::RateLimited { per_day, quota, .. } = from_http(429, None, &body) else { panic!() };
        assert!(!per_day);
        assert_eq!(quota.rpm, Some(300));
        let header = from_http(429, Some(7), "{}");
        assert!(matches!(header, EngineError::RateLimited { retry: Some(d), .. } if d.as_secs() == 7));
    }

    #[test]
    fn keys_models_and_empty_accounts_are_told_apart() {
        let key = r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","details":[{"reason":"API_KEY_INVALID"}]}}"#;
        assert!(matches!(from_http(400, None, key), EngineError::BadKey(_)));
        assert!(matches!(from_http(400, None, r#"{"error":{"message":"Unknown name \"x\""}}"#), EngineError::Refused(_)));
        assert!(matches!(from_http(404, None, r#"{"error":{"message":"models/x is not found"}}"#), EngineError::ModelGone(_)));
        assert!(matches!(from_http(503, None, "<html>"), EngineError::Server(m) if m == "503 HTTP 503"));
        let eleven = r#"{"detail":{"status":"quota_exceeded","message":"This request exceeds your quota"}}"#;
        assert!(matches!(from_http(401, None, eleven), EngineError::RateLimited { per_day: true, .. }));
        let eleven = r#"{"detail":{"status":"invalid_api_key","message":"Invalid API key"}}"#;
        assert!(matches!(from_http(401, None, eleven), EngineError::BadKey(_)));
    }

    #[test]
    fn close_codes_mean_what_google_means() {
        assert!(matches!(from_close(1007, "API key not valid. Please pass a valid API key."), EngineError::BadKey(_)));
        assert!(matches!(from_close(1007, "Unknown name \"bogusField\" at 'setup': Cannot find field."), EngineError::Refused(_)));
        assert!(matches!(from_close(1008, "models/x is not found for API version v1beta"), EngineError::ModelGone(_)));
        assert!(matches!(from_close(1008, "The operation was aborted."), EngineError::Server(_)));
        assert!(matches!(from_close(1011, "Resource has been exhausted (e.g. check quota)."), EngineError::RateLimited { per_day: false, .. }));
        assert!(matches!(from_close(1011, "Internal error encountered."), EngineError::Server(_)));
        assert!(matches!(from_close(1006, ""), EngineError::Dropped(_)));
    }
}
