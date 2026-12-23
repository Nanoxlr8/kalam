//! The user's own replacements and snippets.
use super::arabic::Clitic;
use super::chars::*;
use super::matcher::{Matcher, Part, Style};
use super::tokens::word_spans;
use crate::settings::{Replacement, Snippet};
use std::collections::HashMap;

/// A stretch of the text and who may still change it.
#[derive(Debug, PartialEq)]
pub(super) enum Piece {
    Open(String),
    /// Written by a replacement: no loanword may touch it, a snippet trigger may still be made of it.
    Fixed(String),
    /// A snippet body: exactly what the user saved.
    Sealed(String),
}

impl Piece {
    fn text(&self) -> &str {
        match self {
            Piece::Open(t) | Piece::Fixed(t) | Piece::Sealed(t) => t,
        }
    }
}

pub(super) fn join(pieces: &[Piece]) -> String {
    pieces.iter().map(Piece::text).collect()
}

pub(super) struct Replacements<'a> {
    list: &'a [Replacement],
    matcher: Matcher,
}

impl<'a> Replacements<'a> {
    pub fn new(list: &'a [Replacement]) -> Self {
        Replacements { list, matcher: Matcher::new(list.iter().map(|r| r.from.as_str()), Style::Literal) }
    }

    /// One pass over the open pieces. What a replacement wrote is never replaced again.
    pub fn apply(&self, pieces: Vec<Piece>) -> Vec<Piece> {
        if self.matcher.is_empty() {
            return pieces;
        }
        let mut out = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let Piece::Open(text) = piece else {
                out.push(piece);
                continue;
            };
            for part in self.matcher.split(&text) {
                match part {
                    Part::Text(text) => push_open(&mut out, text),
                    Part::Hit(hit) => {
                        let to = attach(hit.clitic, &self.list[hit.index].to) + hit.possessive;
                        push_fixed(&mut out, to);
                    }
                }
            }
        }
        out
    }
}

fn attach(clitic: Option<Clitic>, word: &str) -> String {
    match clitic {
        Some(clitic) if !word.is_empty() => clitic.attach_to(word),
        _ => word.to_string(),
    }
}

/// Text that follows something the user chose to delete must not leave two spaces, or a space before a comma.
fn push_open(out: &mut Vec<Piece>, text: &str) {
    let after_deletion = matches!(out.last(), Some(Piece::Fixed(t)) if t.is_empty());
    let text = if after_deletion { tidy_after_deletion(out, text) } else { text };
    out.push(Piece::Open(text.to_string()));
}

fn tidy_after_deletion<'t>(out: &mut [Piece], text: &'t str) -> &'t str {
    let before = out.iter_mut().rev().nth(1);
    let Some(Piece::Open(before)) = before else { return text.strip_prefix(' ').unwrap_or(text) };
    if before.ends_with(' ') && text.starts_with(|c: char| is_phrase_punctuation(c) || c.is_whitespace()) {
        before.pop();
    }
    text
}

fn push_fixed(out: &mut Vec<Piece>, text: String) {
    if let (Some(Piece::Open(before)), true) = (out.last_mut(), text.starts_with(is_arabic_letter)) {
        // "الـ meeting" became Arabic again: "الـ اجتماع" is written "الاجتماع".
        if before.ends_with("ـ ") {
            before.truncate(before.len() - "ـ ".len());
        }
    }
    out.push(Piece::Fixed(text));
}

pub(super) struct Snippets<'a> {
    /// Only the usable ones: with a trigger and a body.
    list: Vec<&'a Snippet>,
    matcher: Matcher,
    whole: HashMap<String, usize>,
}

impl<'a> Snippets<'a> {
    pub fn new(snippets: &'a [Snippet]) -> Self {
        let list: Vec<&Snippet> = snippets.iter().filter(|s| !s.text.is_empty()).collect();
        let mut whole = HashMap::new();
        for (index, snippet) in list.iter().enumerate() {
            let letters = letters_only(&snippet.trigger);
            if !letters.is_empty() {
                whole.entry(letters).or_insert(index);
            }
        }
        let matcher = Matcher::new(list.iter().map(|s| s.trigger.as_str()), Style::Spoken);
        Snippets { list, matcher, whole }
    }

