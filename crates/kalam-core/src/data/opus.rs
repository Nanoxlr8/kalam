//! Opus speech inside an Ogg stream (RFC 7845), written so that every finished page is playable on its own:
//! a file cut anywhere still decodes up to its last whole page.
use super::{Error, Result};
use crate::types::{FRAME_SAMPLES, SAMPLE_RATE};
use ogg::reading::OggReadError;
use ogg::{PacketReader, PacketWriteEndInfo, PacketWriter};
use std::io::Cursor;
use std::ptr::NonNull;
use unsafe_libopus as lib;
use unsafe_libopus::varargs::VarArg;

const RATE: i32 = SAMPLE_RATE as i32;
const BITRATE: i32 = 24_000;
/// Measured on speech: half the CPU of 5, and as close to the original as 5 is at 17 kbit/s, which speech engines still
/// read like the original.
const COMPLEXITY: i32 = 1;
/// 50 packets of 20 ms: one page a second.
const PACKETS_PER_PAGE: u64 = 50;
/// Ogg counts positions at 48 kHz whatever the real rate is.
const TICKS_PER_SAMPLE: u64 = 48_000 / SAMPLE_RATE as u64;
const TICKS_PER_PACKET: u64 = FRAME_SAMPLES as u64 * TICKS_PER_SAMPLE;
/// Largest packet the codec may produce.
const MAX_PACKET: usize = 1_275;
/// 120 ms, the longest packet the format allows.
const MAX_DECODED: usize = SAMPLE_RATE as usize * 120 / 1000;

struct Encoder(NonNull<lib::OpusEncoder>);

// SAFETY: the encoder is one heap block with no ties to the thread that made it, and `&mut self` keeps use exclusive.
unsafe impl Send for Encoder {}

impl Encoder {
    fn new() -> Result<Encoder> {
        let mut code = lib::OPUS_OK;
        // SAFETY: valid arguments; a null result is handled below.
        let raw = unsafe { lib::opus_encoder_create(RATE, 1, lib::OPUS_APPLICATION_VOIP, &mut code) };
        let mut encoder = Encoder(NonNull::new(raw).ok_or(Error::Codec(code))?);
        encoder.set(lib::OPUS_SET_BITRATE_REQUEST, BITRATE)?;
        encoder.set(lib::OPUS_SET_COMPLEXITY_REQUEST, COMPLEXITY)?;
        encoder.set(lib::OPUS_SET_SIGNAL_REQUEST, lib::OPUS_SIGNAL_VOICE)?;
        Ok(encoder)
    }

    fn set(&mut self, request: i32, value: i32) -> Result<()> {
        // SAFETY: live encoder; every request passed here takes one i32.
        check(unsafe { lib::opus_encoder_ctl_impl(self.0.as_ptr(), request, one_arg(VarArg::I32(value))) })?;
        Ok(())
    }

    /// Samples the codec holds back; a player has to skip that many at the start.
    fn lookahead(&mut self) -> Result<u64> {
        let mut samples = 0;
        // SAFETY: live encoder; this request writes one i32.
        let code = unsafe {
            lib::opus_encoder_ctl_impl(
                self.0.as_ptr(),
                lib::OPUS_GET_LOOKAHEAD_REQUEST,
                one_arg(VarArg::I32Out(&mut samples)),
            )
        };
        check(code)?;
        Ok(u64::try_from(samples).unwrap_or(0))
    }

    fn encode(&mut self, frame: &[i16]) -> Result<Vec<u8>> {
        debug_assert_eq!(frame.len(), FRAME_SAMPLES);
        let mut packet = vec![0u8; MAX_PACKET];
        // SAFETY: `frame` holds the samples announced and `packet` the bytes announced.
        let size = check(unsafe {
            lib::opus_encode(
                self.0.as_ptr(),
                frame.as_ptr(),
                frame.len() as i32,
                packet.as_mut_ptr(),
                packet.len() as i32,
            )
        })?;
        packet.truncate(size);
        packet.shrink_to_fit();
        Ok(packet)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: created by `opus_encoder_create` and destroyed once.
        unsafe { lib::opus_encoder_destroy(self.0.as_ptr()) }
    }
}

