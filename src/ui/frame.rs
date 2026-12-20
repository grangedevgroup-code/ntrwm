//! Window borders and title bars.

use smithay::{
    backend::renderer::{
        ImportMem, Renderer,
        element::{Id, memory::MemoryRenderBufferRenderElement},
    },
    utils::{Logical, Point},
};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, inset, scaled},
    panel::{Painter, Panel},
    theme::{Color, Look, Shadow, Theme, ThemeKind, metrics},
};

/// Color of the close button under the pointer in the flat looks.
const CLOSE_COLOR: Color = Color(0xE81123);
const CLOSE_TEXT: Color = Color(0xFFFFFF);
/// Space between the round title buttons of the Cinnamon look.
const CINNAMON_BUTTON_GAP_PX: i32 = 6;
/// Height of the letters in the large centered titles.
const EIGHT_TITLE_PX: f32 = 15.0;
/// Invisible space around a window that still resizes it.
const GRAB_MARGIN_PX: i32 = 6;
/// Distance from a corner in which dragging an edge resizes both sides.
const CORNER_PX: i32 = 18;

/// The sides of a window that follow the pointer while it is resized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramePart {
    Title,
    Icon,
    Minimize,
    Maximize,
    Close,
    Border(Sides),
}

impl FramePart {
    pub fn is_button(self) -> bool {
        matches!(self, FramePart::Minimize | FramePart::Maximize | FramePart::Close)
    }
}

/// How much space the frame adds on each side of the content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extents {
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}

impl Extents {
    pub fn normal(theme: Theme) -> Self {
        let metrics = theme.metrics();
        Self {
            left: metrics.border_px,
            right: metrics.border_px,
            top: metrics.border_px + metrics.title_bar_px,
            bottom: metrics.border_px,
        }
    }

    pub fn maximized(theme: Theme) -> Self {
        Self {
            top: theme.metrics().title_bar_px,
            ..Self::default()
        }
    }

    pub fn around(self, content: Rect) -> Rect {
        let size = (content.size.w + self.left + self.right, content.size.h + self.top + self.bottom);
        Rect::new(content.loc - Point::from((self.left, self.top)), size.into())
    }

    pub fn within(self, frame: Rect) -> Rect {
        let size = (
            (frame.size.w - self.left - self.right).max(1),
            (frame.size.h - self.top - self.bottom).max(1),
        );
        Rect::new(frame.loc + Point::from((self.left, self.top)), size.into())
    }
}

/// Everything a frame shows.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameModel {
    pub title: String,
    pub icon: String,
    pub is_active: bool,
    pub is_maximized: bool,
    pub can_maximize: bool,
    pub pressed: Option<FramePart>,
    /// The button under the pointer.
    pub hovered: Option<FramePart>,
}

/// A frame is four strips so that large windows do not need large pictures.
pub struct Frame {
    strips: [Panel<FrameModel>; 4],
    shape: Option<FrameShape>,
    glass_ids: [Id; 4],
    shadow_id: Id,
}

struct FrameShape {
    theme: Theme,
    outer: Rect,
    is_active: bool,
    is_maximized: bool,
}

/// What the graphics card adds to a frame.
pub struct FrameLooks {
    pub outer: Rect,
    pub corner_px: i32,
    pub border_px: i32,
    /// The parts that show a blurred picture of what is behind them.
    pub glass: Vec<(Id, Rect)>,
    pub shadow: Option<(Id, Shadow)>,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            strips: Default::default(),
            shape: None,
            glass_ids: [Id::new(), Id::new(), Id::new(), Id::new()],
            shadow_id: Id::new(),
        }
    }
}

