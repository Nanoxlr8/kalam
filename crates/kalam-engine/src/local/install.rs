//! Gets the model and its runtime onto this PC, from the projects' own releases and nowhere else.
//!
//! Every download is pinned by size and SHA-256. It is written to a `.part` file, so it continues where it stopped even
//! after a restart, and unpacked at the same time into a folder of its own. That folder takes its final name only after
//! the hashes are right and the helper could load the model from it.
use super::model::{DECODER, ENCODER, RUNTIME, TOKENS};
use super::process::{HelperEvent, Process};
use super::wire::{FromHelper, Problem};
use super::{os, LocalConfig};
use crate::LocalModelState;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const INSTALLED: &str = "cohere-nano-2.0-int8";
const STAGING: &str = "new";
const REPLACED: &str = "old";
const DOWNLOADS: &str = "download";
/// Written last; lists every file with its size.
const MARKER: &str = "complete.json";

/// Kept free on the disk after everything is in place.
const SPARE_DISK: u64 = 200_000_000;
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// A connection that delivers nothing for this long is dead.
const READ_LIMIT: Duration = Duration::from_secs(30);
/// Waits between attempts that brought nothing new. After the last one we give up and keep what we have.
const RETRY_AFTER: [u64; 7] = [1, 2, 4, 8, 15, 30, 60];
/// Loading the model once, right after the download.
const TRIAL_LIMIT: Duration = Duration::from_secs(120);

pub struct Source {
    /// Below `Endpoints::downloads_https`.
    path: &'static str,
    /// Where our bytes start in that file; they are `size` long.
    offset: u64,
    size: u64,
    sha256: &'static str,
    pack: Pack,
}

enum Pack {
    TarBz2(&'static [Wanted]),
    /// One file, packed the way zip archives do it. Fetching only its part of the archive saves 90 MB.
    Deflate(Wanted),
}

struct Wanted {
    name: &'static str,
    size: u64,
}

const MODEL: Source = Source {
    path: "k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-cohere-transcribe-2.0-nano-int8.tar.bz2",
    offset: 0,
    size: 515_904_224,
    sha256: "9ebcb7a6e2717f685111d515e39e872bc54e9c2bd45c2b16a52e8b619b9cafb3",
    pack: Pack::TarBz2(&[
        Wanted { name: ENCODER, size: 754_558_826 },
        Wanted { name: DECODER, size: 199_935_724 },
        Wanted { name: TOKENS, size: 207_432 },
    ]),
};

/// Microsoft's own build. Needs the Visual C++ runtime 14.40 or newer, which most PCs have but Windows does not include.
const RUNTIME_MICROSOFT: Source = Source {
    path: "microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip",
    offset: 237_627,
    size: 7_019_906,
    sha256: "464ab4d58aa4a144e82a6f88eed051c79b4c58d0b87556f31fa9390633770643",
    pack: Pack::Deflate(Wanted { name: RUNTIME, size: 20_602_168 }),
};

/// The model project's own build of the same library, which needs nothing else. Only for PCs where the first one fails.
const RUNTIME_STANDALONE: Source = Source {
    path: "k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MT-Release-lib.tar.bz2",
    offset: 0,
    size: 8_720_908,
    sha256: "895a0160132486804490370626028fc97eac9c2fa3fcf6284b838ebbe4d15050",
    pack: Pack::TarBz2(&[Wanted { name: RUNTIME, size: 17_799_168 }]),
};

/// What to install, in this order, and what to put in its place if the helper cannot work with it.
struct Plan {
    sources: &'static [Source],
    second_choice: Option<&'static Source>,
}

const PLAN: Plan = Plan { sources: &[RUNTIME_MICROSOFT, MODEL], second_choice: Some(&RUNTIME_STANDALONE) };

impl Source {
    fn unpacked(&self) -> u64 {
        match &self.pack {
            Pack::TarBz2(files) => files.iter().map(|f| f.size).sum(),
            Pack::Deflate(file) => file.size,
        }
    }
}

pub fn model_dir(dir: &Path) -> PathBuf {
    dir.join(INSTALLED)
}

/// Looks at names and sizes only. A file damaged later shows when the helper loads it.
pub fn state(dir: &Path) -> LocalModelState {
    let model = model_dir(dir);
    let complete = fs::read(model.join(MARKER))
        .ok()
        .and_then(|marker| serde_json::from_slice::<BTreeMap<String, u64>>(&marker).ok())
        .is_some_and(|files| files.iter().all(|(f, size)| fs::metadata(model.join(f)).is_ok_and(|m| m.len() == *size)));
    if complete {
        LocalModelState::Ready
    } else {
        let bytes: u64 = PLAN.sources.iter().map(|s| s.size).sum();
        LocalModelState::NotInstalled { download_mb: (bytes / 1_000_000) as u32 }
    }
}

/// Deletes everything this module ever wrote, and nothing else.
pub fn remove(dir: &Path) -> io::Result<()> {
    // The marker goes first: a half-deleted model must never look complete.
    delete_file(&model_dir(dir).join(MARKER))?;
    for folder in [INSTALLED, STAGING, REPLACED, DOWNLOADS] {
        delete_folder(&dir.join(folder))?;
    }
    // Only when it is empty now.
    let _ = fs::remove_dir(dir);
    Ok(())
}

pub enum Event {
    Progress(f32),
    /// The error is for the user.
    Ended(Result<(), String>),
}

/// A running installation.
pub struct Installer {
    cancel: Arc<Cancel>,
}

#[derive(Default)]
struct Cancel {
    flag: AtomicBool,
    notify: Notify,
}

impl Cancel {
    fn is_set(&self) -> bool {
        self.flag.load(SeqCst)
    }

