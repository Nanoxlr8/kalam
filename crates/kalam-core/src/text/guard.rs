//! Did the engine write down what was said, or did it answer, invent, loop, translate or cut (R36)?
//!
//! A false alarm costs a good dictation, so every rule needs more than one sign: wording alone is only enough for things
//! nobody dictates. When the literal words are known and contain the phrase, the phrase is the user's.
use super::arabic::Clitic;
use super::chars::*;
use super::count::normalize_for_search;
use super::loanwords::latin_of;
use super::tokens::word_spans;
use crate::types::*;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Good,
    /// Looks answered, invented, looped or cut. The reason is for the log and the history row.
    Suspicious(String),
}

/// Fast speech, counted generously, and a few words for short clips where the voice detector misses the edges.
const WORDS_PER_SEC: f32 = 4.5;
const SPARE_WORDS: f32 = 6.0;

/// Compares an engine's output with what we know about the speech: seconds of voice (negative = unknown) and the literal
/// words, which may stop early if the live engine broke off. Call it on the engine's text, before `finish_text` puts
/// snippets in.
pub fn check_output(text: &str, literal: Option<&str>, voiced_secs: f32, kind: JobKind, vocabulary: &[String]) -> Verdict {
    let mode = match kind {
        JobKind::Dictate(mode) => mode,
        JobKind::EditSelection => return verdict(meta_talk(&normalize_for_search(text)).or_else(|| looped(&compare_words(text)))),
    };
    let check = Check {
        text,
        plain: normalize_for_search(text),
        words: compare_words(text),
        literal: literal.map(Literal::new).filter(|l| !l.words.is_empty()),
        voiced: if voiced_secs.is_finite() && voiced_secs >= 0.0 { Some(voiced_secs) } else { None },
        rewrite: mode == Mode::Rewrite,
        exact: mode == Mode::Exact,
    };
    verdict(
        check
            .empty()
            .or_else(|| check.silence_caption())
            .or_else(|| check.answer_opening())
            .or_else(|| check.repeats_itself())
            .or_else(|| check.wrong_script())
            .or_else(|| check.only_vocabulary(vocabulary))
            .or_else(|| check.too_many_words())
            .or_else(|| check.too_few_words())
            .or_else(|| check.different_content()),
    )
}

fn verdict(problem: Option<String>) -> Verdict {
    problem.map_or(Verdict::Good, Verdict::Suspicious)
}

struct Literal {
    plain: String,
    words: Vec<String>,
}

impl Literal {
    fn new(text: &str) -> Literal {
        Literal { plain: normalize_for_search(text), words: compare_words(text) }
    }
}

struct Check<'a> {
    text: &'a str,
    /// Lower case, no punctuation, one spelling.
    plain: String,
    words: Vec<String>,
    literal: Option<Literal>,
    voiced: Option<f32>,
    rewrite: bool,
    exact: bool,
}

