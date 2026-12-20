//! What each menu contains and where it opens.

use smithay::{
    input::keyboard::Keysym,
    utils::{Logical, Point},
};

use crate::{
    action::{Action, PinPlace, PowerCommand, WindowCommand, WindowId},
    apps::App,
    config::home_folder,
    services::TrayMenuItem,
    state::Rwm,
    ui::{
        menu::{Anchor, Menu, MenuIcon, MenuItem, MenuResult, MenuStyle},
        taskbar::{TaskbarPart, TaskbarSide},
        theme::Look,
    },
    windows::{ManagedWindow, Placement},
};

const MAX_SEARCH_RESULTS: usize = 10;

pub struct OpenMenu {
    pub menu: Menu,
    /// The window the menu is about.
    pub window: Option<WindowId>,
    /// What the user typed in the Start menu.
    search: String,
}

impl OpenMenu {
    pub fn is_start(&self) -> bool {
        self.menu.style == MenuStyle::Start
    }
}

fn action_item(label: &str, icon: &'static str, action: Action) -> MenuItem {
    MenuItem::new(label, MenuIcon::BuiltIn(icon), action)
}

fn plain_item(label: &str, action: Action) -> MenuItem {
    MenuItem::new(label, MenuIcon::None, action)
}

fn marked_if(is_marked: bool, mark: MenuIcon) -> MenuIcon {
    if is_marked { mark } else { MenuIcon::None }
}

fn app_item(app: &App) -> MenuItem {
    MenuItem::new(
        app.name.as_str(),
        MenuIcon::App(app.icon.clone()),
        Action::LaunchApp(app.id.clone()),
    )
}

impl Rwm {
    pub fn open_menu(&mut self, items: Vec<MenuItem>, style: MenuStyle, anchor: Anchor, window: Option<WindowId>) {
        let Some(output) = self.active_output() else {
            return;
        };
        let screen = match anchor {
            // Menus of the taskbar open beside it.
            Anchor::Above(_) | Anchor::AboveRight(_) => self.work_area(&output),
            Anchor::Below(_) => self.space.output_geometry(&output).unwrap_or_default(),
        };
        self.hide_hover();
        let scale = output.current_scale().fractional_scale();
        let menu = Menu::open(&self.shell.painter, items, style, anchor, screen, scale);
        self.shell.menu = Some(OpenMenu {
            menu,
            window,
            search: String::new(),
        });
        self.shell.needs_update = true;
        self.refresh_pointer_focus();
    }

    pub fn open_classic_start_menu(&mut self) {
        let output = self.active_output();
        let taskbar = output.and_then(|output| self.shell.taskbars.get(&output.name()));
        let button = taskbar
            .and_then(|taskbar| taskbar.part_rect(TaskbarPart::Start))
            .unwrap_or_default();
        let items = self.start_items();
        self.open_menu(items, MenuStyle::Start, Anchor::Above(button.loc), None);
    }

