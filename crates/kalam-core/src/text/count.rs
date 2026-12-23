//! Counting words, and the form of a text that history search compares.
use super::chars::*;

/// Words as a person would count them. "الـ meeting" is one word, a lone "-" or "؟" is none.
pub fn words(text: &str) -> u32 {
    text.split(|c: char| c.is_whitespace() || matches!(c, '\u{2013}' | '\u{2014}')).filter(|w| is_word(w)).count() as u32
}

fn is_word(chunk: &str) -> bool {
    let attached_to_next = chunk.ends_with(TATWEEL) && chunk.chars().all(|c| is_arabic_letter(c) || c == TATWEEL);
    !attached_to_next && chunk.chars().any(char::is_alphanumeric)
}

/// Same result for every way of writing the same words: case, أ/ا، ة/ه، ى/ي، tashkeel, Arabic digits, accents, punctuation.
/// Compare the normalised search against the normalised text. Emoji are kept, so they can be searched too.
pub fn normalize_for_search(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter_map(fold) {
        // Nearly every character is one of these.
        if matches!(c, 'a'..='z' | '0'..='9' | 'ا'..='ي') {
            out.push(c);
            continue;
        }
        if c.is_whitespace() || is_punctuation(c) {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        match c {
            'ؤ' => out.push('و'),
            'ئ' => out.push('ي'),
            _ => out.push(without_accent(lower(c))),
        }
    }
    out.truncate(out.trim_end().len());
    out
}

fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation()
        || is_phrase_punctuation(c)
        || matches!(c, '«' | '»' | '٪' | '٫' | '٬' | '\u{00A1}' | '\u{00BF}' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205E}')
}

fn without_accent(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' | 'ı' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ś' | 'š' | 'ş' => 's',
        'ź' | 'ž' | 'ż' => 'z',
        'ğ' => 'g',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_words_in_both_languages() {
        for (text, expected) in [
            ("", 0),
            ("   \n\t ", 0),
            ("؟ ... - — 😂 «»", 0),
            ("مرحبا", 1),
            ("ابعتلي الـ report بكرة", 3),
            ("والـ meeting، بالـ client", 2),
            ("I'm here, don't go", 4),
            ("الساعة 10:30 يوم 5/3", 4),
            ("follow-up e-mail", 2),
            ("كلمة—كلمة", 2),
            ("1. أول\n2. تاني", 4),
            ("محمد و أحمد", 3),
            ("نعم 😂 لا", 2),
        ] {
            assert_eq!(words(text), expected, "{text}");
        }
    }

    #[test]
    fn search_finds_every_spelling() {
        for (query, text) in [
            ("ايميل", "ابعتلي الإيميل"),
            ("فاتوره", "الفاتورةُ رقم ٥"),
            ("رقم 5", "الفاتورةُ رقم ٥"),
            ("علي", "على المكتب"),
            ("MEETING", "الـ meeting بكرة"),
            ("10:30", "الساعة 10:30"),
            ("cafe", "Café Riche"),
            ("e-mail", "my e mail"),
            ("😂", "ماشي 😂"),
            ("احمد@x", "أحمد@x.com"),
        ] {
            let (query, text) = (normalize_for_search(query), normalize_for_search(text));
            assert!(text.contains(&query), "{query} in {text}");
        }
        assert_eq!(normalize_for_search("  أهلًا،،  وسهلًا!! "), "اهلا وسهلا");
        assert_eq!(normalize_for_search("؟!"), "");
        assert!(!normalize_for_search("سوق").contains(&normalize_for_search("شوق")));
    }
}
