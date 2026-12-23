//! The little Arabic words that stick to the front of the next one (ال، و، ف، ب، ل، ك), and the space that belongs
//! between them and an English word: "الـ meeting", "بالـ client", "و email".
use super::chars::*;
use super::tokens::{word_spans, Technical};

/// What was attached in front of a word: "وبال" = و + بال.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Clitic {
    conjunction: Option<char>,
    core: &'static str,
}

const CORES: [&str; 9] = ["", "ال", "ب", "ل", "ك", "بال", "كال", "لل", "عال"];

impl Clitic {
    pub fn has_article(self) -> bool {
        self.core.len() > 2
    }

    pub fn ends_with(self, letter: char) -> bool {
        self.surface().ends_with(letter)
    }

    fn surface(self) -> String {
        self.conjunction.into_iter().chain(self.core.chars()).collect()
    }

    /// How it is written in front of Latin letters. و does not join the next letter in Arabic either, so it stands alone.
    pub fn before_latin(self) -> String {
        match (self.conjunction, self.core) {
            (Some('و'), "") => "و ".into(),
            _ => self.surface() + "ـ ",
        }
    }

    /// Glues it to a replacement in either script, without doubling the article: ال + القيود = القيود.
    pub fn attach_to(self, word: &str) -> String {
        if !first_visible(word).is_some_and(is_arabic_letter) {
            return self.before_latin() + word;
        }
        match (word.strip_prefix("ال"), self.core) {
            (Some(rest), core) if self.has_article() => Clitic { core, ..self }.surface() + rest,
            (Some(rest), "ل") => Clitic { core: "لل", ..self }.surface() + rest,
            _ => self.surface() + word,
        }
    }

    /// "لل" read as ل + a word that brings its own article: "للفاتورة" = ل + "الفاتورة".
    pub fn release_article(self) -> Option<Clitic> {
        (self.core == "لل").then_some(Clitic { core: "ل", ..self })
    }

    /// The whole of `word` is a clitic: "ال", "والـ", "ب".
    pub fn exactly(word: &str) -> Option<Clitic> {
        let word = folded(word);
        let (conjunction, core) = match word.chars().next()? {
            c @ ('و' | 'ف') => (Some(c), &word[c.len_utf8()..]),
            _ => (None, word.as_str()),
        };
        let core = CORES.into_iter().find(|c| *c == core)?;
        Some(Clitic { conjunction, core })
    }
}

/// Every way to read the start of `word` as attached words, shortest first, with what is left.
/// These are only candidates: "وليد" gives و + "ليد", and it is up to the caller to know that it is a name.
pub(super) fn clitics(word: &str) -> impl Iterator<Item = (Clitic, &str)> {
    let joined = first_letter(word).filter(|c| matches!(c, 'و' | 'ف'));
    let without = joined.and_then(|c| strip_letters(word, c.encode_utf8(&mut [0; 4])));
    let stems = [(None, Some(word)), (joined, without)].into_iter().filter_map(|(conjunction, rest)| {
        let rest = rest?;
        let first = first_letter(rest)?;
        let may_have_core = matches!(first, 'ا' | 'ب' | 'ل' | 'ك' | 'ع');
        (may_have_core || conjunction.is_some()).then_some((conjunction, rest, first))
    });
    stems.flat_map(|(conjunction, rest, first)| {
        CORES.into_iter().filter_map(move |core| {
            let possible = core.chars().next().map_or(conjunction.is_some(), |c| c == first);
            let rest = if possible { strip_letters(rest, core)? } else { return None };
            // ل + ال + لينك is written with two lams only: "للينك".
            let core = if core == "ل" && first_visible(rest) == Some('ل') { "لل" } else { core };
            Some((Clitic { conjunction, core }, rest))
        })
    })
}

fn first_letter(word: &str) -> Option<char> {
    word.chars().find_map(fold)
}

/// `word` without the letters of `prefix`, ignoring tashkeel and tatweel. None if nothing would be left.
fn strip_letters<'a>(word: &'a str, prefix: &str) -> Option<&'a str> {
    let mut wanted = prefix.chars().peekable();
    for (at, c) in word.char_indices() {
        let Some(c) = fold(c) else { continue };
        match wanted.next() {
            None => return Some(&word[at..]),
            Some(w) if w == c => {}
            Some(_) => return None,
        }
    }
    None
}

