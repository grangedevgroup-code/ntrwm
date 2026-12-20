//! Cascading menus, used by the Start menu and every right-click menu.

use smithay::{
    input::keyboard::Keysym,
    utils::{Logical, Point},
};

use super::{
    canvas::{Align, Canvas, Rect, TextStyle, inset, scaled},
    icons::Bitmap,
    panel::{Painter, Panel, Surface},
    text::Weight,
    theme::{Color, Look, Theme, metrics},
};
use crate::action::Action;

const TALL_ROW_PX: i32 = 36;
const SEPARATOR_PX: i32 = 8;
const EDGE_PX: i32 = 3;
const BANNER_PX: i32 = 24;
const ICON_COLUMN_PX: i32 = 26;
const TALL_ICON_COLUMN_PX: i32 = 44;
const ARROW_COLUMN_PX: i32 = 24;
const SCROLL_ROW_PX: i32 = 14;
const MAX_LABEL_PX: i32 = 320;
const SUBMENU_OVERLAP_PX: i32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum MenuIcon {
    None,
    BuiltIn(&'static str),
    App(String),
    Check,
    Radio,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    Action(Action),
    Submenu(Vec<MenuItem>),
    Separator,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub label: String,
    pub icon: MenuIcon,
    pub entry: MenuEntry,
    pub is_enabled: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, icon: MenuIcon, action: Action) -> Self {
        Self {
            label: label.into(),
            icon,
            entry: MenuEntry::Action(action),
            is_enabled: true,
        }
    }

    pub fn submenu(label: impl Into<String>, icon: MenuIcon, items: Vec<MenuItem>) -> Self {
        Self {
            label: label.into(),
            icon,
            is_enabled: !items.is_empty(),
            entry: MenuEntry::Submenu(items),
        }
    }

    pub fn separator() -> Self {
        Self {
            label: String::new(),
            icon: MenuIcon::None,
            entry: MenuEntry::Separator,
            is_enabled: false,
        }
    }

    pub fn enabled_if(self, is_enabled: bool) -> Self {
        Self { is_enabled, ..self }
    }

    fn is_separator(&self) -> bool {
        self.entry == MenuEntry::Separator
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuStyle {
    #[default]
    Compact,
    /// Large icons and the name along the left side.
    Start,
}

#[derive(Clone, Debug, PartialEq)]
struct LevelModel {
    items: Vec<MenuItem>,
    selected: Option<usize>,
    first_visible: usize,
    style: MenuStyle,
}

struct Level {
    theme: Theme,
    model: LevelModel,
    rect: Rect,
    panel: Panel<LevelModel>,
}

/// Where a menu opens. It stays inside the screen.
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    /// The bottom left corner of the menu goes here.
    Above(Point<i32, Logical>),
    /// The bottom right corner of the menu goes here.
    AboveRight(Point<i32, Logical>),
    /// The top left corner of the menu goes here.
    Below(Point<i32, Logical>),
}

/// What the desktop should do after a menu handled input.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuResult {
    Nothing,
    Close,
    Choose(Action),
    /// The user typed while the Start menu was open.
    Search(char),
    EraseSearch,
}

pub struct Menu {
    theme: Theme,
    levels: Vec<Level>,
    screen: Rect,
    scale: f64,
    pub style: MenuStyle,
    /// Where the pointer was last, so a pointer at rest does not undo what the keyboard did.
    pointer: Option<Point<f64, Logical>>,
}

impl Menu {
    pub fn open(painter: &Painter, items: Vec<MenuItem>, style: MenuStyle, anchor: Anchor, screen: Rect, scale: f64) -> Self {
        let mut menu = Self {
            theme: painter.theme,
            levels: Vec::new(),
            screen,
            scale,
            style,
            pointer: None,
        };
        let size = menu_size(painter, &items, style, scale).constrain(screen);
        let corner = match anchor {
            Anchor::Above(point) => Point::from((point.x, point.y - size.1)),
            Anchor::AboveRight(point) => Point::from((point.x - size.0, point.y - size.1)),
            Anchor::Below(point) if point.y + size.1 > screen.loc.y + screen.size.h => Point::from((point.x, point.y - size.1)),
            Anchor::Below(point) => point,
        };
        menu.push_level(items, style, keep_inside(Rect::new(corner, size.into()), screen));
        menu
    }

