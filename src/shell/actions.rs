//! Runs the action behind a menu entry, key or button.

use std::time::Duration;

use tracing::{debug, error, info, warn};

use crate::{
    action::{Action, PowerCommand},
    config::{Config, home_folder},
    services::ServiceEvent,
    state::{Rwm, xkb_config},
    ui::overlays::Notification,
    ui::theme::ThemeKind,
};

/// Notifications of the desktop itself use this number so a new one replaces the last.
const OWN_NOTIFICATION_ID: u32 = u32::MAX;
const OWN_NOTIFICATION_TIME: Duration = Duration::from_secs(4);

impl Rwm {
    pub fn perform(&mut self, action: Action) {
        debug!(?action, "Performing an action");
        match action {
            Action::Nothing => {}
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
            Action::ChangeVolume(percent) => self.services.change_volume(percent),
            Action::SetVolume(percent) => self.services.set_volume(percent),
            Action::ToggleMute => self.services.toggle_mute(),
            Action::ToggleMicrophone => self.services.toggle_microphone(),
            Action::ChangeBrightness(percent) => self.services.change_brightness(percent),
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
                self.shell.desktop.reload();
                self.shell.apps.refresh();
                self.shell.needs_update = true;
            }
            Action::SwitchTerminal(number) => self.backend.switch_terminal(number),
            Action::NextKeyboardLayout => {
                let keyboard = self.keyboard.clone();
                keyboard.with_xkb_state(self, |mut context| context.cycle_next_layout());
            }
        }
    }

    fn run_power_command(&mut self, command: PowerCommand) {
        info!(?command, "Power command");
        if self.backend.is_nested() && command != PowerCommand::LogOut {
            self.show_message("information", "95rwm", "This is only available when 95rwm runs on its own screen.");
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

    /// Saves new settings and applies the ones that changed.
    pub fn apply_config(&mut self, config: Config) {
        if config == self.config {
            return;
        }
        let old = std::mem::replace(&mut self.config, config);
        if let Err(error) = self.config.save() {
            error!(%error, "Could not save the settings");
            self.show_message("error", "Settings", &format!("The settings could not be saved.\n{error}"));
        }
        if old.theme != self.config.theme {
            self.set_theme(self.config.theme_kind());
        }
        if old.keyboard != self.config.keyboard {
            self.apply_keyboard_settings();
        }
        if old.pointer != self.config.pointer {
            self.backend.apply_pointer_settings(&self.config.pointer);
        }
        let changed_screens: Vec<String> = self
            .config
            .displays
            .iter()
            .filter(|(name, display)| old.displays.get(*name) != Some(display))
            .map(|(name, _)| name.clone())
            .collect();
        for name in changed_screens {
            self.apply_display_settings(&name);
        }
        if old.wallpaper != self.config.wallpaper {
            self.load_wallpapers();
        }
        self.restart_idle_timer();
        self.shell.needs_update = true;
    }

    fn set_theme(&mut self, theme: ThemeKind) {
        self.shell.painter.theme = theme;
        self.apply_theme_to_programs();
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
            self.notify("95rwm", format!("The screenshot could not be taken. {error}"));
        }
    }

    pub fn notify(&mut self, title: &str, body: String) {
        let notification = Notification {
            id: OWN_NOTIFICATION_ID,
            app: "95rwm".to_owned(),
            icon: String::new(),
            title: title.to_owned(),
            body,
            actions: Vec::new(),
        };
        self.show_notification(notification, Some(OWN_NOTIFICATION_TIME));
    }

    pub fn handle_service_event(&mut self, event: ServiceEvent) {
        match event {
            ServiceEvent::Audio { audio, show_level } => {
                self.services.audio = audio;
                if show_level && let Some(audio) = audio {
                    self.show_volume_level(audio);
                }
            }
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
            ServiceEvent::Failed(message) => self.notify("95rwm", message),
            ServiceEvent::SleepStarting => self.start_lock_program(),
            ServiceEvent::SleepEnded => {
                self.clock_ticked();
                self.note_activity();
            }
        }
        self.shell.needs_update = true;
    }
}
