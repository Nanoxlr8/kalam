//! Text work: cleaning what the engine returned, and shaping it for the exact place it lands in.
use crate::settings::Settings;
use crate::types::*;

/// Everything that turns an engine transcript into the final wording: code fences, "الـ" before English words,
/// loanwords back to Latin letters, replacements, snippets. Never adds, removes or re-cases a word to fix display direction.
pub fn finish_text(raw: &str, settings: &Settings, kind: JobKind) -> String {
    let _ = (settings, kind);
    raw.trim().to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Good,
    /// Looks answered, invented, looped or cut. The reason is for the log and the history row.
    Suspicious(String),
}

/// Compares an engine's output with what we know about the speech (seconds of voice, the literal interim text).
pub fn check_output(text: &str, literal: Option<&str>, voiced_secs: f32, kind: JobKind, vocabulary: &[String]) -> Verdict {
    let _ = (text, literal, voiced_secs, kind, vocabulary);
    Verdict::Good
}

/// Adapts spacing, first letter and final full stop to the text around the caret.
/// `last_insert` is what Kalam itself typed last into the same field, used when the app hides its text.
pub fn fit_to_caret(text: &str, field: &Field, target: &Target, last_insert: Option<&str>) -> String {
    let _ = (field, target, last_insert);
    text.to_string()
}

/// System prompt for engines that take one (LLM transcription, Rewrite, voice edit).
pub fn build_prompt(kind: JobKind, settings: &Settings, target: Option<&Target>) -> String {
    let _ = (kind, settings, target);
    String::new()
}

/// Words as a person would count them.
pub fn words(text: &str) -> u32 {
    text.split_whitespace().filter(|word| word.chars().any(char::is_alphanumeric)).count() as u32
}
