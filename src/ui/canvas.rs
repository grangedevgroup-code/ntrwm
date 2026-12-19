//! A pixel buffer with the drawing operations the classic look needs.

use std::{borrow::Cow, rc::Rc};

use smithay::utils::{Logical, Physical, Point, Rectangle, Size};

use super::{
    icons::Bitmap,
    text::{Fonts, Weight},
    theme::{Color, Look, Metrics, Palette, Theme, metrics},
};

pub type Rect = Rectangle<i32, Logical>;

pub const BYTES_PER_PIXEL: usize = 4;
const OPAQUE: u32 = 0xFF00_0000;
const FULL_COVERAGE: u32 = 255;
const WHITE: Color = Color(0xFFFFFF);
/// Opacity of the light upper half of glass buttons.
const SHINE_OPACITY: u8 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Buttons that stand out.
    Raised,
    /// Windows and menus, with a softer outer line.
    RaisedWindow,
    /// Buttons while they are held down.
    Pressed,
    /// Text boxes and lists.
    Sunken,
    /// Thin groove used by the clock and status fields.
    ThinSunken,
    /// The other half of the groove around a group.
    ThinRaised,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// How a line of text is drawn.
#[derive(Clone, Copy, Debug)]
pub struct TextStyle {
    pub color: Color,
    pub weight: Weight,
    pub align: Align,
}

impl TextStyle {
    pub fn new(color: Color) -> Self {
        Self {
            color,
            weight: Weight::Regular,
            align: Align::Left,
        }
    }

    pub fn bold(self) -> Self {
        Self {
            weight: Weight::Bold,
            ..self
        }
    }

    pub fn aligned(self, align: Align) -> Self {
        Self { align, ..self }
    }
}

/// Positions are logical desktop pixels. The buffer holds scaled pixels, so everything is sharp at any display scale.
pub struct Canvas {
    pixels: Vec<u32>,
    size: Size<i32, Physical>,
    origin: Point<i32, Logical>,
    pub scale: f64,
    pub fonts: Rc<Fonts>,
    pub theme: Theme,
    pub palette: &'static Palette,
    pub metrics: &'static Metrics,
}

impl Canvas {
    /// Creates an empty buffer that covers a rectangle of the desktop.
    pub fn new(area: Rect, scale: f64, fonts: Rc<Fonts>, theme: Theme) -> Self {
        let size = Size::from((scaled(area.size.w, scale).max(1), scaled(area.size.h, scale).max(1)));
        Self {
            pixels: vec![0; size.w as usize * size.h as usize],
            size,
            origin: area.loc,
            scale,
            fonts,
            theme,
            palette: theme.palette(),
            metrics: theme.metrics(),
        }
    }

