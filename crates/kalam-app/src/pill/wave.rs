//! The waveform. The newest sound is in the middle and travels outwards to both ends, so the bars answer the voice at once
//! and read the same in Arabic and in English. At rest the bars are a row of dots.
use super::motion::{Ramp, Spring};

/// Bars on each side of the middle one.
pub const SIDE: usize = 12;
/// Distance between two bars in dp.
pub const PITCH: f32 = 4.5;
pub const BAR: f32 = 2.5;

/// The voice is remembered at this rate, whatever the frame rate is.
const SAMPLES_PER_SECOND: f32 = 60.0;
/// How long the sound takes from one bar to the next.
const SECONDS_PER_BAR: f32 = 0.032;
const MEMORY: usize = 32;
/// Natural looking differences between neighbours. Same on both sides.
const GRAIN: [f32; SIDE + 1] = [1.0, 0.82, 0.95, 0.7, 0.9, 0.76, 0.98, 0.68, 0.86, 0.74, 0.92, 0.7, 0.8];
/// The wave while the text is being written: a calm row the light passes over.
const CALM: [f32; SIDE + 1] = [0.42, 0.3, 0.38, 0.22, 0.32, 0.2, 0.28, 0.14, 0.22, 0.1, 0.16, 0.06, 0.08];
/// Seconds for the light to pass from one end to the other, with a short rest.
const SWEEP: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    /// Distance of its centre from the centre of the wave, in dp.
    pub x: f32,
    /// 0.0 = a dot, 1.0 = as tall as the wave can be.
    pub height: f32,
    pub alpha: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// Dots.
    Rest,
    /// Follows the voice.
    Live,
    /// The light passes over a calm wave.
    Shimmer,
}

pub struct Wave {
    motion: Motion,
    /// Smoothed level, newest first.
    heard: [f32; MEMORY],
    level: f32,
    now: f32,
    /// Part of a sample that has passed since the newest one was stored.
    part: f32,
    /// Bars shown on each side; the ends fade in and out as it changes.
    extent: Spring,
    /// 0.0 = the voice, 1.0 = the calm wave.
    calm: Ramp,
    voiced: Ramp,
    clock: f32,
}

impl Wave {
    pub fn new(side: f32) -> Self {
        Wave {
            motion: Motion::Rest,
            heard: [0.0; MEMORY],
            level: 0.0,
            now: 0.0,
            part: 0.0,
            extent: Spring::new(side, 0.34, 0.95),
            calm: Ramp::at(0.0),
            voiced: Ramp::at(0.0),
            clock: 0.0,
        }
    }

    pub fn hear(&mut self, level: f32, voiced: bool) {
        self.level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
        self.voiced.to(f32::from(u8::from(voiced)), if voiced { 0.12 } else { 0.5 });
    }

    pub fn set(&mut self, motion: Motion, side: f32, still: bool) {
        if motion != self.motion {
            if motion == Motion::Live {
                self.heard = [0.0; MEMORY];
            }
            self.motion = motion;
            self.level = 0.0;
            self.clock = 0.0;
            let calm = f32::from(u8::from(motion == Motion::Shimmer));
            self.calm.to(calm, 0.3);
            if motion != Motion::Live {
                self.voiced.to(calm, 0.3);
            }
        }
        self.extent.to(side);
        if still {
            self.finish();
        }
    }

    /// Straight to the end of every transition.
    pub fn finish(&mut self) {
        self.extent.finish();
        self.calm.finish();
        self.voiced.finish();
        self.now = self.level;
        self.heard = [self.level; MEMORY];
    }

    /// Something still changes without new sound coming in.
    pub fn is_moving(&self) -> bool {
        self.motion != Motion::Rest
            || self.extent.is_moving()
            || self.calm.is_moving()
            || self.voiced.is_moving()
            || self.heard.iter().any(|h| *h > 0.004)
    }

    pub fn step(&mut self, dt: f32) {
        self.extent.step(dt);
        self.calm.step(dt);
        self.voiced.step(dt);
        self.clock += dt;
        self.part += dt * SAMPLES_PER_SECOND;
        let samples = (self.part as usize).min(MEMORY);
        self.part = self.part.fract();
        for _ in 0..samples {
            // Up at once, down like a voice fades.
            let pull = if self.level > self.now { 0.55 } else { 0.16 };
            self.now += (self.level - self.now) * pull;
            self.heard.rotate_right(1);
            self.heard[0] = self.now;
        }
        if self.motion == Motion::Rest && self.now < 0.004 {
            self.now = 0.0;
        }
    }

