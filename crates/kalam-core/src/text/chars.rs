//! What a character is, and the one folding used everywhere text is compared (never for text that is typed).

/// Arabic letters, their extended forms and presentation forms. Not digits, not punctuation, not diacritics.
pub(super) fn is_arabic_letter(c: char) -> bool {
    matches!(c,
        '\u{0620}'..='\u{063F}' | '\u{0641}'..='\u{064A}' | '\u{066E}'..='\u{066F}' | '\u{0671}'..='\u{06D3}'
        | '\u{06D5}' | '\u{06EE}'..='\u{06EF}' | '\u{06FA}'..='\u{06FC}' | '\u{06FF}' | '\u{0750}'..='\u{077F}'
        | '\u{08A0}'..='\u{08C7}' | '\u{FB50}'..='\u{FBB1}' | '\u{FBD3}'..='\u{FD3D}' | '\u{FD50}'..='\u{FDFB}'
        | '\u{FE70}'..='\u{FEFC}')
}

pub(super) const TATWEEL: char = '\u{0640}';

pub(super) fn is_latin_letter(c: char) -> bool {
    c.is_ascii_alphabetic()
        || (matches!(c, '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}') && c != '\u{00D7}' && c != '\u{00F7}')
}

/// Marks that sit on the previous letter: tashkeel, Quranic signs, combining accents.
pub(super) fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{0610}'..='\u{061A}' | '\u{064B}'..='\u{065F}' | '\u{0670}'
        | '\u{06D6}'..='\u{06DC}' | '\u{06DF}'..='\u{06E8}' | '\u{06EA}'..='\u{06ED}')
}

/// Invisible direction marks and byte-order marks. Speech never contains them, and they break file names, terminals and search.
pub(super) fn is_direction_mark(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'
        | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
}

pub(super) fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '\u{02BC}')
}

/// Asked for every character of every pass, so the two scripts we expect are answered without the Unicode tables.
#[inline]
pub(super) fn starts_word(c: char) -> bool {
    match c {
        '\0'..='\u{7F}' => c.is_ascii_alphanumeric() || c == '_',
        // The Arabic letters, tatweel among them.
        '\u{0620}'..='\u{064A}' => true,
        _ => c.is_alphanumeric(),
    }
}

#[inline]
pub(super) fn continues_word(c: char) -> bool {
    starts_word(c) || (!c.is_ascii() && (is_mark(c) || is_joiner(c)))
}

/// Ends a sentence. The ellipsis is left out on purpose: people trail off in the middle of one.
pub(super) fn is_sentence_end(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '\u{061F}' | '\u{06D4}' | '\u{203C}'..='\u{2049}' | '\u{3002}')
}

pub(super) fn is_comma(c: char) -> bool {
    matches!(c, ',' | '\u{060C}' | ';' | '\u{061B}')
}

pub(super) fn is_open_bracket(c: char) -> bool {
    matches!(c, '(' | '[' | '{' | '<')
}

pub(super) fn is_close_bracket(c: char) -> bool {
    matches!(c, ')' | ']' | '}' | '>')
}

/// Every way an app or a snippet can break a line. Word uses \r, \u{7} (table cell) and \u{B} (break inside a paragraph).
pub(super) fn is_line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{7}' | '\u{B}' | '\u{C}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Punctuation that ends or separates phrases, in both scripts.
pub(super) fn is_phrase_punctuation(c: char) -> bool {
    is_sentence_end(c) || is_comma(c) || matches!(c, ':' | '\u{2026}')
}

/// Letters people and engines spell differently for the same word: أإآٱ->ا, ة->ه, ى->ي, Persian forms, Arabic digits.
/// `None` = the character does not count when comparing (tashkeel, tatweel, joiners, direction marks).
#[inline]
pub(super) fn fold(c: char) -> Option<char> {
    match c {
        '\0'..='\u{7F}' => Some(c),
        'أ' | 'إ' | 'آ' => Some('ا'),
        'ة' => Some('ه'),
        'ى' => Some('ي'),
        TATWEEL => None,
        'ء'..='ي' => Some(c),
        _ => fold_rare(c),
    }
}

fn fold_rare(c: char) -> Option<char> {
    if is_mark(c) || is_joiner(c) || is_direction_mark(c) {
        return None;
    }
    Some(match c {
        'ٱ' => 'ا',
        'ی' => 'ي',
        'ک' => 'ك',
        '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
        '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
        '\u{2019}' | '\u{02BC}' => '\'',
        _ => c,
    })
}

/// Lower-cased and folded copy, for comparing.
pub(super) fn folded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    fold_into(&mut out, text);
    out
}

pub(super) fn fold_into(out: &mut String, text: &str) {
    out.extend(text.chars().filter_map(fold).map(lower));
}

/// Lower case, one letter for one letter: "İ" is plain "i".
pub(super) fn lower(c: char) -> char {
    match c {
        '\0'..='\u{7F}' => c.to_ascii_lowercase(),
        '\u{0600}'..='\u{06FF}' => c,
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

/// First char that is not a mark, tatweel or invisible.
pub(super) fn first_visible(text: &str) -> Option<char> {
    text.chars().find(|c| !is_mark(*c) && !is_joiner(*c) && !is_direction_mark(*c))
}

pub(super) fn has_arabic(text: &str) -> bool {
    text.chars().any(is_arabic_letter)
}

pub(super) fn has_latin(text: &str) -> bool {
    text.chars().any(is_latin_letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_unifies_spelling_variants() {
        for (a, b) in [
            ("إيميلي", "ايميلي"),
            ("فاتورة", "فاتوره"),
            ("على", "علي"),
            ("مُحَمَّد", "محمد"),
            ("الـــميزانية", "الميزانيه"),
            ("Email", "email"),
            ("٢٠٢٦", "2026"),
            ("client’s", "client's"),
            ("\u{200F}VAT\u{200E}", "vat"),
        ] {
            assert_eq!(folded(a), folded(b), "{a} vs {b}");
        }
        assert_ne!(folded("عام"), folded("عم"));
        assert_ne!(folded("سؤال"), folded("سوال"), "ؤ is a different spelling, not a variant");
    }

    #[test]
    fn letters_exclude_digits_punctuation_and_marks() {
        assert!("ابجدهوزحطيكلمنپچڤگأإآةىئءؤ".chars().all(is_arabic_letter));
        assert!(!"،؛؟٪٠١٢٣ًٌٍَُِّْـ".chars().any(is_arabic_letter));
        assert!("éÜñz".chars().all(is_latin_letter));
        assert!(!"×÷1_ع".chars().any(is_latin_letter));
    }
}
