//! Search that forgives how Arabic is really typed: hamzas, taa marbuta, diacritics, tatweel, Arabic digits.

/// The form that is stored next to the text and compared with the query. Never shown to the user.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut gap = false;
    for c in text.chars().filter(|&c| !is_ignored(c)) {
        if c.is_whitespace() {
            gap = !out.is_empty();
            continue;
        }
        if std::mem::take(&mut gap) {
            out.push(' ');
        }
        out.extend(fold(c).to_lowercase());
    }
    out
}

/// Every word has to appear somewhere; the order does not matter.
pub fn words(query: &str) -> Vec<String> {
    const MAX_WORDS: usize = 12;
    normalize(query).split(' ').filter(|word| !word.is_empty()).take(MAX_WORDS).map(String::from).collect()
}

/// Diacritics, tatweel, the lone hamza and invisible direction marks.
fn is_ignored(c: char) -> bool {
    matches!(c,
        '\u{0610}'..='\u{061a}' | '\u{0621}' | '\u{0640}' | '\u{064b}'..='\u{065f}' | '\u{0670}'
        | '\u{06d6}'..='\u{06dc}' | '\u{06df}'..='\u{06e8}' | '\u{06ea}'..='\u{06ed}'
        | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn fold(c: char) -> char {
    match c {
        'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
        'ى' | 'ئ' | 'ی' => 'ي',
        'ؤ' => 'و',
        'ة' => 'ه',
        'ک' => 'ك',
        '؟' => '?',
        '،' => ',',
        '؛' => ';',
        '٠'..='٩' => digit(c, '٠'),
        '۰'..='۹' => digit(c, '۰'),
        other => other,
    }
}

fn digit(c: char, zero: char) -> char {
    char::from(b'0' + (u32::from(c) - u32::from(zero)) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_spellings_of_the_same_words_meet() {
        for (a, b) in [
            ("إيميلي", "ايميلي"),
            ("أحمد", "احمد"),
            ("آخر", "اخر"),
            ("فاتورة", "فاتوره"),
            ("على", "علي"),
            ("مسؤول", "مسوول"),
            ("شئ", "شيء"),
            ("مُحَمَّد", "محمد"),
            ("كـــلام", "كلام"),
            ("الـ Meeting", "ال meeting"),
            ("٢٠٢٦", "2026"),
            ("۱۲", "12"),
            ("ليه؟", "ليه?"),
            ("\u{200f}Google\u{200e}", "google"),
            ("  سطر\n\nجديد\t", "سطر جديد"),
            ("یک", "يك"),
        ] {
            assert_eq!(normalize(a), normalize(b), "{a} / {b}");
        }
    }

    #[test]
    fn different_words_stay_different() {
        for (a, b) in [("كلام", "سلام"), ("report", "reports"), ("ب", "ت"), ("🎉", "🎈"), ("1", "2")] {
            assert_ne!(normalize(a), normalize(b), "{a} / {b}");
        }
        assert_eq!(normalize("🎉 VAT 15٪"), "🎉 vat 15٪");
    }

    #[test]
    fn a_query_becomes_words() {
        assert_eq!(words(" الـ report  بتاع أحمد "), ["ال", "report", "بتاع", "احمد"]);
        assert!(words("").is_empty());
        assert!(words(" \u{200f}ـَّ\n").is_empty());
        assert_eq!(words(&"كلمة ".repeat(5_000)).len(), 12);
    }
}