    fn check(&self) -> Result<(), String> {
        if self.is_set() { Err("Cancelled".into()) } else { Ok(()) }
    }
}

impl Installer {
    pub fn start(config: &LocalConfig, tell: impl Fn(Event) + Send + 'static) -> io::Result<Installer> {
        let cancel = Arc::new(Cancel::default());
        let (stop, config) = (cancel.clone(), config.clone());
        thread::Builder::new().name("kalam-local-install".into()).spawn(move || {
            let job = Job { dir: &config.dir, base: &config.downloads_https, plan: &PLAN, cancel: &stop, tell: &tell };
            let result = job.run(&|dir| trial(&config, dir, &stop));
            if result.is_err() {
                // What was unpacked is worthless; what was downloaded is kept for the next attempt.
                let _ = delete_folder(&config.dir.join(STAGING));
            }
            tell(Event::Ended(result));
        })?;
        Ok(Installer { cancel })
    }

    /// Takes effect within a fraction of a second; `Event::Ended` still comes.
    pub fn cancel(&self) {
        self.cancel.flag.store(true, SeqCst);
        self.cancel.notify.notify_one();
    }
}

/// Does the model load on this PC?
fn trial(config: &LocalConfig, dir: &Path, cancel: &Cancel) -> Result<(), String> {
    let program = config.helper_program().map_err(|e| e.to_string())?;
    let (tell, events) = channel();
    let helper = Process::start(&program, dir.to_path_buf(), move |event| {
        let _ = tell.send(event);
    })
    .map_err(|e| format!("cannot start the helper: {e}"))?;
    let result = trial_result(&events, cancel);
    // The folder cannot be renamed while the helper has files in it open.
    helper.end(Duration::from_secs(5));
    result
}

fn trial_result(events: &Receiver<HelperEvent>, cancel: &Cancel) -> Result<(), String> {
    let deadline = Instant::now() + TRIAL_LIMIT;
    loop {
        cancel.check()?;
        match events.recv_timeout(Duration::from_millis(100)) {
            Ok(HelperEvent::Said(FromHelper::Ready { .. })) => return Ok(()),
            // Too little memory right now says nothing about the files.
            Ok(HelperEvent::Said(FromHelper::Fatal { problem: Problem::Memory, .. })) => return Ok(()),
            Ok(HelperEvent::Said(FromHelper::Fatal { message, .. })) | Ok(HelperEvent::Gone(message)) => return Err(message),
            Ok(HelperEvent::Said(_)) => {}
            Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(_) => return Err("loading the model took too long".into()),
        }
    }
}

struct Job<'a> {
    dir: &'a Path,
    base: &'a str,
    plan: &'a Plan,
    cancel: &'a Cancel,
    tell: &'a dyn Fn(Event),
}

