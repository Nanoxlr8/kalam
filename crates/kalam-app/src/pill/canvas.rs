//! A 32-bit picture in memory that Direct2D and DirectWrite draw into. Software rendering on purpose: the pill is small, and
//! a graphics device would cost more memory than the rest of the program.
use super::icons::{self, Icon};
use super::shade::Pixels;
use super::theme::Color;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::ptr::{null_mut, NonNull};
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{E_OUTOFMEMORY, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1Geometry, ID2D1PathGeometry, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_METRICS, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWRITE_READING_DIRECTION_RIGHT_TO_LEFT, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_numerics::{Matrix3x2, Vector2};

/// Bitmaps grow in steps of this many pixels, so that a growing pill does not need a new one for every frame.
const STEP: i32 = 64;
const ICON_GRID: f32 = 20.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Area { x, y, w, h }
    }

    pub fn holds(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn rect(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Button text and names.
    Label,
    /// Everything we say.
    Body,
    /// What the user said.
    Words,
    /// Key caps and tooltips.
    Small,
}

const STYLES: usize = 4;

impl Style {
    /// Size of the letters in dp. Arabic letters are drawn smaller than Latin ones at the same size.
    fn size(self, rtl: bool) -> f32 {
        let size = match self {
            Style::Label | Style::Body => 12.5,
            Style::Words => 14.5,
            Style::Small => 11.5,
        };
        size + if rtl { 0.75 } else { 0.0 }
    }

    pub const fn line_height(self) -> f32 {
        match self {
            Style::Label | Style::Body => 19.0,
            Style::Words => 23.0,
            Style::Small => 17.0,
        }
    }

    fn weight(self) -> DWRITE_FONT_WEIGHT {
        match self {
            Style::Label => DWRITE_FONT_WEIGHT_SEMI_BOLD,
            Style::Body | Style::Words | Style::Small => DWRITE_FONT_WEIGHT_NORMAL,
        }
    }
}

/// Text with its line breaks worked out.
#[derive(Clone)]
pub struct Text {
    layout: IDWriteTextLayout,
    pub width: f32,
    pub height: f32,
    /// Where each line begins, in bytes of the text.
    pub line_starts: Vec<usize>,
}

impl Text {
    /// Makes the box as narrow as its widest line, so that Arabic ends where `width` says.
    pub fn shrink(self) -> Result<Text> {
        // SAFETY: plain COM call. No line is wider than this, so the line breaks stay.
        unsafe { self.layout.SetMaxWidth(self.width)? };
        Ok(self)
    }
}

pub enum Fit {
    /// As wide as it is.
    OneLine,
    /// Cut with an ellipsis where it gets too wide.
    Within(f32),
    /// Broken into at most this many lines; the rest becomes an ellipsis.
    Lines(f32, usize),
}

struct Bitmap {
    handle: HBITMAP,
    pixels: NonNull<u32>,
    width: i32,
    height: i32,
}

pub struct Canvas {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    family: PCWSTR,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    icons: [Option<ID2D1PathGeometry>; icons::COUNT],
    formats: [[Option<IDWriteTextFormat>; 2]; STYLES],
    dc: HDC,
    /// What was selected into `dc` before our bitmap.
    old: HGDIOBJ,
    bitmap: Option<Bitmap>,
    width: i32,
    height: i32,
    scale: f32,
    /// Everything drawn is fainter by this factor.
    alpha: f32,
}

impl Canvas {
    pub fn new() -> Result<Canvas> {
        // SAFETY: plain COM and GDI calls; `Drop` gives the device context back.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let (target, brush) = new_target(&factory)?;
            let round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(E_OUTOFMEMORY.into());
            }
            Ok(Canvas {
                family: ui_family(&write),
                factory,
                write,
                target,
                brush,
                round,
                icons: Default::default(),
                formats: Default::default(),
                dc,
                old: HGDIOBJ::default(),
                bitmap: None,
                width: 0,
                height: 0,
                scale: 1.0,
                alpha: 1.0,
            })
        }
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    /// Starts a new, fully transparent picture of this many pixels. `scale` = pixels per dp.
    pub fn begin(&mut self, width: i32, height: i32, scale: f32) -> Result<()> {
        self.make_room(width.max(1), height.max(1))?;
        (self.width, self.height, self.scale, self.alpha) = (width.max(1), height.max(1), scale, 1.0);
        let whole = RECT { left: 0, top: 0, right: self.width, bottom: self.height };
        // SAFETY: the bitmap in `dc` is at least as large as `whole`; `end` finishes the drawing.
        unsafe {
            self.target.BindDC(self.dc, &whole)?;
            self.target.BeginDraw();
            self.target.SetDpi(96.0 * scale, 96.0 * scale);
            self.target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.target.Clear(None);
        }
        self.set_origin(0, 0);
        Ok(())
    }

    pub fn end(&mut self) -> Result<()> {
        // SAFETY: follows `begin`. GDI may still hold back work on the bitmap, which is read directly afterwards.
        let drawn = unsafe {
            let drawn = self.target.EndDraw(None, None);
            let _ = GdiFlush();
            drawn
        };
        if drawn.is_err() {
            // Windows took the target away. The next frame gets a new one.
            (self.target, self.brush) = new_target(&self.factory)?;
        }
        drawn
    }

    /// The finished rows. May be a little wider than the picture.
    pub fn pixels(&mut self) -> Pixels<'_> {
        let Some(bitmap) = &self.bitmap else { return Pixels { data: &mut [], width: 0 } };
        let count = bitmap.width as usize * self.height as usize;
        // SAFETY: the DIB section has `width * height` pixels and lives as long as `self` keeps it; `&mut self` makes this
        // the only access, and `self.height` never exceeds the height of the bitmap.
        let data = unsafe { std::slice::from_raw_parts_mut(bitmap.pixels.as_ptr(), count) };
        Pixels { data, width: bitmap.width as usize }
    }

    /// Gives back a bitmap that is much larger than the picture now needs.
    pub fn trim(&mut self) {
        let is_wasteful = |b: &Bitmap| b.width * b.height > 4 * STEP * STEP + 2 * self.width * self.height;
        if self.bitmap.as_ref().is_some_and(is_wasteful) {
            self.drop_bitmap();
            self.height = 0;
        }
    }

    fn make_room(&mut self, width: i32, height: i32) -> Result<()> {
        if self.bitmap.as_ref().is_some_and(|b| b.width >= width && b.height >= height) {
            return Ok(());
        }
        self.drop_bitmap();
        self.height = 0;
        let up = |v: i32| (v + STEP - 1) / STEP * STEP;
        let (width, height) = (up(width), up(height));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        // SAFETY: `info` describes the bitmap; `bits` receives its memory, which lives until the bitmap is deleted.
        unsafe {
            let handle = CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let Some(pixels) = NonNull::new(bits.cast()) else {
                let _ = DeleteObject(handle.into());
                return Err(E_OUTOFMEMORY.into());
            };
            self.old = SelectObject(self.dc, handle.into());
            self.bitmap = Some(Bitmap { handle, pixels, width, height });
        }
        Ok(())
    }

    fn drop_bitmap(&mut self) {
        if let Some(bitmap) = self.bitmap.take() {
            // SAFETY: the bitmap is ours, and not selected any more when it is deleted.
            unsafe {
                SelectObject(self.dc, self.old);
                let _ = DeleteObject(bitmap.handle.into());
            }
        }
    }

    // --- drawing, in dp from the origin

    /// Where (0, 0) is, in whole pixels, so that edges stay sharp.
    pub fn set_origin(&mut self, x: i32, y: i32) {
        let at = Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: x as f32 / self.scale,
            M32: y as f32 / self.scale,
        };
        // SAFETY: only between `begin` and `end`.
        unsafe { self.target.SetTransform(&at) };
    }

    pub fn set_alpha(&mut self, alpha: f32) {
        self.alpha = alpha.clamp(0.0, 1.0);
    }

    fn paint(&self, color: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: the brush belongs to the current target.
        unsafe { self.brush.SetColor(&color_f(color.faded(self.alpha))) };
        &self.brush
    }

    pub fn fill(&self, area: Area, radius: f32, color: Color) {
        let shape = D2D1_ROUNDED_RECT { rect: area.rect(), radiusX: radius, radiusY: radius };
        // SAFETY: only between `begin` and `end`.
        unsafe { self.target.FillRoundedRectangle(&shape, self.paint(color)) };
    }

    /// A line of `width` dp just inside the area.
    pub fn outline(&self, area: Area, radius: f32, width: f32, color: Color) {
        let half = width / 2.0;
        let inner = Area::new(area.x + half, area.y + half, area.w - width, area.h - width);
        let shape = D2D1_ROUNDED_RECT { rect: inner.rect(), radiusX: radius - half, radiusY: radius - half };
        // SAFETY: only between `begin` and `end`.
        unsafe { self.target.DrawRoundedRectangle(&shape, self.paint(color), width, None) };
    }

    pub fn line(&self, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
        let point = |p: (f32, f32)| Vector2 { X: p.0, Y: p.1 };
        // SAFETY: only between `begin` and `end`.
        unsafe { self.target.DrawLine(point(from), point(to), self.paint(color), width, &self.round) };
    }

    pub fn draw_text(&self, text: &Text, x: f32, y: f32, color: Color) {
        let brush = self.paint(color);
        // SAFETY: only between `begin` and `end`.
        unsafe { self.target.DrawTextLayout(Vector2 { X: x, Y: y }, &text.layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }

    /// Text whose colour changes from top to bottom: `stops` are (y, colour).
    pub fn draw_text_shaded(&self, text: &Text, x: f32, y: f32, stops: [(f32, Color); 3]) -> Result<()> {
        let (top, bottom) = (stops[0].0, stops[2].0);
        let span = (bottom - top).max(0.01);
        let stops = stops.map(|(at, color)| D2D1_GRADIENT_STOP {
            position: ((at - top) / span).clamp(0.0, 1.0),
            color: color_f(color.faded(self.alpha)),
        });
        let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { X: 0.0, Y: top },
            endPoint: Vector2 { X: 0.0, Y: bottom },
        };
        // SAFETY: only between `begin` and `end`.
        unsafe {
            let stops = self.target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let brush = self.target.CreateLinearGradientBrush(&line, None, &stops)?;
            self.target.DrawTextLayout(Vector2 { X: x, Y: y }, &text.layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    /// `size` dp square with its middle at (x, y); lines are `stroke` dp wide.
    pub fn icon(&mut self, icon: Icon, (x, y): (f32, f32), size: f32, mirrored: bool, stroke: f32, color: Color) {
        let slot = &mut self.icons[icon as usize];
        if slot.is_none() {
            *slot = icon.geometry(&self.factory).ok();
        }
        let Some(geometry) = slot else { return };
        let scale = size / ICON_GRID;
        let half = ICON_GRID / 2.0;
        // SAFETY: only between `begin` and `end`; the transform is put back at once.
        unsafe {
            let mut before = Matrix3x2::default();
            self.target.GetTransform(&mut before);
            let across = if mirrored && icon.follows_text() { -scale } else { scale };
            let to = Matrix3x2 {
                M11: across,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: before.M31 + x - half * across,
                M32: before.M32 + y - half * scale,
            };
            self.target.SetTransform(&to);
            self.brush.SetColor(&color_f(color.faded(self.alpha)));
            if icon.is_solid() {
                self.target.FillGeometry(&*geometry, &self.brush, None);
            } else {
                self.target.DrawGeometry(&*geometry, &self.brush, stroke / scale, &self.round);
            }
            self.target.SetTransform(&before);
        }
    }

    /// Draws only inside `area` until `unclip`.
    pub fn clip(&self, area: Area) {
        // SAFETY: only between `begin` and `end`, always followed by `unclip`.
        unsafe { self.target.PushAxisAlignedClip(&area.rect(), D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    /// Like `clip`, with round corners. Costs more, so only for a pill in motion; ends with `unclip_round`.
    pub fn clip_round(&self, area: Area, radius: f32) -> Result<()> {
        let shape = D2D1_ROUNDED_RECT { rect: area.rect(), radiusX: radius, radiusY: radius };
        // SAFETY: only between `begin` and `end`; the target keeps what it needs of `layer`, and we drop our part of it.
        unsafe {
            let mask: ID2D1Geometry = self.factory.CreateRoundedRectangleGeometry(&shape)?.into();
            let mut layer = D2D1_LAYER_PARAMETERS {
                contentBounds: area.rect(),
                geometricMask: ManuallyDrop::new(Some(mask)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            self.target.PushLayer(&layer, None);
            ManuallyDrop::drop(&mut layer.geometricMask);
        }
        Ok(())
    }

    pub fn unclip_round(&self) {
        // SAFETY: follows `clip_round`.
        unsafe { self.target.PopLayer() };
    }

    pub fn unclip(&self) {
        // SAFETY: follows `clip`.
        unsafe { self.target.PopAxisAlignedClip() };
    }

    // --- text

    /// `rtl` is the direction the text as a whole is read in; Arabic and English inside it are ordered by DirectWrite.
    pub fn text(&mut self, content: &str, style: Style, rtl: bool, fit: Fit) -> Result<Text> {
        match fit {
            Fit::OneLine => self.lay_out(content, style, rtl, None, true),
            Fit::Within(width) => {
                let whole = self.lay_out(content, style, rtl, None, true)?;
                if whole.width <= width {
                    return Ok(whole);
                }
                self.lay_out(content, style, rtl, Some(width), true)
            }
            Fit::Lines(width, most) => {
                let mut text = self.lay_out(content, style, rtl, Some(width), false)?;
                let mut end = text.line_starts.get(most).copied();
                while let Some(cut) = end {
                    // Take the last word away until the ellipsis fits as well; an endless word loses letters instead.
                    let kept = content[..cut].trim_end();
                    let space = kept.rfind(char::is_whitespace).filter(|space| kept.len() - space < 40);
                    let last = kept.char_indices().next_back().map_or(0, |(at, _)| at);
                    let kept = kept[..space.unwrap_or(last)].trim_end();
                    text = self.lay_out(&format!("{kept}…"), style, rtl, Some(width), false)?;
                    end = (text.line_starts.len() > most && !kept.is_empty()).then_some(kept.len());
                }
                Ok(text)
            }
        }
    }

    fn lay_out(&mut self, content: &str, style: Style, rtl: bool, width: Option<f32>, one_line: bool) -> Result<Text> {
        const WIDE: f32 = 4096.0;
        let format = self.format(style, rtl)?;
        let wide: Vec<u16> = content.encode_utf16().collect();
        // SAFETY: plain COM calls; the arrays are as long as we say.
        unsafe {
            let layout = self.write.CreateTextLayout(&wide, &format, width.unwrap_or(WIDE), WIDE)?;
            if one_line {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                if width.is_some() {
                    let dots = self.write.CreateEllipsisTrimmingSign(&format)?;
                    let how =
                        DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                    layout.SetTrimming(&how, &dots)?;
                }
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let used = width.unwrap_or(WIDE).min(metrics.widthIncludingTrailingWhitespace.ceil());
            if one_line {
                // Arabic starts at the right edge of the box, so the box has to be as wide as the text.
                layout.SetMaxWidth(used)?;
            }
            let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
            let mut count = 0;
            layout.GetLineMetrics(Some(&mut lines), &mut count)?;
            Ok(Text { layout, width: used, height: metrics.height, line_starts: line_starts(content, &lines) })
        }
    }

    fn format(&mut self, style: Style, rtl: bool) -> Result<IDWriteTextFormat> {
        let slot = &mut self.formats[style as usize][usize::from(rtl)];
        if let Some(format) = slot {
            return Ok(format.clone());
        }
        let (size, line) = (style.size(rtl), style.line_height());
        let locale = if rtl { w!("ar-EG") } else { w!("en-US") };
        // SAFETY: plain COM calls with static strings.
        let format = unsafe {
            let format = self.write.CreateTextFormat(
                self.family,
                None,
                style.weight(),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                locale,
            )?;
            let direction =
                if rtl { DWRITE_READING_DIRECTION_RIGHT_TO_LEFT } else { DWRITE_READING_DIRECTION_LEFT_TO_RIGHT };
            format.SetReadingDirection(direction)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            // The same line height for every script, with capitals exactly in the middle of the line.
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, line / 2.0 + size * 0.35)?;
            format
        };
        *slot = Some(format.clone());
        Ok(format)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.drop_bitmap();
        // SAFETY: created in `new`, used by nobody else.
        let _ = unsafe { DeleteDC(self.dc) };
    }
}

fn new_target(factory: &ID2D1Factory) -> Result<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
    let properties = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        ..Default::default()
    };
    // SAFETY: plain COM calls.
    unsafe {
        let target = factory.CreateDCRenderTarget(&properties)?;
        let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
        Ok((target, brush))
    }
}

/// The font of Windows 11 where it exists, otherwise the one of Windows 10. Arabic comes from Segoe UI in both.
fn ui_family(write: &IDWriteFactory) -> PCWSTR {
    let modern = w!("Segoe UI Variable Text");
    let (mut index, mut exists) = (0, BOOL(0));
    // SAFETY: plain COM calls; both results are ours.
    unsafe {
        let mut fonts = None;
        if write.GetSystemFontCollection(&mut fonts, false).is_ok() {
            if let Some(fonts) = fonts {
                let _ = fonts.FindFamilyName(modern, &mut index, &mut exists);
            }
        }
    }
    if exists.as_bool() {
        modern
    } else {
        w!("Segoe UI")
    }
}

fn color_f(color: Color) -> D2D1_COLOR_F {
    let [r, g, b, a] = color.0;
    D2D1_COLOR_F { r, g, b, a }
}

/// DirectWrite counts in UTF-16 units; we need bytes.
fn line_starts(content: &str, lines: &[DWRITE_LINE_METRICS]) -> Vec<usize> {
    let mut starts = Vec::with_capacity(lines.len());
    let mut letters = content.char_indices().peekable();
    let (mut units, mut next) = (0u32, 0u32);
    for line in lines {
        while units < next {
            let Some((_, letter)) = letters.next() else { break };
            units += letter.len_utf16() as u32;
        }
        starts.push(letters.peek().map_or(content.len(), |(at, _)| *at));
        next += line.length;
    }
    starts
}