impl Check<'_> {
    fn was_said(&self, phrase: &str) -> bool {
        self.literal.as_ref().is_some_and(|l| has_phrase(&l.plain, phrase))
    }

    fn too_fast(&self, words_per_sec: f32) -> bool {
        self.voiced.is_some_and(|secs| self.words.len() as f32 > secs * words_per_sec + SPARE_WORDS)
    }

    fn empty(&self) -> Option<String> {
        if !self.text.trim().is_empty() {
            return None;
        }
        let spoken = self.literal.as_ref().map_or(0, |l| units(&l.words));
        let voiced = self.voiced.unwrap_or(0.0);
        (spoken >= 2 || (self.literal.is_none() && voiced >= 1.0))
            .then(|| format!("empty although {voiced:.1} s of speech were heard"))
    }

    /// What speech models write when there is nothing to hear.
    fn silence_caption(&self) -> Option<String> {
        if is_sound_tag(self.text) {
            return Some("a sound label instead of words".into());
        }
        let credit = CREDITS.iter().any(|c| has_phrase(&self.plain, c) && !self.was_said(c))
            || (self.words.len() <= 8 && CREDIT_STARTS.iter().any(|c| self.plain.starts_with(c) && !self.was_said(c)));
        if credit {
            return Some("a subtitle credit nobody says".into());
        }
        if is_only_captions(&self.plain) {
            let spoken = self.was_said(&self.plain) && self.voiced.is_none_or(|v| v >= self.words.len() as f32 * 0.25);
            return (!spoken).then(|| "a video caption, typical for silence".into());
        }
        // Tacked on to real speech. Only the literal words can tell that it was not said.
        let literal = self.literal.as_ref()?;
        let tail = last_sentence(self.text);
        (is_only_captions(&tail) && !has_phrase(&literal.plain, &tail)).then(|| "ends with a video caption nobody said".into())
    }

    fn answer_opening(&self) -> Option<String> {
        if let Some(problem) = meta_talk(&self.plain) {
            let start: Vec<&str> = self.plain.split(' ').take(4).collect();
            return (!self.was_said(&start.join(" "))).then_some(problem);
        }
        let first_line = self.text.trim().lines().next().unwrap_or("");
        let heading = normalize_for_search(first_line.split_once(':').map_or(first_line, |(start, _)| start));
        let (opener, presenter) = opening(&heading)?;
        if self.literal.is_some() && self.was_said(presenter) {
            return None;
        }
        let about_the_text = heading.split(' ').take(14).any(|w| ABOUT_THE_TEXT.contains(w));
        let announces = first_line.trim_end().ends_with(':');
        let suspicious = match (opener, &self.literal) {
            (true, Some(_)) => true,
            (true, None) => announces || (about_the_text && first_line.contains(':')) || self.too_fast(3.0),
            (false, _) => about_the_text && first_line.contains(':') && heading.split(' ').count() <= 10,
        };
        suspicious.then(|| "begins like a chatbot's answer".into())
    }

    fn repeats_itself(&self) -> Option<String> {
        let problem = looped(&self.words)?;
        let spoken = self.literal.as_ref().is_some_and(|l| l.words.len() * 10 >= self.words.len() * 7);
        (!spoken || self.too_fast(WORDS_PER_SEC)).then_some(problem)
    }

    fn wrong_script(&self) -> Option<String> {
        let foreign = is_foreign(self.text) && !self.literal.as_ref().is_some_and(|l| is_foreign(&l.plain));
        foreign.then(|| "written in a script the user does not speak".into())
    }

    /// The vocabulary hints come back as if they had been said.
    fn only_vocabulary(&self, vocabulary: &[String]) -> Option<String> {
        let used = vocabulary_run(&self.plain, vocabulary)?;
        let as_listed = used.len() >= 3 && used.windows(2).all(|w| w[1] == w[0] + 1);
        let too_little = self.voiced.is_some_and(|v| v >= 4.0 && (self.words.len() as f32) < v * 0.5);
        (!self.was_said(&self.plain) && (as_listed || too_little)).then(|| "only words from the dictionary".into())
    }

    fn too_many_words(&self) -> Option<String> {
        let written = self.words.len() as f32;
        let (more, spare) = if self.rewrite { (2.0, 12.0) } else { (1.0, 0.0) };
        let impossible = self.voiced.is_some_and(|v| written > (v * WORDS_PER_SEC + SPARE_WORDS) * more + spare);
        let invented = match &self.literal {
            Some(literal) => {
                let spoken = literal.words.len() as f32;
                // A whisper has few voiced seconds; the literal words are the better witness.
                let confirmed = written <= (spoken * 1.3 + 3.0) * more;
                let far_more = written > (spoken * 1.6 + SPARE_WORDS) * more + spare;
                !confirmed && (impossible || (far_more && self.too_fast(3.0 * more)))
            }
            None => impossible,
        };
        invented.then(|| format!("{} words in {:.1} s of speech", self.words.len(), self.voiced.unwrap_or(0.0)))
    }

    fn too_few_words(&self) -> Option<String> {
        let literal = self.literal.as_ref()?;
        let spoken = units(&literal.words);
        let corrected = !self.exact && CORRECTIONS.iter().any(|c| has_phrase(&literal.plain, c));
        let (least, share) = match (self.rewrite, corrected) {
            (true, _) => (20, 0.3),
            (false, true) => (12, 0.3),
            (false, false) => (12, 0.55),
        };
        let cut = spoken >= least && (self.words.len() as f32) < spoken as f32 * share;
        cut.then(|| format!("{} words left of {spoken} spoken", self.words.len()))
    }

    /// Compared with the literal words: answered, obeyed, translated, or about something else.
    fn different_content(&self) -> Option<String> {
        let literal = self.literal.as_ref()?;
        if translated(&literal.words, &self.words) {
            return Some("translated instead of written down".into());
        }
        if self.words.len() < 2 {
            return None;
        }
        let said: HashSet<&str> = literal.words.iter().map(String::as_str).collect();
        let shared = self.words.iter().filter(|w| said.contains(w.as_str())).count() as f32 / self.words.len() as f32;
        let starts_with = |words: &[String], set: &HashSet<String>| {
            words.iter().take(3).filter_map(|w| w.split('\'').next()).any(|w| set.contains(w))
        };
        let longer = self.words.len() > literal.words.len() * 2 + 10;
        if self.rewrite && !longer {
            return None;
        }
        let asked = starts_with(&literal.words[..1], &QUESTION_WORDS);
        let still_asks = self.text.contains(['?', '؟']) || starts_with(&self.words, &QUESTION_WORDS);
        if asked && !still_asks && self.words.len() >= 3 && shared < 0.34 {
            return Some("answers the question instead of writing it".into());
        }
        let requested = starts_with(&literal.words[..1], &REQUEST_WORDS);
        if requested && !starts_with(&self.words, &REQUEST_WORDS) && shared < 0.25 {
            return Some("does what was dictated instead of writing it".into());
        }
        let both_long = self.words.len() >= 12 && literal.words.len() >= 12;
        (both_long && shared < 0.05).then(|| "has nothing in common with what was said".into())
    }
}