impl Frame {
    /// Paints the strips that changed. Returns whether any did.
    pub fn show(&mut self, painter: &Painter, content: Rect, scale: f64, model: &FrameModel) -> bool {
        let extents = frame_extents(painter.theme, model.is_maximized);
        let outer = extents.around(content);
        self.shape = Some(FrameShape {
            theme: painter.theme,
            outer,
            is_active: model.is_active,
            is_maximized: model.is_maximized,
        });
        let mut has_changed = false;
        for (index, strip) in strips(outer, extents, corner_overlap(painter.theme, model.is_maximized))
            .into_iter()
            .enumerate()
        {
            let Some(strip) = strip else {
                has_changed |= self.strips[index].hide();
                continue;
            };
            let is_title = index == 0;
            let shown = if is_title { model.clone() } else { border_model(model) };
            has_changed |= self.strips[index].show(painter, strip, scale, shown, |canvas, model| {
                draw_border(canvas, strip, outer, model);
                if is_title {
                    draw_title(canvas, painter, outer, model);
                }
                if !model.is_maximized {
                    canvas.cut_corners(outer, canvas.metrics.window_corner_px);
                }
            });
        }
        has_changed
    }

    pub fn looks(&self) -> Option<FrameLooks> {
        /// Part of the shadow that windows in the background keep.
        const INACTIVE_SHADOW: f32 = 0.6;
        let shape = self.shape.as_ref()?;
        let metrics = shape.theme.metrics();
        let has_glass = metrics.frame_opacity < u8::MAX;
        let strips = self.strips.iter().filter_map(Panel::rect);
        let glass = self.glass_ids.iter().cloned().zip(strips);
        let strength = if shape.is_active { 1.0 } else { INACTIVE_SHADOW };
        let shadow = metrics.window_shadow.filter(|_| !shape.is_maximized).map(|shadow| Shadow {
            strength: shadow.strength * strength,
            ..shadow
        });
        Some(FrameLooks {
            outer: shape.outer,
            corner_px: if shape.is_maximized { 0 } else { metrics.window_corner_px },
            border_px: if shape.is_maximized { 0 } else { metrics.border_px },
            glass: glass.filter(|_| has_glass).collect(),
            shadow: shadow.map(|shadow| (self.shadow_id.clone(), shadow)),
        })
    }

    pub fn hide(&mut self) {
        self.shape = None;
        for strip in &mut self.strips {
            strip.hide();
        }
    }

    pub fn elements<R>(&self, renderer: &mut R, output: Rect, scale: f64) -> Vec<MemoryRenderBufferRenderElement<R>>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        self.strips
            .iter()
            .filter_map(|strip| strip.element(renderer, output, scale))
            .collect()
    }
}

/// Side strips ignore the title so they are not painted again with it.
fn border_model(model: &FrameModel) -> FrameModel {
    FrameModel {
        title: String::new(),
        icon: String::new(),
        is_active: model.is_active,
        is_maximized: model.is_maximized,
        can_maximize: false,
        pressed: None,
        hovered: None,
    }
}

/// Returns how far the round lower corners of a frame reach behind the content.
fn corner_overlap(theme: Theme, is_maximized: bool) -> i32 {
    let metrics = theme.metrics();
    if is_maximized {
        0
    } else {
        (metrics.window_corner_px - metrics.border_px).max(0)
    }
}

/// Returns the top, left, right and bottom strips.
fn strips(outer: Rect, extents: Extents, overlap: i32) -> [Option<Rect>; 4] {
    let inner = extents.within(outer);
    let strip =
        |x: i32, y: i32, width: i32, height: i32| (width > 0 && height > 0).then(|| Rect::new((x, y).into(), (width, height).into()));
    let side_height = inner.size.h - overlap;
    let bottom = inner.loc.y + side_height;
    [
        strip(outer.loc.x, outer.loc.y, outer.size.w, extents.top),
        strip(outer.loc.x, inner.loc.y, extents.left, side_height),
        strip(inner.loc.x + inner.size.w, inner.loc.y, extents.right, side_height),
        strip(outer.loc.x, bottom, outer.size.w, extents.bottom + overlap),
    ]
}

fn frame_extents(theme: Theme, is_maximized: bool) -> Extents {
    if is_maximized {
        Extents::maximized(theme)
    } else {
        Extents::normal(theme)
    }
}

fn title_color(canvas: &Canvas, is_active: bool) -> Color {
    if is_active {
        canvas.palette.active_title
    } else {
        canvas.palette.inactive_title
    }
}

