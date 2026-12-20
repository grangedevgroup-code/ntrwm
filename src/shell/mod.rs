//! Everything the desktop shows around the windows.

pub mod actions;
pub mod dialogs;
pub mod drag;
pub mod files;
pub mod flyout;
pub mod gallery;
pub mod launch;
pub mod menus;
pub mod notifications;
pub mod pointer;
pub mod start;

use std::{collections::HashMap, path::PathBuf, time::Instant};

use smithay::{
    backend::renderer::{
        Color32F,
        element::{memory::MemoryRenderBuffer, solid::SolidColorBuffer},
    },
    output::Output,
    utils::{Logical, Point},
};

use self::{dialogs::DialogKind, menus::OpenMenu, notifications::ShownNotification};
use crate::{
    action::WindowId,
    agenda::Agenda,
    apps::AppList,
    clock::{self, CalendarView, Day},
    config::Config,
    render::to_color32f,
    state::Rwm,
    ui::{
        canvas::Rect,
        desktop::Desktop,
        dialog::Dialog,
        flyout::Flyout,
        frame::FramePart,
        gallery::{Gallery, GalleryKind},
        level::LevelBar,
        monitor::{MonitorExtras, SystemMonitor},
        overlays::{Notification, Tooltip},
        panel::Painter,
        start::StartMenu,
        taskbar::{TaskButton, Taskbar, TaskbarModel},
        theme::Look,
    },
};

const OUTLINE_PX: i32 = 4;

/// A background picture that already has the size of its screen.
pub struct Wallpaper {
    pub path: PathBuf,
    pub size_px: (i32, i32),
    pub buffer: MemoryRenderBuffer,
}

pub struct Shell {
    pub painter: Painter,
    pub apps: AppList,
    /// Set when something the desktop draws may look different.
    pub needs_update: bool,
    pub menu: Option<OpenMenu>,
    /// The Start menu of every look except the classic one.
    pub start: Option<StartMenu>,
    /// The open panel next to the tray.
    pub flyout: Option<Flyout>,
    pub level: LevelBar,
    /// Copied text, newest first.
    pub clipboard_history: Vec<String>,
    /// Notifications of this session with the time they arrived, newest last.
    pub notification_history: Vec<(String, Notification)>,
    /// Set while notifications are only kept and not shown.
    pub is_quiet: bool,
    /// The last dialog is in front.
    pub dialogs: Vec<Dialog<DialogKind>>,
    /// Whether the dialog in front has the keyboard.
    pub is_dialog_active: bool,
    pub taskbars: HashMap<String, Taskbar>,
    pub desktop: Desktop,
    pub monitor: SystemMonitor,
    pub tooltip: Tooltip,
    /// Window pictures of Alt+Tab, Task View or a taskbar button.
    pub gallery: Option<Gallery>,
    pub notifications: Vec<ShownNotification>,
    pub is_peeking: bool,
    /// Shows where a dragged window will go.
    pub snap_outline: Vec<(SolidColorBuffer, Point<i32, Logical>)>,
    pub wallpapers: HashMap<String, Wallpaper>,
    /// The task button the mouse holds down.
    pub pressed_task: Option<WindowId>,
    /// The title bar button the mouse holds down.
    pub pressed_frame: Option<(WindowId, FramePart)>,
    /// The title bar button under the mouse.
    pub hovered_frame: Option<(WindowId, FramePart)>,
    pub run_history: Vec<String>,
    pub agenda: Agenda,
    pub calendar: CalendarView,
    /// Until when the pointer shows that a program is starting.
    pub busy_until: Option<Instant>,
    layout: ShellLayout,
}