    /// Replaces the items of the first level and keeps its bottom edge in place.
    pub fn replace_items(&mut self, painter: &Painter, items: Vec<MenuItem>, selected: Option<usize>) {
        self.levels.truncate(1);
        let level = &mut self.levels[0];
        let (width, height) = menu_size(painter, &items, self.style, self.scale).constrain(self.screen);
        let bottom = level.rect.loc.y + level.rect.size.h;
        level.rect = Rect::new((level.rect.loc.x, bottom - height).into(), (width, height).into());
        level.model = LevelModel {
            items,
            selected,
            first_visible: 0,
            style: self.style,
        };
    }

    /// Highlights a row, so the arrow keys continue from there.
    pub fn select(&mut self, index: usize) {
        if let Some(level) = self.levels.last_mut() {
            level.model.selected = Some(index);
            level.scroll_to(index);
        }
    }

    pub fn contains(&self, position: Point<f64, Logical>) -> bool {
        self.levels.iter().any(|level| level.rect.to_f64().contains(position))
    }

    /// Follows the pointer and opens the submenu under it.
    pub fn pointer_moved(&mut self, painter: &Painter, position: Point<f64, Logical>) {
        if self.pointer.replace(position) == Some(position) {
            return;
        }
        let Some(depth) = self.level_at(position) else {
            return;
        };
        let Some(index) = self.levels[depth].item_at(position) else {
            return;
        };
        if self.levels[depth].model.selected == Some(index) && self.levels.len() > depth + 1 {
            return;
        }
        self.levels.truncate(depth + 1);
        self.levels[depth].model.selected = Some(index);
        self.open_submenu(painter, depth, None);
    }

    pub fn clicked(&mut self, painter: &Painter, position: Point<f64, Logical>) -> MenuResult {
        let Some(depth) = self.level_at(position) else {
            return MenuResult::Close;
        };
        let Some(index) = self.levels[depth].item_at(position) else {
            return MenuResult::Nothing;
        };
        self.levels[depth].model.selected = Some(index);
        self.choose(painter, depth)
    }

    pub fn scrolled(&mut self, position: Point<f64, Logical>, rows: i32) {
        let Some(depth) = self.level_at(position) else {
            return;
        };
        self.levels.truncate(depth + 1);
        let level = &mut self.levels[depth];
        let last = level.last_first_visible();
        level.model.first_visible = level.model.first_visible.saturating_add_signed(rows as isize).min(last);
        level.model.selected = level.item_at(position);
    }

    pub fn key_pressed(&mut self, painter: &Painter, key: Keysym) -> MenuResult {
        let depth = self.levels.len() - 1;
        match key {
            Keysym::Escape if depth == 0 => return MenuResult::Close,
            Keysym::Escape | Keysym::Left if depth > 0 => {
                self.levels.pop();
            }
            Keysym::Down | Keysym::Tab => self.levels[depth].select_next(true),
            Keysym::Up | Keysym::ISO_Left_Tab => self.levels[depth].select_next(false),
            Keysym::Right => self.open_submenu(painter, depth, Some(0)),
            Keysym::Return | Keysym::KP_Enter => return self.choose(painter, depth),
            Keysym::BackSpace => return MenuResult::EraseSearch,
            _ => return self.letter_pressed(painter, depth, key),
        }
        MenuResult::Nothing
    }

    fn letter_pressed(&mut self, painter: &Painter, depth: usize, key: Keysym) -> MenuResult {
        let Some(letter) = key.key_char().filter(|letter| !letter.is_control()) else {
            return MenuResult::Nothing;
        };
        if self.style == MenuStyle::Start {
            return MenuResult::Search(letter);
        }
        let starts_with = |item: &MenuItem| item.is_enabled && item.label.to_lowercase().starts_with(letter.to_ascii_lowercase());
        let Some(index) = self.levels[depth].model.items.iter().position(starts_with) else {
            return MenuResult::Nothing;
        };
        self.levels[depth].model.selected = Some(index);
        self.choose(painter, depth)
    }