    /// The whole dictation is one trigger: the saved text, untouched, line breaks and all.
    pub fn whole(&self, text: &str) -> Option<&'a str> {
        // Nobody's trigger is longer than this; do not copy a ten-minute dictation to find out.
        if self.whole.is_empty() || text.len() > 1000 {
            return None;
        }
        self.whole.get(&letters_only(text)).map(|index| self.list[*index].text.as_str())
    }

    /// Triggers inside a sentence. Bodies are sealed, so a trigger inside another snippet's text is not expanded.
    pub fn expand(&self, pieces: Vec<Piece>) -> Vec<Piece> {
        if self.matcher.is_empty() {
            return pieces;
        }
        let mut out = vec![];
        let mut open = String::new();
        for piece in pieces {
            match piece {
                Piece::Open(text) | Piece::Fixed(text) => open.push_str(&text),
                sealed => {
                    self.expand_text(&std::mem::take(&mut open), &mut out);
                    out.push(sealed);
                }
            }
        }
        self.expand_text(&open, &mut out);
        out
    }

    fn expand_text(&self, text: &str, out: &mut Vec<Piece>) {
        for part in self.matcher.split(text) {
            out.push(match part {
                Part::Text(text) => Piece::Open(text.to_string()),
                Part::Hit(hit) => Piece::Sealed(attach(hit.clitic, &self.list[hit.index].text) + hit.possessive),
            });
        }
    }
}

