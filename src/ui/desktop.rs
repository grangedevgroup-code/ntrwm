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
    theme::metrics,
};
use crate::{action::Action, apps::parse_app, config::home_folder};

const CELL_WIDTH_PX: i32 = 84;
const CELL_HEIGHT_PX: i32 = 78;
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
}

struct DesktopIcon {
    model: IconModel,
    action: Action,
    rect: Rect,
    panel: Panel<IconModel>,
}

#[derive(Default)]
pub struct Desktop {
    icons: Vec<DesktopIcon>,
}

pub fn desktop_folder() -> PathBuf {
    home_folder().join("Desktop")
}

pub fn trash_folder() -> PathBuf {
    home_folder().join(".local/share/Trash/files")
}

impl Desktop {
    /// Reads the desktop folder again.
    pub fn reload(&mut self) {
        let built_in = |label: &str, picture, action| (label.to_owned(), IconPicture::BuiltIn(picture), action);
        let mut entries = vec![
            built_in("Computer", "computer", Action::OpenPath("/".into())),
            built_in("My Documents", "documents", Action::OpenPath(home_folder())),
            built_in("Trash", "trash", Action::OpenPath(trash_folder())),
        ];
        let mut files: Vec<PathBuf> = fs::read_dir(desktop_folder())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        files.sort();
        entries.extend(files.iter().filter_map(|path| file_entry(path)));
        let selected = self
            .icons
            .iter()
            .find(|icon| icon.model.is_selected)
            .map(|icon| icon.model.label.clone());
        self.icons = entries
            .into_iter()
            .map(|(label, picture, action)| DesktopIcon {
                model: IconModel {
                    is_selected: selected.as_ref() == Some(&label),
                    label,
                    picture,
                },
                action,
                rect: Rect::default(),
                panel: Panel::default(),
            })
            .collect();
    }

    /// Arranges the icons in columns and paints those that changed.
    pub fn repaint(&mut self, painter: &Painter, area: Rect, scale: f64) -> bool {
        let rows = ((area.size.h - MARGIN_PX) / CELL_HEIGHT_PX).max(1) as usize;
        let mut has_changed = false;
        for (index, icon) in self.icons.iter_mut().enumerate() {
            let cell = Point::from(((index / rows) as i32 * CELL_WIDTH_PX, (index % rows) as i32 * CELL_HEIGHT_PX));
            let rect = Rect::new(
                area.loc + Point::from((MARGIN_PX, MARGIN_PX)) + cell,
                (CELL_WIDTH_PX, CELL_HEIGHT_PX).into(),
            );
            icon.rect = rect;
            has_changed |= icon.panel.show(painter, rect, scale, icon.model.clone(), |canvas, model| {
                let palette = canvas.palette;
                let size_px = scaled(metrics::LARGE_ICON_PX, canvas.scale);
                let picture = match &model.picture {
                    IconPicture::BuiltIn(name) => painter.icons.built_in(name, size_px),
                    IconPicture::App(name) => painter.icons.application(name, size_px),
                };
                canvas.bitmap(&picture, rect.loc + Point::from(((CELL_WIDTH_PX - metrics::LARGE_ICON_PX) / 2, 4)));
                let max_width = (CELL_WIDTH_PX - 6) as f32 * canvas.scale as f32;
                let mut lines = canvas.fonts.wrap(&model.label, Weight::Regular, canvas.font_px(), max_width);
                if lines.len() > MAX_LABEL_LINES {
                    let rest = lines.split_off(MAX_LABEL_LINES - 1).join(" ");
                    lines.push(rest);
                }
                for (line_index, line) in lines.iter().enumerate() {
                    let width = (canvas.text_width(line, Weight::Regular) + 4).min(CELL_WIDTH_PX - 2);
                    let corner = ((CELL_WIDTH_PX - width) / 2, 41 + line_index as i32 * LINE_PX);
                    let label = Rect::new(rect.loc + Point::from(corner), (width, LINE_PX).into());
                    let background = if model.is_selected { palette.selection } else { palette.desktop };
                    canvas.fill(label, background);
                    let color = if model.is_selected {
                        palette.selection_text
                    } else {
                        palette.desktop_text
                    };
                    canvas.text(line, label, TextStyle::new(color).aligned(Align::Center));
                }
            });
        }
        has_changed
    }

    /// Selects the icon at a position, or none. Returns the action of the icon.
    pub fn select_at(&mut self, position: Point<f64, Logical>) -> Option<Action> {
        let mut action = None;
        for icon in &mut self.icons {
            icon.model.is_selected = icon.rect.to_f64().contains(position);
            if icon.model.is_selected {
                action = Some(icon.action.clone());
            }
        }
        action
    }

    pub fn panels(&self) -> impl Iterator<Item = &Panel<impl PartialEq + use<>>> {
        self.icons.iter().map(|icon| &icon.panel)
    }
}

fn file_entry(path: &Path) -> Option<(String, IconPicture, Action)> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    if name.starts_with('.') {
        return None;
    }
    if path.extension().is_some_and(|extension| extension == "desktop") {
        let id = path.to_string_lossy().into_owned();
        let app = fs::read_to_string(path).ok().and_then(|text| parse_app(id, &text))?;
        return Some((app.name, IconPicture::App(app.icon), Action::LaunchApp(app.id)));
    }
    let picture = if path.is_dir() { "folder" } else { "file" };
    Some((name, IconPicture::BuiltIn(picture), Action::OpenPath(path.to_owned())))
}
