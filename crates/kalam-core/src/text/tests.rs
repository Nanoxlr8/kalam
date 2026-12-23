//! The public functions together, the way the app calls them.
use super::*;
use crate::settings::{Replacement, Snippet};
use std::time::{Duration, Instant};

const SMART: JobKind = JobKind::Dictate(Mode::Smart);
const EXACT: JobKind = JobKind::Dictate(Mode::Exact);

fn finish(raw: &str) -> String {
    finish_text(raw, &Settings::default(), SMART)
}

fn replacement(from: &str, to: &str) -> Replacement {
    Replacement { from: from.into(), to: to.into() }
}

fn snippet(trigger: &str, text: &str) -> Snippet {
    Snippet { trigger: trigger.into(), text: text.into() }
}

/// R34 and the audit's corruption table: v1 changed every one of these.
#[test]
fn r34_correct_text_is_never_changed_for_direction() {
    let settings = Settings { vocabulary: vec!["Ahmed".into(), "ZATCA".into()], ..Settings::default() };
    for text in [
        "Sara قالت إنها جاية بكره الصبح",
        "Hi يا أحمد عامل إيه النهارده",
        "Ok تمام هنعمل كده بكره",
        "Please ابعتلي الملف النهارده بسرعة",
        "iPhone بتاعي ضاع امبارح في الشغل",
        "GitHub مش شغال النهارده عندي خالص",
        "The meeting بتاع بكره اتلغى يا جماعة",
        "I'm جاي في السكة استنوني شوية",
        "https://example.com/report افتح الرابط ده دلوقتي",
        "npm install وبعدين شغل الـ server تاني",
        "Google عامل مشكلة النهارده",
        "Ahmed جالي امبارح",
        "VAT لازم يتراجع",
        "ahmed@example.com ابعتله الملف",
        "Mona.Ali@Example.com ده هو",
        "أنا رايح الشغل دلوقتي، وهرجع الساعة 5.",
        "1. أول حاجة\n2. تاني حاجة",
        "تمام 😂👍🏽 يلا",
    ] {
        for kind in [SMART, EXACT, JobKind::Dictate(Mode::Rewrite), JobKind::EditSelection] {
            assert_eq!(finish_text(text, &settings, kind), text, "{kind:?}");
        }
    }
    assert_eq!(finish("الىGoogle"), "الى Google");
}

#[test]
fn a_whole_dictation_comes_out_right() {
    for (raw, expected) in [
        (
            "```\nالميتنج بتاع بكرة اتأجل، ابعتلي الريبورت على الإيميل.\n```",
            "الـ meeting بتاع بكرة اتأجل، ابعتلي الـ report على الـ email.",
        ),
        ("امم، المmeeting مع للـclient الساعة 10:30", "الـ meeting مع للـ client الساعة 10:30"),
        ("أهلا يا أحمد. سطر جديد. الفايلات جاهزة", "أهلا يا أحمد.\nالـ files جاهزة"),
        ("سطر جديد", "\n"),
        ("اااه", ""),
        ("", ""),
        ("؟!", "؟!"),
        ("  \u{200F}  ", ""),
    ] {
        assert_eq!(finish(raw), expected);
    }
}

#[test]
fn finishing_twice_changes_nothing() {
    for raw in ["الميتنجات بالـclient، سطر جديد، وemail", "امم الريبورت", "Um, so الـ trial balance", "«ابعتلي»"] {
        let once = finish(raw);
        assert_eq!(finish(&once), once);
    }
}

#[test]
fn the_loanword_switch_and_the_dictionary_are_respected() {
    let off = Settings { latinize_loanwords: false, ..Settings::default() };
    assert_eq!(finish_text("الميتنج بكرة", &off, SMART), "الميتنج بكرة");
    let own = Settings { vocabulary: vec!["ميتنج".into(), "Invoice".into()], ..Settings::default() };
    assert_eq!(finish_text("الميتنج والانفويس", &own, SMART), "الميتنج والـ Invoice");
}

/// The user's replacement works on what the engine wrote and on what we made of it, and nothing undoes it.
#[test]
fn replacements_win_over_loanwords() {
    let with = |from, to| Settings { replacements: vec![replacement(from, to)], ..Settings::default() };
    assert_eq!(finish_text("الميتنج بكرة", &with("ميتنج", "اجتماع"), SMART), "الاجتماع بكرة");
    assert_eq!(finish_text("الميتنج بكرة", &with("meeting", "اجتماع"), SMART), "الاجتماع بكرة");
    assert_eq!(finish_text("الـ meeting بكرة", &with("meeting", "ميتنج"), SMART), "الميتنج بكرة");
    assert_eq!(finish_text("تريل بالانس", &with("تريل بالانس", "ميزان المراجعة"), SMART), "ميزان المراجعة");
    assert_eq!(finish_text("open the path", &with("path", r"C:\Users\me"), SMART), r"open the C:\Users\me");
}

