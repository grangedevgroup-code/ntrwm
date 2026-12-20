//! Icons on the desktop background.

use std::{
    fs,
    path::{Path, PathBuf},
};

use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Rect, TextStyle, scaled},
    panel::{Painter, Panel},
    text::Weight,
    theme::{Color, Look},
};
use crate::{
    action::Action,
    apps::{link_address, parse_app},
    config::{DesktopSettings, home_folder},
    files::picture_for,
};

/// Space around and below an icon for its name.
const CELL_PADDING_PX: (i32, i32) = (52, 46);
const MARGIN_PX: i32 = 8;
const LINE_PX: i32 = 15;
const MAX_LABEL_LINES: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub enum IconPicture {
    BuiltIn(&'static str),
    App(String),
}

#[derive(Clone, Debug, PartialEq)]
struct IconModel {
    label: String,
    picture: IconPicture,
    is_selected: bool,
    is_hovered: bool,
}

/// What a desktop icon stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum IconKind {
    Place,
    Trash,
    File(PathBuf),
}

/// An icon and what opening it does.
#[derive(Clone, Debug, PartialEq)]
pub struct IconTarget {
    pub kind: IconKind,
    pub action: Action,
}

struct DesktopIcon {
    model: IconModel,
    target: IconTarget,
    rect: Rect,
    panel: Panel<IconModel>,
}

/// Color of the box around an icon that is in use.
const SELECTED_CELL: Color = Color(0x7FBCEF);
/// Offsets and opacities of the black copies that blur into a soft shadow under a label.
const LABEL_SHADOW: [((i32, i32), u8); 9] = [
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
const BOX_OPACITY: u8 = 70;

/// How a click changes the icons that are selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Selects only the icon.
    Only,
    /// Keeps the selection when it has the icon, as a right click does.
    KeepIfSelected,
    /// Selects or unselects one icon and keeps the others, as Ctrl does.
    Toggle,
    /// Selects every icon from the last one picked, as Shift does.
    Range,
}

/// A direction for the arrow keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
    First,
    Last,
}

#[derive(Default)]
pub struct Desktop {
    icon_px: i32,
    icons: Vec<DesktopIcon>,
    /// The icon the keyboard acts on.
    focus: Option<usize>,
    /// Where a range picked with Shift starts.
    anchor: Option<usize>,
    /// The box the pointer is dragging to select icons.
    selection_box: Option<Rect>,
    box_panel: Panel<Option<Rect>>,
    /// Icons that were selected before Ctrl started a box.
    kept: Vec<usize>,
}

pub fn desktop_folder() -> PathBuf {
    home_folder().join("Desktop")
}

pub fn trash_folder() -> PathBuf {
    home_folder().join(".local/share/Trash/files")
}

impl Desktop {
    /// Lightens the icon under the pointer. Returns whether that changed.
    pub fn hover(&mut self, position: Option<Point<f64, Logical>>) -> bool {
        let mut has_changed = false;
        for icon in &mut self.icons {
            let is_hovered = position.is_some_and(|position| icon.rect.to_f64().contains(position));
            has_changed |= icon.model.is_hovered != is_hovered;
            icon.model.is_hovered = is_hovered;
        }
        has_changed
    }

    /// Reads the desktop folder again.
    pub fn reload(&mut self, settings: &DesktopSettings) {
        let focused = self.selected().cloned();
        let anchor = self.anchor.and_then(|index| self.icons.get(index)).map(|icon| icon.target.clone());
        let mut old: Vec<DesktopIcon> = std::mem::take(&mut self.icons);
        self.icon_px = settings.icon_px;
        let mut entries = Vec::new();
        if settings.show_icons {
            let place = |label: &str, picture, kind, path| Entry {
                label: label.to_owned(),
                picture: IconPicture::BuiltIn(picture),
                target: IconTarget {
                    kind,
                    action: Action::OpenPath(path),
                },
            };
            let trash = if trash_is_empty() { "trash" } else { "trash-full" };
            entries.push(place("Computer", "computer", IconKind::Place, "/".into()));
            entries.push(place("My Documents", "documents", IconKind::Place, home_folder()));
            entries.push(place("Trash", trash, IconKind::Trash, trash_folder()));
            let files = fs::read_dir(desktop_folder()).into_iter().flatten().flatten();
            let mut files: Vec<PathBuf> = files.map(|entry| entry.path()).collect();
            files.sort_by_cached_key(|path| sort_key(path, &settings.sort_by));
            entries.extend(files.iter().filter_map(|path| file_entry(path)));
        }
        self.icons = entries
            .into_iter()
            .map(|entry| {
                let previous = old
                    .iter()
                    .position(|icon| icon.target == entry.target)
                    .map(|index| old.swap_remove(index));
                let (is_selected, panel) = previous.map_or((false, Panel::default()), |icon| (icon.model.is_selected, icon.panel));
                DesktopIcon {
                    model: IconModel {
                        is_hovered: false,
                        is_selected,
                        label: entry.label,
                        picture: entry.picture,
                    },
                    target: entry.target,
                    rect: Rect::default(),
                    panel,
                }
            })
            .collect();
        let index_of = |target: Option<IconTarget>| target.and_then(|target| self.icons.iter().position(|icon| icon.target == target));
        self.focus = index_of(focused);
        self.anchor = index_of(anchor);
        self.kept.clear();
    }