    /// How sure we are to hear a voice right now, 0.0 ..= 1.0. Gives the bars their colour.
    pub fn voiced(&self) -> f32 {
        self.voiced.value()
    }

    pub fn bars(&self) -> impl Iterator<Item = Bar> + '_ {
        let side = SIDE as i32;
        (-side..=side).filter_map(|place| {
            let step = place.unsigned_abs() as usize;
            let alpha = (self.extent.value + 1.0 - step as f32).clamp(0.0, 1.0);
            (alpha > 0.0).then(|| Bar {
                x: place as f32 * PITCH,
                height: self.height(step),
                alpha: alpha * self.light(place as f32),
            })
        })
    }

    fn height(&self, step: usize) -> f32 {
        let age = step as f32 * SECONDS_PER_BAR * SAMPLES_PER_SECOND + self.part;
        let at = (age as usize).min(MEMORY - 2);
        let heard = self.heard[at] + (self.heard[at + 1] - self.heard[at]) * (age - at as f32).clamp(0.0, 1.0);
        // The ends are lower than the middle, which gives the wave its lens shape.
        let shape = 1.0 - 0.62 * (step as f32 / SIDE as f32).powi(2);
        let live = (heard * shape * GRAIN[step]).clamp(0.0, 1.0);
        let calm = self.calm.value();
        live * (1.0 - calm) + CALM[step] * calm
    }

    fn light(&self, place: f32) -> f32 {
        let calm = self.calm.value();
        if calm == 0.0 || self.motion != Motion::Shimmer {
            return 1.0;
        }
        let reach = SIDE as f32 + 5.0;
        let light = -reach + 2.0 * reach * (self.clock / SWEEP).fract();
        let glow = (-((place - light) / 3.6).powi(2)).exp();
        1.0 - calm * 0.62 * (1.0 - glow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tallest(wave: &Wave) -> f32 {
        wave.bars().map(|b| b.height).fold(0.0, f32::max)
    }

    #[test]
    fn dots_at_rest_need_no_clock() {
        let wave = Wave::new(2.0);
        assert!(!wave.is_moving());
        assert_eq!(wave.bars().count(), 5);
        assert!(wave.bars().all(|b| b.height == 0.0 && b.alpha == 1.0));
    }

    #[test]
    fn the_middle_answers_at_once_and_the_sound_travels_outwards() {
        let mut wave = Wave::new(2.0);
        wave.set(Motion::Live, SIDE as f32, true);
        wave.hear(0.9, true);
        (0..4).for_each(|_| wave.step(1.0 / 60.0));
        let bars: Vec<Bar> = wave.bars().collect();
        assert_eq!(bars.len(), 2 * SIDE + 1);
        assert!(bars[SIDE].height > 0.6, "{}", bars[SIDE].height);
        assert!(bars[0].height < 0.01);
        assert_eq!(bars[0].height, bars[2 * SIDE].height, "same on both sides");
        wave.hear(0.0, false);
        (0..60).for_each(|_| wave.step(1.0 / 60.0));
        assert!(tallest(&wave) < 0.02, "silence flattens it: {}", tallest(&wave));
    }

    #[test]
    fn it_comes_to_rest_after_a_dictation() {
        let mut wave = Wave::new(2.0);
        wave.set(Motion::Live, SIDE as f32, false);
        wave.hear(1.0, true);
        (0..30).for_each(|_| wave.step(1.0 / 60.0));
        wave.set(Motion::Shimmer, SIDE as f32, false);
        (0..60).for_each(|_| wave.step(1.0 / 60.0));
        assert!(wave.is_moving() && tallest(&wave) > 0.3);
        wave.set(Motion::Rest, 2.0, false);
        let mut frames = 0;
        while wave.is_moving() {
            wave.step(1.0 / 60.0);
            frames += 1;
            assert!(frames < 90, "still moving after 1.5 s");
        }
        assert_eq!(wave.bars().count(), 5);
    }

    #[test]
    fn broken_levels_do_no_harm() {
        let mut wave = Wave::new(2.0);
        wave.set(Motion::Live, SIDE as f32, true);
        for level in [f32::NAN, f32::INFINITY, -3.0, 7.0] {
            wave.hear(level, true);
            wave.step(5.0);
            assert!(wave.bars().all(|b| (0.0..=1.0).contains(&b.height) && (0.0..=1.0).contains(&b.alpha)));
        }
    }
}