fn draw_border(canvas: &mut Canvas, strip: Rect, outer: Rect, model: &FrameModel) {
    let look = canvas.theme.look;
    if look == Look::Classic {
        canvas.fill(strip, canvas.palette.face);
        if !model.is_maximized {
            canvas.edge(outer, Edge::RaisedWindow);
        }
        return;
    }
    let color = title_color(canvas, model.is_active);
    let corner_px = canvas.metrics.window_corner_px;
    if look == Look::Seven {
        draw_aero_glass(canvas, strip, outer, color, model);
        return;
    }
    let overlap = corner_overlap(canvas.theme, model.is_maximized);
    let covered = strip.size.h <= overlap + canvas.metrics.border_px && overlap > 0;
    if !covered {
        canvas.glass(strip, color, canvas.metrics.frame_opacity);
    }
    if !model.is_maximized {
        canvas.outline(outer, corner_px, border_color(canvas, model.is_active));
    }
}

/// Returns the color of the thin line around a window.
fn border_color(canvas: &Canvas, is_active: bool) -> Color {
    match canvas.theme.look {
        Look::Eight => title_color(canvas, is_active).darker(),
        _ => canvas.palette.outline,
    }
}

/// Draws see-through glass with a light upper edge, a dark outline and a line around the content.
fn draw_aero_glass(canvas: &mut Canvas, strip: Rect, outer: Rect, color: Color, model: &FrameModel) {
    const LIGHT: Color = Color(0xFFFFFF);
    const DARK: Color = Color(0x000000);
    let (palette, corner_px) = (canvas.palette, canvas.metrics.window_corner_px);
    canvas.glass(strip, color, canvas.metrics.frame_opacity);
    let sizes = canvas.metrics;
    let title_px = sizes.title_bar_px + if model.is_maximized { 0 } else { sizes.border_px };
    let upper = Rect::new(outer.loc, (outer.size.w, title_px / 2).into());
    canvas.gradient(upper, 0, (LIGHT, 85), (LIGHT, 25));
    if model.is_maximized {
        return;
    }
    canvas.outline(outer, corner_px, palette.outline);
    canvas.outline_faint(inset(outer, 1), corner_px - 1, LIGHT, 130);
    let content = Extents::normal(canvas.theme).within(outer);
    canvas.outline_faint(inset(content, -1), 0, DARK, 130);
    canvas.outline_faint(inset(content, -2), 0, LIGHT, 90);
}

pub struct TitleLayout {
    pub bar: Rect,
    pub icon: Rect,
    minimize: Rect,
    maximize: Rect,
    pub close: Rect,
}

pub fn title_layout(outer: Rect, is_maximized: bool, theme: Theme) -> TitleLayout {
    let sizes = theme.metrics();
    let border = if is_maximized { 0 } else { sizes.border_px };
    let bar = Rect::new(
        outer.loc + Point::from((border, border)),
        (outer.size.w - 2 * border, sizes.title_bar_px).into(),
    );
    let (width, height) = sizes.title_button_px;
    // Classic and Cinnamon buttons float in the bar, and the others hang from the top edge of the window.
    let (margin, gap) = match theme.look {
        Look::Classic => ((sizes.title_bar_px - height) / 2, 2),
        Look::Cinnamon => ((sizes.title_bar_px - height) / 2, CINNAMON_BUTTON_GAP_PX),
        _ => (0, 0),
    };
    let top = match theme.look {
        Look::Seven | Look::Eight if !is_maximized => outer.loc.y + 1,
        _ => bar.loc.y + margin,
    };
    let right = bar.loc.x + bar.size.w - margin;
    let button = |x: i32, width: i32| Rect::new((x, top).into(), (width, height).into());
    let close_x = right - sizes.close_button_px;
    let maximize_x = close_x - gap - width;
    let icon_margin = (sizes.title_bar_px - metrics::SMALL_ICON_PX) / 2;
    TitleLayout {
        bar,
        icon: Rect::new(
            bar.loc + Point::from((icon_margin, icon_margin)),
            (metrics::SMALL_ICON_PX, metrics::SMALL_ICON_PX).into(),
        ),
        close: button(close_x, sizes.close_button_px),
        maximize: button(maximize_x, width),
        minimize: button(maximize_x - width, width),
    }
}