    pub fn size(&self) -> Size<i32, Physical> {
        self.size
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// Returns the pixels as bytes in blue, green, red, alpha order.
    pub fn bytes(&self) -> Cow<'_, [u8]> {
        if cfg!(target_endian = "little") {
            // Every bit pattern of a u32 is valid as four bytes.
            let bytes = unsafe { std::slice::from_raw_parts(self.pixels.as_ptr().cast(), self.pixels.len() * BYTES_PER_PIXEL) };
            return Cow::Borrowed(bytes);
        }
        Cow::Owned(self.pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).collect())
    }

    pub fn font_px(&self) -> f32 {
        (f64::from(metrics::FONT_PX) * self.scale).round() as f32
    }

    /// Returns the width of text in logical pixels.
    pub fn text_width(&self, text: &str, weight: Weight) -> i32 {
        (f64::from(self.fonts.width(text, weight, self.font_px())) / self.scale).ceil() as i32
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        let area = self.to_pixels(rect);
        self.fill_pixels(area, color);
    }

    /// Draws an edge just inside a rectangle.
    pub fn edge(&mut self, rect: Rect, edge: Edge) {
        if self.theme.look != Look::Classic {
            self.flat_edge(rect, edge);
            return;
        }
        let palette = self.palette;
        let (outer, inner) = match edge {
            Edge::Raised => (
                (palette.edge_highlight, palette.edge_dark),
                Some((palette.edge_light, palette.edge_shadow)),
            ),
            Edge::RaisedWindow => (
                (palette.edge_light, palette.edge_dark),
                Some((palette.edge_highlight, palette.edge_shadow)),
            ),
            Edge::Pressed => (
                (palette.edge_dark, palette.edge_highlight),
                Some((palette.edge_shadow, palette.edge_light)),
            ),
            Edge::Sunken => (
                (palette.edge_shadow, palette.edge_highlight),
                Some((palette.edge_dark, palette.edge_light)),
            ),
            Edge::ThinSunken => ((palette.edge_shadow, palette.edge_highlight), None),
            Edge::ThinRaised => ((palette.edge_highlight, palette.edge_shadow), None),
        };
        let area = self.to_pixels(rect);
        let line = self.line_px();
        self.edge_line(area, outer);
        if let Some(inner) = inner {
            self.edge_line(shrink(area, line), inner);
        }
    }

    /// Draws the thin outline that newer looks use instead of raised edges.
    fn flat_edge(&mut self, rect: Rect, edge: Edge) {
        let corner_px = match edge {
            Edge::RaisedWindow => self.metrics.menu_corner_px,
            _ => self.metrics.control_corner_px,
        };
        if edge != Edge::ThinRaised {
            self.outline(rect, corner_px, self.palette.outline);
        }
    }

    /// Draws a filled button or panel.
    pub fn panel(&mut self, rect: Rect, edge: Edge) {
        let palette = self.palette;
        if self.theme.look == Look::Classic {
            self.fill(rect, palette.face);
            self.edge(rect, edge);
            return;
        }
        match edge {
            Edge::RaisedWindow => self.round_fill(rect, self.metrics.menu_corner_px, palette.face),
            Edge::Pressed => self.round_fill(rect, self.metrics.control_corner_px, palette.hover),
            _ => self.button_face(rect),
        }
        self.flat_edge(rect, edge);
    }

    fn button_face(&mut self, rect: Rect) {
        let (color, corner_px) = (self.palette.button, self.metrics.control_corner_px);
        self.round_fill(rect, corner_px, color);
        if self.theme.look == Look::Seven {
            let upper = Rect::new(rect.loc, (rect.size.w, rect.size.h / 2).into());
            self.tint(upper, corner_px, WHITE, SHINE_OPACITY);
        }
    }

    pub fn round_fill(&mut self, rect: Rect, corner_px: i32, color: Color) {
        self.tint(rect, corner_px, color, u8::MAX);
    }

    /// Blends a color over a rectangle with smooth round corners.
    pub fn tint(&mut self, rect: Rect, corner_px: i32, color: Color, opacity: u8) {
        let area = self.to_pixels(rect);
        let radius = scaled(corner_px, self.scale);
        for y in 0..area.size.h {
            for x in 0..area.size.w {
                let coverage = corner_coverage((x, y), (area.size.w, area.size.h), radius) * f32::from(opacity);
                self.blend(area.loc.x + x, area.loc.y + y, color, coverage.round() as u32);
            }
        }
    }

    /// Draws a hairline just inside a rectangle with round corners.
    pub fn outline(&mut self, rect: Rect, corner_px: i32, color: Color) {
        let area = self.to_pixels(rect);
        let (line, radius) = (self.line_px(), scaled(corner_px, self.scale));
        let (width, height) = (area.size.w, area.size.h);
        let reach = radius.max(line);
        for y in 0..height {
            let is_end_row = y < reach || y >= height - reach;
            for x in 0..width {
                if !is_end_row && x >= line && x < width - line {
                    continue;
                }
                let outer = corner_coverage((x, y), (width, height), radius);
                let is_inside = x >= line && y >= line && x < width - line && y < height - line;
                let inner = if is_inside {
                    corner_coverage((x - line, y - line), (width - 2 * line, height - 2 * line), (radius - line).max(0))
                } else {
                    0.0
                };
                let coverage = (outer - inner).max(0.0) * FULL_COVERAGE as f32;
                self.blend(area.loc.x + x, area.loc.y + y, color, coverage.round() as u32);
            }
        }
    }

    /// Fills a rectangle with a see-through color, replacing what was there.
    pub fn glass(&mut self, rect: Rect, color: Color, opacity: u8) {
        self.clear(rect);
        self.tint(rect, 0, color, opacity);
    }

    /// Makes the pixels outside the round upper corners of a window see-through.
    pub fn cut_upper_corners(&mut self, window: Rect, corner_px: i32) {
        let area = self.to_pixels(window);
        let radius = scaled(corner_px, self.scale);
        for y in 0..radius {
            for x in (0..radius).chain(area.size.w - radius..area.size.w) {
                let coverage = corner_coverage((x, y), (area.size.w, area.size.h), radius);
                self.fade(area.loc.x + x, area.loc.y + y, coverage);
            }
        }
    }

    fn fade(&mut self, x: i32, y: i32, coverage: f32) {
        if x < 0 || y < 0 || x >= self.size.w || y >= self.size.h {
            return;
        }
        let pixel = &mut self.pixels[(y * self.size.w + x) as usize];
        let channels = pixel.to_be_bytes().map(|channel| (f32::from(channel) * coverage).round() as u8);
        *pixel = u32::from_be_bytes(channels);
    }

    /// Fills an area with a fine two-color pattern.
    pub fn checker(&mut self, rect: Rect, first: Color, second: Color) {
        self.fill(rect, first);
        let area = self.to_pixels(rect);
        let cell = self.line_px();
        for row in 0..area.size.h / cell {
            for column in (row % 2..area.size.w / cell).step_by(2) {
                let corner = (area.loc.x + column * cell, area.loc.y + row * cell);
                self.fill_pixels(Rectangle::new(corner.into(), (cell, cell).into()), second);
            }
        }
    }

    /// Draws a groove that separates groups.
    pub fn separator(&mut self, start: Point<i32, Logical>, width: i32) {
        self.fill(Rect::new(start, (width, 1).into()), self.palette.edge_shadow);
        self.fill(
            Rect::new(start + Point::from((0, 1)), (width, 1).into()),
            self.palette.edge_highlight,
        );
    }

    /// Draws a dotted rectangle around the control the keyboard acts on.
    pub fn focus_rectangle(&mut self, rect: Rect, color: Color) {
        let dots = |length: i32| (0..length).step_by(2);
        for offset in dots(rect.size.w) {
            self.fill(Rect::new((rect.loc.x + offset, rect.loc.y).into(), (1, 1).into()), color);
            self.fill(
                Rect::new((rect.loc.x + offset, rect.loc.y + rect.size.h - 1).into(), (1, 1).into()),
                color,
            );
        }
        for offset in dots(rect.size.h) {
            self.fill(Rect::new((rect.loc.x, rect.loc.y + offset).into(), (1, 1).into()), color);
            self.fill(
                Rect::new((rect.loc.x + rect.size.w - 1, rect.loc.y + offset).into(), (1, 1).into()),
                color,
            );
        }
    }

    /// Draws one line of text centered vertically, shortened when it does not fit.
    pub fn text(&mut self, text: &str, rect: Rect, style: TextStyle) {
        let area = self.to_pixels(rect);
        let font_px = self.font_px();
        let fonts = self.fonts.clone();
        let fitted = fonts.fit(text, style.weight, font_px, area.size.w as f32);
        let width = fonts.width(&fitted, style.weight, font_px) as i32;
        let start_x = match style.align {
            Align::Left => area.loc.x,
            Align::Center => area.loc.x + (area.size.w - width) / 2,
            Align::Right => area.loc.x + area.size.w - width,
        };
        let top = area.loc.y as f32 + (area.size.h as f32 - fonts.line_height(font_px)) / 2.0;
        let baseline = (top + fonts.ascent(font_px)).round() as i32;
        let mut pen_x = start_x;
        for character in fitted.chars() {
            let glyph = fonts.glyph(character, style.weight, font_px);
            let left = pen_x + glyph.metrics.xmin;
            let glyph_top = baseline - glyph.metrics.ymin - glyph.metrics.height as i32;
            for (index, coverage) in glyph.coverage.iter().enumerate().filter(|(_, coverage)| **coverage > 0) {
                let x = left + (index % glyph.metrics.width) as i32;
                let y = glyph_top + (index / glyph.metrics.width) as i32;
                self.blend(x, y, style.color, u32::from(*coverage));
            }
            pen_x += glyph.metrics.advance_width.round() as i32;
        }
    }

    /// Draws text with the raised shadow used for unavailable items.
    pub fn disabled_text(&mut self, text: &str, rect: Rect, align: Align) {
        let offset = Rect::new(rect.loc + Point::from((1, 1)), rect.size);
        self.text(text, offset, TextStyle::new(self.palette.edge_highlight).aligned(align));
        self.text(text, rect, TextStyle::new(self.palette.disabled_text).aligned(align));
    }

    /// Draws a picture at a logical position. Its pixels are already at the display scale.
    pub fn bitmap(&mut self, bitmap: &Bitmap, position: Point<i32, Logical>) {
        let left = scaled(position.x - self.origin.x, self.scale);
        let top = scaled(position.y - self.origin.y, self.scale);
        for (index, pixel) in bitmap.pixels.iter().enumerate().filter(|(_, pixel)| **pixel >> 24 > 0) {
            let x = left + (index as i32 % bitmap.size_px);
            let y = top + (index as i32 / bitmap.size_px);
            self.blend_premultiplied(x, y, *pixel);
        }
    }

    /// Draws text that reads from the bottom to the top, starting at the bottom of a rectangle.
    pub fn rising_text(&mut self, text: &str, rect: Rect, style: TextStyle) {
        let flat = Rect::from_size((rect.size.h, rect.size.w).into());
        let mut line = Canvas::new(flat, self.scale, self.fonts.clone(), self.theme);
        line.text(text, flat, style);
        let area = self.to_pixels(rect);
        for (index, pixel) in line.pixels.iter().enumerate().filter(|(_, pixel)| **pixel >> 24 > 0) {
            let along = index as i32 % line.size.w;
            let across = index as i32 / line.size.w;
            self.blend_premultiplied(area.loc.x + across, area.loc.y + area.size.h - 1 - along, *pixel);
        }
    }

    /// Draws a small solid triangle that points right, used for submenus.
    pub fn arrow_right(&mut self, center: Point<i32, Logical>, color: Color) {
        for column in 0..4 {
            self.fill(
                Rect::new((center.x - 2 + column, center.y - 3 + column).into(), (1, 7 - 2 * column).into()),
                color,
            );
        }
    }

    /// Draws a small solid triangle that points up or down.
    pub fn arrow_vertical(&mut self, center: Point<i32, Logical>, points_up: bool, color: Color) {
        for row in 0..4 {
            let y = if points_up { center.y + 1 - row } else { center.y - 2 + row };
            self.fill(Rect::new((center.x - 3 + row, y).into(), (7 - 2 * row, 1).into()), color);
        }
    }

    /// Draws the mark used by check boxes and checked menu items.
    pub fn check_mark(&mut self, center: Point<i32, Logical>, color: Color) {
        const HEIGHTS: [i32; 7] = [0, 1, 2, 1, 0, -1, -2];
        for (column, height) in HEIGHTS.into_iter().enumerate() {
            self.fill(
                Rect::new((center.x - 3 + column as i32, center.y - 1 + height).into(), (1, 3).into()),
                color,
            );
        }
    }

    /// Clears a rectangle so the content behind it shows through.
    pub fn clear(&mut self, rect: Rect) {
        let area = self.to_pixels(rect);
        self.for_each_row(area, |row| row.fill(0));
    }

    /// Returns the thickness of a hairline in buffer pixels.
    pub fn line_px(&self) -> i32 {
        (self.scale.round() as i32).max(1)
    }

    pub fn to_pixels(&self, rect: Rect) -> Rectangle<i32, Physical> {
        let start = rect.loc - self.origin;
        let left = scaled(start.x, self.scale);
        let top = scaled(start.y, self.scale);
        let right = scaled(start.x + rect.size.w, self.scale);
        let bottom = scaled(start.y + rect.size.h, self.scale);
        Rectangle::new((left, top).into(), ((right - left).max(0), (bottom - top).max(0)).into())
    }

    pub fn fill_pixels(&mut self, area: Rectangle<i32, Physical>, color: Color) {
        self.for_each_row(area, |row| row.fill(OPAQUE | color.0));
    }

    fn for_each_row(&mut self, area: Rectangle<i32, Physical>, mut change: impl FnMut(&mut [u32])) {
        let Some(visible) = area.intersection(Rectangle::from_size(self.size)) else {
            return;
        };
        let stride = self.size.w as usize;
        for y in visible.loc.y..visible.loc.y + visible.size.h {
            let start = y as usize * stride + visible.loc.x as usize;
            change(&mut self.pixels[start..start + visible.size.w as usize]);
        }
    }

    fn edge_line(&mut self, area: Rectangle<i32, Physical>, (top_left, bottom_right): (Color, Color)) {
        let line = self.line_px();
        let (x, y, width, height) = (area.loc.x, area.loc.y, area.size.w, area.size.h);
        self.fill_pixels(Rectangle::new((x, y).into(), (width, line).into()), top_left);
        self.fill_pixels(Rectangle::new((x, y).into(), (line, height).into()), top_left);
        self.fill_pixels(Rectangle::new((x, y + height - line).into(), (width, line).into()), bottom_right);
        self.fill_pixels(Rectangle::new((x + width - line, y).into(), (line, height).into()), bottom_right);
    }

    fn blend(&mut self, x: i32, y: i32, color: Color, coverage: u32) {
        if coverage == 0 {
            return;
        }
        let premultiply = |channel: u8| u32::from(channel) * coverage / FULL_COVERAGE;
        let pixel = coverage << 24 | premultiply(color.red()) << 16 | premultiply(color.green()) << 8 | premultiply(color.blue());
        self.blend_premultiplied(x, y, pixel);
    }

    fn blend_premultiplied(&mut self, x: i32, y: i32, pixel: u32) {
        if x < 0 || y < 0 || x >= self.size.w || y >= self.size.h {
            return;
        }
        let target = &mut self.pixels[(y * self.size.w + x) as usize];
        let uncovered = FULL_COVERAGE - (pixel >> 24);
        let mix =
            |shift: u32| ((pixel >> shift & 0xFF) + (*target >> shift & 0xFF) * uncovered / FULL_COVERAGE).min(FULL_COVERAGE) << shift;
        *target = mix(24) | mix(16) | mix(8) | mix(0);
    }
}