    fn choose(&mut self, painter: &Painter, depth: usize) -> MenuResult {
        let level = &self.levels[depth];
        let Some(item) = level
            .model
            .selected
            .and_then(|index| level.model.items.get(index))
            .filter(|item| item.is_enabled)
        else {
            return MenuResult::Nothing;
        };
        match &item.entry {
            MenuEntry::Action(action) => MenuResult::Choose(action.clone()),
            MenuEntry::Submenu(_) => {
                self.open_submenu(painter, depth, None);
                MenuResult::Nothing
            }
            MenuEntry::Separator => MenuResult::Nothing,
        }
    }

    fn open_submenu(&mut self, painter: &Painter, depth: usize, selected: Option<usize>) {
        self.levels.truncate(depth + 1);
        let level = &self.levels[depth];
        let Some(index) = level.model.selected else {
            return;
        };
        let MenuEntry::Submenu(items) = &level.model.items[index].entry else {
            return;
        };
        let items = items.clone();
        let (width, height) = menu_size(painter, &items, MenuStyle::Compact, self.scale).constrain(self.screen);
        let row = level.row(index);
        let right = level.rect.loc.x + level.rect.size.w - SUBMENU_OVERLAP_PX;
        let left = level.rect.loc.x - width + SUBMENU_OVERLAP_PX;
        let fits_right = right + width <= self.screen.loc.x + self.screen.size.w;
        let x = if fits_right || left < self.screen.loc.x { right } else { left };
        let rect = keep_inside(Rect::new((x, row.loc.y - EDGE_PX).into(), (width, height).into()), self.screen);
        self.push_level(items, MenuStyle::Compact, rect);
        if let Some(level) = self.levels.last_mut() {
            level.model.selected = selected;
        }
    }

    fn push_level(&mut self, items: Vec<MenuItem>, style: MenuStyle, rect: Rect) {
        let model = LevelModel {
            items,
            selected: None,
            first_visible: 0,
            style,
        };
        self.levels.push(Level {
            theme: self.theme,
            model,
            rect,
            panel: Panel::new(Surface::Menu),
        });
    }

    fn level_at(&self, position: Point<f64, Logical>) -> Option<usize> {
        self.levels.iter().rposition(|level| level.rect.to_f64().contains(position))
    }

    /// Paints levels that changed. Returns whether any did.
    pub fn repaint(&mut self, painter: &Painter) -> bool {
        let mut has_changed = false;
        for level in &mut self.levels {
            let (rect, scale) = (level.rect, self.scale);
            let rows = level.visible_rows();
            let has_more = level.last_first_visible() > 0;
            let last = level.last_first_visible();
            has_changed |= level.panel.show(painter, rect, scale, level.model.clone(), |canvas, model| {
                draw_level(canvas, painter, model, rect, &rows);
                if has_more {
                    draw_scroll_arrows(canvas, rect, model.first_visible > 0, model.first_visible < last);
                }
            });
        }
        has_changed
    }

    /// Returns the panels from front to back.
    pub fn panels(&self) -> impl Iterator<Item = &Panel<impl PartialEq + use<>>> {
        self.levels.iter().rev().map(|level| &level.panel)
    }
}

impl Level {
    fn row_height(&self, index: usize) -> i32 {
        row_height(&self.model.items[index], self.model.style, self.theme)
    }

    /// Returns the area rows are drawn in.
    fn body(&self) -> Rect {
        let banner = if self.model.style == MenuStyle::Start { BANNER_PX } else { 0 };
        let inner = inset(self.rect, EDGE_PX);
        let arrows = if self.is_too_tall() { SCROLL_ROW_PX } else { 0 };
        Rect::new(
            (inner.loc.x + banner, inner.loc.y + arrows).into(),
            (inner.size.w - banner, inner.size.h - 2 * arrows).into(),
        )
    }

    fn is_too_tall(&self) -> bool {
        rows_height(&self.model.items, self.model.style, self.theme) > self.rect.size.h - 2 * EDGE_PX
    }

    /// Returns the largest scroll position, which shows the last item at the bottom.
    fn last_first_visible(&self) -> usize {
        if !self.is_too_tall() {
            return 0;
        }
        let mut room = self.rect.size.h - 2 * (EDGE_PX + SCROLL_ROW_PX);
        let count = self.model.items.len();
        let fitting = (0..count).rev().take_while(|index| {
            room -= self.row_height(*index);
            room >= 0
        });
        count - fitting.count()
    }

