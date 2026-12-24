//! The moving picture: takes one view after the other and makes the way between them smooth. Knows nothing about windows.
use super::canvas::{Area, Canvas, Fit, Style, Text};
use super::motion::{Ramp, Spring};
use super::place::{Grow, Rect, Screen, Spot};
use super::shade::{cast, Shadow, Shape};
use super::theme::Palette;
use super::view::{Button, Face, LiveWords, Look, Paint, View};
use super::wave::{Motion, Wave, BAR as WAVE_BAR, SIDE};
use kalam_core::orchestrator::PillButton;
use windows::core::Result;

/// Dots on each side of the middle one at rest.
const REST_SIDE: f32 = 2.0;
/// Tallest bar of the wave.
const WAVE_HEIGHT: f32 = 26.0;
const LINE: f32 = Style::Words.line_height();
const ICON_STROKE: f32 = 1.3;
const TIP_HEIGHT: f32 = 25.0;
const TIP_GAP: f32 = 7.0;

struct Tip {
    text: Text,
    /// The button it belongs to.
    over: Area,
}

pub struct Scene {
    pub screen: Screen,
    pub spot: Spot,
    /// Pixels the pill still has to go to its new place.
    slide: [Spring; 2],
    view: View,
    leaving: Option<View>,
    /// How far the new view has faded in.
    shown: Ramp,
    size: [Spring; 3],
    pub wave: Wave,
    wave_at: [Spring; 2],
    wave_alpha: Ramp,
    words_height: Spring,
    words_seen: Spring,
    tick: Ramp,
    hot: Option<PillButton>,
    hot_alpha: Ramp,
    pressed: bool,
    tip: Option<Tip>,
    tip_alpha: Ramp,
    /// Of the whole window.
    pub opacity: Ramp,
    /// Reduced motion: every change is immediate.
    pub still: bool,
}

impl Scene {
    pub fn new(view: View, screen: Screen, spot: Spot) -> Scene {
        let slide = Spring::new(0.0, 0.38, 1.0);
        let size = |v| Spring::new(v, 0.36, 0.84);
        let wave_at = |v| Spring::new(v, 0.36, 1.0);
        let lines = Spring::new(0.0, 0.34, 1.0);
        let mut scene = Scene {
            screen,
            spot,
            slide: [slide; 2],
            size: [size(view.width), size(view.height), size(view.radius)],
            view,
            leaving: None,
            shown: Ramp::at(1.0),
            wave: Wave::new(REST_SIDE),
            wave_at: [wave_at(0.0), wave_at(0.0)],
            wave_alpha: Ramp::at(1.0),
            words_height: lines,
            words_seen: lines,
            tick: Ramp::at(0.0),
            hot: None,
            hot_alpha: Ramp::at(0.0),
            pressed: false,
            tip: None,
            tip_alpha: Ramp::at(0.0),
            opacity: Ramp::at(0.0),
            still: false,
        };
        scene.aim_wave(true);
        scene
    }

    pub fn set_view(&mut self, view: View) {
        let same = self.view.becomes(&view);
        for (spring, to) in self.size.iter_mut().zip([view.width, view.height, view.radius]) {
            spring.to(to);
        }
        let (motion, side) = match view.face {
            Face::Rest => (Motion::Rest, REST_SIDE),
            Face::Listening => (Motion::Live, SIDE as f32),
            Face::Working => (Motion::Shimmer, SIDE as f32),
            Face::Arming { .. } => (Motion::Rest, SIDE as f32),
            Face::Bar | Face::Message => (Motion::Rest, REST_SIDE),
        };
        self.wave.set(motion, side, self.still);
        match (&self.view.words, &view.words) {
            (_, None) => {}
            (None, Some(words)) => {
                self.words_height.jump(words.text.height);
                self.words_seen.jump(words.lines as f32 * LINE);
            }
            (Some(_), Some(words)) => {
                self.words_height.to(words.text.height);
                self.words_seen.to(words.lines as f32 * LINE);
            }
        }
        let had_wave = self.view.wave.is_some() && self.wave_alpha.value() > 0.0;
        let before = std::mem::replace(&mut self.view, view);
        if same {
            self.settle_words_if_still();
        } else {
            self.leaving = Some(before);
            self.shown.jump(0.0);
            self.shown.aim_after(1.0, 0.16, 0.05);
            self.tick.jump(0.0);
            self.tick.aim_after(1.0, 0.26, 0.12);
            self.point_at(None, false);
        }
        self.wave_alpha.to(f32::from(u8::from(self.view.wave.is_some())), 0.14);
        self.aim_wave(!had_wave);
        if self.still {
            self.finish();
        }
    }

