//! Finds the user's own phrases (replacement sources, snippet triggers) in a text. Plain text only, never patterns, so a
//! backslash or a bracket is just a character. Case, Arabic spelling variants, "e-mail"/"email" and attached و/ال/ب/ل do
//! not get in the way (R53).
use super::arabic::{clitics, Clitic};
use super::chars::*;
use super::tokens::{word_spans, Span, Starts, Technical};
use std::collections::BTreeMap;
use std::ops::Bound;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    /// Replacements: punctuation inside the phrase counts ("C++", "R&D"), and ال may be attached.
    Literal,
    /// Snippet triggers: punctuation is ignored. No ال, because "the address" is a word and "my address" is the trigger.
    Spoken,
}

/// A phrase reduced to what is compared: the letters in one string, and where the words were separated.
#[derive(Default)]
struct Phrase {
    key: String,
    breaks: Vec<Break>,
    /// Symbols right before and after the words: "@name", "C++".
    lead: String,
    tail: String,
}

#[derive(Clone, Copy)]
struct Break {
    at: usize,
    /// A space must meet a space or a hyphen; a hyphen may also be missing ("e-mail" = "email").
    space: bool,
}

enum Joint {
    Space,
    Hyphen,
    Symbol(String),
    LineBreak,
}

fn joint(gap: &str) -> Joint {
    if gap.contains(['\n', '\r']) {
        return Joint::LineBreak;
    }
    let symbols: String = gap.chars().filter(|c| !c.is_whitespace() && !is_direction_mark(*c)).collect();
    match symbols.as_str() {
        "" => Joint::Space,
        "-" | "\u{2010}" | "\u{2011}" if symbols.len() == gap.len() => Joint::Hyphen,
        _ => Joint::Symbol(symbols),
    }
}

impl Phrase {
    fn parse(text: &str, style: Style) -> Option<Phrase> {
        let text = text.trim();
        let spans = word_spans(text);
        let (first, last) = (spans.first()?, spans.last()?);
        let mut phrase = Phrase::default();
        if style == Style::Literal {
            phrase.lead = text[..first.start].to_string();
            phrase.tail = text[last.end..].to_string();
        }
        phrase.push_word(&text[first.clone()], style);
        for pair in spans.windows(2) {
            match joint(&text[pair[0].end..pair[1].start]) {
                Joint::Hyphen => phrase.push_break(false),
                Joint::Symbol(symbols) if style == Style::Literal => phrase.key.push_str(&symbols),
                _ => phrase.push_break(true),
            }
            phrase.push_word(&text[pair[1].clone()], style);
        }
        (!phrase.key.is_empty()).then_some(phrase)
    }

    fn push_word(&mut self, word: &str, style: Style) {
        let from = self.key.len();
        fold_into(&mut self.key, word);
        if style == Style::Spoken && self.key[from..].contains('\'') {
            let clean = self.key[from..].replace('\'', "");
            self.key.truncate(from);
            self.key.push_str(&clean);
        }
    }

    fn push_break(&mut self, space: bool) {
        self.breaks.push(Break { at: self.key.len(), space });
    }

    /// Same letters is not enough: "the rapist" must not match "therapist".
    fn same_words(&self, other: &Phrase) -> bool {
        let covered = |a: &[Break], b: &[Break]| {
            a.iter().filter(|x| x.space).all(|x| b.iter().any(|y| y.at == x.at))
        };
        covered(&self.breaks, &other.breaks) && covered(&other.breaks, &self.breaks)
    }

    fn has_symbols(&self) -> bool {
        !self.lead.is_empty() || !self.tail.is_empty() || self.key.contains(|c: char| !c.is_alphanumeric() && c != '_' && c != '\'')
    }

    fn letters(&self) -> usize {
        self.key.chars().count()
    }
}

