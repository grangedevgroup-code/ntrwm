//! The panel next to the tray with sound, network, Bluetooth, power and other quick settings.

use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, scaled},
    level::draw_track,
    panel::{Painter, Panel},
    taskbar::TaskbarSide,
};
use crate::{
    action::{Action, Page},
    clock::Month,
};

const WIDTH_PX: i32 = 372;
const TAB_PX: i32 = 44;
const PADDING_PX: i32 = 14;
const MARGIN_PX: i32 = 8;
const CALENDAR_ROW_PX: i32 = 26;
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
    Calendar(Month),
}

impl Row {
    fn height(&self) -> i32 {
        match self {
            Row::Title(_) => 34,
            Row::Note(_) => 28,
            Row::Slider { .. } => 44,
            Row::Switch { .. } => 40,
            Row::Item { detail, .. } if detail.is_empty() => 36,
            Row::Item { .. } => 48,
            Row::Button(..) => 40,
            Row::Calendar(month) => {
                let weeks = (month.first_column + month.day_count + DAYS_PER_WEEK - 1) / DAYS_PER_WEEK;
                (weeks + 1) * CALENDAR_ROW_PX + 10
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlyoutPart {
    Tab(Page),
    Row(usize),
    Extra(usize),
    Slider(SliderKind),
    Mute(SliderKind),
    Background,
}

#[derive(Clone, Debug, PartialEq)]
struct FlyoutModel {
    page: Page,
    rows: Vec<Row>,
    first: usize,
    hovered: Option<FlyoutPart>,
}

pub struct Flyout {
    model: FlyoutModel,
    rect: Rect,
    parts: Vec<(Rect, FlyoutPart)>,
    rows: Vec<(Rect, usize)>,
    panel: Panel<FlyoutModel>,
}

impl Flyout {
    pub fn new(page: Page) -> Self {
        Self {
            model: FlyoutModel {
                page,
                rows: Vec::new(),
                first: 0,
                hovered: None,
            },
            rect: Rect::default(),
            parts: Vec::new(),
            rows: Vec::new(),
            panel: Panel::default(),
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
        self.model.first = self.model.first.min(self.model.rows.len().saturating_sub(1));
        let wanted: i32 = self.model.rows.iter().map(Row::height).sum::<i32>() + TAB_PX + 2 * PADDING_PX;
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
        let (rect, parts, shown) = (self.rect, &self.parts, &self.rows);
        self.panel.show(painter, rect, scale, self.model.clone(), |canvas, model| {
            canvas.panel(rect, Edge::RaisedWindow);
            for (area, part) in parts {
                if let FlyoutPart::Tab(page) = part {
                    draw_tab(canvas, painter, *area, *page, model);
                }
            }
            let line = Rect::new((rect.loc.x, rect.loc.y + TAB_PX).into(), (rect.size.w, 1).into());
            canvas.fill(line, canvas.palette.edge_shadow);
            for (area, index) in shown {
                draw_row(canvas, painter, *area, &model.rows[*index], *index, model.hovered);
            }
        })
    }

    fn arrange(&mut self) {
        let rect = self.rect;
        self.parts.clear();
        self.rows.clear();
        let tab_width = WIDTH_PX / TABS.len() as i32;
        for (index, (page, _)) in TABS.iter().enumerate() {
            let corner = rect.loc + Point::from((index as i32 * tab_width, 0));
            self.parts
                .push((Rect::new(corner, (tab_width, TAB_PX).into()), FlyoutPart::Tab(*page)));
        }
        let (left, width) = (rect.loc.x + PADDING_PX, rect.size.w - 2 * PADDING_PX);
        let mut y = rect.loc.y + TAB_PX + PADDING_PX;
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
                Row::Title(_) | Row::Note(_) | Row::Calendar(_) => {}
            }
            y += height;
        }
    }

    pub fn contains(&self, position: Point<f64, Logical>) -> bool {
        self.rect.to_f64().contains(position)
    }

    pub fn part_at(&self, position: Point<f64, Logical>) -> FlyoutPart {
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
                Row::Switch { action, .. } | Row::Item { action, .. } | Row::Button(_, action) => Some(action.clone()),
                _ => None,
            },
            FlyoutPart::Extra(index) => match self.model.rows.get(index)? {
                Row::Item {
                    extra: Some((_, action)), ..
                } => Some(action.clone()),
                _ => None,
            },
            FlyoutPart::Slider(_) | FlyoutPart::Mute(_) | FlyoutPart::Background => None,
        }
    }

    pub fn scroll(&mut self, rows: i32) {
        let last_is_shown = self.rows.last().is_none_or(|(_, index)| *index + 1 == self.model.rows.len());
        if rows < 0 || !last_is_shown {
            self.model.first = self.model.first.saturating_add_signed(rows.signum() as isize);
        }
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
            None => TABS.len().min(choices.len().saturating_sub(1)),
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
    let corner_px = canvas.metrics.control_corner_px;
    let mut text = palette.face_text;
    if is_hovered && !matches!(row, Row::Button(..)) {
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
            let knob = Rect::new((x - 6, area.loc.y + (area.size.h - 18) / 2).into(), (12, 18).into());
            canvas.round_fill(knob, corner_px, palette.face_text);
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
        Row::Calendar(month) => draw_calendar(canvas, area, month),
    }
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

fn draw_calendar(canvas: &mut Canvas, area: Rect, month: &Month) {
    let palette = canvas.palette;
    let width = area.size.w / DAYS_PER_WEEK;
    let cell = |column: i32, row: i32| {
        let corner = area.loc + Point::from((column * width, row * CALENDAR_ROW_PX));
        Rect::new(corner, (width, CALENDAR_ROW_PX).into())
    };
    for (column, name) in WEEKDAYS.iter().enumerate() {
        let style = TextStyle::new(palette.disabled_text).aligned(Align::Center);
        canvas.text(name, cell(column as i32, 0), style);
    }
    for day in 1..=month.day_count {
        let place = month.first_column + day - 1;
        let area = cell(place % DAYS_PER_WEEK, 1 + place / DAYS_PER_WEEK);
        let mut color = palette.face_text;
        if day == month.today {
            let mark = Rect::new(area.loc + Point::from((8, 1)), (area.size.w - 16, area.size.h - 2).into());
            canvas.round_fill(mark, canvas.metrics.control_corner_px, palette.selection);
            color = palette.selection_text;
        }
        canvas.text(&day.to_string(), area, TextStyle::new(color).aligned(Align::Center));
    }
}