    /// Returns the icon the keyboard acts on.
    pub fn selected(&self) -> Option<&IconTarget> {
        let focused = self
            .focus
            .and_then(|index| self.icons.get(index))
            .filter(|icon| icon.model.is_selected);
        let first = || self.icons.iter().find(|icon| icon.model.is_selected);
        focused.or_else(first).map(|icon| &icon.target)
    }

    /// Returns where the selected icon the keyboard is on sits.
    pub fn focused_rect(&self) -> Option<Rect> {
        let icon = self.focus.and_then(|index| self.icons.get(index));
        icon.filter(|icon| icon.model.is_selected).map(|icon| icon.rect)
    }

    /// Returns every selected icon.
    pub fn selection(&self) -> Vec<IconTarget> {
        self.icons
            .iter()
            .filter(|icon| icon.model.is_selected)
            .map(|icon| icon.target.clone())
            .collect()
    }

    /// Returns the files of the selected icons, leaving out places and the trash.
    pub fn selected_files(&self) -> Vec<PathBuf> {
        let files = self.icons.iter().filter(|icon| icon.model.is_selected);
        files
            .filter_map(|icon| match &icon.target.kind {
                IconKind::File(path) => Some(path.clone()),
                IconKind::Place | IconKind::Trash => None,
            })
            .collect()
    }

    pub fn select_all(&mut self) {
        self.icons.iter_mut().for_each(|icon| icon.model.is_selected = true);
        self.focus = self.focus.or((!self.icons.is_empty()).then_some(0));
    }

    pub fn clear_selection(&mut self) {
        self.icons.iter_mut().for_each(|icon| icon.model.is_selected = false);
    }

    /// Moves the keyboard to the next icon in a direction, and selects it alone or adds the range to it.
    pub fn step(&mut self, step: Step, extends: bool) {
        let Some(current) = self.focus.filter(|index| *index < self.icons.len()) else {
            if !self.icons.is_empty() {
                self.pick(0, Pick::Only);
            }
            return;
        };
        let next = match step {
            Step::First => Some(0),
            Step::Last => Some(self.icons.len() - 1),
            _ => self.closest(current, step),
        };
        if let Some(next) = next {
            self.pick(next, if extends { Pick::Range } else { Pick::Only });
        }
    }

    /// Returns the nearest icon in a direction, preferring the same row or column.
    fn closest(&self, from: usize, step: Step) -> Option<usize> {
        let center = |rect: Rect| (rect.loc.x + rect.size.w / 2, rect.loc.y + rect.size.h / 2);
        let (x, y) = center(self.icons[from].rect);
        let distance = |rect: Rect| {
            let (other_x, other_y) = center(rect);
            let (along, across) = match step {
                Step::Up => (y - other_y, x - other_x),
                Step::Down => (other_y - y, x - other_x),
                Step::Left => (x - other_x, y - other_y),
                Step::Right | Step::First | Step::Last => (other_x - x, y - other_y),
            };
            (along > 0).then_some(along + 3 * across.abs())
        };
        let candidates = self
            .icons
            .iter()
            .enumerate()
            .filter_map(|(index, icon)| Some((distance(icon.rect)?, index)));
        candidates.min_by_key(|(distance, _)| *distance).map(|(_, index)| index)
    }

