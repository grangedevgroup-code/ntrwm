//! Window borders and title bars.

use smithay::{
    backend::renderer::{ImportMem, Renderer, element::memory::MemoryRenderBufferRenderElement},
    utils::{Logical, Point},
};

use super::{
    canvas::{Canvas, Edge, Rect, TextStyle, scaled},
    panel::{Painter, Panel},
    theme::{Color, metrics},
};

const BORDER_PX: i32 = metrics::FRAME_BORDER_PX;
const TITLE_PX: i32 = metrics::TITLE_BAR_PX;
/// Invisible space around a window that still resizes it.
const GRAB_MARGIN_PX: i32 = 4;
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
    pub const NORMAL: Self = Self {
        left: BORDER_PX,
        right: BORDER_PX,
        top: BORDER_PX + TITLE_PX,
        bottom: BORDER_PX,
    };
    pub const MAXIMIZED: Self = Self {
        left: 0,
        right: 0,
        top: TITLE_PX,
        bottom: 0,
    };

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
}

/// A frame is four strips so that large windows do not need large pictures.
#[derive(Default)]
pub struct Frame {
    strips: [Panel<FrameModel>; 4],
}

impl Frame {
    /// Paints the strips that changed. Returns whether any did.
    pub fn show(&mut self, painter: &Painter, content: Rect, scale: f64, model: &FrameModel) -> bool {
        let extents = if model.is_maximized { Extents::MAXIMIZED } else { Extents::NORMAL };
        let outer = extents.around(content);
        let mut has_changed = false;
        for (index, strip) in strips(outer, extents).into_iter().enumerate() {
            let Some(strip) = strip else {
                has_changed |= self.strips[index].hide();
                continue;
            };
            let is_title = index == 0;
            let shown = if is_title { model.clone() } else { border_model(model) };
            has_changed |= self.strips[index].show(painter, strip, scale, shown, |canvas, model| {
                canvas.fill(strip, canvas.palette.face);
                if !model.is_maximized {
                    canvas.edge(outer, Edge::RaisedWindow);
                }
                if is_title {
                    draw_title(canvas, painter, outer, model);
                }
            });
        }
        has_changed
    }

    pub fn hide(&mut self) {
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
        is_active: false,
        is_maximized: model.is_maximized,
        can_maximize: false,
        pressed: None,
    }
}

/// Returns the top, left, right and bottom strips.
fn strips(outer: Rect, extents: Extents) -> [Option<Rect>; 4] {
    let inner = extents.within(outer);
    let strip =
        |x: i32, y: i32, width: i32, height: i32| (width > 0 && height > 0).then(|| Rect::new((x, y).into(), (width, height).into()));
    [
        strip(outer.loc.x, outer.loc.y, outer.size.w, extents.top),
        strip(outer.loc.x, inner.loc.y, extents.left, inner.size.h),
        strip(inner.loc.x + inner.size.w, inner.loc.y, extents.right, inner.size.h),
        strip(outer.loc.x, inner.loc.y + inner.size.h, outer.size.w, extents.bottom),
    ]
}

struct TitleLayout {
    bar: Rect,
    icon: Rect,
    minimize: Rect,
    maximize: Rect,
    close: Rect,
}

fn title_layout(outer: Rect, is_maximized: bool) -> TitleLayout {
    let border = if is_maximized { 0 } else { BORDER_PX };
    let bar = Rect::new(
        outer.loc + Point::from((border, border)),
        (outer.size.w - 2 * border, TITLE_PX).into(),
    );
    let (width, height) = (metrics::TITLE_BUTTON_WIDTH_PX, metrics::TITLE_BUTTON_HEIGHT_PX);
    let margin = (TITLE_PX - height) / 2;
    let button = |from_right: i32| {
        let x = bar.loc.x + bar.size.w - margin - from_right - width;
        Rect::new((x, bar.loc.y + margin).into(), (width, height).into())
    };
    TitleLayout {
        bar,
        icon: Rect::new(
            bar.loc + Point::from((3, 3)),
            (metrics::SMALL_ICON_PX, metrics::SMALL_ICON_PX).into(),
        ),
        close: button(0),
        maximize: button(width + 2),
        minimize: button(2 * width + 2),
    }
}

