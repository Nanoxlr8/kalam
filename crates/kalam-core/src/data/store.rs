//! The four parts together, for everything that concerns more than one of them.
use super::audio_store::{self, AudioStore, MAX_TOTAL_BYTES};
use super::history::{History, ListQuery, Page, MAX_ID};
use super::secrets::{Protector, SecretStore};
use super::{schema, Error, HistoryRow, ModelLimits, Result, RowStatus};
use super::{days::UtcOffset, HomeStats, Period, UsageStats};
use crate::orchestrator::SaveRow;
use crate::settings::{Settings, Source};
use crate::types::*;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Shorter recordings hold no word.
const MIN_SPEECH_SECS: f32 = 0.3;
/// Speech found without a row is sent by itself only when it is this fresh; older finds wait for the user.
const FRESH_SECS: f64 = 86_400.0;
const DAMAGED: &str = "damaged";

/// Owned by one thread. Every call is short enough for a queue: nothing waits for the network or the user.
pub struct Store {
    pub settings: Settings,
    pub secrets: SecretStore,
    pub history: History,
    pub audio: AudioStore,
    folder: PathBuf,
}

/// What `Store::open` found, so the app can tell the user.
#[derive(Clone, Debug)]
pub struct Opened {
    pub settings: Source,
    /// First start after the change from Kalam 1.
    pub migrated: bool,
    /// The history could not be read and starts empty. The old file is kept next to the new one until "Clear all".
    pub history_reset: bool,
    /// The history cannot be saved at all (folder blocked or disk broken); it lives in memory until the app closes.
    pub history_unsaved: Option<String>,
}

impl Store {
    /// Fails only when the audio folder cannot be created. Everything else has a way to go on.
    pub fn open(folder: &Path, protector: Box<dyn Protector>) -> Result<(Store, Opened)> {
        let audio = AudioStore::open(&folder.join("audio"))?;
        let loaded = Settings::load(&folder.join("settings.json"));
        let mut secrets = SecretStore::open(&folder.join("keys.bin"), protector);
        let key_is_safe = move_key(&mut secrets, loaded.api_key.as_deref());
        let (history, history_reset, history_unsaved) = open_history(&folder.join("kalam.db"))?;
        let opened = Opened { settings: loaded.source, migrated: loaded.migrated, history_reset, history_unsaved };
        let store = Store { settings: loaded.settings, secrets, history, audio, folder: folder.to_path_buf() };
        // Until the key is safely encrypted the old file stays as it is, so the next start can try again.
        if key_is_safe && (loaded.migrated || loaded.api_key.is_some()) {
            let _ = store.save_settings();
        }
        Ok((store, opened))
    }

    pub fn save_settings(&self) -> Result<()> {
        Ok(self.settings.save(&self.folder.join("settings.json"))?)
    }

    /// `settings.set` from the page. A refused change leaves everything as it was.
    pub fn patch_settings(&mut self, patch: &Value) -> Result<&Settings> {
        self.settings.apply_patch(patch).map_err(Error::Invalid)?;
        self.save_settings()?;
        Ok(&self.settings)
    }

    /// The first id nobody has used: neither a row, nor a request, nor a recording whose row was lost.
    pub fn next_id(&self) -> Result<JobId> {
        let recorded = self.audio.ids().into_iter().filter(|id| *id < MAX_ID).max().unwrap_or(0);
        Ok(self.history.last_id()?.max(recorded) + 1)
    }

    /// Saves what became known about a dictation and returns the row for the page.
    pub fn merge(&mut self, save: &SaveRow, now: f64) -> Result<HistoryRow> {
        let row = self.history.merge(save, now, self.settings.keep_history)?;
        let recording = self.audio.is_recording(save.id);
        // "Don't keep history": once the text is in the app, the recording has done its job.
        if self.audio.has(save.id) && !recording && self.history.is_removed(save.id)? {
            self.audio.delete(save.id)?;
        }
        Ok(self.with_audio(row))
    }

    pub fn row(&self, id: JobId) -> Result<Option<HistoryRow>> {
        Ok(self.history.get(id)?.map(|row| self.with_audio(row)))
    }

    pub fn list(&self, query: &ListQuery) -> Result<Page> {
        let mut page = self.history.list(query)?;
        page.rows = page.rows.into_iter().map(|row| self.with_audio(row)).collect();
        Ok(page)
    }

    pub fn delete(&mut self, id: JobId) -> Result<()> {
        self.history.delete(id)?;
        self.audio.delete(id)
    }

    /// Everything except a dictation that is being recorded right now.
    pub fn clear(&mut self) -> Result<()> {
        let running = self.audio.recording_ids();
        self.history.clear(&running)?;
        self.remove_damaged_history();
        let old: Vec<_> = self.audio.ids().into_iter().filter(|id| !running.contains(id)).collect();
        // Try them all, then report the first that is still there.
        old.into_iter().map(|id| self.audio.delete(id)).fold(Ok(()), Result::and)
    }

    /// Once at start, before the first dictation: finds speech that a crash or power cut left behind.
    /// Returns the rows that should be transcribed now, oldest first.
    pub fn recover(&mut self, now: f64) -> Result<Vec<JobId>> {
        for id in self.history.pending()? {
            if !self.audio.has(id) {
                self.close_without_audio(id, now)?;
            }
        }
        for id in self.audio.ids() {
            self.adopt(id, now)?;
        }
        self.history.pending()
    }

