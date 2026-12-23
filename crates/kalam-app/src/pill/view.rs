//! What the pill shows for a given state: sizes, texts, buttons. Everything in dp from the pill's top left corner.
//! Built when something changes, not for every frame. In Arabic the whole pill is mirrored.
use super::canvas::{Area, Canvas, Fit, Style, Text};
use super::icons::Icon;
use super::place::{Grow, REST_HEIGHT};
use super::strings::{clock, Lang};
use super::theme::{Color, Palette};
use super::wave::{PITCH, SIDE};
use super::words::{starts_rtl, Words};
use kalam_core::orchestrator::{PillButton, PillMessage, PillModel, PillPhase};
use kalam_core::FailReason;
use windows::core::Result;

const REST_WIDTH: f32 = 44.0;
/// Height of the row with the wave.
const ROW: f32 = 40.0;
const BAR: f32 = 36.0;
/// Width as soon as there are words to read.
const WIDE: f32 = 420.0;
const MARGIN: f32 = 18.0;
const SYMBOL: f32 = 28.0;
const WAVE: f32 = PITCH * (2 * SIDE + 1) as f32;
/// Lines of live words, and of the finished text on a card.
const LIVE_LINES: usize = 2;
const CARD_LINES: usize = 3;
pub const CORNER: f32 = 20.0;

pub struct Look {
    pub palette: Palette,
    pub lang: Lang,
    /// "F8"
    pub key: String,
}

pub struct Facts<'a> {
    pub model: &'a PillModel,
    /// The mouse is over the resting pill.
    pub open: bool,
    /// Seconds since listening began.
    pub secs: u32,
    /// The microphone takes long enough to say so.
    pub slow: bool,
    pub words: &'a Words,
    pub grow: Grow,
}

/// Two views with the same face replace each other at once, others fade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Rest,
    Bar,
    Arming { slow: bool },
    Listening,
    Working,
    Message,
}

pub enum Paint {
    Fill(Area, f32, Color),
    Outline(Area, f32, Color),
    Text(Text, f32, f32, Color),
    Icon(Icon, (f32, f32), f32, Color),
    /// A tick that draws itself; the middle and the colour.
    Tick((f32, f32), Color),
}

pub struct Button {
    pub id: PillButton,
    pub area: Area,
    pub fill: Option<Color>,
    /// Only for buttons without words.
    pub tip: String,
}

pub struct LiveWords {
    pub text: Text,
    pub x: f32,
    pub top: f32,
    pub lines: usize,
}

pub struct View {
    pub face: Face,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub paint: Vec<Paint>,
    pub buttons: Vec<Button>,
    /// The middle of the wave.
    pub wave: Option<(f32, f32)>,
    /// The wave is in the accent colour even without a voice.
    pub lit: bool,
    pub words: Option<LiveWords>,
    /// For screen readers.
    pub title: String,
}

impl View {
    pub fn button_at(&self, x: f32, y: f32) -> Option<PillButton> {
        self.buttons.iter().rev().find(|b| b.area.holds(x, y)).map(|b| b.id)
    }

    /// Whether going from `self` to `next` is a change of scene or only new numbers.
    pub fn becomes(&self, next: &View) -> bool {
        self.face == next.face && (self.face != Face::Message || self.title == next.title)
    }
}

pub fn build(canvas: &mut Canvas, look: &Look, facts: &Facts) -> Result<View> {
    let sheet = Sheet { canvas, look, width: 0.0, paint: vec![], buttons: vec![] };
    match facts.model.phase {
        PillPhase::Idle if facts.open => sheet.bar(facts),
        PillPhase::Idle => Ok(sheet.rest(facts)),
        PillPhase::Arming | PillPhase::Listening | PillPhase::Working => sheet.talk(facts),
        PillPhase::Done | PillPhase::Held | PillPhase::Notice | PillPhase::Error => {
            if facts.model.preview.trim().is_empty() || facts.model.phase == PillPhase::Done {
                sheet.strip(facts)
            } else {
                sheet.card(facts)
            }
        }
    }
}

