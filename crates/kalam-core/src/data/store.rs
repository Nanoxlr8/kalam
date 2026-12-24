//! The four parts together, for everything that concerns more than one of them.
use super::audio_store::{self, AudioStore, MAX_TOTAL_BYTES};
use super::files::remove_if_there;
use super::history::{is_delivered, History, ListQuery, Page};
use super::secrets::{Protector, SecretStore};
use super::{schema, unix_time, Error, HistoryRow, ModelLimits, Result, RowStatus};
use super::{days::UtcOffset, HomeStats, Period, UsageStats};
use crate::orchestrator::SaveRow;
use crate::settings::{Settings, Source};
use crate::types::*;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Shorter recordings hold no word.
const MIN_SPEECH_SECS: f32 = 0.3;
/// Speech found without a row is sent by itself only when it is this fresh; older finds wait for the user.
const FRESH_SECS: f64 = 86_400.0;
const DATABASE_FILES: [&str; 3] = ["db", "db-wal", "db-shm"];

/// Owned by one thread. Every call is short enough for a queue: nothing waits for the network or the user.
pub struct Store {
    pub settings: Settings,
    pub secrets: SecretStore,
    pub history: History,
    pub audio: AudioStore,
    folder: PathBuf,
    condition: HistoryCondition,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryCondition {
    Fine,
    /// The file was damaged and starts empty. The old one is kept next to it until "Clear all".
    Reset,
    /// Cannot be saved at all (folder blocked, disk broken); lives in memory until the app closes. Holds the reason.
    Unsaved(String),
}

/// What `Store::open` found, so the app can tell the user.
#[derive(Clone, Debug)]
pub struct Opened {
    pub settings: Source,
    /// First start after the change from Kalam 1.
    pub migrated: bool,
    pub history: HistoryCondition,
}

impl Store {
    /// Fails only when the audio folder cannot be created. Everything else has a way to go on.
    pub fn open(folder: &Path, protector: Box<dyn Protector>) -> Result<(Store, Opened)> {
        let audio = AudioStore::open(&folder.join("audio"))?;
        let loaded = Settings::load(&folder.join("settings.json"));
        let mut secrets = SecretStore::open(&folder.join("keys.bin"), protector);
        let key_is_safe = move_key(&mut secrets, loaded.api_key.as_deref());
        let (history, condition) = open_history(&folder.join("kalam.db"))?;
        let opened = Opened { settings: loaded.source, migrated: loaded.migrated, history: condition.clone() };
        let store = Store { settings: loaded.settings, secrets, history, audio, folder: folder.to_path_buf(), condition };
        // Until the key is safely encrypted the old file stays as it is, so the next start can try again.
        if key_is_safe && (loaded.migrated || loaded.api_key.is_some()) {
            let _ = store.save_settings();
        }
        Ok((store, opened))
    }

    pub fn save_settings(&self) -> Result<()> {
        Ok(self.settings.save(&self.folder.join("settings.json"))?)
    }

    /// `settings.set` from the page. A refused change leaves everything as it was; one that cannot be written to disk is
    /// still used until the app closes.
    pub fn patch_settings(&mut self, patch: &Value) -> Result<&Settings> {
        self.settings.apply_patch(patch).map_err(Error::Invalid)?;
        self.save_settings()?;
        Ok(&self.settings)
    }

    /// The first id nobody has used: neither a row, nor a request, nor a recording whose row was lost.
    pub fn next_id(&self) -> Result<JobId> {
        let recorded = self.audio.ids().last().copied().unwrap_or(0);
        Ok(self.history.last_id()?.max(recorded).max(self.ids_we_cannot_see()) + 1)
    }

    /// Without the real database its ids are unknown. The clock is far above anything counted from 1, so a recording
    /// made now can never end up under an old row later.
    fn ids_we_cannot_see(&self) -> JobId {
        match self.condition {
            HistoryCondition::Unsaved(_) => unix_time(SystemTime::now()).max(0.0) as JobId,
            HistoryCondition::Fine | HistoryCondition::Reset => 0,
        }
    }