    fn start_items(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::submenu("Programs", MenuIcon::BuiltIn("programs"), self.program_items()),
            action_item("Documents", "documents", Action::OpenPath(home_folder())),
            MenuItem::submenu("Settings", MenuIcon::BuiltIn("settings"), self.settings_items()),
            action_item("Web Browser", "globe", Action::OpenWeb),
            action_item("Terminal", "terminal", Action::OpenTerminal),
            action_item("About", "help", Action::ShowAbout),
            action_item("Run...", "run", Action::ShowRunDialog),
            MenuItem::separator(),
            action_item("Lock", "lock", Action::Power(PowerCommand::Lock)),
            action_item("Shut Down...", "shutdown", Action::ShowShutDownDialog),
        ]
    }

    /// Groups the installed programs by category.
    fn program_items(&self) -> Vec<MenuItem> {
        let mut groups: Vec<(crate::apps::Category, Vec<MenuItem>)> = Vec::new();
        for app in self.shell.apps.visible() {
            match groups.iter_mut().find(|(category, _)| *category == app.category) {
                Some((_, items)) => items.push(app_item(app)),
                None => groups.push((app.category, vec![app_item(app)])),
            }
        }
        groups.sort_by_key(|(category, _)| *category);
        groups
            .into_iter()
            .map(|(category, items)| MenuItem::submenu(category.label(), MenuIcon::BuiltIn("programs"), items))
            .collect()
    }

    fn settings_items(&self) -> Vec<MenuItem> {
        let mut items = vec![action_item("Desktop Settings...", "display", Action::ShowSettings)];
        items.push(action_item("Network...", "network", Action::OpenNetworkEditor));
        let programs: Vec<_> = self
            .shell
            .apps
            .visible()
            .filter(|app| app.category == crate::apps::Category::Settings)
            .map(app_item)
            .collect();
        if !programs.is_empty() {
            items.push(MenuItem::separator());
            items.extend(programs);
        }
        items
    }

    pub fn open_window_menu(&mut self, id: WindowId, position: Point<i32, Logical>) {
        let Some(managed) = self.windows.get(id) else {
            return;
        };
        let items = window_items(managed);
        self.open_menu(items, MenuStyle::Compact, Anchor::Below(position), Some(id));
    }

    /// Opens the menu of a taskbar button, with pinning for its program and then the window commands.
    pub fn open_task_menu(&mut self, id: WindowId, position: Point<i32, Logical>) {
        let pin = self
            .app_of_window(id)
            .map(|app| [self.pin_item(PinPlace::Taskbar, &app), MenuItem::separator()]);
        if let Some(managed) = self.windows.get(id) {
            let items: Vec<MenuItem> = pin.into_iter().flatten().chain(window_items(managed)).collect();
            self.open_menu(items, MenuStyle::Compact, Anchor::Above(position), Some(id));
        }
    }

    /// Opens the menu a program provides for its tray icon.
    pub fn open_tray_menu(&mut self, service: &str, menu: &str, items: Vec<TrayMenuItem>) {
        let index = self.services.tray.iter().position(|item| item.service == service);
        if let Some(corner) = index.and_then(|index| self.part_corner(TaskbarPart::Tray(index)))
            && !items.is_empty()
        {
            let items = items.into_iter().map(|item| tray_item(service, menu, item)).collect();
            self.open_menu(items, MenuStyle::Compact, Anchor::AboveRight(corner), None);
        }
    }

    /// Opens the menu of the focused window under its title bar.
    pub fn open_focused_window_menu(&mut self) {
        if let Some(id) = self.windows.focused
            && let Some(content) = self.content_rect(id)
        {
            self.open_window_menu(id, content.loc);
        }
    }

    pub fn open_taskbar_menu(&mut self, position: Point<i32, Logical>) {
        let current = self.shell.painter.taskbar_side;
        let side = |side: TaskbarSide| {
            MenuItem::new(
                side.label(),
                marked_if(side == current, MenuIcon::Radio),
                Action::SetTaskbarSide(side),
            )
        };
        let look = |look: Look| {
            let mark = marked_if(look == self.theme().look, MenuIcon::Radio);
            MenuItem::new(look.label(), mark, Action::SetLook(look))
        };
        let items = vec![
            MenuItem::submenu("Taskbar Position", MenuIcon::None, TaskbarSide::ALL.map(side).into()),
            MenuItem::submenu("Style", MenuIcon::None, Look::ALL.map(look).into()),
            MenuItem::separator(),
            plain_item("Cascade Windows", Action::CascadeWindows),
            plain_item("Tile Windows", Action::TileWindows),
            plain_item("Show Desktop", Action::ShowDesktop),
            MenuItem::new(
                "System Monitor",
                marked_if(self.config.desktop.show_system_monitor, MenuIcon::Check),
                Action::ToggleSystemMonitor,
            ),
            MenuItem::separator(),
            action_item("Settings", "settings", Action::ShowSettings),
        ];
        self.open_menu(items, MenuStyle::Compact, Anchor::Above(position), None);
    }

    /// Returns the top right corner of a taskbar part on the active screen.
    pub fn part_corner(&self, part: TaskbarPart) -> Option<Point<i32, Logical>> {
        let taskbar = self.shell.taskbars.get(&self.active_output()?.name())?;
        let rect = taskbar.part_rect(part)?;
        Some(rect.loc + Point::from((rect.size.w, 2)))
    }

    pub fn menu_key_pressed(&mut self, key: Keysym) {
        let painter = self.shell.painter.clone();
        if let Some(open) = &mut self.shell.menu {
            let result = open.menu.key_pressed(&painter, key);
            self.finish_menu_input(result);
        }
    }

    pub fn menu_clicked(&mut self, position: Point<f64, Logical>) {
        let painter = self.shell.painter.clone();
        if let Some(open) = &mut self.shell.menu {
            let result = open.menu.clicked(&painter, position);
            self.finish_menu_input(result);
        }
    }

    fn finish_menu_input(&mut self, result: MenuResult) {
        self.shell.needs_update = true;
        match result {
            MenuResult::Nothing => {}
            MenuResult::Close => self.shell.close_menu(),
            MenuResult::Choose(action) => {
                self.shell.close_menu();
                self.perform(action);
            }
            MenuResult::Search(letter) => self.change_search(|search| search.push(letter)),
            MenuResult::EraseSearch => self.change_search(|search| {
                search.pop();
            }),
        }
        self.refresh_pointer_focus();
    }

    /// Shows the programs that match what was typed.
    fn change_search(&mut self, change: impl FnOnce(&mut String)) {
        let Some(open) = self.shell.menu.as_mut().filter(|open| open.is_start()) else {
            return;
        };
        change(&mut open.search);
        let search = open.search.trim().to_owned();
        let (items, selected) = if search.is_empty() {
            (self.start_items(), None)
        } else {
            (self.search_items(&search), Some(1))
        };
        let painter = self.shell.painter.clone();
        if let Some(open) = &mut self.shell.menu {
            open.menu.replace_items(&painter, items, selected);
        }
    }

    fn search_items(&self, search: &str) -> Vec<MenuItem> {
        let mut items = vec![MenuItem::new(format!("Find: {search}"), MenuIcon::BuiltIn("find"), Action::Nothing).enabled_if(false)];
        items.extend(self.shell.apps.search(search).into_iter().take(MAX_SEARCH_RESULTS).map(app_item));
        items.push(action_item(
            &format!("Run \"{search}\""),
            "run",
            Action::RunCommand(search.to_owned()),
        ));
        items
    }
}

