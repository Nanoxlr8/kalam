//! When is a live turn over, and what was said? Pure logic, fed with messages and times.
//!
//! The server is not consistent about the end. Four cases are known from real sessions:
//! 1. final, then `generationComplete` or `turnComplete`: over at once.
//! 2. final, and nothing else ever: over after a short grace.
//! 3. the end mark (or the final) of an earlier part of the speech lands after our end signal: not over.
//! 4. everything was final before the end signal: only an end mark comes, no new final. Over after a short settle time.
use super::proto::{ServerMessage, UsageMetadata};
use crate::tuning::Tuning;
use kalam_core::Usage;
use tokio::time::Instant;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LiveText {
    pub text: String,
    /// The literal words of a cleaned text. None when `text` is literal itself, or when there were no live words.
    pub literal: Option<String>,
    pub usage: Usage,
}

#[derive(Debug)]
pub(crate) struct Turn {
    smart: bool,
    /// A voice edit: the final has nothing to do with the spoken words.
    edit: bool,
    /// VERBATIM: one per part of the speech. SMART: only the newest, because each one covers the whole session.
    finals: Vec<String>,
    /// Literal words of the parts that are final.
    said: Vec<String>,
    /// Live guess of the part that is not final yet.
    interim: String,
    usage: UsageMetadata,
    ended: Option<Instant>,
    /// Speech was sent after the last final, so another final must follow.
    voice_since_final: bool,
    /// Since the end signal.
    last_final: Option<Instant>,
    last_mark: Option<Instant>,
    doubtful: bool,
}

fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

impl Turn {
    pub fn new(smart: bool, edit: bool) -> Turn {
        Turn {
            smart,
            edit,
            finals: vec![],
            said: vec![],
            interim: String::new(),
            usage: UsageMetadata::default(),
            ended: None,
            voice_since_final: false,
            last_final: None,
            last_mark: None,
            doubtful: false,
        }
    }

    pub fn sent_voice(&mut self) {
        self.voice_since_final = true;
    }

    pub fn sent_end(&mut self, now: Instant) {
        self.ended = Some(now);
    }

    /// True when the live words changed.
    pub fn on_message(&mut self, now: Instant, message: &ServerMessage) -> bool {
        if let Some(usage) = &message.usage_metadata {
            self.usage = usage.clone();
        }
        let mut changed = false;
        let mut mark = message.voice_activity.as_ref().is_some_and(|v| v.kind == "ACTIVITY_END");
        if let Some(content) = &message.server_content {
            if let Some(guess) = &content.interim_input_transcription {
                changed |= self.on_guess(&guess.text);
            }
            if let Some(words) = &content.input_transcription {
                self.on_final(now, &words.text);
                changed = true;
            }
            mark |= content.generation_complete || content.turn_complete;
        }
        if mark && self.ended.is_some() {
            self.last_mark = Some(now);
        }
        changed
    }

    fn on_guess(&mut self, text: &str) -> bool {
        // Should the guess ever cover the parts that are final already, it replaces them.
        let said = self.said.join(" ");
        if !said.is_empty() && text.len() > said.len() && text.starts_with(&said) {
            self.said.clear();
        }
        let changed = self.interim != text;
        self.interim = text.to_string();
        changed
    }

    fn on_final(&mut self, now: Instant, text: &str) {
        self.doubtful = self.covers_too_little(text);
        if self.smart {
            self.finals.clear();
        }
        self.finals.push(text.trim().to_string());
        if self.doubtful {
            // Probably an earlier part. The guess for the rest stays, and so does the wait for its final.
            self.last_final = self.ended.map(|_| now);
            return;
        }
        let part = std::mem::take(&mut self.interim);
        if !part.trim().is_empty() {
            self.said.push(part.trim().to_string());
        } else if !self.smart || self.said.is_empty() {
            self.said.push(text.trim().to_string());
        }
        self.voice_since_final = false;
        self.last_final = self.ended.map(|_| now);
    }

    fn covers_too_little(&self, text: &str) -> bool {
        if self.edit {
            return false;
        }
        let (heard, least) = if self.smart { (words(&self.literal()), 8) } else { (words(&self.interim), 4) };
        heard >= least && words(text) * 5 < heard * 2
    }

    /// The moment at which the turn counts as over if nothing else arrives. `now` or earlier = it is over.
    pub fn over_at(&self, t: &Tuning) -> Option<Instant> {
        self.ended?;
        let grace = if self.doubtful { t.doubt_grace } else { t.final_grace };
        match (self.last_final, self.last_mark) {
            (Some(last), Some(mark)) if mark >= last && !self.doubtful => Some(mark),
            (Some(last), mark) => Some(mark.map_or(last, |m| m.max(last)) + grace),
            // An end mark while words are still open belongs to an earlier part.
            (None, Some(mark)) if self.interim.trim().is_empty() => {
                Some(mark + if self.voice_since_final { t.settle * 3 } else { t.settle })
            }
            _ => None,
        }
    }

    /// Every word heard so far, literally.
    pub fn literal(&self) -> String {
        let parts = self.said.iter().map(String::as_str).chain([self.interim.trim()]);
        parts.filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
    }