impl Job<'_> {
    fn run(&self, trial: &dyn Fn(&Path) -> Result<(), String>) -> Result<(), String> {
        let staging = self.dir.join(STAGING);
        fs::create_dir_all(self.dir.join(DOWNLOADS)).map_err(disk)?;
        delete_folder(&staging).map_err(disk)?;
        self.check_space(self.plan.sources)?;
        fs::create_dir_all(&staging).map_err(disk)?;

        let total: u64 = self.plan.sources.iter().map(|s| s.size).sum();
        let mut before = 0;
        for source in self.plan.sources {
            self.get(source, &staging, &|bytes| (before + bytes) as f32 / total as f32)?;
            before += source.size;
        }
        if let Err(why) = trial(&staging) {
            self.cancel.check()?;
            let Some(other) = self.plan.second_choice else { return Err(why) };
            self.check_space(std::slice::from_ref(other))?;
            self.get(other, &staging, &|_| 1.0)?;
            trial(&staging)?;
        }
        self.cancel.check()?;
        self.put_in_place(&staging).map_err(disk)
    }

    fn part_file(&self, source: &Source) -> PathBuf {
        self.dir.join(DOWNLOADS).join(format!("{}.part", &source.sha256[..16]))
    }

    fn check_space(&self, sources: &[Source]) -> Result<(), String> {
        let missing = |s: &Source| s.size - fs::metadata(self.part_file(s)).map_or(0, |m| m.len().min(s.size));
        let needed = sources.iter().map(|s| missing(s) + s.unpacked()).sum::<u64>() + SPARE_DISK;
        match os::free_disk(self.dir) {
            Some(free) if free < needed => Err(format!(
                "The offline engine needs {:.1} GB of free disk space, and only {:.1} GB is free.",
                needed as f64 / 1e9,
                free as f64 / 1e9
            )),
            _ => Ok(()),
        }
    }

    /// Downloads and unpacks one source. A wrong hash gets one fresh start: a resumed file may have been damaged.
    fn get(&self, source: &Source, into: &Path, share: &dyn Fn(u64) -> f32) -> Result<(), String> {
        let part = self.part_file(source);
        match self.try_get(source, &part, into, share)? {
            Outcome::Good => return Ok(()),
            Outcome::Damaged => delete_file(&part).map_err(disk)?,
        }
        match self.try_get(source, &part, into, share)? {
            Outcome::Good => Ok(()),
            Outcome::Damaged => {
                delete_file(&part).map_err(disk)?;
                Err("The download arrived damaged twice. Try again later or from another network.".into())
            }
        }
    }

    fn try_get(&self, source: &Source, part: &Path, into: &Path, share: &dyn Fn(u64) -> f32) -> Result<Outcome, String> {
        if fs::metadata(part).is_ok_and(|m| m.len() > source.size) {
            delete_file(part).map_err(disk)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(part).map_err(disk)?;
        let have = file.metadata().map_err(disk)?.len();
        let feed = Feed::new(have, self.cancel);
        thread::scope(|scope| {
            let reader = FeedReader { feed: &feed, file: File::open(part).map_err(disk)?, at: 0, size: source.size, hash: Sha256::new() };
            let unpacker = scope.spawn(|| {
                let result = unpack(source, reader, into);
                if result.is_err() {
                    feed.reader_gone.notify_one();
                }
                result
            });
            // Whatever happens in `fetch`, the other thread must not wait for ever.
            let _end = EndFeed(&feed);
            let fetched = self.fetch(source, file, have, &feed, share);
            feed.end(fetched.is_ok() && !self.cancel.is_set());
            let unpacked = unpacker.join().unwrap_or(Err(Unpack::Damaged));
            self.cancel.check()?;
            match unpacked {
                // The disk is the one thing that a new download cannot help with.
                Err(Unpack::Disk(e)) => Err(disk(e)),
                Ok(()) => fetched.map(|()| Outcome::Good),
                Err(Unpack::Damaged) => fetched.map(|()| Outcome::Damaged),
            }
        })
    }

    /// Appends the missing bytes to the part file, over as many connections as it takes.
    fn fetch(&self, source: &Source, mut file: File, mut have: u64, feed: &Feed<'_>, share: &dyn Fn(u64) -> f32) -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let result = runtime.block_on(async {
            let client = reqwest::Client::builder()
                .user_agent("Kalam")
                .https_only(self.base.starts_with("https://"))
                .connect_timeout(CONNECT_LIMIT)
                .read_timeout(READ_LIMIT)
                .build()
                .map_err(|e| e.to_string())?;
            let mut waits = RETRY_AFTER.iter();
            let mut shown = Instant::now();
            let mut progress = |bytes| {
                if shown.elapsed() > Duration::from_millis(300) {
                    shown = Instant::now();
                    (self.tell)(Event::Progress(share(bytes) * 100.0));
                }
            };
            (self.tell)(Event::Progress(share(have) * 100.0));
            while have < source.size {
                let had = have;
                let connection = self.connection(&client, source, &mut file, &mut have, feed, &mut progress);
                let result = tokio::select! {
                    result = connection => result,
                    // What we have is damaged or cannot be unpacked: more of it is of no use.
                    () = feed.reader_gone.notified() => return Ok(()),
                    () = self.cancel.notify.notified() => Err(Trouble::Final("Cancelled".into())),
                };
                self.cancel.check()?;
                match result {
                    Ok(()) => {}
                    Err(Trouble::Final(message)) => return Err(message),
                    Err(Trouble::Passing(message)) => {
                        if have > had {
                            waits = RETRY_AFTER.iter();
                        }
                        let Some(wait) = waits.next() else { return Err(message) };
                        tokio::select! {
                            () = tokio::time::sleep(Duration::from_secs(*wait)) => {}
                            () = self.cancel.notify.notified() => {}
                        }
                        self.cancel.check()?;
                    }
                }
            }
            (self.tell)(Event::Progress(share(have) * 100.0));
            Ok(())
        });
        // Dropping it would wait for a name lookup that is under way, which can take long without a network.
        runtime.shutdown_background();
        result
    }

    /// One request. Everything it brought counts, however it ends.
    async fn connection(
        &self,
        client: &reqwest::Client,
        source: &Source,
        file: &mut File,
        have: &mut u64,
        feed: &Feed<'_>,
        progress: &mut dyn FnMut(u64),
    ) -> Result<(), Trouble> {
        let offline = |_: reqwest::Error| {
            Trouble::Passing("The download stopped: no connection. It will continue from here next time.".into())
        };
        let from = source.offset + *have;
        let range = format!("bytes={from}-{}", source.offset + source.size - 1);
        let url = format!("{}/{}", self.base, source.path);
        let answer = client.get(url).header("Range", range).send().await.map_err(offline)?;
        let status = answer.status().as_u16();
        // A server or proxy that ignores ranges sends everything from the start.
        let mut skip = match status {
            206 => 0,
            200 => from,
            408 | 429 | 500.. => {
                return Err(Trouble::Passing(format!("The download server is busy (error {status}). Try again later.")))
            }
            _ => return Err(Trouble::Final(format!("The download server refused (error {status})."))),
        };
        let mut body = answer.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(offline)?;
            let skipped = skip.min(chunk.len() as u64);
            skip -= skipped;
            let wanted = (chunk.len() as u64 - skipped).min(source.size - *have);
            let chunk = &chunk[skipped as usize..(skipped + wanted) as usize];
            file.write_all(chunk).map_err(|e| Trouble::Final(disk(e)))?;
            *have += wanted;
            feed.advance(*have);
            progress(*have);
            if *have == source.size {
                return Ok(());
            }
        }
        Err(Trouble::Passing("The download server closed the connection too early. Try again later.".into()))
    }

    fn put_in_place(&self, staging: &Path) -> io::Result<()> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(staging)? {
            let entry = entry?;
            // Not `entry.metadata()`: Windows may list an old size for a file written a moment ago.
            files.insert(entry.file_name().to_string_lossy().into_owned(), fs::metadata(entry.path())?.len());
        }
        let mut marker = File::create(staging.join(MARKER))?;
        marker.write_all(&serde_json::to_vec(&files)?)?;
        marker.sync_all()?;
        drop(marker);
        let (place, old) = (model_dir(self.dir), self.dir.join(REPLACED));
        delete_folder(&old)?;
        if place.exists() {
            patiently(|| fs::rename(&place, &old))?;
        }
        patiently(|| fs::rename(staging, &place))?;
        // Left-overs cost space but do no harm; the next `remove` gets them too.
        let _ = delete_folder(&old);
        let _ = delete_folder(&self.dir.join(DOWNLOADS));
        Ok(())
    }
}