#[test]
fn snippets_survive_every_other_rule() {
    let body = "Regards,\nمنى الميتنج\n\tالمmeeting  um,\n";
    let settings = Settings {
        snippets: vec![snippet("توقيعي", body), snippet("رقم قيود", "300123"), snippet("ايميلي", "Mona@Example.com")],
        replacements: vec![replacement("قيوود", "قيود"), replacement("mona", "X")],
        ..Settings::default()
    };
    let finish = |raw| finish_text(raw, &settings, SMART);
    assert_eq!(finish("توقيعي."), body);
    assert_eq!(finish("امم، توقيعي"), body);
    assert_eq!(finish("كده تمام. توقيعي"), format!("كده تمام. {body}"));
    assert_eq!(finish("رقم قيوود."), "300123", "a replacement may repair a trigger");
    assert_eq!(finish("ابعت رقم قيوود، على إيميلي"), "ابعت 300123، على Mona@Example.com");
    assert_eq!(finish("ابعتها لايميلي"), "ابعتها لـ Mona@Example.com");
    assert_eq!(finish_text("ايميلي", &settings, JobKind::EditSelection), "ايميلي", "edited text is not dictation");
}

/// R53: any text the user can type into the dictionary must be harmless.
#[test]
fn r53_hostile_dictionary_entries_never_panic() {
    let odd = ["", " ", "\\", "\\1", "$0", "(", "[a", "*", ".", "ـ", "ّ", "'", "'s", "و", "ال", "😂", "\u{200F}", "a\nb", "ة", "--", "ا ا", "C++", "\0"];
    let settings = Settings {
        replacements: odd.iter().flat_map(|a| odd.iter().map(|b| replacement(a, b))).collect(),
        snippets: odd.iter().map(|a| snippet(a, "الـ")).collect(),
        vocabulary: odd.iter().map(|a| a.to_string()).collect(),
        ..Settings::default()
    };
    for text in odd.iter().chain(&["والـ client's report، C++ (a) 😂", "ّّ ـــ 's '", "👨‍👩‍👧’s"]) {
        for kind in [SMART, JobKind::EditSelection] {
            finish_text(text, &settings, kind);
            build_prompt(kind, &settings, None);
            check_output(text, Some(text), 1.0, kind, &settings.vocabulary);
        }
        let field = Field { before: Some(text.to_string()), after: Some(text.to_string()), ..Field::default() };
        for kind in [AppKind::Generic, AppKind::Terminal, AppKind::Spreadsheet, AppKind::CodeEditor] {
            fit_to_caret(text, &field, &Target { kind, ..Target::default() }, Some(text));
        }
    }
}

/// Cuts and joins pieces of real and hostile text in a fixed pseudo-random order.
#[test]
fn random_text_never_panics() {
    let bits = [
        "الـ", "ال", "meeting", "الميتنج", " ", ".", "،", "؟", "\n", "\"", "«", "»", "```", "امم", "um", "سطر جديد", "new line", "و", "-", "'",
        "’s", "😂", "\u{200F}", "ِ", "ـ", "5", "٥", "https://", "@", "\\", "(", ")", "my email", "فاتورة", "\u{2028}", "…", "e-mail", "é", "\t",
    ];
    let settings = Settings {
        replacements: vec![replacement("فاتورة", ""), replacement("،", ","), replacement("meeting", "اجتماع"), replacement("e-mail", "بريد")],
        snippets: vec![snippet("my email", "a@b.com\nx")],
        ..Settings::default()
    };
    let mut seed = 7u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % n
    };
    let apps = [AppKind::Generic, AppKind::Terminal, AppKind::Spreadsheet, AppKind::CodeEditor, AppKind::Chat];
    let rounds = if cfg!(debug_assertions) { 3_000 } else { 100_000 };
    for _ in 0..rounds {
        let mut make = || (0..next(12)).map(|_| bits[next(bits.len())]).collect::<String>();
        let (raw, before, after) = (make(), make(), make());
        let kind = [SMART, EXACT, JobKind::EditSelection][next(3)];
        let text = finish_text(&raw, &settings, kind);
        assert!(!text.contains(['\u{200F}', '\u{2028}']), "{raw:?} gave {text:?}");
        check_output(&raw, Some(&before), next(9) as f32, kind, &settings.vocabulary);
        let target = Target { kind: apps[next(apps.len())], ..Target::default() };
        let field = Field { before: Some(before), after: Some(after.clone()), selection: Some(after), ..Field::default() };
        let typed = fit_to_caret(&text, &field, &target, None);
        if target.kind == AppKind::Terminal {
            assert!(!typed.contains(['\n', '\t', '\r']), "{typed:?}");
        }
        normalize_for_search(&raw);
        words(&raw);
    }
}

