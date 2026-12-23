//! Safe file replacement: after a crash or a power cut the old or the new content is there, never half of it.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Antivirus and OneDrive hold a file for a moment after it changes; reading or replacing it fails until they let go.
const TRIES: u32 = 10;
const WAIT: Duration = Duration::from_millis(30);

/// `settings.json` + `bak` -> `settings.json.bak`, in the same folder.
pub fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let temp = sibling(path, "tmp");
    let done = write_synced(&temp, bytes).and_then(|()| swap_in(&temp, path));
    if done.is_err() {
        let _ = fs::remove_file(&temp);
    }
    done
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn swap_in(temp: &Path, path: &Path) -> io::Result<()> {
    patiently(|| fs::rename(temp, path))
}

/// The whole file. A missing one is reported at once, a busy one is worth a short wait: taking it for damaged would
/// throw away what the user saved.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    patiently(|| fs::read(path))
}

fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut tries = 1;
    loop {
        match action() {
            Err(e) if e.kind() != io::ErrorKind::NotFound && tries < TRIES => {
                tries += 1;
                std::thread::sleep(WAIT);
            }
            done => return done,
        }
    }
}

/// Removing something that is already gone is a success.
pub fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testing::TempDir;

    #[test]
    fn replaces_the_whole_file_and_leaves_no_temp_behind() {
        let dir = TempDir::new();
        let path = dir.join("deep/inside/a.json");
        write_atomic(&path, b"a much longer first version").unwrap();
        write_atomic(&path, b"short").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"short");
        assert!(!sibling(&path, "tmp").exists());
    }

    #[test]
    fn a_failed_swap_keeps_the_old_content_and_cleans_up() {
        let dir = TempDir::new();
        let path = dir.join("taken");
        fs::create_dir_all(path.join("folder in the way")).unwrap();
        assert!(write_atomic(&path, b"new").is_err());
        assert!(path.join("folder in the way").exists());
        assert!(!sibling(&path, "tmp").exists());
    }

    #[test]
    fn a_file_that_is_busy_for_a_moment_is_waited_for() {
        let mut calls = 0;
        let busy_twice = patiently(|| {
            calls += 1;
            if calls < 3 {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                Ok(calls)
            }
        });
        assert_eq!(busy_twice.unwrap(), 3);
        calls = 0;
        let missing: io::Result<()> = patiently(|| {
            calls += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        });
        assert!(missing.is_err() && calls == 1, "a missing file is no reason to wait");
        assert!(read(&std::env::temp_dir()).is_err(), "gives up in the end");
    }

    #[test]
    fn sibling_keeps_the_folder_and_the_full_name() {
        assert_eq!(sibling(Path::new("x/settings.json"), "bak"), Path::new("x/settings.json.bak"));
    }

    #[test]
    fn removing_twice_is_fine() {
        let dir = TempDir::new();
        let path = dir.join("a");
        fs::write(&path, b"1").unwrap();
        remove_if_there(&path).unwrap();
        remove_if_there(&path).unwrap();
    }
}