/// Phrases are compared in the form `normalize_for_search` gives, so the lists below may be written naturally.
fn normalised(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| normalize_for_search(p)).collect()
}

fn word_set(list: &str) -> HashSet<String> {
    list.split_whitespace().flat_map(compare_words).collect()
}

static CAPTIONS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut list = normalised(&[
        "thank you for watching",
        "thank you so much for watching",
        "thank you very much for watching",
        "thank you all for watching",
        "thanks for watching",
        "thanks for watching this video",
        "thank you for watching this video",
        "thank you for watching until the end",
        "see you in the next video",
        "see you next time",
        "please subscribe",
        "please subscribe to my channel",
        "please subscribe to the channel",
        "subscribe to my channel",
        "subscribe to the channel",
        "like and subscribe",
        "please like and subscribe",
        "don't forget to subscribe",
        "don't forget to like and subscribe",
        "شكرا على المشاهدة",
        "شكرا لكم على المشاهدة",
        "شكرا للمشاهدة",
        "شكرا لمشاهدتكم",
        "شكرا لكم",
        "اشتركوا في القناة",
        "اشترك في القناة",
        "اشتركوا بالقناة",
        "لا تنسوا الاشتراك في القناة",
        "لا تنسى الاشتراك في القناة",
        "ما تنسوش الاشتراك في القناة",
        "متنسوش الاشتراك في القناة",
        "لا تنسوا الاشتراك",
        "وتفعيل زر الجرس",
        "وتفعيل الجرس",
        "إلى اللقاء في الفيديو القادم",
        "أراكم في الفيديو القادم",
    ]);
    list.sort_by_key(|c| std::cmp::Reverse(c.len()));
    list
});

/// Names of subtitle sites and translators that models learned from film subtitles.
static CREDITS: LazyLock<Vec<String>> = LazyLock::new(|| {
    normalised(&["amara.org", "نانسي قنقر", "opensubtitles", "castingwords", "zeoranger", "mooji.org"])
});

static CREDIT_STARTS: LazyLock<Vec<String>> = LazyLock::new(|| {
    normalised(&["subtitles by", "subtitled by", "captions by", "captioned by", "closed captioning by", "transcription by"])
});

static CORRECTIONS: LazyLock<Vec<String>> = LazyLock::new(|| {
    normalised(&[
        "قصدي", "أقصد", "لا لا", "لا استنى", "استنى", "لا مش", "امسح", "no wait", "i mean", "scratch that", "actually no",
        "sorry",
    ])
});

static QUESTION_WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    word_set(
        "ليه لية ايه إزاي هل امتى فين مين كام لماذا ماذا كيف متى أين ما ليش وش شو وين \
         what why how who when where which is are does do did can could would should",
    )
});

static REQUEST_WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    word_set(
        "اكتب اكتبلي اكتبيلي اكتبي ترجم ترجملي ترجميلي لخص لخصلي اشرح اشرحلي صيغ احسب احسبلي \
         write draft compose translate summarize summarise generate explain calculate",
    )
});

/// Words an answer uses to talk about the text it produced.
static ABOUT_THE_TEXT: LazyLock<HashSet<String>> = LazyLock::new(|| {
    "transcription transcript transcribed rewritten rewrite polished corrected cleaned revised formatted translated translation \
     version dictation النص نص نصا التفريغ تفريغ الترجمة ترجمة الصياغة صياغة النسخة"
        .split_whitespace()
        .map(normalize_for_search)
        .collect()
});

/// (began with "Sure!" or the like, the "here is" that followed).
fn opening(plain: &str) -> Option<(bool, &'static str)> {
    static OPENERS: LazyLock<Vec<String>> = LazyLock::new(|| {
        normalised(&["sure", "sure thing", "certainly", "of course", "absolutely", "بالطبع", "بالتأكيد", "أكيد", "طبعا", "حسنا"])
    });
    static PRESENTERS: LazyLock<Vec<String>> = LazyLock::new(|| {
        normalised(&[
            "here is", "here's", "here are", "i can help", "i'd be happy to", "i'll help", "i'm happy to", "إليك", "إليكم",
            "إليكي", "هذا هو", "هذه هي", "تفضل", "ها هو", "ها هي", "يمكنني مساعدتك", "يسعدني",
        ])
    });
    let after = |phrase: &String, text: &str| -> Option<String> {
        let rest = text.strip_prefix(phrase.as_str())?;
        (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim_start().to_string())
    };
    let rest = OPENERS.iter().filter_map(|o| after(o, plain)).min_by_key(String::len);
    let body = rest.as_deref().unwrap_or(plain);
    let presenter = PRESENTERS.iter().find(|p| after(p, body).is_some())?;
    Some((rest.is_some(), presenter))
}