struct Sheet<'a> {
    canvas: &'a mut Canvas,
    look: &'a Look,
    /// Needed before anything is placed, because Arabic is laid out from the right.
    width: f32,
    paint: Vec<Paint>,
    buttons: Vec<Button>,
}

impl Sheet<'_> {
    fn rtl(&self) -> bool {
        self.look.lang.is_rtl()
    }

    fn left(&self, start: f32, width: f32) -> f32 {
        if self.rtl() {
            self.width - start - width
        } else {
            start
        }
    }

    fn say(&mut self, content: &str, style: Style, fit: Fit) -> Result<Text> {
        let rtl = self.rtl();
        self.canvas.text(content, style, rtl, fit)?.shrink()
    }

    /// Names of apps and microphones come in any language.
    fn name(&mut self, content: &str, style: Style, most: f32) -> Result<Text> {
        let rtl = starts_rtl(content).unwrap_or(self.rtl());
        self.canvas.text(content, style, rtl, Fit::Within(most))
    }

    /// `start` counts from the side where reading begins; `middle` is the middle of the line. Returns where it ends.
    fn put(&mut self, text: Text, start: f32, middle: f32, color: Color) -> f32 {
        let (width, height) = (text.width, text.height);
        self.paint.push(Paint::Text(text, self.left(start, width), middle - height / 2.0, color));
        start + width
    }

    fn put_icon(&mut self, icon: Icon, start: f32, middle: f32, size: f32, color: Color) -> f32 {
        let x = self.left(start, size) + size / 2.0;
        self.paint.push(Paint::Icon(icon, (x, middle), size, color));
        start + size
    }

    fn tip(&self, id: PillButton, recording: bool) -> String {
        self.look.lang.tip(id, recording, &self.look.key)
    }

    fn symbol(
        &mut self,
        id: PillButton,
        icon: Icon,
        start: f32,
        middle: f32,
        colors: (Option<Color>, Color),
        tip: String,
    ) {
        let area = Area::new(self.left(start, SYMBOL), middle - SYMBOL / 2.0, SYMBOL, SYMBOL);
        self.buttons.push(Button { id, area, fill: colors.0, tip });
        let size = if icon == Icon::Mic { 17.0 } else { 15.0 };
        self.put_icon(icon, start + (SYMBOL - size) / 2.0, middle, size, colors.1);
    }

    fn word_button(&mut self, id: PillButton, text: Text, start: f32, middle: f32, main: bool) -> f32 {
        let palette = self.look.palette;
        let width = button_width(&text);
        let area = Area::new(self.left(start, width), middle - SYMBOL / 2.0, width, SYMBOL);
        let (fill, ink) = if main { (palette.accent, palette.on_accent) } else { (palette.control, palette.ink) };
        self.buttons.push(Button { id, area, fill: Some(fill), tip: String::new() });
        self.put(text, start + (width - button_text(width)) / 2.0, middle, ink);
        start + width
    }

    fn finish(self, face: Face, height: f32, title: String) -> View {
        View {
            face,
            width: self.width,
            height,
            radius: (height / 2.0).min(CORNER),
            paint: self.paint,
            buttons: self.buttons,
            wave: None,
            lit: false,
            words: None,
            title,
        }
    }

    // --- at rest

    fn rest(mut self, facts: &Facts) -> View {
        self.width = REST_WIDTH;
        let title = self.look.lang.ready(&self.look.key);
        let mut view = self.finish(Face::Rest, REST_HEIGHT, title);
        view.wave = Some((REST_WIDTH / 2.0, REST_HEIGHT / 2.0));
        view.lit = facts.model.queued > 0;
        view
    }

    /// Dictate, its key, the style, exact words, open.
    fn bar(mut self, facts: &Facts) -> Result<View> {
        let (palette, lang) = (self.look.palette, self.look.lang);
        let key = self.look.key.clone();
        let has = |id| facts.model.buttons.contains(&id);
        let mode = self.say(lang.mode(facts.model.mode), Style::Label, Fit::OneLine)?;
        let undo = if has(PillButton::UndoCleanup) {
            Some(self.say(lang.button(PillButton::UndoCleanup).unwrap_or_default(), Style::Label, Fit::OneLine)?)
        } else {
            None
        };
        let queued = if facts.model.queued > 0 {
            Some(self.say(&lang.queued(facts.model.queued), Style::Body, Fit::OneLine)?)
        } else {
            None
        };
        let cap = if key.is_empty() {
            None
        } else {
            Some(self.canvas.text(&key, Style::Small, false, Fit::Within(110.0))?)
        };

        let after_mic = 4.0 + SYMBOL + 8.0;
        let cap_width = cap.as_ref().map_or(0.0, |t| t.width + 14.0);
        let mode_start = after_mic + if cap.is_some() { cap_width + 4.0 } else { 0.0 };
        let mode_width = 10.0 + mode.width + 5.0 + 13.0 + 8.0;
        let undo_start = mode_start + mode_width + 2.0;
        let queued_start = undo_start + undo.as_ref().map_or(0.0, |t| button_width(t) + 4.0);
        let open_start = queued_start + queued.as_ref().map_or(0.0, |t| t.width + 12.0);
        self.width = open_start + SYMBOL + 4.0;

        let middle = BAR / 2.0;
        let tip = self.tip(PillButton::Main, false);
        self.symbol(PillButton::Main, Icon::Mic, 4.0, middle, (Some(palette.accent), palette.on_accent), tip);
        if let Some(cap) = cap {
            let area = Area::new(self.left(after_mic, cap_width), middle - 10.0, cap_width, 20.0);
            self.paint.push(Paint::Fill(area, 5.0, palette.control));
            self.paint.push(Paint::Outline(area, 5.0, palette.line));
            self.put(cap, after_mic + 7.0, middle, palette.ink_2);
        }
        let area = Area::new(self.left(mode_start, mode_width), middle - SYMBOL / 2.0, mode_width, SYMBOL);
        let tip = self.tip(PillButton::NextMode, false);
        self.buttons.push(Button { id: PillButton::NextMode, area, fill: None, tip });
        let end = self.put(mode, mode_start + 10.0, middle, palette.ink);
        self.put_icon(Icon::Next, end + 5.0, middle, 13.0, palette.ink_3);
        if let Some(undo) = undo {
            self.word_button(PillButton::UndoCleanup, undo, undo_start, middle, false);
        }
        if let Some(queued) = queued {
            self.put(queued, queued_start + 4.0, middle, palette.ink_2);
        }
        let tip = self.tip(PillButton::OpenWindow, false);
        self.symbol(PillButton::OpenWindow, Icon::Open, open_start, middle, (None, palette.ink_2), tip);
        let title = lang.ready(&key);
        Ok(self.finish(Face::Bar, BAR, title))
    }

    // --- while talking and writing

    fn talk(mut self, facts: &Facts) -> Result<View> {
        let (palette, lang, model) = (self.look.palette, self.look.lang, facts.model);
        let listening = model.phase == PillPhase::Listening;
        let working = model.phase == PillPhase::Working;

        // The cell before the wave: time or status.
        let status = match (&model.message, model.phase) {
            (PillMessage::LimitSoon(secs), _) => lang.time_left(*secs),
            (PillMessage::TryingBackup, _) => lang.message(&model.message),
            (_, PillPhase::Listening) => clock(facts.secs),
            (_, PillPhase::Working) => lang.writing().into(),
            _ if facts.slow => lang.arming().into(),
            _ => String::new(),
        };
        let limit = matches!(model.message, PillMessage::LimitSoon(_));
        // Digits differ a little in width; the wave must not tremble because of it.
        let steady: String = status.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        let status_width = self.say(&steady, Style::Label, Fit::OneLine)?.width;
        let status = self.say(&status, Style::Label, Fit::OneLine)?;

        // The cell after it: what will happen where.
        let mode = if model.editing { lang.editing() } else { lang.mode(model.mode) };
        let mode = self.say(mode, Style::Body, Fit::OneLine)?;
        let target =
            if model.target.is_empty() { None } else { Some(self.name(&model.target, Style::Label, 130.0)?) };
        let queued = if model.queued > 0 {
            Some(self.canvas.text(&format!("+{}", model.queued), Style::Small, false, Fit::OneLine)?)
        } else {
            None
        };

        let lead = 6.0 + SYMBOL + 8.0;
        let dot = if listening { 13.0 } else { 0.0 };
        let lock = if listening && model.locked { 19.0 } else { 0.0 };
        let lead_end = lead + dot + status_width + lock;
        let stop = if listening && model.locked { SYMBOL + 14.0 } else { 16.0 };
        let target_width = target.as_ref().map_or(0.0, |t| 5.0 + 12.0 + 5.0 + t.width);
        let queued_width = queued.as_ref().map_or(0.0, |t| t.width + 12.0 + 7.0);
        let trail = mode.width + target_width + queued_width + stop;
        let gap = 14.0;
        let natural = lead_end + gap + WAVE + gap + trail;

        // Words and warnings are read in full width.
        let hint = match &model.message {
            PillMessage::None | PillMessage::LimitSoon(_) | PillMessage::TryingBackup => None,
            PillMessage::Hold(reason) => Some(lang.will_be_held(*reason).to_string()),
            other => Some(lang.message(other)),
        };
        let has_words = !facts.words.text().is_empty() && model.phase != PillPhase::Arming;
        self.width = if has_words || hint.is_some() { natural.max(WIDE) } else { natural };
        let inner = self.width - 2.0 * MARGIN;
        let hint = match hint {
            Some(hint) => Some(self.say(&hint, Style::Body, Fit::Lines(inner - 22.0, 2))?),
            None => None,
        };
        let words = if has_words {
            let rtl = facts.words.is_rtl().unwrap_or(self.rtl());
            Some(self.canvas.text(facts.words.text(), Style::Words, rtl, Fit::Lines(inner, usize::MAX))?)
        } else {
            None
        };
        let lines = words.as_ref().map_or(0, |t| t.line_starts.len().clamp(1, LIVE_LINES));
        let words_height = lines as f32 * Style::Words.line_height();
        let hint_height = hint.as_ref().map_or(0.0, |t| t.height);
        let between = if hint.is_some() && words.is_some() { 4.0 } else { 0.0 };
        let reading = words_height + hint_height + between;
        let (text_top, row_top, height) = match facts.grow {
            _ if reading == 0.0 => (0.0, 0.0, ROW),
            Grow::Up => (11.0, 11.0 + reading + 2.0, 11.0 + reading + 2.0 + ROW),
            Grow::Down => (ROW, 0.0, ROW + reading + 13.0),
        };

        if let Some(hint) = hint {
            let middle = text_top + Style::Body.line_height() / 2.0;
            self.put_icon(Icon::Warn, MARGIN, middle, 15.0, palette.amber);
            self.put(hint, MARGIN + 22.0, text_top + hint_height / 2.0, palette.amber);
        }
        let live = words.map(|text| LiveWords { text, x: MARGIN, top: text_top + hint_height + between, lines });

        let middle = row_top + ROW / 2.0;
        let tip = self.tip(PillButton::Cancel, true);
        self.symbol(PillButton::Cancel, Icon::Close, 6.0, middle, (None, palette.ink_2), tip);
        let mut at = lead;
        if listening {
            let area = Area::new(self.left(at, 7.0), middle - 3.5, 7.0, 7.0);
            self.paint.push(Paint::Fill(area, 3.5, palette.red));
            at += dot;
        }
        let status_ink = match () {
            _ if limit => palette.amber,
            _ if listening => palette.ink,
            _ => palette.ink_2,
        };
        self.put(status, at, middle, status_ink);
        if lock > 0.0 {
            self.put_icon(Icon::Lock, at + status_width + 7.0, middle - 0.5, 12.0, palette.ink_3);
        }
        let mut at = self.width - trail;
        let wave = (self.left(lead_end, at - lead_end) + (at - lead_end) / 2.0, middle);
        at = self.put(mode, at, middle, palette.ink_3);
        if let Some(target) = target {
            at = self.put_icon(Icon::Arrow, at + 5.0, middle, 12.0, palette.ink_3);
            at = self.put(target, at + 5.0, middle, palette.ink);
        }
        if let Some(queued) = queued {
            let width = queued.width + 12.0;
            let area = Area::new(self.left(at + 7.0, width), middle - 9.0, width, 18.0);
            self.paint.push(Paint::Fill(area, 9.0, palette.control));
            self.put(queued, at + 13.0, middle, palette.ink_2);
        }
        if listening && model.locked {
            let tip = self.tip(PillButton::Main, true);
            let start = self.width - 6.0 - SYMBOL;
            self.symbol(PillButton::Main, Icon::Stop, start, middle, (Some(palette.control), palette.red), tip);
        }

        let (face, title) = match model.phase {
            PillPhase::Listening if model.locked => {
                (Face::Listening, format!("{}, {}", lang.listening(), lang.hands_free()))
            }
            PillPhase::Listening => (Face::Listening, lang.listening().into()),
            PillPhase::Working => (Face::Working, format!("{}: {}", lang.app_name(), lang.writing())),
            _ => (Face::Arming { slow: facts.slow }, format!("{}: {}", lang.app_name(), lang.arming())),
        };
        let mut view = self.finish(face, height, title);
        view.wave = Some(wave);
        view.lit = working;
        view.words = live;
        Ok(view)
    }

    // --- messages

    fn sign(&mut self, facts: &Facts, start: f32, middle: f32) {
        let palette = self.look.palette;
        let size = 17.0;
        let (icon, color) = match (facts.model.phase, &facts.model.message) {
            (PillPhase::Done, message) => {
                // The tick in the accent colour is a promise that the text was read back.
                let sure = !matches!(message, PillMessage::Inserted { verified: false, .. });
                let color = if sure { palette.accent } else { palette.ink_2 };
                let x = self.left(start, size) + size / 2.0;
                self.paint.push(Paint::Tick((x, middle), color));
                return;
            }
            (PillPhase::Error, _) => (Icon::Warn, palette.red),
            (PillPhase::Held, _) => (Icon::Held, palette.accent),
            _ => (Icon::Info, palette.ink_2),
        };
        self.put_icon(icon, start, middle, size, color);
    }

    /// Buttons with words, the most useful one first.
    fn choices(&mut self, facts: &Facts) -> Result<Vec<(PillButton, Text)>> {
        let lang = self.look.lang;
        let about_keys = matches!(facts.model.message, PillMessage::Fail(FailReason::NoApiKey | FailReason::BadApiKey));
        let mut choices = vec![];
        for &id in &facts.model.buttons {
            let label = match id {
                PillButton::OpenWindow if about_keys => lang.open_keys(),
                PillButton::OpenWindow => lang.open(),
                _ => match lang.button(id) {
                    Some(label) => label,
                    None => continue,
                },
            };
            let text = self.say(label, Style::Label, Fit::OneLine)?;
            choices.push((id, text));
        }
        let first = if about_keys { PillButton::OpenWindow } else { PillButton::InsertHere };
        choices.sort_by_key(|(id, _)| *id != first);
        Ok(choices)
    }

    fn title(&self, facts: &Facts) -> String {
        let said = self.look.lang.message(&facts.model.message);
        if said.is_empty() {
            self.look.lang.app_name().into()
        } else {
            format!("{}: {said}", self.look.lang.app_name())
        }
    }

    /// One short sentence, with buttons beside it.
    fn strip(mut self, facts: &Facts) -> Result<View> {
        const MOST: f32 = 270.0;
        let palette = self.look.palette;
        let done = facts.model.phase == PillPhase::Done;
        let closes = facts.model.buttons.contains(&PillButton::Dismiss);
        let said = self.look.lang.message(&facts.model.message);
        let style = if done { Style::Label } else { Style::Body };
        let one_line = self.say(&said, style, Fit::OneLine)?;
        let text = if one_line.width <= MOST { one_line } else { self.say(&said, style, Fit::Lines(MOST, 3))? };
        let choices = self.choices(facts)?;

        let text_start = 14.0 + 17.0 + 9.0;
        let choices_start = text_start + text.width + 14.0;
        let choices_width: f32 = choices.iter().map(|(_, text)| button_width(text) + 6.0).sum();
        self.width = match (choices.is_empty(), closes) {
            (true, false) => text_start + text.width + 17.0,
            (true, true) => choices_start - 6.0 + SYMBOL + 6.0,
            (false, false) => choices_start + choices_width,
            (false, true) => choices_start + choices_width + SYMBOL + 6.0,
        };
        let least = if done { BAR } else { ROW + 2.0 };
        let height = (text.height + 22.0).max(least);
        let middle = height / 2.0;
        self.sign(facts, 14.0, middle);
        let ink = palette.ink;
        self.put(text, text_start, middle, ink);
        let mut at = choices_start;
        for (index, (id, text)) in choices.into_iter().enumerate() {
            at = self.word_button(id, text, at, middle, index == 0 && !done) + 6.0;
        }
        if closes {
            let start = self.width - SYMBOL - 6.0;
            let tip = self.tip(PillButton::Dismiss, false);
            self.symbol(PillButton::Dismiss, Icon::Close, start, middle, (None, palette.ink_2), tip);
        }
        let title = self.title(facts);
        Ok(self.finish(Face::Message, height, title))
    }

    /// A text that waits for the user.
    fn card(mut self, facts: &Facts) -> Result<View> {
        const PAD: f32 = 14.0;
        let palette = self.look.palette;
        let choices = self.choices(facts)?;
        let choices_width: f32 = choices.iter().map(|(_, text)| button_width(text) + 8.0).sum::<f32>() - 8.0;
        self.width = (choices_width + 2.0 * PAD).max(380.0);
        let head_start = PAD + 17.0 + 9.0;
        let said = self.look.lang.message(&facts.model.message);
        let head = self.say(&said, Style::Label, Fit::Lines(self.width - head_start - SYMBOL - 14.0, 2))?;
        let quote = facts.model.preview.split_whitespace().collect::<Vec<_>>().join(" ");
        let rtl = starts_rtl(&quote).unwrap_or(self.rtl());
        let quote_width = self.width - 2.0 * PAD;
        let quote = self.canvas.text(&quote, Style::Words, rtl, Fit::Lines(quote_width - 24.0, CARD_LINES))?;

        let head_middle = 13.0 + head.height / 2.0;
        let first_line = 13.0 + Style::Label.line_height() / 2.0;
        self.sign(facts, PAD, first_line);
        let quote_top = 13.0 + head.height + 10.0;
        let quote_height = quote.height + 16.0;
        self.put(head, head_start, head_middle, palette.ink);
        self.paint.push(Paint::Fill(Area::new(PAD, quote_top, quote_width, quote_height), 10.0, palette.inset));
        // Not mirrored: the text decides itself on which side it begins.
        self.paint.push(Paint::Text(quote, PAD + 12.0, quote_top + 8.0, palette.ink));
        let buttons_middle = quote_top + quote_height + 12.0 + SYMBOL / 2.0;
        let mut at = PAD;
        for (index, (id, text)) in choices.into_iter().enumerate() {
            at = self.word_button(id, text, at, buttons_middle, index == 0) + 8.0;
        }
        if facts.model.buttons.contains(&PillButton::Dismiss) {
            let start = self.width - SYMBOL - 9.0;
            let tip = self.tip(PillButton::Dismiss, false);
            self.symbol(PillButton::Dismiss, Icon::Close, start, first_line, (None, palette.ink_2), tip);
        }
        let title = self.title(facts);
        Ok(self.finish(Face::Message, buttons_middle + SYMBOL / 2.0 + PAD, title))
    }
}

/// Room for the text and air on both sides.
fn button_width(text: &Text) -> f32 {
    text.width + 24.0
}

fn button_text(width: f32) -> f32 {
    width - 24.0
}
