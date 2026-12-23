//! "الميتنجات" -> "الـ meetings": English words the engine wrote in Arabic letters go back to Latin.
//! Possessives ("ايميلي", "ايميلك") stay as they are: Latin letters cannot carry the ending, and adding a word
//! ("بتاعي") would put words in the user's mouth.
use super::arabic::{clitics, Clitic};
use super::chars::*;
use super::lexicon::{Kind, LEXICON};
use super::tokens::{word_spans, Span, Starts, Technical};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// A bare و/ب/ل is only taken off in front of a word this long: وليد is not و + ليد.
const MIN_STEM_AFTER_LETTER: usize = 4;
/// Real words that differ from a loanword only by their hamza: "the laziest", "he got addicted".
const LOOKALIKES: [&str; 2] = ["أكسل", "أدمن"];
const LONGEST_PHRASE: usize = 4;
/// Bytes. Nothing in the lexicon comes near it, and a stuck key can make a word of any length.
const LONGEST_WORD: usize = 80;

struct Entry {
    latin: &'static str,
    kind: Kind,
}

struct Lexicon {
    /// Folded spelling, words separated by one space.
    entries: HashMap<String, Entry>,
    /// First words of the entries that have several.
    phrase_starts: HashSet<String>,
    starts: Starts,
}

static INDEX: LazyLock<Lexicon> = LazyLock::new(|| {
    let mut entries = HashMap::new();
    let mut phrase_starts = HashSet::new();
    let mut starts = Starts::default();
    for (latin, kind, spellings) in LEXICON {
        for spelling in spellings.split('|') {
            let words: Vec<String> = spelling.split(' ').map(fold_loan).collect();
            starts.add(&words[0]);
            if words.len() > 1 {
                phrase_starts.insert(words[0].clone());
            }
            entries.insert(words.join(" "), Entry { latin, kind: *kind });
        }
    }
    Lexicon { entries, phrase_starts, starts }
});

/// Stricter than the general folding: only a leading hamza is dropped, so "بالإنس" can never become "بالانس" (balance).
/// Letters borrowed from Persian are how careful writers spell the English sound.
fn fold_loan(word: &str) -> String {
    loan_letters(word).collect()
}

fn loan_letters(word: &str) -> impl Iterator<Item = char> + '_ {
    let mut first = true;
    word.chars().filter_map(move |c| {
        let c = match c {
            'أ' | 'إ' | 'آ' if first => 'ا',
            'أ' | 'إ' | 'آ' | 'ة' => c,
            'چ' | 'گ' | 'ژ' => 'ج',
            'ڤ' | 'ۏ' => 'ف',
            'پ' => 'ب',
            _ => fold(c)?,
        };
        first = false;
        Some(c)
    })
}

/// What the user spelled in Arabic letters on purpose, so it stays that way.
pub(super) struct Naturalised(HashSet<String>);

impl Naturalised {
    /// `texts`: the user's vocabulary and both sides of their replacements.
    pub fn new<'a>(texts: impl Iterator<Item = &'a str>) -> Self {
        let mut keep = HashSet::new();
        for text in texts.filter(|t| has_arabic(t)) {
            for span in word_spans(text) {
                let word = &text[span];
                let stems = std::iter::once(word).chain(clitics(word).map(|(_, rest)| rest));
                // Only what could be taken for a loanword needs protection.
                keep.extend(stems.filter(|stem| INDEX.starts.any_with(loan_letters(stem))).map(fold_loan));
            }
        }
        Naturalised(keep)
    }

    fn has(&self, stem: &str) -> bool {
        self.0.contains(stem)
    }
}

pub(super) struct Match {
    clitic: Option<Clitic>,
    latin: String,
    /// How many words of the text it covers.
    words: usize,
}

/// The loanword that starts at `spans[0]`, longest first.
fn find(text: &str, spans: &[Span], keep: &Naturalised) -> Option<Match> {
    let first = &text[spans[0].clone()];
    if !first.chars().next().is_some_and(is_arabic_letter) || !first.chars().all(|c| !is_latin_letter(c)) {
        return None;
    }
    if let Some(found) = find_stem(None, first, text, spans, keep) {
        return Some(found);
    }
    clitics(first).find_map(|(clitic, rest)| find_stem(Some(clitic), rest, text, spans, keep))
}