/// "المmeeting", "الـmeeting", "ال meeting" -> "الـ meeting"; "بالـclient" -> "بالـ client"; "وemail" -> "و email".
/// Looks only at the point where Arabic letters touch an English word, so plain Arabic is never changed.
pub(super) fn fix_articles(text: &str) -> String {
    if !has_arabic(text) || !has_latin(text) {
        return text.to_string();
    }
    let spans = word_spans(text);
    let technical = Technical::new(text);
    let mut out = String::with_capacity(text.len() + 32);
    let mut copied = 0;
    for (i, span) in spans.iter().enumerate() {
        let word = &text[span.clone()];
        if !word.starts_with(is_arabic_letter) {
            continue;
        }
        let next = spans.get(i + 1).map(|n| (&text[span.end..n.start], &text[n.clone()]));
        let (fixed, resume) = match word.find(is_latin_letter) {
            Some(at) if word[..at].chars().all(is_arabic_part) => (glued(&word[..at], &word[at..]), span.start + at),
            Some(_) => continue,
            None => match next {
                Some((gap, latin)) if is_spaces(gap) && latin.starts_with(is_latin_letter) => {
                    let Some(fixed) = detached(word, latin) else { continue };
                    (fixed, span.end + gap.len())
                }
                _ => continue,
            },
        };
        if technical.contains(span.start) {
            continue;
        }
        out.push_str(&text[copied..span.start]);
        out.push_str(&fixed);
        copied = resume;
    }
    out.push_str(&text[copied..]);
    out
}

fn is_arabic_part(c: char) -> bool {
    is_arabic_letter(c) || is_mark(c) || c == TATWEEL
}

fn is_spaces(gap: &str) -> bool {
    !gap.is_empty() && gap.chars().all(|c| c == ' ' || c == '\u{00A0}')
}

/// Arabic letters with an English word right behind them. Returns what goes in front of the English word.
fn glued(arabic: &str, latin: &str) -> String {
    const VERB_PREFIXES: [&str; 12] = ["ه", "ح", "هن", "هي", "هت", "حن", "حي", "حت", "بن", "بي", "بت", "ي"];
    let base = arabic.trim_end_matches(TATWEEL);
    if let Some(clitic) = Clitic::exactly(base).or_else(|| article_and_first_letter(base, latin)) {
        return clitic.before_latin();
    }
    let joins = base.len() < arabic.len() || VERB_PREFIXES.contains(&base);
    format!("{base}{} ", if joins { "ـ" } else { "" })
}

/// Arabic word, space, English word: only an article needs fixing here.
fn detached(arabic: &str, latin: &str) -> Option<String> {
    let base = arabic.trim_end_matches(TATWEEL);
    let clitic = if base.len() < arabic.len() {
        Clitic::exactly(base).or_else(|| article_and_first_letter(base, latin))
    } else {
        Clitic::exactly(base).filter(|c| matches!(c.core, "ال" | "لل"))
    };
    clitic.map(Clitic::before_latin)
}

/// "الم" + "meeting": the engine began to write "الميتنج" and changed its mind after the first letter.
fn article_and_first_letter(base: &str, latin: &str) -> Option<Clitic> {
    let latin = latin.chars().next()?.to_ascii_lowercase();
    clitics(base)
        .find(|(clitic, rest)| {
            let mut letters = rest.chars().filter_map(fold);
            clitic.has_article() && letters.next().is_some_and(|c| sounds_like(c, latin)) && letters.next().is_none()
        })
        .map(|(clitic, _)| clitic)
}