    /// Selects the next icon whose name starts with a letter, after the one the keyboard is on.
    pub fn jump_to(&mut self, letter: char) {
        let letter = letter.to_lowercase().next().unwrap_or(letter);
        let starts = |icon: &DesktopIcon| icon.model.label.to_lowercase().starts_with(letter);
        let after = self.focus.map_or(0, |index| index + 1);
        let count = self.icons.len();
        let next = (0..count)
            .map(|offset| (after + offset) % count)
            .find(|index| starts(&self.icons[*index]));
        if let Some(next) = next {
            self.pick(next, Pick::Only);
        }
    }

    fn pick(&mut self, index: usize, pick: Pick) {
        match pick {
            Pick::Only => {
                self.clear_selection();
                self.icons[index].model.is_selected = true;
                self.anchor = Some(index);
            }
            Pick::KeepIfSelected if self.icons[index].model.is_selected => {}
            Pick::KeepIfSelected => return self.pick(index, Pick::Only),
            Pick::Toggle => {
                let icon = &mut self.icons[index].model;
                icon.is_selected = !icon.is_selected;
                self.anchor = Some(index);
            }
            Pick::Range => {
                let anchor = self
                    .anchor
                    .or(self.focus)
                    .filter(|anchor| *anchor < self.icons.len())
                    .unwrap_or(index);
                let range = anchor.min(index)..=anchor.max(index);
                for (other, icon) in self.icons.iter_mut().enumerate() {
                    icon.model.is_selected = range.contains(&other);
                }
                self.anchor = Some(anchor);
            }
        }
        self.focus = Some(index);
    }

    /// Starts a selection box where the pointer went down on the empty desktop.
    pub fn start_box(&mut self, position: Point<f64, Logical>, keeps_selection: bool) {
        self.kept = if keeps_selection {
            (0..self.icons.len()).filter(|index| self.icons[*index].model.is_selected).collect()
        } else {
            self.clear_selection();
            Vec::new()
        };
        self.selection_box = Some(Rect::new(position.to_i32_round(), (0, 0).into()));
    }

    /// Stretches the selection box to the pointer and selects the icons it touches.
    pub fn stretch_box(&mut self, start: Point<f64, Logical>, position: Point<f64, Logical>) {
        let (start, end) = (start.to_i32_round::<i32>(), position.to_i32_round::<i32>());
        let corner = Point::from((start.x.min(end.x), start.y.min(end.y)));
        let size = ((start.x - end.x).abs(), (start.y - end.y).abs());
        let area = Rect::new(corner, size.into());
        self.selection_box = Some(area);
        for (index, icon) in self.icons.iter_mut().enumerate() {
            let touches = icon.rect.overlaps(area);
            icon.model.is_selected = touches != self.kept.contains(&index);
            if touches {
                self.focus = Some(index);
            }
        }
    }

    pub fn finish_box(&mut self) {
        self.selection_box = None;
        self.kept.clear();
    }

    /// Arranges the icons in columns and paints those that changed.
    pub fn repaint(&mut self, painter: &Painter, area: Rect, scale: f64) -> bool {
        let icon_px = self.icon_px;
        let (cell_width, cell_height) = (icon_px + CELL_PADDING_PX.0, icon_px + CELL_PADDING_PX.1);
        let rows = ((area.size.h - MARGIN_PX) / cell_height).max(1) as usize;
        let mut has_changed = false;
        for (index, icon) in self.icons.iter_mut().enumerate() {
            let cell = Point::from(((index / rows) as i32 * cell_width, (index % rows) as i32 * cell_height));
            let rect = Rect::new(
                area.loc + Point::from((MARGIN_PX, MARGIN_PX)) + cell,
                (cell_width, cell_height).into(),
            );
            icon.rect = rect;
            has_changed |= icon.panel.show(painter, rect, scale, icon.model.clone(), |canvas, model| {
                let palette = canvas.palette;
                let is_classic = canvas.theme.look == Look::Classic;
                if !is_classic && (model.is_selected || model.is_hovered) {
                    let corner_px = canvas.metrics.control_corner_px;
                    let opacity = if model.is_selected { 90 } else { 45 };
                    canvas.tint(rect, corner_px, SELECTED_CELL, opacity);
                    canvas.outline_faint(rect, corner_px, SELECTED_CELL, opacity + 60);
                }
                let size_px = scaled(icon_px, canvas.scale);
                let picture = match &model.picture {
                    IconPicture::BuiltIn(name) => painter.icons.built_in(name, size_px, canvas.palette.desktop_text),
                    IconPicture::App(name) => painter.icons.application(name, size_px),
                };
                canvas.bitmap(&picture, rect.loc + Point::from(((cell_width - icon_px) / 2, 4)));
                let max_width = (cell_width - 6) as f32 * canvas.scale as f32;
                let mut lines = canvas.fonts.wrap(&model.label, Weight::Regular, canvas.font_px(), max_width);
                if lines.len() > MAX_LABEL_LINES {
                    let rest = lines.split_off(MAX_LABEL_LINES - 1).join(" ");
                    lines.push(rest);
                }
                for (line_index, line) in lines.iter().enumerate() {
                    let width = (canvas.text_width(line, Weight::Regular) + 4).min(cell_width - 2);
                    let corner = ((cell_width - width) / 2, icon_px + 9 + line_index as i32 * LINE_PX);
                    let label = Rect::new(rect.loc + Point::from(corner), (width, LINE_PX).into());
                    let has_bar = model.is_selected && is_classic;
                    if has_bar {
                        canvas.fill(label, palette.selection);
                    } else {
                        for (offset, opacity) in LABEL_SHADOW {
                            let shadow = Rect::new(label.loc + Point::from(offset), label.size);
                            canvas.text(line, shadow, TextStyle::new(Color(0)).aligned(Align::Center).faded(opacity));
                        }
                    }
                    let color = if has_bar { palette.selection_text } else { palette.desktop_text };
                    canvas.text(line, label, TextStyle::new(color).aligned(Align::Center));
                }
            });
        }
        has_changed
    }

