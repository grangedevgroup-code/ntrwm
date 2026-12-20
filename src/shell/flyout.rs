//! What the pages of the panel next to the tray show, and how it reacts to input.

use std::time::{Duration, Instant};

use smithay::{
    input::keyboard::Keysym,
    utils::{Logical, Point},
};

use crate::{
    action::{Action, Page},
    clock::{self, CalendarView, Day, Month},
    services::{Audio, SoundDevice, SoundSide, bluetooth::Bluetooth, power_mode::PowerMode},
    state::Rwm,
    ui::{
        flyout::{CalendarPage, Flyout, FlyoutPart, Row, SliderKind, Tile, has_tabs},
        gallery::GalleryKind,
        panel::Painter,
        theme::Look,
    },
};

const SCALE_PERCENTS: [i32; 5] = [100, 125, 150, 175, 200];
const MAX_PREVIEW_CHARACTERS: usize = 60;
const KEY_STEP_PERCENT: i32 = 5;
/// Shortest time between two changes while a slider moves.
const SLIDER_INTERVAL: Duration = Duration::from_millis(50);

/// A slider the pointer holds.
pub struct HeldSlider {
    kind: SliderKind,
    percent: i32,
    last_sent: Instant,
}

fn title(text: &str) -> Row {
    Row::Title(text.to_owned())
}

fn note(text: impl Into<String>) -> Row {
    Row::Note(text.into())
}

fn button(label: &str, action: Action) -> Row {
    Row::Button(label.to_owned(), action)
}

fn switch(label: &str, is_on: bool, action: Action) -> Row {
    Row::Switch {
        label: label.to_owned(),
        is_on,
        action,
    }
}

fn choice(icon: &'static str, label: impl Into<String>, is_marked: bool, action: Action) -> Row {
    Row::Item {
        icon,
        label: label.into(),
        detail: String::new(),
        is_marked,
        action,
        extra: None,
    }
}

fn level_row(kind: SliderKind, icon: &'static str, level: Audio) -> Row {
    Row::Slider {
        kind,
        icon,
        percent: level.percent,
        is_off: level.is_muted,
    }
}

fn speaker_row(level: Audio) -> Row {
    level_row(SliderKind::Speakers, level.speaker_icon(), level)
}

fn device_rows(devices: &[SoundDevice], side: SoundSide, icon: &'static str) -> Vec<Row> {
    let row = |device: &SoundDevice| {
        let action = Action::SetSoundDevice(side, device.name.clone());
        choice(icon, device.label.as_str(), device.is_default, action)
    };
    devices.iter().map(row).collect()
}

/// Shortens copied text to one line.
fn preview(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_PREVIEW_CHARACTERS {
        return line;
    }
    let start: String = line.chars().take(MAX_PREVIEW_CHARACTERS).collect();
    format!("{start}\u{2026}")
}

fn bluetooth_rows(bluetooth: &Bluetooth) -> Vec<Row> {
    let mut rows = vec![title("Bluetooth")];
    if !bluetooth.has_adapter {
        rows.push(note("No Bluetooth adapter was found."));
        return rows;
    }
    rows.push(switch("Bluetooth", bluetooth.is_on, Action::SetBluetooth(!bluetooth.is_on)));
    if !bluetooth.is_on {
        return rows;
    }
    for device in &bluetooth.devices {
        let state = match (device.is_connected, device.is_paired) {
            (true, _) => "Connected",
            (false, true) => "Paired",
            (false, false) => "Ready to pair",
        };
        let detail = match device.battery_percent {
            Some(percent) => format!("{state}, battery {percent}%"),
            None => state.to_owned(),
        };
        let path = device.path.clone();
        let action = if device.is_connected {
            Action::DisconnectBluetooth(path.clone())
        } else {
            Action::ConnectBluetooth(path.clone())
        };
        rows.push(Row::Item {
            icon: "bluetooth",
            label: device.name.clone(),
            detail,
            is_marked: device.is_connected,
            action,
            extra: device.is_paired.then_some(("Remove", Action::ForgetBluetooth(path))),
        });
    }
    let label = if bluetooth.is_searching {
        "Stop searching"
    } else {
        "Search for devices"
    };
    rows.push(button(label, Action::SearchBluetooth(!bluetooth.is_searching)));
    if bluetooth.is_searching {
        rows.push(note("Searching. Set your device to pairing mode."));
    }
    rows
}

impl Rwm {
    /// Opens a page, or closes the panel when that page is already open.
    pub fn toggle_page(&mut self, page: Page) {
        if self.shell.flyout.as_ref().is_some_and(|flyout| flyout.page() == page) {
            self.close_popups();
        } else {
            self.open_page(page);
        }
    }

