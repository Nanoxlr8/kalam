//! Splits text into words. Everything between two words is a "gap" and is always copied as it is.
use super::chars::*;
use std::ops::Range;

pub(super) type Span = Range<usize>;

/// Byte ranges of the words, left to right. An apostrophe between two letters belongs to the word ("don't").
pub(super) fn word_spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::with_capacity(text.len() / 6 + 1);
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if !starts_word(c) {
            continue;
        }
        let mut end = start + c.len_utf8();
        while let Some(&(at, c)) = chars.peek() {
            let inside = continues_word(c)
                || (is_apostrophe(c) && text[at + c.len_utf8()..].starts_with(is_latin_letter));
            if !inside {
                break;
            }
            end = at + c.len_utf8();
            chars.next();
        }
        spans.push(start..end);
    }
    spans
}

/// Web addresses, e-mails, paths and file names: words inside them are not prose and must not be rewritten.
pub(super) fn is_technical(chunk: &str) -> bool {
    let chunk = chunk.trim_matches(|c: char| is_phrase_punctuation(c) || matches!(c, '(' | ')' | '"' | '«' | '»'));
    if !chunk.contains(['.', '/', '\\', '@', ':', '#']) {
        return false;
    }
    chunk.contains("://")
        || chunk.contains('\\')
        || chunk.starts_with(['/', '#', '@', '~'])
        || chunk.starts_with("www.")
        || is_email(chunk)
        || has_known_ending(chunk)
}

fn is_email(chunk: &str) -> bool {
    chunk.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.'))
}

/// "example.com/report", "invoice.pdf". Checked against real endings so that "done.Then" stays prose.
fn has_known_ending(chunk: &str) -> bool {
    const ENDINGS: &[&str] = &[
        "com", "net", "org", "io", "co", "sa", "eg", "ae", "gov", "edu", "app", "dev", "ai", "info", "me", "uk", //
        "pdf", "doc", "docx", "xls", "xlsx", "xlsm", "csv", "ppt", "pptx", "txt", "json", "xml", "html", "zip", "png",
        "jpg", "jpeg", "exe", "py", "rs", "js", "ts", "css", "md", "sql", "mp3", "mp4", "wav",
    ];
    let host = chunk.split('/').next().unwrap_or(chunk);
    let Some((name, ending)) = host.rsplit_once('.') else { return false };
    !name.is_empty() && ending.len() <= 5 && ENDINGS.contains(&ending.to_ascii_lowercase().as_str())
}

/// Byte ranges of the technical chunks, in order.
pub(super) fn technical_spans(text: &str) -> Vec<Span> {
    let mut spans = vec![];
    let mut start = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (c.is_whitespace(), start) {
            (true, Some(from)) => {
                if is_technical(&text[from..at]) {
                    spans.push(from..at);
                }
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    spans
}

/// Answers "is this byte inside one of the ranges" for positions asked in increasing order.
pub(super) struct Inside<'a> {
    spans: std::iter::Peekable<std::slice::Iter<'a, Span>>,
}

impl<'a> Inside<'a> {
    pub fn new(spans: &'a [Span]) -> Self {
        Inside { spans: spans.iter().peekable() }
    }

    pub fn contains(&mut self, at: usize) -> bool {
        while self.spans.next_if(|s| s.end <= at).is_some() {}
        self.spans.peek().is_some_and(|s| s.start <= at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<&str> {
        word_spans(text).into_iter().map(|s| &text[s]).collect()
    }

    #[test]
    fn splits_mixed_text_into_words() {
        assert_eq!(words("ابعتلي الـ report، بكرة الساعة 10:30!"), ["ابعتلي", "الـ", "report", "بكرة", "الساعة", "10", "30"]);
        assert_eq!(words("don't I’m clients' 'quoted'"), ["don't", "I’m", "clients", "quoted"]);
        assert_eq!(words("مُحَمَّد e-mail my_file"), ["مُحَمَّد", "e", "mail", "my_file"]);
        assert!(words("").is_empty());
        assert!(words(" ،؟! 😂👨‍👩‍👧 \u{200F}").is_empty());
    }

    #[test]
    fn technical_chunks_are_recognised() {
        for chunk in [
            "https://example.com/report", "www.site.sa", "Mona.Ali@Example.com", "C:\\Users\\me", "/usr/bin", "#hashtag",
            "report.pdf", "example.com/a", "example.com.", "(invoice.xlsx)", "@ahmed",
        ] {
            assert!(is_technical(chunk), "{chunk}");
        }
        for chunk in ["done.Then", "10.5", "النهارده.", "and/or", "10:30", "e.g.", "...", "", "R&D", "٣/٤"] {
            assert!(!is_technical(chunk), "{chunk}");
        }
    }

    #[test]
    fn inside_walks_forward() {
        let spans = [2..4, 8..10];
        let mut inside = Inside::new(&spans);
        let hits: Vec<usize> = (0..12).filter(|at| inside.contains(*at)).collect();
        assert_eq!(hits, [2, 3, 8, 9]);
    }
}