    fn settle_words_if_still(&mut self) {
        if self.still {
            self.words_height.finish();
            self.words_seen.finish();
        }
    }

    /// The first `lines` lines of the live words are gone from the text; nothing moves on screen.
    pub fn forget_lines(&mut self, lines: usize) {
        self.words_height.shift(-(lines as f32) * LINE);
    }

    /// Moves to another place on the same screen, or appears on another one.
    pub fn stand(&mut self, screen: Screen, spot: Spot) {
        if self.screen == screen && self.spot == spot {
            return;
        }
        let before = self.resting_frame();
        let same_screen = self.screen == screen;
        (self.screen, self.spot) = (screen, spot);
        self.aim_wave(true);
        if !same_screen || self.still {
            self.slide.iter_mut().for_each(|s| s.jump(0.0));
            if !self.still && self.opacity.value() > 0.0 {
                self.opacity.jump(0.0);
                self.opacity.to(1.0, 0.18);
            }
            return;
        }
        let after = self.resting_frame();
        self.slide[0].shift((before.left - after.left) as f32);
        self.slide[1].shift((before.top - after.top) as f32);
        self.slide.iter_mut().for_each(|s| s.to(0.0));
    }

    /// Under the finger: no animation.
    pub fn carry_to(&mut self, screen: Screen, spot: Spot) {
        (self.screen, self.spot) = (screen, spot);
        self.slide.iter_mut().for_each(|s| s.jump(0.0));
        self.aim_wave(true);
    }

    pub fn point_at(&mut self, hot: Option<PillButton>, pressed: bool) {
        if hot != self.hot {
            if hot.is_some() {
                self.hot = hot;
                self.hot_alpha.jump(0.0);
            }
            self.hot_alpha.to(f32::from(u8::from(hot.is_some())), 0.09);
            self.hide_tip();
        }
        self.pressed = pressed && hot.is_some();
        if self.still {
            self.hot_alpha.finish();
        }
    }

    pub fn hot(&self) -> Option<PillButton> {
        self.hot.filter(|_| self.hot_alpha.target() > 0.0)
    }

    pub fn show_tip(&mut self, canvas: &mut Canvas, look: &Look) -> Result<()> {
        let Some(button) = self.hot().and_then(|hot| self.view.buttons.iter().find(|b| b.id == hot)) else {
            return Ok(());
        };
        if button.tip.is_empty() {
            return Ok(());
        }
        let text = canvas.text(&button.tip, Style::Small, look.lang.is_rtl(), Fit::OneLine)?;
        self.tip = Some(Tip { text, over: button.area });
        self.tip_alpha.to(1.0, 0.12);
        if self.still {
            self.tip_alpha.finish();
        }
        Ok(())
    }

    pub fn hide_tip(&mut self) {
        self.tip_alpha.to(0.0, 0.08);
        if self.still {
            self.tip_alpha.finish();
        }
    }

    pub fn step(&mut self, dt: f32) {
        let springs = self.size.iter_mut().chain(&mut self.slide).chain(&mut self.wave_at);
        springs.chain([&mut self.words_height, &mut self.words_seen]).for_each(|s| s.step(dt));
        let ramps = [&mut self.shown, &mut self.wave_alpha, &mut self.tick, &mut self.hot_alpha, &mut self.tip_alpha];
        ramps.into_iter().chain([&mut self.opacity]).for_each(|r| r.step(dt));
        self.wave.step(dt);
        self.forget_the_gone();
    }

    /// Straight to the end of every movement.
    pub fn finish(&mut self) {
        let springs = self.size.iter_mut().chain(&mut self.slide).chain(&mut self.wave_at);
        springs.chain([&mut self.words_height, &mut self.words_seen]).for_each(Spring::finish);
        let ramps = [&mut self.shown, &mut self.wave_alpha, &mut self.tick, &mut self.hot_alpha, &mut self.tip_alpha];
        ramps.into_iter().chain([&mut self.opacity]).for_each(Ramp::finish);
        self.wave.finish();
        self.forget_the_gone();
    }