pub(super) struct Matcher {
    style: Style,
    phrases: Vec<(usize, Phrase)>,
    by_key: BTreeMap<String, Vec<usize>>,
    starts: Starts,
    /// Sources without a single letter ("،", "😂"): found by their characters.
    symbols: Vec<(usize, String)>,
}

pub(super) enum Part<'t> {
    Text(&'t str),
    Hit(Hit<'t>),
}

pub(super) struct Hit<'t> {
    /// Position of the phrase in the list the matcher was built from.
    pub index: usize,
    pub clitic: Option<Clitic>,
    /// The "'s" left over from "client's".
    pub possessive: &'t str,
}

/// A place in the text where a phrase may start.
#[derive(Clone, Copy)]
struct Here<'t, 's> {
    text: &'t str,
    /// The words from here to the end.
    spans: &'s [Span],
    /// Nothing before this byte may be used: it belongs to the previous match.
    floor: usize,
    technical: &'s Technical<'t>,
}

struct Found<'t> {
    hit: Hit<'t>,
    words: usize,
    start: usize,
    end: usize,
}

impl Matcher {
    pub fn new<'a>(sources: impl Iterator<Item = &'a str>, style: Style) -> Matcher {
        let mut matcher = Matcher { style, phrases: vec![], by_key: BTreeMap::new(), starts: Starts::default(), symbols: vec![] };
        for (index, source) in sources.enumerate() {
            match Phrase::parse(source, style) {
                Some(phrase) => {
                    let slot = matcher.phrases.len();
                    matcher.starts.add(&phrase.key);
                    matcher.by_key.entry(phrase.key.clone()).or_default().push(slot);
                    matcher.phrases.push((index, phrase));
                }
                None if style == Style::Literal && !source.trim().is_empty() => {
                    matcher.symbols.push((index, source.trim().to_string()));
                }
                None => {}
            }
        }
        matcher
    }

    pub fn is_empty(&self) -> bool {
        self.phrases.is_empty() && self.symbols.is_empty()
    }

    /// Cuts the text into what matched and what lies between. One pass, so nothing that was put in is looked at again.
    pub fn split<'t>(&self, text: &'t str) -> Vec<Part<'t>> {
        let spans = word_spans(text);
        let technical = Technical::new(text);
            let mut parts = vec![];
        let (mut done, mut i) = (0, 0);
        while i < spans.len() {
            let start = spans[i].start;
            let found = self.find(Here { text, spans: &spans[i..], floor: done, technical: &technical });
            let gap_end = found.as_ref().map_or(start, |f| f.start);
            if !self.symbols.is_empty() && !technical.contains(start) {
                self.split_symbols(text, &mut done, gap_end, &mut parts);
            }
            match found {
                Some(found) => {
                    if done < found.start {
                        parts.push(Part::Text(&text[done..found.start]));
                    }
                    done = found.end;
                    i += found.words;
                    parts.push(Part::Hit(found.hit));
                }
                None => i += 1,
            }
        }
        if !self.symbols.is_empty() {
            self.split_symbols(text, &mut done, text.len(), &mut parts);
        }
        if done < text.len() {
            parts.push(Part::Text(&text[done..]));
        }
        parts
    }

    fn split_symbols<'t>(&self, text: &'t str, done: &mut usize, until: usize, parts: &mut Vec<Part<'t>>) {
        // Everything before the last word has been looked at already.
        let from = text[*done..until].rfind(continues_word).map_or(*done, |at| *done + at);
        for (at, _) in text[from..until].char_indices().map(|(at, c)| (from + at, c)) {
            if at < *done {
                continue;
            }
            let Some((index, symbol)) = self.symbols.iter().find(|(_, s)| text[at..until].starts_with(s.as_str())) else {
                continue;
            };
            if *done < at {
                parts.push(Part::Text(&text[*done..at]));
            }
            parts.push(Part::Hit(Hit { index: *index, clitic: None, possessive: "" }));
            *done = at + symbol.len();
        }
    }

    /// The longest phrase that starts here; without an attached clitic if both are possible.
    fn find<'t>(&self, here: Here<'t, '_>) -> Option<Found<'t>> {
        let first = &here.text[here.spans[0].clone()];
        let mut best = self.extend(here, None, "", first);
        if !first.starts_with(is_arabic_letter) {
            return best;
        }
        for (clitic, rest) in clitics(first) {
            let mut consider = |clitic, article| {
                let found = self.extend(here, Some(clitic), article, rest);
                if found.as_ref().map_or(0, |f| f.words) > best.as_ref().map_or(0, |f| f.words) {
                    best = found;
                }
            };
            consider(clitic, "");
            if let Some(without) = clitic.release_article() {
                consider(without, "ال");
            }
        }
        best
    }

    /// Adds one word after the other for as long as some phrase still begins like that.
    fn extend<'t>(&self, here: Here<'t, '_>, clitic: Option<Clitic>, article: &str, first: &str) -> Option<Found<'t>> {
        // Up to the apostrophe, so that "x's" is still seen as x.
        let letters = first.chars().filter_map(fold).take_while(|c| *c != '\'').map(lower);
        if !self.starts.any_with(article.chars().chain(letters)) {
            return None;
        }
        let mut said = Phrase { key: article.to_string(), ..Phrase::default() };
        said.push_word(first, self.style);
        let mut best = None;
        for (n, span) in here.spans.iter().enumerate() {
            if let Some(found) = self.lookup(here, &said, clitic, n) {
                best = Some(found);
            }
            if !self.is_start_of_a_key(&said.key) {
                break;
            }
            let Some(next) = here.spans.get(n + 1) else { break };
            match joint(&here.text[span.end..next.start]) {
                Joint::Space => said.push_break(true),
                Joint::Hyphen => said.push_break(false),
                Joint::Symbol(symbols) => said.key.push_str(&symbols),
                Joint::LineBreak => break,
            }
            said.push_word(&here.text[next.clone()], self.style);
        }
        best
    }

    fn is_start_of_a_key(&self, key: &str) -> bool {
        let after = self.by_key.range::<str, _>((Bound::Included(key), Bound::Unbounded));
        after.take(2).any(|(k, _)| k.len() > key.len() && k.starts_with(key))
    }

    fn lookup<'t>(&self, here: Here<'t, '_>, said: &Phrase, clitic: Option<Clitic>, last: usize) -> Option<Found<'t>> {
        let Here { text, spans, .. } = here;
        let word = &text[spans[last].clone()];
        let (slots, possessive) = match self.by_key.get(&said.key) {
            Some(slots) => (slots, 0),
            None => (self.by_key.get(said.key.strip_suffix("'s")?)?, word.len() - word.rfind(is_apostrophe)?),
        };
        let end = spans[last].end - possessive;
        let start = spans[0].start;
        slots.iter().find_map(|slot| {
            let (index, phrase) = &self.phrases[*slot];
            let fits = phrase.same_words(said)
                && text[here.floor..start].ends_with(&phrase.lead)
                && text[end..].starts_with(&phrase.tail)
                && (phrase.has_symbols() || !here.technical.contains(start))
                && clitic.is_none_or(|c| self.may_carry(phrase, c));
            fits.then(|| Found {
                hit: Hit { index: *index, clitic, possessive: &text[end..end + possessive] },
                words: last + 1,
                start: start - phrase.lead.len(),
                end: end + possessive.max(phrase.tail.len()),
            })
        })
    }

    /// Short words are too easily part of another one: "احد" is not in "واحد", nor "ليد" in "وليد".
    fn may_carry(&self, phrase: &Phrase, clitic: Clitic) -> bool {
        if !phrase.key.starts_with(is_arabic_letter) {
            return false;
        }
        match self.style {
            Style::Literal if clitic.has_article() => phrase.letters() >= 3,
            Style::Spoken if clitic.has_article() => false,
            _ => phrase.letters() >= 4,
        }
    }
}
