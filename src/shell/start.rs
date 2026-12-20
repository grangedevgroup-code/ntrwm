//! Opens the Start menu and runs what the user chooses in it.

use std::{env, path::PathBuf};

use smithay::{
    input::keyboard::Keysym,
    utils::{Logical, Point},
};

use crate::{
    action::{Action, PinPlace, PowerCommand, WindowId},
    apps::{App, AppList, Category},
    config::home_folder,
    files::{picture_for, recent_files},
    input::MouseButton,
    state::Rwm,
    ui::{
        menu::{Anchor, MenuIcon, MenuItem, MenuStyle},
        start::{StartApp, StartLink, StartMenu, StartPart, Step},
        taskbar::{TaskPin, TaskbarPart},
        theme::Look,
    },
};

/// Kinds of programs that are on a new Start menu, in this order.
const FIRST_PIN_CATEGORIES: [Category; 7] = [
    Category::Office,
    Category::Multimedia,
    Category::Graphics,
    Category::Accessories,
    Category::Games,
    Category::System,
    Category::Settings,
];
const MAX_FIRST_PINS: usize = 12;
const MAX_RECENT_FILES: usize = 6;

fn start_app(app: &App) -> StartApp {
    StartApp {
        id: app.id.clone(),
        name: app.name.clone(),
        icon: app.icon.clone(),
        category: app.category.label(),
    }
}

/// Returns the browser, file manager and terminal.
fn main_apps(apps: &AppList) -> Vec<&App> {
    [apps.browser(), apps.file_manager(), apps.terminal()]
        .into_iter()
        .flatten()
        .collect()
}

fn first_start_pins(apps: &AppList) -> Vec<String> {
    let mut pins: Vec<String> = main_apps(apps).into_iter().map(|app| app.id.clone()).collect();
    for category in FIRST_PIN_CATEGORIES {
        let added = apps.visible().filter(|app| app.category == category && !pins.contains(&app.id));
        let added: Vec<String> = added.take(2).map(|app| app.id.clone()).collect();
        pins.extend(added);
    }
    pins.truncate(MAX_FIRST_PINS);
    pins
}

fn start_links(look: Look) -> Vec<StartLink> {
    let link = |label: &str, icon, action| StartLink {
        label: label.to_owned(),
        icon,
        action,
    };
    let mut links = vec![
        link("Documents", "documents", Action::OpenPath(home_folder().join("Documents"))),
        link("Pictures", "pictures", Action::OpenPath(home_folder().join("Pictures"))),
    ];
    if look == Look::Seven {
        links.push(link("Music", "music", Action::OpenPath(home_folder().join("Music"))));
        links.push(link("Computer", "computer", Action::OpenPath("/".into())));
        links.push(link("Terminal", "terminal", Action::OpenTerminal));
        links.push(link("Run...", "run", Action::ShowRunDialog));
    }
    links.push(link("Settings", "settings", Action::ShowSettings));
    links
}

/// Returns the files programs opened last.
fn recent_links() -> Vec<StartLink> {
    let link = |path: PathBuf| StartLink {
        label: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        icon: picture_for(&path),
        action: Action::OpenPath(path),
    };
    recent_files(MAX_RECENT_FILES).into_iter().map(link).collect()
}

impl Rwm {
    pub fn start_is_open(&self) -> bool {
        self.shell.start.is_some() || self.shell.menu.as_ref().is_some_and(|open| open.is_start())
    }

    /// Opens the menu that belongs to the chosen look.
    pub fn toggle_start_menu(&mut self) {
        let was_open = self.start_is_open();
        self.close_popups();
        if was_open {
            return;
        }
        self.shell.apps.refresh();
        let look = self.theme().look;
        if look == Look::Classic {
            self.open_classic_start_menu();
            return;
        }
        let Some(output) = self.active_output() else {
            return;
        };
        self.hide_hover();
        let user = env::var("USER").unwrap_or_else(|_| "User".to_owned());
        let scale = output.current_scale().fractional_scale();
        let side = self.shell.painter.taskbar_side;
        self.shell.start = Some(StartMenu::new(look, side, self.work_area(&output), scale, start_links(look), user));
        if look == Look::Eleven
            && let Some(start) = &mut self.shell.start
        {
            start.set_recent(recent_links());
        }
        self.fill_start_menu();
        self.refresh_pointer_focus();
    }

    /// Shows the programs that fit what was typed.
    fn fill_start_menu(&mut self) {
        let pins = self.pinned(PinPlace::Start);
        let pins = pins.iter().filter_map(|id| self.shell.apps.get(id)).map(start_app).collect();
        if let Some(start) = &mut self.shell.start {
            let search = start.search().trim();
            let apps = if search.is_empty() {
                self.shell.apps.visible().map(start_app).collect()
            } else {
                self.shell.apps.search(search).into_iter().map(start_app).collect()
            };
            start.set_apps(apps, pins);
            self.shell.needs_update = true;
        }
    }