    fn visible_rows(&self) -> Vec<(usize, Rect)> {
        let body = self.body();
        let mut y = body.loc.y;
        let mut rows = Vec::new();
        for index in self.model.first_visible..self.model.items.len() {
            let height = self.row_height(index);
            if y + height > body.loc.y + body.size.h {
                break;
            }
            rows.push((index, Rect::new((body.loc.x, y).into(), (body.size.w, height).into())));
            y += height;
        }
        rows
    }

    fn row(&self, index: usize) -> Rect {
        self.visible_rows()
            .into_iter()
            .find(|(row, _)| *row == index)
            .map_or(self.body(), |(_, rect)| rect)
    }

    fn item_at(&self, position: Point<f64, Logical>) -> Option<usize> {
        let row = self
            .visible_rows()
            .into_iter()
            .find(|(_, rect)| rect.to_f64().contains(position))?
            .0;
        (!self.model.items[row].is_separator()).then_some(row)
    }

    fn select_next(&mut self, forward: bool) {
        let count = self.model.items.len();
        let start = self.model.selected;
        let step = |index: usize| {
            if forward {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            }
        };
        let mut index = start.map_or(if forward { 0 } else { count - 1 }, step);
        for _ in 0..count {
            if !self.model.items[index].is_separator() {
                break;
            }
            index = step(index);
        }
        self.model.selected = Some(index);
        self.scroll_to(index);
    }

    fn scroll_to(&mut self, index: usize) {
        if index < self.model.first_visible {
            self.model.first_visible = index;
        }
        while !self.visible_rows().iter().any(|(row, _)| *row == index) && self.model.first_visible < index {
            self.model.first_visible += 1;
        }
    }
}

trait Constrain {
    fn constrain(self, screen: Rect) -> Self;
}

impl Constrain for (i32, i32) {
    fn constrain(self, screen: Rect) -> Self {
        (self.0.min(screen.size.w), self.1.min(screen.size.h))
    }
}

fn row_height(item: &MenuItem, style: MenuStyle, theme: Theme) -> i32 {
    match style {
        _ if item.is_separator() => SEPARATOR_PX,
        MenuStyle::Start => TALL_ROW_PX,
        MenuStyle::Compact => theme.metrics().menu_row_px,
    }
}

fn rows_height(items: &[MenuItem], style: MenuStyle, theme: Theme) -> i32 {
    items.iter().map(|item| row_height(item, style, theme)).sum()
}

fn menu_size(painter: &Painter, items: &[MenuItem], style: MenuStyle, scale: f64) -> (i32, i32) {
    let measure = painter.measure(scale);
    let label = items
        .iter()
        .map(|item| measure.text_width(&item.label, Weight::Regular))
        .max()
        .unwrap_or(0)
        .min(MAX_LABEL_PX);
    let (banner, icons) = match style {
        MenuStyle::Start => (BANNER_PX, TALL_ICON_COLUMN_PX),
        MenuStyle::Compact => (0, ICON_COLUMN_PX),
    };
    (
        label + icons + ARROW_COLUMN_PX + banner + 2 * EDGE_PX,
        rows_height(items, style, painter.theme) + 2 * EDGE_PX,
    )
}

/// Moves a rectangle the shortest distance that puts it inside the screen.
pub fn keep_inside(rect: Rect, screen: Rect) -> Rect {
    let clamp = |start: i32, length: i32, low: i32, room: i32| start.min(low + room - length).max(low);
    let x = clamp(rect.loc.x, rect.size.w, screen.loc.x, screen.size.w);
    let y = clamp(rect.loc.y, rect.size.h, screen.loc.y, screen.size.h);
    Rect::new((x, y).into(), rect.size)
}

fn draw_level(canvas: &mut Canvas, painter: &Painter, model: &LevelModel, rect: Rect, rows: &[(usize, Rect)]) {
    let palette = canvas.palette;
    canvas.menu_panel(rect);
    if model.style == MenuStyle::Start {
        let inner = inset(rect, EDGE_PX);
        let banner = Rect::new(inner.loc, (BANNER_PX - 2, inner.size.h).into());
        canvas.fill(banner, palette.active_title);
        let text = Rect::new(banner.loc, (banner.size.w, banner.size.h - 8).into());
        canvas.rising_text("ntrwm", text, TextStyle::new(palette.active_title_text).bold());
    }
    for (index, row) in rows {
        draw_item(
            canvas,
            painter,
            &model.items[*index],
            *row,
            model.selected == Some(*index),
            model.style,
        );
    }
}

