//! Helpers shared by the tests of this module.
use super::secrets::Protector;
use super::{Error, Result};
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