    pub fn pinned(&self, place: PinPlace) -> Vec<String> {
        let chosen = match place {
            PinPlace::Start => &self.config.start_pins,
            PinPlace::Taskbar => &self.config.taskbar_pins,
        };
        chosen.clone().unwrap_or_else(|| match place {
            PinPlace::Start => first_start_pins(&self.shell.apps),
            PinPlace::Taskbar => main_apps(&self.shell.apps).into_iter().map(|app| app.id.clone()).collect(),
        })
    }

    pub fn set_pinned(&mut self, place: PinPlace, app: String, is_pinned: bool) {
        let mut pins = self.pinned(place);
        pins.retain(|pin| *pin != app);
        if is_pinned {
            pins.push(app);
        }
        let mut config = self.config.clone();
        match place {
            PinPlace::Start => config.start_pins = Some(pins),
            PinPlace::Taskbar => config.taskbar_pins = Some(pins),
        }
        self.apply_config(config);
        self.fill_start_menu();
    }

    /// Returns the programs on the taskbar that have no open window.
    pub fn taskbar_pins(&self) -> Vec<TaskPin> {
        let open: Vec<&str> = self
            .windows
            .taskbar()
            .filter_map(|managed| self.shell.apps.for_window(&managed.app_id))
            .map(|app| app.id.as_str())
            .collect();
        let pins = self.pinned(PinPlace::Taskbar);
        let closed = pins.iter().filter(|pin| !open.contains(&pin.as_str()));
        closed
            .filter_map(|id| self.shell.apps.get(id))
            .map(|app| TaskPin {
                id: app.id.clone(),
                name: app.name.clone(),
                icon: app.icon.clone(),
            })
            .collect()
    }

    /// Returns the id of the program a taskbar window button belongs to.
    pub fn app_of_window(&self, window: WindowId) -> Option<String> {
        let managed = self.windows.get(window)?;
        self.shell.apps.for_window(&managed.app_id).map(|app| app.id.clone())
    }

    /// Returns the pinned program a pin or a window button stands for.
    pub fn pinned_app_at(&self, part: TaskbarPart) -> Option<String> {
        let app = match part {
            TaskbarPart::Pin(index) => self.taskbar_pins().into_iter().nth(index).map(|pin| pin.id),
            TaskbarPart::Task(window) => self.app_of_window(window),
            _ => None,
        }?;
        self.pinned(PinPlace::Taskbar).contains(&app).then_some(app)
    }

    /// Returns the taskbar buttons in order, where a running pinned program keeps the place of its pin.
    pub fn taskbar_order(&self, pins: &[TaskPin]) -> Vec<TaskbarPart> {
        let windows: Vec<(WindowId, Option<String>)> = self
            .windows
            .taskbar()
            .map(|managed| (managed.id, self.app_of_window(managed.id)))
            .collect();
        let every_window = windows.iter().map(|(window, _)| TaskbarPart::Task(*window));
        if self.theme().look == Look::Classic {
            return (0..pins.len()).map(TaskbarPart::Pin).chain(every_window).collect();
        }
        let mut order = Vec::new();
        for app in self.pinned(PinPlace::Taskbar) {
            let open: Vec<TaskbarPart> = windows
                .iter()
                .filter(|(_, owner)| owner.as_deref() == Some(app.as_str()))
                .map(|(window, _)| TaskbarPart::Task(*window))
                .collect();
            if open.is_empty() {
                order.extend(pins.iter().position(|pin| pin.id == app).map(TaskbarPart::Pin));
            } else {
                order.extend(open);
            }
        }
        let rest: Vec<TaskbarPart> = every_window.filter(|part| !order.contains(part)).collect();
        order.extend(rest);
        order
    }

    /// Moves a pinned program to the place of another one while it is dragged, and keeps the change in memory.
    pub fn move_pin_onto(&mut self, app: &str, target: &str) {
        let mut pins = self.pinned(PinPlace::Taskbar);
        let (Some(from), Some(to)) = (pins.iter().position(|pin| pin == app), pins.iter().position(|pin| pin == target)) else {
            return;
        };
        if from == to {
            return;
        }
        let moved = pins.remove(from);
        pins.insert(to, moved);
        self.config.taskbar_pins = Some(pins);
        self.shell.needs_update = true;
    }

    pub(super) fn pin_item(&self, place: PinPlace, app: &str) -> MenuItem {
        let is_pinned = self.pinned(place).iter().any(|pin| pin == app);
        let label = match (place, is_pinned) {
            (PinPlace::Start, false) => "Pin to Start",
            (PinPlace::Start, true) => "Unpin from Start",
            (PinPlace::Taskbar, false) => "Pin to Taskbar",
            (PinPlace::Taskbar, true) => "Unpin from Taskbar",
        };
        let action = Action::SetPinned {
            place,
            app: app.to_owned(),
            is_pinned: !is_pinned,
        };
        MenuItem::new(label, MenuIcon::None, action)
    }

