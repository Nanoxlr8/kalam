//! The live words on the pill. They arrive as "everything so far, or its end", many times a second. Lines that are already
//! on screen must not jump, so the start of the text is kept even after the sender has cut it off.
use std::cmp::Reverse;

/// The sender only cuts off the start of long texts; a short text that begins differently was corrected.
const LONG: usize = 100;
/// Enough letters to recognise the start of the text again.
const HEAD: usize = 24;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Words {
    text: String,
    rtl: Option<bool>,
}

impl Words {
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Decided by the first letter of the dictation and then kept, so that the lines never change sides.
    pub fn is_rtl(&self) -> Option<bool> {
        self.rtl
    }

    /// True if there is something new to show.
    pub fn update(&mut self, newest: &str) -> bool {
        let newest = newest.split_whitespace().collect::<Vec<_>>().join(" ");
        if newest.is_empty() {
            let changed = !self.text.is_empty();
            *self = Words::default();
            return changed;
        }
        let kept = self.start_of(&newest).unwrap_or(0);
        if self.text[kept..] == newest {
            return false;
        }
        self.text.truncate(kept);
        self.text.push_str(&newest);
        self.rtl = self.rtl.or_else(|| starts_rtl(&self.text));
        true
    }

    /// Drops lines that have scrolled away. `at` is where a line on screen begins, so the others keep their breaks.
    pub fn forget_before(&mut self, at: usize) {
        if self.text.is_char_boundary(at) {
            self.text.drain(..at);
        }
    }

    /// Where `newest` begins in the text we show.
    fn start_of(&self, newest: &str) -> Option<usize> {
        if newest.chars().count() < LONG {
            return None;
        }
        let head_end = newest.char_indices().nth(HEAD).map_or(newest.len(), |(i, _)| i);
        let starts = self.text.match_indices(&newest[..head_end]).map(|(i, _)| i);
        // The same words can be said twice: take the place where most of the text agrees.
        starts.max_by_key(|&i| (common_prefix(&self.text[i..], newest), Reverse(i)))
    }
}

fn common_prefix(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

/// Direction of the first letter that has one. Digits and punctuation do not decide.
pub fn starts_rtl(text: &str) -> Option<bool> {
    text.chars().find(|c| c.is_alphabetic()).map(is_rtl_letter)
}

fn is_rtl_letter(c: char) -> bool {
    matches!(u32::from(c), 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_follows_the_first_letter() {
        assert_eq!(starts_rtl("ابعت الـ invoice"), Some(true));
        assert_eq!(starts_rtl("Google عامل مشكلة"), Some(false));
        assert_eq!(starts_rtl("«12» VAT لازم"), Some(false));
        assert_eq!(starts_rtl("3. — "), None);
    }

    #[test]
    fn corrections_replace_short_texts() {
        let mut words = Words::default();
        assert!(words.update("um hello"));
        assert!(words.update("hello there"));
        assert_eq!(words.text(), "hello there");
        assert!(!words.update("  hello   there "));
        assert!(words.update(""));
        assert_eq!(words, Words::default());
    }

    #[test]
    fn a_cut_start_is_kept_so_that_lines_do_not_jump() {
        let all: Vec<String> = (0..80).map(|i| format!("كلمة{i}")).collect();
        let mut words = Words::default();
        for end in 1..=all.len() {
            // What the orchestrator sends: the last 160 letters, from a whole word on.
            let mut first = 0;
            while all[first..end].join(" ").chars().count() > 160 {
                first += 1;
            }
            words.update(&all[first..end].join(" "));
            assert_eq!(words.text(), all[..end].join(" "));
        }
        assert_eq!(words.is_rtl(), Some(true));
    }

    #[test]
    fn repeated_words_do_not_confuse_it() {
        let mut words = Words::default();
        let said = "yes yes yes ".repeat(20);
        words.update(said.trim());
        words.update(&format!("{} no", &said.trim()[120..]));
        assert!(words.text().ends_with("yes no"), "{}", words.text());
        assert!(words.text().len() <= said.len() + 3);
    }

    #[test]
    fn lines_that_scrolled_away_are_forgotten() {
        let mut words = Words::default();
        words.update("واحد اتنين تلاتة");
        words.forget_before("واحد ".len());
        assert_eq!(words.text(), "اتنين تلاتة");
        words.forget_before(1);
        assert_eq!(words.text(), "اتنين تلاتة", "never cuts through a letter");
    }
}