/// Finds the part of a frame at a position. The position may be slightly outside the frame.
pub fn part_at(content: Rect, theme: Theme, is_maximized: bool, can_resize: bool, position: Point<f64, Logical>) -> Option<FramePart> {
    let extents = frame_extents(theme, is_maximized);
    let border = theme.metrics().border_px;
    let outer = extents.around(content);
    let margin = if can_resize { GRAB_MARGIN_PX } else { 0 };
    let reach = Rect::new(
        outer.loc - Point::from((margin, margin)),
        (outer.size.w + 2 * margin, outer.size.h + 2 * margin).into(),
    );
    if !reach.to_f64().contains(position) {
        return None;
    }
    let layout = title_layout(outer, is_maximized, theme);
    let is_in = |rect: Rect| rect.to_f64().contains(position);
    let is_on_top_edge = can_resize && position.y < f64::from(outer.loc.y + border.min(2));
    match () {
        () if is_on_top_edge => {}
        () if is_in(layout.close) => return Some(FramePart::Close),
        () if is_in(layout.maximize) => return Some(FramePart::Maximize),
        () if is_in(layout.minimize) => return Some(FramePart::Minimize),
        () if is_in(layout.icon) => return Some(FramePart::Icon),
        () if is_in(layout.bar) => return Some(FramePart::Title),
        () if is_in(content) => return None,
        () => {}
    }
    if !can_resize {
        return Some(FramePart::Title);
    }
    let x = position.x as i32 - outer.loc.x;
    let y = position.y as i32 - outer.loc.y;
    let on_left = x < border;
    let on_right = x >= outer.size.w - border;
    let on_top = y < border;
    let on_bottom = y >= outer.size.h - border;
    let on_side = on_left || on_right;
    let on_end = on_top || on_bottom;
    Some(FramePart::Border(Sides {
        left: on_left || (on_end && x < CORNER_PX),
        right: on_right || (on_end && x >= outer.size.w - CORNER_PX),
        top: on_top || (on_side && y < CORNER_PX),
        bottom: on_bottom || (on_side && y >= outer.size.h - CORNER_PX),
    }))
}

