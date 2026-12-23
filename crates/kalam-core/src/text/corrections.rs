//! Learns from the user: compares a text with their corrected version and finds words worth adding to the dictionary.
use super::normalize_for_search;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    pub from: String,
    pub to: String,
}

/// Longer changes are rewriting, not spelling.
const MAX_WORDS: usize = 3;
const MAX_SUGGESTIONS: usize = 5;
/// The comparison needs words × words steps.
const MAX_COMPARED: usize = 1500;

pub fn suggest(old: &str, new: &str) -> Vec<Suggestion> {
    let (old, new) = (split(old), split(new));
    if old.len() > MAX_COMPARED || new.len() > MAX_COMPARED {
        return vec![];
    }
    let mut found: Vec<Suggestion> = vec![];
    for (from, to) in changes(&old, &new) {
        let useful = !from.is_empty() && !to.is_empty() && from.len() <= MAX_WORDS && to.len() <= MAX_WORDS;
        let pair = Suggestion { from: from.join(" "), to: to.join(" ") };
        let spelled_differently = normalize_for_search(&pair.from) != normalize_for_search(&pair.to);
        if useful && spelled_differently && !found.contains(&pair) {
            found.push(pair);
        }
    }
    // Many changes at once mean that the sentence was rewritten.
    if found.len() > MAX_SUGGESTIONS { vec![] } else { found }
}

fn split(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '#' | '%' | '\u{0640}')))
        .filter(|word| !word.is_empty())
        .collect()
}

/// Runs of words that differ, found through the longest common sequence.
fn changes<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(Vec<&'a str>, Vec<&'a str>)> {
    let width = new.len() + 1;
    let mut common = vec![0u16; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i * width + j] = if old[i] == new[j] {
                common[(i + 1) * width + j + 1] + 1
            } else {
                common[(i + 1) * width + j].max(common[i * width + j + 1])
            };
        }
    }
    let mut runs = vec![];
    let (mut from, mut to) = (vec![], vec![]);
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            runs.push((std::mem::take(&mut from), std::mem::take(&mut to)));
            (i, j) = (i + 1, j + 1);
        } else if j == new.len() || (i < old.len() && common[(i + 1) * width + j] >= common[i * width + j + 1]) {
            from.push(old[i]);
            i += 1;
        } else {
            to.push(new[j]);
            j += 1;
        }
    }
    runs.push((from, to));
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(old: &str, new: &str) -> Vec<(String, String)> {
        suggest(old, new).into_iter().map(|s| (s.from, s.to)).collect()
    }

    fn pair(from: &str, to: &str) -> (String, String) {
        (from.into(), to.into())
    }

    #[test]
    fn finds_the_word_that_was_heard_wrong() {
        assert_eq!(pairs("ابعت الفاتورة لشركة قيوط النهارده", "ابعت الفاتورة لشركة قيود النهارده"), [pair("قيوط", "قيود")]);
        assert_eq!(pairs("send it to kayod, please", "send it to Qoyod, please"), [pair("kayod", "Qoyod")]);
        assert_eq!(pairs("open trail balance now", "open trial balance now"), [pair("trail", "trial")]);
    }

    #[test]
    fn punctuation_case_and_hamza_are_not_new_words() {
        assert!(pairs("اهلا يا احمد", "أهلًا، يا أحمد.").is_empty());
        assert!(pairs("hello world", "Hello, world!").is_empty());
    }

    #[test]
    fn rewriting_added_and_deleted_words_suggest_nothing() {
        assert!(pairs("one two three four five", "a completely different sentence altogether").is_empty());
        assert!(pairs("ابعت الملف", "ابعت الملف دلوقتي").is_empty());
        assert!(pairs("ابعت الملف دلوقتي", "ابعت الملف").is_empty());
        assert!(pairs("", "").is_empty());
    }

    #[test]
    fn a_very_long_text_is_quick() {
        let old = "كلمة ".repeat(50_000);
        assert!(suggest(&old, &old).is_empty());
    }
}
