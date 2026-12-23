//! Making the text belong where the caret is (R39, R43): the space before and after, a capital in the middle of a
//! sentence, the full stop in front of more text, and the places that cannot take a line break.
use super::arabic::Clitic;
use super::chars::*;
use super::common_words::is_common_word;
use super::tokens::word_spans;
use crate::types::*;

/// What kind of place the caret is in, as far as text is concerned.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Documents, chats, mail: takes line breaks.
    Page,
    /// Search box, address bar, subject line.
    Line,
    Cell,
    Prompt,
    Code,
}

impl Place {
    fn of(field: &Field, target: &Target) -> Place {
        match target.kind {
            AppKind::Terminal => Place::Prompt,
            AppKind::CodeEditor => Place::Code,
            AppKind::Spreadsheet => Place::Cell,
            _ => match field.multiline {
                Some(false) => Place::Line,
                None if is_search_name(&field.name) => Place::Line,
                _ => Place::Page,
            },
        }
    }
}

/// Browsers often do not say that a box has one line, but they do say what it is for.
fn is_search_name(name: &str) -> bool {
    const NAMES: [&str; 9] = ["search", "find", "filter", "url", "بحث", "ابحث", "البحث", "تصفيه", "العناوين"];
    word_spans(name).into_iter().any(|s| NAMES.contains(&folded(&name[s]).as_str()))
}

/// Adapts spacing, first letter and final full stop to the text around the caret.
/// `last_insert` is what Kalam itself typed last into the same field, used when the app hides its text.
///
/// With `before`, `after` and `last_insert` all `None` only the safety rules are applied (no line break in a terminal,
/// no accidental formula in a cell). That is also how to call it when the user turned smart spacing off.
pub fn fit_to_caret(text: &str, field: &Field, target: &Target, last_insert: Option<&str>) -> String {
    let place = Place::of(field, target);
    let mut body = allowed_characters(text, place);
    if body.is_empty() {
        return body;
    }
    let before = field.before.as_deref().map(|t| t.trim_end_matches(is_direction_mark));
    let after = field.after.as_deref().map(|t| t.trim_start_matches(is_direction_mark));
    let after = after.filter(|after| !(before.is_none_or(str::is_empty) && is_placeholder(after, &field.name)));
    // The line end that was selected goes back in, so our text is the last on its line.
    let restore_line_end = place == Place::Page && took_line_end(field.selection.as_deref(), after.unwrap_or(""));
    let after = if restore_line_end { "" } else { after.unwrap_or("") };
    let left = before.map_or(Left::Unknown, |before| Left::of(before, place));

    if left == Left::Middle {
        body = lower_first(body);
    }
    body.truncate(fitting_end(&body, before, after, left, place));
    if place == Place::Cell && before.is_none_or(|b| b.trim().is_empty()) {
        return keep_as_text(body);
    }

    let written = before.or(last_insert).unwrap_or("");
    let at_prompt = place == Place::Prompt && written.ends_with(['%', '❯', '➜', 'λ', '»']);
    let mut out = String::from(if at_prompt { "" } else { lead(written, &body) });
    out.push_str(&body);
    if restore_line_end && !body.ends_with('\n') {
        out.push('\n');
    } else if needs_space_after(written, &body, after) {
        out.push(' ');
    }
    out
}

/// Speech has no control characters, but a snippet can. A tab completes a command in a terminal and changes cell in a
/// spreadsheet; a line break there runs the command or fills the cell below.
fn allowed_characters(text: &str, place: Place) -> String {
    if place == Place::Page {
        return text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
    }
    let mut out = String::with_capacity(text.len());
    let lines = text.split(is_line_break).map(str::trim).filter(|line| !line.is_empty());
    for line in lines {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(line.chars().filter(|c| !is_direction_mark(*c)).filter_map(|c| match c {
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        }));
    }
    out
}