impl Shell {
    pub fn new(config: &Config) -> Self {
        let mut desktop = Desktop::default();
        desktop.reload(&config.desktop);
        Self {
            painter: Painter::new(config.chosen_theme(), config.chosen_taskbar_side()),
            apps: AppList::load(),
            needs_update: true,
            menu: None,
            start: None,
            flyout: None,
            level: LevelBar::default(),
            clipboard_history: Vec::new(),
            notification_history: Vec::new(),
            is_quiet: false,
            dialogs: Vec::new(),
            is_dialog_active: false,
            taskbars: HashMap::new(),
            desktop,
            monitor: SystemMonitor::default(),
            tooltip: Tooltip::default(),
            gallery: None,
            notifications: Vec::new(),
            is_peeking: false,
            snap_outline: Vec::new(),
            wallpapers: HashMap::new(),
            layout: ShellLayout::default(),
            pressed_task: None,
            pressed_frame: None,
            hovered_frame: None,
            run_history: Vec::new(),
            agenda: Agenda::load(),
            calendar: CalendarView::on(Day::today()),
            busy_until: None,
        }
    }

    pub fn has_active_dialog(&self) -> bool {
        self.is_dialog_active && !self.dialogs.is_empty()
    }

    /// Returns whether a menu or panel is open that closes on the next click outside.
    pub fn has_popup(&self) -> bool {
        self.menu.is_some() || self.start.is_some() || self.flyout.is_some() || self.has_gallery(GalleryKind::Overview)
    }

    pub fn has_gallery(&self, kind: GalleryKind) -> bool {
        self.gallery.as_ref().is_some_and(|gallery| gallery.kind() == kind)
    }

    pub fn close_gallery(&mut self, kind: GalleryKind) {
        if self.has_gallery(kind) {
            self.gallery = None;
            self.needs_update = true;
        }
    }

    pub fn close_menu(&mut self) {
        if self.menu.take().is_some() {
            self.needs_update = true;
        }
    }

    /// Removes a closed window from everything that still shows it.
    pub fn window_gone(&mut self, id: WindowId) {
        if self.menu.as_ref().is_some_and(|open| open.window == Some(id)) {
            self.close_menu();
        }
        if let Some(gallery) = &mut self.gallery {
            gallery.remove(id);
            if gallery.is_empty() {
                self.gallery = None;
            }
        }
        self.pressed_task = self.pressed_task.filter(|pressed| *pressed != id);
        self.pressed_frame = self.pressed_frame.filter(|(pressed, _)| *pressed != id);
        self.hovered_frame = self.hovered_frame.filter(|(hovered, _)| *hovered != id);
        self.needs_update = true;
    }

    /// Draws a frame around an area, or removes it.
    pub fn set_snap_outline(&mut self, area: Option<Rect>) {
        self.snap_outline = area
            .map(|area| outline(area, to_color32f(self.painter.theme.palette().active_title)))
            .unwrap_or_default();
    }
}

fn outline(area: Rect, color: Color32F) -> Vec<(SolidColorBuffer, Point<i32, Logical>)> {
    let (width, height) = (area.size.w, area.size.h);
    let side_height = height - 2 * OUTLINE_PX;
    let lines = [
        ((0, 0), (width, OUTLINE_PX)),
        ((0, height - OUTLINE_PX), (width, OUTLINE_PX)),
        ((0, OUTLINE_PX), (OUTLINE_PX, side_height)),
        ((width - OUTLINE_PX, OUTLINE_PX), (OUTLINE_PX, side_height)),
    ];
    lines
        .map(|(corner, size)| (SolidColorBuffer::new(size, color), area.loc + Point::from(corner)))
        .into()
}

