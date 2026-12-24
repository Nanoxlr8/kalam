//! Splits text into words. Everything between two words is a "gap" and is always copied as it is.
use super::chars::*;
use std::cell::Cell;
use std::ops::Range;

pub(super) type Span = Range<usize>;

/// Byte ranges of the words, left to right. An apostrophe between two letters belongs to the word ("don't").
pub(super) fn word_spans(text: &str) -> Vec<Span> {
    let mut spans = Vec::with_capacity(text.len() / 6 + 1);
    let mut word = None;
    for (at, c) in text.char_indices() {
        match word {
            None if starts_word(c) => word = Some(at),
            Some(start) => {
                let inside = continues_word(c)
                    || (is_apostrophe(c) && text[at + c.len_utf8()..].starts_with(is_latin_letter));
                // What cannot continue a word cannot start one either.
                if !inside {
                    spans.push(start..at);
                    word = None;
                }
            }
            None => {}
        }
    }
    spans.extend(word.map(|start| start..text.len()));
    spans
}

/// Remembers how a list of phrases begins. Nearly every word of a text is turned away here, before anything is allocated.
/// A bit per three letters: "no" is certain, "yes" only means that it is worth looking.
pub(super) struct Starts(Vec<u64>);

impl Default for Starts {
    fn default() -> Self {
        Starts(vec![0; 1 << 10])
    }
}

impl Starts {
    /// `key` in the folded form that is compared.
    pub fn add(&mut self, key: &str) {
        let mut start = ['\0'; 3];
        for (slot, c) in key.chars().take(3).enumerate() {
            start[slot] = c;
            let (word, bit) = Self::place(start);
            self.0[word] |= bit;
        }
    }

    /// Whether some phrase may begin with the first three of these letters. `letters` is folded the same way.
    pub fn any_with(&self, letters: impl Iterator<Item = char>) -> bool {
        let mut start = ['\0'; 3];
        for (slot, c) in start.iter_mut().zip(letters) {
            *slot = c;
        }
        let (word, bit) = Self::place(start);
        self.0[word] & bit != 0
    }

    fn place(start: [char; 3]) -> (usize, u64) {
        let hash = start.iter().fold(0u32, |hash, c| (hash ^ *c as u32).wrapping_mul(0x9E37_79B1).rotate_left(15));
        ((hash >> 22) as usize, 1 << (hash >> 16 & 63))
    }
}

/// Web addresses, e-mails, paths and file names: words inside them are not prose and must not be rewritten.
pub(super) fn is_technical(chunk: &str) -> bool {
    if !chunk.bytes().any(|b| matches!(b, b'.' | b'/' | b'\\' | b'@' | b':' | b'#')) {
        return false;
    }
    let chunk = chunk.trim_matches(|c: char| is_phrase_punctuation(c) || matches!(c, '(' | ')' | '"' | '«' | '»'));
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

/// Answers "is this byte part of an address, a path or a file name". Meant to be asked from left to right: the last answer is
/// kept, so a text without a single space is still read only once.
pub(super) struct Technical<'t> {
    text: &'t str,
    last: Cell<(usize, usize, bool)>,
}

impl<'t> Technical<'t> {
    pub fn new(text: &'t str) -> Self {
        Technical { text, last: Cell::new((0, 0, false)) }
    }

    pub fn contains(&self, at: usize) -> bool {
        let (start, end, answer) = self.last.get();
        if (start..end).contains(&at) {
            return answer;
        }
        let floor = if at >= end { end } else { 0 };
        let start = self.text[floor..at].rfind(char::is_whitespace).map_or(floor, |space| floor + space);
        let end = self.text[at..].find(char::is_whitespace).map_or(self.text.len(), |space| at + space);
        let answer = is_technical(self.text[start..end].trim_start());
        self.last.set((start, end, answer));
        answer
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
    fn starts_let_every_beginning_of_a_phrase_through() {
        let mut starts = Starts::default();
        starts.add("email");
        starts.add("كب");
        let any = |word: &str| starts.any_with(word.chars());
        for word in ["e", "em", "ema", "emails", "emaciated", "ك", "كب"] {
            assert!(any(word), "{word}");
        }
        for word in ["", "m", "el", "emu", "كبش", "ب"] {
            assert!(!any(word), "{word}");
        }
    }

    #[test]
    fn technical_places_are_found_from_any_position() {
        let text = "شوف https://a.com/x، و report.pdf هنا";
        let technical = Technical::new(text);
        let inside = |at: &usize| technical.contains(*at);
        let places: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        let expected = |at: usize| !text[at..].starts_with(' ') && ["https", "report"].iter().any(|w| {
            let from = text.find(w).unwrap();
            (from..from + text[from..].find(' ').unwrap()).contains(&at)
        });
        for order in [places.clone(), places.iter().rev().copied().collect()] {
            for at in order.iter().filter(|at| !text[**at..].starts_with(' ')) {
                assert_eq!(inside(at), expected(*at), "{at}");
            }
        }
    }
}