/// Some apps report the grey hint of an empty box as if it were its text.
fn is_placeholder(after: &str, name: &str) -> bool {
    const HINTS: [&str; 10] = [
        "type a message", "write a message", "send a message", "message", "type here", "search", "aa", "reply", "اكتب رساله",
        "رساله",
    ];
    let after = after.trim();
    if after.is_empty() || after.len() > 200 {
        return false;
    }
    let hint = folded(after.trim_end_matches(['.', '…']));
    folded(name.trim()) == folded(after) || HINTS.contains(&hint.as_str()) || hint.starts_with("message #")
}

/// What the text to the left of the caret means for the first letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Left {
    Unknown,
    /// Empty line, after a full stop, after "1. ".
    Start,
    /// In the middle of a sentence.
    Middle,
    /// Could be either (after a colon, an emoji, a prompt): change nothing.
    Unclear,
}

impl Left {
    fn of(before: &str, place: Place) -> Left {
        if matches!(place, Place::Prompt | Place::Code) {
            return Left::Unclear;
        }
        Left::of_line(last_line(before))
    }

    fn of_line(line: &str) -> Left {
        let line = line.trim_end();
        let Some(last) = line.chars().next_back() else { return Left::Start };
        if is_list_marker(line) {
            return Left::Start;
        }
        let rest = &line[..line.len() - last.len_utf8()];
        match last {
            '.' if rest.ends_with('.') => Left::Unclear,
            '.' if is_abbreviation(line) => Left::Middle,
            c if is_sentence_end(c) => Left::Start,
            c if is_comma(c) || c.is_alphanumeric() || is_mark(c) || c == TATWEEL => Left::Middle,
            c if is_open_bracket(c) => match Left::of_line(rest) {
                Left::Middle => Left::Middle,
                _ => Left::Unclear,
            },
            c if is_close_bracket(c) || matches!(c, '"' | '”' | '»' | '\'' | '’') => match rest.chars().next_back() {
                Some(c) if is_sentence_end(c) => Left::Start,
                Some(c) if c.is_whitespace() => Left::Unclear,
                Some(_) => Left::Middle,
                None => Left::Unclear,
            },
            '-' | '–' | '—' | '%' => Left::Middle,
            _ => Left::Unclear,
        }
    }
}

fn last_line(text: &str) -> &str {
    text.rsplit(is_line_break).next().unwrap_or("")
}

fn is_list_marker(line: &str) -> bool {
    let marker = line.trim();
    let number = marker.trim_end_matches(['.', ')', '-', ':']);
    let numbered = number.len() < marker.len()
        && number.chars().count() <= 3
        && (number.chars().all(char::is_numeric) || number.chars().count() == 1)
        && !number.is_empty();
    numbered || matches!(marker, "-" | "–" | "—" | "•" | "*" | "+" | ">" | "#" | "##" | "###" | "[ ]" | "- [ ]" | "◦" | "▪" | "·")
}

/// "e.g.", "U.S.", "Dr.": a dot that does not end the sentence.
fn is_abbreviation(line: &str) -> bool {
    const KNOWN: [&str; 14] =
        ["mr", "mrs", "ms", "dr", "eng", "prof", "vs", "etc", "inc", "ltd", "co", "no", "approx", "st"];
    let word = line.rsplit(|c: char| c.is_whitespace() || is_open_bracket(c)).next().unwrap_or("").trim_end_matches('.');
    let dotted = word.contains('.') && word.split('.').all(|part| part.chars().count() == 1 && part.chars().all(is_latin_letter));
    dotted || KNOWN.contains(&word.to_ascii_lowercase().as_str())
}

/// Lower-cases the first word only if it is known to be an ordinary word. A name, "I", "VAT" or "iPhone" is never touched,
/// and an unknown word is treated as a name.
fn lower_first(body: String) -> String {
    let spans = word_spans(&body);
    let Some(first) = spans.first().filter(|s| s.start == 0) else { return body };
    let word = &body[first.clone()];
    let mut letters = word.chars();
    let capitalised = letters.next().is_some_and(char::is_uppercase) && !letters.any(char::is_uppercase);
    let next = spans.get(1).map(|s| &body[s.clone()]);
    if !capitalised || !is_common_word(&word.to_lowercase(), next) {
        return body;
    }
    let mut out = body[..first.end].to_lowercase();
    out.push_str(&body[first.end..]);
    out
}