struct Decoder(NonNull<lib::OpusDecoder>);

impl Decoder {
    fn new() -> Result<Decoder> {
        let mut code = lib::OPUS_OK;
        // SAFETY: valid arguments; a null result is handled below.
        let raw = unsafe { lib::opus_decoder_create(RATE, 1, &mut code) };
        Ok(Decoder(NonNull::new(raw).ok_or(Error::Codec(code))?))
    }

    /// Appends the packet's sound to `out`. A packet that makes no sense becomes silence, so the rest stays in time.
    fn decode(&mut self, packet: &[u8], out: &mut Vec<i16>) {
        let start = out.len();
        out.resize(start + MAX_DECODED, 0);
        // SAFETY: `out` has room for MAX_DECODED samples after `start`, `packet` for its own length.
        let got = check(unsafe {
            lib::opus_decode(
                self.0.as_ptr(),
                packet.as_ptr(),
                packet.len() as i32,
                out[start..].as_mut_ptr(),
                MAX_DECODED as i32,
                0,
            )
        });
        match got {
            Ok(samples) => out.truncate(start + samples),
            Err(_) => {
                out.truncate(start);
                out.resize(start + FRAME_SAMPLES, 0);
            }
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: created by `opus_decoder_create` and destroyed once.
        unsafe { lib::opus_decoder_destroy(self.0.as_ptr()) }
    }
}

fn one_arg(arg: VarArg) -> lib::varargs::VarArgs {
    lib::varargs::VarArgs::new(vec![arg])
}

/// Negative codes are errors, everything else is a count.
fn check(code: i32) -> Result<usize> {
    usize::try_from(code).map_err(|_| Error::Codec(code))
}

/// Turns samples into Ogg pages while they are being recorded.
pub struct StreamEncoder {
    encoder: Encoder,
    stream: Muxer,
    /// Less than one frame, waiting for the rest.
    partial: Vec<i16>,
    samples: u64,
}

impl StreamEncoder {
    /// `serial` only has to differ between streams that might be joined into one file.
    pub fn new(serial: u32) -> Result<StreamEncoder> {
        let mut encoder = Encoder::new()?;
        let pre_skip = encoder.lookahead()? * TICKS_PER_SAMPLE;
        let stream = Muxer::new(serial, pre_skip)?;
        Ok(StreamEncoder { encoder, stream, partial: Vec::with_capacity(FRAME_SAMPLES), samples: 0 })
    }

    /// Any number of samples.
    pub fn push(&mut self, mut pcm: &[i16]) -> Result<()> {
        self.samples += pcm.len() as u64;
        if !self.partial.is_empty() {
            let (head, rest) = pcm.split_at(pcm.len().min(FRAME_SAMPLES - self.partial.len()));
            self.partial.extend_from_slice(head);
            pcm = rest;
            if self.partial.len() < FRAME_SAMPLES {
                return Ok(());
            }
            let packet = self.encoder.encode(&self.partial)?;
            self.partial.clear();
            self.stream.packet(packet)?;
        }
        let mut frames = pcm.chunks_exact(FRAME_SAMPLES);
        for frame in &mut frames {
            let packet = self.encoder.encode(frame)?;
            self.stream.packet(packet)?;
        }
        self.partial.extend_from_slice(frames.remainder());
        Ok(())
    }

    /// Pushes the last samples through the codec and closes the stream. Nothing may be pushed afterwards.
    pub fn finish(&mut self) -> Result<()> {
        let end = self.stream.pre_skip + self.samples * TICKS_PER_SAMPLE;
        loop {
            let mut frame = std::mem::take(&mut self.partial);
            frame.resize(FRAME_SAMPLES, 0);
            let packet = self.encoder.encode(&frame)?;
            if self.stream.position() + TICKS_PER_PACKET >= end {
                return self.stream.last_packet(packet, end);
            }
            self.stream.packet(packet)?;
        }
    }

