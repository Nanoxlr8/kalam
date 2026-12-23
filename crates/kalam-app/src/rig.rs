//! The speech service and the microphone of the end-to-end test, taken from the environment. Only builds with the `rig`
//! feature have this; no release does, and the installer job checks the finished exe for it.
use kalam_engine::Endpoints;

/// `KALAM_RIG_SERVER` = `127.0.0.1:1234`. Without it, the real services.
pub fn endpoints() -> Endpoints {
    let Ok(server) = std::env::var("KALAM_RIG_SERVER") else { return Endpoints::default() };
    let https = format!("http://{server}");
    Endpoints {
        gemini_https: https.clone(),
        gemini_wss: format!("ws://{server}"),
        elevenlabs_https: https.clone(),
        groq_https: https.clone(),
        downloads_https: https,
    }
}

/// `KALAM_RIG_MIC` = a file with what the microphone hears after it opens, 16 kHz mono 16-bit without a header. Then
/// silence. Without it, the real microphone.
pub fn sound() -> Option<Vec<i16>> {
    let bytes = std::fs::read(std::env::var_os("KALAM_RIG_MIC")?).ok()?;
    Some(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
}
