//! Line icons on a 20 x 20 grid, the same drawings as in the main window. Written as SVG paths and turned into Direct2D
//! geometry when first used.
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1GeometrySink, ID2D1PathGeometry, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows_numerics::Vector2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Mic,
    Stop,
    Close,
    Lock,
    /// The next one of several.
    Next,
    Open,
    Arrow,
    Info,
    Warn,
    Held,
}

pub const COUNT: usize = 10;

impl Icon {
    fn path(self) -> &'static str {
        match self {
            Icon::Mic => {
                "M10 3a2.4 2.4 0 0 1 2.4 2.4v4.2a2.4 2.4 0 0 1-4.8 0V5.4A2.4 2.4 0 0 1 10 3z\
                 M4.9 9.6a5.1 5.1 0 0 0 10.2 0 M10 14.7V17"
            }
            Icon::Stop => {
                "M6.4 5h7.2A1.4 1.4 0 0 1 15 6.4v7.2a1.4 1.4 0 0 1-1.4 1.4H6.4A1.4 1.4 0 0 1 5 13.6V6.4\
                 A1.4 1.4 0 0 1 6.4 5z"
            }
            Icon::Close => "M5.2 5.2l9.6 9.6 M14.8 5.2l-9.6 9.6",
            Icon::Lock => {
                "M5.6 9h8.8a1.2 1.2 0 0 1 1.2 1.2v5.2a1.2 1.2 0 0 1-1.2 1.2H5.6a1.2 1.2 0 0 1-1.2-1.2\
                 v-5.2a1.2 1.2 0 0 1 1.2-1.2z M7 9V6.6a3 3 0 0 1 6 0V9"
            }
            Icon::Next => "M6.5 8L10 4.5l3.5 3.5 M6.5 12l3.5 3.5l3.5-3.5",
            Icon::Open => {
                "M8.2 4.5H5a1 1 0 0 0-1 1V15a1 1 0 0 0 1 1h9.5a1 1 0 0 0 1-1v-3.2 M11.5 3.5h5v5 M16.3 3.7L9.8 10.2"
            }
            Icon::Arrow => "M4 10h11.5 M11 5.5l4.5 4.5l-4.5 4.5",
            Icon::Info => "M10 17a7 7 0 1 0 0-14a7 7 0 0 0 0 14z M10 9.2v4.2 M10 6.6v.2",
            Icon::Warn => "M10 3.6l7 12.3H3z M10 8.2v3.6 M10 13.7v.2",
            Icon::Held => "M10 4v12 M8 4h4 M8 16h4 M4.5 7.5H3.5v5h1 M15.5 7.5h1v5h-1",
        }
    }

    /// Drawn as a solid shape instead of lines.
    pub fn is_solid(self) -> bool {
        self == Icon::Stop
    }

    /// Points along the reading direction, so it is mirrored in Arabic.
    pub fn follows_text(self) -> bool {
        matches!(self, Icon::Arrow | Icon::Open)
    }

    pub fn geometry(self, factory: &ID2D1Factory) -> Result<ID2D1PathGeometry> {
        // SAFETY: plain COM calls; the sink is closed before the geometry is used.
        unsafe {
            let geometry = factory.CreatePathGeometry()?;
            let sink = geometry.Open()?;
            draw(self.path(), &sink);
            sink.Close()?;
            Ok(geometry)
        }
    }
}

/// Feeds an SVG path (commands M L H V C A Z and their relative forms) to Direct2D.
fn draw(path: &str, sink: &ID2D1GeometrySink) {
    let mut pen = Pen { sink, at: (0.0, 0.0), start: (0.0, 0.0), is_open: false };
    let mut rest = path;
    let mut command = 'M';
    loop {
        rest = rest.trim_start_matches([' ', ',']);
        let Some(first) = rest.chars().next() else { break };
        if first.is_ascii_alphabetic() {
            command = first;
            rest = &rest[1..];
        }
        let Some(after) = pen.segment(command, rest) else { break };
        rest = after;
        // More numbers after a move are lines.
        command = match command {
            'M' => 'L',
            'm' => 'l',
            other => other,
        };
    }
    pen.end(false);
}

struct Pen<'a> {
    sink: &'a ID2D1GeometrySink,
    at: (f32, f32),
    start: (f32, f32),
    is_open: bool,
}