    /// Finished pages since the last call, ready to be appended to the file.
    pub fn take_pages(&mut self) -> Vec<u8> {
        self.stream.take_pages()
    }

    pub fn secs(&self) -> f32 {
        secs(self.samples)
    }
}

/// Packs packets into pages of one second.
struct Muxer {
    ogg: PacketWriter<'static, Vec<u8>>,
    serial: u32,
    pre_skip: u64,
    packets: u64,
}

impl Muxer {
    fn new(serial: u32, pre_skip: u64) -> Result<Muxer> {
        let mut ogg = PacketWriter::new(Vec::new());
        ogg.write_packet(head(pre_skip), serial, PacketWriteEndInfo::EndPage, 0)?;
        ogg.write_packet(tags(), serial, PacketWriteEndInfo::EndPage, 0)?;
        Ok(Muxer { ogg, serial, pre_skip, packets: 0 })
    }

    /// Ticks covered by the packets so far, pre-skip included.
    fn position(&self) -> u64 {
        self.packets * TICKS_PER_PACKET
    }

    fn packet(&mut self, packet: Vec<u8>) -> Result<()> {
        self.packets += 1;
        let end = if self.packets.is_multiple_of(PACKETS_PER_PAGE) {
            PacketWriteEndInfo::EndPage
        } else {
            PacketWriteEndInfo::NormalPacket
        };
        Ok(self.ogg.write_packet(packet, self.serial, end, self.position())?)
    }

    /// `end` cuts the padding off the last packet.
    fn last_packet(&mut self, packet: Vec<u8>, end: u64) -> Result<()> {
        self.packets += 1;
        Ok(self.ogg.write_packet(packet, self.serial, PacketWriteEndInfo::EndStream, end)?)
    }

    fn take_pages(&mut self) -> Vec<u8> {
        std::mem::take(self.ogg.inner_mut())
    }
}

fn head(pre_skip: u64) -> Vec<u8> {
    let mut head = b"OpusHead".to_vec();
    head.extend([1, 1]); // version, channels
    head.extend((pre_skip as u16).to_le_bytes());
    head.extend(SAMPLE_RATE.to_le_bytes());
    head.extend([0, 0, 0]); // no gain, plain channel mapping
    head
}

fn tags() -> Vec<u8> {
    const VENDOR: &[u8] = b"Kalam";
    let mut tags = b"OpusTags".to_vec();
    tags.extend((VENDOR.len() as u32).to_le_bytes());
    tags.extend(VENDOR);
    tags.extend(0u32.to_le_bytes()); // no comments
    tags
}

struct Demuxed {
    pre_skip: u64,
    packets: Vec<Vec<u8>>,
    /// End position from the closing page; None = the recording was cut off.
    end: Option<u64>,
}

impl Demuxed {
    fn read(bytes: &[u8]) -> Result<Demuxed> {
        let mut reader = PacketReader::new(Cursor::new(bytes));
        let first = next_packet(&mut reader).ok_or(Error::Corrupt("no Ogg page"))?;
        let pre_skip = parse_head(&first.data)?;
        let mut stream = Demuxed { pre_skip, packets: Vec::new(), end: None };
        while let Some(packet) = next_packet(&mut reader) {
            if packet.last_in_stream() {
                stream.end = Some(packet.absgp_page());
            }
            if !packet.data.starts_with(b"OpusTags") {
                stream.packets.push(packet.data);
            }
        }
        Ok(stream)
    }

