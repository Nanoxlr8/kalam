//! Every word the pill and the tray show, in English and in everyday Egyptian Arabic. Same wording as the main window.
use kalam_core::orchestrator::{PillButton, PillMessage};
use kalam_core::{FailReason, HoldReason, Mode};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Ar,
}

impl Lang {
    /// From `Settings::ui_lang`.
    pub fn from_setting(code: &str) -> Lang {
        if code.starts_with("ar") {
            Lang::Ar
        } else {
            Lang::En
        }
    }

    pub fn is_rtl(self) -> bool {
        self == Lang::Ar
    }

    fn pick(self, en: &'static str, ar: &'static str) -> &'static str {
        if self == Lang::Ar {
            ar
        } else {
            en
        }
    }

    pub fn mode(self, mode: Mode) -> &'static str {
        match mode {
            Mode::Smart => self.pick("Smart", "ذكي"),
            Mode::Exact => self.pick("Exact", "حرفي"),
            Mode::Rewrite => self.pick("Rewrite", "صياغة"),
        }
    }

    // --- the pill while it works

    pub fn arming(self) -> &'static str {
        self.pick("Opening the microphone…", "بفتح المايك…")
    }

    pub fn writing(self) -> &'static str {
        self.pick("Writing…", "بكتب…")
    }

    pub fn editing(self) -> &'static str {
        self.pick("Edit selection", "تعديل المحدد")
    }

    pub fn hands_free(self) -> &'static str {
        self.pick("Hands-free", "من غير إيد")
    }

    /// Countdown to the recording limit.
    pub fn time_left(self, secs: u32) -> String {
        match self {
            Lang::En => format!("{} left", clock(secs)),
            Lang::Ar => format!("فاضل {}", clock(secs)),
        }
    }

    pub fn queued(self, count: u32) -> String {
        match (self, count) {
            (Lang::En, 1) => "1 more is being written".into(),
            (Lang::En, n) => format!("{n} more are being written"),
            (Lang::Ar, 1) => "لسه واحدة بتتكتب".into(),
            (Lang::Ar, 2) => "لسه اتنين بيتكتبوا".into(),
            (Lang::Ar, n @ 3..=10) => format!("لسه {n} بيتكتبوا"),
            (Lang::Ar, n) => format!("لسه {n} بتتكتب"),
        }
    }

    pub fn words(self, count: u32) -> String {
        match (self, count) {
            (Lang::En, 1) => "1 word".into(),
            (Lang::En, n) => format!("{n} words"),
            (Lang::Ar, 1) => "كلمة واحدة".into(),
            (Lang::Ar, 2) => "كلمتين".into(),
            (Lang::Ar, n) if (3..=10).contains(&(n % 100)) => format!("{n} كلمات"),
            (Lang::Ar, n) => format!("{n} كلمة"),
        }
    }

    fn seconds(self, count: u32) -> String {
        match (self, count) {
            (Lang::En, 1) => "1 second".into(),
            (Lang::En, n) => format!("{n} seconds"),
            (Lang::Ar, 1) => "ثانية".into(),
            (Lang::Ar, 2) => "ثانيتين".into(),
            (Lang::Ar, n) if (3..=10).contains(&(n % 100)) => format!("{n} ثواني"),
            (Lang::Ar, n) => format!("{n} ثانية"),
        }
    }

    /// "0.4 s · 12 words". Only a text that was read back counts as typed; otherwise we say that it was sent.
    fn inserted(self, words: u32, ms: f32, verified: bool) -> String {
        let secs = if ms.is_finite() { ms.max(0.0) / 1000.0 } else { 0.0 };
        let unit = self.pick("s", "ث");
        let time = if secs < 9.95 { format!("{secs:.1} {unit}") } else { format!("{secs:.0} {unit}") };
        let words = self.words(words);
        if verified {
            format!("{time} · {words}")
        } else {
            format!("{} · {time} · {words}", self.pick("Sent", "اتبعت"))
        }
    }

    pub fn message(self, message: &PillMessage) -> String {
        match message {
            PillMessage::None => String::new(),
            PillMessage::Fail(reason) => self.fail(reason),
            PillMessage::Hold(reason) => self.held(*reason).into(),
            PillMessage::Inserted { words, ms, verified } => self.inserted(*words, *ms, *verified),
            PillMessage::Copied => self.pick("Copied", "اتنسخ").into(),
            PillMessage::Cancelled => self.pick("Cancelled", "اتلغى").into(),
            PillMessage::TryingBackup => self.pick("Trying another engine…", "بجرّب محرك تاني…").into(),
            PillMessage::LimitSoon(secs) => self.time_left(*secs),
            PillMessage::SavedOffline => self
                .pick("No internet. It will be written when you’re back online.", "مفيش نت. هيتكتب أول ما النت يرجع.")
                .into(),
            PillMessage::NoSelection => self.pick("Select some text first", "علّم على النص الأول").into(),
            PillMessage::NothingYet => self.pick("Nothing dictated yet", "لسه ما قلتش حاجة").into(),
        }
    }

    fn fail(self, reason: &FailReason) -> String {
        let named = |name: &str, with: [&str; 2], without: [&'static str; 2]| {
            let index = usize::from(self == Lang::Ar);
            if name.trim().is_empty() {
                without[index].to_string()
            } else {
                with[index].replace("{}", name.trim())
            }
        };
        match reason {
            FailReason::NoSpeech => self.pick("No speech heard", "ما سمعتش كلام").into(),
            FailReason::NoApiKey => self.pick("Add your free Google key first", "حط مفتاح جوجل المجاني الأول").into(),
            FailReason::BadApiKey => self.pick("The key was refused", "المفتاح مرفوض").into(),
            FailReason::RateLimited(0) => self
                .pick("Free limit reached. Try again in a little while.", "وصلت للحد المجاني. جرّب كمان شوية.")
                .into(),
            FailReason::RateLimited(secs) => match self {
                Lang::En => format!("Free limit reached. Try again in {}.", self.seconds(*secs)),
                Lang::Ar => format!("وصلت للحد المجاني. جرّب بعد {}.", self.seconds(*secs)),
            },
            FailReason::Offline => self.pick("No internet. The recording is safe.", "مفيش نت. التسجيل محفوظ.").into(),
            FailReason::Timeout => {
                self.pick("No answer in time. The recording is safe.", "مفيش رد في الوقت. التسجيل محفوظ.").into()
            }
            FailReason::Server(_) => self
                .pick(
                    "The speech service had a problem. The recording is safe.",
                    "خدمة الكلام فيها مشكلة. التسجيل محفوظ.",
                )
                .into(),
            FailReason::Rejected(_) => {
                self.pick("The result did not look like your words.", "اللي رجع مش شبه كلامك.").into()
            }
            FailReason::MicUnavailable(mic) => named(
                mic,
                ["Could not open {}", "ما عرفتش أفتح {}"],
                ["Could not open the microphone", "ما عرفتش أفتح المايك"],
            ),
            FailReason::MicBlocked => self
                .pick(
                    "Windows blocks the microphone. Allow it in Privacy settings.",
                    "ويندوز قافل المايك. اسمح بيه من إعدادات الخصوصية.",
                )
                .into(),
            FailReason::MicBusy(mic) => named(
                mic,
                ["Another app is using {}", "برنامج تاني ماسك {}"],
                ["Another app is using the microphone", "برنامج تاني ماسك المايك"],
            ),
            FailReason::MicSilent(mic) => named(
                mic,
                ["No sound from {}. Is it muted?", "مفيش صوت جاي من {}. مقفول؟"],
                ["No sound from the microphone. Is it muted?", "مفيش صوت جاي من المايك. مقفول؟"],
            ),
            FailReason::Internal(_) => {
                self.pick("Something went wrong. The recording is safe.", "حصلت مشكلة. التسجيل محفوظ.").into()
            }
        }
    }

    fn held(self, reason: HoldReason) -> &'static str {
        match reason {
            HoldReason::TargetGone => self.pick("Not typed: the window was closed", "ما اتكتبش: الشباك اتقفل"),
            HoldReason::NoTextField => {
                self.pick("Not typed: no text box was selected", "ما اتكتبش: ما كنتش واقف في مكان كتابة")
            }
            HoldReason::Password => self.pick("Not typed: that is a password box", "ما اتكتبش: دي خانة باسورد"),
            HoldReason::ReadOnly => self.pick("Not typed: that text can’t be edited", "ما اتكتبش: النص ده ما بيتعدلش"),
            HoldReason::Elevated => {
                self.pick("Not typed: that app runs as administrator", "ما اتكتبش: البرنامج شغال كمسؤول")
            }
            HoldReason::TargetBusy => self.pick("Not typed: that app was frozen", "ما اتكتبش: البرنامج كان مهنّج"),
            HoldReason::UserMovedOn => {
                self.pick("Not typed: you had moved on", "ما اتكتبش: كنت بدأت تكتب في مكان تاني")
            }
            HoldReason::ModifiersHeld => self.pick(
                "Not typed: Ctrl, Alt, Shift or Win stayed down",
                "ما اتكتبش: زرار Ctrl أو Alt أو Shift فضل مضغوط",
            ),
            HoldReason::CopyOnly => self.pick("Copied, not typed", "اتنسخ من غير كتابة"),
            HoldReason::Error => self.pick("Not typed. Your text is here.", "ما اتكتبش. النص موجود هنا."),
        }
    }

    /// Said while the user is still talking, when we already know that the text cannot be typed there.
    pub fn will_be_held(self, reason: HoldReason) -> &'static str {
        match reason {
            HoldReason::Password => {
                self.pick("This is a password box. Your text will wait here.", "دي خانة باسورد. النص هيستناك هنا.")
            }
            HoldReason::ReadOnly => self
                .pick("This text can’t be edited. Your text will wait here.", "النص ده ما بيتعدلش. كلامك هيستناك هنا."),
            HoldReason::Elevated => self.pick(
                "This app runs as administrator. Your text will wait here.",
                "البرنامج ده شغال كمسؤول. النص هيستناك هنا.",
            ),
            HoldReason::CopyOnly => self.pick("Your text will be copied, not typed.", "النص هيتنسخ من غير كتابة."),
            _ => self
                .pick("No text box is selected. Your text will wait here.", "مش واقف في مكان كتابة. النص هيستناك هنا."),
        }
    }

    // --- buttons

    /// Words on a button; None = the button is a symbol.
    pub fn button(self, button: PillButton) -> Option<&'static str> {
        Some(match button {
            PillButton::Retry => self.pick("Retry", "جرّب تاني"),
            PillButton::Copy => self.pick("Copy", "انسخ"),
            PillButton::InsertHere => self.pick("Insert here", "اكتبه هنا"),
            PillButton::Restore => self.pick("Restore", "رجّعه"),
            PillButton::UndoCleanup => self.pick("Exact words", "كلامي بالظبط"),
            PillButton::Main
            | PillButton::Cancel
            | PillButton::NextMode
            | PillButton::OpenWindow
            | PillButton::Dismiss => return None,
        })
    }

    pub fn open_keys(self) -> &'static str {
        self.pick("Open keys", "افتح المفاتيح")
    }

    pub fn tip(self, button: PillButton, recording: bool, key: &str) -> String {
        let with_key =
            |text: &str, key: &str| if key.is_empty() { text.to_string() } else { format!("{text} ({key})") };
        match button {
            PillButton::Main if recording => with_key(self.pick("Stop and write", "وقّف واكتب"), key),
            PillButton::Main => with_key(self.pick("Dictate", "ابدأ الإملاء"), key),
            PillButton::Cancel => with_key(self.pick("Cancel", "إلغاء"), "Esc"),
            PillButton::NextMode => self.pick("Change the style", "غيّر الأسلوب").into(),
            PillButton::OpenWindow => self.pick("Open Kalam", "افتح كلام").into(),
            PillButton::Dismiss => self.pick("Close", "اقفل").into(),
            PillButton::Retry
            | PillButton::Copy
            | PillButton::InsertHere
            | PillButton::UndoCleanup
            | PillButton::Restore => String::new(),
        }
    }

    // --- the tray

    pub fn app_name(self) -> &'static str {
        self.pick("Kalam", "كلام")
    }

    pub fn ready(self, key: &str) -> String {
        match (self, key) {
            (Lang::En, "") => "Kalam: ready".into(),
            (Lang::En, _) => format!("Kalam: hold {key} and talk"),
            (Lang::Ar, "") => "كلام: جاهز".into(),
            (Lang::Ar, _) => format!("كلام: خليك دايس على {key} واتكلم"),
        }
    }

    pub fn listening(self) -> &'static str {
        self.pick("Kalam: listening", "كلام: سامعك")
    }

    pub fn paused(self) -> &'static str {
        self.pick("Kalam: hotkeys are paused", "كلام: الزراير متوقفة")
    }

    pub fn start(self) -> &'static str {
        self.pick("Start dictation", "ابدأ الإملاء")
    }

    pub fn stop(self) -> &'static str {
        self.pick("Stop and write", "وقّف واكتب")
    }

    pub fn style(self) -> &'static str {
        self.pick("Style", "الأسلوب")
    }

    pub fn microphone(self) -> &'static str {
        self.pick("Microphone", "المايك")
    }

    pub fn default_mic(self, name: Option<&str>) -> String {
        let default = self.pick("Windows default", "اختيار ويندوز");
        name.map_or(default.to_string(), |name| format!("{default}: {name}"))
    }

    pub fn missing_mic(self, name: &str) -> String {
        format!("{name} ({})", self.pick("not connected", "مش متوصل"))
    }

    pub fn paste_last(self) -> &'static str {
        self.pick("Paste the last text again", "اكتب آخر نص تاني")
    }

    pub fn open(self) -> &'static str {
        self.pick("Open Kalam", "افتح كلام")
    }

    pub fn reset_pill(self) -> &'static str {
        self.pick("Put the pill back", "رجّع الشريط مكانه")
    }

    pub fn pause_keys(self) -> &'static str {
        self.pick("Pause hotkeys", "وقّف الزراير مؤقتًا")
    }

    pub fn autostart(self) -> &'static str {
        self.pick("Start with Windows", "يبدأ مع ويندوز")
    }

    pub fn quit(self) -> &'static str {
        self.pick("Quit", "خروج")
    }
}

