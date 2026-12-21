//! A pixel buffer with the drawing operations the classic look needs.

use std::{borrow::Cow, rc::Rc};

use smithay::utils::{Logical, Physical, Point, Rectangle, Size};

use super::{
    icons::Bitmap,
    text::{Fonts, Weight},
    theme::{Color, Look, Metrics, Palette, Theme},
};

pub type Rect = Rectangle<i32, Logical>;

pub const BYTES_PER_PIXEL: usize = 4;
const OPAQUE: u32 = 0xFF00_0000;
const FULL_COVERAGE: u32 = 255;
const WHITE: Color = Color(0xFFFFFF);
const BLACK: Color = Color(0x000000);
/// Offsets and opacities of the black copies that blur into a soft shadow under text.
const TEXT_SHADOW: [((i32, i32), u8); 9] = [
    ((1, 1), 90),
    ((0, 1), 45),
    ((2, 1), 45),
    ((1, 0), 45),
    ((1, 2), 45),
    ((0, 0), 20),
    ((2, 0), 20),
    ((0, 2), 20),
    ((2, 2), 20),
];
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
    /// Height of the letters, or None for the size of the look.
    pub size_px: Option<f32>,
    /// How solid the letters are, from 0 to 255.
    pub opacity: u8,
}

impl TextStyle {
    pub fn new(color: Color) -> Self {
        Self {
            color,
            weight: Weight::Regular,
            align: Align::Left,
            size_px: None,
            opacity: u8::MAX,
        }
    }

    pub fn faded(self, opacity: u8) -> Self {
        Self { opacity, ..self }
    }

    pub fn bold(self) -> Self {
        Self {
            weight: Weight::Bold,
            ..self
        }
    }

    pub fn light(self) -> Self {
        Self {
            weight: Weight::Light,
            ..self
        }
    }

    pub fn sized(self, size_px: f32) -> Self {
        Self {
            size_px: Some(size_px),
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
        (f64::from(self.metrics.font_px) * self.scale).round() as f32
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
            Edge::Pressed => self.button_face(rect, true),
            _ => self.button_face(rect, false),
        }
        self.flat_edge(rect, edge);
    }

    fn button_face(&mut self, rect: Rect, is_lit: bool) {
        let corner_px = self.metrics.control_corner_px;
        let color = if is_lit { self.palette.hover } else { self.palette.button };
        self.round_fill(rect, corner_px, color);
        if self.theme.look == Look::Seven {
            self.gloss(rect, corner_px, SHINE_OPACITY);
        }
    }

    /// Lightens the upper half of a glass button.
    pub fn gloss(&mut self, rect: Rect, corner_px: i32, opacity: u8) {
        let upper = Rect::new(rect.loc, (rect.size.w, rect.size.h / 2).into());
        self.tint(upper, corner_px, WHITE, opacity);
    }

    /// Draws the background of a menu.
    pub fn menu_panel(&mut self, rect: Rect) {
        if self.theme.look == Look::Classic {
            self.panel(rect, Edge::RaisedWindow);
            return;
        }
        let (palette, corner_px) = (self.palette, self.metrics.menu_corner_px);
        self.tint(rect, corner_px, palette.menu, self.metrics.menu_opacity);
        self.outline(rect, corner_px, palette.menu_outline);
    }

    /// Draws the background of a panel above the taskbar. The glass of the Windows 7 look only shows around it.
    pub fn flyout_panel(&mut self, rect: Rect) {
        const GLASS_PX: i32 = 5;
        self.glass_panel(rect);
        if self.theme.look == Look::Seven {
            let inner = inset(rect, GLASS_PX);
            self.fill(inner, self.palette.face);
            self.outline(inner, 0, self.palette.outline);
        }
    }

    /// Draws a see-through panel above the taskbar.
    pub fn glass_panel(&mut self, rect: Rect) {
        if self.theme.look == Look::Classic {
            self.panel(rect, Edge::RaisedWindow);
            return;
        }
        let (palette, corner_px) = (self.palette, self.metrics.menu_corner_px);
        self.tint(rect, corner_px, palette.flyout, self.metrics.flyout_opacity);
        self.outline(rect, corner_px, palette.flyout_outline);
    }

