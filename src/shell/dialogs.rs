//! The dialogs of the desktop and what their buttons do.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use smithay::{input::keyboard::Keysym, output::Mode};

use crate::{
    action::{Action, NewItem, PowerCommand},
    agenda::{Event, parse_time},
    clock::{self, CalendarView, Day},
    config::{Config, home_folder},
    files::picture_for,
    state::Rwm,
    ui::{
        dialog::{Control, Dialog, DialogEvent, Widget},
        menu::{Anchor, MenuIcon, MenuItem, MenuStyle},
        taskbar::TaskbarSide,
        theme::{Look, ThemeKind},
    },
};

const BUTTON_SIZE: (i32, i32) = (84, 26);
const PICTURE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "svg", "bmp", "gif", "tiff", "webp"];
const MAX_PICTURES: usize = 100;
const SPEEDS: [(&str, f64); 5] = [("Slowest", -0.8), ("Slow", -0.4), ("Normal", 0.0), ("Fast", 0.4), ("Fastest", 0.8)];
const SCREEN_OFF_MINUTES: [u32; 6] = [0, 5, 10, 15, 30, 60];
const SCALES: [f64; 7] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
/// Names shown to the user with the layout and variant the system knows.
const KEYBOARD_LAYOUTS: [(&str, &str, &str); 22] = [
    ("System default", "", ""),
    ("English (US)", "us", ""),
    ("English (US, Dvorak)", "us", "dvorak"),
    ("English (US, Colemak)", "us", "colemak"),
    ("English (US, international)", "us", "intl"),
    ("English (UK)", "gb", ""),
    ("Czech", "cz", ""),
    ("Danish", "dk", ""),
    ("Dutch", "nl", ""),
    ("Finnish", "fi", ""),
    ("French", "fr", ""),
    ("French (Canada)", "ca", ""),
    ("German", "de", ""),
    ("German (Switzerland)", "ch", ""),
    ("Italian", "it", ""),
    ("Norwegian", "no", ""),
    ("Polish", "pl", ""),
    ("Portuguese", "pt", ""),
    ("Portuguese (Brazil)", "br", ""),
    ("Spanish", "es", ""),
    ("Swedish", "se", ""),
    ("Ukrainian", "ua", ""),
];

/// Control numbers of the Run dialog.
mod run {
    pub const COMMAND: usize = 3;
    pub const OK: usize = 4;
}

/// Control numbers of the Shut Down dialog.
mod shut_down {
    pub const FIRST_CHOICE: usize = 2;
    pub const OK: usize = 6;
}

/// Control numbers of the Wi-Fi password dialog.
mod wifi {
    pub const PASSWORD: usize = 2;
    pub const OK: usize = 3;
}

/// Control numbers of the dialog for a new file name.
mod rename {
    pub const NAME: usize = 2;
    pub const OK: usize = 3;
}

/// Control numbers of the dialog for a calendar event.
mod event {
    pub const TITLE: usize = 2;
    pub const TIME: usize = 4;
    pub const OK: usize = 6;
    pub const DELETE: usize = 8;
}

/// Control numbers of the dialog that empties the trash.
mod trash {
    pub const YES: usize = 0;
}

/// Control numbers of the Settings dialog.
mod settings {
    pub const CANCEL: usize = 1;
    pub const APPLY: usize = 2;
    pub const THEME: usize = 3;
    pub const WALLPAPER: usize = 4;
    pub const SCREEN: usize = 5;
    pub const RESOLUTION: usize = 6;
    pub const SCALE: usize = 7;
    pub const LAYOUT: usize = 8;
    pub const SPEED: usize = 9;
    pub const SCREEN_OFF: usize = 10;
    pub const TAP: usize = 11;
    pub const NATURAL_SCROLL: usize = 12;
    pub const CLOCK: usize = 13;
    pub const LOCK: usize = 14;
    pub const LOOK: usize = 15;
    pub const TASKBAR: usize = 16;
}

/// The values behind the lists of the Settings dialog.
pub struct SettingsChoices {
    pictures: Vec<PathBuf>,
    screens: Vec<ScreenChoices>,
}