/// Finds the part of a frame at a position. The position may be slightly outside the frame.
pub fn part_at(content: Rect, is_maximized: bool, can_resize: bool, position: Point<f64, Logical>) -> Option<FramePart> {
    let extents = if is_maximized { Extents::MAXIMIZED } else { Extents::NORMAL };
    let outer = extents.around(content);
    let margin = if can_resize { GRAB_MARGIN_PX } else { 0 };
    let reach = Rect::new(
        outer.loc - Point::from((margin, margin)),
        (outer.size.w + 2 * margin, outer.size.h + 2 * margin).into(),
    );
    if !reach.to_f64().contains(position) {
        return None;
    }
    let layout = title_layout(outer, is_maximized);
    let is_in = |rect: Rect| rect.to_f64().contains(position);
    match () {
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
    let on_left = x < BORDER_PX;
    let on_right = x >= outer.size.w - BORDER_PX;
    let on_top = y < BORDER_PX;
    let on_bottom = y >= outer.size.h - BORDER_PX;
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
    let layout = title_layout(outer, model.is_maximized);
    let (background, text) = if model.is_active {
        (palette.active_title, palette.active_title_text)
    } else {
        (palette.inactive_title, palette.inactive_title_text)
    };
    canvas.fill(layout.bar, background);
    let icon = painter.icons.application(&model.icon, scaled(metrics::SMALL_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, layout.icon.loc);
    let label_x = layout.icon.loc.x + layout.icon.size.w + 4;
    let label = Rect::new(
        (label_x, layout.bar.loc.y).into(),
        ((layout.minimize.loc.x - label_x - 4).max(0), TITLE_PX).into(),
    );
    canvas.text(&model.title, label, TextStyle::new(text).bold());

    for (part, button) in [
        (FramePart::Minimize, layout.minimize),
        (FramePart::Maximize, layout.maximize),
        (FramePart::Close, layout.close),
    ] {
        let is_pressed = model.pressed == Some(part);
        canvas.panel(button, if is_pressed { Edge::Pressed } else { Edge::Raised });
        match part {
            FramePart::Minimize => draw_minimize_mark(canvas, button, is_pressed),
            FramePart::Maximize if model.is_maximized => draw_restore_mark(canvas, button, is_pressed),
            FramePart::Maximize => draw_maximize_mark(canvas, button, is_pressed, model.can_maximize),
            _ => draw_close_mark(canvas, button, is_pressed),
        }
    }
}

/// Returns where a button mark starts. Pressed marks move down and right by one pixel.
fn mark_origin(button: Rect, offset: (i32, i32), is_pressed: bool) -> Point<i32, Logical> {
    let shift = i32::from(is_pressed);
    button.loc + Point::from((offset.0 + shift, offset.1 + shift))
}

fn draw_minimize_mark(canvas: &mut Canvas, button: Rect, is_pressed: bool) {
    let origin = mark_origin(button, (5, 11), is_pressed);
    canvas.fill(Rect::new(origin, (7, 2).into()), canvas.palette.face_text);
}

fn draw_maximize_mark(canvas: &mut Canvas, button: Rect, is_pressed: bool, is_enabled: bool) {
    let palette = canvas.palette;
    let color = if is_enabled { palette.face_text } else { palette.disabled_text };
    draw_small_window(canvas, mark_origin(button, (4, 3), is_pressed), (10, 10), color);
}

fn draw_restore_mark(canvas: &mut Canvas, button: Rect, is_pressed: bool) {
    let (color, face) = (canvas.palette.face_text, canvas.palette.face);
    draw_small_window(canvas, mark_origin(button, (6, 3), is_pressed), (8, 7), color);
    let front = mark_origin(button, (4, 6), is_pressed);
    canvas.fill(Rect::new(front, (8, 7).into()), face);
    draw_small_window(canvas, front, (8, 7), color);
}

fn draw_small_window(canvas: &mut Canvas, origin: Point<i32, Logical>, (width, height): (i32, i32), color: Color) {
    let (x, y) = (origin.x, origin.y);
    canvas.fill(Rect::new((x, y).into(), (width, 2).into()), color);
    canvas.fill(Rect::new((x, y).into(), (1, height).into()), color);
    canvas.fill(Rect::new((x + width - 1, y).into(), (1, height).into()), color);
    canvas.fill(Rect::new((x, y + height - 1).into(), (width, 1).into()), color);
}

pub fn draw_close_mark(canvas: &mut Canvas, button: Rect, is_pressed: bool) {
    const SIZE_PX: i32 = 8;
    let color = canvas.palette.face_text;
    let origin = mark_origin(button, (5, 4), is_pressed);
    for step in 0..SIZE_PX {
        canvas.fill(Rect::new(origin + Point::from((step, step)), (2, 1).into()), color);
        canvas.fill(Rect::new(origin + Point::from((SIZE_PX - 1 - step, step)), (2, 1).into()), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content() -> Rect {
        Rect::new((104, 126).into(), (400, 300).into())
    }

    #[test]
    fn frame_and_content_sizes_convert_both_ways() {
        let outer = Extents::NORMAL.around(content());
        assert_eq!(outer, Rect::new((100, 100).into(), (408, 330).into()));
        assert_eq!(Extents::NORMAL.within(outer), content());
    }

    #[test]
    fn finds_buttons_title_and_borders() {
        let at = |x: f64, y: f64| part_at(content(), false, true, (x, y).into());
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
        let part = part_at(content(), false, true, (112.0, 101.0).into());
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
        assert_eq!(part_at(content(), false, false, (101.0, 250.0).into()), Some(FramePart::Title));
    }
}
