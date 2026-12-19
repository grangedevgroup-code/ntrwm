//! Small panels that appear for a moment: tooltips, notifications and the window switcher.

use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, inset, scaled},
    menu::keep_inside,
    panel::{Painter, Panel},
    text::Weight,
    theme::metrics,
};
use crate::action::WindowId;

const LINE_PX: i32 = 17;

#[derive(Default)]
pub struct Tooltip {
    pub panel: Panel<String>,
}

impl Tooltip {
    const MAX_WIDTH_PX: i32 = 360;

    /// Shows text centered above a point.
    pub fn show(&mut self, painter: &Painter, text: String, anchor: Point<i32, Logical>, screen: Rect, scale: f64) -> bool {
        let measure = Canvas::new(
            Rect::from_size((1, 1).into()),
            scale,
            painter.fonts.clone(),
            painter.theme.palette(),
        );
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let widest = lines
            .iter()
            .map(|line| measure.text_width(line, Weight::Regular))
            .max()
            .unwrap_or(0);
        let size = (widest.min(Self::MAX_WIDTH_PX) + 10, lines.len() as i32 * LINE_PX + 4);
        let corner = Point::from((anchor.x - size.0 / 2, anchor.y - size.1 - 2));
        let rect = keep_inside(Rect::new(corner, size.into()), screen);
        self.panel.show(painter, rect, scale, text, |canvas, _| {
            let palette = canvas.palette;
            canvas.fill(rect, palette.edge_dark);
            canvas.fill(inset(rect, 1), palette.tooltip);
            for (index, line) in lines.iter().enumerate() {
                let area = Rect::new(
                    rect.loc + Point::from((5, 2 + index as i32 * LINE_PX)),
                    (rect.size.w - 10, LINE_PX).into(),
                );
                canvas.text(line, area, TextStyle::new(palette.tooltip_text));
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SwitcherEntry {
    pub window: WindowId,
    pub title: String,
    pub icon: String,
}

#[derive(Clone, Debug, PartialEq)]
struct SwitcherModel {
    entries: Vec<SwitcherEntry>,
    selected: usize,
}

/// The panel shown while Alt+Tab is held.
pub struct Switcher {
    model: SwitcherModel,
    panel: Panel<SwitcherModel>,
}

impl Switcher {
    const CELL_PX: i32 = 44;
    const MAX_COLUMNS: usize = 8;
    const PADDING_PX: i32 = 12;
    const MIN_WIDTH_PX: i32 = 320;

    pub fn new(entries: Vec<SwitcherEntry>, forward: bool) -> Self {
        let mut switcher = Self {
            model: SwitcherModel { entries, selected: 0 },
            panel: Panel::default(),
        };
        switcher.step(forward);
        switcher
    }

    pub fn step(&mut self, forward: bool) {
        let count = self.model.entries.len();
        if count > 0 {
            self.model.selected = if forward {
                (self.model.selected + 1) % count
            } else {
                (self.model.selected + count - 1) % count
            };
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

    pub fn panel(&self) -> &Panel<impl PartialEq + use<>> {
        &self.panel
    }

    pub fn repaint(&mut self, painter: &Painter, screen: Rect, scale: f64) -> bool {
        let count = self.model.entries.len();
        let columns = count.clamp(1, Self::MAX_COLUMNS) as i32;
        let rows = count.div_ceil(Self::MAX_COLUMNS).max(1) as i32;
        let width = (columns * Self::CELL_PX + 2 * Self::PADDING_PX).max(Self::MIN_WIDTH_PX);
        let height = rows * Self::CELL_PX + 2 * Self::PADDING_PX + 30;
        let corner = (
            screen.loc.x + (screen.size.w - width) / 2,
            screen.loc.y + (screen.size.h - height) / 2,
        );
        let rect = Rect::new(corner.into(), (width, height).into());
        self.panel.show(painter, rect, scale, self.model.clone(), |canvas, model| {
            let palette = canvas.palette;
            canvas.panel(rect, Edge::RaisedWindow);
            let grid_x = rect.loc.x + (rect.size.w - columns * Self::CELL_PX) / 2;
            for (index, entry) in model.entries.iter().enumerate() {
                let cell = Point::from((
                    (index % Self::MAX_COLUMNS) as i32 * Self::CELL_PX,
                    (index / Self::MAX_COLUMNS) as i32 * Self::CELL_PX,
                ));
                let area = Rect::new(
                    Point::from((grid_x, rect.loc.y + Self::PADDING_PX)) + cell,
                    (Self::CELL_PX, Self::CELL_PX).into(),
                );
                if index == model.selected {
                    canvas.fill(inset(area, 1), palette.selection);
                    canvas.fill(inset(area, 3), palette.face);
                }
                let icon = painter.icons.application(&entry.icon, scaled(metrics::LARGE_ICON_PX, canvas.scale));
                canvas.bitmap(&icon, inset(area, (Self::CELL_PX - metrics::LARGE_ICON_PX) / 2).loc);
            }
            let label_y = rect.loc.y + rect.size.h - Self::PADDING_PX - 24;
            let label = Rect::new(
                (rect.loc.x + Self::PADDING_PX, label_y).into(),
                (rect.size.w - 2 * Self::PADDING_PX, 24).into(),
            );
            canvas.edge(label, Edge::ThinSunken);
            let title = model.entries.get(model.selected).map_or("", |entry| entry.title.as_str());
            canvas.text(title, inset(label, 4), TextStyle::new(palette.face_text).aligned(Align::Center));
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    pub id: u32,
    pub app: String,
    pub icon: String,
    pub title: String,
    pub body: String,
    /// Pairs of the name sent back to the program and the button label.
    pub actions: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPart {
    Close,
    Action(usize),
    Body,
}

pub struct NotificationPanel {
    pub notification: Notification,
    pub panel: Panel<Notification>,
    parts: Vec<(Rect, NotificationPart)>,
}

impl NotificationPanel {
    const WIDTH_PX: i32 = 320;
    const MAX_BODY_LINES: usize = 6;
    const MAX_BUTTONS: usize = 3;
    const BUTTON_PX: i32 = 24;
    const TEXT_LEFT_PX: i32 = 52;

    pub fn new(notification: Notification) -> Self {
        Self {
            notification,
            panel: Panel::default(),
            parts: Vec::new(),
        }
    }

    /// Paints the panel with its bottom right corner at a point and returns its height.
    pub fn repaint(&mut self, painter: &Painter, corner: Point<i32, Logical>, scale: f64) -> (bool, i32) {
        let text_width = Self::WIDTH_PX - Self::TEXT_LEFT_PX - 12;
        let measure = Canvas::new(
            Rect::from_size((1, 1).into()),
            scale,
            painter.fonts.clone(),
            painter.theme.palette(),
        );
        let max_width = (f64::from(text_width) * scale) as f32;
        let mut lines = painter
            .fonts
            .wrap(&self.notification.body, Weight::Regular, measure.font_px(), max_width);
        lines.truncate(Self::MAX_BODY_LINES);
        let buttons = self.notification.buttons().take(Self::MAX_BUTTONS).count() as i32;
        let button_row = if buttons > 0 { Self::BUTTON_PX + 8 } else { 0 };
        let text_height = (lines.len() as i32 + 1) * LINE_PX;
        let height = text_height.max(metrics::LARGE_ICON_PX) + 24 + button_row;
        let rect = Rect::new(
            (corner.x - Self::WIDTH_PX, corner.y - height).into(),
            (Self::WIDTH_PX, height).into(),
        );

        let close = Rect::new((rect.loc.x + rect.size.w - 24, rect.loc.y + 6).into(), (18, 16).into());
        self.parts = vec![(close, NotificationPart::Close)];
        let button_width = if buttons > 0 {
            (text_width - (buttons - 1) * 6) / buttons
        } else {
            0
        };
        for index in 0..buttons {
            let x = rect.loc.x + Self::TEXT_LEFT_PX + index * (button_width + 6);
            let y = rect.loc.y + rect.size.h - Self::BUTTON_PX - 10;
            self.parts.push((
                Rect::new((x, y).into(), (button_width, Self::BUTTON_PX).into()),
                NotificationPart::Action(index as usize),
            ));
        }
        self.parts.push((rect, NotificationPart::Body));

        let parts = &self.parts;
        let has_changed = self
            .panel
            .show(painter, rect, scale, self.notification.clone(), |canvas, notification| {
                let palette = canvas.palette;
                canvas.panel(rect, Edge::RaisedWindow);
                let icon_px = scaled(metrics::LARGE_ICON_PX, canvas.scale);
                let icon = painter
                    .icons
                    .named(&notification.icon, icon_px)
                    .unwrap_or_else(|| painter.icons.built_in("information", icon_px));
                canvas.bitmap(&icon, rect.loc + Point::from((11, 12)));
                let row = |index: i32, width: i32| {
                    Rect::new(
                        rect.loc + Point::from((Self::TEXT_LEFT_PX, 11 + index * LINE_PX)),
                        (width, LINE_PX).into(),
                    )
                };
                canvas.text(
                    &notification.title,
                    row(0, text_width - 18),
                    TextStyle::new(palette.face_text).bold(),
                );
                for (index, line) in lines.iter().enumerate() {
                    canvas.text(line, row(index as i32 + 1, text_width), TextStyle::new(palette.face_text));
                }
                for (area, part) in parts {
                    match part {
                        NotificationPart::Close => {
                            canvas.panel(*area, Edge::Raised);
                            super::frame::draw_close_mark(canvas, *area, false);
                        }
                        NotificationPart::Action(index) => {
                            canvas.panel(*area, Edge::Raised);
                            let label = notification.buttons().nth(*index).map_or("", |(_, label)| label.as_str());
                            canvas.text(label, inset(*area, 3), TextStyle::new(palette.face_text).aligned(Align::Center));
                        }
                        NotificationPart::Body => {}
                    }
                }
            });
        (has_changed, height)
    }

    pub fn part_at(&self, position: Point<f64, Logical>) -> Option<NotificationPart> {
        self.parts
            .iter()
            .find(|(rect, _)| rect.to_f64().contains(position))
            .map(|(_, part)| *part)
    }
}

impl Notification {
    /// Returns the actions shown as buttons. Clicking the body runs the default one instead.
    pub fn buttons(&self) -> impl Iterator<Item = &(String, String)> {
        self.actions.iter().filter(|(name, _)| name != "default")
    }
}