struct ScreenChoices {
    name: String,
    modes: Vec<Mode>,
    current_mode: usize,
    scale: usize,
}

pub enum DialogKind {
    Run,
    ShutDown,
    Settings(SettingsChoices),
    WifiPassword(String),
    Rename(PathBuf),
    New(NewItem),
    Shortcut,
    Event(Event),
    EmptyTrash,
    Message,
}

fn button(label: &str, position: (i32, i32)) -> Control {
    Control::new(Widget::Button(label.to_owned()), position, BUTTON_SIZE)
}

fn label(text: &str, position: (i32, i32), size: (i32, i32)) -> Control {
    Control::new(Widget::Label(text.to_owned()), position, size)
}

fn icon(name: &'static str) -> Control {
    Control::new(Widget::Icon(name), (14, 16), (32, 32))
}

impl Rwm {
    fn open_dialog(&mut self, kind: DialogKind, title: &str, icon: &'static str, size: (i32, i32), controls: Vec<Control>) {
        let Some(screen) = self.active_output().map(|output| self.work_area(&output)) else {
            return;
        };
        self.shell
            .dialogs
            .push(Dialog::new(kind, title, icon, size, controls, screen, self.theme()));
        self.activate_dialog();
    }

    /// Gives the keyboard to the dialog in front.
    pub fn activate_dialog(&mut self) {
        self.shell.is_dialog_active = true;
        self.shell.needs_update = true;
        self.update_keyboard_focus();
        self.refresh_pointer_focus();
    }

    /// Brings an open dialog to the front instead of opening a second one.
    fn raise_dialog(&mut self, is_wanted: impl Fn(&DialogKind) -> bool) -> bool {
        let Some(index) = self.shell.dialogs.iter().position(|dialog| is_wanted(&dialog.kind)) else {
            return false;
        };
        let dialog = self.shell.dialogs.remove(index);
        self.shell.dialogs.push(dialog);
        self.activate_dialog();
        true
    }

    fn close_dialog(&mut self) {
        self.shell.dialogs.pop();
        self.shell.needs_update = true;
        if self.shell.dialogs.is_empty() {
            self.shell.is_dialog_active = false;
            self.update_keyboard_focus();
        }
        self.refresh_pointer_focus();
    }

    pub fn show_message(&mut self, icon_name: &'static str, title: &str, text: &str) {
        let controls = vec![button("OK", (143, 92)), icon(icon_name), label(text, (62, 18), (296, 68))];
        self.open_dialog(DialogKind::Message, title, icon_name, (370, 130), controls);
    }

    pub fn show_about(&mut self) {
        let text = format!(
            "ntrwm {}\nA Wayland window manager with a full desktop built in.\nScreen: {}",
            env!("CARGO_PKG_VERSION"),
            self.active_output()
                .and_then(|output| output.current_mode())
                .map_or("none".to_owned(), mode_label)
        );
        self.show_message("information", "About ntrwm", &text);
    }

    pub fn show_run_dialog(&mut self) {
        if self.raise_dialog(|kind| matches!(kind, DialogKind::Run)) {
            return;
        }
        let text = "Type the name of a program, folder, document or web address, and it will be opened for you.";
        let last = self.shell.run_history.last().map_or("", String::as_str);
        let controls = vec![
            icon("run"),
            label(text, (62, 14), (300, 40)),
            label("Open:", (14, 68), (44, 20)),
            Control::new(Widget::text(last), (62, 64), (300, 24)),
            button("OK", (190, 102)),
            button("Cancel", (280, 102)),
        ];
        self.open_dialog(DialogKind::Run, "Run", "run", (376, 140), controls);
    }