fn draw_item(canvas: &mut Canvas, painter: &Painter, item: &MenuItem, row: Rect, is_selected: bool, style: MenuStyle) {
    let palette = canvas.palette;
    if item.is_separator() {
        let line = Rect::new((row.loc.x + 1, row.loc.y + SEPARATOR_PX / 2).into(), (row.size.w - 2, 1).into());
        match canvas.theme.look {
            Look::Classic => canvas.separator(line.loc - Point::from((0, 1)), line.size.w),
            Look::Eleven => canvas.tint(line, 0, palette.menu_outline, 170),
            _ => {
                let start = ICON_COLUMN_PX;
                let inner = Rect::new(line.loc + Point::from((start, 0)), (line.size.w - start - 6, 1).into());
                canvas.tint(inner, 0, palette.menu_outline, 130);
            }
        }
        return;
    }
    if is_selected {
        match canvas.theme.look {
            Look::Seven => {
                let area = inset(row, 1);
                canvas.gradient(area, 2, (palette.menu_hover, 90), (palette.menu_hover, 255));
                canvas.outline_faint(area, 2, palette.selection, 130);
            }
            Look::Eight => {
                canvas.fill(row, palette.menu_hover);
                canvas.outline_faint(row, 0, palette.selection, 150);
            }
            Look::Eleven => {
                let area = Rect::new(row.loc + Point::from((2, 1)), (row.size.w - 4, row.size.h - 2).into());
                canvas.round_fill(area, canvas.metrics.control_corner_px, palette.menu_hover);
            }
            Look::Ten => canvas.fill(row, palette.menu_hover),
            Look::Classic => canvas.fill(row, palette.hover),
            Look::Cinnamon => {
                let area = Rect::new(row.loc + Point::from((2, 1)), (row.size.w - 4, row.size.h - 2).into());
                canvas.round_fill(area, canvas.metrics.control_corner_px, palette.selection);
            }
        }
    }
    let text_color = match (is_selected, canvas.theme.look) {
        (true, Look::Cinnamon) => palette.selection_text,
        (true, _) => palette.hover_text,
        (false, _) => palette.face_text,
    };
    let (icon_px, icon_column) = match style {
        MenuStyle::Start => (metrics::LARGE_ICON_PX, TALL_ICON_COLUMN_PX),
        MenuStyle::Compact => (metrics::SMALL_ICON_PX, ICON_COLUMN_PX),
    };
    let icon_corner = Point::from((row.loc.x + (icon_column - icon_px) / 2, row.loc.y + (row.size.h - icon_px) / 2));
    let icon_center = Point::from((row.loc.x + icon_column / 2, row.loc.y + row.size.h / 2));
    match &item.icon {
        MenuIcon::None => {}
        MenuIcon::Check => canvas.check_mark(icon_center, text_color),
        MenuIcon::Radio => canvas.fill(Rect::new(icon_center - Point::from((2, 2)), (5, 5).into()), text_color),
        icon => {
            if let Some(bitmap) = icon_bitmap(painter, icon, scaled(icon_px, canvas.scale), text_color) {
                canvas.bitmap(&bitmap, icon_corner);
            }
        }
    }
    let label_width = row.size.w - icon_column - ARROW_COLUMN_PX + 8;
    let label = Rect::new((row.loc.x + icon_column, row.loc.y).into(), (label_width, row.size.h).into());
    if item.is_enabled {
        canvas.text(&item.label, label, TextStyle::new(text_color));
    } else {
        canvas.disabled_text(&item.label, label, Align::Left);
    }
    if matches!(item.entry, MenuEntry::Submenu(_)) {
        let center = (row.loc.x + row.size.w - 12, icon_center.y).into();
        if matches!(canvas.theme.look, Look::Ten | Look::Eleven | Look::Cinnamon) {
            canvas.chevron(center, false, text_color);
        } else {
            canvas.arrow_right(center, text_color);
        }
    }
}

