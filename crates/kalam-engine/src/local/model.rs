//! Cohere Transcribe 2.0 Nano: audio -> features -> encoder -> greedy decoder -> text.
use super::mel::{Mel, BANDS};
use super::onnx::{Result, Runtime, Session, SessionOptions, Stop, Tensor};
use super::LocalLang;
use std::collections::HashMap;
use std::ffi::CStr;
use std::path::Path;
use std::sync::Arc;

/// Files of an installed model folder. The runtime's name is the one the platform gives it.
pub const ENCODER: &str = "cohere-encoder.int8.onnx";
pub const DECODER: &str = "cohere-decoder.int8.onnx";
pub const TOKENS: &str = "tokens.txt";
pub const RUNTIME: &str = if cfg!(windows) { "onnxruntime.dll" } else { "libonnxruntime.so" };

/// Decoder layers, batch, heads, positions, head size.
const CACHE_SHAPE: [i64; 5] = [4, 1, 4, 1024, 128];
const CACHE_LEN: usize = 4 * 4 * 1024 * 128;
const POSITIONS: usize = 1024;
const VOCAB: usize = 16_384;
/// Phrases shorter than this are too short for the model to recognise the language from.
const SHORT_SECS: f32 = 4.0;

pub struct Model {
    runtime: Arc<Runtime>,
    encoder: Session,
    decoder: Session,
    mel: Mel,
    tokens: Tokens,
}

impl Model {
    pub fn load(dir: &Path, options: &SessionOptions) -> Result<Model> {
        let tokens = std::fs::read_to_string(dir.join(TOKENS)).map_err(|e| format!("{TOKENS}: {e}"))?;
        let tokens = Tokens::parse(&tokens)?;
        let runtime = Runtime::load(&dir.join(RUNTIME))?;
        let open = |file: &str| Session::open(&runtime, &dir.join(file), options).map_err(|e| format!("{file}: {e}"));
        Ok(Model { encoder: open(ENCODER)?, decoder: open(DECODER)?, runtime, mel: Mel::new(), tokens })
    }

    /// A handle that can stop one `transcribe` call from another thread.
    pub fn stopper(&self) -> Result<Stop> {
        Stop::new(&self.runtime)
    }

    pub fn runtime_version(&self) -> &str {
        &self.runtime.version
    }

    pub fn transcribe(&self, pcm: &[i16], lang: LocalLang, stop: &Stop) -> Result<String> {
        let secs = pcm.len() as f32 / kalam_core::SAMPLE_RATE as f32;
        let (mut features, frames) = self.mel.features(pcm);
        let mut cross = [None, None];
        {
            let features = Tensor::over(&self.runtime, &mut features, &[1, BANDS as i64, frames as i64])?;
            self.encoder.run(&[(c"mel", &features)], &[c"n_layer_cross_k", c"n_layer_cross_v"], &mut cross, stop)?;
        }
        drop(features);
        let [Some(cross_k), Some(cross_v)] = cross else { return Err("the encoder gave no output".into()) };
        let arabic = lang == LocalLang::Arabic && secs < SHORT_SECS;
        let mut input = self.tokens.prompt(arabic).to_vec();
        // The decoder reads the caches of the last step and writes the next ones; two sets take turns.
        let mut caches = [(vec![0f32; CACHE_LEN], vec![0f32; CACHE_LEN]), (vec![0f32; CACHE_LEN], vec![0f32; CACHE_LEN])];
        let mut logits = vec![0f32; VOCAB * input.len()];
        let mut said = Vec::new();
        let mut offset = 0;
        let limit = (secs * 12.0).max(32.0) as usize;
        while said.len() < limit && offset + input.len() <= POSITIONS {
            let count = input.len();
            logits.truncate(VOCAB * count);
            {
                let rt = &self.runtime;
                let [old, new] = &mut caches;
                let mut offset = [offset as i64];
                let inputs: [(&CStr, &Tensor); 6] = [
                    (c"tokens", &Tensor::over(rt, &mut input, &[1, count as i64])?),
                    (c"in_n_layer_self_k_cache", &Tensor::over(rt, &mut old.0, &CACHE_SHAPE)?),
                    (c"in_n_layer_self_v_cache", &Tensor::over(rt, &mut old.1, &CACHE_SHAPE)?),
                    (c"n_layer_cross_k", &cross_k),
                    (c"n_layer_cross_v", &cross_v),
                    (c"offset", &Tensor::over(rt, &mut offset, &[])?),
                ];
                let mut outputs = [
                    Some(Tensor::over(rt, &mut logits, &[1, count as i64, VOCAB as i64])?),
                    Some(Tensor::over(rt, &mut new.0, &CACHE_SHAPE)?),
                    Some(Tensor::over(rt, &mut new.1, &CACHE_SHAPE)?),
                ];
                let names = [c"logits", c"out_n_layer_self_k_cache", c"out_n_layer_self_v_cache"];
                self.decoder.run(&inputs, &names, &mut outputs, stop)?;
            }
            caches.swap(0, 1);
            offset += count;
            let next = best(&logits[VOCAB * (count - 1)..]);
            if next == self.tokens.end {
                break;
            }
            said.push(next);
            input = vec![next as i64];
        }
        Ok(self.tokens.text(&said))
    }
}