/// Returns how much of a pixel is inside a rectangle with round corners, from 0 to 1.
fn corner_coverage((x, y): (i32, i32), (width, height): (i32, i32), radius: i32) -> f32 {
    let from_edge = |position: i32, length: i32| radius - position.min(length - 1 - position);
    let (across, down) = (from_edge(x, width), from_edge(y, height));
    if across <= 0 || down <= 0 {
        return 1.0;
    }
    let distance = (across as f32 - 0.5).hypot(down as f32 - 0.5);
    (radius as f32 - distance + 0.5).clamp(0.0, 1.0)
}

pub fn scaled(length: i32, scale: f64) -> i32 {
    (f64::from(length) * scale).round() as i32
}

/// Returns a rectangle with the same margin removed from every side.
pub fn inset(rect: Rect, margin: i32) -> Rect {
    Rect::new(
        rect.loc + Point::from((margin, margin)),
        (rect.size.w - 2 * margin, rect.size.h - 2 * margin).into(),
    )
}

fn shrink(area: Rectangle<i32, Physical>, margin: i32) -> Rectangle<i32, Physical> {
    let size = ((area.size.w - 2 * margin).max(0), (area.size.h - 2 * margin).max(0));
    Rectangle::new((area.loc.x + margin, area.loc.y + margin).into(), size.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeKind;

    fn canvas(scale: f64) -> Canvas {
        Canvas::new(
            Rect::from_size((20, 10).into()),
            scale,
            Rc::new(Fonts::load()),
            Theme {
                look: Look::Classic,
                kind: ThemeKind::Light,
            },
        )
    }

    #[test]
    fn buffers_grow_with_the_display_scale() {
        assert_eq!(canvas(1.5).size(), Size::from((30, 15)));
    }

    #[test]
    fn raised_edges_are_light_on_top_and_dark_below() {
        let mut canvas = canvas(1.0);
        canvas.panel(Rect::from_size((20, 10).into()), Edge::Raised);
        assert_eq!(canvas.pixels()[0], OPAQUE | 0xFFFFFF);
        assert_eq!(canvas.pixels()[20 * 10 - 1], OPAQUE);
        assert_eq!(canvas.pixels()[20 * 5 + 10], OPAQUE | 0xC0C0C0);
    }

    #[test]
    fn drawing_outside_the_buffer_is_ignored() {
        let mut canvas = canvas(1.0);
        canvas.fill(Rect::new((-5, -5).into(), (100, 100).into()), Color(0x123456));
        canvas.text("Clipped", Rect::new((15, 5).into(), (100, 20).into()), TextStyle::new(Color(0)));
        assert_eq!(canvas.pixels()[0], OPAQUE | 0x123456);
    }
}