    fn forget_the_gone(&mut self) {
        if !self.shown.is_moving() {
            self.leaving = None;
        }
        if !self.tip_alpha.is_moving() && self.tip_alpha.value() == 0.0 {
            self.tip = None;
        }
    }

    pub fn is_moving(&self) -> bool {
        let springs = self.size.iter().chain(&self.slide).chain(&self.wave_at);
        let ramps = [self.shown, self.wave_alpha, self.tick, self.hot_alpha, self.tip_alpha, self.opacity];
        springs.chain([&self.words_height, &self.words_seen]).any(Spring::is_moving)
            || ramps.iter().any(Ramp::is_moving)
            || self.wave.is_moving()
    }

    fn px(&self, dp: f32) -> i32 {
        (dp * self.screen.scale).round() as i32
    }

    /// Where the view will be when everything has come to rest.
    fn resting_frame(&self) -> Rect {
        self.screen.frame(self.spot, self.px(self.view.width), self.px(self.view.height))
    }

    /// The wave keeps its place on the screen while the pill around it changes.
    fn aim_wave(&mut self, at_once: bool) {
        let Some((x, y)) = self.view.wave else { return };
        let frame = self.resting_frame();
        let across = (frame.left - self.spot.x) as f32 / self.screen.scale + x;
        let up = if self.spot.grow == Grow::Up { self.view.height - y } else { y };
        for (spring, to) in self.wave_at.iter_mut().zip([across, up]) {
            spring.to(to);
            if at_once {
                spring.finish();
            }
        }
    }

    /// The button or empty place under a pixel of the screen; None = outside the pill.
    pub fn hit(&self, x: i32, y: i32) -> Option<Option<PillButton>> {
        let frame = self.resting_frame();
        let scale = self.screen.scale;
        let (x, y) = ((x - frame.left) as f32 / scale, (y - frame.top) as f32 / scale);
        // The resting pill is small, so it can be hit a little beside it.
        let slack = if self.view.face == Face::Rest { 6.0 } else { 0.0 };
        let near = Area::new(-slack, -slack, self.view.width + 2.0 * slack, self.view.height + 2.0 * slack);
        near.holds(x, y).then(|| self.view.button_at(x, y))
    }

    // --- drawing

    /// Returns where the picture belongs on the screen. It is larger than the pill: shadow and tooltip are in it.
    pub fn draw(&self, canvas: &mut Canvas, look: &Look) -> Result<Rect> {
        let (scale, palette) = (self.screen.scale, look.palette);
        let slide = [self.slide[0].value.round() as i32, self.slide[1].value.round() as i32];
        let moved = |r: Rect| Rect {
            left: r.left + slide[0],
            top: r.top + slide[1],
            right: r.right + slide[0],
            bottom: r.bottom + slide[1],
        };
        let (width, height) = (self.px(self.size[0].value).max(2), self.px(self.size[1].value).max(2));
        let pill = moved(self.screen.frame(self.spot, width, height));
        let full = moved(self.resting_frame());

        // The shadow is wider when the pill is open.
        let open = ((self.size[1].value - 10.0) / 26.0).clamp(0.0, 1.0);
        let reach = 5.0 + 9.0 * open;
        let edge = if palette.contrast { 1 } else { self.px(reach + 3.0) };
        let mut window =
            Rect { left: pill.left - edge, top: pill.top - edge, right: pill.right + edge, bottom: pill.bottom + edge };
        let tip = self.tip_frame(pill, full);
        if let Some(tip) = tip {
            let edge = self.px(8.0);
            window.left = window.left.min(tip.left - edge);
            window.top = window.top.min(tip.top - edge);
            window.right = window.right.max(tip.right + edge);
            window.bottom = window.bottom.max(tip.bottom + edge);
        }

        canvas.begin(window.width(), window.height(), scale)?;
        let drawn = self.draw_pill(canvas, look, window, pill, full, tip);
        canvas.end()?;
        drawn?;

        let shape = |r: Rect, radius: f32| Shape {
            left: (r.left - window.left) as f32,
            top: (r.top - window.top) as f32,
            width: r.width() as f32,
            height: r.height() as f32,
            radius: radius * scale,
        };
        let mut pixels = canvas.pixels();
        let wide = Shadow { reach: reach * scale, drop: (1.0 + 2.0 * open) * scale, strength: palette.shadow };
        cast(&mut pixels, shape(pill, self.size[2].value), wide);
        if let Some(tip) = tip {
            let strength = palette.shadow * self.tip_alpha.value();
            cast(&mut pixels, shape(tip, 6.0), Shadow { reach: 6.0 * scale, drop: scale, strength });
        }
        Ok(window)
    }