fn find_stem(clitic: Option<Clitic>, first: &str, text: &str, spans: &[Span], keep: &Naturalised) -> Option<Match> {
    if first.len() > LONGEST_WORD || !INDEX.starts.any_with(loan_letters(first)) {
        return None;
    }
    let stem = fold_loan(first);
    let with_article = clitic.is_some_and(|c| c.has_article());
    let readable = match clitic {
        Some(clitic) if !with_article => may_follow_letter(clitic, first, &stem),
        Some(_) => true,
        None => !LOOKALIKES.contains(&first),
    };
    if !readable || keep.has(&stem) {
        return None;
    }
    let longest = if INDEX.phrase_starts.contains(&stem) { LONGEST_PHRASE.min(spans.len()) } else { 1 };
    let mut phrase = stem;
    let mut lengths = vec![phrase.len()];
    for pair in spans[..longest].windows(2) {
        if !matches!(&text[pair[0].end..pair[1].start], " " | "-") {
            break;
        }
        phrase.push(' ');
        phrase.push_str(&fold_loan(&text[pair[1].clone()]));
        lengths.push(phrase.len());
    }
    (1..=lengths.len()).rev().find_map(|words| {
        let latin = to_latin(&phrase[..lengths[words - 1]], with_article)?;
        Some(Match { clitic, latin, words })
    })
}

/// Without ال the first letter may just as well belong to the word: كانتري is "country", not ك + "entry";
/// فريبورت is Freeport; لايتم is لا يتم.
fn may_follow_letter(clitic: Clitic, word: &str, stem: &str) -> bool {
    let reads_as_la = clitic.ends_with('ل') && word.starts_with('ا');
    !clitic.ends_with('ف') && !clitic.ends_with('ك') && !reads_as_la && stem.chars().count() >= MIN_STEM_AFTER_LETTER
}

fn to_latin(phrase: &str, with_article: bool) -> Option<String> {
    if let Some(entry) = INDEX.entries.get(phrase) {
        return (entry.kind != Kind::Definite || with_article).then(|| entry.latin.to_string());
    }
    let singular = |ending: &str| phrase.strip_suffix(ending).and_then(|stem| INDEX.entries.get(stem));
    for ending in ["ات", "س", "ز"] {
        if let Some(entry) = singular(ending).filter(|e| matches!(e.kind, Kind::Noun | Kind::Person)) {
            return Some(plural(entry.latin));
        }
    }
    let entry = singular("ة").filter(|e| e.kind == Kind::Person)?;
    Some(entry.latin.to_string())
}

