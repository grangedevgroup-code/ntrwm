//! The Start menus of the looks after the classic one.

use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Canvas, Rect, TextStyle, inset, scaled},
    menu::keep_inside,
    panel::{Painter, Panel, Surface},
    scroll_bar::{ScrollBar, ScrollHit},
    taskbar::TaskbarSide,
    theme::{Color, Look, metrics},
};
use crate::action::Action;

const ROW_PX: i32 = 36;
const HEADER_PX: i32 = 28;
const RAIL_PX: i32 = 48;
const FIELD_PX: i32 = 32;
/// Space between the search field and what is under it.
const FIELD_GAP_PX: i32 = 8;
/// Space between the search field and the sides of the program list.
const FIELD_INSET_PX: i32 = 4;
/// Space under the tiles of the Windows 10 Start menu.
const TILES_BOTTOM_PX: i32 = 8;
const TILE_GAP_PX: i32 = 4;
const PADDING_PX: i32 = 12;
/// Height of the letters in the heading of the full-screen menu.
const EIGHT_HEADING_PX: f32 = 38.0;
/// Colors of the tiles in the look that gives each one its own.
const TILE_COLORS: [Color; 6] = [
    Color(0x2672EC),
    Color(0x00A300),
    Color(0xB91D47),
    Color(0x603CBA),
    Color(0xDA532C),
    Color(0x00747A),
];