    /// Saves what became known about a dictation and returns the row for the page. None = the user deleted it meanwhile.
    pub fn merge(&mut self, save: &SaveRow, now: f64) -> Result<Option<HistoryRow>> {
        let Some(row) = self.history.merge(save, now, self.settings.keep_history)? else { return Ok(None) };
        // The user does not want recordings kept: once the text is in its place, this one has done its job.
        let unwanted = !self.settings.keep_history || self.settings.keep_audio_days == 0;
        if unwanted && is_delivered(&row) && !self.audio.is_recording(save.id) {
            // A file in use by another program goes at the next housekeeping.
            let _ = self.audio.delete(save.id);
        }
        Ok(Some(self.with_audio(row)))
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
        self.remove_damaged_history()?;
        let old: Vec<_> = self.audio.ids().into_iter().filter(|id| !running.contains(id)).collect();
        // Try them all, then report a failure.
        old.into_iter().map(|id| self.audio.delete(id)).fold(Ok(()), Result::and)
    }

    /// Once at start, before the first dictation: finds speech that a crash or power cut left behind.
    /// Returns the rows that should be transcribed now, oldest first.
    pub fn recover(&mut self, now: f64) -> Result<Vec<JobId>> {
        if self.is_unsaved() {
            // Every recording would look like a lost one.
            return Ok(vec![]);
        }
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
        if self.is_unsaved() {
            // Nobody can tell which recordings are still needed.
            return Ok(());
        }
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

    fn is_unsaved(&self) -> bool {
        matches!(self.condition, HistoryCondition::Unsaved(_))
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
        // After a reset every recording is without a row; sending them all would eat the day's quota.
        let fresh = self.condition == HistoryCondition::Fine && (0.0..FRESH_SECS).contains(&(now - changed));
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

    fn remove_damaged_history(&self) -> Result<()> {
        for ending in DATABASE_FILES {
            remove_if_there(&damaged(&self.folder.join("kalam.db"), ending))?;
        }
        Ok(())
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

fn open_history(path: &Path) -> Result<(History, HistoryCondition)> {
    let error = match History::open(path) {
        Ok(history) => return Ok((history, HistoryCondition::Fine)),
        Err(error) => error,
    };
    if schema::is_corrupt(&error) {
        set_aside(path);
        if let Ok(history) = History::open(path) {
            return Ok((history, HistoryCondition::Reset));
        }
    }
    Ok((History::open_in_memory()?, HistoryCondition::Unsaved(error.to_string())))
}

/// kalam.db -> kalam.damaged.db, with its log files, which belong to the old content.
fn set_aside(path: &Path) {
    for ending in DATABASE_FILES {
        let _ = std::fs::rename(path.with_extension(ending), damaged(path, ending));
    }
}

fn damaged(path: &Path, ending: &str) -> PathBuf {
    path.with_extension(format!("damaged.{ending}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testing::{contains_bytes, save_ok, speech, v1_database, FakeProtector, TempDir};
    use crate::data::Filter;
    use serde_json::json;
    use std::fs;
    use std::time::Duration;

    const KEY: &str = "AIzaSyOldKeyOldKeyOldKeyOldKeyOldK";

    fn open(dir: &TempDir) -> Store {
        Store::open(dir.path(), FakeProtector::boxed()).unwrap().0
    }

    fn now() -> f64 {
        unix_time(SystemTime::now())
    }

    fn record(store: &mut Store, id: JobId, secs: f32) {
        store.audio.start(id).unwrap();
        store.audio.append(id, &speech(secs)).unwrap();
        store.audio.finish(id).unwrap();
    }

    fn status(id: JobId, status: RowStatus) -> SaveRow {
        SaveRow { id, status: Some(status), ..SaveRow::default() }
    }

    fn delivered(id: JobId, text: &str) -> SaveRow {
        SaveRow { outcome: Some(InsertOutcome::Delivered), ..save_ok(id, text) }
    }

    /// Gives a recording a date in the past.
    fn age(dir: &TempDir, id: JobId, days: u64) {
        let file = fs::File::options().write(true).open(dir.join(&format!("audio/{id}.ogg"))).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400)).unwrap();
    }

    fn ids(store: &Store, filter: Filter) -> Vec<JobId> {
        store.list(&ListQuery { filter, ..ListQuery::default() }).unwrap().rows.iter().map(|row| row.id).collect()
    }

    #[test]
    fn can_move_to_its_own_thread() {
        fn sendable<T: Send>(_: &T) {}
        sendable(&open(&TempDir::new()));
    }

    #[test]
    fn the_first_start_after_kalam_1_brings_everything_and_hides_the_key_r46() {
        let dir = TempDir::new();
        v1_database(&dir.join("kalam.db"), 1_000.0);
        let old = json!({"api_key": KEY, "mode": "exact", "snippets": [{"trigger": "ايميلي", "text": "a@b.c"}]});
        fs::write(dir.join("settings.json"), old.to_string()).unwrap();

        let (store, opened) = Store::open(dir.path(), FakeProtector::boxed()).unwrap();
        assert!(opened.migrated);
        assert_eq!((opened.settings, opened.history), (Source::File, HistoryCondition::Fine));
        assert_eq!(store.secrets.get("gemini"), Some(KEY));
        assert_eq!(store.settings.snippets.len(), 1);
        assert_eq!(ids(&store, Filter::All), [8, 1]);
        assert_eq!(store.next_id().unwrap(), 9);
        assert!(!contains_bytes(dir.path(), "AIza"), "the key is still readable somewhere");
        drop(store);

        let (store, opened) = Store::open(dir.path(), FakeProtector::boxed()).unwrap();
        assert!(!opened.migrated);
        assert_eq!((store.secrets.get("gemini"), store.settings.mode), (Some(KEY), Mode::Exact));
    }

    #[test]
    fn the_old_key_is_only_erased_once_it_is_safe() {
        let dir = TempDir::new();
        fs::write(dir.join("settings.json"), json!({"api_key": KEY}).to_string()).unwrap();
        let broken = Box::new(FakeProtector { seed: 1, broken: true });
        let store = Store::open(dir.path(), broken).unwrap().0;
        assert_eq!(store.secrets.get("gemini"), Some(KEY), "it works for this session");
        drop(store);
        assert!(contains_bytes(dir.path(), KEY), "or the user would have lost it");
        assert_eq!(open(&dir).secrets.get("gemini"), Some(KEY));
        assert!(!contains_bytes(dir.path(), KEY));
    }

    #[test]
    fn a_newer_key_is_not_replaced_by_the_one_in_an_old_file() {
        let dir = TempDir::new();
        open(&dir).secrets.save("gemini", "AIza-new").unwrap();
        fs::write(dir.join("settings.json"), json!({"api_key": KEY}).to_string()).unwrap();
        assert_eq!(open(&dir).secrets.get("gemini"), Some("AIza-new"));
        assert!(!contains_bytes(dir.path(), KEY));
    }

    #[test]
    fn settings_changes_reach_the_disk_or_change_nothing() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        assert_eq!(store.patch_settings(&json!({"ui_lang": "ar"})).unwrap().ui_lang, "ar");
        assert!(matches!(store.patch_settings(&json!({"ui_lang": "en", "mode": 5})), Err(Error::Invalid(_))));
        assert_eq!((store.settings.ui_lang.as_str(), open(&dir).settings.ui_lang.as_str()), ("ar", "ar"));
    }

    #[test]
    fn on_a_full_disk_a_change_is_reported_but_used_until_the_app_closes() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        // Nothing can be written over a folder.
        let _ = fs::remove_file(dir.join("settings.json"));
        fs::create_dir_all(dir.join("settings.json/in the way")).unwrap();
        assert!(store.patch_settings(&json!({"hotkey": "f9"})).is_err());
        assert_eq!(store.settings.hotkey, "f9");
    }

    #[test]
    fn ids_are_new_whatever_was_left_behind() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        assert_eq!(store.next_id().unwrap(), 1);
        store.merge(&save_ok(5, "a"), 1.0).unwrap();
        assert_eq!(store.next_id().unwrap(), 6);
        record(&mut store, 9, 0.5);
        assert_eq!(store.next_id().unwrap(), 10);
        store.history.attempt_sent(1.0, 12, "e", "m", 1.0).unwrap();
        assert_eq!(store.next_id().unwrap(), 13);
        fs::write(dir.join(&format!("audio/{}.ogg", u64::MAX)), b"").unwrap();
        drop(store);
        let mut store = open(&dir);
        assert_eq!(store.next_id().unwrap(), 13);
        store.clear().unwrap();
        assert_eq!(store.next_id().unwrap(), 13);
    }

    #[test]
    fn rows_say_whether_they_can_be_played_and_retried_r16() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        record(&mut store, 1, 1.0);
        assert!(store.merge(&status(1, RowStatus::Failed), now()).unwrap().unwrap().has_audio);
        assert!(!store.merge(&save_ok(2, "x"), now()).unwrap().unwrap().has_audio);
        assert!(store.row(1).unwrap().unwrap().has_audio);
        let page = store.list(&ListQuery::default()).unwrap();
        assert_eq!(page.rows.iter().map(|row| row.has_audio).collect::<Vec<_>>(), [false, true]);
        assert!(!store.stats_home(now(), &|_| 0).unwrap().last.unwrap().has_audio);
    }