fn draw_title(canvas: &mut Canvas, painter: &Painter, outer: Rect, model: &FrameModel) {
    let palette = canvas.palette;
    let layout = title_layout(outer, model.is_maximized, canvas.theme);
    let is_classic = canvas.theme.look == Look::Classic;
    let text = if model.is_active {
        palette.active_title_text
    } else {
        palette.inactive_title_text
    };
    if is_classic {
        canvas.fill(layout.bar, title_color(canvas, model.is_active));
    }
    let icon = painter.icons.application(&model.icon, scaled(metrics::SMALL_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, layout.icon.loc);
    draw_title_text(canvas, &layout, &model.title, text);
    if canvas.theme.look == Look::Seven {
        draw_aero_buttons(canvas, &layout);
    }
    for (part, button) in [
        (FramePart::Minimize, layout.minimize),
        (FramePart::Maximize, layout.maximize),
        (FramePart::Close, layout.close),
    ] {
        let state = ButtonState {
            is_pressed: model.pressed == Some(part),
            is_hovered: model.hovered == Some(part),
            is_active: model.is_active,
        };
        let is_enabled = part != FramePart::Maximize || model.can_maximize;
        let color = draw_title_button(canvas, button, part, state, if is_enabled { text } else { palette.disabled_text });
        let shift = i32::from(is_classic && state.is_pressed);
        match part {
            FramePart::Minimize => draw_minimize_mark(canvas, button, shift, color),
            FramePart::Maximize if model.is_maximized => draw_restore_mark(canvas, button, shift, color),
            FramePart::Maximize => draw_maximize_mark(canvas, button, shift, color),
            _ => draw_cross(canvas, button, shift, color),
        }
    }
}

fn draw_title_text(canvas: &mut Canvas, layout: &TitleLayout, title: &str, color: Color) {
    let start = layout.icon.loc.x + layout.icon.size.w + 6;
    let end = layout.minimize.loc.x - 4;
    let label = Rect::new((start, layout.bar.loc.y).into(), ((end - start).max(0), layout.bar.size.h).into());
    let mut style = TextStyle::new(color);
    if canvas.theme.look == Look::Classic {
        style = style.bold();
    }
    if canvas.metrics.has_centered_title {
        style = style.aligned(Align::Center);
    }
    if canvas.theme.look == Look::Eight {
        style = style.sized(EIGHT_TITLE_PX);
    }
    if canvas.theme.look == Look::Seven {
        let glow = if canvas.theme.kind == ThemeKind::Light {
            Color(0xFFFFFF)
        } else {
            Color(0x000000)
        };
        canvas.glowing_text(title, label, style, glow);
    } else {
        canvas.text(title, label, style);
    }
}

/// Draws the shared frame around the three buttons of a glass title bar.
fn draw_aero_buttons(canvas: &mut Canvas, layout: &TitleLayout) {
    let width = layout.close.loc.x + layout.close.size.w - layout.minimize.loc.x;
    let group = Rect::new(layout.minimize.loc, (width, layout.close.size.h).into());
    canvas.lower_corners_outline(group, 4, canvas.palette.outline);
}

#[derive(Clone, Copy)]
pub struct ButtonState {
    pub is_pressed: bool,
    pub is_hovered: bool,
    pub is_active: bool,
}

/// Draws the area behind a title bar button and returns the color of its mark.
pub fn draw_title_button(canvas: &mut Canvas, button: Rect, part: FramePart, state: ButtonState, text: Color) -> Color {
    let palette = canvas.palette;
    let is_close = part == FramePart::Close;
    let is_lit = state.is_hovered || state.is_pressed;
    match canvas.theme.look {
        Look::Classic => {
            canvas.panel(button, if state.is_pressed { Edge::Pressed } else { Edge::Raised });
            if text == palette.disabled_text { text } else { palette.face_text }
        }
        Look::Seven => {
            draw_aero_button(canvas, button, part, state);
            if is_close && (state.is_active || is_lit) {
                CLOSE_TEXT
            } else {
                text
            }
        }
        Look::Eight if is_close && (state.is_active || is_lit) => {
            let color = match (state.is_pressed, state.is_hovered) {
                (true, _) => Color(0x993D3D),
                (_, true) => Color(0xE04343),
                _ => Color(0xC75050),
            };
            canvas.fill(button, color);
            CLOSE_TEXT
        }
        Look::Eight if is_lit => {
            canvas.fill(button, if state.is_pressed { Color(0x3D6099) } else { Color(0x3665B3) });
            CLOSE_TEXT
        }
        Look::Cinnamon if is_lit => {
            let (fill, mark) = if is_close {
                (CLOSE_COLOR, CLOSE_TEXT)
            } else {
                (palette.hover, palette.hover_text)
            };
            canvas.round_fill(button, button.size.h / 2, fill);
            mark
        }
        _ if is_lit && is_close => {
            canvas.fill(button, CLOSE_COLOR);
            CLOSE_TEXT
        }
        _ if is_lit => {
            canvas.fill(button, palette.hover);
            palette.hover_text
        }
        _ => text,
    }
}

/// Colors with their opacity at the top, the middle and the bottom of a glass button.
type GlassColors = ((Color, u8), (Color, u8), (Color, u8));

/// Draws one button of a glass title bar, with a bright upper half and a glow when it is in use.
fn draw_aero_button(canvas: &mut Canvas, button: Rect, part: FramePart, state: ButtonState) {
    const LIGHT: Color = Color(0xFFFFFF);
    let face = inset(button, 1);
    let is_lit = state.is_hovered || state.is_pressed;
    let half = face.size.h / 2;
    let upper = Rect::new(face.loc, (face.size.w, half).into());
    let lower = Rect::new(face.loc + Point::from((0, half)), (face.size.w, face.size.h - half).into());
    let (top, middle, bottom): GlassColors = match (part == FramePart::Close, is_lit) {
        (true, true) => ((Color(0xFBB4A6), 255), (Color(0xE8452A), 255), (Color(0xF4863B), 255)),
        (true, false) if state.is_active => ((Color(0xE3A599), 235), (Color(0xC0402C), 235), (Color(0xCF6450), 235)),
        (false, true) => ((Color(0xCBE7FB), 235), (Color(0x4A9FD8), 235), (Color(0x8FE0FA), 235)),
        _ => ((LIGHT, 130), (LIGHT, 40), (LIGHT, 80)),
    };
    let shine = if part == FramePart::Close && is_lit {
        Color(0xF0705A)
    } else {
        top.0
    };
    canvas.gradient(upper, 0, top, (shine, middle.1.saturating_sub(20).max(60)));
    canvas.gradient(lower, 0, middle, bottom);
    if state.is_pressed {
        canvas.tint(face, 0, Color(0x000000), 70);
    }
    let edge = Rect::new(button.loc, (1, button.size.h - 1).into());
    canvas.tint(edge, 0, canvas.palette.outline, 160);
}

/// Returns a centered area for a mark. Pressed classic marks move down and right.
fn mark_area(button: Rect, (width, height): (i32, i32), shift: i32) -> Rect {
    let corner = (
        button.loc.x + (button.size.w - width) / 2 + shift,
        button.loc.y + (button.size.h - height) / 2 + shift,
    );
    Rect::new(corner.into(), (width, height).into())
}

fn draw_minimize_mark(canvas: &mut Canvas, button: Rect, shift: i32, color: Color) {
    match canvas.theme.look {
        Look::Classic => {
            let mark = button.loc + Point::from((5 + shift, 11 + shift));
            canvas.fill(Rect::new(mark, (7, 2).into()), color);
        }
        Look::Seven => draw_outlined(
            canvas,
            Rect::new(mark_area(button, (11, 11), 0).loc + Point::from((0, 7)), (11, 3).into()),
            color,
        ),
        Look::Eight => canvas.fill(
            Rect::new(mark_area(button, (10, 10), 0).loc + Point::from((0, 7)), (10, 2).into()),
            color,
        ),
        Look::Ten | Look::Eleven => canvas.fill(mark_area(button, (10, 1), 0), color),
        Look::Cinnamon => canvas.fill(mark_area(button, (8, 2), 0), color),
    }
}

/// Draws a white mark with a dark outline so it can be seen on any glass.
fn draw_outlined(canvas: &mut Canvas, area: Rect, color: Color) {
    canvas.tint(inset(area, -1), 1, Color(0x2B3A4A), 170);
    canvas.fill(area, if color == CLOSE_TEXT { color } else { Color(0xF4F7FA) });
}

fn draw_maximize_mark(canvas: &mut Canvas, button: Rect, shift: i32, color: Color) {
    let area = mark_area(button, (10, 10), shift);
    draw_small_window(canvas, area, color);
}

fn draw_restore_mark(canvas: &mut Canvas, button: Rect, shift: i32, color: Color) {
    let area = mark_area(button, (10, 10), shift);
    let front = Rect::new(area.loc + Point::from((0, 2)), (8, 8).into());
    if canvas.theme.look == Look::Seven {
        draw_small_window(canvas, Rect::new(area.loc + Point::from((3, 0)), (8, 7).into()), color);
        draw_small_window(canvas, Rect::new(area.loc + Point::from((0, 3)), (8, 7).into()), color);
        return;
    }
    if canvas.theme.look == Look::Eleven {
        let back = Rect::new(area.loc + Point::from((2, 0)), (8, 8).into());
        canvas.outline(back, 2, color);
        canvas.clear(front);
        canvas.glass(front, title_color(canvas, true), u8::MAX);
        canvas.outline(front, 1, color);
        return;
    }
    canvas.fill(Rect::new(area.loc + Point::from((2, 0)), (8, 1).into()), color);
    canvas.fill(Rect::new(area.loc + Point::from((9, 0)), (1, 8).into()), color);
    draw_small_window(canvas, front, color);
}

fn draw_small_window(canvas: &mut Canvas, area: Rect, color: Color) {
    match canvas.theme.look {
        Look::Seven => {
            let mark = if color == CLOSE_TEXT { color } else { Color(0xF4F7FA) };
            canvas.outline_faint(inset(area, -1), 1, Color(0x2B3A4A), 170);
            canvas.outline(area, 0, mark);
            canvas.outline(inset(area, 1), 0, mark);
            canvas.outline_faint(inset(area, 2), 0, Color(0x2B3A4A), 170);
        }
        Look::Eleven => canvas.outline(area, 2, color),
        Look::Eight => {
            canvas.outline(area, 0, color);
            canvas.fill(Rect::new(area.loc, (area.size.w, 2).into()), color);
        }
        Look::Classic => {
            canvas.outline(area, 0, color);
            canvas.fill(Rect::new(area.loc, (area.size.w, 2).into()), color);
        }
        Look::Ten => canvas.outline(area, 0, color),
        Look::Cinnamon => {
            canvas.outline(area, 1, color);
            canvas.outline(inset(area, 1), 0, color);
        }
    }
}

/// Draws the cross that closes something in the middle of an area.
pub fn draw_cross(canvas: &mut Canvas, button: Rect, shift: i32, color: Color) {
    const SIZE_PX: i32 = 9;
    let origin = mark_area(button, (SIZE_PX, SIZE_PX), shift).loc;
    if canvas.theme.look == Look::Classic {
        for step in 0..SIZE_PX {
            canvas.fill(Rect::new(origin + Point::from((step, step)), (2, 1).into()), color);
            canvas.fill(Rect::new(origin + Point::from((SIZE_PX - 1 - step, step)), (2, 1).into()), color);
        }
        return;
    }
    let (left, top) = (f64::from(origin.x), f64::from(origin.y));
    let (right, bottom) = (left + f64::from(SIZE_PX), top + f64::from(SIZE_PX));
    let strokes: &[(f64, Color)] = match canvas.theme.look {
        Look::Seven => &[(4.0, Color(0x5A2A24)), (2.2, CLOSE_TEXT)],
        Look::Eight => &[(1.8, color)],
        Look::Cinnamon => &[(1.6, color)],
        _ => &[(1.0, color)],
    };
    for (thickness, color) in strokes {
        canvas.line((left, top), (right, bottom), *thickness, *color);
        canvas.line((right, top), (left, bottom), *thickness, *color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeKind;

    const CLASSIC: Theme = Theme {
        look: Look::Classic,
        kind: ThemeKind::Light,
    };

    fn content() -> Rect {
        Rect::new((104, 126).into(), (400, 300).into())
    }

    #[test]
    fn frame_and_content_sizes_convert_both_ways() {
        let outer = Extents::normal(CLASSIC).around(content());
        assert_eq!(outer, Rect::new((100, 100).into(), (408, 330).into()));
        assert_eq!(Extents::normal(CLASSIC).within(outer), content());
    }

    #[test]
    fn finds_buttons_title_and_borders() {
        let at = |x: f64, y: f64| part_at(content(), CLASSIC, false, true, (x, y).into());
        assert_eq!(at(495.0, 115.0), Some(FramePart::Close));
        assert_eq!(at(300.0, 115.0), Some(FramePart::Title));
        assert_eq!(at(300.0, 250.0), None);
        assert_eq!(
            at(101.0, 250.0),
            Some(FramePart::Border(Sides {
                left: true,
                ..Sides::default()
            }))
        );
        assert_eq!(
            at(507.0, 428.0),
            Some(FramePart::Border(Sides {
                right: true,
                bottom: true,
                ..Sides::default()
            }))
        );
        assert_eq!(at(60.0, 250.0), None);
    }

    #[test]
    fn corners_are_easy_to_grab() {
        let part = part_at(content(), CLASSIC, false, true, (112.0, 101.0).into());
        assert_eq!(
            part,
            Some(FramePart::Border(Sides {
                left: true,
                top: true,
                ..Sides::default()
            }))
        );
    }

    #[test]
    fn fixed_size_windows_have_no_resize_borders() {
        assert_eq!(
            part_at(content(), CLASSIC, false, false, (101.0, 250.0).into()),
            Some(FramePart::Title)
        );
    }
}