/// "My e-mail!" and "my email" are the same trigger.
fn letters_only(text: &str) -> String {
    let mut out = String::new();
    for span in word_spans(text) {
        fold_into(&mut out, &text[span]);
    }
    out.retain(|c| c != '\'' && c != '_');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replaced(text: &str, list: &[(&str, &str)]) -> String {
        let list: Vec<Replacement> = list.iter().map(|(f, t)| Replacement { from: (*f).into(), to: (*t).into() }).collect();
        join(&Replacements::new(&list).apply(vec![Piece::Open(text.into())])).trim_end().to_string()
    }

    fn snippets(list: &[(&str, &str)]) -> Vec<Snippet> {
        list.iter().map(|(t, b)| Snippet { trigger: (*t).into(), text: (*b).into() }).collect()
    }

    fn expanded(text: &str, list: &[(&str, &str)]) -> String {
        let list = snippets(list);
        join(&Snippets::new(&list).expand(vec![Piece::Open(text.into())]))
    }

    /// R53 and audit P0-2: a replacement to `C:\Users\me` used to kill the worker.
    #[test]
    fn r53_replacements_are_plain_text() {
        for (from, to) in [
            ("path", r"C:\Users\me"),
            ("path", r"\1 \g<0> $1 ${name}"),
            ("path", "a(b[c{d*"),
            ("path", "سطر\nتاني"),
        ] {
            assert_eq!(replaced("open the path now", &[(from, to)]), format!("open the {to} now"));
        }
        assert_eq!(replaced("a.c abc", &[("a.c", "X")]), "X abc");
        assert_eq!(replaced(r"open C:\temp now", &[(r"C:\temp", "D:")]), "open D: now");
        assert_eq!(replaced("بكتب C++ و R&D", &[("C++", "Rust"), ("R&D", "البحث")]), "بكتب Rust و البحث");
        assert_eq!(replaced("كلام، تاني، هنا", &[("،", ",")]), "كلام, تاني, هنا");
        assert_eq!(replaced("تمام 😂 😂", &[("😂", "")]), "تمام");
    }

    #[test]
    fn r53_arabic_matches_with_attached_words_and_spelling_variants() {
        let fatoura = [("فاتورة", "invoice")];
        for (text, expected) in [
            ("الفاتورة وصلت", "الـ invoice وصلت"),
            ("وفاتورة تانية", "و invoice تانية"),
            ("والفاتورة", "والـ invoice"),
            ("بفاتوره", "بـ invoice"),
            ("للفاتورة", "للـ invoice"),
            ("فاتوره، فاتورةٌ", "invoice، invoice"),
            ("الـــفاتورة", "الـ invoice"),
            ("فاتورتي", "فاتورتي"),
            ("الفواتير", "الفواتير"),
        ] {
            assert_eq!(replaced(text, &fatoura), expected);
        }
        assert_eq!(replaced("والمرتبات للموظفين", &[("مرتبات", "رواتب")]), "والرواتب للموظفين");
        assert_eq!(replaced("ابعتها لأحمد", &[("احمد", "محمود")]), "ابعتها لمحمود");
        assert_eq!(replaced("القيوود اتراجعت", &[("قيوود", "القيود")]), "القيود اتراجعت");
        assert_eq!(replaced("للفاتورة", &[("الفاتورة", "الإيصال")]), "للإيصال");
        assert_eq!(replaced("إلى مكتب علي", &[("على", "Ali")]), "إلى مكتب Ali");
    }

    /// Replacing too much is worse than replacing too little.
    #[test]
    fn short_sources_never_match_inside_another_word() {
        assert_eq!(replaced("واحد وليد ورق", &[("احد", "X"), ("ليد", "LED"), ("رق", "Y")]), "واحد وليد ورق");
        assert_eq!(replaced("الليد اتحرق", &[("ليد", "LED")]), "الـ LED اتحرق");
        assert_eq!(replaced("category cat cats", &[("cat", "dog")]), "category dog cats");
        assert_eq!(replaced("the rapist", &[("therapist", "doctor")]), "the rapist");
        assert_eq!(replaced("my_path path", &[("path", "X")]), "my_path X");
    }

    #[test]
    fn replacements_ignore_case_hyphens_and_possessives() {
        assert_eq!(replaced("Zatca and ZATCA", &[("zatca", "ZATCA")]), "ZATCA and ZATCA");
        assert_eq!(replaced("the client's file", &[("client", "customer")]), "the customer's file");
        assert_eq!(replaced("the client’s file", &[("client", "customer")]), "the customer’s file");
        assert_eq!(replaced("send the e-mail", &[("email", "message")]), "send the message");
        assert_eq!(replaced("follow-up, follow up", &[("follow up", "متابعة")]), "متابعة, متابعة");
        assert_eq!(replaced("trial\nbalance", &[("trial balance", "TB")]), "trial\nbalance");
    }

    #[test]
    fn replacements_run_once_and_prefer_the_longest() {
        assert_eq!(replaced("a b", &[("a", "b"), ("b", "a")]), "b a");
        assert_eq!(replaced("trial balance balance", &[("balance", "رصيد"), ("trial balance", "ميزان")]), "ميزان رصيد");
        assert_eq!(replaced("x", &[("x", "1"), ("x", "2")]), "1", "the first of two equal sources wins");
    }

    #[test]
    fn deleting_a_word_leaves_clean_spaces() {
        let gone = [("basically", "")];
        assert_eq!(replaced("it is basically done", &gone), "it is done");
        assert_eq!(replaced("basically it is done", &gone), "it is done");
        assert_eq!(replaced("it is basically, done", &gone), "it is, done");
        assert_eq!(replaced("done basically", &gone), "done");
    }

    #[test]
    fn addresses_and_file_names_are_not_prose() {
        let list = [("invoice", "فاتورة"), ("example", "X")];
        let text = "https://example.com/invoice invoice@example.com invoice.pdf";
        assert_eq!(replaced(text, &list), text);
        assert_eq!(replaced("see example.com now", &[("example.com", "our site")]), "see our site now");
    }

    #[test]
    fn an_english_word_that_becomes_arabic_joins_its_article() {
        let list = [("meeting", "اجتماع")];
        assert_eq!(replaced("الـ meeting بكرة", &list), "الاجتماع بكرة");
        assert_eq!(replaced("للـ meeting", &list), "للاجتماع");
        assert_eq!(replaced("عندي meeting", &list), "عندي اجتماع");
    }

    #[test]
    fn a_whole_utterance_returns_the_body_exactly() {
        let body = "Regards,\n\tMona Ali\n\n  قسم الحسابات  \n";
        let list = snippets(&[("my signature", body), ("ايميلي", "Mona.Ali@Example.com"), ("empty", ""), ("?!", "x")]);
        let snippets = Snippets::new(&list);
        for said in ["my signature", "My signature.", "My, signature!", "«my-signature»", "MY SIGNATURE؟ "] {
            assert_eq!(snippets.whole(said), Some(body), "{said}");
        }
        for said in ["ايميلي", "إيميلي.", "أيميلى"] {
            assert_eq!(snippets.whole(said), Some("Mona.Ali@Example.com"), "{said}");
        }
        for said in ["my signature please", "empty", "?!", "", "my"] {
            assert_eq!(snippets.whole(said), None, "{said}");
        }
    }

    #[test]
    fn triggers_expand_inside_a_sentence() {
        let list = [("my e-mail", "Mona.Ali@Example.com"), ("ايميلي", "mona@x.com"), ("عنوان الشركة", "12 شارع التحرير\nالقاهرة")];
        for (text, expected) in [
            ("ابعتها على my email النهارده", "ابعتها على Mona.Ali@Example.com النهارده"),
            ("My E-Mail ده هو", "Mona.Ali@Example.com ده هو"),
            ("My e mail, please", "Mona.Ali@Example.com, please"),
            ("ده إيميلي.", "ده mona@x.com."),
            ("ابعت لإيميلي", "ابعت لـ mona@x.com"),
            ("وعنوان الشركة هو", "و12 شارع التحرير\nالقاهرة هو"),
            ("my. Email me", "my. Email me"),
            ("my emails", "my emails"),
            ("الايميلي", "الايميلي"),
        ] {
            let expected = expected.replace("و12", "و 12");
            assert_eq!(expanded(text, &list), expected, "{text}");
        }
    }

    /// Audit P1-24: triggers inside another snippet's text were expanded as well.
    #[test]
    fn a_body_is_never_expanded_again() {
        let list = [("signature", "Mona, my email"), ("my email", "m@x.com, signature")];
        assert_eq!(expanded("signature my email", &list), "Mona, my email m@x.com, signature");
    }
}