/// Index of the largest value; the first one if there are several.
fn best(scores: &[f32]) -> usize {
    let mut best = 0;
    for (i, &s) in scores.iter().enumerate() {
        if s > scores[best] {
            best = i;
        }
    }
    best
}

struct Tokens {
    /// The bytes each token stands for; special ones stand for nothing.
    bytes: Vec<Vec<u8>>,
    end: usize,
    prompt_auto: [i64; 6],
    prompt_arabic: [i64; 6],
}

impl Tokens {
    /// One `token id` pair per line.
    fn parse(file: &str) -> Result<Tokens> {
        let mut bytes = vec![Vec::new(); VOCAB];
        let mut ids = HashMap::new();
        for line in file.lines().filter(|l| !l.is_empty()) {
            let (token, id) = line
                .rsplit_once(' ')
                .and_then(|(t, id)| Some((t, id.parse::<usize>().ok()?)))
                .filter(|(_, id)| *id < VOCAB)
                .ok_or("tokens.txt is damaged")?;
            let special = token.starts_with("<|") && token.ends_with("|>") || ["<unk>", "<pad>"].contains(&token);
            if special || token == "\u{2581}" {
                ids.insert(token, id as i64);
            }
            if !special {
                bytes[id] = match raw_byte(token) {
                    Some(b) => vec![b],
                    None => token.replace('\u{2581}', " ").into_bytes(),
                };
            }
        }
        let id = |token: &str| ids.get(token).copied().ok_or_else(|| format!("tokens.txt has no {token}"));
        // "clean" leaves out fillers, "pnc" is punctuation and capitals.
        let prompt = |lang| {
            Ok::<_, String>([
                id("\u{2581}")?,
                id("<|startofcontext|>")?,
                id("<|startoftranscript|>")?,
                id("<|pnc|>")?,
                id("<|clean|>")?,
                id(lang)?,
            ])
        };
        Ok(Tokens {
            end: id("<|endoftext|>")? as usize,
            prompt_auto: prompt("<|unklang|>")?,
            prompt_arabic: prompt("<|ar|>")?,
            bytes,
        })
    }

    fn prompt(&self, arabic: bool) -> &[i64; 6] {
        if arabic { &self.prompt_arabic } else { &self.prompt_auto }
    }

    fn text(&self, ids: &[usize]) -> String {
        let bytes: Vec<u8> = ids.iter().filter_map(|&id| self.bytes.get(id)).flatten().copied().collect();
        String::from_utf8_lossy(&bytes).trim().to_string()
    }
}

/// `<0x41>` is the byte 0x41, for characters without a token of their own.
fn raw_byte(token: &str) -> Option<u8> {
    let hex = token.strip_prefix("<0x")?.strip_suffix('>')?;
    (hex.len() == 2).then(|| u8::from_str_radix(hex, 16).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "<unk> 0\n<|endoftext|> 3\n<|startoftranscript|> 4\n<|pnc|> 5\n<|startofcontext|> 7\n<|unklang|> 21\n\
                        <|ar|> 28\n<|clean|> 30\n<0xD8> 40\n<0xA7> 41\n\u{2581} 50\n\u{2581}meeting 51\n\u{0645}\u{0639} 52\n";

    #[test]
    fn joins_words_and_raw_bytes() {
        let t = Tokens::parse(FILE).unwrap();
        assert_eq!(t.end, 3);
        assert_eq!(t.prompt(true), &[50, 7, 4, 5, 30, 28]);
        assert_eq!(t.prompt(false), &[50, 7, 4, 5, 30, 21]);
        assert_eq!(t.text(&[51, 50, 52, 28, 50, 40, 41]), "meeting \u{0645}\u{0639} \u{0627}");
        assert_eq!(t.text(&[51, 40]), "meeting\u{fffd}");
    }

    #[test]
    fn refuses_a_damaged_token_file() {
        assert!(Tokens::parse("hello").is_err());
        assert!(Tokens::parse("a 99999999").is_err());
        assert!(Tokens::parse("a 5\n").is_err());
    }

    #[test]
    fn first_of_equal_scores_wins() {
        assert_eq!(best(&[0.0, 3.0, 3.0, 1.0]), 1);
    }
}
