//! The bar along one side of the screen with the Start button, window buttons, tray and clock.

use std::{rc::Rc, sync::Arc};

use resvg::tiny_skia::Pixmap;
use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, inset, scaled},
    icons::fit_pixmap,
    panel::{Painter, Panel},
    text::Weight,
    theme::{Color, Look, metrics},
};
use crate::action::WindowId;

const MARGIN_PX: i32 = 4;
const GAP_PX: i32 = 3;
const MAX_TASK_PX: i32 = 180;
const MIN_TASK_PX: i32 = 34;
const TRAY_ICON_STEP_PX: i32 = 22;
const TRAY_PADDING_PX: i32 = 6;
const SHOW_DESKTOP_PX: i32 = 12;
/// Width of the bar on the left or right side, which fits the date.
const VERTICAL_PX: i32 = 76;
const VERTICAL_BUTTON_PX: i32 = 40;
const VERTICAL_CLOCK_PX: i32 = 40;
const VERTICAL_TRAY_COLUMNS: usize = 3;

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

/// A program that can be started from the taskbar.
#[derive(Clone, PartialEq)]
pub struct TaskPin {
    pub id: String,
    pub name: String,
    pub icon: String,
}

#[derive(Clone, PartialEq)]
pub struct TaskbarModel {
    pub pins: Vec<TaskPin>,
    pub hovered: Option<TaskbarPart>,
    pub is_start_open: bool,
    pub tasks: Vec<TaskButton>,
    pub tray: Vec<TrayPicture>,
    /// Built-in status icons, such as network and volume.
    pub status: Vec<&'static str>,
    pub battery_percent: Option<u8>,
    pub time: String,
    pub date: String,
    pub is_peeking: bool,
    /// The task button the mouse is holding down.
    pub pressed: Option<WindowId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarPart {
    Start,
    Pin(usize),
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

/// The side of the screen the taskbar is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskbarSide {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl TaskbarSide {
    pub const ALL: [TaskbarSide; 4] = [TaskbarSide::Bottom, TaskbarSide::Top, TaskbarSide::Left, TaskbarSide::Right];

    pub fn name(self) -> &'static str {
        match self {
            TaskbarSide::Bottom => "bottom",
            TaskbarSide::Top => "top",
            TaskbarSide::Left => "left",
            TaskbarSide::Right => "right",
        }
    }

    /// Returns the name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            TaskbarSide::Bottom => "Bottom",
            TaskbarSide::Top => "Top",
            TaskbarSide::Left => "Left",
            TaskbarSide::Right => "Right",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|side| side.name() == name)
    }

    pub fn is_vertical(self) -> bool {
        matches!(self, TaskbarSide::Left | TaskbarSide::Right)
    }
}

/// Returns the taskbar area of a screen and the area that is left for windows.
pub fn split_screen(screen: Rect, painter: &Painter) -> (Rect, Rect) {
    let side = painter.taskbar_side;
    let (left, top) = (screen.loc.x, screen.loc.y);
    let (width, height) = (screen.size.w, screen.size.h);
    let thickness = if side.is_vertical() {
        VERTICAL_PX
    } else {
        painter.theme.metrics().taskbar_px
    };
    let area = |x: i32, y: i32, width: i32, height: i32| Rect::new((x, y).into(), (width, height).into());
    match side {
        TaskbarSide::Bottom => (
            area(left, top + height - thickness, width, thickness),
            area(left, top, width, height - thickness),
        ),
        TaskbarSide::Top => (
            area(left, top, width, thickness),
            area(left, top + thickness, width, height - thickness),
        ),
        TaskbarSide::Left => (
            area(left, top, thickness, height),
            area(left + thickness, top, width - thickness, height),
        ),
        TaskbarSide::Right => (
            area(left + width - thickness, top, thickness, height),
            area(left, top, width - thickness, height),
        ),
    }
}