/// The model talks about itself or about the audio.
fn meta_talk(plain: &str) -> Option<String> {
    static PHRASES: LazyLock<Vec<String>> = LazyLock::new(|| {
        normalised(&[
            "as an ai language model", "as a language model", "as an ai assistant", "i'm an ai assistant", "i am an ai assistant",
            "unable to transcribe", "cannot transcribe", "can't transcribe", "cannot process audio", "can't process audio",
            "no audio was provided", "no audio provided", "no intelligible speech", "contains no speech", "no speech detected",
            "كنموذج لغوي", "كنموذج لغة", "بصفتي نموذج", "كمساعد ذكاء اصطناعي", "لا يمكنني تفريغ", "لم يتم تقديم أي صوت",
            "لا يوجد كلام مسموع", "لا يوجد كلام واضح",
        ])
    });
    let end = plain.match_indices(' ').nth(20).map_or(plain.len(), |(at, _)| at);
    PHRASES.iter().any(|p| has_phrase(&plain[..end], p)).then(|| "talks about itself or the recording".into())
}

fn has_phrase(text: &str, phrase: &str) -> bool {
    !phrase.is_empty()
        && text.match_indices(phrase).any(|(at, _)| {
            let end = at + phrase.len();
            (at == 0 || text[..at].ends_with(' ')) && (end == text.len() || text[end..].starts_with(' '))
        })
}

/// "Thank you for watching. اشتركوا في القناة": nothing but captions, in any number and order.
fn is_only_captions(plain: &str) -> bool {
    let mut rest = plain;
    while !rest.is_empty() {
        let found = CAPTIONS.iter().find_map(|caption| {
            let after = rest.strip_prefix(caption.as_str())?;
            (after.is_empty() || after.starts_with(' ')).then(|| after.trim_start())
        });
        let Some(after) = found else { return false };
        rest = after.strip_prefix("and ").or(after.strip_prefix("و ")).unwrap_or(after);
        if CAPTIONS.iter().any(|c| rest.strip_prefix('و').is_some_and(|r| r.starts_with(c.as_str()))) {
            rest = &rest['و'.len_utf8()..];
        }
    }
    !plain.is_empty()
}

fn last_sentence(text: &str) -> String {
    let text = text.trim_end_matches(|c: char| is_phrase_punctuation(c) || c.is_whitespace());
    normalize_for_search(text.rsplit(|c| is_sentence_end(c) || c == '\n').next().unwrap_or(""))
}

/// "[BLANK_AUDIO]", "(music)", "*تصفيق*", "♪".
fn is_sound_tag(text: &str) -> bool {
    const SOUNDS: [&str; 18] = [
        "music", "applause", "laughter", "silence", "noise", "blank audio", "inaudible", "no speech", "no audio", "background noise",
        "sound", "coughing", "موسيقي", "تصفيق", "ضحك", "صمت", "ضوضاء", "صوت",
    ];
    let text = text.trim().trim_end_matches('.');
    let notes = !text.is_empty() && text.chars().all(|c| "♪♫🎵🎶 ".contains(c));
    let inner = [('[', ']'), ('(', ')'), ('*', '*')]
        .iter()
        .find_map(|(open, close)| text.strip_prefix(*open)?.strip_suffix(*close));
    notes || inner.is_some_and(|inner| SOUNDS.contains(&normalize_for_search(&inner.replace('_', " ")).as_str()))
}

/// The same words over and over. People say "لا لا لا"; they do not say a sentence four times in a row.
fn looped(words: &[String]) -> Option<String> {
    const LONGEST: usize = 40;
    let mut ids = HashMap::new();
    let words: Vec<usize> = words
        .iter()
        .map(|w| {
            let next = ids.len();
            *ids.entry(w.as_str()).or_insert(next)
        })
        .collect();
    for size in 1..=LONGEST.min(words.len() / 2) {
        let needed = match size {
            1 => 12,
            2 => 8,
            3..=5 => 5,
            _ => 4,
        };
        let mut same = 0;
        for i in size..words.len() {
            same = if words[i] == words[i - size] { same + 1 } else { 0 };
            if same >= size * (needed - 1) {
                return Some(format!("repeats the same {size} word(s) {needed} times"));
            }
        }
    }
    let is_stuck = |word: &str| {
        let mut letters = vec![];
        word.chars().count() > 60
            && word.chars().all(|c| {
                if !letters.contains(&c) {
                    letters.push(c);
                }
                letters.len() <= 3
            })
    };
    ids.keys().any(|w| is_stuck(w)).then(|| "repeats one letter".into())
}