    /// Picks the icon at a position and returns what it stands for, or clears the selection when there is none.
    pub fn select_at(&mut self, position: Point<f64, Logical>, pick: Pick) -> Option<IconTarget> {
        let Some(index) = self.icons.iter().position(|icon| icon.rect.to_f64().contains(position)) else {
            if matches!(pick, Pick::Only | Pick::KeepIfSelected) {
                self.clear_selection();
            }
            return None;
        };
        self.pick(index, pick);
        Some(self.icons[index].target.clone())
    }

    pub fn panels(&self) -> impl Iterator<Item = &Panel<impl PartialEq + use<>>> {
        self.icons.iter().map(|icon| &icon.panel)
    }

    /// Paints the selection box and returns whether it changed.
    pub fn repaint_box(&mut self, painter: &Painter, scale: f64) -> bool {
        let Some(area) = self.selection_box.filter(|area| area.size.w > 0 && area.size.h > 0) else {
            let had_box = self.box_panel.is_shown();
            self.box_panel = Panel::default();
            return had_box;
        };
        self.box_panel.show(painter, area, scale, Some(area), |canvas, _| {
            if canvas.theme.look == Look::Classic {
                canvas.focus_rectangle(area, canvas.palette.desktop_text);
                return;
            }
            canvas.tint(area, 0, canvas.palette.selection, BOX_OPACITY);
            canvas.outline(area, 0, canvas.palette.selection);
        })
    }

    pub fn box_panel(&self) -> &Panel<impl PartialEq + use<>> {
        &self.box_panel
    }
}

struct Entry {
    label: String,
    picture: IconPicture,
    target: IconTarget,
}

fn trash_is_empty() -> bool {
    fs::read_dir(trash_folder()).is_ok_and(|mut files| files.next().is_none()) || !trash_folder().exists()
}

/// Folders come first, then files by the chosen order and their name.
fn sort_key(path: &Path, order: &str) -> (bool, u64, String, String) {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let details = fs::metadata(path).ok();
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let changed = details.as_ref().and_then(|details| details.modified().ok());
    let age = changed.and_then(|changed| changed.elapsed().ok()).unwrap_or_default().as_secs();
    let (number, text) = match order {
        "size" => (details.map_or(0, |details| details.len()), String::new()),
        "type" => (0, ending),
        "date" => (age, String::new()),
        _ => (0, String::new()),
    };
    (!path.is_dir(), number, text, name)
}

