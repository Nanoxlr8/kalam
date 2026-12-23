//! What the app and its helper say to each other: frames of a 4-byte length, one kind byte, and a body.
use super::LocalLang;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::PathBuf;

/// A longer frame means the other side is broken.
const MAX_FRAME: usize = 1 << 20;
const JSON: u8 = 0;
const AUDIO: u8 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToHelper {
    /// First message. Loads the model.
    Load { dir: PathBuf },
    /// `start` = samples of this job that an earlier helper already finished.
    Begin { job: u64, lang: LocalLang, live: bool, start: u64 },
    #[serde(skip)]
    Audio { job: u64, pcm: Vec<i16> },
    Finish { job: u64 },
    Cancel { job: u64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FromHelper {
    Ready { load_ms: f32, runtime: String },
    /// A phrase of this length is being decoded now.
    Working { secs: f32 },
    /// `end` = samples of the job that are now finished.
    Phrase { job: u64, text: String, end: u64, decode_ms: f32 },
    /// All phrases of a finished job are out.
    Done { job: u64 },
    /// Last words before the helper exits.
    Fatal { problem: Problem, message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    Memory,
    /// The files on disk cannot be used.
    Load,
    Decode,
}

pub fn write_audio(out: &mut impl Write, job: u64, pcm: &[i16]) -> io::Result<()> {
    let mut body = Vec::with_capacity(8 + pcm.len() * 2);
    body.extend(job.to_le_bytes());
    pcm.iter().for_each(|s| body.extend(s.to_le_bytes()));
    write_frame(out, AUDIO, &body)
}

pub fn write_message(out: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    write_frame(out, JSON, &serde_json::to_vec(message)?)
}

fn write_frame(out: &mut impl Write, kind: u8, body: &[u8]) -> io::Result<()> {
    out.write_all(&(body.len() as u32 + 1).to_le_bytes())?;
    out.write_all(&[kind])?;
    out.write_all(body)?;
    out.flush()
}

/// None when the other side closed its end between two frames.
pub fn read_from_helper(input: &mut impl Read) -> io::Result<Option<FromHelper>> {
    match read_frame(input)? {
        Some((JSON, body)) => json(&body).map(Some),
        Some(_) => Err(broken("unknown kind of frame")),
        None => Ok(None),
    }
}

/// None when the app closed its end or is gone.
pub fn read_from_app(input: &mut impl Read) -> io::Result<Option<ToHelper>> {
    match read_frame(input)? {
        Some((JSON, body)) => json(&body).map(Some),
        Some((AUDIO, body)) => {
            let (job, pcm) = body.split_first_chunk::<8>().ok_or_else(|| broken("short audio frame"))?;
            let pcm = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            Ok(Some(ToHelper::Audio { job: u64::from_le_bytes(*job), pcm }))
        }
        Some(_) => Err(broken("unknown kind of frame")),
        None => Ok(None),
    }
}

fn read_frame(input: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match input.read_exact(&mut head[..1]) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    input.read_exact(&mut head[1..])?;
    let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err(broken("impossible frame length"));
    }
    let mut body = vec![0; length - 1];
    input.read_exact(&mut body)?;
    Ok(Some((head[4], body)))
}

fn json<T: DeserializeOwned>(body: &[u8]) -> io::Result<T> {
    serde_json::from_slice(body).map_err(io::Error::from)
}

fn broken(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_survives_the_trip() {
        let mut bytes = vec![];
        let begin = ToHelper::Begin { job: u64::MAX, lang: LocalLang::Auto, live: true, start: 7 };
        write_message(&mut bytes, &begin).unwrap();
        write_audio(&mut bytes, 3, &[0, -1, i16::MIN, i16::MAX]).unwrap();
        write_audio(&mut bytes, 4, &[]).unwrap();
        write_message(&mut bytes, &ToHelper::Load { dir: "C:\\Users\\\u{645}\u{62d}\u{645}\u{62f}\\x".into() }).unwrap();
        let mut input = &bytes[..];
        assert_eq!(read_from_app(&mut input).unwrap(), Some(begin));
        assert_eq!(read_from_app(&mut input).unwrap(), Some(ToHelper::Audio { job: 3, pcm: vec![0, -1, i16::MIN, i16::MAX] }));
        assert_eq!(read_from_app(&mut input).unwrap(), Some(ToHelper::Audio { job: 4, pcm: vec![] }));
        assert!(matches!(read_from_app(&mut input).unwrap(), Some(ToHelper::Load { .. })));
        assert_eq!(read_from_app(&mut input).unwrap(), None);

        let mut bytes = vec![];
        let phrase = FromHelper::Phrase { job: 1, text: "\u{645}\u{639} \"meeting\"\n".into(), end: 9, decode_ms: 1.5 };
        write_message(&mut bytes, &phrase).unwrap();
        assert_eq!(read_from_helper(&mut &bytes[..]).unwrap(), Some(phrase));
    }

    #[test]
    fn garbage_is_an_error_and_never_a_huge_allocation() {
        for bytes in [&b"Hello from a stray printf\n"[..], &[0; 5], &[255; 5], &[9, 0, 0, 0, 0, 1], &[2, 0, 0, 0, 7, 0]] {
            assert!(read_from_helper(&mut &bytes[..]).is_err(), "{bytes:?}");
            assert!(read_from_app(&mut &bytes[..]).is_err(), "{bytes:?}");
        }
        assert!(read_from_app(&mut &[3, 0, 0, 0, AUDIO, 1, 2][..]).is_err());
    }
}
