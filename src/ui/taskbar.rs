//! The bar at the bottom with the Start button, window buttons, tray and clock.

use std::{rc::Rc, sync::Arc};

use resvg::tiny_skia::Pixmap;
use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, inset, scaled},
    icons::fit_pixmap,
    panel::{Painter, Panel},
    text::Weight,
    theme::metrics,
};
use crate::action::WindowId;

const HEIGHT_PX: i32 = metrics::TASKBAR_PX;
const MARGIN_PX: i32 = 4;
const GAP_PX: i32 = 3;
const BUTTON_HEIGHT_PX: i32 = HEIGHT_PX - 8;
const MAX_TASK_PX: i32 = 180;
const MIN_TASK_PX: i32 = 34;
const TRAY_ICON_STEP_PX: i32 = 22;
const TRAY_PADDING_PX: i32 = 6;
const SHOW_DESKTOP_PX: i32 = 12;

#[derive(Clone)]
pub enum TrayImage {
    /// Name in the icon theme, or a file path.
    Named(String),
    Pixels(Arc<Pixmap>),
}

/// A picture in the tray. Equal keys look the same.
#[derive(Clone)]
pub struct TrayPicture {
    pub key: String,
    pub image: TrayImage,
}

impl PartialEq for TrayPicture {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

#[derive(Clone, PartialEq)]
pub struct TaskButton {
    pub window: WindowId,
    pub title: String,
    pub icon: String,
    pub is_active: bool,
    pub needs_attention: bool,
}

#[derive(Clone, PartialEq)]
pub struct TaskbarModel {
    pub is_start_open: bool,
    pub tasks: Vec<TaskButton>,
    pub tray: Vec<TrayPicture>,
    /// Built-in status icons, such as network and volume.
    pub status: Vec<&'static str>,
    pub battery_percent: Option<u8>,
    pub clock: String,
    pub is_peeking: bool,
    /// The task button the mouse is holding down.
    pub pressed: Option<WindowId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarPart {
    Start,
    Task(WindowId),
    Tray(usize),
    Status(&'static str),
    Clock,
    ShowDesktop,
    Empty,
}

#[derive(Default)]
pub struct Taskbar {
    panel: Panel<TaskbarModel>,
    parts: Vec<(Rect, TaskbarPart)>,
}

/// Returns the taskbar area of a screen.
pub fn taskbar_rect(screen: Rect) -> Rect {
    Rect::new(
        (screen.loc.x, screen.loc.y + screen.size.h - HEIGHT_PX).into(),
        (screen.size.w, HEIGHT_PX).into(),
    )
}

impl Taskbar {
    /// Places and paints the bar. Returns whether it changed.
    pub fn show(&mut self, painter: &Painter, screen: Rect, scale: f64, model: TaskbarModel) -> bool {
        let rect = taskbar_rect(screen);
        let measure = Canvas::new(
            Rect::from_size((1, 1).into()),
            scale,
            painter.fonts.clone(),
            painter.theme.palette(),
        );
        self.parts = layout(&measure, rect, &model);
        let parts = &self.parts;
        self.panel.show(painter, rect, scale, model, |canvas, model| {
            draw(canvas, painter, rect, model, parts)
        })
    }

    pub fn hide(&mut self) -> bool {
        self.parts.clear();
        self.panel.hide()
    }

    pub fn part_at(&self, position: Point<f64, Logical>) -> Option<TaskbarPart> {
        if !self.panel.rect()?.to_f64().contains(position) {
            return None;
        }
        let part = self.parts.iter().find(|(rect, _)| rect.to_f64().contains(position));
        Some(part.map_or(TaskbarPart::Empty, |(_, part)| *part))
    }

    pub fn part_rect(&self, wanted: TaskbarPart) -> Option<Rect> {
        self.parts.iter().find(|(_, part)| *part == wanted).map(|(rect, _)| *rect)
    }

    pub fn panel(&self) -> &Panel<TaskbarModel> {
        &self.panel
    }
}

fn start_width(canvas: &Canvas) -> i32 {
    canvas.text_width("Start", Weight::Bold) + metrics::SMALL_ICON_PX + 20
}

fn battery_label(percent: u8) -> String {
    format!("{percent}%")
}

/// Returns each clickable part. Parts touch the screen edge so they are easy to hit.
fn layout(canvas: &Canvas, bar: Rect, model: &TaskbarModel) -> Vec<(Rect, TaskbarPart)> {
    let mut parts = Vec::new();
    let column = |x: i32, width: i32| Rect::new((x, bar.loc.y).into(), (width, bar.size.h).into());
    let start = start_width(canvas);
    parts.push((column(bar.loc.x, start + MARGIN_PX), TaskbarPart::Start));

    let mut right = bar.loc.x + bar.size.w - SHOW_DESKTOP_PX;
    parts.push((column(right, SHOW_DESKTOP_PX), TaskbarPart::ShowDesktop));
    right -= GAP_PX + TRAY_PADDING_PX;
    let clock = canvas.text_width(&model.clock, Weight::Regular) + 4;
    right -= clock;
    parts.push((column(right, clock + TRAY_PADDING_PX), TaskbarPart::Clock));
    for status in model.status.iter().rev() {
        let mut width = TRAY_ICON_STEP_PX;
        if *status == "battery"
            && let Some(percent) = model.battery_percent
        {
            width += canvas.text_width(&battery_label(percent), Weight::Regular) + 2;
        }
        right -= width;
        parts.push((column(right, width), TaskbarPart::Status(status)));
    }
    for index in (0..model.tray.len()).rev() {
        right -= TRAY_ICON_STEP_PX;
        parts.push((column(right, TRAY_ICON_STEP_PX), TaskbarPart::Tray(index)));
    }

    let left = bar.loc.x + MARGIN_PX + start + 2 * GAP_PX;
    let room = right - TRAY_PADDING_PX - GAP_PX - left;
    let count = model.tasks.len() as i32;
    if count > 0 && room > 0 {
        let step = (room / count).clamp(MIN_TASK_PX, MAX_TASK_PX);
        for (index, task) in model.tasks.iter().enumerate() {
            let x = left + index as i32 * step;
            if x + step > left + room {
                break;
            }
            parts.push((column(x, step), TaskbarPart::Task(task.window)));
        }
    }
    parts
}

fn draw(canvas: &mut Canvas, painter: &Painter, bar: Rect, model: &TaskbarModel, parts: &[(Rect, TaskbarPart)]) {
    let palette = canvas.palette;
    canvas.fill(bar, palette.face);
    canvas.fill(
        Rect::new(bar.loc + Point::from((0, 1)), (bar.size.w, 1).into()),
        palette.edge_highlight,
    );
    draw_tray_box(canvas, bar, parts);
    for (rect, part) in parts {
        let button = Rect::new((rect.loc.x, bar.loc.y + 5).into(), (rect.size.w - GAP_PX, BUTTON_HEIGHT_PX).into());
        match part {
            TaskbarPart::Start => {
                let button = Rect::new(
                    (rect.loc.x + MARGIN_PX, button.loc.y).into(),
                    (rect.size.w - MARGIN_PX, BUTTON_HEIGHT_PX).into(),
                );
                draw_start(canvas, painter, button, model.is_start_open);
            }
            TaskbarPart::Task(window) => {
                if let Some(task) = model.tasks.iter().find(|task| task.window == *window) {
                    draw_task(canvas, painter, button, task, model.pressed == Some(*window));
                }
            }
            TaskbarPart::Tray(index) => draw_tray_picture(canvas, painter, *rect, &model.tray[*index].image),
            TaskbarPart::Status(name) => draw_status(canvas, painter, *rect, name, model.battery_percent),
            TaskbarPart::Clock => {
                let text = Rect::new(
                    rect.loc + Point::from((0, 1)),
                    (rect.size.w - TRAY_PADDING_PX + 2, rect.size.h).into(),
                );
                canvas.text(&model.clock, text, TextStyle::new(palette.face_text).aligned(Align::Center));
            }
            TaskbarPart::ShowDesktop => {
                let button = Rect::new((rect.loc.x, bar.loc.y + 5).into(), (SHOW_DESKTOP_PX - 3, BUTTON_HEIGHT_PX).into());
                canvas.panel(button, if model.is_peeking { Edge::Pressed } else { Edge::Raised });
            }
            TaskbarPart::Empty => {}
        }
    }
}

fn draw_tray_picture(canvas: &mut Canvas, painter: &Painter, rect: Rect, image: &TrayImage) {
    let size_px = scaled(metrics::SMALL_ICON_PX, canvas.scale);
    let bitmap = match image {
        TrayImage::Named(name) => painter.icons.application(name, size_px),
        TrayImage::Pixels(pixmap) => match fit_pixmap(pixmap, size_px) {
            Some(fitted) => Rc::new(fitted.into()),
            None => return,
        },
    };
    canvas.bitmap(&bitmap, tray_icon_corner(rect));
}

fn tray_icon_corner(rect: Rect) -> Point<i32, Logical> {
    rect.loc
        + Point::from((
            (TRAY_ICON_STEP_PX - metrics::SMALL_ICON_PX) / 2,
            (HEIGHT_PX - metrics::SMALL_ICON_PX) / 2 + 1,
        ))
}

fn draw_tray_box(canvas: &mut Canvas, bar: Rect, parts: &[(Rect, TaskbarPart)]) {
    let in_tray = |part: &TaskbarPart| matches!(part, TaskbarPart::Tray(_) | TaskbarPart::Status(_) | TaskbarPart::Clock);
    let areas = || parts.iter().filter(|(_, part)| in_tray(part)).map(|(rect, _)| *rect);
    let left = areas().map(|rect| rect.loc.x).min().unwrap_or(bar.loc.x) - TRAY_PADDING_PX;
    let right = areas().map(|rect| rect.loc.x + rect.size.w).max().unwrap_or(bar.loc.x);
    canvas.edge(
        Rect::new((left, bar.loc.y + 5).into(), (right - left, BUTTON_HEIGHT_PX).into()),
        Edge::ThinSunken,
    );
}

fn draw_start(canvas: &mut Canvas, painter: &Painter, button: Rect, is_open: bool) {
    let palette = canvas.palette;
    canvas.panel(button, if is_open { Edge::Pressed } else { Edge::Raised });
    let shift = i32::from(is_open);
    let icon = painter.icons.built_in("start", scaled(metrics::SMALL_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, button.loc + Point::from((6 + shift, 5 + shift)));
    let label = Rect::new(
        button.loc + Point::from((27 + shift, shift)),
        (button.size.w - 28, button.size.h).into(),
    );
    canvas.text("Start", label, TextStyle::new(palette.face_text).bold());
    if is_open {
        canvas.focus_rectangle(inset(button, 4), palette.face_text);
    }
}

fn draw_task(canvas: &mut Canvas, painter: &Painter, button: Rect, task: &TaskButton, is_pressed: bool) {
    let palette = canvas.palette;
    let is_down = task.is_active || is_pressed;
    canvas.panel(button, if is_down { Edge::Pressed } else { Edge::Raised });
    let mut style = TextStyle::new(palette.face_text);
    if task.needs_attention {
        canvas.fill(inset(button, 2), palette.selection);
        style = TextStyle::new(palette.selection_text);
    } else if task.is_active {
        canvas.checker(inset(button, 2), palette.face, palette.edge_light);
    }
    let shift = i32::from(is_down);
    let icon = painter.icons.application(&task.icon, scaled(metrics::SMALL_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, button.loc + Point::from((6 + shift, 5 + shift)));
    let label = Rect::new(
        button.loc + Point::from((26 + shift, shift)),
        ((button.size.w - 31).max(0), button.size.h).into(),
    );
    canvas.text(&task.title, label, if task.is_active { style.bold() } else { style });
}

fn draw_status(canvas: &mut Canvas, painter: &Painter, rect: Rect, name: &str, battery_percent: Option<u8>) {
    let icon = painter.icons.built_in(name, scaled(metrics::SMALL_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, tray_icon_corner(rect));
    if name == "battery"
        && let Some(percent) = battery_percent
    {
        let label = Rect::new(
            rect.loc + Point::from((TRAY_ICON_STEP_PX - 1, 1)),
            (rect.size.w - TRAY_ICON_STEP_PX + 3, rect.size.h).into(),
        );
        canvas.text(&battery_label(percent), label, TextStyle::new(canvas.palette.face_text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{icons::Icons, text::Fonts, theme::ThemeKind};

    const SCREEN: (i32, i32) = (1280, 720);

    fn show(task_count: u64) -> Taskbar {
        let painter = Painter {
            fonts: Rc::new(Fonts::load()),
            icons: Rc::new(Icons::default()),
            theme: ThemeKind::Dark,
        };
        let task = |window| TaskButton {
            window,
            title: "Editor".into(),
            icon: String::new(),
            is_active: false,
            needs_attention: false,
        };
        let model = TaskbarModel {
            is_start_open: false,
            tasks: (0..task_count).map(task).collect(),
            tray: Vec::new(),
            status: vec!["network", "volume", "battery"],
            battery_percent: Some(80),
            clock: "12:30 PM".into(),
            is_peeking: false,
            pressed: None,
        };
        let mut taskbar = Taskbar::default();
        taskbar.show(&painter, Rect::from_size(SCREEN.into()), 1.0, model);
        taskbar
    }

    #[test]
    fn screen_corners_hit_start_and_show_desktop() {
        let taskbar = show(1);
        assert_eq!(taskbar.part_at((0.0, 719.0).into()), Some(TaskbarPart::Start));
        assert_eq!(taskbar.part_at((1279.0, 719.0).into()), Some(TaskbarPart::ShowDesktop));
        assert_eq!(taskbar.part_at((640.0, 300.0).into()), None);
    }

    #[test]
    fn many_windows_shrink_without_covering_the_tray() {
        let taskbar = show(15);
        let tray_start = taskbar.part_rect(TaskbarPart::Status("network")).unwrap().loc.x;
        let last = taskbar.part_rect(TaskbarPart::Task(14)).unwrap();
        assert!(last.loc.x + last.size.w <= tray_start);
    }
}
