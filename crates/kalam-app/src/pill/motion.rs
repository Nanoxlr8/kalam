//! Movement: springs for sizes and places, ramps for fades. Pure maths, stepped by the frame clock.

/// Integration step. Fixed, so that a slow frame changes nothing but the number of steps.
const STEP: f32 = 1.0 / 240.0;

/// Moves like a weight on a spring: quick to start, soft to land.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    target: f32,
    speed: f32,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    /// `period`: seconds of one free swing, so smaller is quicker. `damping`: 1.0 lands without passing the target.
    pub fn new(value: f32, period: f32, damping: f32) -> Self {
        let omega = std::f32::consts::TAU / period;
        Spring { value, target: value, speed: 0.0, stiffness: omega * omega, damping: 2.0 * damping * omega }
    }

    pub fn to(&mut self, target: f32) {
        self.target = target;
    }

    pub fn jump(&mut self, target: f32) {
        self.value = target;
        self.target = target;
        self.speed = 0.0;
    }

    /// Moves the whole journey, start and end, without anything being seen.
    pub fn shift(&mut self, by: f32) {
        self.value += by;
        self.target += by;
    }

    /// Straight to the target.
    pub fn finish(&mut self) {
        self.jump(self.target);
    }

    pub fn is_moving(&self) -> bool {
        self.value != self.target
    }

    pub fn step(&mut self, dt: f32) {
        if !self.is_moving() {
            return;
        }
        let steps = (dt / STEP).round().max(1.0) as u32;
        for _ in 0..steps {
            self.speed += (self.stiffness * (self.target - self.value) - self.damping * self.speed) * STEP;
            self.value += self.speed * STEP;
        }
        if (self.value - self.target).abs() < 0.05 && self.speed.abs() < 2.0 {
            self.jump(self.target);
        }
    }
}

/// Goes from one value to another in a fixed time, eased at both ends.
#[derive(Clone, Copy, Debug)]
pub struct Ramp {
    from: f32,
    target: f32,
    /// 0.0 ..= 1.0 of the way; below zero while it waits to start.
    progress: f32,
    seconds: f32,
}

impl Ramp {
    pub fn at(value: f32) -> Self {
        Ramp { from: value, target: value, progress: 1.0, seconds: 1.0 }
    }

    pub fn to(&mut self, target: f32, seconds: f32) {
        self.aim_after(target, seconds, 0.0);
    }

    /// Starts moving after `delay` seconds.
    pub fn aim_after(&mut self, target: f32, seconds: f32, delay: f32) {
        if self.target != target {
            *self = Ramp { from: self.value(), target, progress: -delay / seconds, seconds };
        }
    }

    pub fn jump(&mut self, target: f32) {
        *self = Ramp::at(target);
    }

    pub fn finish(&mut self) {
        self.jump(self.target);
    }

    pub fn value(&self) -> f32 {
        let t = self.progress.clamp(0.0, 1.0);
        self.from + (self.target - self.from) * t * t * (3.0 - 2.0 * t)
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn is_moving(&self) -> bool {
        self.progress < 1.0
    }

    pub fn step(&mut self, dt: f32) {
        if self.is_moving() {
            self.progress += dt / self.seconds;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_lands_exactly_and_stops() {
        for fps in [20.0, 60.0, 144.0] {
            let mut spring = Spring::new(44.0, 0.3, 0.85);
            spring.to(300.0);
            let mut time = 0.0;
            let mut highest = 0.0f32;
            while spring.is_moving() {
                spring.step(1.0 / fps);
                time += 1.0 / fps;
                highest = highest.max(spring.value);
                assert!(time < 1.0, "still moving after a second at {fps} fps");
            }
            assert_eq!(spring.value, 300.0);
            assert!(highest < 306.0, "swings too far: {highest}");
        }
    }

    #[test]
    fn spring_keeps_its_speed_when_the_target_changes() {
        let mut spring = Spring::new(0.0, 0.3, 1.0);
        spring.to(100.0);
        spring.step(0.05);
        let before = spring.value;
        spring.to(200.0);
        spring.step(STEP);
        assert!(spring.value > before);
    }

    #[test]
    fn ramp_waits_then_moves_then_stops() {
        let mut ramp = Ramp::at(0.0);
        ramp.aim_after(1.0, 0.1, 0.05);
        ramp.step(0.04);
        assert_eq!(ramp.value(), 0.0);
        ramp.step(0.06);
        assert!((ramp.value() - 0.5).abs() < 0.01);
        ramp.step(0.06);
        assert_eq!((ramp.value(), ramp.is_moving()), (1.0, false));
        ramp.to(1.0, 0.1);
        assert!(!ramp.is_moving(), "going where it already is must not start the clock");
    }
}