impl Rwm {
    /// Paints whatever looks different now. Returns whether anything did.
    pub fn update_shell(&mut self) -> bool {
        let painter = self.shell.painter.clone();
        let outputs: Vec<(Output, Rect, f64)> = self
            .space
            .outputs()
            .filter_map(|output| {
                Some((
                    output.clone(),
                    self.space.output_geometry(output)?,
                    output.current_scale().fractional_scale(),
                ))
            })
            .collect();
        let mut has_changed = self.update_taskbars(&painter, &outputs);
        has_changed |= self.update_frames(&painter);
        if let Some((output, _, scale)) = outputs.first() {
            let area = self.work_area(output);
            has_changed |= self.shell.desktop.repaint(&painter, area, *scale);
            has_changed |= self.shell.desktop.repaint_box(&painter, *scale);
            has_changed |= self.update_system_monitor(&painter, area, *scale);
        }
        has_changed |= self.update_notifications(&painter);
        has_changed |= self.update_flyout(&painter);
        let active = self.active_output();
        let active_index = outputs.iter().position(|(output, ..)| Some(output) == active.as_ref());
        let Some((_, screen, scale)) = active_index.map(|index| &outputs[index]) else {
            return has_changed;
        };
        let active_area = active.as_ref().map_or(*screen, |output| self.work_area(output));
        if let Some(open) = &mut self.shell.menu {
            has_changed |= open.menu.repaint(&painter);
        }
        if let Some(start) = &mut self.shell.start {
            has_changed |= start.repaint(&painter);
        }
        let count = self.shell.dialogs.len();
        for (index, dialog) in self.shell.dialogs.iter_mut().enumerate() {
            dialog.set_active(self.shell.is_dialog_active && index + 1 == count);
            has_changed |= dialog.repaint(&painter, *scale);
        }
        if let Some(gallery) = &mut self.shell.gallery {
            has_changed |= gallery.repaint(&painter, *screen, active_area, *scale);
        }
        // Panels that were closed are no longer painted, so the screens are always drawn after an update that removed one.
        has_changed | self.shell_layout_changed()
    }

    /// Returns whether the number of open panels changed since the last call.
    fn shell_layout_changed(&mut self) -> bool {
        let layout = ShellLayout {
            menu_levels: self.shell.menu.as_ref().map_or(0, |open| open.menu.panels().count()),
            dialogs: self.shell.dialogs.len(),
            notifications: self.shell.notifications.len(),
            gallery: self.shell.gallery.as_ref().map(Gallery::kind),
            has_tooltip: self.shell.tooltip.panel.rect().is_some(),
            has_level: self.shell.level.panel.rect().is_some(),
            has_start: self.shell.start.is_some(),
            has_flyout: self.shell.flyout.is_some(),
            is_peeking: self.shell.is_peeking,
            desktop_icons: self.shell.desktop.panels().count(),
        };
        std::mem::replace(&mut self.shell.layout, layout) != layout
    }

    /// Paints the system monitor card while it is on and hides it otherwise.
    fn update_system_monitor(&mut self, painter: &Painter, area: Rect, scale: f64) -> bool {
        let Some(sample) = self.services.system_sample.as_deref() else {
            return self.shell.monitor.hide();
        };
        let extras = MonitorExtras {
            battery: self.services.battery,
            connection: self.services.network.connection.clone(),
        };
        self.shell.monitor.repaint(painter, area, scale, sample, &extras)
    }

    fn update_taskbars(&mut self, painter: &Painter, outputs: &[(Output, Rect, f64)]) -> bool {
        let model = self.taskbar_model();
        let mut has_changed = false;
        self.shell
            .taskbars
            .retain(|name, _| outputs.iter().any(|(output, ..)| output.name() == *name));
        for (output, screen, scale) in outputs {
            let taskbar = self.shell.taskbars.entry(output.name()).or_default();
            has_changed |= taskbar.show(painter, *screen, *scale, model.clone());
        }
        has_changed
    }