fn is_foreign(text: &str) -> bool {
    let (mut known, mut other) = (0, 0);
    for c in text.chars() {
        if is_arabic_letter(c) || is_latin_letter(c) {
            known += 1;
        } else if !c.is_ascii() && c.is_alphabetic() {
            other += 1;
        }
    }
    other >= 3 && other > known
}

/// Positions of the vocabulary entries the text consists of; None if anything else is in it.
fn vocabulary_run(plain: &str, vocabulary: &[String]) -> Option<Vec<usize>> {
    let entries: Vec<(usize, String)> =
        vocabulary.iter().map(|v| normalize_for_search(v)).enumerate().filter(|(_, v)| !v.is_empty()).collect();
    let mut by_first: HashMap<&str, Vec<(usize, &str)>> = HashMap::new();
    for (index, entry) in &entries {
        by_first.entry(entry.split(' ').next()?).or_default().push((*index, entry));
    }
    let mut rest = plain;
    let mut used = vec![];
    while !rest.is_empty() {
        let candidates = by_first.get(rest.split(' ').next()?)?;
        let (index, entry) = candidates
            .iter()
            .filter(|(_, e)| rest.strip_prefix(e).is_some_and(|r| r.is_empty() || r.starts_with(' ')))
            .max_by_key(|(_, e)| e.len())?;
        used.push(*index);
        rest = rest[entry.len()..].trim_start();
    }
    (!used.is_empty()).then_some(used)
}

/// Words in a form that is the same for "الميتنج" and "Meeting", so two transcripts of one sentence can be compared.
fn compare_words(text: &str) -> Vec<String> {
    word_spans(text)
        .into_iter()
        .filter_map(|span| {
            let word = &text[span];
            if word.ends_with(TATWEEL) && Clitic::exactly(word).is_some() {
                return None;
            }
            let plain = latin_of(word).map_or_else(|| folded(word), |latin| latin.to_lowercase());
            let bare = plain.strip_prefix("ال").filter(|rest| rest.chars().count() >= 3).unwrap_or(&plain);
            (!bare.is_empty()).then(|| bare.to_string())
        })
        .collect()
}

/// How many written words the spoken ones should give: "zero one zero zero" becomes one number, "ahmed at example dot com" one
/// address, "لا لا لا" one word, and "سطر جديد" none.
fn units(words: &[String]) -> usize {
    static NUMBERS: LazyLock<HashSet<String>> = LazyLock::new(|| {
        word_set(
            "صفر زيرو واحد واحده اتنين اثنين تلاته ثلاثه تلات اربعه اربع خمسه خمس سته ست سبعه سبع تمانيه ثمانيه تمن تسعه تسع عشره عشر \
             حداشر اتناشر تلتاشر اربعتاشر خمستاشر ستاشر سبعتاشر تمنتاشر تسعتاشر عشرين تلاتين ثلاثين اربعين خمسين ستين سبعين \
             تمانين ثمانين تسعين ميه مئه مايه ميتين تلتميه ربعميه خمسميه ستميه سبعميه تمنميه تسعميه الف الفين الاف مليون مليار نص \
             ربع تلت zero oh one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen \
             seventeen eighteen nineteen twenty thirty forty fifty sixty seventy eighty ninety hundred thousand million billion \
             double triple",
        )
    });
    static JOINERS: LazyLock<HashSet<String>> =
        LazyLock::new(|| word_set("dot at slash dash hyphen underscore point دوت ات نقطه سلاش شرطه اندرسكور"));
    let is_number = |w: &str| {
        let bare = w.strip_prefix('و').unwrap_or(w);
        w.starts_with(|c: char| c.is_numeric()) || NUMBERS.contains(w) || NUMBERS.contains(bare)
    };
    let mut count = 0;
    let mut previous = "";
    let mut glued = false;
    for word in words.iter().map(String::as_str) {
        let command = matches!((previous, word), ("new", "line" | "paragraph") | ("سطر", "جديد") | ("فقره", "جديده"));
        if command {
            count = count.max(1) - 1;
        } else if JOINERS.contains(word) {
            glued = true;
            previous = word;
            continue;
        } else if !glued && word != previous && !(is_number(word) && is_number(previous)) {
            count += 1;
        }
        glued = false;
        previous = word;
    }
    count
}

