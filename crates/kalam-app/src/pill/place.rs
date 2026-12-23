//! Where the pill stands. Pure geometry in physical screen pixels; sizes given in dp are multiplied by the screen's scale.

/// Space between the pill and the taskbar.
const GAP: f32 = 10.0;
/// The pill never touches the edge of the screen.
const EDGE: f32 = 6.0;
/// Room an open pill with live words may need, so that the decision to make way for the caret is taken once.
const RESERVED: [f32; 2] = [420.0, 128.0];
/// Space between the pill and the line the user writes in.
const CARET_GAP: f32 = 22.0;
/// Dropped this close to its first place, the pill goes back to it.
const MAGNET: f32 = 14.0;
/// Height of the resting pill; the place is remembered as its middle.
pub const REST_HEIGHT: f32 = 10.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn contains(&self, inner: &Rect) -> bool {
        self.left <= inner.left && self.top <= inner.top && self.right >= inner.right && self.bottom >= inner.bottom
    }

    pub fn holds(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    fn touches(&self, other: &Rect) -> bool {
        self.left < other.right && other.left < self.right && self.top < other.bottom && other.top < self.bottom
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// Stays the same when the monitor is unplugged and comes back.
    pub key: String,
    pub bounds: Rect,
    /// Without the taskbar.
    pub work: Rect,
    /// Pixels per dp.
    pub scale: f32,
}

/// The side that moves when the pill changes its height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grow {
    Up,
    Down,
}

/// The pill hangs on this point: the middle of its lower edge when it grows up, of its upper edge when it grows down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
    pub grow: Grow,
}

impl Screen {
    fn px(&self, dp: f32) -> i32 {
        (dp * self.scale).round() as i32
    }

    /// Bottom centre, just above the taskbar.
    pub fn home(&self) -> Spot {
        let x = self.work.left + self.work.width() / 2;
        Spot { x, y: self.work.bottom - self.px(GAP), grow: Grow::Up }
    }

    /// The place the user chose, as parts of the work area.
    pub fn spot_at(&self, place: [f32; 2]) -> Spot {
        let part = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 };
        let x = self.work.left + (part(place[0]) * self.work.width() as f32).round() as i32;
        let y = self.work.top + (part(place[1]) * self.work.height() as f32).round() as i32;
        self.spot_around(x, y)
    }

    /// The spot for a resting pill whose middle is at this pixel, moved inside the screen. It opens towards the larger half.
    pub fn spot_around(&self, x: i32, y: i32) -> Spot {
        let upper_half = y < self.work.top + self.work.height() / 2;
        self.spot_growing(x, y, if upper_half { Grow::Down } else { Grow::Up })
    }

    pub fn spot_growing(&self, x: i32, y: i32, grow: Grow) -> Spot {
        let half = self.px(REST_HEIGHT / 2.0);
        let (edge, side) = (self.px(EDGE) + half, self.px(EDGE) + self.px(22.0));
        let x = clamp(x, self.work.left + side, self.work.right - side);
        let y = clamp(y, self.work.top + edge, self.work.bottom - edge);
        Spot { x, y: if grow == Grow::Up { y + half } else { y - half }, grow }
    }

    /// Middle of the resting pill at this spot.
    pub fn middle(&self, spot: Spot) -> [i32; 2] {
        let half = self.px(REST_HEIGHT / 2.0);
        [spot.x, if spot.grow == Grow::Up { spot.y - half } else { spot.y + half }]
    }

    pub fn place_of(&self, spot: Spot) -> [f32; 2] {
        let [x, y] = self.middle(spot);
        let part = |v: i32, from: i32, size: i32| (v - from) as f32 / size.max(1) as f32;
        [part(x, self.work.left, self.work.width()), part(y, self.work.top, self.work.height())]
    }

    pub fn is_near_home(&self, spot: Spot) -> bool {
        let (home, near) = (self.home(), self.px(MAGNET));
        spot.grow == home.grow && (spot.x - home.x).abs() <= near && (spot.y - home.y).abs() <= near
    }

    /// The rectangle of a pill of this size (in pixels) at `spot`, kept inside the screen.
    pub fn frame(&self, spot: Spot, width: i32, height: i32) -> Rect {
        let edge = self.px(EDGE);
        let left = clamp(spot.x - width / 2, self.work.left + edge, self.work.right - edge - width);
        let top = if spot.grow == Grow::Up { spot.y - height } else { spot.y };
        let top = clamp(top, self.work.top + edge, self.work.bottom - edge - height);
        Rect { left, top, right: left + width, bottom: top + height }
    }

    /// Makes way for the line the user writes in: above it, or below it when there is no room above.
    pub fn away_from(&self, spot: Spot, caret: Option<[i32; 4]>) -> Spot {
        let Some([left, top, right, bottom]) = caret else { return spot };
        let caret = Rect { left, top, right: right.max(left + 1), bottom };
        // Some programs report nonsense, or a rectangle around the whole document.
        if bottom <= top || caret.height() > self.work.height() / 3 || !self.bounds.touches(&caret) {
            return spot;
        }
        let (gap, tall) = (self.px(CARET_GAP), self.px(RESERVED[1]));
        let open = self.frame(spot, self.px(RESERVED[0]), tall);
        let near =
            Rect { left: open.left - gap, top: open.top - gap, right: open.right + gap, bottom: open.bottom + gap };
        if !near.touches(&caret) {
            return spot;
        }
        if top - gap - tall >= self.work.top {
            Spot { y: top - gap, grow: Grow::Up, ..spot }
        } else if bottom + gap + tall <= self.work.bottom {
            Spot { y: bottom + gap, grow: Grow::Down, ..spot }
        } else {
            spot
        }
    }
}

