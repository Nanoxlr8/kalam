//! Taking off what the engine put around the words, hesitation sounds, and the spoken "new line" / "سطر جديد".
use super::chars::*;
use super::tokens::{word_spans, Technical};

/// Code fences and quotes around the whole answer, invisible marks, and odd line ends. The words are not looked at.
pub(super) fn unwrap_answer(raw: &str) -> String {
    let text = plain_line_ends(raw);
    let mut rest = text.trim();
    // A fenced answer can be quoted inside, or the other way round.
    for _ in 0..3 {
        let inner = without_quotes(without_fence(rest)).trim();
        if inner == rest {
            break;
        }
        rest = inner;
    }
    rest.to_string()
}

/// Selected text may have quotes of its own, so for a voice edit only a fence is taken off.
pub(super) fn unwrap_edit(raw: &str) -> String {
    without_fence(plain_line_ends(raw).trim()).trim().to_string()
}

fn plain_line_ends(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().filter(|c| !is_direction_mark(*c)).peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\u{0085}' | '\u{2028}' => out.push('\n'),
            '\u{2029}' => out.push_str("\n\n"),
            c => out.push(c),
        }
    }
    out
}

fn without_fence(text: &str) -> &str {
    const FENCE: &str = "```";
    let Some(body) = text.strip_prefix(FENCE) else {
        // Only the closing fence survived.
        return text.strip_suffix(FENCE).filter(|t| !t.contains(FENCE)).unwrap_or(text);
    };
    let body = match body.find(FENCE) {
        Some(at) if at + FENCE.len() == body.len() => &body[..at],
        // Text goes on after the block: the fence is part of what was said.
        Some(_) => return text,
        None => body,
    };
    match body.split_once('\n') {
        Some((language, code)) if is_language_name(language) => code,
        _ => body,
    }
}

fn is_language_name(line: &str) -> bool {
    line.trim().chars().all(|c| c.is_ascii_alphanumeric() || "+-#._".contains(c))
}

/// Quotes around everything, but not `"yes" and "no"`. Single quotes may be apostrophes, so they stay.
fn without_quotes(text: &str) -> &str {
    const PAIRS: [(char, char); 6] = [('"', '"'), ('“', '”'), ('„', '“'), ('”', '”'), ('«', '»'), ('`', '`')];
    PAIRS
        .iter()
        .find_map(|(open, close)| {
            let inner = text.strip_prefix(*open)?.strip_suffix(*close)?;
            (!inner.contains([*open, *close])).then_some(inner)
        })
        .unwrap_or(text)
}

/// Removes the sounds people make while thinking (امم، اااه، um, uh, erm) and the commas that came with them.
/// "اه" stays: in Egypt it means yes. So does "هممم", which people do write on purpose.
pub(super) fn strip_fillers(text: &str) -> String {
    let spans = word_spans(text);
    let technical = Technical::new(text);
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut capitalise = false;
    for (i, span) in spans.iter().enumerate() {
        let word = &text[span.clone()];
        let neighbour = |j: Option<usize>| j.and_then(|j| spans.get(j)).map_or("", |s| &text[s.clone()]);
        let joined = text[..span.start].ends_with('-') || text[span.end..].starts_with('-');
        let is_sound =
            !joined && is_filler(word, neighbour(i.checked_sub(1)), neighbour(Some(i + 1))) && !technical.contains(span.start);
        if !is_sound {
            if capitalise {
                out.push_str(&text[copied..span.start]);
                push_capitalised(&mut out, word, technical.contains(span.start));
                copied = span.end;
                capitalise = false;
            }
            continue;
        }
        out.push_str(&text[copied..span.start]);
        let gap_end = spans.get(i + 1).map_or(text.len(), |s| s.start);
        let starts_sentence = begins_sentence(&out);
        capitalise |= starts_sentence && word.starts_with(char::is_uppercase);
        copied = gap_end - close_gap(&mut out, &text[span.end..gap_end], starts_sentence).len();
    }
    out.push_str(&text[copied..]);
    out
}

fn is_filler(word: &str, before: &str, after: &str) -> bool {
    let in_a_sound = |c: char| matches!(c, 'ا' | 'أ' | 'إ' | 'آ' | 'ه' | 'م' | TATWEEL) || "uhermUHERM".contains(c) || is_mark(c);
    if !word.chars().all(in_a_sound) {
        return false;
    }
    let letters: String = word.chars().filter(|c| *c != TATWEEL && !is_mark(*c)).collect();
    if letters.starts_with(is_arabic_letter) {
        return is_arabic_filler(&letters, before, after);
    }
    let shouted = letters.len() > 1 && letters.chars().all(|c| c.is_ascii_uppercase());
    let mut squeezed: Vec<char> = letters.to_ascii_lowercase().chars().collect();
    squeezed.dedup();
    // Capitals are an abbreviation (UM, ERM); "mm" is a unit.
    !shouted && matches!(squeezed.as_slice(), ['u', 'm'] | ['u', 'h'] | ['u', 'h', 'm'] | ['e', 'r', 'm'])
}

