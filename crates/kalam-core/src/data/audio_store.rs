//! Every recording, on disk while it is still being spoken: `audio/<job id>.ogg`.
//! Pages of one second are appended as they fill up, so a crash costs at most the last second.
use super::files::{read, remove_if_there};
use super::history::MAX_ID;
use super::opus::{self, StreamEncoder};
use super::{unix_time, Error, Result};
use crate::types::JobId;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// About 46 hours of speech.
pub const MAX_TOTAL_BYTES: u64 = 500 * 1024 * 1024;
/// Windows writes the file out by itself within seconds; asking for it now and then also covers a power cut.
const PAGES_PER_SYNC: u32 = 5;

pub struct AudioStore {
    folder: PathBuf,
    known: BTreeSet<JobId>,
    recording: HashMap<JobId, Recording>,
}

struct Recording {
    encoder: StreamEncoder,
    file: File,
    /// Bytes safely in the file. A failed write is repeated from here.
    written: u64,
    /// Pages that did not reach the file yet; they pile up while the disk is full.
    waiting: Vec<u8>,
    unsynced: u32,
}

/// A saved recording as the retention rules see it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SavedFile {
    pub id: JobId,
    /// Unix seconds of the last change.
    pub changed: f64,
    pub bytes: u64,
}

impl AudioStore {
    pub fn open(folder: &Path) -> Result<AudioStore> {
        fs::create_dir_all(folder)?;
        let known = fs::read_dir(folder)?.flatten().filter_map(|entry| job_id(&entry.path())).collect();
        Ok(AudioStore { folder: folder.to_path_buf(), known, recording: HashMap::new() })
    }

    pub fn start(&mut self, id: JobId) -> Result<()> {
        let encoder = StreamEncoder::new(id as u32)?;
        fs::create_dir_all(&self.folder)?;
        // Never over an existing recording: ids are unique, so that would be somebody else's speech.
        let file = OpenOptions::new().write(true).create_new(true).open(self.path(id))?;
        self.known.insert(id);
        self.recording.insert(id, Recording { encoder, file, written: 0, waiting: Vec::new(), unsynced: 0 });
        Ok(())
    }

    /// Any number of samples. After an error (disk full) keep calling: what is missing is written as soon as it fits.
    pub fn append(&mut self, id: JobId, pcm: &[i16]) -> Result<()> {
        let recording = self.recording.get_mut(&id).ok_or(Error::NotFound)?;
        recording.encoder.push(pcm)?;
        recording.write_pages()
    }

    /// Closes the file and returns its length in seconds.
    pub fn finish(&mut self, id: JobId) -> Result<f32> {
        let mut recording = self.recording.remove(&id).ok_or(Error::NotFound)?;
        recording.encoder.finish()?;
        recording.write_pages()?;
        recording.file.sync_all()?;
        Ok(recording.encoder.secs())
    }

    /// The recording is over, however that came: ended, cancelled, or the microphone failed. What was heard is kept, a file
    /// without any sound goes. Nothing happens when it is closed or deleted already.
    pub fn close(&mut self, id: JobId) -> Result<()> {
        if self.is_recording(id) && self.finish(id)? == 0.0 {
            self.delete(id)?;
        }
        Ok(())
    }

    pub fn has(&self, id: JobId) -> bool {
        self.known.contains(&id)
    }

    pub fn is_recording(&self, id: JobId) -> bool {
        self.recording.contains_key(&id)
    }

    pub fn recording_ids(&self) -> Vec<JobId> {
        self.recording.keys().copied().collect()
    }

    pub fn ids(&self) -> Vec<JobId> {
        self.known.iter().copied().collect()
    }

    /// 16 kHz mono samples. While still recording: everything up to the last whole second.
    pub fn load(&self, id: JobId) -> Result<Vec<i16>> {
        opus::decode(&self.read(id)?)
    }