impl Taskbar {
    /// Places and paints the bar. Returns whether it changed.
    pub fn show(&mut self, painter: &Painter, screen: Rect, scale: f64, model: TaskbarModel) -> bool {
        let (rect, _) = split_screen(screen, painter);
        let measure = painter.measure(scale);
        self.parts = if painter.taskbar_side.is_vertical() {
            vertical_layout(&measure, rect, &model)
        } else {
            layout(&measure, rect, &model)
        };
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

fn is_classic(canvas: &Canvas) -> bool {
    canvas.theme.look == Look::Classic
}

fn start_width(canvas: &Canvas) -> i32 {
    match canvas.theme.look {
        Look::Classic => canvas.text_width("Start", Weight::Bold) + metrics::SMALL_ICON_PX + 20 + MARGIN_PX,
        Look::Seven => 54,
        _ => 48,
    }
}

fn battery_label(percent: u8) -> String {
    format!("{percent}%")
}

/// Classic taskbars show the date and time on one line, and newer ones on two.
fn clock_width(canvas: &Canvas, model: &TaskbarModel) -> i32 {
    let (time, date) = (
        canvas.text_width(&model.time, Weight::Regular),
        canvas.text_width(&model.date, Weight::Regular),
    );
    if is_classic(canvas) {
        time + date + 14
    } else {
        time.max(date) + 10
    }
}

/// Returns each clickable part. Parts touch the screen edge so they are easy to hit.
fn layout(canvas: &Canvas, bar: Rect, model: &TaskbarModel) -> Vec<(Rect, TaskbarPart)> {
    let mut parts = Vec::new();
    let column = |x: i32, width: i32| Rect::new((x, bar.loc.y).into(), (width, bar.size.h).into());

    let mut right = bar.loc.x + bar.size.w - SHOW_DESKTOP_PX;
    parts.push((column(right, SHOW_DESKTOP_PX), TaskbarPart::ShowDesktop));
    right -= GAP_PX + TRAY_PADDING_PX;
    let clock = clock_width(canvas, model);
    right -= clock;
    parts.push((column(right, clock + TRAY_PADDING_PX), TaskbarPart::Clock));
    for status in model.status.iter().rev() {
        let mut width = TRAY_ICON_STEP_PX;
        if is_battery(status)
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

    let start = start_width(canvas);
    let room = right - TRAY_PADDING_PX - GAP_PX - bar.loc.x - start - GAP_PX;
    let buttons = model.pins.len() as i32 + model.tasks.len() as i32;
    let pin_px = if canvas.metrics.task_px > 0 {
        canvas.metrics.task_px
    } else {
        MIN_TASK_PX
    };
    let pins_px = model.pins.len() as i32 * pin_px;
    let task_px = match model.tasks.len() as i32 {
        0 => 0,
        _ if canvas.metrics.task_px > 0 => canvas.metrics.task_px.min(room / buttons),
        count => ((room - pins_px) / count).clamp(MIN_TASK_PX, MAX_TASK_PX),
    };
    let mut x = bar.loc.x;
    if canvas.metrics.has_centered_taskbar {
        let width = start + pins_px + task_px * model.tasks.len() as i32;
        x += ((bar.size.w - width) / 2).clamp(0, (room + start - width).max(0));
    }
    parts.push((column(x, start), TaskbarPart::Start));
    x += start + GAP_PX;
    let end = right - TRAY_PADDING_PX - GAP_PX;
    let pins = (0..model.pins.len()).map(|index| (pin_px, TaskbarPart::Pin(index)));
    let tasks = model.tasks.iter().map(|task| (task_px, TaskbarPart::Task(task.window)));
    for (width, part) in pins.chain(tasks) {
        if x + width > end {
            break;
        }
        parts.push((column(x, width), part));
        x += width;
    }
    parts
}

/// Returns the clickable parts of a bar on the left or right side, from top to bottom.
fn vertical_layout(canvas: &Canvas, bar: Rect, model: &TaskbarModel) -> Vec<(Rect, TaskbarPart)> {
    let mut parts = Vec::new();
    let row = |y: i32, height: i32| Rect::new((bar.loc.x, y).into(), (bar.size.w, height).into());
    let mut bottom = bar.loc.y + bar.size.h - SHOW_DESKTOP_PX;
    parts.push((row(bottom, SHOW_DESKTOP_PX), TaskbarPart::ShowDesktop));
    bottom -= VERTICAL_CLOCK_PX + GAP_PX;
    parts.push((row(bottom, VERTICAL_CLOCK_PX), TaskbarPart::Clock));

    let tray = (0..model.tray.len()).map(TaskbarPart::Tray);
    let icons: Vec<TaskbarPart> = tray.chain(model.status.iter().map(|name| TaskbarPart::Status(name))).collect();
    let cell_px = bar.size.w / VERTICAL_TRAY_COLUMNS as i32;
    bottom -= icons.len().div_ceil(VERTICAL_TRAY_COLUMNS) as i32 * TRAY_ICON_STEP_PX;
    for (index, part) in icons.into_iter().enumerate() {
        let column = (index % VERTICAL_TRAY_COLUMNS) as i32;
        let line = (index / VERTICAL_TRAY_COLUMNS) as i32;
        let corner = (bar.loc.x + column * cell_px, bottom + line * TRAY_ICON_STEP_PX);
        parts.push((Rect::new(corner.into(), (cell_px, TRAY_ICON_STEP_PX).into()), part));
    }

    let count = (model.pins.len() + model.tasks.len()) as i32;
    let room = bottom - GAP_PX - bar.loc.y - VERTICAL_BUTTON_PX;
    let button_px = if count == 0 {
        0
    } else {
        (room / count).clamp(MIN_TASK_PX, VERTICAL_BUTTON_PX)
    };
    let mut y = bar.loc.y;
    if canvas.metrics.has_centered_taskbar {
        y += ((bar.size.h - VERTICAL_BUTTON_PX - count * button_px) / 2).clamp(0, (room - count * button_px).max(0));
    }
    parts.push((row(y, VERTICAL_BUTTON_PX), TaskbarPart::Start));
    y += VERTICAL_BUTTON_PX;
    let pins = (0..model.pins.len()).map(TaskbarPart::Pin);
    for part in pins.chain(model.tasks.iter().map(|task| TaskbarPart::Task(task.window))) {
        if y + button_px > bottom - GAP_PX {
            break;
        }
        parts.push((row(y, button_px), part));
        y += button_px;
    }
    parts
}

/// Returns the one pixel wide line where the bar meets the windows.
fn inner_edge(bar: Rect, side: TaskbarSide) -> Rect {
    let (corner, size) = match side {
        TaskbarSide::Bottom => ((0, 0), (bar.size.w, 1)),
        TaskbarSide::Top => ((0, bar.size.h - 1), (bar.size.w, 1)),
        TaskbarSide::Left => ((bar.size.w - 1, 0), (1, bar.size.h)),
        TaskbarSide::Right => ((0, 0), (1, bar.size.h)),
    };
    Rect::new(bar.loc + Point::from(corner), size.into())
}

/// Returns the area of a button inside its part of the bar.
fn button_area(bar: Rect, part: Rect) -> Rect {
    if bar.size.h > bar.size.w {
        return Rect::new(part.loc + Point::from((4, 4)), (part.size.w - 8, part.size.h - 4).into());
    }
    Rect::new((part.loc.x, bar.loc.y + 5).into(), (part.size.w - GAP_PX, bar.size.h - 8).into())
}

fn draw(canvas: &mut Canvas, painter: &Painter, bar: Rect, model: &TaskbarModel, parts: &[(Rect, TaskbarPart)]) {
    let palette = canvas.palette;
    canvas.glass(bar, palette.taskbar, canvas.metrics.glass_opacity);
    let line = inner_edge(bar, painter.taskbar_side);
    let is_vertical = painter.taskbar_side.is_vertical();
    match canvas.theme.look {
        Look::Classic => {
            canvas.fill(line, palette.edge_highlight);
            if !is_vertical {
                draw_tray_box(canvas, bar, parts);
            }
        }
        Look::Seven => {
            canvas.tint(line, 0, palette.desktop_text, 90);
            let upper = Rect::new(bar.loc, (bar.size.w, bar.size.h / 2).into());
            if !is_vertical {
                canvas.tint(upper, 0, palette.desktop_text, 22);
            }
        }
        Look::Eleven => canvas.fill(line, palette.outline),
        Look::Eight | Look::Ten => {}
    }
    for (rect, part) in parts {
        let button = button_area(bar, *rect);
        let is_lit = model.hovered == Some(*part);
        if is_lit && !is_classic(canvas) && !matches!(part, TaskbarPart::Empty) {
            draw_light(canvas, *rect);
        }
        match part {
            TaskbarPart::Start if is_classic(canvas) => {
                let button = Rect::new(
                    (rect.loc.x + MARGIN_PX, button.loc.y).into(),
                    (rect.size.w - 2 * MARGIN_PX + GAP_PX, button.size.h).into(),
                );
                draw_classic_start(canvas, painter, button, model.is_start_open);
            }
            TaskbarPart::Start => draw_start_mark(canvas, painter, *rect, model.is_start_open),
            TaskbarPart::Pin(index) => draw_centered_icon(canvas, painter, *rect, &model.pins[*index].icon),
            TaskbarPart::Task(window) => {
                let Some(task) = model.tasks.iter().find(|task| task.window == *window) else {
                    continue;
                };
                if is_classic(canvas) {
                    draw_classic_task(canvas, painter, button, task, model.pressed == Some(*window));
                } else {
                    draw_task_icon(canvas, painter, *rect, task);
                }
            }
            TaskbarPart::Tray(index) => draw_tray_picture(canvas, painter, *rect, &model.tray[*index].image),
            TaskbarPart::Status(name) => draw_status(canvas, painter, *rect, name, model.battery_percent.filter(|_| !is_vertical)),
            TaskbarPart::Clock => draw_clock(canvas, *rect, model),
            TaskbarPart::ShowDesktop if is_classic(canvas) => {
                let button = if is_vertical { inset(*rect, 2) } else { button };
                canvas.panel(button, if model.is_peeking { Edge::Pressed } else { Edge::Raised });
            }
            TaskbarPart::ShowDesktop => {
                let size = if is_vertical { (rect.size.w, 1) } else { (1, rect.size.h) };
                let corner = if is_vertical { (0, 4) } else { (4, 0) };
                let line = Rect::new(rect.loc + Point::from(corner), size.into());
                canvas.tint(line, 0, palette.taskbar_text, 70);
            }
            TaskbarPart::Empty => {}
        }
    }
}

/// Lightens a part of the taskbar under the pointer or of the window in use.
fn draw_light(canvas: &mut Canvas, rect: Rect) {
    const OPACITY: u8 = 36;
    let is_round = canvas.metrics.control_corner_px > 0;
    let area = if is_round { inset(rect, 3) } else { rect };
    canvas.tint(area, canvas.metrics.control_corner_px, canvas.palette.taskbar_text, OPACITY);
}

fn draw_start_mark(canvas: &mut Canvas, painter: &Painter, rect: Rect, is_open: bool) {
    if is_open {
        draw_light(canvas, rect);
    }
    let icon = painter.icons.drawn("start", scaled(metrics::MEDIUM_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, centered(rect, metrics::MEDIUM_ICON_PX));
}

fn centered(rect: Rect, size_px: i32) -> Point<i32, Logical> {
    rect.loc + Point::from(((rect.size.w - size_px) / 2, (rect.size.h - size_px) / 2))
}

fn draw_centered_icon(canvas: &mut Canvas, painter: &Painter, rect: Rect, name: &str) {
    let icon = painter.icons.application(name, scaled(metrics::MEDIUM_ICON_PX, canvas.scale));
    canvas.bitmap(&icon, centered(rect, metrics::MEDIUM_ICON_PX));
}

/// Draws the button of an open window, marked with a line or a frame.
fn draw_task_icon(canvas: &mut Canvas, painter: &Painter, rect: Rect, task: &TaskButton) {
    let palette = canvas.palette;
    if task.needs_attention {
        canvas.tint(rect, 0, Color(0xDA7B11), 200);
    } else if task.is_active {
        draw_light(canvas, rect);
    }
    draw_centered_icon(canvas, painter, rect, &task.icon);
    let line_px = match canvas.theme.look {
        Look::Seven | Look::Eight => {
            let frame = Rect::new(rect.loc + Point::from((1, 2)), (rect.size.w - 2, rect.size.h - 4).into());
            canvas.outline(frame, canvas.metrics.control_corner_px, palette.disabled_text);
            return;
        }
        Look::Eleven if task.is_active => 16,
        Look::Eleven => 6,
        _ if task.is_active => rect.size.w,
        _ => rect.size.w - 12,
    };
    let height = if canvas.theme.look == Look::Eleven { 3 } else { 2 };
    let corner = (
        rect.loc.x + (rect.size.w - line_px) / 2,
        rect.loc.y + rect.size.h - height - if height > 2 { 2 } else { 0 },
    );
    let color = if canvas.theme.look == Look::Eleven && !task.is_active {
        palette.disabled_text
    } else {
        palette.selection
    };
    canvas.round_fill(Rect::new(corner.into(), (line_px, height).into()), height / 2, color);
}

fn draw_clock(canvas: &mut Canvas, rect: Rect, model: &TaskbarModel) {
    let style = TextStyle::new(canvas.palette.taskbar_text).aligned(Align::Center);
    let width = rect.size.w - TRAY_PADDING_PX + 2;
    if is_classic(canvas) && rect.size.h != VERTICAL_CLOCK_PX {
        let text = Rect::new(rect.loc + Point::from((0, 1)), (width, rect.size.h).into());
        canvas.text(&format!("{}  {}", model.date, model.time), text, style);
        return;
    }
    let half = rect.size.h / 2;
    canvas.text(
        &model.time,
        Rect::new(rect.loc + Point::from((0, 3)), (width, half - 2).into()),
        style,
    );
    canvas.text(
        &model.date,
        Rect::new(rect.loc + Point::from((0, half)), (width, half - 3).into()),
        style,
    );
}

fn is_battery(status: &str) -> bool {
    status.starts_with("battery")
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
            (rect.size.h - metrics::SMALL_ICON_PX) / 2,
        ))
}

fn draw_tray_box(canvas: &mut Canvas, bar: Rect, parts: &[(Rect, TaskbarPart)]) {
    let in_tray = |part: &TaskbarPart| matches!(part, TaskbarPart::Tray(_) | TaskbarPart::Status(_) | TaskbarPart::Clock);
    let areas = || parts.iter().filter(|(_, part)| in_tray(part)).map(|(rect, _)| *rect);
    let left = areas().map(|rect| rect.loc.x).min().unwrap_or(bar.loc.x) - TRAY_PADDING_PX;
    let right = areas().map(|rect| rect.loc.x + rect.size.w).max().unwrap_or(bar.loc.x);
    canvas.edge(
        Rect::new((left, bar.loc.y + 5).into(), (right - left, bar.size.h - 8).into()),
        Edge::ThinSunken,
    );
}

fn draw_classic_start(canvas: &mut Canvas, painter: &Painter, button: Rect, is_open: bool) {
    let palette = canvas.palette;
    canvas.panel(button, if is_open { Edge::Pressed } else { Edge::Raised });
    let shift = i32::from(is_open);
    let icon = painter.icons.drawn("start", scaled(metrics::SMALL_ICON_PX, canvas.scale));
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

fn draw_classic_task(canvas: &mut Canvas, painter: &Painter, button: Rect, task: &TaskButton, is_pressed: bool) {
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
    let icon = painter
        .icons
        .built_in(name, scaled(metrics::SMALL_ICON_PX, canvas.scale), canvas.palette.taskbar_text);
    canvas.bitmap(&icon, tray_icon_corner(rect));
    if is_battery(name)
        && let Some(percent) = battery_percent
    {
        let label = Rect::new(
            rect.loc + Point::from((TRAY_ICON_STEP_PX - 1, 1)),
            (rect.size.w - TRAY_ICON_STEP_PX + 3, rect.size.h).into(),
        );
        canvas.text(&battery_label(percent), label, TextStyle::new(canvas.palette.taskbar_text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{Look, Theme, ThemeKind};

    const SCREEN: (i32, i32) = (1280, 720);

    fn show(task_count: u64, side: TaskbarSide) -> Taskbar {
        let theme = Theme {
            look: Look::Classic,
            kind: ThemeKind::Dark,
        };
        let painter = Painter::new(theme, side);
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
            time: "12:30:00".into(),
            date: "12/18/2026".into(),
            pins: Vec::new(),
            hovered: None,
            is_peeking: false,
            pressed: None,
        };
        let mut taskbar = Taskbar::default();
        taskbar.show(&painter, Rect::from_size(SCREEN.into()), 1.0, model);
        taskbar
    }

    #[test]
    fn screen_corners_hit_start_and_show_desktop() {
        let taskbar = show(1, TaskbarSide::Bottom);
        assert_eq!(taskbar.part_at((0.0, 719.0).into()), Some(TaskbarPart::Start));
        assert_eq!(taskbar.part_at((1279.0, 719.0).into()), Some(TaskbarPart::ShowDesktop));
        assert_eq!(taskbar.part_at((640.0, 300.0).into()), None);
    }

    #[test]
    fn many_windows_shrink_without_covering_the_tray() {
        let taskbar = show(15, TaskbarSide::Bottom);
        let tray_start = taskbar.part_rect(TaskbarPart::Status("network")).unwrap().loc.x;
        let last = taskbar.part_rect(TaskbarPart::Task(14)).unwrap();
        assert!(last.loc.x + last.size.w <= tray_start);
    }

    #[test]
    fn bars_on_every_side_keep_their_parts_apart() {
        for side in TaskbarSide::ALL {
            let taskbar = show(6, side);
            let bar = taskbar.panel.rect().unwrap();
            for (index, (rect, part)) in taskbar.parts.iter().enumerate() {
                assert!(bar.contains_rect(*rect), "{part:?} leaves the bar on the {side:?}");
                for (other, other_part) in &taskbar.parts[index + 1..] {
                    let shared = rect.intersection(*other).map_or(0, |shared| shared.size.w * shared.size.h);
                    assert_eq!(shared, 0, "{part:?} covers {other_part:?} on the {side:?}");
                }
            }
        }
    }

    #[test]
    fn windows_never_go_under_the_bar() {
        let screen = Rect::new((100, 50).into(), SCREEN.into());
        for side in TaskbarSide::ALL {
            let (bar, free) = split_screen(screen, &Painter::new(Theme::default(), side));
            assert!(screen.contains_rect(bar) && screen.contains_rect(free));
            assert_eq!(bar.size.w * bar.size.h + free.size.w * free.size.h, SCREEN.0 * SCREEN.1);
        }
    }
}
