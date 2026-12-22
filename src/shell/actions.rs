//! Runs the action behind a menu entry, key or button.

use std::{collections::BTreeSet, time::Duration};

use tracing::{debug, error, info, warn};

use crate::{
    action::{Action, PowerCommand},
    agenda::Event,
    clock::CalendarView,
    config::{Config, home_folder},
    services::{ServiceEvent, SoundSide, bluetooth},
    state::{Rwm, xkb_config},
    ui::{desktop::Desktop, level::Level, overlays::Notification, taskbar::TaskbarSide, theme::Theme},
};

/// Notifications of the desktop itself use this number so a new one replaces the last.
const OWN_NOTIFICATION_ID: u32 = u32::MAX;
const OWN_NOTIFICATION_TIME: Duration = Duration::from_secs(4);

impl Rwm {
    pub fn perform(&mut self, action: Action) {
        debug!(?action, "Performing an action");
        match action {
            Action::LaunchApp(id) => self.launch_app(&id),
            Action::RunCommand(command) => self.run_command(&command),
            Action::OpenPath(path) => self.open_path(&path),
            Action::OpenTerminal => self.open_terminal(),
            Action::OpenFiles => self.open_path(&home_folder()),
            Action::OpenWeb => self.open_browser(),
            Action::OpenNetworkEditor => self.open_network_editor(),
            Action::OpenStartMenu => self.toggle_start_menu(),
            Action::ShowRunDialog => self.show_run_dialog(),
            Action::ShowSettings => self.show_settings(),
            Action::ShowShutDownDialog => self.show_shut_down_dialog(),
            Action::ShowAbout => self.show_about(),
            Action::ShowDesktop => self.toggle_show_desktop(),
            Action::ToggleTaskView => self.toggle_task_view(),
            Action::CascadeWindows => self.cascade_windows(),
            Action::TileWindows => self.tile_windows(),
            Action::Window(id, command) => self.run_window_command(id, command),
            Action::FocusedWindow(command) => {
                if let Some(id) = self.windows.focused {
                    self.run_window_command(id, command);
                }
            }
            Action::SnapFocused(direction) => self.snap_focused(direction),
            Action::WindowMenu => self.open_focused_window_menu(),
            Action::ActivateTaskButton(index) => {
                let id = self.windows.taskbar().nth(index).map(|managed| managed.id);
                if let Some(id) = id {
                    self.toggle_task(id);
                }
            }
            Action::Power(command) => self.run_power_command(command),
            Action::SetTheme(theme) => self.apply_config(Config {
                theme: theme.name().to_owned(),
                ..self.config.clone()
            }),
            Action::SetLook(look) => self.apply_config(Config {
                look: look.name().to_owned(),
                ..self.config.clone()
            }),
            Action::SetTaskbarSide(side) => self.apply_config(Config {
                taskbar_side: side.name().to_owned(),
                ..self.config.clone()
            }),
            Action::File(command, path) => self.run_file_command(command, path),
            Action::New(new) => self.create_item(new),
            Action::PasteFiles => self.paste_files(),
            Action::OpenSelectedIcons => self.open_selected_icons(),
            Action::SelectAllIcons => self.change_icons(Desktop::select_all),
            Action::ClearIconSelection => self.change_icons(Desktop::clear_selection),
            Action::StepIcons { step, extends } => self.change_icons(|desktop| desktop.step(step, extends)),
            Action::JumpToIcon(letter) => self.change_icons(|desktop| desktop.jump_to(letter)),
            Action::OpenIconMenu => self.open_icon_menu_from_keyboard(),
            Action::EmptyTrash => self.ask_empty_trash(),
            Action::OpenTerminalIn(folder) => self.open_terminal_in(Some(&folder)),
            Action::OpenWith { app, path } => self.open_with(&app, &path),
            Action::SortDesktop(order) => self.sort_desktop(order),
            Action::SetIconSize(icon_px) => self.set_icon_size(icon_px),
            Action::ToggleDesktopIcons => self.toggle_desktop_icons(),
            Action::ReloadConfig => self.reload_config(),
            Action::ToggleSystemMonitor => self.toggle_system_monitor(),
            Action::SetPinned { place, app, is_pinned } => self.set_pinned(place, app, is_pinned),
            action => self.perform_setting(action),
        }
    }