fn tray_item(service: &str, menu: &str, item: TrayMenuItem) -> MenuItem {
    if item.is_separator {
        return MenuItem::separator();
    }
    let icon = match (item.is_on, item.is_radio) {
        (false, _) => MenuIcon::None,
        (true, true) => MenuIcon::Radio,
        (true, false) => MenuIcon::Check,
    };
    if !item.children.is_empty() {
        let children = item.children.into_iter().map(|child| tray_item(service, menu, child)).collect();
        return MenuItem::submenu(item.label, icon, children);
    }
    let action = Action::TrayMenuItem {
        service: service.to_owned(),
        menu: menu.to_owned(),
        id: item.id,
    };
    MenuItem::new(item.label, icon, action).enabled_if(item.is_enabled)
}

fn window_items(managed: &ManagedWindow) -> Vec<MenuItem> {
    let id = managed.id;
    let command = |label: &str, command: WindowCommand| plain_item(label, Action::Window(id, command));
    let is_changed = managed.is_minimized || managed.placement != Placement::Normal;
    let can_maximize = managed.can_maximize() && (managed.placement != Placement::Maximized || managed.is_minimized);
    let on_top = marked_if(managed.is_on_top, MenuIcon::Check);
    vec![
        command("Restore", WindowCommand::Restore).enabled_if(is_changed),
        command("Minimize", WindowCommand::Minimize).enabled_if(!managed.is_minimized),
        command("Maximize", WindowCommand::Maximize).enabled_if(can_maximize),
        MenuItem::separator(),
        MenuItem::new("Always on Top", on_top, Action::Window(id, WindowCommand::ToggleOnTop)),
        MenuItem::separator(),
        command("Close", WindowCommand::Close),
    ]
}