fn is_arabic_filler(word: &str, before: &str, after: &str) -> bool {
    let sounds = word.trim_start_matches(['ا', 'أ', 'إ', 'آ']);
    let vowels = word[..word.len() - sounds.len()].chars().map(|c| if c == 'آ' { 2 } else { 1 }).sum::<usize>();
    let hums = sounds.chars().filter(|c| *c == 'م').count();
    if hums > 0 && hums == sounds.chars().count() {
        // "مم" is millimetres and "أمم" is nations: "الأمم المتحدة", "كاس امم افريقيا".
        return hums >= 3 || (hums == 2 && matches!(word.chars().next(), Some('ا' | 'آ')) && !speaks_of_nations(before, after));
    }
    vowels >= 3 && sounds.chars().all(|c| c == 'ه')
}

fn speaks_of_nations(before: &str, after: &str) -> bool {
    const BEFORE: [&str; 8] = ["كاس", "بطوله", "دوري", "عصبه", "هيئه", "تصفيات", "نهائيات", "بين"];
    const AFTER: [&str; 9] =
        ["افريقيا", "اوروبا", "اوربا", "اسيا", "متحده", "العالم", "الارض", "اخري", "كتيره"];
    BEFORE.contains(&folded(before).as_str()) || AFTER.contains(&folded(after).as_str())
}

fn begins_sentence(written: &str) -> bool {
    let line = written.rsplit('\n').next().unwrap_or("").trim_end();
    line.is_empty() || line.ends_with(|c| is_sentence_end(c) || is_open_bracket(c) || matches!(c, '"' | '“' | '«' | '•'))
}

/// `gap` is what follows the removed sound. Decides which of the punctuation around it still makes sense, and returns the
/// part of the gap that must still be copied.
fn close_gap<'t>(out: &mut String, gap: &'t str, starts_sentence: bool) -> &'t str {
    let rest = gap.trim_start_matches(|c| is_phrase_punctuation(c) || c == ' ');
    let dropped = &gap[..gap.len() - rest.len()];
    let end_mark = dropped.trim().trim_end_matches([',', '،']);
    let ends_sentence = !end_mark.contains("..") && end_mark.ends_with(is_sentence_end);
    if ends_sentence && !starts_sentence {
        out.truncate(out.trim_end().trim_end_matches(is_comma).len());
        out.push_str(end_mark);
    }
    let at_end = rest.is_empty() && !gap.ends_with(' ');
    if at_end || rest.starts_with(['\n', ')', ']', '"', '”', '»']) {
        out.truncate(out.trim_end_matches(|c| c == ' ' || is_comma(c)).len());
    } else if dropped.contains(' ') && out.ends_with(|c: char| !c.is_whitespace() && !is_open_bracket(c)) {
        out.push(' ');
    }
    rest
}

fn push_capitalised(out: &mut String, word: &str, technical: bool) {
    let mut chars = word.chars();
    match chars.next() {
        // "iPhone" and "npm.org" are spelled that way on purpose.
        Some(first) if !technical && !chars.as_str().contains(char::is_uppercase) => {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
        _ => out.push_str(word),
    }
}

/// "…أحمد. سطر جديد. عايز…" -> a line break. Only when the words stand alone between pauses, so "أول سطر جديد في الملف"
/// is still a sentence.
pub(super) fn spoken_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut start, mut after_break) = (0, false);
    let mut numbered = false;
    for (at, c) in text.char_indices().chain([(text.len(), '\n')]) {
        if !is_pause(c) || at < start {
            continue;
        }
        let phrase = &text[start..at];
        let end = (at + c.len_utf8()).min(text.len());
        match break_for(phrase).filter(|_| !numbered) {
            Some(line_break) => {
                if !after_break {
                    out.truncate(out.trim_end().len());
                }
                out.push_str(line_break);
                // The punctuation after the command belongs to the command.
                start = text.len() - text[end..].trim_start_matches(|c: char| is_pause(c) || c.is_whitespace()).len();
                after_break = true;
                numbered = false;
            }
            None => {
                out.push_str(&text[start..end]);
                start = end;
                if !phrase.trim().is_empty() {
                    after_break = false;
                }
                // "1. New line" is an item of a list about new lines.
                numbered = c == '.' && phrase.trim().chars().all(|c| c.is_numeric()) && !phrase.trim().is_empty();
            }
        }
    }
    out
}

fn is_pause(c: char) -> bool {
    is_phrase_punctuation(c) || matches!(c, '\n' | '\u{2013}' | '\u{2014}')
}