/// Whole sentences changed language. Arabic letters alone prove nothing: "ذا ميتنج از ات تن" is English that was written badly,
/// so real function words must be there.
fn translated(said: &[String], written: &[String]) -> bool {
    static ARABIC: LazyLock<HashSet<String>> = LazyLock::new(|| {
        word_set("في من على عن مع ده دي دول مش انا احنا انت هو هي اللي عايز عاوز كده لو لما بس يا ان انه كان هذا هذه التي الذي ما لازم")
    });
    static ENGLISH: LazyLock<HashSet<String>> = LazyLock::new(|| {
        word_set("the a an is are was to of in on for and with that this it we you i will have has not be")
    });
    if said.len() < 5 || written.len() < 4 {
        return false;
    }
    let share = |words: &[String], test: fn(&str) -> bool| words.iter().filter(|w| test(w)).count() * 5 >= words.len() * 4;
    let function_words = |words: &[String], set: &HashSet<String>| words.iter().filter(|w| set.contains(*w)).count() >= 2;
    (share(said, has_arabic) && share(written, has_latin) && function_words(said, &ARABIC))
        || (share(said, has_latin) && share(written, has_arabic) && function_words(said, &ENGLISH))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMART: JobKind = JobKind::Dictate(Mode::Smart);
    const EXACT: JobKind = JobKind::Dictate(Mode::Exact);
    const REWRITE: JobKind = JobKind::Dictate(Mode::Rewrite);

    fn check(text: &str, literal: Option<&str>, secs: f32, kind: JobKind) -> Verdict {
        let vocabulary = ["ZATCA", "VAT", "trial balance", "invoice", "journal entry"].map(String::from);
        check_output(text, literal, secs, kind, &vocabulary)
    }

    fn assert_good(text: &str, literal: Option<&str>, secs: f32, kind: JobKind) {
        assert_eq!(check(text, literal, secs, kind), Verdict::Good, "{text:?} said {literal:?} in {secs} s");
    }

    fn assert_bad(text: &str, literal: Option<&str>, secs: f32, kind: JobKind) {
        assert_ne!(check(text, literal, secs, kind), Verdict::Good, "{text:?} said {literal:?} in {secs} s");
    }

    /// Seconds a normal speaker needs for this text.
    fn natural(text: &str) -> f32 {
        text.split_whitespace().count() as f32 / 2.5
    }

    /// Everything here is something a person really dictates. None of it may be flagged, in any mode, with or without literal.
    #[test]
    fn r36_real_dictation_is_never_flagged() {
        let long = "النهارده راجعت الـ trial balance مع أحمد ولقينا فرق في حساب الموردين، فكلمت الـ supplier وقال إن الفاتورة \
                    اتبعتت مرتين. محتاجين نعمل journal entry بالتصحيح قبل ما نقفل الشهر، وبعدين نبعت الـ report للـ manager.";
        for text in [
            "ليه السما زرقا؟",
            "What is the capital of France?",
            "write me an email to the client",
            "اكتبلي إيميل للعميل واعتذرله عن التأخير",
            "ترجم الجملة دي للإنجليزي",
            "Sure, I'll send it tomorrow.",
            "Sure, here's the file you asked for.",
            "Sure! Here is the report for March, let me know if anything is missing.",
            "Sure. I can help with that on Sunday.",
            "Of course, here are the numbers for last week.",
            "Certainly, please find the invoice attached.",
            "بالطبع، هبعتلك الملف بكرة",
            "بالطبع، إليك الملف المطلوب مع خالص التحية",
            "طبعا يا فندم",
            "تفضل يا أحمد الملف اللي طلبته",
            "Here is the transcript you asked for.",
            "Here is the new version of the contract, please review it.",
            "Here are three things we need: people, money and time.",
            "I can't hear the audio in the meeting",
            "As an AI company we have to move fast.",
            "I'm sorry, but I can't help with that request this week.",
            "شكرا",
            "شكرا جزيلا",
            "Thank you.",
            "Thank you for watching over the kids yesterday.",
            "شكرا لك على وقتك",
            "الفيديو خلص، اشتركوا في القناة الجديدة بتاعت الشركة",
            "The subtitles by the new team were great",
            "لا لا لا لا مش كده",
            "test test test one two three",
            "هههههههههههههه",
            "VAT",
            "invoice",
            "trial balance",
            "ZATCA invoice",
            "VAT invoice journal entry",
            "1. راجع الفواتير\n2. اقفل الشهر\n3. ابعت التقرير",
            "First, check the invoice.\nSecond, post the entry.\nThird, send the report.",
            "01001234567",
            "الساعة 10:30 يوم 5/3 والمبلغ 1,500 جنيه",
            "ahmed@example.com",
            "😂😂",
            "نعم",
            "OK",
            "موسيقى هادية لو سمحت",
            "أنا بحب الموسيقى",
            long,
        ] {
            for kind in [SMART, EXACT, REWRITE] {
                assert_good(text, None, natural(text).max(0.4), kind);
                assert_good(text, Some(text), natural(text).max(0.4), kind);
                assert_good(text, None, -1.0, kind);
            }
        }
    }

    #[test]
    fn r36_chatbot_answers() {
        for (text, secs) in [
            ("Sure! Here is the email:\n\nDear client,\nThank you for your patience.", 3.0),
            ("Sure! Here's a professional version:\n\nDear Ahmed, the report is attached.", 4.0),
            ("Certainly! Here is the transcription: hello world", 2.0),
            ("بالطبع، إليك النص المكتوب:\nعايز أروح السوق", 2.0),
            ("بالتأكيد! إليك الترجمة: I want to go to the market", 2.5),
            ("Here is the cleaned transcription:\nعايز أروح السوق", 3.0),
            ("إليك النص بعد التعديل:\nعايز أروح السوق", 3.0),
            ("As an AI language model, I cannot do that.", 4.0),
            ("I'm sorry, but I can't transcribe this file.", 4.0),
            ("I am unable to transcribe the audio.", 3.0),
            ("كنموذج لغوي لا أستطيع المساعدة في ذلك", 3.0),
        ] {
            assert_bad(text, None, secs, SMART);
        }
        // With the literal words, the wording alone is enough.
        let asked = Some("ابعتلي الريبورت بكرة الصبح لو سمحت");
        assert_bad("Sure! I can help you with that report.", asked, 3.0, SMART);
        assert_bad("بالطبع، يسعدني مساعدتك في ذلك", asked, 3.0, SMART);
        assert_good("Sure, here's the report", Some("sure here's the report"), 1.5, SMART);
        assert_good("As an AI assistant company we sell bots", Some("as an ai assistant company we sell bots"), 3.0, SMART);
    }

    #[test]
    fn r36_answers_and_obeyed_requests() {
        for (text, literal, secs) in [
            ("بسبب تشتت ضوء الشمس في الغلاف الجوي", "ليه السما زرقا", 1.5),
            ("The capital of France is Paris.", "what's the capital city", 1.5),
            ("Dear client, we are sorry for the delay and will send the goods soon.", "write me an email", 1.5),
            ("صباح الخير يا فندم", "ترجم good morning sir", 1.5),
        ] {
            assert_bad(text, Some(literal), secs, SMART);
        }
        let essay = "Dear client, ".to_string() + &"we are very sorry about the delay of your order this month ".repeat(3);
        assert_bad(&essay, None, 2.5, SMART);
        assert_bad(&essay, Some("write me an email to the client"), 2.5, REWRITE);
    }

    /// Smart, Rewrite and MSA may change the words of a question; it is still a question.
    #[test]
    fn rephrased_questions_and_requests_are_fine() {
        assert_good("لماذا السماء زرقاء؟", Some("ليه السما زرقا"), 1.5, SMART);
        assert_good("كيف أصل إلى المكتب؟", Some("إزاي أوصل للمكتب"), 1.5, SMART);
        assert_good("اكتب لي بريدًا إلى العميل", Some("اكتبلي إيميل للعميل"), 1.5, SMART);
        assert_good("نرجو توضيح طريقة الوصول إلى المكتب.", Some("إزاي أوصل للمكتب"), 1.5, REWRITE);
        assert_good("أريد أن أذهب إلى العمل غدا", Some("عايز اروح الشغل بكره"), 2.0, SMART);
    }

    #[test]
    fn r36_captions_from_silence() {
        for text in [
            "Thank you for watching!",
            "Thanks for watching.",
            "Thank you for watching. Please subscribe to my channel!",
            "شكرا على المشاهدة",
            "شكرًا لكم على المشاهدة واشتركوا في القناة.",
            "اشتركوا في القناة",
            "ترجمة نانسي قنقر",
            "Subtitles by the Amara.org community",
            "Subtitles by John Smith",
            "[BLANK_AUDIO]",
            "(music)",
            "[موسيقى]",
            "♪♪",
        ] {
            for secs in [0.0, 0.5, 3.0, -1.0] {
                assert_bad(text, None, secs, SMART);
            }
            assert_bad(text, Some("عايز ابعت الملف"), 2.0, SMART);
        }
        assert_bad("ابعتلي الملف بكرة. شكرا على المشاهدة.", Some("ابعتلي الملف بكرة"), 2.0, SMART);
        assert_good("Thank you for watching", Some("thank you for watching"), 1.5, SMART);
        assert_bad("Thank you for watching", Some("thank you for watching"), 0.1, SMART);
        assert_good("خلصنا الحلقة. اشتركوا في القناة", Some("خلصنا الحلقة اشتركوا في القناة"), 3.0, SMART);
    }

    #[test]
    fn r36_loops() {
        assert_bad(&"شكرا ".repeat(30), None, 20.0, SMART);
        assert_bad(&"I will send it. ".repeat(6), None, 20.0, SMART);
        let sentence = "وبعدين هنبعت الفاتورة للعميل بكرة الصبح. ";
        assert_bad(&format!("ابعتلي الملف. {}", sentence.repeat(5)), None, 40.0, SMART);
        assert_bad(&"ا".repeat(200), None, 5.0, SMART);
        assert_bad(&"I will send it. ".repeat(6), None, 20.0, JobKind::EditSelection);
        let spoken = "test ".repeat(14);
        assert_good(&spoken, Some(&spoken), 6.0, SMART);
        assert_good(&sentence.repeat(2), None, 8.0, SMART);
    }

    #[test]
    fn r36_dictionary_words_nobody_said() {
        assert_bad("ZATCA, VAT, trial balance, invoice, journal entry", None, 3.0, SMART);
        assert_bad("VAT, trial balance, invoice", Some("محتاج اراجع الحسابات"), 2.0, SMART);
        assert_bad("ZATCA", None, 6.0, SMART);
        assert_good("ZATCA, VAT, trial balance", Some("zatca vat trial balance"), 2.5, SMART);
    }

    #[test]
    fn r36_more_words_than_anyone_can_say() {
        let forty = "كلمة وكلمتين وتلاتة وأربعة ".repeat(3) + &"واحدة تانية مختلفة عن اللي فات ".repeat(4);
        assert_bad(&forty, None, 2.0, SMART);
        // A whisper has few voiced seconds, but the literal words agree.
        assert_good("ممكن تبعتلي الملف اللي كلمتك عنه امبارح عشان محتاجه ضروري", Some("ممكن تبعتلي الملف اللي كلمتك عنه امبارح عشان محتاجه ضروري"), 0.3, SMART);
        // The live engine broke off after a few words; the backup has the whole clip.
        let whole = "النهارده راجعت الحسابات كلها ولقيت فرق في حساب الموردين ومحتاج أراجع الفواتير تاني مع أحمد قبل ما نقفل الشهر وبعدين أبعت التقرير";
        assert_good(whole, Some("النهارده راجعت"), 9.0, SMART);
        assert_good("One two three four five six seven eight nine", None, 1.0, SMART);
    }

    #[test]
    fn r36_missing_sentences() {
        let said = "النهارده راجعت الحسابات كلها ولقيت فرق في حساب الموردين وبعدين كلمت العميل وقال هيدفع الأسبوع الجاي ان شاء الله";
        assert_bad("النهارده راجعت الحسابات كلها", Some(said), 9.0, SMART);
        assert_bad("النهارده راجعت الحسابات كلها", Some(said), 9.0, EXACT);
        assert_good(said, Some(said), 9.0, SMART);
        // Fewer words for a good reason.
        assert_good(
            "الرقم 01001234567 والمبلغ 25,340",
            Some("الرقم صفر واحد صفر صفر واحد اتنين تلاتة اربعة خمسة ستة سبعة والمبلغ خمسة وعشرين الف وتلتمية واربعين"),
            9.0,
            SMART,
        );
        assert_good(
            "ابعتها على ahmed.ali@example.com بكرة",
            Some("ابعتها على ahmed dot ali at example dot com بكرة"),
            5.0,
            SMART,
        );
        assert_good(
            "هنتقابل يوم الخميس الساعة 5",
            Some("هنتقابل يوم الاربع الساعة تلاتة لا لا قصدي يوم الخميس الساعة خمسة ايوه الخميس الساعة خمسة"),
            7.0,
            SMART,
        );
        assert_good("تمام", Some("امم تمام ماشي"), 1.5, SMART);
    }

    #[test]
    fn translated_or_foreign_text() {
        let arabic = "انا مش عايز ابعت الملف ده النهارده لو سمحت";
        assert_bad("I don't want to send this file today please", Some(arabic), 3.0, SMART);
        assert_bad("لا أريد إرسال هذا الملف اليوم من فضلك", Some("i do not want to send this file today please"), 3.0, SMART);
        assert_good("The meeting is at ten", Some("ذا ميتنج از ات تن"), 2.0, SMART);
        assert_bad("मैं कल आऊंगा और फाइल लाऊंगा", None, 3.0, SMART);
        assert_bad("ご視聴ありがとうございました", None, 1.0, SMART);
    }

    #[test]
    fn empty_answers() {
        assert_bad("", None, 3.0, SMART);
        assert_bad("  ", Some("ابعتلي الملف"), 1.0, SMART);
        assert_good("", None, 0.2, SMART);
        assert_good("", Some("new line"), 1.2, SMART);
        assert_good("", None, 5.0, JobKind::EditSelection);
        assert_good("?", None, 0.5, SMART);
        assert_good("", None, f32::NAN, SMART);
    }

    /// The spoken instruction says nothing about the length or language of the result.
    #[test]
    fn a_voice_edit_may_be_anything_but_small_talk() {
        assert_good("Dear Ahmed,\n\nThe report is attached. ".repeat(3).as_str(), Some("ترجمها انجليزي"), 1.0, JobKind::EditSelection);
        assert_bad("As an AI language model I cannot change this.", None, 1.0, JobKind::EditSelection);
    }
}