/// A 20,000-character dictation with a full dictionary, in the worst shapes we could think of.
fn worst_cases(length: usize) -> Vec<(&'static str, String)> {
    let fill = |pattern: &str| pattern.chars().cycle().take(length).collect::<String>();
    vec![
        ("mixed", fill("النهارده عندي ميتنج مع الـclient، ابعتلي الريبورت على my email. وبعدين نراجع trial balance بتاع فاتورة 5. ")),
        ("clitics", fill("والبالللكافو ")),
        ("one word", fill("ا")),
        ("spaces", fill(" ")),
        ("punctuation", fill("،. ")),
        ("quotes", fill("\"a\" ")),
        ("fences", fill("``` ")),
        ("fillers", fill("امم، um. ")),
        ("breaks", fill("سطر جديد. ")),
        ("almost a trigger", fill("word1 word2 word3 word4 ")),
        ("captions", fill("شكرا على المشاهدة ")),
        ("address", fill("https://example.com/")),
    ]
}

fn full_dictionary() -> Settings {
    Settings {
        vocabulary: (0..1000).map(|i| format!("term{i} كلمة{i}")).collect(),
        replacements: (0..500).map(|i| replacement(&format!("word1 word2 word{i}"), &format!("بديل {i}"))).collect(),
        snippets: (0..200).map(|i| snippet(&format!("my email {i}"), "a@example.com")).chain([snippet("my email", "x@y.com")]).collect(),
        ..Settings::default()
    }
}

fn time_all(length: usize, tries: usize) -> Vec<(&'static str, Duration)> {
    let settings = full_dictionary();
    let mut slowest = vec![("finish_text", Duration::ZERO), ("check_output", Duration::ZERO), ("fit_to_caret", Duration::ZERO), ("words + search", Duration::ZERO)];
    for (name, text) in worst_cases(length) {
        let field = Field { before: Some(text.clone()), after: Some(text.clone()), ..Field::default() };
        let run = |work: &dyn Fn()| {
            let best = (0..tries).map(|_| { let start = Instant::now(); work(); start.elapsed() }).min().unwrap_or_default();
            if std::env::var_os("KALAM_TEXT_TIMES").is_some() {
                println!("{length:>7} {name:<18} {best:?}");
            }
            best
        };
        let times = [
            run(&|| { finish_text(&text, &settings, SMART); }),
            run(&|| { check_output(&text, Some(&text), 600.0, SMART, &settings.vocabulary); }),
            run(&|| { fit_to_caret(&text, &field, &Target::default(), Some(&text)); }),
            run(&|| { words(&text); normalize_for_search(&text); }),
        ];
        for (slot, time) in slowest.iter_mut().zip(times) {
            slot.1 = slot.1.max(time);
        }
    }
    slowest
}

/// The promise is 5 ms in release for 20,000 characters. Debug builds are 10 to 30 times slower, so there only the growth counts.
#[test]
fn twenty_thousand_characters_are_quick_and_growth_is_linear() {
    finish("warm up الميتنج");
    let (longer, tries) = if cfg!(debug_assertions) { (80_000, 3) } else { (160_000, 8) };
    // Spread over a longer time, so that a busy moment of the PC does not decide.
    let small = time_all(20_000, tries * 5);
    let large = time_all(longer, tries);
    println!("20,000: {small:?}\n{longer}: {large:?}");
    for ((name, small), (_, large)) in small.iter().zip(&large) {
        if !cfg!(debug_assertions) {
            assert!(*small < Duration::from_millis(5), "{name} took {small:?}");
        }
        // Eight times the text: 8x if linear, 64x if quadratic. Four times: 4x or 16x.
        let floor = Duration::from_micros(200);
        let limit = if longer == 80_000 { 11 } else { 24 };
        assert!(*large < (*small).max(floor) * limit, "{name}: {small:?} -> {large:?}");
    }
}
