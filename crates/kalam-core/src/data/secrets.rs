//! API keys, encrypted by the operating system. They never appear in a log, in the settings file or on the page.
use super::files::{read, write_atomic};
use super::{Error, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// Encryption tied to the current user. The app crate plugs in Windows DPAPI.
pub trait Protector: Send {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>>;
    fn unprotect(&self, sealed: &[u8]) -> Result<Vec<u8>>;
}

/// What the page may know about a key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct KeyState {
    pub saved: bool,
    /// "…x9Qk"
    pub hint: String,
}

/// Services that need a key, always listed for the page.
pub const PROVIDERS: [&str; 3] = ["gemini", "elevenlabs", "groq"];

pub struct SecretStore {
    path: PathBuf,
    protector: Box<dyn Protector>,
    /// As stored in the file, one encrypted blob per provider.
    sealed: BTreeMap<String, Vec<u8>>,
    plain: BTreeMap<String, String>,
}

impl SecretStore {
    /// Never fails: an unreadable file means the keys have to be entered again.
    pub fn open(path: &Path, protector: Box<dyn Protector>) -> SecretStore {
        let sealed: BTreeMap<String, Vec<u8>> =
            read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let plain = sealed
            .iter()
            .filter_map(|(provider, blob)| {
                let key = String::from_utf8(protector.unprotect(blob).ok()?).ok()?;
                Some((provider.clone(), key))
            })
            .collect();
        SecretStore { path: path.to_path_buf(), protector, sealed, plain }
    }

    pub fn get(&self, provider: &str) -> Option<&str> {
        self.plain.get(provider).map(String::as_str)
    }

    /// All keys by provider, for `kalam_engine::Keys`.
    pub fn all(&self) -> BTreeMap<String, String> {
        self.plain.clone()
    }

    /// Accepts a key as people paste it (spaces, quotes, invisible marks around it). It is usable at once,
    /// even when writing it to disk fails.
    pub fn save(&mut self, provider: &str, key: &str) -> Result<()> {
        if !PROVIDERS.contains(&provider) {
            return Err(Error::Invalid(format!("unknown provider \"{provider}\"")));
        }
        let key = tidy(key)?;
        self.plain.insert(provider.to_string(), key.clone());
        let blob = self.protector.protect(key.as_bytes())?;
        self.sealed.insert(provider.to_string(), blob);
        self.write()
    }

    pub fn remove(&mut self, provider: &str) -> Result<()> {
        self.plain.remove(provider);
        self.sealed.remove(provider);
        self.write()
    }

    /// The last four characters, enough to recognise a key and useless to anyone else.
    pub fn hint(&self, provider: &str) -> String {
        self.get(provider).map(hint_of).unwrap_or_default()
    }

    /// The `keys` object of the page.
    pub fn states(&self) -> BTreeMap<String, KeyState> {
        let state = |provider: &str| KeyState { saved: self.get(provider).is_some(), hint: self.hint(provider) };
        PROVIDERS.iter().map(|provider| (provider.to_string(), state(provider))).collect()
    }

    fn write(&self) -> Result<()> {
        let bytes = serde_json::to_vec(&self.sealed).map_err(|_| Error::Corrupt("keys"))?;
        Ok(write_atomic(&self.path, &bytes)?)
    }
}

impl fmt::Debug for SecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretStore").field("providers", &self.plain.keys().collect::<Vec<_>>()).finish_non_exhaustive()
    }
}

fn hint_of(key: &str) -> String {
    // Showing four characters of a very short key would show most of it.
    let tail = if key.len() >= 12 { &key[key.len() - 4..] } else { "" };
    format!("…{tail}")
}

