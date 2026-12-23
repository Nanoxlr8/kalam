//! The soft shadow around the pill, put under the finished picture pixel by pixel: cheaper than any blur, and it keeps the
//! drawing itself free of layers.

/// A picture with premultiplied alpha, one `0xAARRGGBB` per pixel, rows from the top.
pub struct Pixels<'a> {
    pub data: &'a mut [u32],
    pub width: usize,
}

/// A rounded rectangle in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Shadow {
    /// How far it reaches beyond the shape.
    pub reach: f32,
    /// Moved down by this much.
    pub drop: f32,
    pub strength: f32,
}

/// Only opacity changes: black under a premultiplied colour leaves the colour as it is.
pub fn cast(pixels: &mut Pixels, shape: Shape, shadow: Shadow) {
    if shadow.strength <= 0.0 || pixels.width == 0 || shape.width <= 0.0 || shape.height <= 0.0 {
        return;
    }
    let width = pixels.width;
    let (half_w, half_h) = (shape.width / 2.0, shape.height / 2.0);
    let (center_x, center_y) = (shape.left + half_w, shape.top + half_h + shadow.drop);
    let radius = shape.radius.min(half_w).min(half_h);
    let (flat_w, flat_h) = (half_w - radius, half_h - radius);
    let mut row_alpha = vec![0u32; width];
    for (y, row) in pixels.data.chunks_exact_mut(width).enumerate() {
        let dy = ((y as f32 + 0.5 - center_y).abs() - flat_h).max(0.0);
        if dy > radius + shadow.reach {
            continue;
        }
        for (x, alpha) in row_alpha.iter_mut().enumerate() {
            let dx = ((x as f32 + 0.5 - center_x).abs() - flat_w).max(0.0);
            let distance = if dx == 0.0 { dy } else { (dx * dx + dy * dy).sqrt() } - radius;
            *alpha = (fall_off(distance / shadow.reach) * shadow.strength * 255.0 + 0.5) as u32;
        }
        for (pixel, shade) in row.iter_mut().zip(&row_alpha) {
            let own = *pixel >> 24;
            if own < 255 && *shade > 0 {
                let alpha = own + (shade * (255 - own) + 127) / 255;
                *pixel = (*pixel & 0x00FF_FFFF) | alpha << 24;
            }
        }
    }
}

/// 1.0 well inside, 0.0 one reach away, about a third at the edge.
fn fall_off(distance: f32) -> f32 {
    let t = ((1.0 - distance) / 2.0).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    smooth * smooth.sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_fades_out_and_never_darkens_the_pill() {
        let (width, height) = (80, 60);
        let mut data = vec![0u32; width * height];
        data[30 * width + 40] = 0xFFEC_F1EF;
        data[30 * width + 41] = 0x8040_4040;
        let shape = Shape { left: 20.0, top: 20.0, width: 40.0, height: 20.0, radius: 10.0 };
        cast(&mut Pixels { data: &mut data, width }, shape, Shadow { reach: 10.0, drop: 2.0, strength: 0.4 });
        let alpha = |x: usize, y: usize| data[y * width + x] >> 24;
        assert_eq!(data[30 * width + 40], 0xFFEC_F1EF);
        assert_eq!(data[30 * width + 41] & 0xFF_FFFF, 0x40_4040, "colours stay");
        assert!(alpha(41, 30) > 0x80);
        assert!(alpha(40, 45) > alpha(40, 48) && alpha(40, 48) > alpha(40, 51));
        assert_eq!([alpha(0, 0), alpha(40, 5), alpha(40, 55), alpha(79, 30)], [0; 4]);
        assert_eq!(alpha(25, 44), alpha(54, 44), "same on both sides");
    }

    #[test]
    fn odd_sizes_are_harmless() {
        let shadow = Shadow { reach: 4.0, drop: 0.0, strength: 1.0 };
        let shape = Shape { left: -50.0, top: 3.0, width: 1.0, height: 900.0, radius: 60.0 };
        cast(&mut Pixels { data: &mut [0; 12], width: 4 }, shape, shadow);
        cast(&mut Pixels { data: &mut [], width: 0 }, shape, shadow);
    }
}
