//! One state of the pill as a picture, without a window. For the gallery test, which shows every state in every look.
use super::canvas::Canvas;
use super::place::{Grow, Rect, Screen};
use super::scene::Scene;
use super::strings::{key_label, Lang};
use super::theme::{DARK, LIGHT};
use super::view::{self, Facts, Look, View};
use super::words::Words;
use kalam_core::orchestrator::{PillButton, PillModel};
use windows::core::Result;

const FPS: f32 = 60.0;
const QUIET: f32 = 0.1;

#[derive(Default)]
pub struct Pose {
    pub model: PillModel,
    /// The mouse is over the resting pill.
    pub open: bool,
    pub secs: u32,
    pub slow: bool,
    /// What the microphone heard, one value per 1/60 s.
    pub levels: Vec<f32>,
    /// The mouse rests on this button.
    pub hot: Option<PillButton>,
    /// Hanging from the top of the screen.
    pub from_top: bool,
}

/// Premultiplied `0xAARRGGBB`, rows from the top.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

pub struct Studio {
    canvas: Canvas,
}

impl Studio {
    pub fn open() -> Result<Studio> {
        Ok(Studio { canvas: Canvas::new()? })
    }

    /// The state at rest, after everything has moved to its place.
    pub fn take(&mut self, pose: &Pose, lang: &str, dark: bool, scale: f32) -> Result<Picture> {
        let look = new_look(lang, dark);
        let mut scene = self.set_up(&Pose::default(), &look, pose.from_top, scale)?;
        self.go_to(&mut scene, pose, &look)?;
        scene.point_at(pose.hot, false);
        scene.show_tip(&mut self.canvas, &look)?;
        scene.finish();
        self.speak(&mut scene, pose);
        self.develop(&scene, &look)
    }

    /// On the way from one state to another, `after` seconds.
    pub fn between(
        &mut self,
        from: &Pose,
        to: &Pose,
        after: f32,
        lang: &str,
        dark: bool,
        scale: f32,
    ) -> Result<Picture> {
        let look = new_look(lang, dark);
        let mut scene = self.set_up(from, &look, to.from_top, scale)?;
        self.speak(&mut scene, from);
        self.go_to(&mut scene, to, &look)?;
        for level in to.levels.iter().chain(&[0.0; 120]).take((after * FPS) as usize) {
            scene.wave.hear(*level, *level > QUIET);
            scene.step(1.0 / FPS);
        }
        self.develop(&scene, &look)
    }

    fn set_up(&mut self, pose: &Pose, look: &Look, from_top: bool, scale: f32) -> Result<Scene> {
        let area = Rect { left: 0, top: 0, right: 8000, bottom: 4000 };
        let screen = Screen { key: String::new(), bounds: area, work: area, scale };
        let spot = if from_top { screen.spot_around(4000, 200) } else { screen.home() };
        let rest = self.view(&Pose::default(), look, spot.grow)?;
        let mut scene = Scene::new(rest, screen, spot);
        self.go_to(&mut scene, pose, look)?;
        scene.opacity.to(1.0, 0.1);
        scene.finish();
        Ok(scene)
    }

    fn go_to(&mut self, scene: &mut Scene, pose: &Pose, look: &Look) -> Result<()> {
        let view = self.view(pose, look, scene.spot.grow)?;
        scene.set_view(view);
        Ok(())
    }

    fn view(&mut self, pose: &Pose, look: &Look, grow: Grow) -> Result<View> {
        let mut words = Words::default();
        words.update(&pose.model.preview);
        let facts =
            Facts { model: &pose.model, open: pose.open, secs: pose.secs, slow: pose.slow, words: &words, grow };
        view::build(&mut self.canvas, look, &facts)
    }

    fn speak(&self, scene: &mut Scene, pose: &Pose) {
        for level in &pose.levels {
            scene.wave.hear(*level, *level > QUIET);
            scene.step(1.0 / FPS);
        }
    }

    fn develop(&mut self, scene: &Scene, look: &Look) -> Result<Picture> {
        let window = scene.draw(&mut self.canvas, look)?;
        let (width, height) = (window.width() as usize, window.height() as usize);
        let rows = self.canvas.pixels();
        let pixels = rows.data.chunks_exact(rows.width).take(height).flat_map(|row| &row[..width]).copied().collect();
        Ok(Picture { width, height, pixels })
    }
}

fn new_look(lang: &str, dark: bool) -> Look {
    let palette = if dark { DARK } else { LIGHT };
    Look { palette, lang: Lang::from_setting(lang), key: key_label("f8") }
}