fn tidy(key: &str) -> Result<String> {
    let around = |c: char| c.is_whitespace() || c.is_control() || !c.is_ascii() || matches!(c, '"' | '\'' | '`');
    let key = key.trim_matches(around);
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(Error::Invalid("this does not look like an API key".into()));
    }
    Ok(key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testing::{FakeProtector, TempDir};

    const KEY: &str = "AIzaSyFakeFakeFakeFakeFakeFakeFakex9Qk";

    #[test]
    fn keys_survive_a_restart_and_are_not_readable_on_disk_r46() {
        let dir = TempDir::new();
        let path = dir.join("keys.bin");
        let mut store = SecretStore::open(&path, FakeProtector::boxed());
        store.save("gemini", KEY).unwrap();
        store.save("groq", "gsk_fake_fake_fake").unwrap();

        let bytes = std::fs::read(&path).unwrap();
        for part in [KEY, "AIza", "x9Qk", "gsk_"] {
            assert!(!bytes.windows(part.len()).any(|w| w == part.as_bytes()), "{part} is in the file");
        }
        let store = SecretStore::open(&path, FakeProtector::boxed());
        assert_eq!(store.get("gemini"), Some(KEY));
        assert_eq!(store.get("groq"), Some("gsk_fake_fake_fake"));
        assert_eq!(store.get("other"), None);
        let expected = [("gemini", KEY), ("groq", "gsk_fake_fake_fake")].map(|(k, v)| (k.to_string(), v.to_string()));
        assert_eq!(store.all(), expected.into());
    }

    #[test]
    fn only_known_providers_can_have_a_key() {
        let dir = TempDir::new();
        let mut store = SecretStore::open(&dir.join("keys.bin"), FakeProtector::boxed());
        for name in ["", "Gemini", "openai", "../x"] {
            assert!(matches!(store.save(name, KEY), Err(Error::Invalid(_))), "{name}");
        }
        store.save("elevenlabs", KEY).unwrap();
        assert!(store.states()["elevenlabs"].saved);
    }

    #[test]
    fn the_page_sees_only_a_hint() {
        let dir = TempDir::new();
        let mut store = SecretStore::open(&dir.join("keys.bin"), FakeProtector::boxed());
        store.save("gemini", KEY).unwrap();
        let json = serde_json::to_string(&store.states()).unwrap();
        let none = r#"{"saved":false,"hint":""}"#;
        assert_eq!(json, format!(r#"{{"elevenlabs":{none},"gemini":{{"saved":true,"hint":"…x9Qk"}},"groq":{none}}}"#));
        store.save("groq", "short").unwrap();
        assert_eq!(store.hint("groq"), "…");
    }

    #[test]
    fn debug_output_and_errors_never_contain_a_key() {
        let dir = TempDir::new();
        let mut store = SecretStore::open(&dir.join("keys.bin"), FakeProtector::boxed());
        store.save("gemini", KEY).unwrap();
        let text = format!("{store:?} {store:#?}");
        assert!(text.contains("gemini") && !text.contains("AIza") && !text.contains("x9Qk"), "{text}");
        let error = store.save("gemini", "AIza has a space").unwrap_err();
        assert!(!format!("{error} {error:?}").contains("AIza"));
        assert_eq!(store.get("gemini"), Some(KEY), "a bad key must not replace the good one");
    }

    #[test]
    fn pasted_keys_are_tidied_and_nonsense_is_refused() {
        let dir = TempDir::new();
        let mut store = SecretStore::open(&dir.join("keys.bin"), FakeProtector::boxed());
        for pasted in ["  k-123\r\n", "\"k-123\"", "\u{200f}k-123\u{200b}", "\u{feff}'k-123' ", "k-123\t"] {
            store.save("gemini", pasted).unwrap();
            assert_eq!(store.get("gemini"), Some("k-123"), "{pasted:?}");
        }
        for bad in ["", "   ", "\u{200f}", "two words", "a\nb", "مفتاح", "ab\u{200f}cd"] {
            assert!(matches!(store.save("gemini", bad), Err(Error::Invalid(_))), "{bad:?}");
        }
    }

    #[test]
    fn a_removed_key_is_gone_from_disk_too() {
        let dir = TempDir::new();
        let path = dir.join("keys.bin");
        let mut store = SecretStore::open(&path, FakeProtector::boxed());
        store.save("gemini", KEY).unwrap();
        store.save("groq", "gsk_fake_fake_fake").unwrap();
        store.remove("gemini").unwrap();
        store.remove("gemini").unwrap();
        let store = SecretStore::open(&path, FakeProtector::boxed());
        assert_eq!((store.get("gemini"), store.get("groq")), (None, Some("gsk_fake_fake_fake")));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no copy left behind");
    }

    #[test]
    fn a_file_from_another_computer_or_a_damaged_one_means_no_keys() {
        let dir = TempDir::new();
        let path = dir.join("keys.bin");
        SecretStore::open(&path, FakeProtector::boxed()).save("gemini", KEY).unwrap();
        let other = SecretStore::open(&path, Box::new(FakeProtector { seed: 1, broken: false }));
        assert_eq!(other.get("gemini"), None);
        assert!(!other.states()["gemini"].saved);
        for junk in [&b""[..], b"{", b"[1,2]", b"{\"gemini\":\"text\"}", &[0; 300]] {
            std::fs::write(&path, junk).unwrap();
            let mut store = SecretStore::open(&path, FakeProtector::boxed());
            assert_eq!(store.get("gemini"), None);
            store.save("gemini", KEY).unwrap();
        }
    }

    #[test]
    fn a_key_works_for_this_session_even_when_encryption_fails() {
        let dir = TempDir::new();
        let path = dir.join("keys.bin");
        let mut store = SecretStore::open(&path, Box::new(FakeProtector { seed: 1, broken: true }));
        assert!(store.save("gemini", KEY).is_err());
        assert_eq!(store.get("gemini"), Some(KEY));
        assert!(!path.exists());
    }
}
