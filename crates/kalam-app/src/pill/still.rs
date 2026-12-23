//! One state of the pill as a picture, without a window. For the gallery test, which shows every state in every look.
use super::canvas::Canvas;
use super::place::{Grow, Rect, Screen};
use super::scene::Scene;
use super::strings::{key_label, Lang};
use super::theme::{DARK, LIGHT};
use super::view::{self, Facts, Look};
use super::words::Words;
use kalam_core::orchestrator::{PillButton, PillModel};
use windows::core::Result;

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

    pub fn take(&mut self, pose: &Pose, lang: &str, dark: bool, scale: f32) -> Result<Picture> {
        let palette = if dark { DARK } else { LIGHT };
        let look = Look { palette, lang: Lang::from_setting(lang), key: key_label("f8") };
        let mut words = Words::default();
        words.update(&pose.model.preview);
        let grow = if pose.from_top { Grow::Down } else { Grow::Up };
        let facts =
            Facts { model: &pose.model, open: pose.open, secs: pose.secs, slow: pose.slow, words: &words, grow };
        let view = view::build(&mut self.canvas, &look, &facts)?;
        let area = Rect { left: 0, top: 0, right: 8000, bottom: 4000 };
        let screen = Screen { key: String::new(), bounds: area, work: area, scale };
        let spot = if pose.from_top { screen.spot_around(4000, 200) } else { screen.home() };
        let resting = PillModel::default();
        let nothing = Words::default();
        let facts = Facts { model: &resting, open: false, secs: 0, slow: false, words: &nothing, grow };
        let rest = view::build(&mut self.canvas, &look, &facts)?;
        let mut scene = Scene::new(rest, screen, spot);
        scene.set_view(view);
        scene.point_at(pose.hot, false);
        scene.show_tip(&mut self.canvas, &look)?;
        scene.finish();
        for level in &pose.levels {
            scene.wave.hear(*level, *level > 0.1);
            scene.step(1.0 / 60.0);
        }
        let window = scene.draw(&mut self.canvas, &look)?;
        let (width, height) = (window.width() as usize, window.height() as usize);
        let rows = self.canvas.pixels();
        let pixels = rows.data.chunks_exact(rows.width).take(height).flat_map(|row| &row[..width]).copied().collect();
        Ok(Picture { width, height, pixels })
    }
}