/// Where the text should stop: without a full stop that would land in the middle of a sentence, in front of other
/// punctuation, or in a search box.
fn fitting_end(body: &str, before: Option<&str>, after: &str, left: Left, place: Place) -> usize {
    let next = after.split(is_line_break).next().unwrap_or("").trim_start().chars().next();
    let unfinished = match next {
        None => match place {
            Place::Line => true,
            Place::Prompt | Place::Cell => is_one_sentence(body),
            Place::Page | Place::Code => false,
        },
        Some(c) if is_phrase_punctuation(c) => return end_before_punctuation(body, c),
        Some(c) if is_close_bracket(c) || matches!(c, '”' | '»' | '’') => is_one_sentence(body),
        Some('"') if before.is_some_and(opens_quote) => is_one_sentence(body),
        Some(c) => left == Left::Middle || c.is_lowercase(),
    };
    if unfinished { without_full_stop(body).len() } else { body.len() }
}

/// "؟" in front of "؟", or a comma in front of a full stop, would be said twice.
fn end_before_punctuation(body: &str, next: char) -> usize {
    let is_question = |c| matches!(c, '?' | '؟');
    let kept = without_full_stop(body);
    let last = kept.chars().next_back();
    match last {
        Some(c) if c == next || is_comma(c) || (is_question(c) && is_question(next)) => kept.len() - c.len_utf8(),
        _ => kept.len(),
    }
}

fn is_one_sentence(body: &str) -> bool {
    !without_full_stop(body).contains(|c| is_sentence_end(c) && c != '.') && !without_full_stop(body).contains(". ")
}

fn without_full_stop(body: &str) -> &str {
    match body.strip_suffix(['.', '\u{06D4}']) {
        Some(rest) if rest.ends_with(|c: char| c != '.' && !c.is_whitespace()) && !is_abbreviation(body) => rest,
        _ => body,
    }
}

/// Excel, Google Sheets and LibreOffice take a leading = + - @ for a formula, and drop a leading apostrophe. An apostrophe in
/// front is their own sign for "this is text". A plain negative number stays a number.
fn keep_as_text(body: String) -> String {
    let number = body.strip_prefix('-').is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit()) && rest.chars().all(|c| c.is_ascii_digit() || ".,%".contains(c))
    });
    if body.starts_with(['=', '+', '-', '@', '\'']) && !number { format!("'{body}") } else { body }
}

/// What has to be typed between the text that is there and ours.
fn lead(written: &str, body: &str) -> &'static str {
    let (Some(last), Some(first)) = (written.chars().next_back(), body.chars().next()) else { return "" };
    if last.is_whitespace() || last.is_control() || first.is_whitespace() || closes(body) || !leaves_space(written, last, first) {
        return "";
    }
    let word = written.rsplit(char::is_whitespace).next().unwrap_or("");
    match Clitic::exactly(word) {
        // "و" + "أحمد" is one word in Arabic, and so is "ال" + "كتاب".
        Some(_) if is_arabic_letter(first) => "",
        // "ال" + "meeting" is written "الـ meeting".
        Some(clitic) if clitic.has_article() && last != TATWEEL && is_latin_letter(first) => "ـ ",
        _ => " ",
    }
}

/// Our text begins with punctuation that belongs to the word before it. ".NET" and ".env" do not.
fn closes(body: &str) -> bool {
    let mut chars = body.chars();
    let closing = chars.next().is_some_and(|c| {
        is_phrase_punctuation(c) || is_close_bracket(c) || matches!(c, '%' | '٪' | '”' | '»' | '’')
    });
    closing && !chars.next().is_some_and(char::is_alphanumeric)
}