fn sounds_like(arabic: char, latin: char) -> bool {
    let sounds = match arabic {
        'ا' | 'ع' | 'ء' => "aeiou",
        'ي' => "yie",
        'و' => "wou",
        'ب' | 'پ' => "bp",
        'ت' | 'ط' | 'ث' => "t",
        'ج' | 'چ' | 'گ' | 'غ' => "gj",
        'ح' | 'ه' => "h",
        'خ' | 'ك' | 'ق' => "ckq",
        'د' | 'ض' | 'ذ' => "d",
        'ر' => "r",
        'ز' | 'ظ' => "z",
        'س' | 'ص' => "sc",
        'ش' => "sc",
        'ف' | 'ڤ' => "fvp",
        'ل' => "l",
        'م' => "m",
        'ن' => "n",
        _ => return false,
    };
    sounds.contains(latin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_article_gets_its_space() {
        for (input, expected) in [
            ("المmeeting بكرة", "الـ meeting بكرة"),
            ("الmeeting", "الـ meeting"),
            ("الـmeeting", "الـ meeting"),
            ("المـ meeting", "الـ meeting"),
            ("المـmeeting", "الـ meeting"),
            ("ال meeting", "الـ meeting"),
            ("الـ  meeting", "الـ meeting"),
            ("والـmeeting", "والـ meeting"),
            ("والmeeting", "والـ meeting"),
            ("وال meeting", "والـ meeting"),
            ("بالـclient", "بالـ client"),
            ("بالclient", "بالـ client"),
            ("بالكclient", "بالـ client"),
            ("فالـclient", "فالـ client"),
            ("كالـclient", "كالـ client"),
            ("للـclient", "للـ client"),
            ("للclient", "للـ client"),
            ("لل client", "للـ client"),
            ("وللـclient", "وللـ client"),
            ("عالـemail", "عالـ email"),
            ("بـclient", "بـ client"),
            ("بclient", "بـ client"),
            ("لـAhmed", "لـ Ahmed"),
            ("وemail", "و email"),
            ("فemail", "فـ email"),
            ("هنcancel الـorder", "هنـ cancel الـ order"),
            ("«الـmeeting»، والـreport.", "«الـ meeting»، والـ report."),
            ("الـVAT والـKPIs", "الـ VAT والـ KPIs"),
        ] {
            assert_eq!(fix_articles(input), expected, "{input}");
            assert_eq!(fix_articles(expected), expected, "must not change again: {expected}");
        }
    }

    /// Audit P2-17: "الىGoogle" used to become "الـ Google".
    #[test]
    fn a_real_word_glued_to_english_only_gets_a_space() {
        for (input, expected) in [
            ("الىGoogle", "الى Google"),
            ("إلىGoogle", "إلى Google"),
            ("فيGoogle", "في Google"),
            ("عايزmeeting", "عايز meeting"),
        ] {
            assert_eq!(fix_articles(input), expected);
        }
    }

    #[test]
    fn everything_else_is_left_alone() {
        for text in [
            "",
            "الموضوع ده خلصان",
            "المدير قال الاجتماع بكرة",
            "على بال Sara حاجة",
            "الأستاذ Ahmed جه",
            "ألم Sara زاد",
            "الم Sara زاد",
            "الـ meeting بتاع الـ client",
            "الـ15% دي",
            "https://example.com/الملفfile",
            "C:\\شغل\\ملفfinal",
            "ahmed@example.com",
            "meetingات",
            "ال",
            "الـ",
        ] {
            assert_eq!(fix_articles(text), text);
        }
    }

    #[test]
    fn clitics_offer_every_reading() {
        let readings = |w| clitics(w).map(|(c, rest)| (c.surface(), rest.to_string())).collect::<Vec<_>>();
        let has = |w, clitic: &str, rest: &str| readings(w).contains(&(clitic.into(), rest.into()));
        assert!(has("والريبورت", "وال", "ريبورت"));
        assert!(has("وبالفايل", "وبال", "فايل"));
        assert!(has("للكلاينت", "لل", "كلاينت"));
        assert!(has("للينك", "لل", "لينك"));
        assert!(has("الـفاتورة", "ال", "فاتورة"));
        assert!(readings("محمد").is_empty());
        assert!(readings("و").is_empty());
    }

    #[test]
    fn attaching_never_doubles_the_article() {
        let attach = |clitic: &str, word: &str| Clitic::exactly(clitic).unwrap().attach_to(word);
        assert_eq!(attach("ال", "ميزانية"), "الميزانية");
        assert_eq!(attach("ال", "الميزانية"), "الميزانية");
        assert_eq!(attach("وبال", "الميزانية"), "وبالميزانية");
        assert_eq!(attach("ل", "الميزانية"), "للميزانية");
        assert_eq!(attach("ل", "ميزانية"), "لميزانية");
        assert_eq!(attach("و", "invoice"), "و invoice");
        assert_eq!(attach("ال", "invoice"), "الـ invoice");
        assert_eq!(attach("و", "الـ invoice"), "والـ invoice");
        assert_eq!(attach("ب", "500"), "بـ 500");
    }
}
