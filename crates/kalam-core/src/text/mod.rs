//! Text work: cleaning what the engine returned, and shaping it for the exact place it lands in.
//!
//! Order of use: `check_output` on the engine's text, `finish_text` for the final wording, `fit_to_caret` for the field.
//! Every rule is one pass over the text, so a ten-minute dictation costs a few milliseconds.
mod arabic;
mod caret;
mod chars;
mod clean;
mod common_words;
pub mod corrections;
mod count;
mod guard;
mod lexicon;
mod loanwords;
mod matcher;
mod phrases;
mod prompt;
mod tokens;

#[cfg(test)]
mod tests;

pub use caret::fit_to_caret;
pub use count::{normalize_for_search, words};
pub use guard::{check_output, Verdict};
pub use prompt::build_prompt;

use crate::settings::Settings;
use crate::types::*;
use loanwords::Naturalised;
use phrases::{join, Piece, Replacements, Snippets};
use std::collections::HashMap;

/// Everything that turns an engine transcript into the final wording: code fences, "الـ" before English words,
/// loanwords back to Latin letters, replacements, snippets, spoken line breaks. Never adds, removes or re-cases a word to
/// fix display direction.
///
/// The result can be a bare line break ("سطر جديد" said alone) or empty (only "امم" was said).
pub fn finish_text(raw: &str, settings: &Settings, kind: JobKind) -> String {
    if kind == JobKind::EditSelection {
        // The user's own text, changed on request: their dictionary was not asked for.
        return arabic::fix_articles(&clean::unwrap_edit(raw));
    }
    let snippets = Snippets::new(&settings.snippets);
    let said = clean::strip_fillers(&clean::unwrap_answer(raw));
    if let Some(body) = snippets.whole(&said) {
        return body.to_string();
    }

    // Snippets come first because their triggers are matched as they were said, and once more at the end because a
    // replacement may have repaired one.
    let text = arabic::fix_articles(&clean::spoken_breaks(&said));
    let replacements = Replacements::new(&settings.replacements);
    let mut pieces = replacements.apply(snippets.expand(vec![Piece::Open(text)]));
    if settings.latinize_loanwords {
        pieces = replacements.apply(latinize(pieces, settings));
    }
    let untouched = !pieces.iter().any(|p| matches!(p, Piece::Sealed(_)));
    if let Some(body) = snippets.whole(&join(&pieces)).filter(|_| untouched) {
        return body.to_string();
    }
    trim_spaces(join(&snippets.expand(pieces)))
}

fn latinize(pieces: Vec<Piece>, settings: &Settings) -> Vec<Piece> {
    let replaced = settings.replacements.iter().flat_map(|r| [&r.from, &r.to]);
    let own = Naturalised::new(settings.vocabulary.iter().chain(replaced).map(String::as_str));
    let mut spellings = HashMap::new();
    for entry in settings.vocabulary.iter().map(|v| v.trim()) {
        spellings.entry(entry.to_ascii_lowercase()).or_insert(entry);
    }
    let spelling = |word: &str| spellings.get(&word.to_ascii_lowercase()).map(|own| own.to_string());
    pieces
        .into_iter()
        .map(|piece| match piece {
            Piece::Open(text) => Piece::Open(arabic::fix_articles(&loanwords::latinize(&text, &own, spelling))),
            piece => piece,
        })
        .collect()
}

/// Deleted words can leave a space at either end; a spoken line break there is wanted.
fn trim_spaces(text: String) -> String {
    text.trim_matches([' ', '\t']).to_string()
}

/// Words as a person would count them.
pub fn words(text: &str) -> u32 {
    text.split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric)).count() as u32
}