/// False where the next word is glued on: after "(", in a path, a web address, a number, "@", "#", at a prompt.
fn leaves_space(written: &str, last: char, first: char) -> bool {
    let previous = written.chars().rev().nth(1);
    let stands_alone = previous.is_none_or(char::is_whitespace);
    match last {
        '(' | '[' | '{' | '“' | '«' | '‘' | '„' | '/' | '\\' | '@' | '#' | '_' | '$' | '€' | '£' | '>' | '<' => false,
        '"' | '`' => !opens_quote(written),
        // "- item", but "-5" and "well-known".
        '-' => stands_alone && !first.is_ascii_digit(),
        '+' => !(stands_alone && first.is_ascii_digit()) && !in_web_address(written),
        '&' => stands_alone,
        '=' => previous.is_some_and(char::is_whitespace),
        '\'' | '*' | '~' | '^' => !stands_alone,
        ':' => !(first.is_ascii_digit() && previous.is_some_and(|c| c.is_ascii_digit())),
        '.' | '?' => !in_web_address(written),
        _ => true,
    }
}

/// The last quote sign in the line has no partner yet.
fn opens_quote(written: &str) -> bool {
    let Some(quote) = written.trim_end().chars().rev().find(|c| matches!(c, '"' | '`')) else { return false };
    last_line(written).matches(quote).count() % 2 == 1
}

fn in_web_address(written: &str) -> bool {
    let chunk = written.rsplit(char::is_whitespace).next().unwrap_or("");
    chunk.contains("://") || chunk.starts_with("www.")
}

fn needs_space_after(written: &str, body: &str, after: &str) -> bool {
    let (Some(last), Some(next)) = (body.chars().next_back(), after.chars().next()) else { return false };
    if last.is_whitespace() || is_open_bracket(last) || matches!(last, '“' | '«' | '/' | '\\') {
        return false;
    }
    match next {
        '"' | '`' => !opens_quote(written),
        '(' | '[' | '{' | '“' | '«' | '@' | '#' | '$' => true,
        c => c.is_alphanumeric(),
    }
}