    pub fn show_shut_down_dialog(&mut self) {
        if self.raise_dialog(|kind| matches!(kind, DialogKind::ShutDown)) {
            return;
        }
        let radio = |text: &str, index: i32| {
            Control::new(
                Widget::Radio {
                    label: text.to_owned(),
                    is_on: index == 0,
                },
                (66, 42 + index * 24),
                (220, 20),
            )
        };
        let controls = vec![
            icon("shutdown"),
            label("What do you want the computer to do?", (62, 16), (250, 20)),
            radio("Shut down", 0),
            radio("Restart", 1),
            radio("Sleep", 2),
            radio("Log out", 3),
            button("OK", (138, 148)),
            button("Cancel", (228, 148)),
        ];
        self.open_dialog(DialogKind::ShutDown, "Shut Down", "shutdown", (324, 186), controls);
    }

    pub fn ask_wifi_password(&mut self, name: String) {
        let controls = vec![
            icon("network"),
            label(&format!("Enter the password for \"{name}\":"), (62, 14), (290, 38)),
            Control::new(Widget::secret(), (62, 54), (290, 24)),
            button("Connect", (178, 92)),
            button("Cancel", (268, 92)),
        ];
        self.open_dialog(DialogKind::WifiPassword(name), "Wi-Fi Password", "network", (366, 130), controls);
    }

    pub fn ask_file_name(&mut self, path: PathBuf) {
        let picture = picture_for(&path);
        self.open_name_dialog("Rename", picture, &path, DialogKind::Rename(path.clone()));
    }

    pub fn ask_new_name(&mut self, new: NewItem, suggested: &Path) {
        let picture = if new == NewItem::Folder { "folder" } else { picture_for(suggested) };
        self.open_name_dialog("New", picture, suggested, DialogKind::New(new));
    }

