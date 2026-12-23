use super::model::Model; use super::onnx::SessionOptions; use super::LocalLang; use std::time::Instant;
pub fn wav(p: &str) -> Vec<i16> { let b = std::fs::read(p).unwrap(); let mut i = 12; loop { let n = u32::from_le_bytes(b[i+4..i+8].try_into().unwrap()) as usize; if &b[i..i+4] == b"data" { let e=(i+8+n).min(b.len()); return b[i+8..e].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect(); } i += 8 + n + (n & 1); } }
pub fn rss() -> String { let s = std::fs::read_to_string("/proc/self/status").unwrap(); ["VmRSS","VmHWM"].iter().map(|k| { let l = s.lines().find(|l| l.starts_with(k)).unwrap(); format!("{k} {} MB ", l.split_whitespace().nth(1).unwrap().parse::<u32>().unwrap()/1000) }).collect() }
#[test]
fn compare() {
    let Ok(dir) = std::env::var("M") else { return };
    let threads = std::env::var("T").map(|t| t.parse().unwrap()).unwrap_or(4);
    let t = Instant::now(); let m = Model::load(dir.as_ref(), &SessionOptions { threads, prepack: std::env::var("NOPREPACK").is_err() }).unwrap();
    println!("ort {} load {:?} {}", m.runtime_version(), t.elapsed(), rss());
    let list: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(std::env::var("LIST").unwrap()).unwrap()).unwrap();
    let step: usize = std::env::var("STEP").map(|t| t.parse().unwrap()).unwrap_or(1);
    let (mut same, mut n, mut audio, mut took) = (0, 0, 0.0, 0.0);
    for c in list.as_array().unwrap().iter().step_by(step) {
        let pcm = wav(c["wav"].as_str().unwrap()); let t = Instant::now();
        let text = m.transcribe(&pcm, LocalLang::Auto, &m.stopper().unwrap()).unwrap();
        let s = t.elapsed().as_secs_f32(); audio += pcm.len() as f32 / 16000.0; took += s; n += 1;
        if text == c["hyp"].as_str().unwrap() { same += 1 } else { println!("{} {s:.2}\n  got  {text}\n  want {}", c["id"], c["hyp"]) }
    }
    println!("same {same}/{n} audio {audio:.1} took {took:.1} rtf {:.3} {}", took / audio, rss());
}
