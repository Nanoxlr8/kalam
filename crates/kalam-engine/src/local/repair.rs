//! Second attempts for phrases the model got visibly wrong.
//!
//! * It sometimes keeps only the first language of a phrase and drops the rest without a word. Then there is far too
//!   little text for the time spoken, and decoding both halves separately brings the rest back.
//! * It sometimes takes a short phrase for a language the user does not speak, or gives nothing at all. Then it is told
//!   that this is Arabic. Not before: that would ruin English phrases.
use super::onnx::Result;
use super::segment::{quietest, Phrase};
use super::LocalLang;
use kalam_core::{FRAME_SAMPLES, SAMPLE_RATE};

/// Even slow dictation gives more letters per spoken second than this.
const FEW_LETTERS: f32 = 8.0;
/// Shorter phrases rarely hold two languages, and their halves would be too short to decode well.
const MIN_VOICE_SECS: f32 = 5.0;
/// The halves count only when they say clearly more than the whole did.
const CLEARLY_MORE: f32 = 1.35;
/// The cut is never closer to an end than this.
const EDGE: usize = SAMPLE_RATE as usize * 2 / FRAME_SAMPLES;

/// `decode(pcm, arabic)` runs the model.
pub fn transcribe(phrase: &Phrase, lang: LocalLang, decode: impl Fn(&[i16], bool) -> Result<String>) -> Result<String> {
    let once = |pcm: &[i16]| -> Result<String> {
        let text = decode(pcm, false)?;
        Ok(if lang == LocalLang::Auto || familiar(&text) { text } else { decode(pcm, true)? })
    };
    let whole = once(&phrase.pcm)?;
    let frames = phrase.pcm.len() / FRAME_SAMPLES;
    let few = letters(&whole) < FEW_LETTERS * phrase.voiced_secs;
    if !few || phrase.voiced_secs < MIN_VOICE_SECS || frames <= 2 * EDGE {
        return Ok(whole);
    }
    let (first, second) = phrase.pcm.split_at(quietest(&phrase.pcm, EDGE..frames - EDGE).0 * FRAME_SAMPLES);
    let halves = format!("{} {}", once(first)?, once(second)?);
    Ok(if letters(&halves) > CLEARLY_MORE * letters(&whole) { halves.trim().to_string() } else { whole })
}

fn letters(text: &str) -> f32 {
    text.chars().filter(|c| c.is_alphanumeric()).count() as f32
}

/// Mostly Arabic or Latin letters, or digits.
fn familiar(text: &str) -> bool {
    let known = |c: &char| c.is_ascii_alphanumeric() || matches!(*c, '\u{c0}'..='\u{24f}' | '\u{600}'..='\u{6ff}');
    let known = text.chars().filter(known).count() as f32;
    known > 0.0 && known >= 0.8 * letters(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn phrase(secs: f32) -> Phrase {
        let mut pcm = vec![1000i16; (secs * SAMPLE_RATE as f32) as usize];
        let middle = pcm.len() / 2;
        pcm[middle..middle + 3200].fill(0);
        Phrase { end: pcm.len() as u64, pcm, voiced_secs: secs }
    }

    #[test]
    fn a_good_phrase_is_decoded_once() {
        let calls = RefCell::new(0);
        let text = transcribe(&phrase(6.0), LocalLang::Arabic, |_, arabic| {
            assert!(!arabic);
            *calls.borrow_mut() += 1;
            Ok("a".repeat(60))
        });
        assert_eq!((text.unwrap().len(), calls.into_inner()), (60, 1));
    }

    #[test]
    fn a_dropped_half_is_brought_back() {
        let whole = phrase(10.0);
        let text = transcribe(&whole, LocalLang::Arabic, |pcm, _| {
            Ok(if pcm.len() == whole.pcm.len() { "only the first" } else { "one half of what was said" }.into())
        });
        assert_eq!(text.unwrap(), "one half of what was said one half of what was said");
    }

    #[test]
    fn a_slow_speaker_keeps_the_better_whole() {
        let whole = phrase(10.0);
        let text = transcribe(&whole, LocalLang::Arabic, |pcm, _| {
            Ok(if pcm.len() == whole.pcm.len() { "slowly spoken words" } else { "slowly wrd" }.into())
        });
        assert_eq!(text.unwrap(), "slowly spoken words");
    }

    #[test]
    fn a_foreign_script_or_nothing_is_tried_as_arabic() {
        for wrong in ["", "\u{30cf}\u{30bc}\u{30ce}", "\u{437}\u{434}\u{440}\u{430}"] {
            let decode = |_: &[i16], arabic: bool| Ok(if arabic { "\u{62a}\u{645}\u{627}\u{645}" } else { wrong }.to_string());
            assert_eq!(transcribe(&phrase(1.0), LocalLang::Arabic, decode).unwrap(), "\u{62a}\u{645}\u{627}\u{645}");
            assert_eq!(transcribe(&phrase(1.0), LocalLang::Auto, decode).unwrap(), wrong);
        }
        assert!(familiar("\u{627}\u{644}\u{640} meeting 5") && familiar("2027") && familiar("Caf\u{e9}"));
    }
}