    pub fn open_page(&mut self, page: Page) {
        // Looks with tabs have no page for the quick settings.
        let page = if page == Page::Quick && has_tabs(self.theme().look) {
            Page::Sound
        } else {
            page
        };
        self.hide_hover();
        self.shell.close_menu();
        self.shell.start = None;
        if page != Page::Bluetooth {
            self.stop_bluetooth_search();
        }
        if self.shell.flyout.is_none() {
            self.shell.calendar = CalendarView::on(Day::today());
        }
        match &mut self.shell.flyout {
            Some(flyout) => flyout.open_page(page),
            None => self.shell.flyout = Some(Flyout::new(page)),
        }
        if page == Page::Calendar {
            self.start_clock();
        }
        self.shell.needs_update = true;
    }

    fn stop_bluetooth_search(&mut self) {
        if self.shell.flyout.is_some() && self.services.bluetooth.is_searching {
            self.perform(Action::SearchBluetooth(false));
        }
    }

    /// Closes the Start menu, the tray panel and any menu.
    pub fn close_popups(&mut self) {
        self.stop_bluetooth_search();
        self.shell.close_menu();
        let had_start = self.shell.start.take().is_some();
        let had_flyout = self.shell.flyout.take().is_some();
        self.shell.close_gallery(GalleryKind::Overview);
        self.input.slider = None;
        self.shell.needs_update |= had_start || had_flyout;
    }

    pub fn update_flyout(&mut self, painter: &Painter) -> bool {
        let Some(page) = self.shell.flyout.as_ref().map(Flyout::page) else {
            return false;
        };
        let Some(output) = self.active_output() else {
            return false;
        };
        let mut rows = self.page_rows(page);
        let is_detail = !matches!(page, Page::Quick | Page::Calendar | Page::Notifications | Page::Clipboard);
        if !has_tabs(self.theme().look)
            && is_detail
            && let Some(first @ Row::Title(_)) = rows.first_mut()
            && let Row::Title(title) = first.clone()
        {
            *first = Row::Header(title);
        }
        let area = self.work_area(&output);
        let scale = output.current_scale().fractional_scale();
        self.shell
            .flyout
            .as_mut()
            .is_some_and(|flyout| flyout.repaint(painter, rows, area, scale))
    }

    fn page_rows(&self, page: Page) -> Vec<Row> {
        match page {
            Page::Quick => self.quick_rows(),
            Page::Calendar => vec![Row::Clock {
                time: clock::time_label(self.config.clock_24_hours, clock::Seconds::Shown),
                date: clock::date_label(),
            }]
            .into_iter()
            .chain(self.calendar_rows())
            .collect(),
            Page::Network => self.network_rows(),
            Page::Bluetooth => bluetooth_rows(&self.services.bluetooth),
            Page::Sound => self.sound_rows(),
            Page::Display => self.display_rows(),
            Page::Power => self.power_rows(),
            Page::Clipboard => self.clipboard_rows(),
            Page::Notifications => self.notification_rows(),
        }
    }

    /// Returns the tiles with the settings people change most.
    fn tiles(&self) -> Vec<Tile> {
        let mut tiles = Vec::new();
        let network = &self.services.network;
        let connection = network.connection.clone();
        if let Some(is_on) = network.wifi_is_on {
            tiles.push(Tile {
                icon: "wifi",
                label: connection.filter(|_| is_on).unwrap_or_else(|| "Wi-Fi".to_owned()),
                is_on,
                action: Action::SetWifi(!is_on),
                page: Some(Page::Network),
            });
        } else {
            tiles.push(Tile {
                icon: network.icon(),
                label: connection.unwrap_or_else(|| "Network".to_owned()),
                is_on: network.is_connected,
                action: Action::OpenPage(Page::Network),
                page: Some(Page::Network),
            });
        }
        let bluetooth = &self.services.bluetooth;
        if bluetooth.has_adapter {
            let connected = bluetooth.devices.iter().find(|device| device.is_connected);
            tiles.push(Tile {
                icon: "bluetooth",
                label: connected.map_or_else(|| "Bluetooth".to_owned(), |device| device.name.clone()),
                is_on: bluetooth.is_on,
                action: Action::SetBluetooth(!bluetooth.is_on),
                page: Some(Page::Bluetooth),
            });
        }
        if let Some(mode) = &self.services.power_mode {
            let current = mode.choices.iter().position(|name| *name == mode.active).unwrap_or(0);
            let next = mode.choices.get((current + 1) % mode.choices.len().max(1));
            tiles.push(Tile {
                icon: "power-mode",
                label: PowerMode::label(&mode.active).to_owned(),
                is_on: mode.active != "balanced",
                action: next.map_or(Action::Nothing, |next| Action::SetPowerMode(next.clone())),
                page: Some(Page::Power),
            });
        }
        let mut switch_tile = |icon, label: &str, is_on, action| {
            tiles.push(Tile {
                icon,
                label: label.to_owned(),
                is_on,
                action,
                page: None,
            });
        };
        let (is_awake, is_quiet) = (self.idle.is_kept_awake, self.shell.is_quiet);
        switch_tile("awake", "Block sleep", is_awake, Action::KeepAwake(!is_awake));
        switch_tile("bell-off", "Do not disturb", is_quiet, Action::SetQuiet(!is_quiet));
        let is_warm = self.config.night_light.is_on;
        tiles.push(Tile {
            icon: "night-light",
            label: "Night light".to_owned(),
            is_on: is_warm,
            action: Action::SetNightLight(!is_warm),
            page: Some(Page::Display),
        });
        tiles
    }

