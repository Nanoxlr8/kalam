//! "Is this key any good?" Asked in ways that cost no quota.
use crate::clip::{secret, send};
use crate::errors::EngineError;
use crate::net::Net;
use crate::Endpoints;
use std::time::Duration;
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(10);

/// Looks a model up. A wrong key and a missing model give different errors.
pub(crate) async fn ask_gemini(net: &Net, base: &str, key: &str, model: &str) -> Result<(), EngineError> {
    let get = net.http().get(format!("{base}/v1beta/models/{model}")).header("x-goog-api-key", secret(key)?);
    // Reading the body gives the connection back to the pool.
    send(get).await?.bytes().await.map(drop).map_err(crate::net::from_reqwest)
}

/// Ok(message) or Err(message), both for the user.
pub(crate) async fn test(net: &Net, endpoints: &Endpoints, provider: &str, key: &str, model: &str) -> Result<String, String> {
    if key.trim().is_empty() {
        return Err("No key entered".into());
    }
    let ask = async {
        match provider {
            "gemini" => ask_gemini(net, &endpoints.gemini_https, key, model).await,
            "elevenlabs" => {
                let get = net.http().get(format!("{}/v1/user", endpoints.elevenlabs_https));
                match send(get.header("xi-api-key", secret(key)?)).await {
                    // A real key that is only allowed to do speech may not look at the account.
                    Err(EngineError::BadKey(why)) if why.to_lowercase().contains("permission") => Ok(()),
                    other => other.map(drop),
                }
            }
            "groq" => {
                let get = net.http().get(format!("{}/openai/v1/models", endpoints.groq_https));
                send(get.header("authorization", secret(&format!("Bearer {key}"))?)).await.map(drop)
            }
            other => Err(EngineError::Refused(format!("unknown service {other}"))),
        }
    };
    match timeout(LIMIT, ask).await {
        Ok(Ok(())) => Ok("The key works".into()),
        Ok(Err(EngineError::BadKey(why))) => Err(format!("The key was refused: {why}")),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("No answer in 10 seconds".into()),
    }
}
