//! The bar along one side of the screen with the Start button, window buttons, tray and clock.

use std::{rc::Rc, sync::Arc};

use resvg::tiny_skia::Pixmap;
use smithay::utils::{Logical, Point};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, inset, scaled},
    icons::fit_pixmap,
    panel::{Painter, Panel, Surface},
    text::Weight,
    theme::{Color, Look, Theme, ThemeKind, metrics},
};
use crate::action::WindowId;

const MARGIN_PX: i32 = 4;
const GAP_PX: i32 = 3;
const MAX_TASK_PX: i32 = 180;
const MIN_TASK_PX: i32 = 34;
const TRAY_PADDING_PX: i32 = 6;
const TRAY_ICON_MARGIN_PX: i32 = 6;
const TRAY_LABEL_LEFT_PX: i32 = 21;
const WHITE: Color = Color(0xFFFFFF);
const BLACK: Color = Color(0x000000);
/// Background of a button whose window wants to be seen.
const ATTENTION: Color = Color(0xDA7B11);
const NOTIFICATION_BUTTON_PX: i32 = 40;
const TASK_ICON_PX: i32 = 24;
/// Icons on the tall buttons of the Windows 7 and 8 looks.
const LARGE_TASK_ICON_PX: i32 = 32;
/// Width of the bar on the left or right side, which fits the date.
const VERTICAL_PX: i32 = 76;
const VERTICAL_BUTTON_PX: i32 = 40;
const VERTICAL_CLOCK_PX: i32 = 40;
const VERTICAL_TRAY_COLUMNS: usize = 3;
const VERTICAL_TRAY_ROW_PX: i32 = 24;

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
    /// Pins and task buttons in the order they appear.
    pub order: Vec<TaskbarPart>,
    pub tray: Vec<TrayPicture>,
    /// Built-in status icons, such as network and volume.
    pub status: Vec<&'static str>,
    pub battery_percent: Option<u8>,
    /// Name of the bell picture for looks that have a button for notifications.
    pub bell: Option<&'static str>,
    pub notification_count: usize,
    pub time: String,
    pub date: String,
    pub is_peeking: bool,
    /// The task button the mouse is holding down.
    pub pressed: Option<WindowId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarPart {
    Start,
    Search,
    TaskView,
    Pin(usize),
    Task(WindowId),
    Tray(usize),
    Status(&'static str),
    Clock,
    /// The button with the bell next to the clock.
    Notifications,
    ShowDesktop,
    Empty,
}

pub struct Taskbar {
    panel: Panel<TaskbarModel>,
    parts: Vec<(Rect, TaskbarPart)>,
}

impl Default for Taskbar {
    fn default() -> Self {
        Self {
            panel: Panel::new(Surface::Taskbar),
            parts: Vec::new(),
        }
    }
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
        Look::Eleven => canvas.metrics.task_px,
        _ => 48,
    }
}

fn show_desktop_px(look: Look) -> i32 {
    match look {
        Look::Seven => 15,
        Look::Ten | Look::Cinnamon => 6,
        Look::Classic | Look::Eight | Look::Eleven => 12,
    }
}

fn tray_step_px(look: Look) -> i32 {
    match look {
        Look::Classic | Look::Seven => 22,
        Look::Eight | Look::Ten => 26,
        Look::Eleven | Look::Cinnamon => 28,
    }
}

/// Returns the buttons in front of the pinned programs, with their widths.
fn first_buttons(canvas: &Canvas) -> Vec<(i32, TaskbarPart)> {
    let mut buttons = vec![(start_width(canvas), TaskbarPart::Start)];
    if matches!(canvas.theme.look, Look::Ten | Look::Eleven) {
        let width = start_width(canvas);
        buttons.extend([(width, TaskbarPart::Search), (width, TaskbarPart::TaskView)]);
    }
    buttons
}

fn battery_label(percent: u8) -> String {
    format!("{percent}%")
}