/// Like `Ord::clamp`, but on a screen too small for the pill the left or upper edge wins instead of a panic.
fn clamp(value: i32, low: i32, high: i32) -> i32 {
    value.min(high).max(low)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(scale: f32) -> Screen {
        let bounds = Rect { left: 1920, top: -200, right: 1920 + 2560, bottom: -200 + 1440 };
        Screen { key: "b".into(), bounds, work: Rect { bottom: bounds.bottom - 72, ..bounds }, scale }
    }

    #[test]
    fn home_is_the_bottom_centre_above_the_taskbar() {
        let s = screen(1.5);
        assert_eq!(s.home(), Spot { x: 3200, y: 1168 - 15, grow: Grow::Up });
        let frame = s.frame(s.home(), 66, 15);
        assert_eq!((frame.bottom, frame.left + frame.right), (1153, 6400));
    }

    #[test]
    fn a_dragged_place_survives_a_round_trip_and_other_resolutions() {
        for scale in [1.0, 1.25, 1.5, 3.0] {
            let s = screen(scale);
            for (x, y) in [(1930, -190), (3000, 300), (4470, 1160), (2222, 777)] {
                let spot = s.spot_around(x, y);
                let back = s.spot_at(s.place_of(spot));
                assert!((back.x - spot.x).abs() <= 1 && (back.y - spot.y).abs() <= 1, "{spot:?} {back:?}");
                assert_eq!(back.grow, spot.grow);
            }
        }
        let small = Screen { work: Rect { left: 0, top: 0, right: 1280, bottom: 680 }, ..screen(1.0) };
        let frame = small.frame(small.spot_at([1.0, 1.0]), 420, 130);
        assert!(small.work.contains(&frame), "{frame:?}");
        let odd = small.spot_at([f32::NAN, 9.0]);
        assert!(small.work.contains(&small.frame(odd, 44, 10)));
    }

    #[test]
    fn it_opens_towards_the_middle_of_the_screen() {
        let s = screen(1.0);
        assert_eq!(s.spot_around(3000, -100).grow, Grow::Down);
        assert_eq!(s.spot_around(3000, 1000).grow, Grow::Up);
    }

    #[test]
    fn it_makes_way_for_the_caret() {
        let s = screen(1.0);
        let home = s.home();
        // A chat box at the bottom of the screen.
        let spot = s.away_from(home, Some([3100, 1120, 3101, 1140]));
        assert_eq!(spot, Spot { x: home.x, y: 1120 - 22, grow: Grow::Up });
        // Far away, to the side, or nonsense.
        for caret in [[3100, 200, 3101, 220], [2000, 1120, 2001, 1140], [0, 0, 0, 0], [1920, -200, 4480, 1240]] {
            assert_eq!(s.away_from(home, Some(caret)), home, "{caret:?}");
        }
        assert_eq!(s.away_from(home, None), home);
        // The pill was dragged to the top and the caret is there too: below it.
        let top = s.spot_around(3000, -190);
        assert_eq!(s.away_from(top, Some([3000, -150, 3001, -130])).grow, Grow::Down);
        assert!(s.away_from(top, Some([3000, -150, 3001, -130])).y > -130);
    }

    #[test]
    fn a_screen_smaller_than_the_pill_does_not_panic() {
        let tiny = Rect { left: 0, top: 0, right: 100, bottom: 50 };
        let s = Screen { key: String::new(), bounds: tiny, work: tiny, scale: 3.0 };
        assert_eq!(s.frame(s.home(), 1200, 400).left, 18);
        s.spot_around(-5000, 5000);
    }

    #[test]
    fn close_to_home_is_home() {
        let s = screen(1.0);
        let home = s.home();
        assert!(s.is_near_home(Spot { x: home.x + 9, y: home.y - 9, ..home }));
        assert!(!s.is_near_home(Spot { x: home.x + 30, ..home }));
    }
}