    fn footer(&self) -> Row {
        let battery = self.services.battery;
        Row::Footer {
            icon: "battery-charging",
            label: battery.map(|battery| battery.description()).unwrap_or_default(),
            action: Action::ShowSettings,
        }
    }

    fn quick_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Tiles(self.tiles())];
        rows.extend(self.brightness_row());
        match self.services.sound.speakers {
            Some(level) => rows.push(speaker_row(level)),
            None => rows.push(note("No speakers or headphones were found.")),
        }
        rows.push(button("Sound output and microphone", Action::OpenPage(Page::Sound)));
        rows.push(self.footer());
        rows
    }

    fn network_rows(&self) -> Vec<Row> {
        let network = &self.services.network;
        let mut rows = vec![title("Network")];
        if !network.has_manager {
            rows.push(note("NetworkManager is not running."));
            return rows;
        }
        rows.push(note(network.description()));
        if let Some(is_on) = network.wifi_is_on {
            rows.push(switch("Wi-Fi", is_on, Action::SetWifi(!is_on)));
        }
        rows.extend(network.wifi.iter().map(|wifi| {
            let safety = if wifi.is_secured { "Secured" } else { "Open" };
            let detail = if wifi.is_active {
                format!("Connected, signal {}%", wifi.strength_percent)
            } else {
                format!("{safety}, signal {}%", wifi.strength_percent)
            };
            Row::Item {
                icon: wifi.icon(),
                label: wifi.name.clone(),
                detail,
                is_marked: wifi.is_active,
                action: Action::ConnectWifi {
                    name: wifi.name.clone(),
                    is_secured: wifi.is_secured,
                    is_known: wifi.is_known,
                },
                extra: None,
            }
        }));
        rows.push(button("Network settings", Action::OpenNetworkEditor));
        rows
    }

    fn sound_rows(&self) -> Vec<Row> {
        let sound = &self.services.sound;
        let mut rows = vec![title("Volume")];
        match sound.speakers {
            Some(level) => rows.push(speaker_row(level)),
            None => rows.push(note("No speakers or headphones were found.")),
        }
        rows.extend(device_rows(&sound.outputs, SoundSide::Speakers, "volume"));
        if let Some(level) = sound.microphone {
            let icon = if level.is_muted { "microphone-muted" } else { "microphone" };
            rows.push(title("Microphone"));
            rows.push(level_row(SliderKind::Microphone, icon, level));
            rows.extend(device_rows(&sound.inputs, SoundSide::Microphone, "microphone"));
        }
        rows
    }

    fn brightness_row(&self) -> Option<Row> {
        self.services.brightness_percent.map(|percent| Row::Slider {
            kind: SliderKind::Brightness,
            icon: "brightness",
            percent,
            is_off: false,
        })
    }

    fn display_rows(&self) -> Vec<Row> {
        let mut rows = vec![title("Display")];
        rows.extend(self.brightness_row());
        rows.extend(self.night_light_rows());
        for output in self.space.outputs() {
            let current = (output.current_scale().fractional_scale() * 100.0).round() as i32;
            rows.push(note(format!("Size of everything on {}", output.name())));
            rows.extend(SCALE_PERCENTS.map(|percent| {
                let action = Action::SetScale {
                    screen: output.name(),
                    percent,
                };
                choice("monitor", format!("{percent}%"), percent == current, action)
            }));
        }
        rows.push(button("Display settings", Action::ShowSettings));
        rows
    }

    fn power_rows(&self) -> Vec<Row> {
        let mut rows = vec![title("Power")];
        if let Some(battery) = self.services.battery {
            rows.push(note(format!("Battery {}", battery.description())));
        }
        rows.extend(self.brightness_row());
        match &self.services.power_mode {
            Some(mode) => {
                rows.push(note("Power mode"));
                rows.extend(mode.choices.iter().map(|name| {
                    let action = Action::SetPowerMode(name.clone());
                    choice("power", PowerMode::label(name), *name == mode.active, action)
                }));
            }
            None => rows.push(note("This computer has no power modes.")),
        }
        let is_awake = self.idle.is_kept_awake;
        rows.push(switch("Block sleep and screen locking", is_awake, Action::KeepAwake(!is_awake)));
        rows.push(button("Sleep now", Action::Power(crate::action::PowerCommand::Sleep)));
        rows
    }

    fn clipboard_rows(&self) -> Vec<Row> {
        let mut rows = vec![title("Clipboard")];
        let history = &self.shell.clipboard_history;
        if history.is_empty() {
            rows.push(note("Text you copy appears here."));
            return rows;
        }
        rows.push(button("Clear all", Action::ClearClipboard));
        let entries = history.iter().enumerate();
        rows.extend(entries.map(|(index, text)| choice("copy", preview(text), index == 0, Action::CopyText(text.clone()))));
        rows
    }

    /// Returns the calendar and the events of the selected day.
    fn calendar_rows(&self) -> Vec<Row> {
        let CalendarView { year, month, selected } = self.shell.calendar;
        let agenda = &self.shell.agenda;
        let page = CalendarPage {
            month: Month::new(year, month),
            today: Day::today(),
            selected,
            marked: agenda.days_with_events(year, month),
        };
        let mut rows = vec![Row::Calendar(page), Row::Title(selected.label())];
        rows.extend(agenda.on(selected).map(|event| Row::Item {
            icon: "pencil",
            label: event.title.clone(),
            detail: event.minute.map_or_else(
                || "All day".to_owned(),
                |minute| clock::minute_label(minute, self.config.clock_24_hours),
            ),
            is_marked: false,
            action: Action::EditEvent(event.id),
            extra: None,
        }));
        rows.push(button("Add event", Action::AddEvent(selected)));
        rows
    }

    fn night_light_rows(&self) -> Vec<Row> {
        let settings = &self.config.night_light;
        let schedule = format!("Turn on from {} to {}", settings.starts_at, settings.ends_at);
        vec![
            switch("Night light", settings.is_on, Action::SetNightLight(!settings.is_on)),
            Row::Slider {
                kind: SliderKind::NightLight,
                icon: "night-light",
                percent: settings.strength_percent,
                is_off: !settings.is_on,
            },
            switch(
                &schedule,
                settings.follows_schedule,
                Action::SetNightSchedule(!settings.follows_schedule),
            ),
        ]
    }

    fn notification_rows(&self) -> Vec<Row> {
        let look = self.theme().look;
        // The clock of the Windows 10 look opens its own panel with the calendar.
        let mut rows = if look == Look::Ten {
            vec![title("Quick actions"), Row::Tiles(self.tiles())]
        } else {
            self.calendar_rows()
        };
        let is_quiet = self.shell.is_quiet;
        if look != Look::Ten {
            rows.push(switch("Do not disturb", is_quiet, Action::SetQuiet(!is_quiet)));
        }
        rows.push(title("Notifications"));
        if self.shell.notification_history.is_empty() {
            rows.push(note("No new notifications."));
            return rows;
        }
        rows.push(button("Clear all", Action::ClearNotifications));
        rows.extend(self.shell.notification_history.iter().rev().map(|(time, notification)| Row::Item {
            icon: "bell",
            label: notification.title.clone(),
            detail: format!("{time}  {}", preview(&notification.body)),
            is_marked: false,
            action: Action::Nothing,
            extra: None,
        }));
        rows
    }

    pub fn flyout_pressed(&mut self, part: FlyoutPart, position: Point<f64, Logical>) {
        if part == FlyoutPart::ScrollBar {
            self.flyout_scroll_bar_pressed(position);
            return;
        }
        let FlyoutPart::Slider(kind) = part else {
            return;
        };
        let percent = self.shell.flyout.as_ref().and_then(|flyout| flyout.percent_at(kind, position));
        if let Some(percent) = percent {
            self.set_slider(kind, percent);
            self.input.slider = Some(HeldSlider {
                kind,
                percent,
                last_sent: Instant::now(),
            });
        }
    }

    /// Follows the pointer while it holds a slider. Returns whether it does.
    pub fn slider_moved(&mut self, position: Point<f64, Logical>) -> bool {
        let Some(slider) = &mut self.input.slider else {
            return false;
        };
        let percent = self
            .shell
            .flyout
            .as_ref()
            .and_then(|flyout| flyout.percent_at(slider.kind, position));
        slider.percent = percent.unwrap_or(slider.percent);
        let (kind, percent) = (slider.kind, slider.percent);
        if slider.last_sent.elapsed() >= SLIDER_INTERVAL {
            slider.last_sent = Instant::now();
            self.set_slider(kind, percent);
        } else {
            self.show_slider(kind, percent);
        }
        true
    }

    pub fn slider_released(&mut self) {
        if let Some(slider) = self.input.slider.take() {
            self.set_slider(slider.kind, slider.percent);
        }
    }

    /// Moves a slider on the screen before the new level is confirmed.
    fn show_slider(&mut self, kind: SliderKind, percent: i32) {
        let sound = &mut self.services.sound;
        match kind {
            SliderKind::Speakers => sound.speakers = sound.speakers.map(|level| Audio { percent, ..level }),
            SliderKind::Microphone => sound.microphone = sound.microphone.map(|level| Audio { percent, ..level }),
            SliderKind::Brightness => self.services.brightness_percent = Some(percent),
            SliderKind::NightLight => {}
        }
        self.shell.needs_update = true;
    }

    fn set_slider(&mut self, kind: SliderKind, percent: i32) {
        self.show_slider(kind, percent);
        self.perform(match kind {
            SliderKind::Speakers => Action::SetVolume(percent),
            SliderKind::Microphone => Action::SetMicrophone(percent),
            SliderKind::Brightness => Action::SetBrightness(percent),
            SliderKind::NightLight => Action::SetNightLightStrength(percent),
        });
    }

    fn change_slider(&mut self, kind: SliderKind, percent: i32) {
        self.perform(match kind {
            SliderKind::Speakers => Action::ChangeVolume(percent),
            SliderKind::Microphone => Action::ChangeMicrophone(percent),
            SliderKind::Brightness => Action::ChangeBrightness(percent),
            SliderKind::NightLight => Action::SetNightLightStrength(self.config.night_light.strength_percent + percent),
        });
    }

    pub fn flyout_clicked(&mut self, part: FlyoutPart) {
        match part {
            FlyoutPart::Mute(SliderKind::Speakers) => self.perform(Action::ToggleMute),
            FlyoutPart::Mute(SliderKind::Microphone) => self.perform(Action::ToggleMicrophone),
            _ => {
                let action = self.shell.flyout.as_ref().and_then(|flyout| flyout.action(part));
                if let Some(action) = action {
                    self.perform_from_flyout(action);
                }
            }
        }
        self.shell.needs_update = true;
    }

    /// Runs an action and closes the panel when the action opens something else.
    fn perform_from_flyout(&mut self, action: Action) {
        let opens_something = matches!(
            action,
            Action::ShowSettings
                | Action::AddEvent(_)
                | Action::EditEvent(_)
                | Action::OpenNetworkEditor
                | Action::Power(_)
                | Action::CopyText(_)
                | Action::ConnectWifi {
                    is_secured: true,
                    is_known: false,
                    ..
                }
        );
        if opens_something {
            self.close_popups();
        }
        self.perform(action);
    }

    pub fn flyout_scrolled(&mut self, part: FlyoutPart, rows: i32) {
        match part {
            FlyoutPart::Slider(kind) | FlyoutPart::Mute(kind) if rows != 0 => self.change_slider(kind, -rows.signum() * KEY_STEP_PERCENT),
            _ => {
                if let Some(flyout) = &mut self.shell.flyout {
                    flyout.scroll(rows);
                }
            }
        }
        self.shell.needs_update = true;
    }

    pub fn flyout_key_pressed(&mut self, key: Keysym) {
        let Some(flyout) = &mut self.shell.flyout else {
            return;
        };
        let hovered = flyout.hovered();
        self.shell.needs_update = true;
        match (key, hovered) {
            (Keysym::Escape, _) => self.close_popups(),
            (Keysym::Left, Some(FlyoutPart::Slider(kind))) => self.change_slider(kind, -KEY_STEP_PERCENT),
            (Keysym::Right, Some(FlyoutPart::Slider(kind))) => self.change_slider(kind, KEY_STEP_PERCENT),
            (Keysym::Down | Keysym::Tab | Keysym::Right, _) => flyout.step(true),
            (Keysym::Up | Keysym::ISO_Left_Tab | Keysym::Left, _) => flyout.step(false),
            (Keysym::Return | Keysym::KP_Enter | Keysym::space, Some(part)) => self.flyout_clicked(part),
            _ => {}
        }
    }
}
