//! Safe file replacement: after a crash or a power cut the old or the new content is there, never half of it.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Antivirus and OneDrive hold a file open for a moment right after it changes, which makes the swap fail.
const SWAP_TRIES: u32 = 10;
const SWAP_WAIT: Duration = Duration::from_millis(30);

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
    let mut tries = 1;
    loop {
        match fs::rename(temp, path) {
            Err(_) if tries < SWAP_TRIES => {
                tries += 1;
                std::thread::sleep(SWAP_WAIT);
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