enum Outcome {
    Good,
    Damaged,
}

enum Trouble {
    /// Worth another attempt.
    Passing(String),
    Final(String),
}

/// How much of the part file is there, for the thread that unpacks it at the same time.
struct Feed<'a> {
    state: Mutex<FeedState>,
    news: Condvar,
    /// Unpacking failed.
    reader_gone: Notify,
    cancel: &'a Cancel,
}

struct FeedState {
    bytes: u64,
    /// Some(true) = everything arrived, Some(false) = nothing more will come.
    ended: Option<bool>,
}

impl Feed<'_> {
    fn new(bytes: u64, cancel: &Cancel) -> Feed<'_> {
        let state = Mutex::new(FeedState { bytes, ended: None });
        Feed { state, news: Condvar::new(), reader_gone: Notify::new(), cancel }
    }

    fn change(&self, change: impl FnOnce(&mut FeedState)) {
        change(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner));
        self.news.notify_all();
    }

    fn advance(&self, bytes: u64) {
        self.change(|s| s.bytes = bytes);
    }

    fn end(&self, complete: bool) {
        self.change(|s| s.ended = Some(complete));
    }

    /// Waits until there is more than `at`, and returns how much there is.
    fn wait_beyond(&self, at: u64) -> io::Result<u64> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match state.ended {
                Some(false) => return Err(ErrorKind::ConnectionAborted.into()),
                _ if state.bytes > at => return Ok(state.bytes),
                Some(true) => return Ok(state.bytes),
                None => state = self.news.wait(state).unwrap_or_else(PoisonError::into_inner),
            }
        }
    }
}