    #[test]
    fn deleting_and_clearing_take_the_recordings_along() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        for id in 1..=3 {
            record(&mut store, id, 0.5);
            store.merge(&delivered(id, "Confidential"), now()).unwrap();
        }
        store.delete(2).unwrap();
        assert_eq!((ids(&store, Filter::All), store.audio.ids()), (vec![3, 1], vec![1, 3]));
        store.audio.start(4).unwrap();
        store.audio.append(4, &speech(1.5)).unwrap();
        store.merge(&status(4, RowStatus::Pending), now()).unwrap();
        store.clear().unwrap();
        assert_eq!((ids(&store, Filter::All), store.audio.ids()), (vec![4], vec![4]), "talking right now goes on");
        store.audio.append(4, &speech(0.5)).unwrap();
        assert_eq!(store.audio.finish(4).unwrap(), 2.0);
        assert!(!contains_bytes(dir.path(), "Confidential"));
    }

    #[test]
    fn with_history_off_text_and_sound_go_as_soon_as_the_text_is_typed() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        store.patch_settings(&json!({"keep_history": false})).unwrap();
        record(&mut store, 1, 0.5);
        let row = store.merge(&save_ok(1, "secret"), now()).unwrap().unwrap();
        assert!(row.has_audio && row.text.is_none(), "until then the recording is the only copy");
        let held = SaveRow { id: 1, outcome: Some(InsertOutcome::Held(HoldReason::TargetGone)), ..SaveRow::default() };
        assert!(store.merge(&held, now()).unwrap().unwrap().has_audio);
        let typed = SaveRow { id: 1, outcome: Some(InsertOutcome::Verified), ..SaveRow::default() };
        assert!(!store.merge(&typed, now()).unwrap().unwrap().has_audio);
        assert!(ids(&store, Filter::All).is_empty() && !dir.join("audio/1.ogg").exists());
        assert!(!contains_bytes(dir.path(), "secret"));
    }

    #[test]
    fn never_keep_recordings_means_until_the_text_is_typed() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        store.patch_settings(&json!({"keep_audio_days": 0})).unwrap();
        for id in 1..=2 {
            record(&mut store, id, 0.5);
        }
        assert!(store.merge(&status(1, RowStatus::Failed), now()).unwrap().unwrap().has_audio);
        let row = store.merge(&delivered(2, "تمام"), now()).unwrap().unwrap();
        assert!(!row.has_audio && row.text.is_some());
        store.housekeep(now() + 1.0).unwrap();
        assert_eq!(store.audio.ids(), [1], "failed speech stays until it is text (R15)");
    }

    #[test]
    fn a_crash_while_recording_or_transcribing_loses_nothing_r15() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        // 1 finished normally. 2 was waiting for the engine. 3 was being recorded. 4 had a row but no sound yet.
        // 5 was recorded before its row was saved. 6 had its text already, only the last save is missing.
        record(&mut store, 1, 0.5);
        store.merge(&delivered(1, "تمام"), now()).unwrap();
        record(&mut store, 2, 1.0);
        store.merge(&SaveRow { audio_secs: Some(1.0), ..status(2, RowStatus::Pending) }, now()).unwrap();
        for id in [3, 5] {
            store.audio.start(id).unwrap();
            store.audio.append(id, &speech(2.5)).unwrap();
        }
        store.merge(&status(3, RowStatus::Pending), now()).unwrap();
        store.merge(&status(4, RowStatus::Pending), now()).unwrap();
        store.merge(&SaveRow { text: Some("نص".into()), ..status(6, RowStatus::Pending) }, now()).unwrap();
        drop(store);

        let mut store = open(&dir);
        assert_eq!(store.recover(now()).unwrap(), [2, 3, 5]);
        let row = |id| store.row(id).unwrap().unwrap();
        assert_eq!(row(2).audio_secs, 1.0);
        assert!((1.9..2.5).contains(&row(3).audio_secs), "{}", row(3).audio_secs);
        assert!(row(5).has_audio && row(5).status == RowStatus::Pending && (row(5).ts - now()).abs() < 60.0);
        assert_eq!(row(4).status, RowStatus::Failed);
        assert_eq!((row(6).status, row(6).text.as_deref()), (RowStatus::Ok, Some("نص")));
        assert_eq!(row(1).status, RowStatus::Ok);
        assert_eq!(store.recover(now()).unwrap(), [2, 3, 5], "asking twice changes nothing");
    }

    #[test]
    fn recordings_without_a_word_or_a_right_to_exist_are_dropped() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        record(&mut store, 1, 0.1);
        store.merge(&status(1, RowStatus::Pending), now()).unwrap();
        record(&mut store, 2, 0.1);
        fs::write(dir.join("audio/3.ogg"), b"not audio at all").unwrap();
        store.merge(&save_ok(4, "gone"), now()).unwrap();
        store.history.delete(4).unwrap();
        fs::write(dir.join("audio/4.ogg"), crate::data::opus::encode(&speech(1.0)).unwrap()).unwrap();
        drop(store);
        let mut store = open(&dir);
        assert!(store.recover(now()).unwrap().is_empty());
        assert!(store.audio.ids().is_empty());
        assert_eq!(store.row(1).unwrap().unwrap().status, RowStatus::Empty);
        assert_eq!(ids(&store, Filter::All), [1]);
    }

    #[test]
    fn old_finds_wait_for_the_user_instead_of_being_sent() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        record(&mut store, 1, 1.0);
        age(&dir, 1, 3);
        assert!(store.recover(now()).unwrap().is_empty());
        let row = store.row(1).unwrap().unwrap();
        assert!(row.status == RowStatus::Failed && row.has_audio);
        assert!((now() - row.ts - 3.0 * 86_400.0).abs() < 60.0, "dated when it was said");
    }

    #[test]
    fn housekeeping_follows_the_retention_setting_but_spares_undelivered_speech() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        for (id, state, days) in [
            (1, RowStatus::Ok, 10),
            (2, RowStatus::Ok, 5),
            (3, RowStatus::Failed, 30),
            (4, RowStatus::Pending, 30),
            (5, RowStatus::Cancelled, 10),
        ] {
            record(&mut store, id, 0.5);
            store.merge(&status(id, state), now()).unwrap();
            age(&dir, id, days);
        }
        store.merge(&save_ok(1, "text"), now()).unwrap();
        store.housekeep(now()).unwrap();
        assert_eq!(store.audio.ids(), [2, 3, 4]);
        assert_eq!(ids(&store, Filter::All), [4, 3, 2, 1], "5 had no words and now no sound either");
    }

    #[test]
    fn a_damaged_history_is_set_aside_and_the_recordings_offered_again() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        record(&mut store, 1, 1.0);
        store.merge(&delivered(1, "Confidential"), now()).unwrap();
        drop(store);
        fs::write(dir.join("kalam.db"), "this is not a database".repeat(500)).unwrap();
        let (mut store, opened) = Store::open(dir.path(), FakeProtector::boxed()).unwrap();
        assert_eq!(opened.history, HistoryCondition::Reset);
        assert!(dir.join("kalam.damaged.db").exists());
        assert!(store.recover(now()).unwrap().is_empty(), "nothing is sent without being asked");
        assert_eq!(ids(&store, Filter::Failed), [1]);
        assert_eq!(store.next_id().unwrap(), 2);
        store.clear().unwrap();
        assert!(!dir.join("kalam.damaged.db").exists());
    }

    #[test]
    fn a_blocked_history_file_never_stops_dictation_or_costs_recordings() {
        let dir = TempDir::new();
        let mut store = open(&dir);
        record(&mut store, 1, 1.0);
        store.merge(&status(1, RowStatus::Failed), now()).unwrap();
        age(&dir, 1, 60);
        drop(store);
        let real = fs::read(dir.join("kalam.db")).unwrap();
        fs::remove_file(dir.join("kalam.db")).unwrap();
        fs::create_dir(dir.join("kalam.db")).unwrap();

        let (mut store, opened) = Store::open(dir.path(), FakeProtector::boxed()).unwrap();
        assert!(matches!(opened.history, HistoryCondition::Unsaved(_)));
        assert!(store.recover(now()).unwrap().is_empty());
        store.housekeep(now()).unwrap();
        assert!(store.audio.has(1), "nobody knows whether it was delivered");
        let id = store.next_id().unwrap();
        assert!(id > 1_700_000_000, "{id} could belong to a row we cannot see");
        record(&mut store, id, 1.0);
        assert_eq!(store.merge(&delivered(id, "works"), now()).unwrap().unwrap().text.as_deref(), Some("works"));
        drop(store);

        fs::remove_dir(dir.join("kalam.db")).unwrap();
        fs::write(dir.join("kalam.db"), real).unwrap();
        let mut store = open(&dir);
        assert_eq!(store.recover(now()).unwrap(), [id]);
        assert_eq!(ids(&store, Filter::Failed), [id, 1]);
    }
}