    fn taskbar_model(&self) -> TaskbarModel {
        let tasks = self.windows.taskbar().map(|managed| TaskButton {
            window: managed.id,
            title: managed.title.clone(),
            icon: managed.icon.clone(),
            is_active: self.windows.focused == Some(managed.id) && !self.shell.has_active_dialog(),
            needs_attention: managed.needs_attention,
        });
        let battery_percent = self.services.battery.map(|battery| battery.percent);
        let pins = self.taskbar_pins();
        TaskbarModel {
            order: self.taskbar_order(&pins),
            pins,
            hovered: self.input.hovered_part,
            is_start_open: self.start_is_open(),
            tasks: tasks.collect(),
            tray: self.services.tray.iter().map(|item| item.picture.clone()).collect(),
            status: self.status_icons(),
            battery_percent,
            bell: self.has_bell_button().then(|| self.bell_icon()),
            notification_count: self.shell.notification_history.len(),
            time: clock::time_label(self.config.clock_24_hours, clock::Seconds::Hidden),
            date: clock::short_date_label(),
            is_peeking: self.shell.is_peeking,
            pressed: self.shell.pressed_task,
        }
    }

    fn bell_icon(&self) -> &'static str {
        if self.shell.is_quiet { "bell-off" } else { "bell" }
    }

    /// Returns whether the bell has its own button next to the clock.
    fn has_bell_button(&self) -> bool {
        matches!(self.theme().look, Look::Ten | Look::Eleven | Look::Cinnamon)
    }

    /// Returns the names of the built-in tray icons.
    fn status_icons(&self) -> Vec<&'static str> {
        let services = &self.services;
        let mut icons = Vec::new();
        if self.idle.is_kept_awake {
            icons.push("awake");
        }
        icons.push("clipboard");
        if services.bluetooth.has_adapter {
            icons.push("bluetooth");
        }
        icons.push(services.network.icon());
        let speakers = services.sound.speakers;
        icons.extend(speakers.map(|level| level.speaker_icon()));
        icons.extend(
            services
                .battery
                .map(|battery| if battery.is_charging { "battery-charging" } else { "battery" }),
        );
        if !self.has_bell_button() {
            icons.push(self.bell_icon());
        }
        icons
    }

    fn update_frames(&mut self, painter: &Painter) -> bool {
        let shown: Vec<_> = self
            .windows
            .list
            .iter()
            .filter(|managed| managed.is_mapped && !managed.is_minimized)
            .map(|managed| managed.id)
            .collect();
        let mut has_changed = false;
        for id in shown {
            let (Some(content), Some(output)) = (self.content_rect(id), self.output_of(id)) else {
                continue;
            };
            let scale = output.current_scale().fractional_scale();
            let is_active = self.windows.focused == Some(id) && !self.shell.has_active_dialog();
            let pressed = self.shell.pressed_frame.filter(|(window, _)| *window == id).map(|(_, part)| part);
            let hovered = self.shell.hovered_frame.filter(|(window, _)| *window == id).map(|(_, part)| part);
            let Some(managed) = self.windows.get_mut(id) else {
                continue;
            };
            if managed.has_frame() {
                let model = managed.frame_model(is_active, pressed, hovered);
                has_changed |= managed.frame.show(painter, content, scale, &model);
            } else {
                managed.frame.hide();
            }
        }
        has_changed
    }

    /// Loads the background picture for screens that do not have it yet.
    pub fn load_wallpapers(&mut self) {
        let path = PathBuf::from(&self.config.wallpaper);
        if self.config.wallpaper.is_empty() {
            self.shell.wallpapers.clear();
            self.queue_redraw_all();
            return;
        }
        for output in self.space.outputs() {
            let Some(mode) = output.current_mode() else {
                continue;
            };
            let size = output.current_transform().transform_size(mode.size);
            let loaded = self.shell.wallpapers.get(&output.name());
            if loaded.is_none_or(|loaded| loaded.path != path || loaded.size_px != (size.w, size.h)) {
                self.services.load_wallpaper(output.name(), path.clone(), (size.w, size.h));
            }
        }
    }
}

/// Counts of open panels, used to notice when one was closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ShellLayout {
    menu_levels: usize,
    dialogs: usize,
    notifications: usize,
    gallery: Option<GalleryKind>,
    has_tooltip: bool,
    has_level: bool,
    has_start: bool,
    has_flyout: bool,
    is_peeking: bool,
    desktop_icons: usize,
}