    /// Opens the menu of a program on the Start menu or the taskbar.
    pub fn open_app_menu(&mut self, app: &str, anchor: Anchor) {
        let items = vec![
            MenuItem::new("Open", MenuIcon::None, Action::LaunchApp(app.to_owned())),
            MenuItem::separator(),
            self.pin_item(PinPlace::Start, app),
            self.pin_item(PinPlace::Taskbar, app),
        ];
        self.open_menu(items, MenuStyle::Compact, anchor, None);
    }

    pub fn start_clicked(&mut self, part: StartPart, button: MouseButton, position: Point<f64, Logical>) {
        let app = self
            .shell
            .start
            .as_ref()
            .and_then(|start| start.app(part))
            .map(|app| app.id.clone());
        match (button, app) {
            (MouseButton::Left, _) => self.choose_start_part(part),
            (MouseButton::Right, Some(app)) => self.open_app_menu(&app, Anchor::Below(position.to_i32_round())),
            _ => {}
        }
    }

    fn choose_start_part(&mut self, part: StartPart) {
        let Some(start) = &mut self.shell.start else {
            return;
        };
        let action = match part {
            StartPart::App(_) | StartPart::Pin(_) => start.app(part).map(|app| Action::LaunchApp(app.id.clone())),
            StartPart::Link(index) => start.link(index).map(|link| link.action.clone()),
            StartPart::Recent(index) => start.recent(index).map(|link| link.action.clone()),
            StartPart::User => Some(Action::OpenPath(home_folder())),
            StartPart::Power => {
                if let Some(rect) = start.part_rect(part) {
                    self.open_power_menu(rect.loc);
                }
                return;
            }
            StartPart::AllApps => {
                start.toggle_all();
                self.shell.needs_update = true;
                return;
            }
            StartPart::Category(index) => {
                start.choose_category(index);
                self.shell.needs_update = true;
                return;
            }
            StartPart::ScrollBar => return,
        };
        self.close_popups();
        if let Some(action) = action {
            self.perform(action);
        }
        self.refresh_pointer_focus();
    }

    fn open_power_menu(&mut self, corner: Point<i32, Logical>) {
        let item = |label: &str, icon, command| MenuItem::new(label, MenuIcon::BuiltIn(icon), Action::Power(command));
        let items = vec![
            item("Lock", "lock", PowerCommand::Lock),
            item("Sleep", "power", PowerCommand::Sleep),
            item("Log out", "leave", PowerCommand::LogOut),
            item("Restart", "refresh", PowerCommand::Restart),
            item("Shut down", "power", PowerCommand::ShutDown),
        ];
        self.open_menu(items, MenuStyle::Compact, Anchor::Above(corner), None);
    }

    /// Opens the menu of the Start button.
    pub fn open_start_button_menu(&mut self, corner: Point<i32, Logical>) {
        let item = |label: &str, icon, action| MenuItem::new(label, MenuIcon::BuiltIn(icon), action);
        let items = vec![
            item("Settings", "settings", Action::ShowSettings),
            item("Terminal", "terminal", Action::OpenTerminal),
            item("Files", "folder", Action::OpenFiles),
            item("Run...", "run", Action::ShowRunDialog),
            MenuItem::separator(),
            item("About", "help", Action::ShowAbout),
            item("Shut Down...", "shutdown", Action::ShowShutDownDialog),
        ];
        self.open_menu(items, MenuStyle::Compact, Anchor::Above(corner), None);
    }

    pub fn start_key_pressed(&mut self, key: Keysym) {
        let Some(start) = &mut self.shell.start else {
            return;
        };
        self.shell.needs_update = true;
        match key {
            Keysym::Escape if start.search().is_empty() => self.close_popups(),
            Keysym::Escape => self.change_start_search(String::clear),
            Keysym::Up => start.step(Step::Up),
            Keysym::Down | Keysym::Tab => start.step(Step::Down),
            Keysym::Left => start.step(Step::Left),
            Keysym::Right => start.step(Step::Right),
            Keysym::BackSpace => self.change_start_search(|search| {
                search.pop();
            }),
            Keysym::Return | Keysym::KP_Enter => match start.hovered() {
                Some(part) => self.choose_start_part(part),
                None => {
                    let typed = start.search().trim().to_owned();
                    self.close_popups();
                    self.run_command(&typed);
                }
            },
            _ => {
                if let Some(letter) = key.key_char().filter(|letter| !letter.is_control()) {
                    self.change_start_search(|search| search.push(letter));
                }
            }
        }
    }

    fn change_start_search(&mut self, change: impl FnOnce(&mut String)) {
        if let Some(start) = &mut self.shell.start {
            start.change_search(change);
        }
        self.fill_start_menu();
    }
}