    /// The file for upload or playback, always properly closed even when the recording was cut off by a crash.
    pub fn ogg_bytes(&self, id: JobId) -> Result<Vec<u8>> {
        let bytes = self.read(id)?;
        if opus::is_complete(&bytes) {
            Ok(bytes)
        } else {
            opus::repair(&bytes)
        }
    }

    /// Length in seconds.
    pub fn secs(&self, id: JobId) -> Result<f32> {
        opus::duration(&self.read(id)?)
    }

    pub fn delete(&mut self, id: JobId) -> Result<()> {
        self.recording.remove(&id);
        remove_if_there(&self.path(id))?;
        self.known.remove(&id);
        Ok(())
    }

    /// Finished recordings, for the retention rules.
    pub fn saved_files(&self) -> Vec<SavedFile> {
        let finished = self.known.iter().filter(|id| !self.is_recording(**id));
        finished.filter_map(|&id| self.saved_file(id)).collect()
    }

    pub fn saved_file(&self, id: JobId) -> Option<SavedFile> {
        let info = fs::metadata(self.path(id)).ok()?;
        Some(SavedFile { id, changed: unix_time(info.modified().ok()?), bytes: info.len() })
    }

    fn read(&self, id: JobId) -> Result<Vec<u8>> {
        if !self.has(id) {
            return Err(Error::NotFound);
        }
        Ok(read(&self.path(id))?)
    }

    fn path(&self, id: JobId) -> PathBuf {
        self.folder.join(format!("{id}.ogg"))
    }
}

impl Recording {
    fn write_pages(&mut self) -> Result<()> {
        let pages = self.encoder.take_pages();
        if pages.is_empty() {
            return Ok(());
        }
        self.waiting.extend(pages);
        self.file.seek(SeekFrom::Start(self.written))?;
        self.file.write_all(&self.waiting)?;
        self.written += self.waiting.len() as u64;
        self.waiting.clear();
        self.unsynced += 1;
        if self.unsynced >= PAGES_PER_SYNC {
            self.unsynced = 0;
            self.file.sync_data()?;
        }
        Ok(())
    }
}

fn job_id(path: &Path) -> Option<JobId> {
    if path.extension()? != "ogg" {
        return None;
    }
    path.file_stem()?.to_str()?.parse().ok().filter(|id| (1..MAX_ID).contains(id))
}