    pub fn result(&self) -> LiveText {
        let text = self.finals.iter().map(String::as_str).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
        let literal = Some(self.literal()).filter(|l| self.smart && !l.is_empty());
        LiveText { text, literal, usage: self.usage.usage(true) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Bench {
        turn: Turn,
        t0: Instant,
        tuning: Tuning,
    }

    impl Bench {
        fn new(smart: bool) -> Bench {
            Bench { turn: Turn::new(smart, false), t0: Instant::now(), tuning: Tuning::default() }
        }

        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }

        fn get(&mut self, ms: u64, json: &str) -> &mut Self {
            let message = serde_json::from_str(json).unwrap();
            self.turn.on_message(self.at(ms), &message);
            self
        }

        fn guess(&mut self, ms: u64, text: &str) -> &mut Self {
            self.turn.sent_voice();
            self.get(ms, &format!(r#"{{"serverContent":{{"interimInputTranscription":{{"text":"{text}"}}}}}}"#))
        }

        fn last(&mut self, ms: u64, text: &str) -> &mut Self {
            self.get(ms, &format!(r#"{{"serverContent":{{"inputTranscription":{{"text":"{text}"}}}}}}"#))
        }

        fn mark(&mut self, ms: u64) -> &mut Self {
            self.get(ms, r#"{"serverContent":{"generationComplete":true}}"#)
        }

        fn end(&mut self, ms: u64) -> &mut Self {
            self.turn.sent_end(self.at(ms));
            self
        }

        fn over_ms(&self) -> Option<u64> {
            self.turn.over_at(&self.tuning).map(|t| (t - self.t0).as_millis() as u64)
        }
    }

    #[test]
    fn case_1_final_and_end_mark() {
        let mut b = Bench::new(true);
        b.guess(100, "امم عندنا meeting").end(1000).last(1350, "عندنا meeting").mark(1360);
        assert_eq!(b.over_ms(), Some(1360));
        assert_eq!(b.turn.result().text, "عندنا meeting");
        assert_eq!(b.turn.result().literal.as_deref(), Some("امم عندنا meeting"));
        // Both in one message.
        let mut b = Bench::new(true);
        b.end(1000).get(1350, r#"{"serverContent":{"inputTranscription":{"text":"تمام"},"turnComplete":true}}"#);
        assert_eq!(b.over_ms(), Some(1350));
    }

    #[test]
    fn case_2_no_end_mark() {
        let mut b = Bench::new(true);
        b.guess(100, "تمام").end(1000);
        assert_eq!(b.over_ms(), None);
        b.last(1350, "تمام");
        assert_eq!(b.over_ms(), Some(1500));
    }

    #[test]
    fn case_3_end_mark_of_an_earlier_part() {
        let mut b = Bench::new(false);
        b.guess(100, "أول جزء").last(300, "أول جزء").guess(500, "تاني جزء").end(1000).mark(1010);
        assert_eq!(b.over_ms(), None, "the second part is still open");
        b.last(1350, "تاني جزء").mark(1351);
        assert_eq!(b.over_ms(), Some(1351));
        assert_eq!(b.turn.result().text, "أول جزء تاني جزء");
        assert_eq!(b.turn.result().literal, None);
    }

    #[test]
    fn case_3_final_of_an_earlier_part() {
        let mut b = Bench::new(true);
        b.guess(100, "one two three four five six seven eight nine ten").end(1000).last(1010, "One two.").mark(1011);
        assert_eq!(b.over_ms(), Some(1411), "too short to be everything, so wait a little");
        b.last(1300, "One two three four five six seven eight nine ten.").mark(1310);
        assert_eq!(b.over_ms(), Some(1310));
        assert_eq!(b.turn.result().text, "One two three four five six seven eight nine ten.");
        assert_eq!(b.turn.result().literal.as_deref(), Some("one two three four five six seven eight nine ten"));
    }

    #[test]
    fn case_4_everything_was_final_before_the_end() {
        let mut b = Bench::new(true);
        b.guess(100, "تمام").last(700, "تمام.").end(1000);
        assert_eq!(b.over_ms(), None);
        b.get(1050, r#"{"voiceActivity":{"type":"ACTIVITY_END"}}"#);
        assert_eq!(b.over_ms(), Some(1300));
        assert_eq!(b.turn.result().text, "تمام.");
        // Speech went out after that final: give its words more time.
        let mut b = Bench::new(true);
        b.guess(100, "تمام").last(700, "تمام.");
        b.turn.sent_voice();
        b.end(1000).mark(1050);
        assert_eq!(b.over_ms(), Some(1800));
        b.last(1400, "تمام يا باشا.").mark(1401);
        assert_eq!(b.over_ms(), Some(1401));
    }

    #[test]
    fn smart_finals_replace_and_verbatim_finals_join() {
        let mut b = Bench::new(true);
        b.guess(1, "a b").last(2, "A").guess(3, "c d").end(4).last(5, "A c").mark(6);
        assert_eq!(b.turn.result().text, "A c");
        assert_eq!(b.turn.result().literal.as_deref(), Some("a b c d"));
        let mut b = Bench::new(false);
        b.last(2, "A").last(3, "").end(4).last(5, "c").mark(6);
        assert_eq!(b.turn.result().text, "A c");
    }

    #[test]
    fn an_empty_final_is_an_answer() {
        let mut b = Bench::new(true);
        b.end(1000).get(1200, r#"{"serverContent":{"inputTranscription":{}}}"#).mark(1201);
        assert_eq!(b.over_ms(), Some(1201));
        assert_eq!(b.turn.result(), LiveText::default());
    }

    #[test]
    fn guesses_that_repeat_finished_parts_are_not_doubled() {
        let mut b = Bench::new(true);
        b.guess(1, "one two").last(2, "One two").guess(3, "one two three");
        assert_eq!(b.turn.literal(), "one two three");
    }
}