/// Classic taskbars show only the time, and newer ones the date under it.
fn clock_width(canvas: &Canvas, model: &TaskbarModel) -> i32 {
    const SPACE_PX: i32 = 10;
    let time = canvas.text_width(&model.time, Weight::Regular);
    if is_classic(canvas) {
        time + 2 * SPACE_PX
    } else {
        time.max(canvas.text_width(&model.date, Weight::Regular)) + SPACE_PX
    }
}

/// Returns each clickable part. Parts touch the screen edge so they are easy to hit.
fn layout(canvas: &Canvas, bar: Rect, model: &TaskbarModel) -> Vec<(Rect, TaskbarPart)> {
    let mut parts = Vec::new();
    let column = |x: i32, width: i32| Rect::new((x, bar.loc.y).into(), (width, bar.size.h).into());

    let look = canvas.theme.look;
    let (desktop_px, step_px) = (show_desktop_px(look), tray_step_px(look));
    let mut right = bar.loc.x + bar.size.w - desktop_px;
    parts.push((column(right, desktop_px), TaskbarPart::ShowDesktop));
    if model.bell.is_some() {
        right -= NOTIFICATION_BUTTON_PX;
        parts.push((column(right, NOTIFICATION_BUTTON_PX), TaskbarPart::Notifications));
    } else {
        right -= GAP_PX + TRAY_PADDING_PX;
    }
    let clock = clock_width(canvas, model);
    right -= clock;
    let clock_end = if model.bell.is_some() { 0 } else { TRAY_PADDING_PX };
    parts.push((column(right, clock + clock_end), TaskbarPart::Clock));
    for status in model.status.iter().rev() {
        let mut width = step_px;
        if is_battery(status)
            && is_classic(canvas)
            && let Some(percent) = model.battery_percent
        {
            width += canvas.text_width(&battery_label(percent), Weight::Regular) + 2;
        }
        right -= width;
        parts.push((column(right, width), TaskbarPart::Status(status)));
    }
    for index in (0..model.tray.len()).rev() {
        right -= step_px;
        parts.push((column(right, step_px), TaskbarPart::Tray(index)));
    }

    let first = first_buttons(canvas);
    let start: i32 = first.iter().map(|(width, _)| width).sum();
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
    for (width, part) in first {
        parts.push((column(x, width), part));
        x += width;
    }
    x += if is_classic(canvas) { GAP_PX } else { 0 };
    let end = right - TRAY_PADDING_PX - GAP_PX;
    let width_of = |part: &TaskbarPart| if matches!(part, TaskbarPart::Pin(_)) { pin_px } else { task_px };
    for (width, part) in model.order.iter().map(|part| (width_of(part), *part)) {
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
    let desktop_px = show_desktop_px(canvas.theme.look);
    let mut bottom = bar.loc.y + bar.size.h - desktop_px;
    parts.push((row(bottom, desktop_px), TaskbarPart::ShowDesktop));
    if model.bell.is_some() {
        bottom -= VERTICAL_BUTTON_PX;
        parts.push((row(bottom, VERTICAL_BUTTON_PX), TaskbarPart::Notifications));
    }
    bottom -= VERTICAL_CLOCK_PX + GAP_PX;
    parts.push((row(bottom, VERTICAL_CLOCK_PX), TaskbarPart::Clock));

    let tray = (0..model.tray.len()).map(TaskbarPart::Tray);
    let icons: Vec<TaskbarPart> = tray.chain(model.status.iter().map(|name| TaskbarPart::Status(name))).collect();
    let cell_px = bar.size.w / VERTICAL_TRAY_COLUMNS as i32;
    bottom -= icons.len().div_ceil(VERTICAL_TRAY_COLUMNS) as i32 * VERTICAL_TRAY_ROW_PX;
    for (index, part) in icons.into_iter().enumerate() {
        let column = (index % VERTICAL_TRAY_COLUMNS) as i32;
        let line = (index / VERTICAL_TRAY_COLUMNS) as i32;
        let corner = (bar.loc.x + column * cell_px, bottom + line * VERTICAL_TRAY_ROW_PX);
        parts.push((Rect::new(corner.into(), (cell_px, VERTICAL_TRAY_ROW_PX).into()), part));
    }

    let count = (model.pins.len() + model.tasks.len()) as i32;
    let first = first_buttons(canvas);
    let first_px = first.len() as i32 * VERTICAL_BUTTON_PX;
    let room = bottom - GAP_PX - bar.loc.y - first_px;
    let button_px = if count == 0 {
        0
    } else {
        (room / count).clamp(MIN_TASK_PX, VERTICAL_BUTTON_PX)
    };
    let mut y = bar.loc.y;
    if canvas.metrics.has_centered_taskbar {
        y += ((bar.size.h - first_px - count * button_px) / 2).clamp(0, (room - count * button_px).max(0));
    }
    for (_, part) in first {
        parts.push((row(y, VERTICAL_BUTTON_PX), part));
        y += VERTICAL_BUTTON_PX;
    }
    for part in model.order.iter().copied() {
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
    canvas.glass(bar, palette.taskbar, canvas.metrics.taskbar_opacity);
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
            let upper = Rect::new(bar.loc, (bar.size.w, bar.size.h / 2).into());
            if !is_vertical {
                canvas.gradient(upper, 0, (WHITE, 85), (WHITE, 28));
            }
            canvas.tint(line, 0, BLACK, 190);
            canvas.tint(inner_line(line, painter.taskbar_side), 0, WHITE, 110);
        }
        Look::Eleven | Look::Cinnamon => canvas.tint(line, 0, palette.outline, 150),
        Look::Eight | Look::Ten => {}
    }
    for (rect, part) in parts {
        let button = button_area(bar, *rect);
        let is_lit = model.hovered == Some(*part);
        let has_own_light = matches!(part, TaskbarPart::Empty | TaskbarPart::ShowDesktop)
            || (canvas.theme.look == Look::Seven && matches!(part, TaskbarPart::Start | TaskbarPart::Task(_)));
        if is_lit && !is_classic(canvas) && !has_own_light {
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
            TaskbarPart::Start => draw_start_mark(canvas, painter, *rect, model.is_start_open, is_lit),
            TaskbarPart::Search => draw_symbol(canvas, painter, *rect, "search"),
            TaskbarPart::TaskView => draw_symbol(canvas, painter, *rect, "task-view"),
            TaskbarPart::Notifications => draw_bell(canvas, painter, *rect, model),
            TaskbarPart::Pin(index) => draw_centered_icon(canvas, painter, *rect, &model.pins[*index].icon),
            TaskbarPart::Task(window) => {
                let Some(task) = model.tasks.iter().find(|task| task.window == *window) else {
                    continue;
                };
                if is_classic(canvas) {
                    draw_classic_task(canvas, painter, button, task, model.pressed == Some(*window));
                } else {
                    draw_task_icon(canvas, painter, *rect, task, is_lit);
                }
            }
            TaskbarPart::Tray(index) => draw_tray_picture(canvas, painter, *rect, &model.tray[*index].image),
            TaskbarPart::Status(name) => draw_status(
                canvas,
                painter,
                *rect,
                name,
                model.battery_percent.filter(|_| !is_vertical && is_classic(canvas)),
                model.battery_percent,
            ),
            TaskbarPart::Clock => draw_clock(canvas, *rect, model),
            TaskbarPart::ShowDesktop if is_classic(canvas) => {
                let button = if is_vertical { inset(*rect, 2) } else { button };
                canvas.panel(button, if model.is_peeking { Edge::Pressed } else { Edge::Raised });
            }
            TaskbarPart::ShowDesktop => draw_show_desktop(canvas, *rect, is_vertical, is_lit || model.is_peeking),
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

/// Returns the line next to the outer one, further inside the bar.
fn inner_line(line: Rect, side: TaskbarSide) -> Rect {
    let step = match side {
        TaskbarSide::Bottom => (0, 1),
        TaskbarSide::Top => (0, -1),
        TaskbarSide::Left => (-1, 0),
        TaskbarSide::Right => (1, 0),
    };
    Rect::new(line.loc + Point::from(step), line.size)
}

fn draw_show_desktop(canvas: &mut Canvas, rect: Rect, is_vertical: bool, is_lit: bool) {
    let look = canvas.theme.look;
    if look == Look::Seven {
        let slab = inset(rect, 1);
        canvas.gradient(
            slab,
            0,
            (WHITE, if is_lit { 150 } else { 70 }),
            (WHITE, if is_lit { 90 } else { 15 }),
        );
        canvas.outline_faint(rect, 0, BLACK, 150);
        canvas.outline_faint(slab, 0, WHITE, 90);
        return;
    }
    if is_lit && look != Look::Eleven {
        canvas.tint(rect, 0, canvas.palette.taskbar_text, 40);
    }
    if look == Look::Eleven && !is_lit {
        return;
    }
    let is_thin = rect.size.w.min(rect.size.h) < metrics::SMALL_ICON_PX / 2;
    let offset = if is_thin { 0 } else { rect.size.w.min(rect.size.h) / 2 };
    let (corner, size) = if is_vertical {
        ((6, offset), (rect.size.w - 12, 1))
    } else {
        (
            (offset, if is_thin { 0 } else { 14 }),
            (1, if is_thin { rect.size.h } else { rect.size.h - 28 }),
        )
    };
    canvas.tint(
        Rect::new(rect.loc + Point::from(corner), size.into()),
        0,
        canvas.palette.taskbar_text,
        90,
    );
}

fn draw_start_mark(canvas: &mut Canvas, painter: &Painter, rect: Rect, is_open: bool, is_lit: bool) {
    const ORB_PX: i32 = 38;
    const ELEVEN_MARK_PX: i32 = 24;
    if canvas.theme.look == Look::Seven {
        let orb = painter.icons.drawn("start-orb", scaled(ORB_PX, canvas.scale));
        let corner = centered(rect, ORB_PX);
        canvas.bitmap(&orb, corner);
        if is_lit || is_open {
            canvas.tint(
                inset(Rect::new(corner, (ORB_PX, ORB_PX).into()), 2),
                ORB_PX / 2,
                Color(0xBDEBFF),
                70,
            );
        }
        return;
    }
    if is_open {
        draw_light(canvas, rect);
    }
    if canvas.theme.look == Look::Eleven {
        let mark = painter.icons.drawn("start-bright", scaled(ELEVEN_MARK_PX, canvas.scale));
        canvas.bitmap(&mark, centered(rect, ELEVEN_MARK_PX));
        return;
    }
    if canvas.theme.look == Look::Cinnamon {
        const MENU_MARK_PX: i32 = 20;
        let color = if is_lit || is_open {
            canvas.palette.selection
        } else {
            canvas.palette.taskbar_text
        };
        let mark = painter.icons.built_in("menu-grid", scaled(MENU_MARK_PX, canvas.scale), color);
        canvas.bitmap(&mark, centered(rect, MENU_MARK_PX));
        return;
    }
    let color = if is_lit || is_open {
        lit_mark_color(canvas.theme)
    } else {
        canvas.palette.taskbar_text
    };
    canvas.grid_mark(rect.loc + Point::from((rect.size.w / 2, rect.size.h / 2)), color);
}

/// Returns the color of the Start mark under the pointer.
fn lit_mark_color(theme: Theme) -> Color {
    // The bar of the Windows 8 look is dark in both themes.
    let is_bar_light = theme.kind == ThemeKind::Light && theme.look != Look::Eight;
    if is_bar_light { Color(0x005A9E) } else { Color(0x76B9ED) }
}

fn draw_symbol(canvas: &mut Canvas, painter: &Painter, rect: Rect, name: &str) {
    const SYMBOL_PX: i32 = 18;
    let icon = painter
        .icons
        .built_in(name, scaled(SYMBOL_PX, canvas.scale), canvas.palette.taskbar_text);
    canvas.bitmap(&icon, centered(rect, SYMBOL_PX));
}

/// Draws the bell with a mark that says how many notifications were kept.
fn draw_bell(canvas: &mut Canvas, painter: &Painter, rect: Rect, model: &TaskbarModel) {
    const BADGE_PX: i32 = 15;
    let Some(name) = model.bell else {
        return;
    };
    let icon = painter
        .icons
        .built_in(name, scaled(metrics::SMALL_ICON_PX, canvas.scale), canvas.palette.taskbar_text);
    let corner = centered(rect, metrics::SMALL_ICON_PX);
    canvas.bitmap(&icon, corner);
    if model.notification_count == 0 {
        return;
    }
    let palette = canvas.palette;
    let badge = Rect::new(corner + Point::from((7, 5)), (BADGE_PX, BADGE_PX).into());
    canvas.round_fill(badge, BADGE_PX / 2, palette.selection);
    let style = TextStyle::new(palette.selection_text).aligned(Align::Center).sized(9.0);
    canvas.text(&model.notification_count.min(99).to_string(), badge, style);
}

fn centered(rect: Rect, size_px: i32) -> Point<i32, Logical> {
    rect.loc + Point::from(((rect.size.w - size_px) / 2, (rect.size.h - size_px) / 2))
}

fn draw_centered_icon(canvas: &mut Canvas, painter: &Painter, rect: Rect, name: &str) {
    let is_large = matches!(canvas.theme.look, Look::Seven | Look::Eight) && rect.size.w > LARGE_TASK_ICON_PX;
    let size_px = if is_large { LARGE_TASK_ICON_PX } else { TASK_ICON_PX };
    let icon = painter.icons.application(name, scaled(size_px, canvas.scale));
    canvas.bitmap(&icon, centered(rect, size_px));
}

/// Draws the button of an open window, marked with a line or a frame.
fn draw_task_icon(canvas: &mut Canvas, painter: &Painter, rect: Rect, task: &TaskButton, is_lit: bool) {
    match canvas.theme.look {
        Look::Seven | Look::Eight => {
            draw_framed_task(canvas, rect, task, is_lit);
            draw_centered_icon(canvas, painter, rect, &task.icon);
        }
        _ => {
            if task.needs_attention {
                canvas.tint(rect, canvas.metrics.control_corner_px, ATTENTION, 200);
            } else if task.is_active {
                draw_light(canvas, rect);
            }
            draw_centered_icon(canvas, painter, rect, &task.icon);
            draw_task_line(canvas, rect, task.is_active);
        }
    }
}

/// Draws the glass or flat frame around a task button.
fn draw_framed_task(canvas: &mut Canvas, rect: Rect, task: &TaskButton, is_lit: bool) {
    let is_glass = canvas.theme.look == Look::Seven;
    let corner_px = canvas.metrics.control_corner_px;
    let margin_px = if is_glass { 1 } else { 0 };
    let frame = Rect::new(
        rect.loc + Point::from((1, margin_px)),
        (rect.size.w - 2, rect.size.h - 2 * margin_px).into(),
    );
    let strength = match (task.is_active, is_lit) {
        (true, true) => 150,
        (true, false) => 115,
        (false, true) => 85,
        (false, false) => 40,
    };
    if task.needs_attention {
        canvas.tint(frame, corner_px, ATTENTION, 200);
    } else if is_glass {
        canvas.gradient(frame, corner_px, (WHITE, strength), (WHITE, strength / 4));
        if is_lit {
            let glow = Rect::new(
                frame.loc + Point::from((0, frame.size.h / 2)),
                (frame.size.w, frame.size.h / 2).into(),
            );
            canvas.gradient(glow, corner_px, (Color(0x9FE0FF), 0), (Color(0x9FE0FF), 150));
        }
    } else {
        canvas.tint(frame, 0, WHITE, strength * 2 / 3);
    }
    if is_glass {
        canvas.outline_faint(frame, corner_px, BLACK, 170);
        canvas.outline_faint(inset(frame, 1), corner_px - 1, WHITE, strength.max(90));
    } else {
        canvas.outline_faint(frame, 0, WHITE, strength);
    }
}

/// Draws the line under the icon of an open window.
fn draw_task_line(canvas: &mut Canvas, rect: Rect, is_active: bool) {
    let palette = canvas.palette;
    let look = canvas.theme.look;
    let has_short_line = matches!(look, Look::Eleven | Look::Cinnamon);
    let (width, height, margin) = match (look, is_active) {
        (Look::Eleven, true) => (16, 3, 4),
        (Look::Cinnamon, true) => (rect.size.w - 12, 3, 2),
        (Look::Eleven | Look::Cinnamon, false) => (6, 3, 4),
        (_, true) => (rect.size.w, 2, 0),
        (_, false) => (rect.size.w - 10, 2, 0),
    };
    let corner = (rect.loc.x + (rect.size.w - width) / 2, rect.loc.y + rect.size.h - height - margin);
    let color = match (has_short_line, is_active) {
        (true, false) => palette.disabled_text,
        (true, true) => palette.selection,
        _ => lit_mark_color(canvas.theme),
    };
    canvas.round_fill(Rect::new(corner.into(), (width, height).into()), height / 2, color);
}

fn draw_clock(canvas: &mut Canvas, rect: Rect, model: &TaskbarModel) {
    let style = TextStyle::new(canvas.palette.taskbar_text).aligned(Align::Center);
    let has_end = model.bell.is_none();
    let width = if has_end { rect.size.w - TRAY_PADDING_PX + 2 } else { rect.size.w };
    if is_classic(canvas) && rect.size.h != VERTICAL_CLOCK_PX {
        let text = Rect::new(rect.loc + Point::from((0, 1)), (width, rect.size.h).into());
        canvas.text(&model.time, text, style);
        return;
    }
    const LINE_PX: i32 = 16;
    let top = rect.loc.y + rect.size.h / 2 - LINE_PX;
    for (index, text) in [&model.time, &model.date].into_iter().enumerate() {
        let line = Rect::new((rect.loc.x, top + index as i32 * LINE_PX).into(), (width, LINE_PX).into());
        canvas.text(text, line, style);
    }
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
            TRAY_ICON_MARGIN_PX.min((rect.size.w - metrics::SMALL_ICON_PX) / 2).max(0),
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

fn draw_status(canvas: &mut Canvas, painter: &Painter, rect: Rect, name: &str, label: Option<u8>, charge: Option<u8>) {
    let color = canvas.palette.taskbar_text;
    let icon = painter.icons.built_in(name, scaled(metrics::SMALL_ICON_PX, canvas.scale), color);
    let corner = tray_icon_corner(rect);
    canvas.bitmap(&icon, corner);
    if name == "battery"
        && let Some(percent) = charge
    {
        draw_charge(canvas, corner, percent);
    }
    if is_battery(name)
        && let Some(percent) = label
    {
        let label = Rect::new(
            rect.loc + Point::from((TRAY_LABEL_LEFT_PX, 1)),
            (rect.size.w - TRAY_LABEL_LEFT_PX + 2, rect.size.h).into(),
        );
        canvas.text(&battery_label(percent), label, TextStyle::new(color));
    }
}

/// Fills the battery picture as far as the battery is charged.
fn draw_charge(canvas: &mut Canvas, icon: Point<i32, Logical>, percent: u8) {
    const FULL_PX: i32 = 9;
    const LOW_PERCENT: u8 = 15;
    let width = (i32::from(percent) * FULL_PX / 100).max(1);
    let color = if percent <= LOW_PERCENT {
        Color(0xE8452A)
    } else {
        canvas.palette.taskbar_text
    };
    canvas.fill(Rect::new(icon + Point::from((3, 6)), (width, 4).into()), color);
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
        let tasks: Vec<TaskButton> = (0..task_count).map(task).collect();
        let model = TaskbarModel {
            is_start_open: false,
            order: tasks.iter().map(|task| TaskbarPart::Task(task.window)).collect(),
            tasks,
            tray: Vec::new(),
            status: vec!["network", "volume", "battery"],
            battery_percent: Some(80),
            bell: None,
            notification_count: 0,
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
