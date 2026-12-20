//! The panel next to the tray with sound, network, Bluetooth, power and other quick settings.

use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, scaled},
    level::draw_track,
    panel::{Painter, Panel, Surface},
    scroll_bar::{self, ScrollBar, ScrollHit},
    taskbar::TaskbarSide,
    theme::{Color, Look, ThemeKind},
};
use crate::{
    action::{Action, Page},
    clock::{Day, Month},
};

const WIDTH_PX: i32 = 372;
const TAB_PX: i32 = 44;
const PADDING_PX: i32 = 14;
const MARGIN_PX: i32 = 8;
const CALENDAR_ROW_PX: i32 = 26;
const CALENDAR_TITLE_PX: i32 = 32;
/// Color of the date on a dark panel.
const LIGHT_BLUE: Color = Color(0x76B9ED);
const TILES_PER_ROW: i32 = 3;
const TILE_ROW_PX: i32 = 86;
const TILE_PX: i32 = 50;
const TILE_GAP_PX: i32 = 8;
const TILE_MORE_PX: i32 = 30;
const DAYS_PER_WEEK: i32 = 7;
const WEEKDAYS: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
const TABS: [(Page, &str); 7] = [
    (Page::Network, "wifi"),
    (Page::Bluetooth, "bluetooth"),
    (Page::Sound, "volume"),
    (Page::Display, "brightness"),
    (Page::Power, "battery"),
    (Page::Clipboard, "clipboard"),
    (Page::Notifications, "bell"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderKind {
    Speakers,
    Microphone,
    Brightness,
    NightLight,
}

/// A month with its marks.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarPage {
    pub month: Month,
    pub today: Day,
    pub selected: Day,
    /// Days that have events.
    pub marked: Vec<i32>,
}

impl CalendarPage {
    fn day(&self, day: i32) -> Day {
        Day {
            year: self.month.year,
            month: self.month.month,
            day,
        }
    }
}

/// A button that shows and changes one setting.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub icon: &'static str,
    pub label: String,
    pub is_on: bool,
    pub action: Action,
    /// The page with more choices for this setting.
    pub page: Option<Page>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Title(String),
    Note(String),
    Slider {
        kind: SliderKind,
        icon: &'static str,
        percent: i32,
        is_off: bool,
    },
    Switch {
        label: String,
        is_on: bool,
        action: Action,
    },
    Item {
        icon: &'static str,
        label: String,
        detail: String,
        is_marked: bool,
        action: Action,
        /// A second button at the end of the row.
        extra: Option<(&'static str, Action)>,
    },
    Button(String, Action),
    Calendar(CalendarPage),
    Tiles(Vec<Tile>),
    /// Title with an arrow back to the quick settings.
    Header(String),
    /// The time in large letters above the date.
    Clock {
        time: String,
        date: String,
    },
    /// Battery text and a button for all settings.
    Footer {
        icon: &'static str,
        label: String,
        action: Action,
    },
}

impl Row {
    fn height(&self) -> i32 {
        match self {
            Row::Title(_) => 34,
            Row::Tiles(tiles) => (tiles.len() as i32 + TILES_PER_ROW - 1) / TILES_PER_ROW * TILE_ROW_PX,
            Row::Header(_) => 40,
            Row::Clock { .. } => 76,
            Row::Footer { .. } => 44,
            Row::Note(_) => 28,
            Row::Slider { .. } => 44,
            Row::Switch { .. } => 40,
            Row::Item { detail, .. } if detail.is_empty() => 36,
            Row::Item { .. } => 48,
            Row::Button(..) => 40,
            Row::Calendar(page) => {
                let weeks = (page.month.first_column + page.month.day_count + DAYS_PER_WEEK - 1) / DAYS_PER_WEEK;
                CALENDAR_TITLE_PX + (weeks + 1) * CALENDAR_ROW_PX + 10
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlyoutPart {
    Tab(Page),
    Row(usize),
    Extra(usize),
    /// Row and number of a tile.
    Tile(usize, usize),
    TileMore(usize, usize),
    Back,
    /// Row of the calendar and a day.
    Day(usize, i32),
    EarlierMonth,
    LaterMonth,
    Slider(SliderKind),
    Mute(SliderKind),
    Background,
    ScrollBar,
}

#[derive(Clone, Debug, PartialEq)]
struct FlyoutModel {
    page: Page,
    rows: Vec<Row>,
    first: usize,
    hovered: Option<FlyoutPart>,
    /// Whether the pointer holds the thumb of the scroll bar.
    is_scrolling: bool,
}

pub struct Flyout {
    model: FlyoutModel,
    rect: Rect,
    parts: Vec<(Rect, FlyoutPart)>,
    rows: Vec<(Rect, usize)>,
    scroll_bar: Option<ScrollBar>,
    panel: Panel<FlyoutModel>,
    /// Height of the row of tabs, or zero for looks that have none.
    tab_px: i32,
    look: Look,
}

impl Flyout {
    pub fn new(page: Page) -> Self {
        Self {
            model: FlyoutModel {
                page,
                rows: Vec::new(),
                first: 0,
                hovered: None,
                is_scrolling: false,
            },
            rect: Rect::default(),
            parts: Vec::new(),
            rows: Vec::new(),
            scroll_bar: None,
            panel: Panel::new(Surface::Flyout),
            tab_px: TAB_PX,
            look: Look::default(),
        }
    }

    pub fn page(&self) -> Page {
        self.model.page
    }

    pub fn open_page(&mut self, page: Page) {
        self.model.page = page;
        self.model.first = 0;
        self.model.hovered = None;
    }

    /// Shows the newest state next to the tray.
    pub fn repaint(&mut self, painter: &Painter, rows: Vec<Row>, area: Rect, scale: f64) -> bool {
        self.model.rows = rows;
        self.look = painter.theme.look;
        self.tab_px = if has_tabs(self.look) { TAB_PX } else { 0 };
        let wanted: i32 = self.model.rows.iter().map(Row::height).sum::<i32>() + self.tab_px + 2 * PADDING_PX;
        let height = wanted.min(area.size.h - 2 * MARGIN_PX);
        let side = painter.taskbar_side;
        let x = match side {
            TaskbarSide::Left => area.loc.x + MARGIN_PX,
            _ => area.loc.x + area.size.w - WIDTH_PX - MARGIN_PX,
        };
        let y = match side {
            TaskbarSide::Top => area.loc.y + MARGIN_PX,
            _ => area.loc.y + area.size.h - height - MARGIN_PX,
        };
        let corner = (x, y);
        self.rect = Rect::new(corner.into(), (WIDTH_PX, height).into());
        self.arrange();
        let (rect, parts, shown, tab_px) = (self.rect, &self.parts, &self.rows, self.tab_px);
        let (scroll_bar, look) = (self.scroll_bar, self.look);
        self.panel.show(painter, rect, scale, self.model.clone(), |canvas, model| {
            canvas.flyout_panel(rect);
            for (area, part) in parts {
                if let FlyoutPart::Tab(page) = part {
                    draw_tab(canvas, painter, *area, *page, model);
                }
            }
            if tab_px > 0 {
                let line = Rect::new((rect.loc.x, rect.loc.y + tab_px).into(), (rect.size.w, 1).into());
                canvas.fill(line, canvas.palette.edge_shadow);
            }
            for (area, index) in shown {
                draw_row(canvas, painter, *area, &model.rows[*index], *index, model.hovered);
            }
            if let Some(bar) = scroll_bar {
                let is_hot = model.is_scrolling || model.hovered == Some(FlyoutPart::ScrollBar);
                bar.draw(canvas, look, is_hot);
            }
        })
    }

    /// Returns the first row that shows the last row at the bottom of the panel.
    fn last_first(&self) -> usize {
        let room = self.rect.size.h - self.tab_px - PADDING_PX;
        let mut used = 0;
        for (index, row) in self.model.rows.iter().enumerate().rev() {
            used += row.height();
            if used > room {
                return index + 1;
            }
        }
        0
    }

    fn arrange(&mut self) {
        let rect = self.rect;
        self.parts.clear();
        self.rows.clear();
        let last_first = self.last_first().min(self.model.rows.len().saturating_sub(1));
        self.model.first = self.model.first.min(last_first);
        let list_top = rect.loc.y + self.tab_px + 1;
        let list = Rect::new(
            (rect.loc.x, list_top).into(),
            (rect.size.w - 2, rect.loc.y + rect.size.h - list_top - 2).into(),
        );
        let shown = self.model.rows.len() - last_first;
        self.scroll_bar = ScrollBar::new(list, self.model.first, last_first, shown);
        let bar_px = match self.scroll_bar {
            Some(_) if matches!(self.look, Look::Classic | Look::Seven) => scroll_bar::WIDTH_PX,
            _ => 0,
        };
        let tab_width = WIDTH_PX / TABS.len() as i32;
        for (index, (page, _)) in TABS.iter().enumerate().filter(|_| self.tab_px > 0) {
            let corner = rect.loc + Point::from((index as i32 * tab_width, 0));
            self.parts
                .push((Rect::new(corner, (tab_width, TAB_PX).into()), FlyoutPart::Tab(*page)));
        }
        let (left, width) = (rect.loc.x + PADDING_PX, rect.size.w - 2 * PADDING_PX - bar_px);
        let mut y = rect.loc.y + self.tab_px + PADDING_PX;
        for (index, row) in self.model.rows.iter().enumerate().skip(self.model.first) {
            let height = row.height();
            if y + height > rect.loc.y + rect.size.h {
                break;
            }
            let area = Rect::new((left, y).into(), (width, height).into());
            self.rows.push((area, index));
            match row {
                Row::Slider { kind, .. } => {
                    self.parts.push((Rect::new(area.loc, (36, height).into()), FlyoutPart::Mute(*kind)));
                    let mut track = slider_track(area);
                    track.loc.y = area.loc.y;
                    track.size.h = height;
                    self.parts.push((track, FlyoutPart::Slider(*kind)));
                }
                Row::Item { extra, .. } => {
                    if extra.is_some() {
                        self.parts.push((extra_area(area), FlyoutPart::Extra(index)));
                    }
                    self.parts.push((area, FlyoutPart::Row(index)));
                }
                Row::Switch { .. } | Row::Button(..) => self.parts.push((area, FlyoutPart::Row(index))),
                Row::Tiles(tiles) => {
                    for (tile_index, tile) in tiles.iter().enumerate() {
                        let face = tile_area(area, tile_index);
                        if tile.page.is_some() {
                            self.parts.push((more_area(face), FlyoutPart::TileMore(index, tile_index)));
                        }
                        self.parts.push((face, FlyoutPart::Tile(index, tile_index)));
                    }
                }
                Row::Header(_) => self.parts.push((back_area(area), FlyoutPart::Back)),
                Row::Footer { .. } => self.parts.push((footer_button(area), FlyoutPart::Row(index))),
                Row::Calendar(page) => {
                    let (earlier, later) = month_arrows(area);
                    self.parts.push((earlier, FlyoutPart::EarlierMonth));
                    self.parts.push((later, FlyoutPart::LaterMonth));
                    let days = 1..=page.month.day_count;
                    self.parts
                        .extend(days.map(|day| (day_area(area, &page.month, day), FlyoutPart::Day(index, day))));
                }
                Row::Title(_) | Row::Note(_) | Row::Clock { .. } => {}
            }
            y += height;
        }
    }

    pub fn contains(&self, position: Point<f64, Logical>) -> bool {
        self.rect.to_f64().contains(position)
    }

    pub fn part_at(&self, position: Point<f64, Logical>) -> FlyoutPart {
        if self.scroll_bar.is_some_and(|bar| bar.rect.to_f64().contains(position)) {
            return FlyoutPart::ScrollBar;
        }
        let part = self.parts.iter().find(|(rect, _)| rect.to_f64().contains(position));
        part.map_or(FlyoutPart::Background, |(_, part)| *part)
    }

    /// Returns the level a slider has at a position.
    pub fn percent_at(&self, kind: SliderKind, position: Point<f64, Logical>) -> Option<i32> {
        let (track, _) = self.parts.iter().find(|(_, part)| *part == FlyoutPart::Slider(kind))?;
        let along = (position.x - f64::from(track.loc.x)) / f64::from(track.size.w);
        Some((along * 100.0).round().clamp(0.0, 100.0) as i32)
    }

    pub fn hover(&mut self, part: Option<FlyoutPart>) {
        self.model.hovered = part;
    }

    pub fn action(&self, part: FlyoutPart) -> Option<Action> {
        match part {
            FlyoutPart::Tab(page) => Some(Action::OpenPage(page)),
            FlyoutPart::Row(index) => match self.model.rows.get(index)? {
                Row::Switch { action, .. } | Row::Item { action, .. } | Row::Button(_, action) | Row::Footer { action, .. } => {
                    Some(action.clone())
                }
                _ => None,
            },
            FlyoutPart::Extra(index) => match self.model.rows.get(index)? {
                Row::Item {
                    extra: Some((_, action)), ..
                } => Some(action.clone()),
                _ => None,
            },
            FlyoutPart::Tile(row, index) => self.tile(row, index).map(|tile| tile.action.clone()),
            FlyoutPart::TileMore(row, index) => self.tile(row, index)?.page.map(Action::OpenPage),
            FlyoutPart::Day(row, day) => match self.model.rows.get(row)? {
                Row::Calendar(page) => Some(Action::SelectDay(page.day(day))),
                _ => None,
            },
            FlyoutPart::EarlierMonth => Some(Action::TurnMonth(-1)),
            FlyoutPart::LaterMonth => Some(Action::TurnMonth(1)),
            FlyoutPart::Back => Some(Action::OpenPage(Page::Quick)),
            FlyoutPart::Slider(_) | FlyoutPart::Mute(_) | FlyoutPart::Background | FlyoutPart::ScrollBar => None,
        }
    }

    fn tile(&self, row: usize, index: usize) -> Option<&Tile> {
        match self.model.rows.get(row)? {
            Row::Tiles(tiles) => tiles.get(index),
            _ => None,
        }
    }

    pub fn scroll(&mut self, rows: i32) {
        self.model.first = self.model.first.saturating_add_signed(rows as isize).min(self.last_first());
        self.arrange();
    }

    /// Answers a press on the scroll bar and returns where the thumb was grabbed.
    pub fn press_scroll_bar(&mut self, position: Point<f64, Logical>) -> Option<i32> {
        let bar = self.scroll_bar?;
        match bar.hit(position)? {
            ScrollHit::Up => self.scroll(-1),
            ScrollHit::Down => self.scroll(1),
            ScrollHit::PageUp => self.scroll(-bar.page_rows()),
            ScrollHit::PageDown => self.scroll(bar.page_rows()),
            ScrollHit::Thumb { grab_px } => {
                self.model.is_scrolling = true;
                return Some(grab_px);
            }
        }
        None
    }

    /// Scrolls so the top of the thumb follows the pointer.
    pub fn drag_thumb(&mut self, top_y: i32) {
        if let Some(bar) = self.scroll_bar {
            self.model.first = bar.first_for_thumb_at(top_y);
            self.arrange();
        }
    }

    pub fn release_thumb(&mut self) {
        self.model.is_scrolling = false;
    }

    /// Moves the highlight to the next or previous thing that can be pressed.
    pub fn step(&mut self, is_forward: bool) {
        let choices: Vec<FlyoutPart> = self.parts.iter().map(|(_, part)| *part).collect();
        let current = self
            .model
            .hovered
            .and_then(|hovered| choices.iter().position(|part| *part == hovered));
        let next = match current {
            Some(index) if is_forward && index + 1 == choices.len() => {
                self.scroll(1);
                index
            }
            Some(index) if is_forward => index + 1,
            Some(index) => index.saturating_sub(1),
            None if self.tab_px > 0 => TABS.len().min(choices.len().saturating_sub(1)),
            None => 0,
        };
        self.model.hovered = choices.get(next).copied();
    }

    pub fn hovered(&self) -> Option<FlyoutPart> {
        self.model.hovered
    }

    pub fn panel(&self) -> &Panel<impl PartialEq + use<>> {
        &self.panel
    }
}

/// Returns whether the panel of a look switches pages with a row of tabs.
pub fn has_tabs(look: Look) -> bool {
    !matches!(look, Look::Ten | Look::Eleven)
}

/// Returns the face of a tile inside its row.
fn tile_area(row: Rect, index: usize) -> Rect {
    let index = index as i32;
    let width = (row.size.w - (TILES_PER_ROW - 1) * TILE_GAP_PX) / TILES_PER_ROW;
    let corner = (
        row.loc.x + index % TILES_PER_ROW * (width + TILE_GAP_PX),
        row.loc.y + index / TILES_PER_ROW * TILE_ROW_PX,
    );
    Rect::new(corner.into(), (width, TILE_PX).into())
}

/// Returns the end of a tile that opens its page.
fn more_area(tile: Rect) -> Rect {
    let corner = tile.loc + Point::from((tile.size.w - TILE_MORE_PX, 0));
    Rect::new(corner, (TILE_MORE_PX, tile.size.h).into())
}

fn back_area(row: Rect) -> Rect {
    Rect::new(row.loc, (32, 32).into())
}

fn footer_button(row: Rect) -> Rect {
    Rect::new(row.loc + Point::from((row.size.w - 34, 8)), (34, 34).into())
}

fn slider_track(row: Rect) -> Rect {
    Rect::new(row.loc + Point::from((40, (row.size.h - 6) / 2)), (row.size.w - 96, 6).into())
}

fn extra_area(row: Rect) -> Rect {
    const WIDTH: i32 = 84;
    Rect::new(
        (row.loc.x + row.size.w - WIDTH - 4, row.loc.y + (row.size.h - 26) / 2).into(),
        (WIDTH, 26).into(),
    )
}

fn draw_tab(canvas: &mut Canvas, painter: &Painter, area: Rect, page: Page, model: &FlyoutModel) {
    let palette = canvas.palette;
    if model.hovered == Some(FlyoutPart::Tab(page)) {
        let lit = Rect::new(area.loc + Point::from((3, 4)), (area.size.w - 6, area.size.h - 9).into());
        canvas.round_fill(lit, canvas.metrics.control_corner_px, palette.edge_light);
    }
    let name = TABS.iter().find(|(tab, _)| *tab == page).map_or("settings", |(_, icon)| icon);
    let icon_px = scaled(20, canvas.scale);
    let icon = painter.icons.built_in(name, icon_px, palette.face_text);
    canvas.bitmap(&icon, area.loc + Point::from(((area.size.w - 20) / 2, 12)));
    if model.page == page {
        let mark = Rect::new((area.loc.x + 8, area.loc.y + area.size.h - 3).into(), (area.size.w - 16, 3).into());
        canvas.fill(mark, palette.selection);
    }
}

fn draw_row(canvas: &mut Canvas, painter: &Painter, area: Rect, row: &Row, index: usize, hovered: Option<FlyoutPart>) {
    let palette = canvas.palette;
    let is_hovered = hovered == Some(FlyoutPart::Row(index));
    let has_own_light = matches!(row, Row::Button(..) | Row::Footer { .. });
    let corner_px = canvas.metrics.control_corner_px;
    let mut text = palette.face_text;
    if is_hovered && !has_own_light {
        canvas.round_fill(area, corner_px, palette.hover);
        text = palette.hover_text;
    }
    match row {
        Row::Title(title) => canvas.text(title, area, TextStyle::new(text).bold()),
        Row::Note(note) => canvas.text(note, area, TextStyle::new(palette.disabled_text)),
        Row::Slider {
            kind,
            icon,
            percent,
            is_off,
        } => {
            if hovered == Some(FlyoutPart::Mute(*kind)) {
                let lit = Rect::new(area.loc + Point::from((0, 6)), (34, 32).into());
                canvas.round_fill(lit, corner_px, palette.edge_light);
            }
            let picture = painter.icons.built_in(icon, scaled(20, canvas.scale), text);
            canvas.bitmap(&picture, area.loc + Point::from((7, 12)));
            let track = slider_track(area);
            draw_track(canvas, track, *percent, *is_off);
            let x = track.loc.x + track.size.w * percent.clamp(&0, &100) / 100;
            draw_knob(canvas, (x, area.loc.y + area.size.h / 2).into());
            let label = Rect::new((area.loc.x + area.size.w - 48, area.loc.y).into(), (48, area.size.h).into());
            canvas.text(&format!("{percent}%"), label, TextStyle::new(text).aligned(Align::Right));
        }
        Row::Switch { label, is_on, .. } => {
            let place = Rect::new(area.loc + Point::from((8, 0)), (area.size.w - 64, area.size.h).into());
            canvas.text(label, place, TextStyle::new(text));
            draw_switch(canvas, (area.loc.x + area.size.w - 48, area.loc.y + 11).into(), *is_on);
        }
        Row::Item {
            icon,
            label,
            detail,
            is_marked,
            extra,
            ..
        } => {
            let picture = painter.icons.built_in(icon, scaled(20, canvas.scale), text);
            canvas.bitmap(&picture, area.loc + Point::from((8, (area.size.h - 20) / 2)));
            let end = if extra.is_some() { 100 } else { 28 };
            let width = area.size.w - 38 - end;
            let height = if detail.is_empty() { area.size.h } else { 20 };
            let top = if detail.is_empty() { 0 } else { 5 };
            canvas.text(
                label,
                Rect::new(area.loc + Point::from((38, top)), (width, height).into()),
                TextStyle::new(text),
            );
            if !detail.is_empty() {
                let line = Rect::new(area.loc + Point::from((38, 24)), (width, 18).into());
                let color = if is_hovered { text } else { palette.disabled_text };
                canvas.text(detail, line, TextStyle::new(color));
            }
            if let Some((name, _)) = extra {
                let button = extra_area(area);
                let is_lit = hovered == Some(FlyoutPart::Extra(index));
                canvas.panel(button, if is_lit { Edge::Pressed } else { Edge::Raised });
                canvas.text(name, button, TextStyle::new(palette.face_text).aligned(Align::Center));
            } else if *is_marked {
                let mark = area.loc + Point::from((area.size.w - 14, area.size.h / 2));
                canvas.check_mark(mark, text);
            }
        }
        Row::Button(label, _) => {
            let button = Rect::new(area.loc + Point::from((0, 6)), (area.size.w, 28).into());
            canvas.panel(button, if is_hovered { Edge::Pressed } else { Edge::Raised });
            canvas.text(label, button, TextStyle::new(text).aligned(Align::Center));
        }
        Row::Calendar(page) => draw_calendar(canvas, painter, area, page, hovered),
        Row::Tiles(tiles) => {
            for (tile_index, tile) in tiles.iter().enumerate() {
                draw_setting_tile(canvas, painter, tile, tile_area(area, tile_index), (index, tile_index), hovered);
            }
        }
        Row::Header(title) => {
            let back = back_area(area);
            if hovered == Some(FlyoutPart::Back) {
                canvas.round_fill(back, corner_px, palette.hover);
            }
            let arrow = painter.icons.built_in("back", scaled(16, canvas.scale), text);
            canvas.bitmap(&arrow, back.loc + Point::from((8, 8)));
            let label = Rect::new(back.loc + Point::from((42, 0)), (area.size.w - 42, back.size.h).into());
            canvas.text(title, label, TextStyle::new(text).bold().sized(14.0));
        }
        Row::Clock { time, date } => draw_clock(canvas, area, time, date),
        Row::Footer { icon, label, .. } => draw_footer(canvas, painter, area, (icon, label), is_hovered),
    }
}

/// Draws the time in large letters above the date.
fn draw_clock(canvas: &mut Canvas, area: Rect, time: &str, date: &str) {
    let text = canvas.palette.face_text;
    let palette = canvas.palette;
    let upper = Rect::new(area.loc, (area.size.w, 46).into());
    canvas.text(time, upper, TextStyle::new(text).light().sized(38.0));
    let lower = Rect::new(area.loc + Point::from((0, 48)), (area.size.w, 20).into());
    let color = match canvas.theme.kind {
        ThemeKind::Light => palette.selection,
        ThemeKind::Dark => LIGHT_BLUE,
    };
    canvas.text(date, lower, TextStyle::new(color));
}

fn draw_footer(canvas: &mut Canvas, painter: &Painter, area: Rect, (icon, label): (&'static str, &str), is_hovered: bool) {
    let palette = canvas.palette;
    let text = palette.face_text;
    let corner_px = canvas.metrics.control_corner_px;
    let line = Rect::new(area.loc + Point::from((-PADDING_PX, 2)), (area.size.w + 2 * PADDING_PX, 1).into());
    canvas.tint(line, 0, palette.flyout_outline, 160);
    let picture = painter.icons.built_in(icon, scaled(16, canvas.scale), text);
    let place = Rect::new(area.loc + Point::from((32, 8)), (area.size.w - 80, 34).into());
    if !label.is_empty() {
        canvas.bitmap(&picture, area.loc + Point::from((6, 17)));
        canvas.text(label, place, TextStyle::new(text));
    }
    let button = footer_button(area);
    if is_hovered {
        canvas.round_fill(button, corner_px, palette.hover);
    }
    let gear = painter.icons.built_in("gear", scaled(16, canvas.scale), text);
    canvas.bitmap(&gear, button.loc + Point::from((9, 9)));
}

fn draw_setting_tile(
    canvas: &mut Canvas,
    painter: &Painter,
    tile: &Tile,
    face: Rect,
    (row, index): (usize, usize),
    hovered: Option<FlyoutPart>,
) {
    const ICON_PX: i32 = 18;
    const LABEL_PX: i32 = 26;
    let palette = canvas.palette;
    let corner_px = canvas.metrics.control_corner_px;
    let (color, text) = if tile.is_on {
        (palette.selection, palette.selection_text)
    } else {
        (palette.tile, palette.face_text)
    };
    canvas.round_fill(face, corner_px, color);
    if corner_px > 0 && !tile.is_on {
        canvas.outline(face, corner_px, palette.flyout_outline);
    }
    if hovered == Some(FlyoutPart::Tile(row, index)) {
        canvas.tint(face, corner_px, text, 24);
    }
    let icon = painter.icons.built_in(tile.icon, scaled(ICON_PX, canvas.scale), text);
    let mut icon_room = face.size.w;
    if tile.page.is_some() {
        let more = more_area(face);
        if hovered == Some(FlyoutPart::TileMore(row, index)) {
            canvas.tint(more, corner_px, text, 40);
        }
        let line = Rect::new(more.loc, (1, more.size.h).into());
        canvas.tint(line, 0, text, 45);
        canvas.chevron(more.loc + Point::from((TILE_MORE_PX / 2, face.size.h / 2)), false, text);
        icon_room -= TILE_MORE_PX;
    }
    let corner = face.loc + Point::from(((icon_room - ICON_PX) / 2, (face.size.h - ICON_PX) / 2));
    canvas.bitmap(&icon, corner);
    let label = Rect::new(face.loc + Point::from((0, face.size.h)), (face.size.w, LABEL_PX).into());
    canvas.text(&tile.label, label, TextStyle::new(palette.face_text).aligned(Align::Center));
}

fn draw_switch(canvas: &mut Canvas, corner: Point<i32, Logical>, is_on: bool) {
    let palette = canvas.palette;
    let area = Rect::new(corner, (38, 18).into());
    let corner_px = if canvas.metrics.control_corner_px > 0 { 9 } else { 0 };
    canvas.round_fill(area, corner_px, if is_on { palette.selection } else { palette.field });
    canvas.outline(area, corner_px, if is_on { palette.selection } else { palette.outline });
    let x = if is_on { 23 } else { 5 };
    let color = if is_on { palette.selection_text } else { palette.face_text };
    let knob = Rect::new(corner + Point::from((x, 4)), (10, 10).into());
    canvas.round_fill(knob, if corner_px > 0 { 5 } else { 0 }, color);
}

/// Draws the handle of a slider around a point.
fn draw_knob(canvas: &mut Canvas, center: Point<i32, Logical>) {
    let palette = canvas.palette;
    if canvas.theme.look == Look::Eleven {
        let outer = Rect::new(center - Point::from((9, 9)), (18, 18).into());
        canvas.round_fill(outer, 9, palette.tile);
        canvas.outline(outer, 9, palette.flyout_outline);
        canvas.round_fill(Rect::new(center - Point::from((5, 5)), (10, 10).into()), 5, palette.selection);
        return;
    }
    let is_ten = canvas.theme.look == Look::Ten;
    let (width, height) = if is_ten { (8, 22) } else { (12, 18) };
    let knob = Rect::new(center - Point::from((width / 2, height / 2)), (width, height).into());
    let corner_px = if is_ten { width / 2 } else { canvas.metrics.control_corner_px };
    canvas.round_fill(knob, corner_px, if is_ten { palette.selection } else { palette.face_text });
}

/// Returns the cell of a calendar, where row zero has the names of the days.
fn calendar_cell(area: Rect, column: i32, row: i32) -> Rect {
    let width = area.size.w / DAYS_PER_WEEK;
    let corner = area.loc + Point::from((column * width, CALENDAR_TITLE_PX + row * CALENDAR_ROW_PX));
    Rect::new(corner, (width, CALENDAR_ROW_PX).into())
}

fn day_area(area: Rect, month: &Month, day: i32) -> Rect {
    let place = month.first_column + day - 1;
    calendar_cell(area, place % DAYS_PER_WEEK, 1 + place / DAYS_PER_WEEK)
}

/// Returns the buttons for the earlier and the later month.
fn month_arrows(area: Rect) -> (Rect, Rect) {
    const ARROW_PX: i32 = 28;
    let later = area.loc + Point::from((area.size.w - ARROW_PX, 0));
    let button = |corner| Rect::new(corner, (ARROW_PX, ARROW_PX).into());
    (button(later - Point::from((ARROW_PX + 4, 0))), button(later))
}

fn draw_calendar(canvas: &mut Canvas, painter: &Painter, area: Rect, page: &CalendarPage, hovered: Option<FlyoutPart>) {
    const MARK_PX: i32 = 4;
    let palette = canvas.palette;
    let corner_px = canvas.metrics.control_corner_px;
    let title = Rect::new(area.loc, (area.size.w / 2, CALENDAR_TITLE_PX - 4).into());
    canvas.text(&page.month.title, title, TextStyle::new(palette.face_text).bold());
    let (earlier, later) = month_arrows(area);
    for (button, icon, part) in [
        (earlier, "back", FlyoutPart::EarlierMonth),
        (later, "forward", FlyoutPart::LaterMonth),
    ] {
        if hovered == Some(part) {
            canvas.round_fill(button, corner_px, palette.hover);
        }
        let arrow = painter.icons.built_in(icon, scaled(14, canvas.scale), palette.face_text);
        canvas.bitmap(&arrow, button.loc + Point::from((7, 7)));
    }
    for (column, name) in WEEKDAYS.iter().enumerate() {
        let style = TextStyle::new(palette.disabled_text).aligned(Align::Center);
        canvas.text(name, calendar_cell(area, column as i32, 0), style);
    }
    for day in 1..=page.month.day_count {
        let cell = day_area(area, &page.month, day);
        let face = Rect::new(cell.loc + Point::from((5, 1)), (cell.size.w - 10, cell.size.h - 2).into());
        let is_hovered = matches!(hovered, Some(FlyoutPart::Day(_, hovered)) if hovered == day);
        let mut color = palette.face_text;
        if page.day(day) == page.today {
            canvas.round_fill(face, corner_px, palette.selection);
            color = palette.selection_text;
        } else if is_hovered {
            canvas.round_fill(face, corner_px, palette.hover);
        }
        if page.day(day) == page.selected {
            canvas.outline(face, corner_px, color);
        }
        canvas.text(&day.to_string(), cell, TextStyle::new(color).aligned(Align::Center));
        if page.marked.contains(&day) {
            let corner = cell.loc + Point::from(((cell.size.w - MARK_PX) / 2, cell.size.h - MARK_PX - 3));
            canvas.round_fill(Rect::new(corner, (MARK_PX, MARK_PX).into()), MARK_PX / 2, color);
        }
    }
}