    fn draw_pill(
        &self,
        canvas: &mut Canvas,
        look: &Look,
        window: Rect,
        pill: Rect,
        full: Rect,
        tip: Option<Rect>,
    ) -> Result<()> {
        let (scale, palette) = (self.screen.scale, look.palette);
        let hairline = (if palette.contrast { 2.0 } else { 1.0 }) * scale.round().max(1.0) / scale;
        let body = Area::new(0.0, 0.0, pill.width() as f32 / scale, pill.height() as f32 / scale);
        let radius = self.size[2].value.min(body.h / 2.0).min(body.w / 2.0);
        canvas.set_origin(pill.left - window.left, pill.top - window.top);
        canvas.fill(body, radius, palette.surface);

        // At rest nothing reaches the corners.
        let changes_size = self.leaving.is_some() || self.size.iter().any(Spring::is_moving);
        if changes_size {
            canvas.clip_round(body, radius)?;
        }
        let shown = self.shown.value();
        if let Some(leaving) = &self.leaving {
            let frame = self.screen.frame(self.spot, self.px(leaving.width), self.px(leaving.height));
            canvas.set_origin(frame.left - window.left, frame.top - window.top);
            // Gone before the new one is there, so that two texts are never read on top of each other.
            canvas.set_alpha(1.0 - 2.5 * shown);
            self.draw_view(canvas, leaving, look, 1.0);
            self.draw_words(canvas, leaving, palette)?;
        }
        canvas.set_origin(full.left - window.left, full.top - window.top);
        canvas.set_alpha(shown);
        self.draw_view(canvas, &self.view, look, self.tick.value());
        self.draw_words(canvas, &self.view, palette)?;

        canvas.set_origin(0, 0);
        self.draw_wave(canvas, palette, window, full);
        if changes_size {
            canvas.unclip_round();
        }

        canvas.set_alpha(1.0);
        canvas.set_origin(pill.left - window.left, pill.top - window.top);
        canvas.outline(body, radius, hairline, palette.line);

        if let (Some(frame), Some(tip)) = (tip, &self.tip) {
            canvas.set_origin(frame.left - window.left, frame.top - window.top);
            canvas.set_alpha(self.tip_alpha.value());
            let area = Area::new(0.0, 0.0, frame.width() as f32 / scale, frame.height() as f32 / scale);
            canvas.fill(area, 6.0, palette.surface);
            canvas.outline(area, 6.0, hairline, palette.line);
            canvas.draw_text(&tip.text, 9.0, (area.h - tip.text.height) / 2.0, palette.ink);
        }
        Ok(())
    }

    fn draw_view(&self, canvas: &mut Canvas, view: &View, look: &Look, tick: f32) {
        let palette = look.palette;
        for button in &view.buttons {
            self.draw_button(canvas, button, palette);
        }
        for paint in &view.paint {
            match paint {
                Paint::Fill(area, radius, color) => canvas.fill(*area, *radius, *color),
                Paint::Outline(area, radius, color) => canvas.outline(*area, *radius, 1.0, *color),
                Paint::Text(text, x, y, color) => canvas.draw_text(text, *x, *y, *color),
                Paint::Icon(icon, at, size, color) => {
                    canvas.icon(*icon, *at, *size, look.lang.is_rtl(), ICON_STROKE, *color);
                }
                Paint::Tick((x, y), color) => draw_tick(canvas, (*x, *y), tick, *color),
            }
        }
    }