    fn samples(&self) -> u64 {
        let ticks: u64 = self.packets.iter().map(|p| packet_samples(p) * TICKS_PER_SAMPLE).sum();
        self.end.unwrap_or(ticks).min(ticks).saturating_sub(self.pre_skip) / TICKS_PER_SAMPLE
    }
}

/// The next packet that can be read. Damaged pages are skipped; a page cut in half ends the stream.
fn next_packet(reader: &mut PacketReader<Cursor<&[u8]>>) -> Option<ogg::Packet> {
    loop {
        match reader.read_packet() {
            Ok(packet) => return packet,
            Err(OggReadError::ReadError(_) | OggReadError::NoCapturePatternFound) => return None,
            // The reader has moved past the bad page, so this ends.
            Err(_) => {}
        }
    }
}

fn parse_head(head: &[u8]) -> Result<u64> {
    match head {
        [b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', _version, 1, low, high, ..] => {
            Ok(u64::from(u16::from_le_bytes([*low, *high])))
        }
        _ => Err(Error::Corrupt("not a mono Opus stream")),
    }
}

fn packet_samples(packet: &[u8]) -> u64 {
    // SAFETY: the function reads at most the length it is given.
    let samples = unsafe { lib::opus_packet_get_nb_samples(packet.as_ptr(), packet.len() as i32, RATE) };
    u64::try_from(samples).unwrap_or(FRAME_SAMPLES as u64)
}

fn secs(samples: u64) -> f32 {
    (samples as f64 / f64::from(SAMPLE_RATE)) as f32
}

/// A whole clip at once.
pub fn encode(pcm: &[i16]) -> Result<Vec<u8>> {
    let mut encoder = StreamEncoder::new(1)?;
    encoder.push(pcm)?;
    encoder.finish()?;
    Ok(encoder.take_pages())
}

/// Everything that can still be heard, also from a file that was cut off.
pub fn decode(bytes: &[u8]) -> Result<Vec<i16>> {
    let stream = Demuxed::read(bytes)?;
    let mut decoder = Decoder::new()?;
    let mut pcm = Vec::with_capacity(stream.packets.len() * FRAME_SAMPLES + MAX_DECODED);
    for packet in &stream.packets {
        decoder.decode(packet, &mut pcm);
    }
    let skip = pcm.len().min((stream.pre_skip / TICKS_PER_SAMPLE) as usize);
    pcm.drain(..skip);
    pcm.truncate(stream.samples() as usize);
    Ok(pcm)
}

/// Length in seconds, without decoding.
pub fn duration(bytes: &[u8]) -> Result<f32> {
    Ok(secs(Demuxed::read(bytes)?.samples()))
}

/// True when the stream was closed properly and nothing follows its last page.
pub fn is_complete(bytes: &[u8]) -> bool {
    const HEADER: usize = 27;
    const LAST_PAGE: u8 = 4;
    let Some(start) = bytes.windows(4).rposition(|w| w == b"OggS") else { return false };
    let page = &bytes[start..];
    let (Some(flags), Some(&segments)) = (page.get(5), page.get(HEADER - 1)) else { return false };
    let Some(lacing) = page.get(HEADER..HEADER + usize::from(segments)) else { return false };
    let body: usize = lacing.iter().map(|&n| usize::from(n)).sum();
    flags & LAST_PAGE != 0 && page.len() == HEADER + lacing.len() + body
}

/// Re-packs a cut-off recording as a proper, closed stream. The sound itself is not touched.
pub fn repair(bytes: &[u8]) -> Result<Vec<u8>> {
    let Demuxed { pre_skip, mut packets, end } = Demuxed::read(bytes)?;
    let last = packets.pop().ok_or(Error::Corrupt("no sound"))?;
    let mut stream = Muxer::new(1, pre_skip)?;
    for packet in packets {
        stream.packet(packet)?;
    }
    let full = stream.position() + TICKS_PER_PACKET;
    stream.last_packet(last, end.unwrap_or(full).min(full))?;
    Ok(stream.take_pages())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testing::{speech, TempDir};
    use std::process::Command;

    /// Where `b` lines up best with `a`, and how alike they are there (1 = same).
    fn best_match(a: &[i16], b: &[i16], reach: i64) -> (i64, f64) {
        let similarity = |shift: i64| {
            let pairs = a.iter().enumerate().filter_map(|(i, x)| {
                let j = usize::try_from(i as i64 + shift).ok()?;
                Some((f64::from(*x), f64::from(*b.get(j)?)))
            });
            let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
            for (x, y) in pairs {
                xy += x * y;
                xx += x * x;
                yy += y * y;
            }
            xy / (xx * yy).sqrt().max(1.0)
        };
        (-reach..=reach).map(|s| (s, similarity(s))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap()
    }

    /// (channels, sample rate, seconds) according to ffprobe, or None where ffmpeg is not installed.
    fn ffprobe(bytes: &[u8]) -> Option<(String, f64, usize)> {
        let dir = TempDir::new();
        let path = dir.join("a.ogg");
        std::fs::write(&path, bytes).unwrap();
        let probe = Command::new("ffprobe")
            .args(["-v", "warning", "-show_entries", "stream=codec_name,channels:format=duration", "-of", "csv=p=0"])
            .arg(&path)
            .output()
            .ok()?;
        assert_eq!(String::from_utf8_lossy(&probe.stderr), "", "ffprobe must have nothing to complain about");
        let out = String::from_utf8(probe.stdout).unwrap();
        let mut lines = out.lines();
        let codec = lines.next().unwrap().to_string();
        let secs = lines.next().unwrap().parse().unwrap();
        let decoded = Command::new("ffmpeg")
            .args(["-v", "warning", "-i"])
            .arg(&path)
            .args(["-f", "s16le", "-ar", "16000", "-"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&decoded.stderr), "", "ffmpeg must have nothing to complain about");
        Some((codec, secs, decoded.stdout.len() / 2))
    }

    #[test]
    fn sound_survives_the_round_trip_sample_for_sample_in_time() {
        let pcm = speech(4.0);
        let back = decode(&encode(&pcm).unwrap()).unwrap();
        assert_eq!(back.len(), pcm.len());
        let (shift, _) = best_match(&pcm, &back, 40);
        assert!(shift.abs() <= 4, "pre-skip must cancel the codec delay, still {shift} samples off");
        // The codec changes phases on purpose, so compare loudness over time rather than the waves themselves.
        let loudness = |pcm: &[i16]| -> Vec<i16> {
            pcm.chunks(160).map(|c| (c.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / 160.0).sqrt() as i16).collect()
        };
        let (shift, alike) = best_match(&loudness(&pcm), &loudness(&back), 5);
        assert!(shift == 0 && alike > 0.98, "loudness differs: {shift}, {alike}");
    }

    #[test]
    fn every_length_comes_back_exactly() {
        for samples in [0, 1, 104, 215, 216, 217, 319, 320, 321, 640, 15_999, 16_000, 16_001, 16_216, 48_123] {
            let pcm = &speech(3.1)[..samples];
            let ogg = encode(pcm).unwrap();
            assert!(is_complete(&ogg));
            assert_eq!(decode(&ogg).unwrap().len(), samples);
            assert_eq!(duration(&ogg).unwrap(), samples as f32 / 16_000.0);
        }
    }

    #[test]
    fn the_size_of_the_pieces_does_not_change_the_result() {
        let pcm = speech(2.5);
        let whole = encode(&pcm).unwrap();
        for size in [1, 7, 320, 333, 5_000] {
            let mut encoder = StreamEncoder::new(1).unwrap();
            let mut bytes = Vec::new();
            for piece in pcm.chunks(size) {
                encoder.push(piece).unwrap();
                bytes.extend(encoder.take_pages());
            }
            encoder.finish().unwrap();
            bytes.extend(encoder.take_pages());
            assert!(bytes == whole, "pieces of {size}");
        }
    }

    #[test]
    fn ffmpeg_accepts_the_file_and_agrees_on_its_length() {
        for secs in [0.3f32, 1.0, 3.217, 65.0] {
            let pcm = speech(secs);
            let Some((codec, got, samples)) = ffprobe(&encode(&pcm).unwrap()) else {
                eprintln!("skipped: ffprobe is not installed");
                return;
            };
            assert_eq!(codec, "opus,1");
            assert!((got - f64::from(secs)).abs() < 0.01, "{secs} s became {got} s");
            assert!(samples.abs_diff(pcm.len()) < 200, "{} samples became {samples}", pcm.len());
        }
    }

    #[test]
    fn a_file_cut_anywhere_plays_up_to_its_last_whole_page_r15() {
        let pcm = speech(5.0);
        let ogg = encode(&pcm).unwrap();
        let mut longest = 0;
        for cut in (0..ogg.len()).step_by(97) {
            let torn = &ogg[..cut];
            assert!(!is_complete(torn));
            let Ok(back) = decode(torn) else {
                assert!(cut < 100, "only a file without its first page is hopeless, cut at {cut}");
                continue;
            };
            assert!(back.len() >= longest, "more bytes never give less sound");
            longest = back.len();
            // At most the page being written (1 s) is missing.
            let expected = pcm.len() as f64 * cut as f64 / ogg.len() as f64;
            assert!(back.len() as f64 > expected - 24_000.0, "cut at {cut} of {}: {} samples", ogg.len(), back.len());
        }
        assert!(longest >= 4 * 16_000 - 104);
    }

    #[test]
    fn repair_closes_a_cut_file_without_touching_the_sound() {
        let ogg = encode(&speech(3.5)).unwrap();
        let torn = &ogg[..ogg.len() - 700];
        let fixed = repair(torn).unwrap();
        assert!(is_complete(&fixed));
        assert_eq!(decode(&fixed).unwrap(), decode(torn).unwrap());
        if let Some((codec, secs, _)) = ffprobe(&fixed) {
            assert_eq!(codec, "opus,1");
            assert!((2.9..3.01).contains(&secs), "{secs}");
        }
        // A healthy file stays as long as it was.
        assert_eq!(decode(&repair(&ogg).unwrap()).unwrap(), decode(&ogg).unwrap());
    }

    #[test]
    fn a_damaged_page_costs_only_itself() {
        let mut ogg = encode(&speech(6.0)).unwrap();
        let middle = ogg.len() / 2;
        ogg[middle] ^= 0xff;
        let back = decode(&ogg).unwrap();
        assert!((75_000..90_000).contains(&back.len()), "{}", back.len());
    }

    #[test]
    fn rubbish_is_an_error_and_never_a_panic() {
        let headers_only = StreamEncoder::new(1).unwrap().take_pages();
        assert_eq!(decode(&headers_only).unwrap().len(), 0);
        assert!(repair(&headers_only).is_err());
        let zeros = vec![0u8; 200_000];
        for bytes in [&b""[..], b"OggS", b"OggSOggSOggSOggSOggSOggSOggSOggSOggS", b"RIFF....WAVE", &zeros] {
            assert!(decode(bytes).is_err());
            assert!(duration(bytes).is_err());
            assert!(repair(bytes).is_err());
            assert!(!is_complete(bytes));
        }
        // Zeros after the last page, as NTFS leaves them after a power cut.
        let mut tail = encode(&speech(2.0)).unwrap();
        tail.extend([0; 5_000]);
        assert!(!is_complete(&tail));
        assert_eq!(decode(&tail).unwrap().len(), 32_000);
    }

    #[test]
    fn about_24_kilobits_a_second() {
        let ogg = encode(&speech(30.0)).unwrap();
        let kbps = ogg.len() as f64 * 8.0 / 30.0 / 1000.0;
        assert!((12.0..30.0).contains(&kbps), "{kbps} kbps");
    }

    /// cargo test --release -p kalam-core -- --ignored --nocapture speed
    #[test]
    #[ignore = "measures speed, needs --release"]
    fn speed_60_seconds_encode_well_under_300_ms() {
        let pcm = speech(60.0);
        let mut runs: Vec<_> = (0..5)
            .map(|_| {
                let start = std::time::Instant::now();
                let ogg = encode(&pcm).unwrap();
                let encoded = start.elapsed();
                decode(&ogg).unwrap();
                (encoded, start.elapsed() - encoded)
            })
            .collect();
        runs.sort();
        println!("60 s of speech: encode {:?}, decode {:?}", runs[2].0, runs[2].1);
        assert!(runs[2].0.as_millis() < 200);
    }
}