    /// Blends one color into another from the top of a rectangle to its bottom.
    pub fn gradient(&mut self, rect: Rect, corner_px: i32, (top, top_opacity): (Color, u8), (bottom, bottom_opacity): (Color, u8)) {
        let area = self.to_pixels(rect);
        let radius = scaled(corner_px, self.scale);
        for y in 0..area.size.h {
            let part = y as f32 / (area.size.h - 1).max(1) as f32;
            let mix = |from: u8, to: u8| (f32::from(from) + (f32::from(to) - f32::from(from)) * part).round() as u8;
            let color = Color(
                u32::from(mix(top.red(), bottom.red())) << 16
                    | u32::from(mix(top.green(), bottom.green())) << 8
                    | u32::from(mix(top.blue(), bottom.blue())),
            );
            let opacity = f32::from(mix(top_opacity, bottom_opacity));
            for x in 0..area.size.w {
                let coverage = corner_coverage((x, y), (area.size.w, area.size.h), radius) * opacity;
                self.blend(area.loc.x + x, area.loc.y + y, color, coverage.round() as u32);
            }
        }
    }

    /// Draws a smooth line. Positions and thickness are logical pixels.
    pub fn line(&mut self, from: (f64, f64), to: (f64, f64), thickness: f64, color: Color) {
        let place = |(x, y): (f64, f64)| {
            (
                (x - f64::from(self.origin.x)) * self.scale,
                (y - f64::from(self.origin.y)) * self.scale,
            )
        };
        let ((x1, y1), (x2, y2)) = (place(from), place(to));
        let reach = (thickness * self.scale).max(1.0) / 2.0;
        let (dx, dy) = (x2 - x1, y2 - y1);
        let squared_length = (dx * dx + dy * dy).max(f64::EPSILON);
        let range = |a: f64, b: f64| ((a.min(b) - reach - 1.0).floor() as i32)..=((a.max(b) + reach + 1.0).ceil() as i32);
        for y in range(y1, y2) {
            for x in range(x1, x2) {
                let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let along = (((px - x1) * dx + (py - y1) * dy) / squared_length).clamp(0.0, 1.0);
                let distance = (px - x1 - along * dx).hypot(py - y1 - along * dy);
                let coverage = (reach - distance + 0.5).clamp(0.0, 1.0) * f64::from(FULL_COVERAGE);
                self.blend(x, y, color, coverage.round() as u32);
            }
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
        self.outline_faint(rect, corner_px, color, u8::MAX);
    }

    /// Draws the sides and the round lower corners of a group that hangs from the top edge.
    pub fn lower_corners_outline(&mut self, rect: Rect, corner_px: i32, color: Color) {
        let taller = Rect::new(
            rect.loc - Point::from((0, 2 * corner_px)),
            (rect.size.w, rect.size.h + 2 * corner_px).into(),
        );
        self.outline(taller, corner_px, color);
    }

    /// Draws a see-through hairline just inside a rectangle with round corners.
    pub fn outline_faint(&mut self, rect: Rect, corner_px: i32, color: Color, opacity: u8) {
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
                let coverage = (outer - inner).max(0.0) * f32::from(opacity);
                self.blend(area.loc.x + x, area.loc.y + y, color, coverage.round() as u32);
            }
        }
    }

    /// Fills a rectangle with a see-through color, replacing what was there.
    pub fn glass(&mut self, rect: Rect, color: Color, opacity: u8) {
        self.clear(rect);
        self.tint(rect, 0, color, opacity);
    }

    /// Makes the pixels outside the round corners of a window see-through.
    pub fn cut_corners(&mut self, window: Rect, corner_px: i32) {
        let area = self.to_pixels(window);
        let radius = scaled(corner_px, self.scale);
        for y in (0..radius).chain(area.size.h - radius..area.size.h) {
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

    /// Draws nine small squares around a point. Cells and gaps are whole pixels so all of them look the same.
    pub fn grid_mark(&mut self, center: Point<i32, Logical>, color: Color) {
        const CELL_PX: f64 = 4.2;
        const GAP_PX: f64 = 1.5;
        const CELLS: i32 = 3;
        let whole = |length: f64| ((length * self.scale).round() as i32).max(1);
        let (cell, gap) = (whole(CELL_PX), whole(GAP_PX));
        let side = CELLS * cell + (CELLS - 1) * gap;
        let middle = self.to_pixels(Rect::new(center, (0, 0).into())).loc;
        let corner = middle - Point::from((side / 2, side / 2));
        for (row, column) in (0..CELLS).flat_map(|row| (0..CELLS).map(move |column| (row, column))) {
            let place = corner + Point::from((column * (cell + gap), row * (cell + gap)));
            self.fill_pixels(Rectangle::new(place, (cell, cell).into()), color);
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
        if self.theme.look != Look::Classic {
            self.outline_faint(rect, self.metrics.control_corner_px, color, 150);
            return;
        }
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
        let font_px = match style.size_px {
            Some(size_px) => (size_px * self.scale as f32).round(),
            None => self.font_px(),
        };
        let fonts = self.fonts.clone();
        let fitted = fonts.fit(text, style.weight, font_px, area.size.w as f32);
        let width = fonts.width(&fitted, style.weight, font_px).ceil() as i32;
        let start_x = match style.align {
            Align::Left => area.loc.x,
            Align::Center => area.loc.x + (area.size.w - width) / 2,
            Align::Right => area.loc.x + area.size.w - width,
        };
        let top = area.loc.y as f32 + (area.size.h as f32 - fonts.line_height(font_px)) / 2.0;
        let baseline = (top + fonts.ascent(font_px)).round() as i32;
        let mut pen_x = start_x as f32;
        for character in fitted.chars() {
            let (glyph, pixel_x) = fonts.glyph_at(character, style.weight, font_px, pen_x);
            for (index, coverage) in glyph.coverage.iter().enumerate().filter(|(_, coverage)| **coverage > 0) {
                let x = pixel_x + glyph.left + (index % glyph.width) as i32;
                let y = baseline - glyph.top + (index / glyph.width) as i32;
                self.blend(
                    x,
                    y,
                    style.color,
                    u32::from(*coverage) * u32::from(style.opacity) / u32::from(u8::MAX),
                );
            }
            pen_x += fonts.advance(character, style.weight, font_px);
        }
    }

    /// Draws text with a soft dark shadow, so it stays readable on any wallpaper.
    pub fn shadowed_text(&mut self, text: &str, rect: Rect, style: TextStyle) {
        for (offset, opacity) in TEXT_SHADOW {
            let shadow = TextStyle {
                color: BLACK,
                opacity: scaled_opacity(style.opacity, opacity),
                ..style
            };
            self.text(text, Rect::new(rect.loc + Point::from(offset), rect.size), shadow);
        }
        self.text(text, rect, style);
    }

    /// Draws text with a soft glow around it so it can be read on glass.
    pub fn glowing_text(&mut self, text: &str, rect: Rect, style: TextStyle, glow: Color) {
        const REACH_PX: i32 = 3;
        const GLOW_OPACITY: f32 = 0.16;
        let mut layer = Canvas::new(rect, self.scale, self.fonts.clone(), self.theme);
        layer.text(text, rect, TextStyle { color: glow, ..style });
        let area = self.to_pixels(rect);
        let reach = scaled(REACH_PX, self.scale);
        for (dx, dy) in (-reach..=reach).flat_map(|dx| (-reach..=reach).map(move |dy| (dx, dy))) {
            if dx * dx + dy * dy > reach * reach {
                continue;
            }
            let lit = layer.pixels.iter().enumerate().filter(|(_, pixel)| **pixel >> 24 > 0);
            for (index, pixel) in lit {
                let (x, y) = (index as i32 % layer.size.w, index as i32 / layer.size.w);
                let coverage = (*pixel >> 24) as f32 * GLOW_OPACITY;
                self.blend(area.loc.x + x + dx, area.loc.y + y + dy, glow, coverage as u32);
            }
        }
        self.text(text, rect, style);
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

    /// Draws a thin arrow head around a point. The size is half of its width.
    pub fn chevron(&mut self, center: Point<i32, Logical>, points_down: bool, color: Color) {
        const HALF_PX: f64 = 3.5;
        const THICKNESS_PX: f64 = 1.1;
        let (x, y) = (f64::from(center.x), f64::from(center.y));
        let (first, tip, last) = if points_down {
            (
                (x - HALF_PX, y - HALF_PX / 2.0),
                (x, y + HALF_PX / 2.0),
                (x + HALF_PX, y - HALF_PX / 2.0),
            )
        } else {
            (
                (x - HALF_PX / 2.0, y - HALF_PX),
                (x + HALF_PX / 2.0, y),
                (x - HALF_PX / 2.0, y + HALF_PX),
            )
        };
        self.line(first, tip, THICKNESS_PX, color);
        self.line(tip, last, THICKNESS_PX, color);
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
        if self.theme.look != Look::Classic {
            let (x, y) = (f64::from(center.x), f64::from(center.y));
            self.line((x - 4.0, y), (x - 1.2, y + 2.8), 1.4, color);
            self.line((x - 1.2, y + 2.8), (x + 4.2, y - 3.0), 1.4, color);
            return;
        }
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

/// Returns an opacity made fainter by a second opacity, both from 0 to 255.
fn scaled_opacity(opacity: u8, by: u8) -> u8 {
    (u32::from(opacity) * u32::from(by) / FULL_COVERAGE) as u8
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
