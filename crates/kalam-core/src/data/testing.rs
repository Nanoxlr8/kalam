//! Helpers shared by the tests of this module.
use super::secrets::Protector;
use super::{Error, Result, RowStatus};
use crate::orchestrator::SaveRow;
use crate::types::JobId;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A folder that disappears with the test.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("kalam-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Stands in for DPAPI: scrambled on disk, and "another Windows user" (another seed) cannot read it.
pub struct FakeProtector {
    pub seed: u8,
    pub broken: bool,
}

impl FakeProtector {
    pub fn boxed() -> Box<dyn Protector> {
        Box::new(FakeProtector { seed: 0x5a, broken: false })
    }
}

impl Protector for FakeProtector {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>> {
        if self.broken {
            return Err(Error::Crypto("test".into()));
        }
        Ok(std::iter::once(self.seed).chain(plain.iter().map(|b| b ^ self.seed)).collect())
    }

    fn unprotect(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        match sealed.split_first() {
            Some((seed, rest)) if *seed == self.seed && !self.broken => Ok(rest.iter().map(|b| b ^ seed).collect()),
            _ => Err(Error::Crypto("test".into())),
        }
    }
}

/// One second of something speech-like: a wobbling tone with pauses, so the codec has real work to do.
pub fn speech(secs: f32) -> Vec<i16> {
    let rate = crate::SAMPLE_RATE as f32;
    let mut noise = 12345u32;
    (0..(secs * rate) as usize)
        .map(|i| {
            let t = i as f32 / rate;
            noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let hiss = ((noise >> 16) as f32 / 65_536.0 - 0.5) * 0.08;
            let pitch = 130.0 + 25.0 * (t * 2.1).sin();
            let syllable = (t * 3.7).sin().max(0.0);
            let voice: f32 = (1..9).map(|h| (std::f32::consts::TAU * pitch * h as f32 * t).sin() / h as f32).sum();
            ((voice * syllable * 0.25 + hiss) * 20_000.0) as i16
        })
        .collect()
}

pub fn save_ok(id: JobId, text: &str) -> SaveRow {
    SaveRow { id, status: Some(RowStatus::Ok), text: Some(text.into()), ..SaveRow::default() }
}

/// Is this text anywhere in the raw bytes of the files in the folder? The "-shm" file holds page numbers only, and
/// Windows does not let anyone read it while the database is open.
pub fn contains_bytes(folder: &Path, text: &str) -> bool {
    std::fs::read_dir(folder).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        let readable = path.is_file() && !path.to_string_lossy().ends_with("-shm");
        readable && std::fs::read(path).unwrap().windows(text.len()).any(|bytes| bytes == text.as_bytes())
    })
}

/// A database exactly as Kalam 1 made it, with one row of each kind. `ts` is the time of the first.
pub fn v1_database(path: &Path, ts: f64) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS requests(
            id INTEGER PRIMARY KEY, ts REAL, model TEXT, mode TEXT, status TEXT, error TEXT,
            rec_sec REAL, audio_sec REAL, audio_tokens INTEGER, text_tokens INTEGER, out_tokens INTEGER,
            encode_ms REAL, ttft_ms REAL, api_ms REAL, paste_ms REAL, total_ms REAL,
            words INTEGER, app TEXT, text TEXT)",
    )
    .unwrap();
    let lite = "gemini-3.5-flash-lite";
    let other = "gemini-3.1-flash-lite";
    let rows = [
        (lite, "ok", None, 4, Some("بكره عندنا الـ meeting")),
        (lite, "ok", None, 30, None), // deleted by the user
        (lite, "empty", None, 0, None),
        (lite, "rate_limited", Some("429: quota"), 0, None),
        (lite, "hedged", None, 0, None),
        (lite, "error", Some("503: overloaded"), 0, None),
        (other, "error", Some("404: gone"), 0, None),
        (lite, "ok", None, 2, Some("  تمام شكرا\n")),
    ];
    for (i, (model, status, error, words, text)) in rows.into_iter().enumerate() {
        let app = if i == 0 { "WhatsApp.exe" } else { "notepad.exe" };
        db.execute(
            "INSERT INTO requests(ts, model, mode, status, error, rec_sec, audio_sec, audio_tokens, text_tokens, out_tokens,
             encode_ms, ttft_ms, api_ms, paste_ms, total_ms, words, app, text)
             VALUES(?1, ?2, 'rewrite', ?3, ?4, 5.6, 5.5, 170, 800, 12, 20, 900, 1600, 45, 1700, ?5, ?6, ?7)",
            rusqlite::params![ts + i as f64, model, status, error, words, app, text],
        )
        .unwrap();
    }
}