    fn draw_button(&self, canvas: &Canvas, button: &Button, palette: Palette) {
        let radius = button.area.h / 2.0;
        if let Some(fill) = button.fill {
            canvas.fill(button.area, radius, fill);
        }
        if palette.contrast {
            canvas.outline(button.area, radius, 1.0, palette.line);
        }
        if self.hot == Some(button.id) {
            let over = if self.pressed { palette.press } else { palette.hover };
            canvas.fill(button.area, radius, over.faded(self.hot_alpha.value()));
        }
    }

    /// The last lines of what was said. Older lines slide up and out; the line before the last one is quieter.
    fn draw_words(&self, canvas: &Canvas, view: &View, palette: Palette) -> Result<()> {
        let Some(LiveWords { text, x, top, lines }) = &view.words else { return Ok(()) };
        let seen = self.words_seen.value;
        let bottom = if self.spot.grow == Grow::Up { top + *lines as f32 * LINE } else { top + seen };
        let first = bottom - seen;
        let at = bottom - self.words_height.value;
        canvas.clip(Area::new(0.0, first, view.width, seen));
        // Lines above the window: the upper edge fades instead of cutting letters.
        let hidden = ((first - at) / LINE).clamp(0.0, 1.0);
        let result = if hidden > 0.0 {
            let old = palette.ink_2.mix(palette.ink, 1.0 - hidden);
            let stops =
                [(first - 1.0, old.faded(1.0 - hidden)), (first + 7.0, old), (bottom - LINE * 0.9, palette.ink)];
            canvas.draw_text_shaded(text, *x, at, stops)
        } else {
            canvas.draw_text(text, *x, at, palette.ink);
            Ok(())
        };
        canvas.unclip();
        result
    }

    fn draw_wave(&self, canvas: &mut Canvas, palette: Palette, window: Rect, full: Rect) {
        let alpha = self.wave_alpha.value();
        if alpha == 0.0 {
            return;
        }
        let scale = self.screen.scale;
        canvas.set_alpha(alpha);
        let slid = self.slide[0].value.round() as i32;
        let x = (self.spot.x + slid - window.left) as f32 + self.wave_at[0].value * scale;
        let y = match self.spot.grow {
            Grow::Up => (full.bottom - window.top) as f32 - self.wave_at[1].value * scale,
            Grow::Down => (full.top - window.top) as f32 + self.wave_at[1].value * scale,
        };
        let quiet = if self.view.lit { palette.accent } else { palette.ink_3 };
        let color = quiet.mix(palette.accent, self.wave.voiced());
        // Whole pixels across, so that all bars are equally sharp.
        let wide = (WAVE_BAR * scale).round().max(1.0);
        for bar in self.wave.bars() {
            let tall = wide + bar.height * (WAVE_HEIGHT * scale - wide);
            let left = (x + bar.x * scale - wide / 2.0).round();
            let area = Area::new(left / scale, (y - tall / 2.0) / scale, wide / scale, tall / scale);
            canvas.fill(area, wide / 2.0 / scale, color.faded(bar.alpha));
        }
    }

    fn tip_frame(&self, pill: Rect, full: Rect) -> Option<Rect> {
        let tip = self.tip.as_ref()?;
        let (width, height) = (self.px(tip.text.width + 18.0), self.px(TIP_HEIGHT));
        let middle = full.left + self.px(tip.over.x + tip.over.w / 2.0);
        let (from, to) = (self.screen.work.left + self.px(4.0), self.screen.work.right - self.px(4.0) - width);
        let left = (middle - width / 2).min(to).max(from);
        let above = pill.top - self.px(TIP_GAP) - height;
        let fits_above = above >= self.screen.work.top;
        let top = if self.spot.grow == Grow::Up && fits_above { above } else { pill.bottom + self.px(TIP_GAP) };
        Some(Rect { left, top, right: left + width, bottom: top + height })
    }
}

/// Two strokes, drawn one after the other.
fn draw_tick(canvas: &Canvas, (x, y): (f32, f32), progress: f32, color: super::theme::Color) {
    let corners = [(x - 5.2, y + 0.4), (x - 1.6, y + 4.0), (x + 5.6, y - 4.0)];
    let mut left = progress;
    for (from, to, share) in [(corners[0], corners[1], 0.35), (corners[1], corners[2], 0.65)] {
        let part = (left / share).clamp(0.0, 1.0);
        if part > 0.0 {
            let end = (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part);
            canvas.line(from, end, 1.9, color);
        }
        left -= share;
    }
}