    fn open_name_dialog(&mut self, title: &str, picture: &'static str, path: &Path, kind: DialogKind) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let controls = vec![
            icon(picture),
            label("Type a name:", (62, 14), (290, 20)),
            Control::new(Widget::text(&name), (62, 40), (290, 24)),
            button("OK", (178, 80)),
            button("Cancel", (268, 80)),
        ];
        self.open_dialog(kind, title, "file", (366, 118), controls);
    }

    pub fn ask_shortcut(&mut self) {
        let controls = vec![
            icon("link"),
            label("Type the location of a file or folder, or a web address:", (62, 14), (320, 20)),
            Control::new(Widget::text(""), (62, 40), (320, 24)),
            button("OK", (208, 80)),
            button("Cancel", (298, 80)),
        ];
        self.open_dialog(DialogKind::Shortcut, "New Shortcut", "link", (396, 118), controls);
    }

    pub fn ask_event(&mut self, event: Event) {
        let is_new = event.id == 0;
        let time = event.minute.map(|minute| clock::minute_label(minute, self.config.clock_24_hours));
        let mut controls = vec![
            icon("calendar"),
            label("Event:", (62, 18), (60, 20)),
            Control::new(Widget::text(&event.title), (126, 16), (256, 24)),
            label("Time:", (62, 50), (60, 20)),
            Control::new(Widget::text(&time.unwrap_or_default()), (126, 48), (90, 24)),
            label("Empty for the whole day", (226, 50), (160, 20)),
            button("OK", (208, 90)),
            button("Cancel", (298, 90)),
        ];
        if !is_new {
            controls.push(button("Delete", (14, 90)));
        }
        let title = event.day.label();
        self.open_dialog(DialogKind::Event(event), &title, "calendar", (396, 128), controls);
    }

    /// Saves what was typed for an event, and explains what is wrong with it otherwise.
    fn save_event(&mut self, mut event: Event, title: &str, time: &str) {
        if title.is_empty() {
            self.show_message("error", "Calendar", "Type what the event is.");
            return;
        }
        event.title = title.to_owned();
        event.minute = parse_time(time);
        if event.minute.is_none() && !time.is_empty() {
            self.show_message("error", "Calendar", "Type the time like 15:30 or 3:30 PM.");
            return;
        }
        let day = event.day;
        let saved = self.shell.agenda.set(event);
        self.event_changed(saved, day);
    }

    /// Closes the dialog and shows the day of the event again.
    fn event_changed(&mut self, saved: io::Result<()>, day: Day) {
        self.close_dialog();
        self.open_page(self.clock_page());
        self.shell.calendar = CalendarView::on(day);
        if let Err(error) = saved {
            self.show_message("error", "Calendar", &format!("The calendar could not be saved.\n{error}"));
        }
    }

    pub fn ask_empty_trash(&mut self) {
        let controls = vec![
            button("Yes", (178, 80)),
            button("No", (268, 80)),
            icon("warning"),
            label(
                "Everything in the Trash will be deleted. You cannot get it back. Do you want to continue?",
                (62, 14),
                (290, 56),
            ),
        ];
        self.open_dialog(DialogKind::EmptyTrash, "Empty Trash", "trash", (366, 118), controls);
    }

    /// Shows names and values below each other.
    pub fn show_details(&mut self, title: &str, icon_name: &'static str, lines: &[(&str, &str)]) {
        const LINE_PX: i32 = 24;
        let bottom = 18 + lines.len() as i32 * LINE_PX + 12;
        let mut controls = vec![button("OK", (318, bottom)), icon(icon_name)];
        for (index, (name, value)) in lines.iter().enumerate() {
            let y = 18 + index as i32 * LINE_PX;
            controls.push(label(&format!("{name}:"), (62, y), (70, 20)));
            controls.push(label(value, (136, y), (270, 20)));
        }
        self.open_dialog(DialogKind::Message, title, icon_name, (416, bottom + 38), controls);
    }

    pub fn show_settings(&mut self) {
        if self.raise_dialog(|kind| matches!(kind, DialogKind::Settings(_))) {
            return;
        }
        let choices = SettingsChoices {
            pictures: find_pictures(&self.config.wallpaper),
            screens: self.screen_choices(),
        };
        let controls = settings_controls(&self.config, &choices);
        self.open_dialog(DialogKind::Settings(choices), "Desktop Settings", "display", (420, 512), controls);
    }

    fn screen_choices(&self) -> Vec<ScreenChoices> {
        let choices = |output: &smithay::output::Output| {
            let mut modes = output.modes();
            modes.sort_by_key(|mode| std::cmp::Reverse((mode.size.w, mode.size.h, mode.refresh)));
            modes.dedup();
            let scale = output.current_scale().fractional_scale();
            let distance = |index: &usize| ((SCALES[*index] - scale).abs() * 100.0) as i32;
            ScreenChoices {
                name: output.name(),
                current_mode: modes.iter().position(|mode| Some(*mode) == output.current_mode()).unwrap_or(0),
                modes,
                scale: (0..SCALES.len()).min_by_key(distance).unwrap_or(0),
            }
        };
        self.space.outputs().map(choices).collect()
    }

    pub fn dialog_key_pressed(&mut self, key: Keysym, has_control: bool) {
        if let Some(dialog) = self.shell.dialogs.last_mut() {
            let event = dialog.key_pressed(key, has_control);
            self.handle_dialog_event(event);
        }
    }

    pub fn handle_dialog_event(&mut self, event: DialogEvent) {
        self.shell.needs_update = true;
        match event {
            DialogEvent::None => {}
            DialogEvent::Cancel => self.close_dialog(),
            DialogEvent::Paste => self.paste_into_dialog(),
            DialogEvent::OpenChoices(control) => self.open_choices(control),
            DialogEvent::Activated(control) => self.dialog_control_activated(control),
        }
    }

    fn open_choices(&mut self, control: usize) {
        let Some(dialog) = self.shell.dialogs.last() else {
            return;
        };
        let Widget::Choice { options, selected } = dialog.widget(control) else {
            return;
        };
        let item = |(option, label): (usize, &String)| {
            let icon = if option == *selected { MenuIcon::Radio } else { MenuIcon::None };
            MenuItem::new(label.as_str(), icon, Action::ChooseOption { control, option })
        };
        let items = options.iter().enumerate().map(item).collect();
        let current = *selected;
        let area = dialog.control_rect(control);
        let corner = (area.loc.x, area.loc.y + area.size.h).into();
        self.open_menu(items, MenuStyle::Compact, Anchor::Below(corner), None);
        if let Some(open) = &mut self.shell.menu {
            open.menu.select(current);
        }
    }

    pub fn choose_dialog_option(&mut self, control: usize, option: usize) {
        if let Some(dialog) = self.shell.dialogs.last_mut() {
            dialog.select(control, option);
            self.dialog_control_activated(control);
        }
    }

    fn dialog_control_activated(&mut self, control: usize) {
        let Some(dialog) = self.shell.dialogs.last_mut() else {
            return;
        };
        if !matches!(dialog.widget(control), Widget::Button(_)) {
            update_screen_lists(dialog, control);
            self.shell.needs_update = true;
            return;
        }
        match &dialog.kind {
            DialogKind::Settings(_) => self.settings_button_pressed(control),
            DialogKind::Run if control == run::OK => {
                let command = dialog.text(run::COMMAND).trim().to_owned();
                self.close_dialog();
                self.run_command(&command);
            }
            DialogKind::ShutDown if control == shut_down::OK => {
                let commands = [
                    PowerCommand::ShutDown,
                    PowerCommand::Restart,
                    PowerCommand::Sleep,
                    PowerCommand::LogOut,
                ];
                let chosen = (0..commands.len()).find(|index| dialog.is_on(shut_down::FIRST_CHOICE + index));
                self.close_dialog();
                if let Some(index) = chosen {
                    self.perform(Action::Power(commands[index]));
                }
            }
            DialogKind::WifiPassword(name) if control == wifi::OK => {
                self.services
                    .connect_wifi(name.clone(), Some(dialog.text(wifi::PASSWORD).to_owned()));
                self.close_dialog();
            }
            DialogKind::Rename(path) if control == rename::OK => {
                let (path, name) = (path.clone(), dialog.text(rename::NAME).trim().to_owned());
                match self.rename_file(&path, &name) {
                    Ok(()) => self.close_dialog(),
                    Err(problem) => self.show_message("error", "Rename", &problem),
                }
            }
            DialogKind::New(new) if control == rename::OK => {
                let (new, name) = (new.clone(), dialog.text(rename::NAME).trim().to_owned());
                match self.create_named_item(&new, &name) {
                    Ok(()) => self.close_dialog(),
                    Err(problem) => self.show_message("error", "New", &problem),
                }
            }
            DialogKind::Shortcut if control == rename::OK => {
                let target = dialog.text(rename::NAME).trim().to_owned();
                match self.create_shortcut(&target) {
                    Ok(()) => self.close_dialog(),
                    Err(problem) => self.show_message("error", "New Shortcut", &problem),
                }
            }
            DialogKind::Event(event) if control == event::OK => {
                let (title, time) = (
                    dialog.text(event::TITLE).trim().to_owned(),
                    dialog.text(event::TIME).trim().to_owned(),
                );
                let event = event.clone();
                self.save_event(event, &title, &time);
            }
            DialogKind::Event(event) if control == event::DELETE => {
                let (id, day) = (event.id, event.day);
                let saved = self.shell.agenda.remove(id);
                self.event_changed(saved, day);
            }
            DialogKind::EmptyTrash if control == trash::YES => {
                self.close_dialog();
                self.empty_trash();
            }
            DialogKind::Run
            | DialogKind::ShutDown
            | DialogKind::WifiPassword(_)
            | DialogKind::Rename(_)
            | DialogKind::New(_)
            | DialogKind::Shortcut
            | DialogKind::Event(_)
            | DialogKind::EmptyTrash
            | DialogKind::Message => self.close_dialog(),
        }
    }

    fn settings_button_pressed(&mut self, control: usize) {
        if control != settings::CANCEL
            && let Some(dialog) = self.shell.dialogs.last()
            && let DialogKind::Settings(choices) = &dialog.kind
        {
            let config = read_settings(dialog, choices, self.config.clone());
            self.apply_config(config);
        }
        if control != settings::APPLY {
            self.close_dialog();
        }
    }
}