#[derive(Clone, Debug, PartialEq)]
pub struct StartApp {
    pub id: String,
    pub name: String,
    pub icon: String,
    /// Name of the category the program belongs to.
    pub category: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StartLink {
    pub label: String,
    pub icon: &'static str,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Header(char),
    App(StartApp),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartPart {
    App(usize),
    Pin(usize),
    Link(usize),
    /// A file that was used lately.
    Recent(usize),
    User,
    Power,
    AllApps,
    /// A category in the menu that sorts programs by kind, where zero stands for all of them.
    Category(usize),
    ScrollBar,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StartModel {
    entries: Vec<Entry>,
    /// Every program the list can show.
    apps: Vec<StartApp>,
    categories: Vec<&'static str>,
    /// The chosen category, where zero means all programs.
    category: usize,
    pins: Vec<StartApp>,
    links: Vec<StartLink>,
    recent: Vec<StartLink>,
    user: String,
    pub search: String,
    pub shows_all: bool,
    first: usize,
    hovered: Option<StartPart>,
    /// Whether the pointer holds the thumb of the scroll bar.
    is_scrolling: bool,
}

pub struct StartMenu {
    model: StartModel,
    layout: Layout,
    panel: Panel<StartModel>,
    look: Look,
    side: TaskbarSide,
    area: Rect,
    scale: f64,
}

#[derive(Default)]
struct Layout {
    rect: Rect,
    parts: Vec<(Rect, StartPart)>,
    headers: Vec<(Rect, char)>,
    list: Rect,
    scroll_bar: Option<ScrollBar>,
    field: Rect,
    heading: Rect,
    /// Heading of the recent files.
    recent_heading: Rect,
    /// Picture of the user above the links.
    picture: Rect,
    /// Column of favorite programs.
    rail: Rect,
}

/// Where a part is relative to another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
}

impl StartMenu {
    pub fn new(look: Look, side: TaskbarSide, area: Rect, scale: f64, links: Vec<StartLink>, user: String) -> Self {
        Self {
            model: StartModel {
                entries: Vec::new(),
                apps: Vec::new(),
                categories: Vec::new(),
                category: 0,
                pins: Vec::new(),
                links,
                recent: Vec::new(),
                user,
                search: String::new(),
                shows_all: false,
                first: 0,
                hovered: None,
                is_scrolling: false,
            },
            layout: Layout::default(),
            panel: Panel::new(Surface::Flyout),
            look,
            side,
            area,
            scale,
        }
    }

    /// Replaces the programs after the search or the pins changed.
    pub fn set_apps(&mut self, apps: Vec<StartApp>, pins: Vec<StartApp>) {
        let is_searching = !self.model.search.is_empty();
        if !is_searching {
            let mut categories: Vec<&'static str> = apps.iter().map(|app| app.category).filter(|name| !name.is_empty()).collect();
            categories.sort_unstable();
            categories.dedup();
            self.model.category = self.model.category.min(categories.len());
            self.model.categories = categories;
        }
        self.model.apps = apps;
        self.model.pins = pins;
        self.model.first = 0;
        self.fill_entries();
        self.arrange();
        self.model.hovered = is_searching.then(|| self.first_app()).flatten();
    }

    /// Turns the programs of the chosen category into list entries, with letter headers in some looks.
    fn fill_entries(&mut self) {
        let has_headers = matches!(self.look, Look::Ten | Look::Eleven) && self.model.search.is_empty();
        let chosen = self.chosen_category();
        let mut entries = Vec::new();
        let mut last = None;
        let shown = self
            .model
            .apps
            .iter()
            .filter(|app| chosen.is_none_or(|category| app.category == category));
        for app in shown {
            let first = app.name.chars().next().unwrap_or('#').to_ascii_uppercase();
            let letter = if first.is_alphabetic() { first } else { '#' };
            if has_headers && last.replace(letter) != Some(letter) {
                entries.push(Entry::Header(letter));
            }
            entries.push(Entry::App(app.clone()));
        }
        self.model.entries = entries;
    }

    /// Returns the category whose programs the list shows, or None when it shows all of them.
    fn chosen_category(&self) -> Option<&'static str> {
        let is_filtered = self.look == Look::Cinnamon && self.model.search.is_empty();
        let index = self.model.category.checked_sub(1)?;
        is_filtered.then(|| self.model.categories.get(index).copied()).flatten()
    }

    /// Shows the programs of a category, where zero means all programs.
    pub fn choose_category(&mut self, index: usize) {
        if index == self.model.category || index > self.model.categories.len() {
            return;
        }
        self.model.category = index;
        self.model.first = 0;
        self.fill_entries();
        self.arrange();
    }

    pub fn set_recent(&mut self, recent: Vec<StartLink>) {
        self.model.recent = recent;
    }

    pub fn recent(&self, index: usize) -> Option<&StartLink> {
        self.model.recent.get(index)
    }

    pub fn search(&self) -> &str {
        &self.model.search
    }

    pub fn change_search(&mut self, change: impl FnOnce(&mut String)) {
        change(&mut self.model.search);
    }

    pub fn toggle_all(&mut self) {
        self.model.shows_all = !self.model.shows_all;
        self.model.first = 0;
        self.model.hovered = None;
        self.arrange();
    }

    fn first_app(&self) -> Option<StartPart> {
        let mut parts = self.layout.parts.iter().map(|(_, part)| *part);
        parts.find(|part| matches!(part, StartPart::App(_)))
    }

    fn last_app(&self) -> Option<StartPart> {
        let mut parts = self.layout.parts.iter().rev().map(|(_, part)| *part);
        parts.find(|part| matches!(part, StartPart::App(_)))
    }

    pub fn contains(&self, position: Point<f64, Logical>) -> bool {
        self.layout.rect.to_f64().contains(position)
    }

    pub fn part_at(&self, position: Point<f64, Logical>) -> Option<StartPart> {
        if self.layout.scroll_bar.is_some_and(|bar| bar.rect.to_f64().contains(position)) {
            return Some(StartPart::ScrollBar);
        }
        let parts = &self.layout.parts;
        parts
            .iter()
            .find(|(rect, _)| rect.to_f64().contains(position))
            .map(|(_, part)| *part)
    }

    pub fn part_rect(&self, wanted: StartPart) -> Option<Rect> {
        self.layout.parts.iter().find(|(_, part)| *part == wanted).map(|(rect, _)| *rect)
    }

    pub fn hovered(&self) -> Option<StartPart> {
        self.model.hovered
    }

    pub fn hover(&mut self, part: Option<StartPart>) {
        if let Some(StartPart::Category(index)) = part {
            self.choose_category(index);
        }
        self.model.hovered = part;
    }

    pub fn app(&self, part: StartPart) -> Option<&StartApp> {
        match part {
            StartPart::Pin(index) => self.model.pins.get(index),
            StartPart::App(index) => match self.model.entries.get(index)? {
                Entry::App(app) => Some(app),
                Entry::Header(_) => None,
            },
            _ => None,
        }
    }

    pub fn link(&self, index: usize) -> Option<&StartLink> {
        self.model.links.get(index)
    }

    /// Moves the list by rows, or by lines of the grid in the full-screen menu.
    pub fn scroll(&mut self, rows: i32) {
        let step = self.scroll_step();
        self.model.first = (self.model.first / step).saturating_add_signed(rows as isize) * step;
        self.arrange();
    }

    /// Returns the part of the scroll bar at a point.
    pub fn scroll_hit(&self, position: Point<f64, Logical>) -> Option<ScrollHit> {
        self.layout.scroll_bar?.hit(position)
    }

    /// Answers a press on the scroll bar and returns where the thumb was grabbed.
    pub fn press_scroll_bar(&mut self, position: Point<f64, Logical>) -> Option<i32> {
        let bar = self.layout.scroll_bar?;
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
        let Some(bar) = self.layout.scroll_bar else {
            return;
        };
        self.model.first = bar.first_for_thumb_at(top_y) * self.scroll_step();
        self.arrange();
    }

    pub fn release_thumb(&mut self) {
        self.model.is_scrolling = false;
    }

    /// Returns how many entries one step of the scroll bar moves.
    fn scroll_step(&self) -> usize {
        if self.look == Look::Eight { self.grid_columns() } else { 1 }
    }

    /// Returns the first entry, in scroll steps, that shows the last entry at the bottom of the list.
    fn last_first_step(&mut self) -> usize {
        let (saved, step) = (self.model.first, self.scroll_step());
        let (mut low, mut high) = (0, self.model.entries.len().saturating_sub(1) / step);
        while low < high {
            let middle = (low + high) / 2;
            self.model.first = middle * step;
            if shows_entry(&self.layout_parts(), self.model.entries.len().wrapping_sub(1)) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        self.model.first = saved;
        low
    }

    /// Moves the highlight to the closest part in a direction, and scrolls at the ends of the list.
    pub fn step(&mut self, step: Step) {
        let Some(current) = self.model.hovered.and_then(|part| self.part_rect(part)) else {
            self.model.hovered = self.first_app().or(self.layout.parts.first().map(|(_, part)| *part));
            return;
        };
        let in_list = matches!(self.model.hovered, Some(StartPart::App(_)));
        let next = self.closest(current, step);
        let leaves_list = !matches!(next, Some(StartPart::App(_)));
        if in_list && leaves_list && matches!(step, Step::Up | Step::Down) {
            let is_down = step == Step::Down;
            let old = self.model.hovered;
            while self.model.hovered == old && if is_down { self.has_more_below() } else { self.model.first > 0 } {
                self.scroll(if is_down { 1 } else { -1 });
                self.model.hovered = if is_down { self.last_app() } else { self.first_app() };
            }
            if self.model.hovered != old {
                return;
            }
        }
        self.model.hovered = next.or(self.model.hovered);
    }

    fn closest(&self, from: Rect, step: Step) -> Option<StartPart> {
        let center = |rect: Rect| (rect.loc.x + rect.size.w / 2, rect.loc.y + rect.size.h / 2);
        let (x, y) = center(from);
        let distance = |rect: &Rect| {
            let (other_x, other_y) = center(*rect);
            let (along, across) = match step {
                Step::Up => (y - other_y, x - other_x),
                Step::Down => (other_y - y, x - other_x),
                Step::Left => (x - other_x, y - other_y),
                Step::Right => (other_x - x, y - other_y),
            };
            (along > 0).then_some(along + 3 * across.abs())
        };
        let candidates = self.layout.parts.iter().filter_map(|(rect, part)| Some((distance(rect)?, *part)));
        candidates.min_by_key(|(distance, _)| *distance).map(|(_, part)| part)
    }

    fn has_more_below(&self) -> bool {
        !shows_entry(&self.layout, self.model.entries.len().wrapping_sub(1))
    }

    /// Places every part, keeping the list from scrolling past its last entry.
    fn arrange(&mut self) {
        let step = self.scroll_step();
        let last_first_step = self.last_first_step();
        self.model.first = self.model.first.min(last_first_step * step);
        let mut layout = self.layout_parts();
        let shown = layout.headers.len() + layout.parts.iter().filter(|(_, part)| matches!(part, StartPart::App(_))).count();
        layout.scroll_bar = ScrollBar::new(layout.list, self.model.first / step, last_first_step, shown.div_ceil(step));
        if let Some(bar) = layout.scroll_bar
            && matches!(self.look, Look::Classic | Look::Seven)
        {
            make_room_for_bar(&mut layout, bar);
        }
        self.layout = layout;
    }

    fn layout_parts(&self) -> Layout {
        match self.look {
            Look::Seven => self.seven_layout(),
            Look::Eight => self.eight_layout(),
            Look::Classic | Look::Ten => self.ten_layout(),
            Look::Eleven => self.eleven_layout(),
            Look::Cinnamon => self.cinnamon_layout(),
        }
    }

    fn corner_rect(&self, width: i32, height: i32) -> Rect {
        let height = height.min(self.area.size.h);
        let area = self.area;
        let x = match self.side {
            TaskbarSide::Right => area.loc.x + area.size.w - width,
            _ => area.loc.x,
        };
        let y = match self.side {
            TaskbarSide::Bottom => area.loc.y + area.size.h - height,
            _ => area.loc.y,
        };
        let corner = (x, y);
        keep_inside(Rect::new(corner.into(), (width, height).into()), self.area)
    }

    /// Places the list entries that fit into an area.
    fn place_list(&self, layout: &mut Layout, list: Rect, row_px: i32) {
        layout.list = list;
        let mut y = list.loc.y;
        for (index, entry) in self.model.entries.iter().enumerate().skip(self.model.first) {
            let height = if matches!(entry, Entry::Header(_)) { HEADER_PX } else { row_px };
            if y + height > list.loc.y + list.size.h {
                break;
            }
            let row = Rect::new((list.loc.x, y).into(), (list.size.w, height).into());
            match entry {
                Entry::Header(letter) => layout.headers.push((row, *letter)),
                Entry::App(_) => layout.parts.push((row, StartPart::App(index))),
            }
            y += height;
        }
    }

    fn place_pins(&self, layout: &mut Layout, area: Rect, columns: i32, cell: (i32, i32)) {
        for index in 0..self.model.pins.len() as i32 {
            let offset = (
                (index % columns) * (cell.0 + TILE_GAP_PX),
                (index / columns) * (cell.1 + TILE_GAP_PX),
            );
            let tile = Rect::new(area.loc + Point::from(offset), cell.into());
            if tile.loc.y + cell.1 <= area.loc.y + area.size.h {
                layout.parts.push((tile, StartPart::Pin(index as usize)));
            }
        }
    }

    /// Places recent files in two columns under the pinned programs.
    fn place_recent(&self, layout: &mut Layout, body: Rect, top: i32) {
        const CELL_PX: i32 = 48;
        const HEADING_PX: i32 = 30;
        let bottom = body.loc.y + body.size.h;
        if self.model.recent.is_empty() || top + HEADING_PX + CELL_PX > bottom {
            return;
        }
        layout.recent_heading = Rect::new((body.loc.x + 8, top).into(), (200, HEADING_PX).into());
        let width = body.size.w / 2;
        for index in 0..self.model.recent.len() as i32 {
            let corner = Point::from((body.loc.x + index % 2 * width, top + HEADING_PX + 4 + index / 2 * CELL_PX));
            if corner.y + CELL_PX > bottom {
                break;
            }
            let cell = Rect::new(corner, (width - TILE_GAP_PX, CELL_PX - TILE_GAP_PX).into());
            layout.parts.push((cell, StartPart::Recent(index as usize)));
        }
    }

    fn ten_layout(&self) -> Layout {
        const LIST_PX: i32 = 264;
        const TILE_PX: i32 = 100;
        let tiles_px = 3 * TILE_PX + 2 * TILE_GAP_PX;
        let rect = self.corner_rect(RAIL_PX + LIST_PX + tiles_px + 3 * PADDING_PX, 600);
        let mut layout = Layout { rect, ..Layout::default() };
        let links = (0..self.model.links.len()).rev().map(StartPart::Link);
        let rail = std::iter::once(StartPart::Power).chain(links).chain([StartPart::User]);
        for (index, part) in rail.enumerate() {
            let y = rect.loc.y + rect.size.h - (index as i32 + 1) * RAIL_PX;
            layout
                .parts
                .push((Rect::new((rect.loc.x, y).into(), (RAIL_PX, RAIL_PX).into()), part));
        }
        let top = rect.loc.y + PADDING_PX;
        let list_x = rect.loc.x + RAIL_PX;
        // The search field shows only while the user types.
        let field_px = if self.model.search.is_empty() { 0 } else { FIELD_PX + FIELD_GAP_PX };
        if field_px > 0 {
            layout.field = Rect::new(
                (list_x + FIELD_INSET_PX, top).into(),
                (LIST_PX - 2 * FIELD_INSET_PX, FIELD_PX).into(),
            );
        }
        let list_top = top + field_px;
        let list = Rect::new((list_x, list_top).into(), (LIST_PX, rect.loc.y + rect.size.h - list_top - 8).into());
        self.place_list(&mut layout, list, ROW_PX);
        let tiles_x = list_x + LIST_PX + PADDING_PX;
        layout.heading = Rect::new((tiles_x, top).into(), (tiles_px, FIELD_PX).into());
        let tiles_top = top + FIELD_PX + FIELD_GAP_PX;
        let tiles = Rect::new(
            (tiles_x, tiles_top).into(),
            (tiles_px, rect.loc.y + rect.size.h - tiles_top - TILES_BOTTOM_PX).into(),
        );
        self.place_pins(&mut layout, tiles, 3, (TILE_PX, TILE_PX));
        layout
    }

    fn seven_layout(&self) -> Layout {
        const LEFT_PX: i32 = 260;
        const RIGHT_PX: i32 = 160;
        const USER_PICTURE_PX: i32 = 64;
        let rect = self.corner_rect(LEFT_PX + RIGHT_PX, 540);
        let mut layout = Layout { rect, ..Layout::default() };
        let bottom = rect.loc.y + rect.size.h;
        let left = Rect::new(rect.loc + Point::from((8, 8)), (LEFT_PX - 12, rect.size.h - 96).into());
        let is_list = self.model.shows_all || !self.model.search.is_empty();
        if is_list {
            self.place_list(&mut layout, left, 26);
        } else {
            layout.list = left;
            let width = left.size.w;
            for index in 0..self.model.pins.len() as i32 {
                let row = Rect::new(left.loc + Point::from((0, index * 40)), (width, 40).into());
                if row.loc.y + 40 <= left.loc.y + left.size.h {
                    layout.parts.push((row, StartPart::Pin(index as usize)));
                }
            }
        }
        let button = Rect::new((left.loc.x, bottom - 84).into(), (left.size.w, 28).into());
        layout.parts.push((button, StartPart::AllApps));
        layout.field = Rect::new((left.loc.x + 4, bottom - 46).into(), (left.size.w - 8, FIELD_PX).into());
        let right = rect.loc.x + LEFT_PX + 4;
        let row = |index: i32| {
            Rect::new(
                (right, rect.loc.y + USER_PICTURE_PX + 16 + index * 36).into(),
                (RIGHT_PX - 12, 34).into(),
            )
        };
        layout.picture = Rect::new(
            (right + (RIGHT_PX - 12 - USER_PICTURE_PX) / 2, rect.loc.y + 10).into(),
            (USER_PICTURE_PX, USER_PICTURE_PX).into(),
        );
        layout.parts.push((row(0), StartPart::User));
        for index in 0..self.model.links.len() {
            layout.parts.push((row(index as i32 + 1), StartPart::Link(index)));
        }
        let power = Rect::new((right, bottom - 44).into(), (RIGHT_PX - 12, 28).into());
        layout.parts.push((power, StartPart::Power));
        layout
    }

    fn eight_layout(&self) -> Layout {
        const TILE: (i32, i32) = (150, 110);
        const EDGE_PX: i32 = 60;
        let rect = self.area;
        let mut layout = Layout { rect, ..Layout::default() };
        let top = rect.loc.y + 32;
        let right = rect.loc.x + rect.size.w - EDGE_PX;
        layout.heading = Rect::new((rect.loc.x + EDGE_PX, top).into(), (300, 48).into());
        layout.field = Rect::new((right - 560, top + 8).into(), (260, FIELD_PX).into());
        layout
            .parts
            .push((Rect::new((right - 280, top).into(), (220, 48).into()), StartPart::User));
        layout
            .parts
            .push((Rect::new((right - 48, top).into(), (48, 48).into()), StartPart::Power));
        let width = rect.size.w - 2 * EDGE_PX;
        let mut list_top = top + 72;
        if self.model.search.is_empty() {
            let columns = (width / (TILE.0 + TILE_GAP_PX)).max(1);
            let rows = (self.model.pins.len() as i32).div_euclid(columns) + i32::from(self.model.pins.len() as i32 % columns > 0);
            let tiles = Rect::new(
                (rect.loc.x + EDGE_PX, list_top).into(),
                (width, rows * (TILE.1 + TILE_GAP_PX)).into(),
            );
            self.place_pins(&mut layout, tiles, columns, TILE);
            list_top += tiles.size.h + 28;
        }
        let columns = self.grid_columns() as i32;
        let list = Rect::new(
            (rect.loc.x + EDGE_PX, list_top).into(),
            (width, rect.loc.y + rect.size.h - list_top - 16).into(),
        );
        layout.list = list;
        let cell = (width / columns, 48);
        for index in self.model.first..self.model.entries.len() {
            let place = (index - self.model.first) as i32;
            let corner = list.loc + Point::from((place % columns * cell.0, place / columns * cell.1));
            if corner.y + cell.1 > list.loc.y + list.size.h {
                break;
            }
            layout
                .parts
                .push((Rect::new(corner, (cell.0 - 8, cell.1 - 4).into()), StartPart::App(index)));
        }
        layout
    }

    fn grid_columns(&self) -> usize {
        const CELL_PX: i32 = 230;
        (((self.area.size.w - 120) / CELL_PX).max(1)) as usize
    }

    fn eleven_layout(&self) -> Layout {
        const COLUMNS: i32 = 6;
        const CELL: (i32, i32) = (88, 88);
        const EDGE_PX: i32 = 28;
        const FOOTER_PX: i32 = 60;
        let width = COLUMNS * (CELL.0 + TILE_GAP_PX) - TILE_GAP_PX + 2 * EDGE_PX;
        let height = 620.min(self.area.size.h - 2 * PADDING_PX);
        let area = self.area;
        let middle = (area.loc.x + (area.size.w - width) / 2, area.loc.y + (area.size.h - height) / 2);
        let corner = match self.side {
            TaskbarSide::Bottom => (middle.0, area.loc.y + area.size.h - height - PADDING_PX),
            TaskbarSide::Top => (middle.0, area.loc.y + PADDING_PX),
            TaskbarSide::Left => (area.loc.x + PADDING_PX, middle.1),
            TaskbarSide::Right => (area.loc.x + area.size.w - width - PADDING_PX, middle.1),
        };
        let rect = keep_inside(Rect::new(corner.into(), (width, height).into()), self.area);
        let mut layout = Layout { rect, ..Layout::default() };
        let (left, inner) = (rect.loc.x + EDGE_PX, width - 2 * EDGE_PX);
        layout.field = Rect::new((left, rect.loc.y + 24).into(), (inner, 36).into());
        let heading_y = rect.loc.y + 76;
        layout.heading = Rect::new((left + 8, heading_y).into(), (200, 28).into());
        layout.parts.push((
            Rect::new((left + inner - 100, heading_y).into(), (100, 28).into()),
            StartPart::AllApps,
        ));
        let body = Rect::new((left, heading_y + 40).into(), (inner, height - 76 - 40 - FOOTER_PX - 8).into());
        if self.model.shows_all || !self.model.search.is_empty() {
            self.place_list(&mut layout, body, 40);
        } else {
            self.place_pins(&mut layout, body, COLUMNS, CELL);
            let rows = (self.model.pins.len() as i32 + COLUMNS - 1) / COLUMNS;
            let top = body.loc.y + rows * (CELL.1 + TILE_GAP_PX) + PADDING_PX;
            self.place_recent(&mut layout, body, top);
        }
        let footer = rect.loc.y + height - FOOTER_PX + 10;
        layout
            .parts
            .push((Rect::new((left, footer).into(), (200, 40).into()), StartPart::User));
        layout
            .parts
            .push((Rect::new((left + inner - 40, footer).into(), (40, 40).into()), StartPart::Power));
        layout
    }

    /// Places the name of the user and the search at the top, then favorites, categories and programs side by side.
    fn cinnamon_layout(&self) -> Layout {
        const WIDTH_PX: i32 = 620;
        const HEIGHT_PX: i32 = 540;
        const TOP_PX: i32 = 56;
        const USER_PX: i32 = 220;
        const SEARCH_PX: i32 = 240;
        const CATEGORIES_PX: i32 = 170;
        const CATEGORY_ROW_PX: i32 = 32;
        const FAVORITE_PX: i32 = 40;
        let rect = self.corner_rect(WIDTH_PX, HEIGHT_PX);
        let mut layout = Layout { rect, ..Layout::default() };
        let (left, right) = (rect.loc.x + PADDING_PX, rect.loc.x + rect.size.w - PADDING_PX);
        let top = rect.loc.y + PADDING_PX;
        layout
            .parts
            .push((Rect::new((left, top).into(), (USER_PX, FIELD_PX).into()), StartPart::User));
        layout.field = Rect::new((right - SEARCH_PX, top).into(), (SEARCH_PX, FIELD_PX).into());
        let body_top = rect.loc.y + TOP_PX;
        let body_px = rect.loc.y + rect.size.h - PADDING_PX - body_top;
        layout.rail = Rect::new((rect.loc.x + 6, body_top).into(), (RAIL_PX, body_px).into());
        let favorite_x = layout.rail.loc.x + (RAIL_PX - FAVORITE_PX) / 2;
        let power_y = body_top + body_px - FAVORITE_PX - 4;
        let favorite = |y: i32| Rect::new((favorite_x, y).into(), (FAVORITE_PX, FAVORITE_PX).into());
        for index in 0..self.model.pins.len() {
            let y = body_top + 4 + index as i32 * (FAVORITE_PX + TILE_GAP_PX);
            if y + FAVORITE_PX > power_y - TILE_GAP_PX {
                break;
            }
            layout.parts.push((favorite(y), StartPart::Pin(index)));
        }
        layout.parts.push((favorite(power_y), StartPart::Power));
        let categories_x = layout.rail.loc.x + RAIL_PX + PADDING_PX;
        for index in 0..=self.model.categories.len() {
            let y = body_top + index as i32 * CATEGORY_ROW_PX;
            if y + CATEGORY_ROW_PX > body_top + body_px {
                break;
            }
            let row = Rect::new((categories_x, y).into(), (CATEGORIES_PX, CATEGORY_ROW_PX).into());
            layout.parts.push((row, StartPart::Category(index)));
        }
        let list_x = categories_x + CATEGORIES_PX + PADDING_PX / 2;
        let list = Rect::new((list_x, body_top).into(), (right - list_x, body_px).into());
        self.place_list(&mut layout, list, ROW_PX);
        layout
    }

    pub fn repaint(&mut self, painter: &Painter) -> bool {
        let (layout, look, scale) = (&self.layout, self.look, self.scale);
        self.panel.show(painter, layout.rect, scale, self.model.clone(), |canvas, model| {
            draw_background(canvas, look, layout);
            if !layout.field.is_empty() {
                draw_field(canvas, painter, layout.field, &model.search);
            }
            draw_heading(canvas, look, layout, model);
            if layout.picture.size.w > 0 {
                draw_user_picture(canvas, painter, layout.picture);
            }
            for (rect, letter) in &layout.headers {
                let label = Rect::new(rect.loc + Point::from((16, 0)), (rect.size.w - 16, rect.size.h).into());
                canvas.text(&letter.to_string(), label, TextStyle::new(canvas.palette.disabled_text).bold());
            }
            for (rect, part) in &layout.parts {
                draw_part(canvas, painter, look, model, *rect, *part);
            }
            if let Some(bar) = layout.scroll_bar {
                let is_hot = model.is_scrolling || model.hovered == Some(StartPart::ScrollBar);
                bar.draw(canvas, look, is_hot);
            }
        })
    }

    pub fn panel(&self) -> &Panel<impl PartialEq + use<>> {
        &self.panel
    }
}

/// Text on the full-screen menu is always light because its background is a deep color.
fn text_color(canvas: &Canvas, look: Look) -> Color {
    if look == Look::Eight {
        canvas.palette.desktop_text
    } else {
        canvas.palette.face_text
    }
}

fn draw_background(canvas: &mut Canvas, look: Look, layout: &Layout) {
    const EIGHT_BACKGROUND: Color = Color(0x10182B);
    let palette = canvas.palette;
    match look {
        Look::Eight => canvas.fill(layout.rect, EIGHT_BACKGROUND),
        Look::Seven => {
            canvas.glass_panel(layout.rect);
            let left = Rect::new(
                layout.rect.loc + Point::from((6, 6)),
                (layout.list.size.w + 4, layout.rect.size.h - 12).into(),
            );
            canvas.round_fill(left, 3, palette.face);
            canvas.outline(left, 3, palette.outline);
        }
        Look::Cinnamon => {
            canvas.flyout_panel(layout.rect);
            canvas.round_fill(layout.rail, canvas.metrics.control_corner_px, palette.tile);
        }
        _ => canvas.flyout_panel(layout.rect),
    }
}

/// Draws a category of the Cinnamon menu, marked while its programs are shown.
fn draw_category(canvas: &mut Canvas, model: &StartModel, rect: Rect, index: usize) {
    let palette = canvas.palette;
    let is_chosen = index == model.category && model.search.is_empty();
    let mut text = palette.face_text;
    if is_chosen {
        canvas.round_fill(rect, canvas.metrics.control_corner_px, palette.hover);
        text = palette.hover_text;
    }
    let name = index.checked_sub(1).and_then(|category| model.categories.get(category)).copied();
    let area = Rect::new(rect.loc + Point::from((12, 0)), (rect.size.w - 16, rect.size.h).into());
    canvas.text(name.unwrap_or("All Applications"), area, TextStyle::new(text));
}

/// Draws a framed picture of a person on a colored background.
fn draw_user_picture(canvas: &mut Canvas, painter: &Painter, area: Rect) {
    const WHITE: Color = Color(0xFFFFFF);
    let corner_px = canvas.metrics.control_corner_px;
    canvas.tint(area, corner_px, WHITE, 90);
    canvas.outline_faint(area, corner_px, Color(0x000000), 140);
    let inner = inset(area, 5);
    canvas.gradient(inner, 1, (Color(0x7CC0F0), 255), (Color(0x2A6EB0), 255));
    let size_px = inner.size.w - 14;
    let person = painter.icons.built_in("user", scaled(size_px, canvas.scale), WHITE);
    canvas.bitmap(&person, inner.loc + Point::from((7, 7)));
}

fn draw_field(canvas: &mut Canvas, painter: &Painter, field: Rect, search: &str) {
    let palette = canvas.palette;
    let is_eleven = canvas.theme.look == Look::Eleven;
    let corner_px = if is_eleven {
        field.size.h / 2
    } else {
        canvas.metrics.control_corner_px
    };
    canvas.round_fill(field, corner_px, palette.field);
    let edge = if search.is_empty() { palette.outline } else { palette.selection };
    canvas.outline(field, corner_px, edge);
    let icon = painter
        .icons
        .built_in("search", scaled(metrics::SMALL_ICON_PX, canvas.scale), palette.disabled_text);
    canvas.bitmap(&icon, field.loc + Point::from((10, (field.size.h - metrics::SMALL_ICON_PX) / 2)));
    let text = Rect::new(field.loc + Point::from((34, 0)), (field.size.w - 42, field.size.h).into());
    if search.is_empty() {
        canvas.text("Type to search", text, TextStyle::new(palette.disabled_text));
    } else {
        canvas.text(search, text, TextStyle::new(palette.field_text));
    }
}

fn draw_heading(canvas: &mut Canvas, look: Look, layout: &Layout, model: &StartModel) {
    let text = match look {
        Look::Eight => "Start",
        _ if !model.search.is_empty() && look == Look::Eleven => "Best matches",
        _ if model.shows_all && look == Look::Eleven => "All apps",
        _ => "Pinned",
    };
    let color = text_color(canvas, look);
    if look == Look::Eight {
        canvas.text(text, layout.heading, TextStyle::new(color).light().sized(EIGHT_HEADING_PX));
        return;
    }
    canvas.text(text, layout.heading, TextStyle::new(color).bold());
    if !layout.parts.iter().any(|(_, part)| matches!(part, StartPart::Recent(_))) {
        return;
    }
    canvas.text("Recent files", layout.recent_heading, TextStyle::new(color).bold());
}

fn draw_part(canvas: &mut Canvas, painter: &Painter, look: Look, model: &StartModel, rect: Rect, part: StartPart) {
    if let StartPart::Category(index) = part {
        draw_category(canvas, model, rect, index);
        return;
    }
    let palette = canvas.palette;
    let is_hovered = model.hovered == Some(part);
    let is_on_glass = look == Look::Seven && matches!(part, StartPart::User | StartPart::Link(_) | StartPart::Power);
    let mut text = if is_on_glass {
        palette.desktop_text
    } else {
        text_color(canvas, look)
    };
    if let (StartPart::Pin(index), Look::Ten | Look::Eight | Look::Eleven) = (part, look) {
        draw_tile(canvas, painter, look, &model.pins[index], rect, index, is_hovered);
        return;
    }
    if is_hovered {
        if is_on_glass || look == Look::Eight {
            canvas.tint(rect, canvas.metrics.control_corner_px, palette.desktop_text, 50);
        } else {
            canvas.round_fill(rect, canvas.metrics.control_corner_px, palette.hover);
            text = palette.hover_text;
        }
    }
    let (label, picture) = match part {
        StartPart::App(index) => match &model.entries[index] {
            Entry::App(app) => (app.name.as_str(), Picture::App(&app.icon)),
            Entry::Header(_) => return,
        },
        StartPart::Pin(index) => (model.pins[index].name.as_str(), Picture::App(&model.pins[index].icon)),
        StartPart::Link(index) => {
            let icon = model.links[index].icon;
            let is_icon_only = rect.size.w <= RAIL_PX;
            let picture = if is_icon_only { rail_glyph(icon) } else { icon };
            (model.links[index].label.as_str(), Picture::BuiltIn(picture))
        }
        StartPart::Recent(index) => (model.recent[index].label.as_str(), Picture::BuiltIn(model.recent[index].icon)),
        StartPart::User => (model.user.as_str(), Picture::BuiltIn("user")),
        StartPart::Power if look == Look::Seven => {
            draw_shut_down(canvas, rect);
            return;
        }
        StartPart::Power => ("Power", Picture::BuiltIn("power")),
        StartPart::AllApps => {
            draw_all_apps(canvas, look, rect, model.shows_all, is_hovered, text);
            return;
        }
        StartPart::Category(_) | StartPart::ScrollBar => return,
    };
    let icon_px = if rect.size.h >= 36 && matches!(picture, Picture::App(_)) {
        metrics::MEDIUM_ICON_PX
    } else {
        metrics::SMALL_ICON_PX
    };
    let is_icon_only = rect.size.w <= RAIL_PX;
    let margin = if is_icon_only { (rect.size.w - icon_px) / 2 } else { 12 };
    draw_picture(
        canvas,
        painter,
        &picture,
        rect.loc + Point::from((margin, (rect.size.h - icon_px) / 2)),
        icon_px,
        text,
    );
    if !is_icon_only {
        let start = margin + icon_px + 10;
        let area = Rect::new(rect.loc + Point::from((start, 0)), (rect.size.w - start - 4, rect.size.h).into());
        canvas.text(label, area, TextStyle::new(text));
    }
}

/// Returns the one-color line icon a narrow rail shows instead of a colored picture.
fn rail_glyph(icon: &'static str) -> &'static str {
    match icon {
        "documents" => "glyph-documents",
        "pictures" => "glyph-pictures",
        "settings" => "glyph-settings",
        _ => icon,
    }
}

/// Draws the button that switches between the pinned and all programs.
fn draw_all_apps(canvas: &mut Canvas, look: Look, rect: Rect, shows_all: bool, is_hovered: bool, text: Color) {
    let palette = canvas.palette;
    if look == Look::Seven {
        let line = Rect::new(rect.loc + Point::from((10, -3)), (rect.size.w - 20, 1).into());
        canvas.tint(line, 0, palette.outline, 90);
        let label = Rect::new(rect.loc + Point::from((34, 0)), (rect.size.w - 34, rect.size.h).into());
        canvas.text(if shows_all { "Back" } else { "All Programs" }, label, TextStyle::new(text));
        canvas.arrow_right(rect.loc + Point::from((18, rect.size.h / 2)), text);
        return;
    }
    let corner_px = canvas.metrics.control_corner_px;
    canvas.round_fill(rect, corner_px, if is_hovered { palette.hover } else { palette.tile });
    canvas.outline(rect, corner_px, palette.flyout_outline);
    canvas.text(
        if shows_all { "Back" } else { "All apps" },
        rect,
        TextStyle::new(text).aligned(Align::Center),
    );
}

/// Draws a glass button with an arrow that opens more choices.
fn draw_shut_down(canvas: &mut Canvas, rect: Rect) {
    const ARROW_PX: i32 = 24;
    let (text, dark) = (canvas.palette.desktop_text, Color(0x000000));
    canvas.gradient(rect, 3, (text, 95), (text, 25));
    canvas.outline_faint(rect, 3, dark, 170);
    canvas.outline_faint(inset(rect, 1), 2, text, 90);
    let label = Rect::new(rect.loc, (rect.size.w - ARROW_PX, rect.size.h).into());
    canvas.text("Shut down", label, TextStyle::new(text).aligned(Align::Center));
    let line = Rect::new(label.loc + Point::from((label.size.w, 2)), (1, rect.size.h - 4).into());
    canvas.tint(line, 0, dark, 150);
    canvas.arrow_right(line.loc + Point::from((ARROW_PX / 2, rect.size.h / 2 - 2)), text);
}

enum Picture<'a> {
    App(&'a str),
    BuiltIn(&'static str),
}

fn draw_picture(canvas: &mut Canvas, painter: &Painter, picture: &Picture<'_>, corner: Point<i32, Logical>, size_px: i32, color: Color) {
    let size_px = scaled(size_px, canvas.scale);
    let bitmap = match picture {
        Picture::App(name) => painter.icons.application(name, size_px),
        Picture::BuiltIn(name) => painter.icons.built_in(name, size_px, color),
    };
    canvas.bitmap(&bitmap, corner);
}

fn draw_tile(canvas: &mut Canvas, painter: &Painter, look: Look, app: &StartApp, tile: Rect, index: usize, is_hovered: bool) {
    let palette = canvas.palette;
    let corner_px = canvas.metrics.control_corner_px;
    let mut text = palette.face_text;
    match look {
        Look::Eight => {
            canvas.fill(tile, TILE_COLORS[index % TILE_COLORS.len()]);
            text = palette.desktop_text;
        }
        Look::Ten => {
            canvas.fill(tile, palette.selection);
            text = palette.selection_text;
        }
        _ => {}
    }
    if is_hovered && look == Look::Eleven {
        canvas.round_fill(tile, corner_px, palette.hover);
    } else if is_hovered {
        canvas.outline_faint(tile, 0, text, 150);
        canvas.outline_faint(inset(tile, 1), 0, text, 150);
    }
    let icon_px = if look == Look::Eight { 48 } else { metrics::LARGE_ICON_PX };
    let icon_top = (tile.size.h - 22 - icon_px) / 2;
    let corner = tile.loc + Point::from(((tile.size.w - icon_px) / 2, icon_top.max(6)));
    draw_picture(canvas, painter, &Picture::App(&app.icon), corner, icon_px, text);
    let label = Rect::new(
        (tile.loc.x + 6, tile.loc.y + tile.size.h - 24).into(),
        (tile.size.w - 12, 20).into(),
    );
    let align = if look == Look::Eleven { Align::Center } else { Align::Left };
    canvas.text(&app.name, label, TextStyle::new(text).aligned(align));
}

fn shows_entry(layout: &Layout, index: usize) -> bool {
    layout.parts.iter().any(|(_, part)| *part == StartPart::App(index))
}

/// Narrows the list rows so a boxed scroll bar sits beside them instead of on top.
fn make_room_for_bar(layout: &mut Layout, bar: ScrollBar) {
    let room = |rect: &mut Rect| rect.size.w = rect.size.w.min(bar.rect.loc.x - rect.loc.x - 2);
    let rows = layout.parts.iter_mut().filter(|(_, part)| matches!(part, StartPart::App(_)));
    rows.for_each(|(rect, _)| room(rect));
    layout.headers.iter_mut().for_each(|(rect, _)| room(rect));
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOKS: [Look; 5] = [Look::Seven, Look::Eight, Look::Ten, Look::Eleven, Look::Cinnamon];
    const CATEGORIES: [&str; 3] = ["Games", "Graphics", "Office"];

    fn menu(look: Look, count: usize) -> StartMenu {
        let app = |index: usize| StartApp {
            id: format!("app{index}"),
            name: format!("{} App {index}", (b'A' + (index % 26) as u8) as char),
            icon: String::new(),
            category: CATEGORIES[index % CATEGORIES.len()],
        };
        let mut menu = StartMenu::new(
            look,
            TaskbarSide::Left,
            Rect::from_size((1280, 680).into()),
            1.0,
            Vec::new(),
            "Me".into(),
        );
        menu.set_apps((0..count).map(app).collect(), (0..6).map(app).collect());
        menu
    }

    #[test]
    fn every_part_stays_inside_the_menu() {
        for look in LOOKS {
            let menu = menu(look, 200);
            for (rect, part) in &menu.layout.parts {
                assert!(menu.layout.rect.contains_rect(*rect), "{part:?} leaves the {look:?} menu");
            }
        }
    }

    #[test]
    fn the_last_program_can_be_reached() {
        for look in LOOKS {
            let mut menu = menu(look, 120);
            if matches!(look, Look::Seven | Look::Eleven) {
                menu.toggle_all();
            }
            menu.scroll(500);
            for _ in 0..300 {
                menu.scroll(1);
            }
            assert!(!menu.has_more_below(), "{look:?} hides the last program");
        }
    }

    #[test]
    fn dragging_the_thumb_reaches_both_ends_of_the_list() {
        for look in LOOKS {
            let mut menu = menu(look, 120);
            if matches!(look, Look::Seven | Look::Eleven) {
                menu.toggle_all();
            }
            let bar = menu.layout.scroll_bar.unwrap_or_else(|| panic!("{look:?} has no scroll bar"));
            let thumb = bar.thumb();
            let grab = Point::from((f64::from(thumb.loc.x + 2), f64::from(thumb.loc.y + 2)));
            assert_eq!(menu.press_scroll_bar(grab), Some(2), "{look:?} misses the thumb");
            menu.drag_thumb(bar.rect.loc.y + bar.rect.size.h);
            assert!(!menu.has_more_below(), "{look:?} stops short of the last program");
            menu.drag_thumb(bar.rect.loc.y - 100);
            assert_eq!(menu.model.first, 0, "{look:?} stops short of the first program");
            menu.release_thumb();
        }
    }

    #[test]
    fn rows_leave_room_for_the_boxed_scroll_bar() {
        let mut menu = menu(Look::Seven, 120);
        menu.toggle_all();
        let bar = menu.layout.scroll_bar.expect("the long list has a scroll bar");
        for (rect, _) in &menu.layout.parts {
            if matches!(menu.part_at(rect.loc.to_f64()), Some(StartPart::App(_))) {
                assert!(rect.loc.x + rect.size.w <= bar.rect.loc.x, "a row runs under the scroll bar");
            }
        }
    }

    #[test]
    fn arrow_keys_move_through_the_list() {
        let mut menu = menu(Look::Ten, 60);
        menu.change_search(|search| search.push('a'));
        menu.set_apps(
            (0..60)
                .map(|index| StartApp {
                    id: index.to_string(),
                    name: index.to_string(),
                    icon: String::new(),
                    category: "",
                })
                .collect(),
            Vec::new(),
        );
        assert_eq!(menu.hovered(), Some(StartPart::App(0)));
        for _ in 0..40 {
            menu.step(Step::Down);
        }
        assert_eq!(menu.hovered(), Some(StartPart::App(40)));
    }

    #[test]
    fn hovering_a_category_shows_only_its_programs() {
        let mut menu = menu(Look::Cinnamon, 30);
        let shown = |menu: &StartMenu| menu.model.entries.iter().filter(|entry| matches!(entry, Entry::App(_))).count();
        assert_eq!(shown(&menu), 30);
        let games = CATEGORIES.iter().position(|name| *name == "Games").unwrap() + 1;
        menu.hover(Some(StartPart::Category(games)));
        assert_eq!(shown(&menu), 10);
        let is_game = |entry: &Entry| matches!(entry, Entry::App(app) if app.category == "Games");
        assert!(menu.model.entries.iter().all(is_game));
        menu.change_search(|search| search.push('A'));
        menu.set_apps(menu.model.apps.clone(), Vec::new());
        assert_eq!(shown(&menu), 30, "a search looks through every category");
    }
}
