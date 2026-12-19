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
/// Where copies of a label are drawn in black behind it.
const LABEL_SHADOW_PX: [(i32, i32); 3] = [(1, 1), (0, 1), (0, 2)];

#[derive(Default)]
pub struct Desktop {
    icon_px: i32,
    icons: Vec<DesktopIcon>,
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
        let selected = self.selected().cloned();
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
            .map(|entry| DesktopIcon {
                model: IconModel {
                    is_hovered: false,
                    is_selected: selected.as_ref() == Some(&entry.target),
                    label: entry.label,
                    picture: entry.picture,
                },
                target: entry.target,
                rect: Rect::default(),
                panel: Panel::default(),
            })
            .collect();
    }

    pub fn selected(&self) -> Option<&IconTarget> {
        self.icons.iter().find(|icon| icon.model.is_selected).map(|icon| &icon.target)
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
                        for offset in LABEL_SHADOW_PX {
                            let shadow = Rect::new(label.loc + Point::from(offset), label.size);
                            canvas.text(line, shadow, TextStyle::new(Color(0)).aligned(Align::Center));
                        }
                    }
                    let color = if has_bar { palette.selection_text } else { palette.desktop_text };
                    canvas.text(line, label, TextStyle::new(color).aligned(Align::Center));
                }
            });
        }
        has_changed
    }

    /// Selects the icon at a position, or none. Returns what the icon stands for.
    pub fn select_at(&mut self, position: Point<f64, Logical>) -> Option<IconTarget> {
        let mut target = None;
        for icon in &mut self.icons {
            icon.model.is_selected = icon.rect.to_f64().contains(position);
            if icon.model.is_selected {
                target = Some(icon.target.clone());
            }
        }
        target
    }

    pub fn panels(&self) -> impl Iterator<Item = &Panel<impl PartialEq + use<>>> {
        self.icons.iter().map(|icon| &icon.panel)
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
