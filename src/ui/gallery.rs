//! Small live pictures of windows, for Alt+Tab, the taskbar and Task View.

use smithay::utils::{Logical, Point, Size};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, inset, scaled},
    frame::draw_cross,
    menu::keep_inside,
    panel::{Painter, Panel, Surface},
    theme::{Color, Look, metrics},
};
use crate::action::WindowId;

const CLASSIC_CELL_PX: i32 = 44;
const CLASSIC_COLUMNS: usize = 8;
const CLASSIC_MIN_WIDTH_PX: i32 = 320;
const CLASSIC_LABEL_PX: i32 = 24;
const PADDING_PX: i32 = 12;
const CELL_PADDING_PX: i32 = 8;
const TITLE_PX: i32 = 26;
const CLOSE_PX: i32 = 24;
const MIN_PICTURE_WIDTH_PX: i32 = 120;
const CLOSE_RED: Color = Color(0xC42B1C);
const WHITE: Color = Color(0xFFFFFF);
const BLACK: Color = Color(0x000000);
/// Darkness of the screen behind Task View.
const OVERVIEW_OPACITY: u8 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryKind {
    /// Shown while Alt+Tab is held.
    Switcher,
    /// Every window on the whole screen.
    Overview,
    /// One window above its taskbar button.
    Preview,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GalleryEntry {
    pub window: WindowId,
    pub title: String,
    pub icon: String,
    pub size: Size<i32, Logical>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryPart {
    Window(WindowId),
    Close(WindowId),
    Background,
}

#[derive(Clone, Debug, PartialEq)]
struct GalleryModel {
    entries: Vec<GalleryEntry>,
    selected: usize,
    hovered: Option<GalleryPart>,
}

struct Cell {
    area: Rect,
    picture: Rect,
    window: WindowId,
}

pub struct Gallery {
    kind: GalleryKind,
    model: GalleryModel,
    panel: Panel<GalleryModel>,
    cells: Vec<Cell>,
    /// The taskbar button a preview belongs to.
    anchor: Rect,
}

/// Returns the size of a picture that has a fixed height and the shape of its window.
fn picture_size(window: Size<i32, Logical>, height: i32) -> Size<i32, Logical> {
    let width = height * window.w.max(1) / window.h.max(1);
    (width.clamp(MIN_PICTURE_WIDTH_PX, height * 2), height).into()
}

/// Returns the largest area with the shape of a window that fits a place.
fn fit(window: Size<i32, Logical>, place: Rect) -> Rect {
    let (width, height) = (f64::from(window.w.max(1)), f64::from(window.h.max(1)));
    let factor = (f64::from(place.size.w) / width).min(f64::from(place.size.h) / height).min(1.0);
    let size = Size::from(((width * factor) as i32, (height * factor) as i32));
    let margin = Point::from(((place.size.w - size.w) / 2, (place.size.h - size.h) / 2));
    Rect::new(place.loc + margin, size)
}

/// Splits cells into rows that are not wider than the room.
fn rows_of(entries: &[GalleryEntry], height: i32, room: i32) -> Vec<Vec<Size<i32, Logical>>> {
    let mut rows: Vec<Vec<Size<i32, Logical>>> = vec![Vec::new()];
    let mut used = 0;
    for entry in entries {
        let mut size = picture_size(entry.size, height);
        size.w += 2 * CELL_PADDING_PX;
        size.h += 2 * CELL_PADDING_PX + TITLE_PX;
        if used + size.w > room && used > 0 {
            rows.push(Vec::new());
            used = 0;
        }
        used += size.w;
        if let Some(row) = rows.last_mut() {
            row.push(size);
        }
    }
    rows
}

impl Gallery {
    pub fn new(kind: GalleryKind, entries: Vec<GalleryEntry>) -> Self {
        let surface = match kind {
            GalleryKind::Overview => Surface::Screen,
            GalleryKind::Switcher | GalleryKind::Preview => Surface::Flyout,
        };
        Self {
            kind,
            model: GalleryModel {
                entries,
                selected: 0,
                hovered: None,
            },
            panel: Panel::new(surface),
            cells: Vec::new(),
            anchor: Rect::default(),
        }
    }

    pub fn above(mut self, anchor: Rect) -> Self {
        self.anchor = anchor;
        self
    }

    pub fn kind(&self) -> GalleryKind {
        self.kind
    }

    pub fn step(&mut self, forward: bool) {
        let count = self.model.entries.len();
        if count > 0 {
            let distance = if forward { 1 } else { count - 1 };
            self.model.selected = (self.model.selected + distance) % count;
        }
    }

    pub fn selected(&self) -> Option<WindowId> {
        self.model.entries.get(self.model.selected).map(|entry| entry.window)
    }

    pub fn remove(&mut self, window: WindowId) {
        self.model.entries.retain(|entry| entry.window != window);
        self.model.selected = self.model.selected.min(self.model.entries.len().saturating_sub(1));
    }

    pub fn is_empty(&self) -> bool {
        self.model.entries.is_empty()
    }

    pub fn hover(&mut self, part: Option<GalleryPart>) -> bool {
        let has_changed = self.model.hovered != part;
        self.model.hovered = part;
        has_changed
    }

    /// Returns what is at a position. The way from the taskbar button to its preview counts as the preview.
    pub fn part_at(&self, position: Point<f64, Logical>) -> Option<GalleryPart> {
        let rect = self.panel.rect()?;
        let is_on_the_way = self.kind == GalleryKind::Preview
            && rect.merge(self.anchor).to_f64().contains(position)
            && !self.anchor.to_f64().contains(position);
        if !rect.to_f64().contains(position) && !is_on_the_way {
            return None;
        }
        let Some(cell) = self.cells.iter().find(|cell| cell.area.to_f64().contains(position)) else {
            return Some(GalleryPart::Background);
        };
        let has_close = self.kind != GalleryKind::Switcher;
        if has_close && close_area(cell.area).to_f64().contains(position) {
            return Some(GalleryPart::Close(cell.window));
        }
        Some(GalleryPart::Window(cell.window))
    }

    /// Returns the windows to draw on top of the panel and where they go.
    pub fn pictures(&self) -> impl Iterator<Item = (WindowId, Rect)> {
        let cells = self.cells.iter().filter(|cell| cell.picture.size.w > 0);
        cells.map(|cell| (cell.window, cell.picture))
    }

    pub fn panel(&self) -> &Panel<impl PartialEq + use<>> {
        &self.panel
    }

    pub fn repaint(&mut self, painter: &Painter, screen: Rect, work_area: Rect, scale: f64) -> bool {
        if self.kind == GalleryKind::Switcher && painter.theme.look == Look::Classic {
            return self.repaint_classic(painter, screen, scale);
        }
        let rect = match self.kind {
            GalleryKind::Overview => self.arrange_overview(screen, work_area),
            GalleryKind::Switcher => self.arrange_switcher(screen),
            GalleryKind::Preview => self.arrange_preview(work_area),
        };
        let (kind, cells) = (self.kind, &self.cells);
        self.panel.show(painter, rect, scale, self.model.clone(), |canvas, model| {
            let is_overview = kind == GalleryKind::Overview;
            if is_overview {
                canvas.tint(rect, 0, BLACK, OVERVIEW_OPACITY);
            } else {
                canvas.glass_panel(rect);
            }
            if model.entries.is_empty() {
                let style = TextStyle::new(WHITE).aligned(Align::Center).sized(18.0);
                canvas.text("No windows are open", rect, style);
            }
            for (index, (cell, entry)) in cells.iter().zip(&model.entries).enumerate() {
                let is_selected = kind != GalleryKind::Preview && index == model.selected;
                draw_cell(canvas, painter, cell, entry, kind, is_selected, model.hovered);
            }
        })
    }

    /// Places centered rows of cells and returns the size they need.
    fn place_rows(&mut self, rows: &[Vec<Size<i32, Logical>>], area: Rect) {
        self.cells.clear();
        let total: i32 = rows.iter().filter_map(|row| row.first()).map(|size| size.h).sum();
        let mut y = area.loc.y + (area.size.h - total) / 2;
        let mut entries = self.model.entries.iter();
        for row in rows {
            let width: i32 = row.iter().map(|size| size.w).sum();
            let mut x = area.loc.x + (area.size.w - width) / 2;
            for (size, entry) in row.iter().zip(entries.by_ref()) {
                let area = Rect::new((x, y).into(), *size);
                let place = Rect::new(
                    area.loc + Point::from((CELL_PADDING_PX, CELL_PADDING_PX + TITLE_PX)),
                    (size.w - 2 * CELL_PADDING_PX, size.h - 2 * CELL_PADDING_PX - TITLE_PX).into(),
                );
                self.cells.push(Cell {
                    area,
                    picture: fit(entry.size, place),
                    window: entry.window,
                });
                x += size.w;
            }
            y += row.first().map_or(0, |size| size.h);
        }
    }

    fn arrange_overview(&mut self, screen: Rect, work_area: Rect) -> Rect {
        const HEIGHTS_PX: [i32; 7] = [400, 320, 260, 210, 160, 120, 90];
        const MARGIN_PX: i32 = 40;
        let room = inset(work_area, MARGIN_PX);
        let height_of = |rows: &[Vec<Size<i32, Logical>>]| -> i32 { rows.iter().filter_map(|row| row.first()).map(|size| size.h).sum() };
        let choices = HEIGHTS_PX.map(|height| rows_of(&self.model.entries, height, room.size.w));
        let fitting = choices.iter().find(|rows| height_of(rows) <= room.size.h);
        let rows = fitting.or(choices.last()).cloned().unwrap_or_default();
        self.place_rows(&rows, room);
        screen
    }

    fn arrange_switcher(&mut self, screen: Rect) -> Rect {
        const PICTURE_PX: i32 = 130;
        let rows = rows_of(&self.model.entries, PICTURE_PX, screen.size.w * 4 / 5);
        let width = rows.iter().map(|row| row.iter().map(|size| size.w).sum::<i32>()).max().unwrap_or(0);
        let height: i32 = rows.iter().filter_map(|row| row.first()).map(|size| size.h).sum();
        let size = Size::from((width + 2 * PADDING_PX, height + 2 * PADDING_PX));
        let margin = Point::from(((screen.size.w - size.w) / 2, (screen.size.h - size.h) / 2));
        let rect = Rect::new(screen.loc + margin, size);
        self.place_rows(&rows, rect);
        rect
    }

    fn arrange_preview(&mut self, work_area: Rect) -> Rect {
        const PICTURE_PX: i32 = 120;
        const GAP_PX: i32 = 8;
        let rows = rows_of(&self.model.entries, PICTURE_PX, work_area.size.w);
        let size = rows.first().and_then(|row| row.first()).copied().unwrap_or_default();
        let middle = self.anchor.loc + Point::from((self.anchor.size.w / 2, self.anchor.size.h / 2));
        let corner = Point::from((middle.x - size.w / 2, middle.y - size.h / 2));
        let rect = keep_inside(Rect::new(corner, size), inset(work_area, GAP_PX));
        self.place_rows(&rows, rect);
        rect
    }

    /// Shows only icons and one title, as desktops of the nineties did.
    fn repaint_classic(&mut self, painter: &Painter, screen: Rect, scale: f64) -> bool {
        self.cells.clear();
        let count = self.model.entries.len();
        let columns = count.clamp(1, CLASSIC_COLUMNS) as i32;
        let rows = count.div_ceil(CLASSIC_COLUMNS).max(1) as i32;
        let width = (columns * CLASSIC_CELL_PX + 2 * PADDING_PX).max(CLASSIC_MIN_WIDTH_PX);
        let height = rows * CLASSIC_CELL_PX + 2 * PADDING_PX + CLASSIC_LABEL_PX + 6;
        let margin = Point::from(((screen.size.w - width) / 2, (screen.size.h - height) / 2));
        let rect = Rect::new(screen.loc + margin, (width, height).into());
        self.panel.show(painter, rect, scale, self.model.clone(), |canvas, model| {
            let palette = canvas.palette;
            canvas.flyout_panel(rect);
            let grid = rect.loc + Point::from(((rect.size.w - columns * CLASSIC_CELL_PX) / 2, PADDING_PX));
            for (index, entry) in model.entries.iter().enumerate() {
                let (column, row) = ((index % CLASSIC_COLUMNS) as i32, (index / CLASSIC_COLUMNS) as i32);
                let corner = grid + Point::from((column * CLASSIC_CELL_PX, row * CLASSIC_CELL_PX));
                let area = Rect::new(corner, (CLASSIC_CELL_PX, CLASSIC_CELL_PX).into());
                if index == model.selected {
                    canvas.fill(inset(area, 1), palette.selection);
                    canvas.fill(inset(area, 3), palette.face);
                }
                let icon = painter.icons.application(&entry.icon, scaled(metrics::LARGE_ICON_PX, canvas.scale));
                canvas.bitmap(&icon, inset(area, (CLASSIC_CELL_PX - metrics::LARGE_ICON_PX) / 2).loc);
            }
            let label = Rect::new(
                rect.loc + Point::from((PADDING_PX, rect.size.h - PADDING_PX - CLASSIC_LABEL_PX)),
                (rect.size.w - 2 * PADDING_PX, CLASSIC_LABEL_PX).into(),
            );
            canvas.edge(label, Edge::ThinSunken);
            let title = model.entries.get(model.selected).map_or("", |entry| entry.title.as_str());
            canvas.text(title, inset(label, 4), TextStyle::new(palette.face_text).aligned(Align::Center));
        })
    }
}

fn close_area(cell: Rect) -> Rect {
    let corner = cell.loc + Point::from((cell.size.w - CELL_PADDING_PX - CLOSE_PX, CELL_PADDING_PX - 2));
    Rect::new(corner, (CLOSE_PX, CLOSE_PX).into())
}

fn draw_cell(
    canvas: &mut Canvas,
    painter: &Painter,
    cell: &Cell,
    entry: &GalleryEntry,
    kind: GalleryKind,
    is_selected: bool,
    hovered: Option<GalleryPart>,
) {
    let is_overview = kind == GalleryKind::Overview;
    let is_on_glass = is_overview || canvas.theme.look == Look::Seven;
    let text = if is_on_glass { WHITE } else { canvas.palette.face_text };
    let is_hovered = matches!(hovered, Some(GalleryPart::Window(window) | GalleryPart::Close(window)) if window == cell.window);
    let corner_px = canvas.metrics.menu_corner_px;
    if is_hovered {
        canvas.tint(cell.area, corner_px, text, 28);
    }
    if is_selected {
        canvas.outline(cell.area, corner_px, text);
        canvas.outline(inset(cell.area, 1), corner_px - 1, text);
    }
    let title_row = cell.area.loc + Point::from((CELL_PADDING_PX, CELL_PADDING_PX - 2));
    let icon = painter.icons.application(&entry.icon, scaled(metrics::SMALL_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, title_row + Point::from((2, 4)));
    let has_close = kind != GalleryKind::Switcher && is_hovered;
    let end = if has_close { CLOSE_PX } else { 0 };
    let width = cell.area.size.w - 2 * CELL_PADDING_PX - CLOSE_PX - end;
    let title = Rect::new(title_row + Point::from((CLOSE_PX, 0)), (width.max(0), CLOSE_PX).into());
    canvas.text(&entry.title, title, TextStyle::new(text));
    if has_close {
        let button = close_area(cell.area);
        let is_close_lit = hovered == Some(GalleryPart::Close(cell.window));
        if is_close_lit {
            canvas.round_fill(button, canvas.metrics.control_corner_px, CLOSE_RED);
        }
        draw_cross(canvas, button, 0, if is_close_lit { WHITE } else { text });
    }
}