fn icon_bitmap(painter: &Painter, icon: &MenuIcon, size_px: i32, color: Color) -> Option<std::rc::Rc<Bitmap>> {
    match icon {
        MenuIcon::BuiltIn(name) => Some(painter.icons.built_in(name, size_px, color)),
        MenuIcon::App(name) => Some(painter.icons.application(name, size_px)),
        MenuIcon::None | MenuIcon::Check | MenuIcon::Radio => None,
    }
}

fn draw_scroll_arrows(canvas: &mut Canvas, rect: Rect, can_go_up: bool, can_go_down: bool) {
    let palette = canvas.palette;
    let center_x = rect.loc.x + rect.size.w / 2;
    let color = |is_active: bool| if is_active { palette.face_text } else { palette.disabled_text };
    canvas.arrow_vertical((center_x, rect.loc.y + EDGE_PX + SCROLL_ROW_PX / 2).into(), true, color(can_go_up));
    canvas.arrow_vertical(
        (center_x, rect.loc.y + rect.size.h - EDGE_PX - SCROLL_ROW_PX / 2).into(),
        false,
        color(can_go_down),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{taskbar::TaskbarSide, theme::ThemeKind};

    fn painter() -> Painter {
        let theme = Theme {
            look: Look::Classic,
            kind: ThemeKind::Light,
        };
        Painter::new(theme, TaskbarSide::Bottom)
    }

    fn item(label: &str) -> MenuItem {
        MenuItem::new(label, MenuIcon::None, Action::LaunchApp(label.into()))
    }

    fn open(items: Vec<MenuItem>) -> Menu {
        Menu::open(
            &painter(),
            items,
            MenuStyle::Compact,
            Anchor::Above((0, 570).into()),
            Rect::from_size((800, 570).into()),
            1.0,
        )
    }

    #[test]
    fn keyboard_skips_separators_and_opens_submenus() {
        let items = vec![
            MenuItem::separator(),
            MenuItem::submenu("More", MenuIcon::None, vec![item("Inner")]),
            item("Last"),
        ];
        let mut menu = open(items);
        let painter = painter();
        menu.key_pressed(&painter, Keysym::Down);
        menu.key_pressed(&painter, Keysym::Right);
        assert_eq!(
            menu.key_pressed(&painter, Keysym::Return),
            MenuResult::Choose(Action::LaunchApp("Inner".into()))
        );
        menu.key_pressed(&painter, Keysym::Escape);
        menu.key_pressed(&painter, Keysym::Down);
        assert_eq!(
            menu.key_pressed(&painter, Keysym::Return),
            MenuResult::Choose(Action::LaunchApp("Last".into()))
        );
    }

    #[test]
    fn long_menus_scroll_to_the_last_item() {
        let mut menu = open((0..100).map(|index| item(&index.to_string())).collect());
        assert!(menu.levels[0].rect.size.h <= 570);
        menu.scrolled((20.0, 100.0).into(), 1000);
        let rows = menu.levels[0].visible_rows();
        assert_eq!(rows.last().unwrap().0, 99);
    }

    #[test]
    fn a_resting_pointer_does_not_reopen_a_submenu_closed_with_the_keyboard() {
        let painter = painter();
        let items = vec![MenuItem::submenu("More", MenuIcon::None, vec![item("Deep")])];
        let mut menu = open(items);
        let over_first_row = menu.levels[0].row(0).loc.to_f64() + Point::from((5.0, 5.0));
        menu.pointer_moved(&painter, over_first_row);
        assert_eq!(menu.levels.len(), 2);
        menu.key_pressed(&painter, Keysym::Escape);
        menu.pointer_moved(&painter, over_first_row);
        assert_eq!(menu.levels.len(), 1);
    }

    #[test]
    fn disabled_items_cannot_be_chosen() {
        let mut menu = open(vec![item("Off").enabled_if(false)]);
        assert_eq!(menu.clicked(&painter(), (20.0, 560.0).into()), MenuResult::Nothing);
    }

    #[test]
    fn clicks_outside_close_the_menu() {
        assert_eq!(open(vec![item("A")]).clicked(&painter(), (700.0, 10.0).into()), MenuResult::Close);
    }
}