fn break_for(phrase: &str) -> Option<&'static str> {
    let phrase = phrase.trim();
    if phrase.is_empty() || phrase.len() > 40 {
        return None;
    }
    match folded(phrase).replace('-', " ").as_str() {
        "new line" | "newline" | "سطر جديد" | "سطر جديده" | "نيو لاين" => Some("\n"),
        "new paragraph" | "فقره جديده" | "فقره جديد" | "نيو باراجراف" => Some("\n\n"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_and_quotes_around_the_answer_go() {
        for (raw, expected) in [
            ("  hello  ", "hello"),
            ("```\nأهلا\n```", "أهلا"),
            ("```text\nأهلا\nبيك\n```", "أهلا\nبيك"),
            ("```hello```", "hello"),
            ("```\nأهلا", "أهلا"),
            ("أهلا\n```", "أهلا"),
            ("\"ابعتلي الـ report\"", "ابعتلي الـ report"),
            ("“مرحبا”", "مرحبا"),
            ("«مرحبا»", "مرحبا"),
            ("`npm install`", "npm install"),
            ("```\n\"hi\"\n```", "hi"),
            ("a\r\nb\rc\u{2028}d\u{2029}e\u{85}f", "a\nb\nc\nd\n\ne\nf"),
            ("\u{200F}VAT\u{200E} لازم\u{FEFF}", "VAT لازم"),
            ("", ""),
            ("```", ""),
            ("\"\"", ""),
        ] {
            assert_eq!(unwrap_answer(raw), expected, "{raw:?}");
        }
    }

    #[test]
    fn quotes_and_fences_that_were_spoken_stay() {
        for text in [
            "\"Yes\" and \"no\"",
            "قال «نعم» ومشي",
            "```rust\nfn main() {}\n```\nده الكود",
            "it's 5 o'clock",
            "'tis the clients'",
            "\"",
            "«أول» و«تاني»",
            "👨‍👩‍👧 العيلة",
        ] {
            assert_eq!(unwrap_answer(text), text);
        }
        assert_eq!(unwrap_edit("\"quoted name\""), "\"quoted name\"");
        assert_eq!(unwrap_edit("```\n\"quoted name\"\n```"), "\"quoted name\"");
    }

    #[test]
    fn hesitation_sounds_go_with_their_commas() {
        for (said, expected) in [
            ("امم، انا عايز اتنين", "انا عايز اتنين"),
            ("انا امممم عايز", "انا عايز"),
            ("انا، اااه، عايز", "انا، عايز"),
            ("عايز اتنين، امم.", "عايز اتنين."),
            ("تمام. ااااه... نكمل بكرة", "تمام. نكمل بكرة"),
            ("امـــم يعني", "يعني"),
            ("ليه؟ امم؟ ماشي", "ليه؟ ماشي"),
            ("ممم طيب إممم ماشي", "طيب ماشي"),
            ("Um, let me see", "Let me see"),
            ("um let me see", "let me see"),
            ("I want, uh, two", "I want, two"),
            ("I want uh two", "I want two"),
            ("So uhm the erm client", "So the client"),
            ("Okay. Umm. Let's go", "Okay. Let's go"),
            ("What is, um?", "What is?"),
            ("Um, iPhone is here", "iPhone is here"),
            ("Um, uh, so yes", "So yes"),
            ("1. um the first\n2. the second, uh\n3. last", "1. the first\n2. the second\n3. last"),
            ("(um maybe)", "(maybe)"),
            ("umm", ""),
            ("امم. اااه", ""),
        ] {
            assert_eq!(strip_fillers(said), expected, "{said}");
        }
    }

    #[test]
    fn words_that_only_look_like_sounds_stay() {
        for text in [
            "", "اه تمام", "آه طبعا", "ااه", "الأمم المتحدة", "أمم كتيرة", "كاس امم افريقيا", "كأس امم 2025", "5 مم", "10 mm",
            "uh-huh", "uh-oh", "UM and ERM", "err on the side", "umbrella", "هههههه", "هممم", "امام", "ام احمد", "hmm okay",
            "album", "um@example.com", "شد الهمم", "ماما", "آمين", "إيه", "إيييه",
        ] {
            assert_eq!(strip_fillers(text), text);
        }
    }

    #[test]
    fn spoken_line_breaks_between_pauses() {
        for (said, expected) in [
            ("أهلا يا أحمد. سطر جديد. ابعتلي الملف", "أهلا يا أحمد.\nابعتلي الملف"),
            ("Dear Ahmed, new line, how are you?", "Dear Ahmed,\nhow are you?"),
            ("خلصنا. فقرة جديدة. نبدأ", "خلصنا.\n\nنبدأ"),
            ("Done. New paragraph. Next", "Done.\n\nNext"),
            ("أول، سطر جديد، سطر جديد، تاني", "أول،\n\nتاني"),
            ("line one\nNew line.\nline two", "line one\nline two"),
            ("سطر جديد", "\n"),
            ("New line.", "\n"),
            ("خلصنا. سطر جديد", "خلصنا.\n"),
            ("سطر جديد، ابدأ", "\nابدأ"),
            ("one — new-line — two", "one —\ntwo"),
            ("تمام؟ سطر جديد! ماشي", "تمام؟\nماشي"),
        ] {
            assert_eq!(spoken_breaks(said), expected, "{said}");
        }
    }

    #[test]
    fn line_break_words_inside_a_sentence_are_words() {
        for text in [
            "", "...", "هنبدأ من أول سطر جديد.", "Add a new line of products.", "ابدأ فقرة جديدة عن المبيعات",
            "the \"new line\", please", "1. New line\n2. New paragraph", "10.30 وبعدين v2.0", "a. b. c",
        ] {
            assert_eq!(spoken_breaks(text), text);
        }
    }
}