    /// Runs the actions that change sound, power, connections and other parts of the system.
    fn perform_setting(&mut self, action: Action) {
        match action {
            Action::OpenPage(page) => self.open_page(page),
            Action::ChangeVolume(percent) => self.services.change_volume(SoundSide::Speakers, percent),
            Action::SetVolume(percent) => self.services.set_volume(SoundSide::Speakers, percent),
            Action::ToggleMute => self.services.toggle_mute(SoundSide::Speakers),
            Action::ChangeMicrophone(percent) => self.services.change_volume(SoundSide::Microphone, percent),
            Action::SetMicrophone(percent) => self.services.set_volume(SoundSide::Microphone, percent),
            Action::ToggleMicrophone => self.services.toggle_mute(SoundSide::Microphone),
            Action::SetSoundDevice(side, name) => self.services.set_sound_device(side, name),
            Action::ChangeBrightness(percent) => self.services.change_brightness(percent),
            Action::SetBrightness(percent) => self.services.set_brightness(percent),
            Action::SetBluetooth(is_on) => self
                .services
                .run_bluetooth(move |system, events| bluetooth::set_powered(system, events, is_on)),
            Action::SearchBluetooth(is_on) => self
                .services
                .run_bluetooth(move |system, events| bluetooth::set_searching(system, events, is_on)),
            Action::ConnectBluetooth(path) => self
                .services
                .run_bluetooth(move |system, events| bluetooth::connect(system, events, &path)),
            Action::DisconnectBluetooth(path) => self
                .services
                .run_bluetooth(move |system, events| bluetooth::disconnect(system, events, &path)),
            Action::ForgetBluetooth(path) => self
                .services
                .run_bluetooth(move |system, events| bluetooth::forget(system, events, &path)),
            Action::SetPowerMode(mode) => self.services.set_power_mode(mode),
            Action::KeepAwake(is_on) => self.keep_awake(is_on),
            Action::SetNightLight(is_on) => self.change_night_light(|settings| settings.is_on = is_on),
            Action::SetNightLightStrength(percent) => self.change_night_light(|settings| settings.strength_percent = percent.clamp(0, 100)),
            Action::SetNightSchedule(is_on) => self.change_night_light(|settings| settings.follows_schedule = is_on),
            Action::SelectDay(day) => self.shell.calendar = CalendarView::on(day),
            Action::TurnMonth(months) => self.shell.calendar.turn(months),
            Action::AddEvent(day) => self.ask_event(Event {
                id: 0,
                day,
                minute: None,
                title: String::new(),
            }),
            Action::EditEvent(id) => {
                if let Some(event) = self.shell.agenda.get(id).cloned() {
                    self.ask_event(event);
                }
            }
            Action::SetQuiet(is_quiet) => self.shell.is_quiet = is_quiet,
            Action::ClearNotifications => self.shell.notification_history.clear(),
            Action::CopyText(text) => self.copy_text(text),
            Action::ClearClipboard => self.clear_clipboard(),
            Action::SetScale { screen, percent } => {
                let mut config = self.config.clone();
                config.displays.entry(screen).or_default().scale = Some(f64::from(percent) / 100.0);
                self.apply_config(config);
            }
            Action::Media(command) => self.services.control_media(command),
            Action::Screenshot => self.take_screenshot(),
            Action::ConnectWifi {
                name,
                is_secured: true,
                is_known: false,
            } => self.ask_wifi_password(name),
            Action::ConnectWifi { name, .. } => self.services.connect_wifi(name, None),
            Action::SetWifi(is_on) => self.services.set_wifi(is_on),
            Action::TrayMenuItem { service, menu, id } => self.services.click_tray_menu(service, menu, id),
            Action::ChooseOption { control, option } => self.choose_dialog_option(control, option),
            Action::RefreshDesktop => {
                self.shell.painter.icons.forget();
                self.shell.apps.refresh();
                self.reload_desktop();
            }
            Action::SwitchTerminal(number) => self.backend.switch_terminal(number),
            Action::NextKeyboardLayout => {
                let keyboard = self.keyboard.clone();
                keyboard.with_xkb_state(self, |mut context| context.cycle_next_layout());
            }
            action => debug!(?action, "Nothing to do"),
        }
        self.shell.needs_update = true;
    }

    fn run_power_command(&mut self, command: PowerCommand) {
        info!(?command, "Power command");
        if self.backend.is_nested() && command != PowerCommand::LogOut {
            self.show_message("information", "ntrwm", "This is only available when ntrwm runs on its own screen.");
            return;
        }
        match command {
            PowerCommand::LogOut => self.signal.stop(),
            PowerCommand::Lock => self.start_lock_program(),
            PowerCommand::ShutDown => self.services.power("poweroff"),
            PowerCommand::Restart => self.services.power("reboot"),
            PowerCommand::Sleep => self.services.power("suspend"),
        }
    }

    /// Writes the settings to disk and tells the user when that fails.
    pub fn save_config(&mut self) {
        if let Err(error) = self.config.save() {
            error!(%error, "Could not save the settings");
            self.show_message("error", "Settings", &format!("The settings could not be saved.\n{error}"));
        }
    }

    /// Saves new settings and applies the ones that changed.
    pub fn apply_config(&mut self, config: Config) {
        if config == self.config {
            return;
        }
        let old = std::mem::replace(&mut self.config, config);
        self.save_config();
        self.apply_changes_since(&old);
    }

    /// Applies the settings file again after it was edited. A file with a mistake changes nothing.
    fn reload_config(&mut self) {
        match Config::read() {
            Ok(config) => {
                let old = std::mem::replace(&mut self.config, config);
                self.apply_changes_since(&old);
                self.notify("Settings", "The settings were reloaded.".to_owned());
            }
            Err(error) => self.show_message("error", "Settings", &error),
        }
    }