struct EndFeed<'a>(&'a Feed<'a>);

impl Drop for EndFeed<'_> {
    fn drop(&mut self) {
        self.0.change(|s| s.ended = s.ended.or(Some(false)));
    }
}

/// Reads the part file while it grows, and hashes it on the way.
struct FeedReader<'a> {
    feed: &'a Feed<'a>,
    file: File,
    at: u64,
    size: u64,
    hash: Sha256,
}

impl Read for FeedReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.at == self.size || buffer.is_empty() {
            return Ok(0);
        }
        if self.feed.cancel.is_set() {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        let there = self.feed.wait_beyond(self.at)?;
        let most = buffer.len().min((there - self.at) as usize);
        let n = self.file.read(&mut buffer[..most])?;
        self.hash.update(&buffer[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

enum Unpack {
    Damaged,
    Disk(io::Error),
}

fn unpack(source: &Source, reader: FeedReader, into: &Path) -> Result<(), Unpack> {
    let mut reader = BufReader::with_capacity(256 * 1024, reader);
    let unpacked = match &source.pack {
        Pack::TarBz2(files) => unpack_tar(&mut bzip2::bufread::MultiBzDecoder::new(&mut reader), files, into),
        Pack::Deflate(file) => unpack_deflate(&mut reader, file, into),
    };
    if let Err(e @ Unpack::Disk(_)) = unpacked {
        return Err(e);
    }
    // The hash covers every byte, also those behind the last file.
    io::copy(&mut reader, &mut io::sink()).map_err(|_| Unpack::Damaged)?;
    let hash: String = reader.into_inner().hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if hash != source.sha256 {
        return Err(Unpack::Damaged);
    }
    unpacked
}

/// Takes the wanted files out of a tar stream, whatever folder they are in.
fn unpack_tar(tar: &mut impl Read, wanted: &[Wanted], into: &Path) -> Result<(), Unpack> {
    let mut missing: Vec<&Wanted> = wanted.iter().collect();
    let mut header = [0u8; 512];
    while !missing.is_empty() {
        tar.read_exact(&mut header).map_err(|_| Unpack::Damaged)?;
        let name = header[..100].split(|&b| b == 0).next().unwrap_or_default();
        let name = name.rsplit(|&b| b == b'/').next().unwrap_or_default();
        let size = octal(&header[124..136]).ok_or(Unpack::Damaged)?;
        let regular = matches!(header[156], b'0' | 0);
        let padded = size.next_multiple_of(512);
        match missing.iter().position(|w| regular && w.name.as_bytes() == name && w.size == size) {
            Some(i) => {
                let file = missing.swap_remove(i);
                save(&mut tar.take(size), file, into)?;
                skip(tar, padded - size)?;
            }
            None => skip(tar, padded)?,
        }
    }
    Ok(())
}

fn skip(from: &mut impl Read, bytes: u64) -> Result<(), Unpack> {
    let skipped = io::copy(&mut from.take(bytes), &mut io::sink()).map_err(|_| Unpack::Damaged)?;
    if skipped == bytes { Ok(()) } else { Err(Unpack::Damaged) }
}

/// Tar numbers are octal text.
fn octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?.trim_matches(|c| c == '\0' || c == ' ');
    if text.is_empty() { Some(0) } else { u64::from_str_radix(text, 8).ok().filter(|&n| n < 1 << 40) }
}

fn unpack_deflate(from: &mut impl Read, file: &Wanted, into: &Path) -> Result<(), Unpack> {
    let mut packed = Vec::new();
    from.read_to_end(&mut packed).map_err(|_| Unpack::Damaged)?;
    let data = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, file.size as usize).map_err(|_| Unpack::Damaged)?;
    save(&mut &data[..], file, into)
}

fn save(from: &mut impl Read, file: &Wanted, into: &Path) -> Result<(), Unpack> {
    let mut out = File::create(into.join(file.name)).map_err(Unpack::Disk)?;
    let mut buffer = vec![0; 256 * 1024];
    let mut saved = 0;
    loop {
        let n = from.read(&mut buffer).map_err(|_| Unpack::Damaged)?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n]).map_err(Unpack::Disk)?;
        saved += n as u64;
    }
    if saved != file.size {
        return Err(Unpack::Damaged);
    }
    out.sync_all().map_err(Unpack::Disk)
}