/// Shows the resolutions of a screen after another screen was chosen.
fn update_screen_lists(dialog: &mut Dialog<DialogKind>, control: usize) {
    if control != settings::SCREEN || !matches!(dialog.kind, DialogKind::Settings(_)) {
        return;
    }
    let index = dialog.selected(settings::SCREEN);
    if let DialogKind::Settings(choices) = &dialog.kind
        && let Some(screen) = choices.screens.get(index)
    {
        let (modes, scale) = (mode_choice(screen), scale_choice(screen));
        dialog.set_widget(settings::RESOLUTION, modes);
        dialog.set_widget(settings::SCALE, scale);
    }
}

fn mode_label(mode: Mode) -> String {
    let refresh_hz = (f64::from(mode.refresh) / 1000.0).round();
    format!("{} x {}, {refresh_hz} Hz", mode.size.w, mode.size.h)
}

fn mode_choice(screen: &ScreenChoices) -> Widget {
    Widget::Choice {
        options: screen.modes.iter().copied().map(mode_label).collect(),
        selected: screen.current_mode,
    }
}

fn scale_choice(screen: &ScreenChoices) -> Widget {
    Widget::Choice {
        options: SCALES.iter().map(|scale| format!("{}%", scale * 100.0)).collect(),
        selected: screen.scale,
    }
}