    /// Deletes recordings that are older than the user wants or do not fit any more. At start and once a day.
    pub fn housekeep(&mut self, now: f64) -> Result<()> {
        self.history.forget_old_attempts(now)?;
        let undelivered: HashSet<JobId> = self.history.undelivered()?.into_iter().collect();
        let files = self.audio.saved_files();
        for id in audio_store::expired(files, &undelivered, now, self.settings.keep_audio_days, MAX_TOTAL_BYTES) {
            // A file in use by another program is tried again next time.
            let _ = self.audio.delete(id);
        }
        let useless = self.history.finished_without_text()?.into_iter().filter(|id| !self.audio.has(*id));
        self.history.delete_all(&useless.collect::<Vec<_>>())
    }

    pub fn stats_home(&self, now: f64, offset: UtcOffset) -> Result<HomeStats> {
        let mut stats = self.history.stats_home(now, offset)?;
        stats.last = stats.last.map(|row| self.with_audio(row));
        Ok(stats)
    }

    pub fn stats_usage(&self, period: Period, now: f64, offset: UtcOffset) -> Result<UsageStats> {
        self.history.stats_usage(period, now, offset, &self.settings)
    }

    pub fn limits(&self, now: f64) -> Result<BTreeMap<String, ModelLimits>> {
        self.history.limits(now, &self.settings)
    }

    fn with_audio(&self, mut row: HistoryRow) -> HistoryRow {
        row.has_audio = self.audio.has(row.id);
        row
    }

    fn close_without_audio(&mut self, id: JobId, now: f64) -> Result<()> {
        let has_text = self.history.get(id)?.is_some_and(|row| row.text.is_some());
        let (status, error) = if has_text {
            (RowStatus::Ok, None)
        } else {
            (RowStatus::Failed, Some(FailReason::Internal("the recording was lost".into())))
        };
        self.set(SaveRow { id, status: Some(status), error, ..SaveRow::default() }, now)
    }

    /// Makes sure a recording belongs to a row, and goes when its row is gone or nothing can be heard in it.
    fn adopt(&mut self, id: JobId, now: f64) -> Result<()> {
        let row = self.history.get(id)?;
        let waiting = row.as_ref().is_some_and(|row| row.status == RowStatus::Pending);
        if row.is_some() && !waiting {
            return Ok(());
        }
        let secs = match self.audio.secs(id) {
            // Held by another program, not broken: leave it for the next start.
            Err(Error::Io(_)) => return Ok(()),
            result => result.unwrap_or(0.0),
        };
        if secs < MIN_SPEECH_SECS || (row.is_none() && self.history.is_removed(id)?) {
            let _ = self.audio.delete(id);
            return if waiting { self.set(empty(id), now) } else { Ok(()) };
        }
        if waiting {
            // The row was written when the recording began and does not know how long it became.
            return self.set(SaveRow { id, audio_secs: Some(secs), ..SaveRow::default() }, now);
        }
        let changed = self.audio.saved_file(id).map_or(now, |file| file.changed);
        let fresh = (0.0..FRESH_SECS).contains(&(now - changed));
        let found = SaveRow {
            id,
            kind: Some(JobKind::Dictate(self.settings.mode)),
            status: Some(if fresh { RowStatus::Pending } else { RowStatus::Failed }),
            error: (!fresh).then(|| FailReason::Internal("found after a crash".into())),
            audio_secs: Some(secs),
            ..SaveRow::default()
        };
        self.set(found, changed - f64::from(secs))
    }

    fn set(&mut self, save: SaveRow, now: f64) -> Result<()> {
        self.history.merge(&save, now, self.settings.keep_history).map(|_| ())
    }

    fn remove_damaged_history(&self) {
        let Ok(entries) = std::fs::read_dir(&self.folder) else { return };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&format!("kalam.{DAMAGED}")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

fn empty(id: JobId) -> SaveRow {
    SaveRow { id, status: Some(RowStatus::Empty), error: Some(FailReason::NoSpeech), ..SaveRow::default() }
}

/// Takes the key of Kalam 1 over. False = it could not be encrypted.
fn move_key(secrets: &mut SecretStore, key: Option<&str>) -> bool {
    match key {
        // A key entered in this version is newer than the one in an old file.
        Some(key) if secrets.get("gemini").is_none() => match secrets.save("gemini", key) {
            // Not a key at all: nothing worth keeping in plain text.
            Err(Error::Invalid(_)) | Ok(()) => true,
            Err(_) => false,
        },
        _ => true,
    }
}

fn open_history(path: &Path) -> Result<(History, bool, Option<String>)> {
    let error = match History::open(path) {
        Ok(history) => return Ok((history, false, None)),
        Err(error) => error,
    };
    if schema::is_corrupt(&error) {
        set_aside(path);
        if let Ok(history) = History::open(path) {
            return Ok((history, true, None));
        }
    }
    Ok((History::open_in_memory()?, false, Some(error.to_string())))
}

/// kalam.db -> kalam.damaged.db, with its log files, which belong to the old content.
fn set_aside(path: &Path) {
    for ending in ["db", "db-wal", "db-shm"] {
        let _ = std::fs::rename(path.with_extension(ending), path.with_extension(format!("{DAMAGED}.{ending}")));
    }
}