/// Which recordings may go: older than `days`, then the oldest ones until the rest fits in `max_bytes`.
/// Speech that never became text (`undelivered`) ignores the age limit and is given up last (R15).
pub fn expired(
    mut files: Vec<SavedFile>,
    undelivered: &HashSet<JobId>,
    now: f64,
    days: u32,
    max_bytes: u64,
) -> Vec<JobId> {
    let oldest_allowed = now - f64::from(days) * 86_400.0;
    files.sort_by(|a, b| {
        let key = |f: &SavedFile| (undelivered.contains(&f.id), f.changed);
        key(a).0.cmp(&key(b).0).then(key(a).1.total_cmp(&key(b).1))
    });
    let mut total: u64 = files.iter().map(|f| f.bytes).sum();
    let mut gone = Vec::new();
    for file in files {
        let too_old = file.changed < oldest_allowed && !undelivered.contains(&file.id);
        if too_old || total > max_bytes {
            total -= file.bytes;
            gone.push(file.id);
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testing::{speech, TempDir};
    use crate::types::FRAME_SAMPLES;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    fn record(store: &mut AudioStore, id: JobId, pcm: &[i16]) {
        store.start(id).unwrap();
        for frame in pcm.chunks(FRAME_SAMPLES) {
            store.append(id, frame).unwrap();
        }
    }

    #[test]
    fn records_plays_back_and_deletes() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(&dir.join("audio")).unwrap();
        let pcm = speech(2.7);
        record(&mut store, 5, &pcm);
        assert!(store.is_recording(5));
        assert_eq!(store.finish(5).unwrap(), 2.7);
        assert!(!store.is_recording(5));
        assert_eq!(store.load(5).unwrap().len(), pcm.len());
        assert_eq!(store.secs(5).unwrap(), 2.7);
        assert!(opus::is_complete(&store.ogg_bytes(5).unwrap()));

        let again = AudioStore::open(&dir.join("audio")).unwrap();
        assert!(again.has(5));

        store.delete(5).unwrap();
        store.delete(5).unwrap();
        assert!(!store.has(5));
        assert!(matches!(store.load(5), Err(Error::NotFound)));
        assert!(!dir.join("audio/5.ogg").exists());
    }

    #[test]
    fn closing_keeps_what_was_heard_and_nothing_else() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(dir.path()).unwrap();
        // The microphone broke half-way.
        record(&mut store, 1, &speech(0.4));
        // It never opened.
        store.start(2).unwrap();
        // The press was a shortcut, so the recording was deleted.
        record(&mut store, 3, &speech(0.4));
        store.delete(3).unwrap();
        for id in [1, 2, 3, 1] {
            store.close(id).unwrap();
        }
        assert_eq!((store.ids(), store.recording_ids().len()), (vec![1], 0));
        assert_eq!(store.secs(1).unwrap(), 0.4);
        assert!(!dir.join("2.ogg").exists() && !dir.join("3.ogg").exists());
    }

    #[test]
    fn a_running_recording_can_already_be_read_and_uploaded() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(dir.path()).unwrap();
        record(&mut store, 1, &speech(3.5));
        assert_eq!(store.load(1).unwrap().len(), 3 * 16_000 - 104);
        assert!(opus::is_complete(&store.ogg_bytes(1).unwrap()));
        store.append(1, &speech(0.5)).unwrap();
        assert_eq!(store.finish(1).unwrap(), 4.0);
    }

    #[test]
    fn two_recordings_at_once_do_not_mix_r27() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(dir.path()).unwrap();
        store.start(1).unwrap();
        store.start(2).unwrap();
        store.append(1, &speech(1.0)).unwrap();
        store.append(2, &speech(2.0)).unwrap();
        assert_eq!(store.finish(1).unwrap(), 1.0);
        assert_eq!(store.finish(2).unwrap(), 2.0);
        assert_eq!((store.secs(1).unwrap(), store.secs(2).unwrap()), (1.0, 2.0));
    }

    #[test]
    fn never_records_over_an_existing_file() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(dir.path()).unwrap();
        record(&mut store, 1, &speech(1.0));
        store.finish(1).unwrap();
        assert!(store.start(1).is_err());
        assert_eq!(store.secs(1).unwrap(), 1.0);
    }

    #[test]
    fn unknown_jobs_are_errors_not_panics() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(dir.path()).unwrap();
        assert!(matches!(store.append(9, &[0; 320]), Err(Error::NotFound)));
        assert!(matches!(store.finish(9), Err(Error::NotFound)));
        assert!(matches!(store.ogg_bytes(9), Err(Error::NotFound)));
        store.delete(9).unwrap();
    }

    #[test]
    fn foreign_files_in_the_folder_are_ignored() {
        let dir = TempDir::new();
        for name in ["notes.txt", "x.ogg", "-3.ogg", "7.ogg.tmp", "99999999999999999999999.ogg", "18446744073709551615.ogg", "0.ogg", "8.ogg"] {
            std::fs::write(dir.join(name), b"?").unwrap();
        }
        assert_eq!(AudioStore::open(dir.path()).unwrap().ids(), [8]);
    }

    #[test]
    fn a_folder_deleted_behind_our_back_is_made_again() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(&dir.join("audio")).unwrap();
        std::fs::remove_dir_all(dir.join("audio")).unwrap();
        record(&mut store, 1, &speech(1.0));
        assert_eq!(store.finish(1).unwrap(), 1.0);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_full_disk_loses_nothing_once_there_is_room_again() {
        let dir = TempDir::new();
        let mut store = AudioStore::open(dir.path()).unwrap();
        let pcm = speech(6.0);
        record(&mut store, 1, &pcm[..32_000]);
        // /dev/full accepts seeks and refuses every write, like a full disk.
        let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let recording = store.recording.get_mut(&1).unwrap();
        let real = std::mem::replace(&mut recording.file, full);
        assert!(store.append(1, &pcm[32_000..64_000]).is_err());
        store.recording.get_mut(&1).unwrap().file = real;
        store.append(1, &pcm[64_000..]).unwrap();
        assert_eq!(store.finish(1).unwrap(), 6.0);
        assert_eq!(opus::decode(&store.ogg_bytes(1).unwrap()).unwrap(), opus::decode(&opus::encode(&pcm).unwrap()).unwrap());
    }

    const CHILD: &str = "KALAM_TEST_RECORD_INTO";

    /// Not a test by itself: the process that gets killed below.
    #[test]
    fn child_that_records_until_it_is_killed() {
        let Ok(folder) = std::env::var(CHILD) else { return };
        let mut store = AudioStore::open(Path::new(&folder)).unwrap();
        let pcm = speech(60.0);
        store.start(1).unwrap();
        for (index, frame) in pcm.chunks(FRAME_SAMPLES).enumerate() {
            store.append(1, frame).unwrap();
            // Tells the parent how much was handed over; the real recorder would be one frame per 20 ms.
            std::fs::write(Path::new(&folder).join("frames"), (index + 1).to_string()).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn killed_while_recording_loses_at_most_the_last_second_r15() {
        let dir = TempDir::new();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["child_that_records_until_it_is_killed", "--nocapture"])
            .env(CHILD, dir.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let frames = || std::fs::read_to_string(dir.join("frames")).ok()?.parse::<usize>().ok();
        for _ in 0..2_000 {
            if frames().unwrap_or(0) > 330 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        child.kill().unwrap(); // SIGKILL: no destructor, no flush
        child.wait().unwrap();
        let handed_over = frames().unwrap_or(330) as f32 * 0.02;

        let store = AudioStore::open(dir.path()).unwrap();
        let kept = store.load(1).unwrap().len() as f32 / 16_000.0;
        assert!(kept > 5.0, "only {kept} s kept");
        assert!(handed_over - kept < 1.05, "{handed_over} s recorded, {kept} s kept");
        let upload = store.ogg_bytes(1).unwrap();
        assert!(opus::is_complete(&upload));
        assert_eq!(opus::duration(&upload).unwrap(), kept);
    }

    fn file(id: JobId, days_old: f64, bytes: u64) -> SavedFile {
        SavedFile { id, changed: 1e9 - days_old * 86_400.0, bytes }
    }

    #[test]
    fn retention_by_age_spares_speech_that_never_became_text_r15() {
        let files = vec![file(1, 30.0, 10), file(2, 8.0, 10), file(3, 6.9, 10), file(4, -1.0, 10)];
        let undelivered = HashSet::from([1]);
        assert_eq!(expired(files.clone(), &undelivered, 1e9, 7, 1_000), [2]);
        assert_eq!(expired(files, &undelivered, 1e9, 0, 1_000), [2, 3]);
    }

    #[test]
    fn retention_by_size_drops_the_oldest_delivered_first() {
        let files = vec![file(1, 3.0, 40), file(2, 2.0, 40), file(3, 1.0, 40), file(4, 5.0, 40)];
        let undelivered = HashSet::from([4]);
        assert_eq!(expired(files.clone(), &undelivered, 1e9, 7, 160), [] as [JobId; 0]);
        assert_eq!(expired(files.clone(), &undelivered, 1e9, 7, 159), [1]);
        assert_eq!(expired(files.clone(), &undelivered, 1e9, 7, 80), [1, 2]);
        assert_eq!(expired(files, &undelivered, 1e9, 7, 0), [1, 2, 3, 4]);
    }
}