fn plural(word: &str) -> String {
    let after_vowel = |stem: &str| stem.ends_with(['a', 'e', 'o', 'u']);
    if let Some(stem) = word.strip_suffix('y').filter(|stem| !after_vowel(stem)) {
        format!("{stem}ies")
    } else if word.ends_with(['s', 'x', 'z']) || word.ends_with("ch") || word.ends_with("sh") {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

/// Rewrites every loanword in `text`. `spelling_of` lets the user's own capitals win ("Invoice" in the dictionary).
pub(super) fn latinize(text: &str, keep: &Naturalised, spelling_of: impl Fn(&str) -> Option<String>) -> String {
    if !has_arabic(text) {
        return text.to_string();
    }
    let spans = word_spans(text);
    let technical = Technical::new(text);
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut i) = (0, 0);
    while i < spans.len() {
        let found = find(text, &spans[i..], keep).filter(|_| !technical.contains(spans[i].start));
        let Some(found) = found else {
            i += 1;
            continue;
        };
        out.push_str(&text[copied..spans[i].start]);
        if let Some(clitic) = found.clitic {
            out.push_str(&clitic.before_latin());
        }
        out.push_str(&spelling_of(&found.latin).unwrap_or(found.latin));
        i += found.words;
        copied = spans[i - 1].end;
    }
    out.push_str(&text[copied..]);
    out
}

/// The English word behind one Arabic-letter word, for comparing two transcripts of the same speech.
pub(super) fn latin_of(word: &str) -> Option<String> {
    let whole = 0..word.len();
    find(word, std::slice::from_ref(&whole), &Naturalised(HashSet::new())).map(|m| m.latin)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn latin(text: &str) -> String {
        latin_with(text, &[])
    }

    fn latin_with(text: &str, own: &[&str]) -> String {
        latinize(text, &Naturalised::new(own.iter().copied()), |_| None)
    }

    #[test]
    fn everyday_office_arabic_gets_its_english_words_back() {
        for (said, expected) in [
            ("عندي ميتنج مع الكلاينت بكرة", "عندي meeting مع الـ client بكرة"),
            ("الميتنجات كلها اتأجلت", "الـ meetings كلها اتأجلت"),
            ("رديت على الإيميلات", "رديت على الـ emails"),
            ("ابعتلي الريبورت على الايميل", "ابعتلي الـ report على الـ email"),
            ("الانفويسات والريبورتات", "الـ invoices والـ reports"),
            ("التاسكات اللي عليا", "الـ tasks اللي عليا"),
            ("فايلز وكلاينتس", "files و clients"),
            ("بالإيميل وللكلاينت", "بالـ email وللـ client"),
            ("محتاج ديدلاين للبروجكت", "محتاج deadline للـ project"),
            ("راجع التريال بالانس والبالانس شيت", "راجع الـ trial balance والـ balance sheet"),
            ("اعمل فولو اب مع التيم", "اعمل follow up مع الـ team"),
            ("الكاش فلو والجورنال انتري", "الـ cash flow والـ journal entry"),
            ("الديزاينرة الجديدة والمانجر بتاعها", "الـ designer الجديدة والـ manager بتاعها"),
            ("بميتنج واحد ولإيميل واحد", "بـ meeting واحد ولـ email واحد"),
            ("ابعت لينك جوجل درايف", "ابعت link Google Drive"),
            ("الـميتنج والـ ميتنج", "الـ meeting والـ meeting"),
            ("الميتنچ والميتينغ والميتنق", "الـ meeting والـ meeting والـ meeting"),
            ("مِيتِنج، ريبورت؟", "meeting، report؟"),
            ("الديبت والكريدت في الاوفيس", "الـ debit والـ credit في الـ office"),
            ("نزله من جوجل بلاي", "نزله من Google Play"),
            ("كوبي بيست من الاكسل", "copy paste من الـ Excel"),
            ("الكومبانيز والستراتيجيز", "الكومبانيز والـ strategies"),
        ] {
            assert_eq!(latin(said), expected, "{said}");
            assert_eq!(latin(expected), expected, "must be stable: {expected}");
        }
    }

    /// Each of these changed at some point while the lexicon was checked against real Arabic text.
    #[test]
    fn real_words_and_names_are_never_touched() {
        for text in [
            "", " ", "؟!", "😂", "hello meeting",
            "وليد سافر امبارح", "تيم حسن ممثل", "نهر التايمز", "لايكون زعلان", "لايتم الرد", "ألايكون ده صح",
            "شريط كاسيت قديم", "علبة كلينكس", "كانتري كلوب", "خام برنت طلع", "فيلم بوليسي", "الرئيس الكوبي", "كوبي برايانت",
            "الديباج والحرير", "سلكت طريق تاني", "هو أكسل واحد فينا", "أدمن المخدرات", "أدمن القهوة", "فيرجن ميجا ستور",
            "ستوك سيتي", "جولد كوست", "أوديت وماري", "لوجين صاحبتي", "فينيسيوس جونيور", "وول ستريت جورنال", "الجورنال وصل",
            "بي بي سي في القاهرة", "إيه أي كلام ده", "هنروح البلاج ان شاء الله", "بالإنس والجن", "بالأنس", "فات الميعاد",
            "سكان المدينة", "ليست كده", "كيس بلاستيك", "سيف أحمد", "سوري الجنسية", "لون الحيطة", "ديل القطة",
            "تليفون موبايل كمبيوتر انترنت فيديو كاش بنك كود واتساب فيسبوك تاكسي", "مدير الحسابات والميزانية العمومية",
            "ايميلي", "ايميلك", "إيميلها", "فايله", "ميتنجنا", "والمعلم", "الوالد", "بلال", "كمال", "فلافل", "للي",
        ] {
            assert_eq!(latin(text), text);
        }
    }

    #[test]
    fn the_users_own_spelling_wins() {
        assert_eq!(latin_with("الميتنج وميتنج", &["ميتنج"]), "الميتنج وميتنج");
        assert_eq!(latin_with("الإيميل والريبورت", &["الايميل"]), "الإيميل والـ report");
        let spelling = |word: &str| (word == "invoice").then(|| "Invoice".to_string());
        assert_eq!(latinize("الانفويس", &Naturalised::new([].into_iter()), spelling), "الـ Invoice");
    }

    #[test]
    fn addresses_keep_their_words() {
        assert_eq!(latin("https://example.com/ميتنج"), "https://example.com/ميتنج");
        assert_eq!(latin("ميتنج.pdf"), "ميتنج.pdf");
    }

    #[test]
    fn plurals() {
        for (one, many) in [
            ("meeting", "meetings"), ("strategy", "strategies"), ("key", "keys"), ("process", "processes"),
            ("branch", "branches"), ("trial balance", "trial balances"), ("KPI", "KPIs"),
        ] {
            assert_eq!(plural(one), many);
        }
    }

    #[test]
    fn the_lexicon_is_large_clean_and_unambiguous() {
        let mut seen: BTreeMap<String, &str> = BTreeMap::new();
        for (latin, _, spellings) in LEXICON {
            assert!(latin.chars().all(|c| c.is_ascii_alphabetic() || " -".contains(c)), "{latin}");
            for spelling in spellings.split('|') {
                assert!(!spelling.is_empty() && spelling.trim() == spelling && !spelling.contains("  "), "{latin}");
                assert!(spelling.chars().all(|c| c == ' ' || is_arabic_letter(c)), "{latin}: {spelling}");
                assert!(spelling.split(' ').count() <= LONGEST_PHRASE, "{spelling}");
                let key: Vec<String> = spelling.split(' ').map(fold_loan).collect();
                if let Some(other) = seen.insert(key.join(" "), latin) {
                    panic!("{spelling} is listed for both {other} and {latin}");
                }
            }
        }
        // The quick check on the first three letters has to see the whole stem, not the start of "ات".
        assert!(seen.keys().all(|k| k.contains(' ') || k.chars().count() >= 3));
        assert!(LEXICON.len() >= 400, "{} entries", LEXICON.len());
    }

    /// The most frequent words of written Arabic, with everything that can be attached in front.
    #[test]
    fn common_arabic_words_survive_every_prefix() {
        let common = "في من على إلى عن مع هذا هذه ذلك التي الذي كان كانت قال قالت بعد قبل بين كل كما ما لا لم لن إن أن أنا أنت \
            هو هي نحن هم يوم سنة شهر أسبوع ساعة دقيقة بيت شارع مدينة بلد عمل شغل شركة موظف مدير حساب فاتورة ضريبة ميزانية بنك \
            فلوس جنيه ريال سعر عميل مورد مخزن مشروع اجتماع تقرير ملف صفحة رسالة بريد هاتف سيارة طريق سفر أكل شرب نوم كتاب قلم \
            ورق لعب درس مدرسة جامعة طالب أستاذ دكتور مستشفى دواء مرض قلب عين يد رجل رأس شمس قمر سماء أرض ماء نار هواء بحر نهر \
            جبل شجرة وردة لون أحمر أخضر أبيض أسود كبير صغير جديد قديم سريع بطيء جميل صعب سهل مهم النهارده امبارح بكرة دلوقتي \
            عايز عاوز محتاج ممكن لازم كده برضه خالص أوي شوية كتير قليل حاجة ناس واحد اتنين تلاتة أربعة خمسة ستة سبعة تمانية تسعة \
            عشرة عمر وليد سليم بلال كريم فريد وائل بسام لبنى كمال ليلى فاطمة محمد أحمد محمود مصطفى إبراهيم يوسف سارة منى هدى";
        for word in common.split_whitespace() {
            for prefix in ["", "ال", "و", "ف", "ب", "ل", "ك", "وال", "فال", "بال", "كال", "لل", "وب", "ول"] {
                let word = format!("{prefix}{word}");
                assert_eq!(latin(&word), word);
            }
        }
    }
}