fn closest_speed(speed: f64) -> usize {
    let distance = |index: &usize| ((SPEEDS[*index].1 - speed).abs() * 100.0) as i32;
    (0..SPEEDS.len()).min_by_key(distance).unwrap_or(2)
}

fn closest_minutes(minutes: u32) -> usize {
    (0..SCREEN_OFF_MINUTES.len())
        .min_by_key(|index| SCREEN_OFF_MINUTES[*index].abs_diff(minutes))
        .unwrap_or(0)
}

fn settings_controls(config: &Config, choices: &SettingsChoices) -> Vec<Control> {
    const LABEL_X: i32 = 26;
    const FIELD_X: i32 = 150;
    const FIELD_SIZE: (i32, i32) = (244, 24);
    let field = |widget: Widget, y: i32| Control::new(widget, (FIELD_X, y), FIELD_SIZE);
    let choice = |options: Vec<String>, selected: usize| Widget::Choice { options, selected };
    let check = |text: &str, is_on: bool, position: (i32, i32)| {
        Control::new(
            Widget::Check {
                label: text.to_owned(),
                is_on,
            },
            position,
            (190, 20),
        )
    };
    let group = |text: &str, y: i32, height: i32| Control::new(Widget::Group(text.to_owned()), (12, y), (396, height));

    let picture_names = choices
        .pictures
        .iter()
        .map(|path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let pictures = std::iter::once("None".to_owned()).chain(picture_names).collect();
    let picture = choices
        .pictures
        .iter()
        .position(|path| path.as_os_str() == config.wallpaper.as_str())
        .map_or(0, |index| index + 1);
    let is_layout = |(_, layout, variant): &(&str, &str, &str)| *layout == config.keyboard.layout && *variant == config.keyboard.variant;
    let minutes_label = |minutes: &u32| {
        if *minutes == 0 {
            "Never".to_owned()
        } else {
            format!("After {minutes} minutes")
        }
    };
    let nothing = || choice(vec!["No screen".to_owned()], 0);
    let screen = choices.screens.first();

    vec![
        button("OK", (138, 476)),
        button("Cancel", (228, 476)),
        button("Apply", (318, 476)),
        field(
            choice(
                ThemeKind::ALL.iter().map(|theme| theme.label().to_owned()).collect(),
                usize::from(config.chosen_theme().kind == ThemeKind::Dark),
            ),
            58,
        ),
        field(choice(pictures, picture), 88),
        field(
            screen.map_or_else(nothing, |_| {
                choice(choices.screens.iter().map(|screen| screen.name.clone()).collect(), 0)
            }),
            174,
        ),
        field(screen.map_or_else(nothing, mode_choice), 204),
        field(screen.map_or_else(nothing, scale_choice), 234),
        field(
            choice(
                KEYBOARD_LAYOUTS.iter().map(|(name, ..)| (*name).to_owned()).collect(),
                KEYBOARD_LAYOUTS.iter().position(is_layout).unwrap_or(0),
            ),
            290,
        ),
        field(
            choice(
                SPEEDS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                closest_speed(config.pointer.speed),
            ),
            320,
        ),
        field(
            choice(
                SCREEN_OFF_MINUTES.iter().map(minutes_label).collect(),
                closest_minutes(config.screen_off_minutes),
            ),
            404,
        ),
        check("Tap touchpad to click", config.pointer.tap_to_click, (LABEL_X, 350)),
        check("Natural scrolling", config.pointer.natural_scroll, (222, 350)),
        check("24-hour clock", config.clock_24_hours, (LABEL_X, 434)),
        check("Lock when screen turns off", config.lock_with_screen_off, (222, 434)),
        field(
            choice(
                Look::ALL.iter().map(|look| look.label().to_owned()).collect(),
                position_of(&Look::ALL, config.chosen_theme().look),
            ),
            28,
        ),
        field(
            choice(
                TaskbarSide::ALL.iter().map(|side| side.label().to_owned()).collect(),
                position_of(&TaskbarSide::ALL, config.chosen_taskbar_side()),
            ),
            118,
        ),
        group("Appearance", 8, 144),
        group("Screen", 154, 114),
        group("Keyboard and Mouse", 270, 108),
        group("General", 384, 80),
        label("Style:", (LABEL_X, 32), (110, 20)),
        label("Theme:", (LABEL_X, 62), (110, 20)),
        label("Background:", (LABEL_X, 92), (110, 20)),
        label("Taskbar:", (LABEL_X, 122), (110, 20)),
        label("Screen:", (LABEL_X, 178), (110, 20)),
        label("Resolution:", (LABEL_X, 208), (110, 20)),
        label("Size:", (LABEL_X, 238), (110, 20)),
        label("Keyboard layout:", (LABEL_X, 294), (120, 20)),
        label("Mouse speed:", (LABEL_X, 324), (110, 20)),
        label("Turn off screen:", (LABEL_X, 408), (120, 20)),
    ]
}

fn position_of<T: PartialEq>(choices: &[T], wanted: T) -> usize {
    choices.iter().position(|choice| *choice == wanted).unwrap_or(0)
}

/// Returns the settings the dialog shows. Values it does not know stay as they were.
fn read_settings(dialog: &Dialog<DialogKind>, choices: &SettingsChoices, mut config: Config) -> Config {
    config.look = Look::ALL[dialog.selected(settings::LOOK)].name().to_owned();
    config.taskbar_side = TaskbarSide::ALL[dialog.selected(settings::TASKBAR)].name().to_owned();
    config.theme = ThemeKind::ALL[dialog.selected(settings::THEME)].name().to_owned();
    let picture = dialog
        .selected(settings::WALLPAPER)
        .checked_sub(1)
        .and_then(|index| choices.pictures.get(index));
    config.wallpaper = picture.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
    let (_, layout, variant) = KEYBOARD_LAYOUTS[dialog.selected(settings::LAYOUT)];
    let is_custom_layout = !KEYBOARD_LAYOUTS.iter().any(|(_, known, _)| *known == config.keyboard.layout);
    if !(is_custom_layout && layout.is_empty()) {
        config.keyboard.layout = layout.to_owned();
        config.keyboard.variant = variant.to_owned();
    }
    let speed = dialog.selected(settings::SPEED);
    if speed != closest_speed(config.pointer.speed) {
        config.pointer.speed = SPEEDS[speed].1;
    }
    config.pointer.tap_to_click = dialog.is_on(settings::TAP);
    config.pointer.natural_scroll = dialog.is_on(settings::NATURAL_SCROLL);
    let minutes = dialog.selected(settings::SCREEN_OFF);
    if minutes != closest_minutes(config.screen_off_minutes) {
        config.screen_off_minutes = SCREEN_OFF_MINUTES[minutes];
    }
    config.clock_24_hours = dialog.is_on(settings::CLOCK);
    config.lock_with_screen_off = dialog.is_on(settings::LOCK);
    if let Some(screen) = choices.screens.get(dialog.selected(settings::SCREEN)) {
        let (mode, scale) = (dialog.selected(settings::RESOLUTION), dialog.selected(settings::SCALE));
        let saved = config.displays.entry(screen.name.clone()).or_default();
        if mode != screen.current_mode
            && let Some(mode) = screen.modes.get(mode)
        {
            (saved.width_px, saved.height_px, saved.refresh_mhz) = (Some(mode.size.w), Some(mode.size.h), Some(mode.refresh));
        }
        if scale != screen.scale {
            saved.scale = Some(SCALES[scale]);
        }
    }
    config
}

/// Looks for background pictures in the usual folders.
fn find_pictures(current: &str) -> Vec<PathBuf> {
    let home = home_folder();
    let folders = [
        home.join("Pictures/Wallpapers"),
        home.join("Pictures"),
        "/usr/share/backgrounds".into(),
        "/usr/share/wallpapers".into(),
    ];
    let is_picture = |path: &PathBuf| {
        let extension = path.extension().map(|extension| extension.to_string_lossy().to_lowercase());
        extension.is_some_and(|extension| PICTURE_EXTENSIONS.contains(&extension.as_str()))
    };
    let mut pictures: Vec<PathBuf> = Vec::new();
    if !current.is_empty() {
        pictures.push(current.into());
    }
    let built_in = crate::services::wallpaper::BUILT_IN.iter().map(|(name, _)| PathBuf::from(name));
    pictures.extend(built_in.filter(|path| path.as_os_str() != current));
    for folder in folders {
        let mut found: Vec<PathBuf> = fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(is_picture)
            .collect();
        found.sort();
        pictures.extend(found.into_iter().filter(|path| path.as_os_str() != current));
    }
    pictures.truncate(MAX_PICTURES);
    pictures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::canvas::Rect;

    fn open(config: &Config) -> (Dialog<DialogKind>, SettingsChoices) {
        let mode = |width| Mode {
            size: (width, 1080).into(),
            refresh: 60_000,
        };
        let choices = || SettingsChoices {
            pictures: vec!["/a.png".into()],
            screens: vec![ScreenChoices {
                name: "DP-1".into(),
                modes: vec![mode(1920), mode(1280)],
                current_mode: 0,
                scale: 0,
            }],
        };
        let controls = settings_controls(config, &choices());
        let screen = Rect::from_size((1280, 720).into());
        (
            Dialog::new(
                DialogKind::Settings(choices()),
                "Settings",
                "display",
                (420, 512),
                controls,
                screen,
                config.chosen_theme(),
            ),
            choices(),
        )
    }

    #[test]
    fn unchanged_settings_stay_the_same() {
        let mut config = Config::default();
        config.keyboard.layout = "gr".into();
        config.pointer.speed = 0.13;
        let (dialog, choices) = open(&config);
        let mut read = read_settings(&dialog, &choices, config.clone());
        read.displays.clear();
        assert_eq!(read, config);
    }

    #[test]
    fn chosen_values_are_read_back() {
        let (mut dialog, choices) = open(&Config::default());
        dialog.select(settings::LOOK, 4);
        dialog.select(settings::TASKBAR, 2);
        dialog.select(settings::THEME, 0);
        dialog.select(settings::WALLPAPER, 1);
        dialog.select(settings::RESOLUTION, 1);
        dialog.select(settings::SCALE, 2);
        let config = read_settings(&dialog, &choices, Config::default());
        assert_eq!((config.theme.as_str(), config.wallpaper.as_str()), ("light", "/a.png"));
        assert_eq!((config.look.as_str(), config.taskbar_side.as_str()), ("11", "left"));
        assert_eq!(config.displays["DP-1"].width_px, Some(1280));
        assert_eq!(config.displays["DP-1"].scale, Some(1.5));
    }
}