/// Selecting a paragraph with a triple click takes its line end along; without it the next paragraph would move up.
fn took_line_end(selection: Option<&str>, after: &str) -> bool {
    selection.is_some_and(|s| s.ends_with(is_line_break)) && !after.is_empty() && !after.starts_with(is_line_break)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(kind: AppKind) -> Target {
        Target { kind, ..Target::default() }
    }

    /// `at` is the text of the field with "|" for the caret, or "[…]" around the selection.
    fn field(at: &str) -> Field {
        let (before, selection, after) = match at.split_once('|') {
            Some((before, after)) => (before, None, after),
            None => {
                let (before, rest) = at.split_once('⟦').expect("caret or selection");
                let (selection, after) = rest.split_once('⟧').expect("end of selection");
                (before, Some(selection.to_string()), after)
            }
        };
        Field { before: Some(before.into()), after: Some(after.into()), selection, ..Field::default() }
    }

    fn fit(at: &str, text: &str) -> String {
        fit_to_caret(text, &field(at), &target(AppKind::Document), None)
    }

    /// What the field reads after the insert.
    fn result(at: &str, text: &str) -> String {
        let f = field(at);
        f.before.clone().unwrap_or_default() + &fit(at, text) + &f.after.unwrap_or_default()
    }

    fn check(table: &[(&str, &str, &str)]) {
        for (at, text, expected) in table {
            assert_eq!(result(at, text), *expected, "typing {text:?} at {at:?}");
        }
    }

    #[test]
    fn r39_english_positions() {
        check(&[
            ("|", "Hello there.", "Hello there."),
            ("Hello there.|", "How are you?", "Hello there. How are you?"),
            ("Hello there. |", "How are you?", "Hello there. How are you?"),
            ("Is it done?|", "Please check.", "Is it done? Please check."),
            ("First we eat,|", "Then we work.", "First we eat, then we work."),
            ("I think |", "We should go.", "I think we should go."),
            ("I think|", "We should go.", "I think we should go."),
            ("Hello\n|", "How are you?", "Hello\nHow are you?"),
            ("Hello\r|", "How are you?", "Hello\rHow are you?"),
            ("1. |", "The first item.", "1. The first item."),
            ("1.|", "The first item.", "1. The first item."),
            ("- |", "The first item.", "- The first item."),
            ("Note:|", "The file is ready.", "Note: The file is ready."),
            ("I went… |", "The end.", "I went… The end."),
            ("Tools, e.g. |", "The editor.", "Tools, e.g. the editor."),
            ("Ask Dr. |", "Ahmed about it.", "Ask Dr. Ahmed about it."),
        ]);
    }

    #[test]
    fn r39_in_front_of_more_text() {
        check(&[
            ("|world", "Hello.", "Hello world"),
            ("| world", "Hello.", "Hello world"),
            ("I want |coffee", "A cup of.", "I want a cup of coffee"),
            ("The | is late", "Report.", "The report is late"),
            ("See the report|.", "And the invoice.", "See the report and the invoice."),
            ("See the report|, please", "And the invoice.", "See the report and the invoice, please"),
            ("Is it|?", "Really done?", "Is it really done?"),
            ("|How are you?", "Hello there.", "Hello there. How are you?"),
            ("We met.| Then we left.", "It was good.", "We met. It was good. Then we left."),
            ("Line one|\nLine two", "Is done.", "Line one is done.\nLine two"),
            ("one|", "two,", "one two,"),
            ("one| three", "two,", "one two, three"),
        ]);
    }

    #[test]
    fn r39_brackets_and_quotes() {
        check(&[
            ("The file (|) is here", "See attached.", "The file (see attached) is here"),
            ("(|", "See attached.", "(See attached."),
            ("He said \"|\"", "We are late.", "He said \"We are late\""),
            ("He said \"yes\"|", "And left.", "He said \"yes\" and left."),
            ("قال «|»", "إحنا اتأخرنا.", "قال «إحنا اتأخرنا»"),
            ("the clients'|", "Files", "the clients' files"),
            ("done|(maybe)", "It is", "done it is (maybe)"),
        ]);
    }

    #[test]
    fn r39_arabic_positions() {
        check(&[
            ("|", "أهلا يا أحمد.", "أهلا يا أحمد."),
            ("أهلا يا أحمد.|", "عامل إيه؟", "أهلا يا أحمد. عامل إيه؟"),
            ("عايز |بكرة", "أروح السوق.", "عايز أروح السوق بكرة"),
            ("عايز| بكرة", "أروح السوق.", "عايز أروح السوق بكرة"),
            ("| بكرة هنروح", "ابعتلي الملف.", "ابعتلي الملف. بكرة هنروح"),
            ("خلص؟|", "تمام.", "خلص؟ تمام."),
            ("أول حاجة،|", "تاني حاجة", "أول حاجة، تاني حاجة"),
            ("عندي |", "Meeting بكرة.", "عندي meeting بكرة."),
            ("عندي|", "VAT return", "عندي VAT return"),
            ("أحمد و|", "محمد جايين", "أحمد ومحمد جايين"),
            ("فتحت ال|", "كتاب", "فتحت الكتاب"),
            ("عندي ال|", "Meeting بكرة", "عندي الـ meeting بكرة"),
            ("عندي الـ|", "Meeting بكرة", "عندي الـ meeting بكرة"),
            ("عندي الـ |", "Meeting بكرة", "عندي الـ meeting بكرة"),
            ("بكام|؟", "النهارده؟", "بكام النهارده؟"),
            ("١. |", "الأول", "١. الأول"),
        ]);
    }

    #[test]
    fn r39_names_acronyms_and_i_keep_their_capitals() {
        for text in [
            "Ahmed will come", "I think so", "I'm late", "I’ll go", "VAT return", "ZATCA", "iPhone is here", "Google Drive",
            "Cairo branch", "Friday", "PDFs", "McDonald", "Will Smith", "May is fine", "Mona", "A", "New York", "Next Level",
            "Good Friday", "Trial Balance Report", "npm install", "10 files", "\"The\" word",
        ] {
            assert_eq!(fit("I think |", text), text);
        }
        for (text, expected) in [
            ("The New Cairo branch", "the New Cairo branch"),
            ("It's late", "it's late"),
            ("Don't go", "don't go"),
            ("Let’s go", "let’s go"),
            ("A new file", "a new file"),
            ("Meeting with Ahmed", "meeting with Ahmed"),
            ("Please send it", "please send it"),
        ] {
            assert_eq!(fit("I think |", text), expected);
        }
    }

    #[test]
    fn r39_paths_addresses_and_numbers_are_continued() {
        check(&[
            ("https://example.com/|", "report", "https://example.com/report"),
            ("https://example.com?q=|", "report", "https://example.com?q=report"),
            ("https://example.com|", "Is down", "https://example.com is down"),
            ("www.|", "example.com", "www.example.com"),
            ("C:\\Users\\|", "me", "C:\\Users\\me"),
            ("mail ahmed@|", "example.com", "mail ahmed@example.com"),
            ("#|", "hashtag", "#hashtag"),
            ("well-|", "known", "well-known"),
            ("a -|", "But no", "a - but no"),
            ("temperature -|", "5", "temperature -5"),
            ("call +|", "20100", "call +20100"),
            ("C++|", "Is hard", "C++ Is hard"),
            ("at 10:|", "30", "at 10:30"),
            ("file|", ".NET", "file .NET"),
            ("done|", ", and gone", "done, and gone"),
            ("done|", "؟", "done؟"),
            ("50|", "%", "50%"),
        ]);
    }

    #[test]
    fn r39_a_selection_is_replaced_in_place() {
        check(&[
            ("The ⟦report⟧ is late", "Invoice.", "The invoice is late"),
            ("The ⟦report ⟧is late", "Invoice.", "The invoice is late"),
            ("⟦everything⟧", "New text.", "New text."),
            ("⟦One paragraph.\n⟧Two.", "New text.", "New text.\nTwo."),
            ("a ⟦b\n⟧", "New", "a New"),
        ]);
    }

    /// Some apps end their text with an invisible mark, or show the grey hint as text.
    #[test]
    fn odd_reports_from_apps() {
        assert_eq!(fit("Hello \u{200F}|", "We go"), "we go");
        assert_eq!(fit("Hello\u{A0}|", "We go"), "we go");
        assert_eq!(fit("|\u{FEFF}", "We go."), "We go.");
        assert_eq!(fit("|Type a message", "Hello there."), "Hello there.");
        assert_eq!(fit("|اكتب رسالة…", "أهلا."), "أهلا.");
        assert_eq!(fit("|Message #general", "Hello."), "Hello.");
        let named = Field { name: "Write to Mona".into(), ..field("|Write to Mona") };
        assert_eq!(fit_to_caret("Hi.", &named, &target(AppKind::Chat), None), "Hi.");
    }

    #[test]
    fn hidden_text_falls_back_to_the_last_insert() {
        let unknown = Field::default();
        let fit = |text, last| fit_to_caret(text, &unknown, &target(AppKind::Generic), last);
        assert_eq!(fit("How are you?", Some("Hello there.")), " How are you?");
        assert_eq!(fit("عامل إيه؟", Some("أهلا")), " عامل إيه؟");
        assert_eq!(fit("Next", Some("Hello\n")), "Next");
        assert_eq!(fit("Next", Some("Hello ")), "Next");
        assert_eq!(fit("Next", Some("")), "Next");
        assert_eq!(fit("Next", None), "Next");
        assert_eq!(fit("\nNext", Some("Hello")), "\nNext");
        assert_eq!(fit("The capital stays", Some("Hello")), " The capital stays", "the user may have typed in between");
        let known = Field { before: Some(String::new()), ..Field::default() };
        assert_eq!(fit_to_caret("Next", &known, &target(AppKind::Chat), Some("Hello")), "Next", "the message was sent");
    }

    /// R43: nothing may be executed, and shells must not see a line break or an invisible mark.
    #[test]
    fn r43_terminals_and_editors_get_one_line() {
        let list = "1. Fix the bug.\n2. Run the tests.\n\n3. \u{200F}Commit.\n";
        for kind in [AppKind::Terminal, AppKind::CodeEditor] {
            let out = fit_to_caret(list, &Field::default(), &target(kind), None);
            assert_eq!(out, "1. Fix the bug. 2. Run the tests. 3. Commit.");
            for text in ["\n", "a\n", "\r\nb", "a\u{2028}b\u{B}c", "a\tb\u{1b}[31m\u{3}", "one\r\ntwo"] {
                let out = fit_to_caret(text, &Field::default(), &target(kind), None);
                assert!(!out.contains(|c: char| c.is_control() || is_line_break(c)), "{text:?} gave {out:?}");
            }
        }
        let shell = |before: &str, text| {
            let field = Field { before: Some(before.into()), ..Field::default() };
            fit_to_caret(text, &field, &target(AppKind::Terminal), None)
        };
        for prompt in ["PS C:\\> ", "C:\\Users\\me>", "me@pc:~$ ", "me@pc:~$", "root#", "zsh%", "❯", ""] {
            assert_eq!(shell(prompt, "git status."), "git status", "{prompt}");
        }
        assert_eq!(shell("$ git commit", "-m"), " -m");
        assert_eq!(shell("$ ", "git add ."), "git add .");
        assert_eq!(shell("$ ", "cd .."), "cd ..");
        assert_eq!(shell("$ ", "The bug is here. Fix it."), "The bug is here. Fix it.");
        let next = fit_to_caret("Then test", &Field::default(), &target(AppKind::Terminal), Some("Fix it"));
        assert_eq!(next, " Then test");
    }

    /// Audit P1-25: lists became several cells and "-5% growth" became a broken formula.
    #[test]
    fn spreadsheets_keep_the_text_in_one_cell() {
        let cell = |text| fit_to_caret(text, &Field::default(), &target(AppKind::Spreadsheet), Some("last cell"));
        for (text, expected) in [
            ("Ahmed Ali.", "Ahmed Ali"),
            ("one\ntwo\tthree", "one two three"),
            ("=SUM(A1)", "'=SUM(A1)"),
            ("+20 100 123 4567", "'+20 100 123 4567"),
            ("@Ahmed", "'@Ahmed"),
            ("- أول بند", "'- أول بند"),
            ("-500", "-500"),
            ("-1,500.50", "-1,500.50"),
            ("-5%", "-5%"),
            ("-500 ريال", "'-500 ريال"),
            ("1,500", "1,500"),
            ("Paid. Not posted.", "Paid. Not posted."),
        ] {
            assert_eq!(cell(text), expected);
        }
        let editing = Field { before: Some("Total".into()), after: Some(String::new()), ..Field::default() };
        assert_eq!(fit_to_caret("= Net", &editing, &target(AppKind::Spreadsheet), None), " = Net");
    }

    #[test]
    fn single_line_boxes() {
        let one_line = Field { multiline: Some(false), ..Field::default() };
        let named = |name: &str| Field { name: name.into(), ..Field::default() };
        let boxes = [one_line, named("Address and search bar"), named("Search"), named("بحث في الملفات")];
        for field in boxes {
            let fit = |text| fit_to_caret(text, &field, &target(AppKind::Browser), None);
            assert_eq!(fit("سعر الدولار النهارده."), "سعر الدولار النهارده");
            assert_eq!(fit("one\ntwo."), "one two");
            assert_eq!(fit("Is it open?"), "Is it open?");
            assert_eq!(fit("wait..."), "wait...");
            assert_eq!(fit("made in the U.S."), "made in the U.S.");
            assert_eq!(fit("example.com."), "example.com");
        }
        let page = Field { name: "Research notes".into(), ..Field::default() };
        assert_eq!(fit_to_caret("a.\nb.", &page, &target(AppKind::Browser), None), "a.\nb.");
        let big = Field { name: "Search notes".into(), multiline: Some(true), ..Field::default() };
        assert_eq!(fit_to_caret("a.\nb.", &big, &target(AppKind::Browser), None), "a.\nb.");
    }

    #[test]
    fn pages_keep_line_breaks_and_snippets_exactly() {
        for text in ["", " ", "\n", "Regards,\n\tMona\n", "1. a\n2. b", "😂", "\n\nNext", "؟"] {
            assert_eq!(fit("|", text), text, "{text:?}");
        }
    }
}