    fn apply_changes_since(&mut self, old: &Config) {
        let theme = self.config.chosen_theme();
        let side = self.config.chosen_taskbar_side();
        if theme != self.theme() || side != self.shell.painter.taskbar_side {
            self.set_appearance(theme, side);
        }
        if old.desktop != self.config.desktop {
            self.reload_desktop();
            self.services.set_system_monitor(self.config.desktop.show_system_monitor);
        }
        if old.keyboard != self.config.keyboard {
            self.apply_keyboard_settings();
        }
        if old.pointer != self.config.pointer {
            self.backend.apply_pointer_settings(&self.config.pointer);
        }
        let displays = &self.config.displays;
        let changed_screens: BTreeSet<String> = displays
            .keys()
            .chain(old.displays.keys())
            .filter(|name| displays.get(*name) != old.displays.get(*name))
            .cloned()
            .collect();
        for name in changed_screens {
            self.apply_display_settings(&name);
        }
        if old.night_light != self.config.night_light {
            self.apply_night_light();
            self.follow_night_schedule();
        }
        if old.wallpaper != self.config.wallpaper {
            self.load_wallpapers();
        }
        self.restart_idle_timer();
        self.shell.needs_update = true;
    }

    /// Changes the look or the side of the taskbar, and fits every window to it.
    fn set_appearance(&mut self, theme: Theme, side: TaskbarSide) {
        self.close_popups();
        let had_other_colors = self.theme().kind != theme.kind;
        self.shell.painter.theme = theme;
        self.shell.painter.taskbar_side = side;
        self.shell.painter.icons.set_theme(theme.kind);
        self.shell.painter.fonts.set_modern(theme.look != crate::ui::theme::Look::Classic);
        if had_other_colors {
            self.apply_theme_to_programs();
        }
        self.outputs_changed();
        self.queue_redraw_all();
    }

    pub fn apply_keyboard_settings(&mut self) {
        let keyboard = self.keyboard.clone();
        let config = self.config.clone();
        if let Err(error) = keyboard.set_xkb_config(self, xkb_config(&config)) {
            warn!(%error, "The keyboard layout could not be changed");
            self.show_message("error", "Keyboard", "This keyboard layout is not installed.");
        }
        keyboard.change_repeat_info(config.keyboard.repeats_per_second, config.keyboard.repeat_delay_ms);
    }

    fn take_screenshot(&mut self) {
        if let Err(error) = self.save_screenshot() {
            error!(%error, "Could not take a screenshot");
            self.notify("ntrwm", format!("The screenshot could not be taken. {error}"));
        }
    }

    pub fn notify(&mut self, title: &str, body: String) {
        let notification = Notification {
            id: OWN_NOTIFICATION_ID,
            app: "ntrwm".to_owned(),
            icon: String::new(),
            title: title.to_owned(),
            body,
            actions: Vec::new(),
        };
        self.show_notification(notification, Some(OWN_NOTIFICATION_TIME));
    }

    pub fn handle_service_event(&mut self, event: ServiceEvent) {
        match event {
            ServiceEvent::Sound(sound) => self.services.sound = sound,
            ServiceEvent::SoundLevel { side, level } => {
                let sound = &mut self.services.sound;
                match side {
                    SoundSide::Speakers => sound.speakers = level,
                    SoundSide::Microphone => sound.microphone = level,
                }
                if let Some(level) = level {
                    self.show_sound_level(side, level);
                }
            }
            ServiceEvent::Brightness(percent) => {
                self.services.brightness_percent = Some(percent);
                self.show_level(Level {
                    icon: "brightness",
                    percent,
                    is_off: false,
                });
            }
            ServiceEvent::Bluetooth(bluetooth) => self.services.bluetooth = bluetooth,
            ServiceEvent::PowerMode(mode) => self.services.power_mode = mode,
            ServiceEvent::Network(network) => self.services.network = network,
            ServiceEvent::Tray(items) => self.services.tray = items,
            ServiceEvent::TrayMenu { service, menu, items } => self.open_tray_menu(&service, &menu, items),
            ServiceEvent::Notify { notification, timeout } => self.show_notification(notification, timeout),
            ServiceEvent::CloseNotification(id) => self.remove_notification(id),
            ServiceEvent::Wallpaper {
                output,
                path,
                size_px,
                pixels,
            } => self.wallpaper_loaded(output, path, size_px, &pixels),
            ServiceEvent::ScreenshotSaved(path) => self.notify("Screenshot saved", path.to_string_lossy().into_owned()),
            ServiceEvent::Failed(message) => self.notify("ntrwm", message),
            ServiceEvent::System(sample) => self.services.take_system_sample(sample),
            ServiceEvent::SleepStarting => self.start_lock_program(),
            ServiceEvent::SleepEnded => {
                self.clock_ticked();
                self.note_activity();
            }
        }
        self.shell.needs_update = true;
    }
}