impl Pen<'_> {
    /// Draws one segment and returns what follows it. None = the path is broken.
    fn segment<'p>(&mut self, command: char, rest: &'p str) -> Option<&'p str> {
        let relative = command.is_ascii_lowercase();
        let base = if relative { self.at } else { (0.0, 0.0) };
        let command = command.to_ascii_uppercase();
        if command == 'Z' {
            self.end(true);
            self.at = self.start;
            return Some(rest);
        }
        let count = match command {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'C' => 6,
            'A' => 7,
            _ => return None,
        };
        let mut numbers = [0.0f32; 7];
        let mut rest = rest;
        for number in &mut numbers[..count] {
            (*number, rest) = next_number(rest)?;
        }
        let n = numbers;
        let to = match command {
            'H' => (base.0 + n[0], self.at.1),
            'V' => (self.at.0, base.1 + n[0]),
            _ => (base.0 + n[count - 2], base.1 + n[count - 1]),
        };
        if command == 'M' {
            self.end(false);
            self.start = to;
        } else {
            self.begin();
        }
        let point = |p: (f32, f32)| Vector2 { X: p.0, Y: p.1 };
        // SAFETY: a figure is open for every command but M, which draws nothing.
        unsafe {
            match command {
                'M' => {}
                'C' => self.sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: point((base.0 + n[0], base.1 + n[1])),
                    point2: point((base.0 + n[2], base.1 + n[3])),
                    point3: point(to),
                }),
                'A' => self.sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: point(to),
                    size: D2D_SIZE_F { width: n[0], height: n[1] },
                    rotationAngle: n[2],
                    sweepDirection: if n[4] != 0.0 {
                        D2D1_SWEEP_DIRECTION_CLOCKWISE
                    } else {
                        D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                    },
                    arcSize: if n[3] != 0.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                }),
                _ => self.sink.AddLine(point(to)),
            }
        }
        self.at = to;
        Some(rest)
    }

    fn begin(&mut self) {
        if !self.is_open {
            // SAFETY: no figure is open.
            unsafe { self.sink.BeginFigure(Vector2 { X: self.at.0, Y: self.at.1 }, D2D1_FIGURE_BEGIN_FILLED) };
            self.is_open = true;
        }
    }

    fn end(&mut self, closed: bool) {
        if self.is_open {
            // SAFETY: a figure is open.
            unsafe { self.sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN }) };
            self.is_open = false;
        }
    }
}

fn next_number(text: &str) -> Option<(f32, &str)> {
    let text = text.trim_start_matches([' ', ',']);
    let mut seen_dot = false;
    let end = text
        .char_indices()
        .find(|&(i, c)| {
            let first_dot = c == '.' && !seen_dot;
            seen_dot |= c == '.';
            !(c.is_ascii_digit() || first_dot || (c == '-' && i == 0))
        })
        .map_or(text.len(), |(i, _)| i);
    Some((text[..end].parse().ok()?, &text[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct2D::{D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED};

    const ALL: [Icon; COUNT] = [
        Icon::Mic,
        Icon::Stop,
        Icon::Close,
        Icon::Lock,
        Icon::Next,
        Icon::Open,
        Icon::Arrow,
        Icon::Info,
        Icon::Warn,
        Icon::Held,
    ];

    #[test]
    fn numbers_may_touch_each_other() {
        assert_eq!(next_number(" 1-4.8 0"), Some((1.0, "-4.8 0")));
        assert_eq!(next_number("-4.8.5"), Some((-4.8, ".5")));
        assert_eq!(next_number("z"), None);
    }

    #[test]
    fn every_icon_is_a_shape_inside_its_grid() {
        // SAFETY: plain COM calls.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            for icon in ALL {
                let bounds = icon.geometry(&factory).unwrap().GetBounds(None).unwrap();
                assert!(bounds.left >= 2.5 && bounds.top >= 2.5, "{icon:?} {bounds:?}");
                assert!(bounds.right <= 17.5 && bounds.bottom <= 17.5, "{icon:?} {bounds:?}");
                assert!(bounds.right - bounds.left > 5.0 && bounds.bottom - bounds.top > 5.0, "{icon:?} {bounds:?}");
            }
        }
    }
}