/// For the user.
fn disk(error: io::Error) -> String {
    match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "The disk is full.".into(),
        _ => format!("Could not write to the disk: {error}"),
    }
}

/// Virus scanners hold new files open for a moment, and a helper that was just killed needs one to be gone.
fn patiently(mut action: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..40 {
        match action() {
            Err(e) if e.kind() != ErrorKind::NotFound => thread::sleep(Duration::from_millis(100)),
            other => return other,
        }
    }
    action()
}

fn delete_folder(folder: &Path) -> io::Result<()> {
    gone(patiently(|| fs::remove_dir_all(folder)))
}

fn delete_file(file: &Path) -> io::Result<()> {
    gone(patiently(|| fs::remove_file(file)))
}

fn gone(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicU32;

    /// What the server does wrong.
    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        /// Closes the first few connections after this many bytes.
        Breaks(usize, u32),
        /// Sends one wrong byte in the first answer.
        FlipsOnce,
        FlipsAlways,
        IgnoresRanges,
        Missing,
        BusyOnce,
        /// Sends a little and then nothing, but keeps the connection.
        Stalls,
    }

    struct Server {
        base: String,
        requests: Arc<AtomicU32>,
        sent: Arc<AtomicU32>,
    }

    fn serve(data: Vec<u8>, fault: Fault) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (requests, sent) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (count, bytes) = (requests.clone(), sent.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let number = count.fetch_add(1, SeqCst);
                let _ = answer(stream, &data, fault, number, &bytes);
            }
        });
        Server { base, requests, sent }
    }

    fn answer(mut stream: TcpStream, data: &[u8], fault: Fault, number: u32, sent: &AtomicU32) -> io::Result<()> {
        let mut request = vec![];
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            request.push(byte[0]);
        }
        let request = String::from_utf8_lossy(&request).to_lowercase();
        let range = request.split("range: bytes=").nth(1).unwrap().split("\r\n").next().unwrap();
        let (from, to) = range.split_once('-').unwrap();
        let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
        let mut body = data[from..=to].to_vec();
        let status = match fault {
            Fault::Missing => "404 Not Found",
            Fault::BusyOnce if number == 0 => "503 Busy",
            Fault::IgnoresRanges => {
                body = data.to_vec();
                "200 OK"
            }
            _ => "206 Partial Content",
        };
        if status.starts_with(['4', '5']) {
            body.clear();
        }
        if fault == Fault::FlipsAlways || fault == Fault::FlipsOnce && number == 0 {
            let middle = body.len() / 2;
            body[middle] ^= 1;
        }
        write!(stream, "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len())?;
        match fault {
            Fault::Breaks(after, times) if number < times => body.truncate(after),
            Fault::Stalls => body.truncate(1000),
            _ => {}
        }
        sent.fetch_add(body.len() as u32, SeqCst);
        stream.write_all(&body)?;
        if fault == Fault::Stalls {
            thread::sleep(Duration::from_secs(20));
        }
        Ok(())
    }

    fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = vec![];
        for (name, data) in files {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
            header[156] = if name.ends_with('/') { b'5' } else { b'0' };
            out.extend(header);
            out.extend(*data);
            out.resize(out.len().next_multiple_of(512), 0);
        }
        out.resize(out.len() + 1024, 0);
        out
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut x = 7u32;
        std::iter::repeat_with(|| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .take(len)
        .collect()
    }

    fn hash(data: &[u8]) -> &'static str {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect::<String>().leak()
    }

    const FOLDER: &str = "some-folder/";

    fn archive() -> (Vec<u8>, &'static Source) {
        let model = noise(400_000);
        let plain = tar(&[
            (FOLDER, b""),
            ("some-folder/README.md", b"not wanted"),
            ("some-folder/model.onnx", &model),
            ("some-folder/tokens.txt", b"a 1"),
        ]);
        let mut packer = bzip2::write::BzEncoder::new(vec![], bzip2::Compression::fast());
        packer.write_all(&plain).unwrap();
        let packed = packer.finish().unwrap();
        let wanted = vec![Wanted { name: "model.onnx", size: 400_000 }, Wanted { name: "tokens.txt", size: 3 }];
        let source = source(&packed, 0, packed.len(), Pack::TarBz2(wanted.leak()));
        (packed, source)
    }

    fn source(data: &[u8], offset: usize, size: usize, pack: Pack) -> &'static Source {
        let sha256 = hash(&data[offset..offset + size]);
        Box::leak(Box::new(Source { path: "x/y.bin", offset: offset as u64, size: size as u64, sha256, pack }))
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("kalam-install-{}-{}", std::process::id(), NEXT.fetch_add(1, SeqCst));
            Folder(std::env::temp_dir().join(name))
        }
        fn parts(&self) -> Vec<u64> {
            let Ok(entries) = fs::read_dir(self.0.join(DOWNLOADS)) else { return vec![] };
            entries.map(|e| fs::metadata(e.unwrap().path()).unwrap().len()).collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn install(folder: &Folder, server: &Server, source: &'static Source) -> Result<(), String> {
        install_with(folder, server, source, None, &|_| Ok(()), &Cancel::default())
    }

    fn install_with(
        folder: &Folder,
        server: &Server,
        source: &'static Source,
        second_choice: Option<&'static Source>,
        trial: &dyn Fn(&Path) -> Result<(), String>,
        cancel: &Cancel,
    ) -> Result<(), String> {
        let plan = Plan { sources: std::slice::from_ref(source), second_choice };
        Job { dir: &folder.0, base: &server.base, plan: &plan, cancel, tell: &|_| {} }.run(trial)
    }

    fn is_ready(folder: &Folder) -> bool {
        matches!(state(&folder.0), LocalModelState::Ready)
    }

    #[test]
    fn installs_and_removes() {
        let (data, source) = archive();
        let (folder, server) = (Folder::new(), serve(data, Fault::None));
        assert!(!is_ready(&folder));
        install(&folder, &server, source).unwrap();
        assert!(is_ready(&folder));
        assert_eq!(fs::read(model_dir(&folder.0).join("model.onnx")).unwrap(), noise(400_000));
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1, "no left-overs");
        // Again, over the old one.
        install(&folder, &server, source).unwrap();
        assert!(is_ready(&folder));
        fs::write(model_dir(&folder.0).join("tokens.txt"), "").unwrap();
        assert!(!is_ready(&folder), "a cut-off file shows");
        remove(&folder.0).unwrap();
        assert!(!folder.0.exists());
        remove(&folder.0).unwrap();
    }

    #[test]
    fn removing_leaves_foreign_files_alone() {
        let folder = Folder::new();
        fs::create_dir_all(folder.0.join(DOWNLOADS)).unwrap();
        fs::write(folder.0.join("history.db"), "x").unwrap();
        remove(&folder.0).unwrap();
        assert!(folder.0.join("history.db").exists() && !folder.0.join(DOWNLOADS).exists());
    }

    #[test]
    fn a_broken_connection_continues_where_it_stopped() {
        let (data, source) = archive();
        let size = data.len() as u32;
        let (folder, server) = (Folder::new(), serve(data, Fault::Breaks(150_000, 2)));
        install(&folder, &server, source).unwrap();
        assert_eq!(server.requests.load(SeqCst), 3);
        assert_eq!(server.sent.load(SeqCst), size, "no byte was fetched twice");
    }

    #[test]
    fn continues_after_a_restart_of_the_app() {
        let (data, source) = archive();
        let folder = Folder::new();
        let part = folder.0.join(DOWNLOADS).join(format!("{}.part", &source.sha256[..16]));
        fs::create_dir_all(part.parent().unwrap()).unwrap();
        fs::write(&part, &data[..300_000]).unwrap();
        let (size, server) = (data.len(), serve(data, Fault::None));
        install(&folder, &server, source).unwrap();
        assert_eq!(server.sent.load(SeqCst) as usize, size - 300_000);
    }

    #[test]
    fn damaged_bytes_get_one_fresh_start() {
        let (data, source) = archive();
        let (folder, server) = (Folder::new(), serve(data, Fault::FlipsOnce));
        install(&folder, &server, source).unwrap();
        assert!(is_ready(&folder));
    }

    #[test]
    fn a_download_that_stays_damaged_is_never_installed() {
        let (data, source) = archive();
        let (folder, server) = (Folder::new(), serve(data, Fault::FlipsAlways));
        let error = install(&folder, &server, source).unwrap_err();
        assert!(error.contains("damaged"), "{error}");
        assert!(!is_ready(&folder) && folder.parts().is_empty());
    }

    #[test]
    fn servers_that_ignore_ranges_or_are_busy_still_work() {
        for fault in [Fault::IgnoresRanges, Fault::BusyOnce] {
            let (data, source) = archive();
            let (folder, server) = (Folder::new(), serve(data, fault));
            install(&folder, &server, source).unwrap();
            assert!(is_ready(&folder));
        }
    }

    #[test]
    fn a_missing_file_fails_at_once() {
        let (data, source) = archive();
        let (folder, server) = (Folder::new(), serve(data, Fault::Missing));
        assert!(install(&folder, &server, source).unwrap_err().contains("404"));
        assert_eq!(server.requests.load(SeqCst), 1);
    }

    #[test]
    fn one_file_out_of_the_middle_of_a_zip() {
        let file = noise(50_000);
        let packed = miniz_oxide::deflate::compress_to_vec(&file, 6);
        let zip = [noise(777), packed.clone(), noise(5_000)].concat();
        for fault in [Fault::None, Fault::IgnoresRanges] {
            let source = source(&zip, 777, packed.len(), Pack::Deflate(Wanted { name: "lib.dll", size: 50_000 }));
            let (folder, server) = (Folder::new(), serve(zip.clone(), fault));
            install(&folder, &server, source).unwrap();
            assert_eq!(fs::read(model_dir(&folder.0).join("lib.dll")).unwrap(), file);
        }
    }

    #[test]
    fn cancelling_is_quick_and_keeps_what_came() {
        let (data, source) = archive();
        let (folder, server) = (Folder::new(), serve(data, Fault::Stalls));
        let cancel = Cancel::default();
        let started = Mutex::new(Instant::now());
        thread::scope(|scope| {
            scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(15);
                while folder.parts() != [1000] && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                *started.lock().unwrap() = Instant::now();
                cancel.flag.store(true, SeqCst);
                cancel.notify.notify_one();
            });
            install_with(&folder, &server, source, None, &|_| Ok(()), &cancel).unwrap_err();
        });
        assert!(started.lock().unwrap().elapsed() < Duration::from_secs(2));
        assert_eq!(folder.parts(), [1000]);
    }

    #[test]
    fn the_second_runtime_replaces_one_that_does_not_load() {
        let (data, source) = archive();
        let (folder, server) = (Folder::new(), serve(data, Fault::None));
        let trials = std::cell::RefCell::new(0);
        let trial = |_: &Path| {
            *trials.borrow_mut() += 1;
            if *trials.borrow() == 1 { Err("no such module".to_string()) } else { Ok(()) }
        };
        install_with(&folder, &server, source, Some(source), &trial, &Cancel::default()).unwrap();
        assert!(is_ready(&folder));
        let nothing_works = |_: &Path| Err("broken".to_string());
        let (folder, cancel) = (Folder::new(), Cancel::default());
        install_with(&folder, &server, source, Some(source), &nothing_works, &cancel).unwrap_err();
        assert!(!is_ready(&folder));
    }

    #[test]
    fn too_little_space_is_said_before_downloading() {
        let (data, small) = archive();
        let huge = Wanted { name: "model.onnx", size: 1 << 50 };
        let source = Box::leak(Box::new(Source { pack: Pack::TarBz2(vec![huge].leak()), ..*small }));
        let (folder, server) = (Folder::new(), serve(data, Fault::None));
        let error = install(&folder, &server, source).unwrap_err();
        assert!(error.contains("GB of free disk space"), "{error}");
        assert_eq!(server.requests.load(SeqCst), 0);
    }

    #[test]
    fn a_disk_that_fills_up_is_said_so() {
        assert_eq!(disk(ErrorKind::StorageFull.into()), "The disk is full.");
        let into = Path::new("/dev");
        if into.join("full").exists() {
            // Every write to this device fails like a full disk.
            let full = Wanted { name: "full", size: 3 };
            assert!(matches!(save(&mut &b"abc"[..], &full, into), Err(Unpack::Disk(e)) if e.kind() == ErrorKind::StorageFull));
        }
    }

    #[test]
    fn every_pinned_hash_looks_like_one() {
        for source in PLAN.sources.iter().chain(PLAN.second_choice) {
            assert!(source.sha256.len() == 64 && source.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", source.path);
        }
    }

    #[test]
    fn garbage_archives_are_refused() {
        let folder = Folder::new();
        fs::create_dir_all(&folder.0).unwrap();
        let wanted = [Wanted { name: "a", size: 3 }];
        for bytes in [vec![], vec![0; 10_000], noise(10_000), tar(&[("x/a", b"wrong size")]), tar(&[("a", b"abc")])[..514].to_vec()] {
            assert!(matches!(unpack_tar(&mut &bytes[..], &wanted, &folder.0), Err(Unpack::Damaged)));
        }
    }
}