/// "1:05"
pub fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The setting "shift+f8" as people write it: "Shift+F8".
pub fn key_label(setting: &str) -> String {
    let part = |part: &str| match part.trim() {
        "esc" | "escape" => "Esc".to_string(),
        "win" | "windows" => "Win".to_string(),
        "pageup" | "page up" => "PgUp".to_string(),
        "pagedown" | "page down" => "PgDn".to_string(),
        "mouse4" | "mouse x1" | "x1" => "Mouse 4".to_string(),
        "mouse5" | "mouse x2" | "x2" => "Mouse 5".to_string(),
        other => other.split([' ', '_']).filter(|w| !w.is_empty()).map(capital).collect::<Vec<_>>().join(" "),
    };
    setting.split('+').map(part).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("+")
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_counts_are_grammatical() {
        let say = |n| Lang::Ar.words(n);
        assert_eq!([say(1), say(2), say(3), say(10)], ["كلمة واحدة", "كلمتين", "3 كلمات", "10 كلمات"]);
        assert_eq!([say(11), say(100), say(103)], ["11 كلمة", "100 كلمة", "103 كلمات"]);
        assert_eq!(Lang::En.words(1), "1 word");
    }

    #[test]
    fn only_a_verified_text_counts_as_typed() {
        let say = |lang: Lang, verified| lang.message(&PillMessage::Inserted { words: 12, ms: 420.0, verified });
        assert_eq!(say(Lang::En, true), "0.4 s · 12 words");
        assert_eq!(say(Lang::En, false), "Sent · 0.4 s · 12 words");
        assert_eq!(say(Lang::Ar, true), "0.4 ث · 12 كلمة");
        let slow = Lang::En.message(&PillMessage::Inserted { words: 1, ms: 12_300.0, verified: true });
        assert_eq!(slow, "12 s · 1 word");
    }

    #[test]
    fn keys_read_like_on_the_keyboard() {
        assert_eq!(key_label("f8"), "F8");
        assert_eq!(key_label("shift+f8"), "Shift+F8");
        assert_eq!(key_label("ctrl+win+space"), "Ctrl+Win+Space");
        assert_eq!(key_label("mouse4"), "Mouse 4");
        assert_eq!(key_label("right ctrl"), "Right Ctrl");
        assert_eq!(key_label(""), "");
    }

    #[test]
    fn every_failure_says_something_without_technical_details() {
        let secret = "HTTP 503 {json}";
        let reasons = [
            FailReason::NoSpeech,
            FailReason::NoApiKey,
            FailReason::BadApiKey,
            FailReason::RateLimited(0),
            FailReason::RateLimited(7),
            FailReason::Offline,
            FailReason::Timeout,
            FailReason::Server(secret.into()),
            FailReason::Rejected(secret.into()),
            FailReason::MicUnavailable(String::new()),
            FailReason::MicSilent("Headset".into()),
            FailReason::Internal(secret.into()),
        ];
        for lang in [Lang::En, Lang::Ar] {
            for reason in &reasons {
                let text = lang.message(&PillMessage::Fail(reason.clone()));
                assert!(!text.is_empty() && !text.contains(secret) && !text.contains("{}"), "{text}");
            }
        }
        let mic = Lang::En.message(&PillMessage::Fail(FailReason::MicSilent("Headset".into())));
        assert_eq!(mic, "No sound from Headset. Is it muted?");
    }
}