fn file_entry(path: &Path) -> Option<Entry> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    if name.starts_with('.') {
        return None;
    }
    let kind = IconKind::File(path.to_owned());
    if path.extension().is_some_and(|extension| extension == "desktop") {
        let id = path.to_string_lossy().into_owned();
        let text = fs::read_to_string(path).ok()?;
        if let Some(address) = link_address(&text) {
            return Some(Entry {
                label: name.trim_end_matches(".desktop").to_owned(),
                picture: IconPicture::BuiltIn("html"),
                target: IconTarget {
                    kind,
                    action: Action::OpenPath(address.into()),
                },
            });
        }
        let app = parse_app(id, &text)?;
        return Some(Entry {
            label: app.name,
            picture: IconPicture::App(app.icon),
            target: IconTarget {
                kind,
                action: Action::LaunchApp(app.id),
            },
        });
    }
    Some(Entry {
        label: name,
        picture: IconPicture::BuiltIn(picture_for(path)),
        target: IconTarget {
            kind,
            action: Action::OpenPath(path.to_owned()),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL_PX: i32 = 80;

    /// Returns a desktop with icons in columns of three.
    fn desktop(count: usize) -> Desktop {
        let icon = |index: usize| DesktopIcon {
            model: IconModel {
                label: format!("{}{index}", (b'a' + index as u8) as char),
                picture: IconPicture::BuiltIn("file"),
                is_selected: false,
                is_hovered: false,
            },
            target: IconTarget {
                kind: IconKind::File(PathBuf::from(format!("/desktop/{index}"))),
                action: Action::OpenPath(PathBuf::from(format!("/desktop/{index}"))),
            },
            rect: Rect::new(
                ((index / 3) as i32 * CELL_PX, (index % 3) as i32 * CELL_PX).into(),
                (CELL_PX, CELL_PX).into(),
            ),
            panel: Panel::default(),
        };
        Desktop {
            icons: (0..count).map(icon).collect(),
            ..Desktop::default()
        }
    }

    fn selected(desktop: &Desktop) -> Vec<usize> {
        (0..desktop.icons.len())
            .filter(|index| desktop.icons[*index].model.is_selected)
            .collect()
    }

    fn center(index: usize) -> Point<f64, Logical> {
        let column = (index / 3) as i32 * CELL_PX + CELL_PX / 2;
        let row = (index % 3) as i32 * CELL_PX + CELL_PX / 2;
        (f64::from(column), f64::from(row)).into()
    }

    #[test]
    fn select_all_picks_every_icon() {
        let mut desktop = desktop(5);
        desktop.select_all();
        assert_eq!(selected(&desktop), vec![0, 1, 2, 3, 4]);
        assert_eq!(desktop.selected_files().len(), 5);
    }

    #[test]
    fn ctrl_and_shift_clicks_build_a_selection() {
        let mut desktop = desktop(6);
        desktop.select_at(center(1), Pick::Only);
        desktop.select_at(center(4), Pick::Range);
        assert_eq!(selected(&desktop), vec![1, 2, 3, 4]);
        desktop.select_at(center(2), Pick::Toggle);
        assert_eq!(selected(&desktop), vec![1, 3, 4]);
        desktop.select_at(center(3), Pick::KeepIfSelected);
        assert_eq!(
            selected(&desktop),
            vec![1, 3, 4],
            "a right click on a selected icon keeps the others"
        );
        desktop.select_at((1000.0, 1000.0).into(), Pick::Only);
        assert!(selected(&desktop).is_empty(), "a click on the empty desktop clears the selection");
    }

    #[test]
    fn arrow_keys_follow_rows_and_columns() {
        let mut desktop = desktop(6);
        desktop.step(Step::Down, false);
        assert_eq!(selected(&desktop), vec![0]);
        desktop.step(Step::Down, false);
        assert_eq!(selected(&desktop), vec![1]);
        desktop.step(Step::Right, true);
        assert_eq!(
            selected(&desktop),
            vec![1, 2, 3, 4],
            "Shift extends from the last icon picked without it"
        );
        desktop.step(Step::Last, false);
        assert_eq!(selected(&desktop), vec![5]);
    }

    #[test]
    fn a_selection_box_picks_the_icons_it_touches() {
        let mut desktop = desktop(6);
        desktop.start_box((10.0, 10.0).into(), false);
        desktop.stretch_box((10.0, 10.0).into(), (100.0, 100.0).into());
        assert_eq!(selected(&desktop), vec![0, 1, 3, 4]);
        desktop.stretch_box((10.0, 10.0).into(), (20.0, 20.0).into());
        assert_eq!(selected(&desktop), vec![0], "shrinking the box lets go of icons");
        desktop.finish_box();
        assert!(desktop.selection_box.is_none());
    }

    #[test]
    fn typing_a_letter_jumps_to_the_next_matching_icon() {
        let mut desktop = desktop(4);
        desktop.jump_to('C');
        assert_eq!(selected(&desktop), vec![2]);
    }
}
