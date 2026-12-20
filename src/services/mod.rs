//! Sound, network, battery, tray and other parts of the system around the desktop.

pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod network;
mod notifications;
mod power;
pub mod power_mode;
mod tray;
pub mod wallpaper;

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

pub use audio::{Audio, Sound, SoundDevice, SoundSide};
use smithay::{
    reexports::calloop::channel::{Channel, Sender, channel},
    utils::{Logical, Point},
};
use tracing::{debug, warn};
pub use tray::{TrayClick, TrayItem, TrayMenuItem};
use zbus::blocking::Connection;

use self::{
    battery::Battery, bluetooth::Bluetooth, network::Network, notifications::NotificationBus, power::PowerBus, power_mode::PowerMode,
    tray::TrayCommand,
};
use crate::{
    system_info::{self, SystemSample},
    ui::overlays::Notification,
};

/// Time a program has to report or change a setting.
const QUICK_ANSWER: Duration = Duration::from_secs(5);
/// Time for work that waits for hardware or for the user.
const SLOW_ANSWER: Duration = Duration::from_secs(90);
/// Exit code of a program that was stopped because it took too long.
const TIMED_OUT: i32 = 124;

/// Something a service wants the desktop to know.
pub enum ServiceEvent {
    Sound(Sound),
    /// A level the user just changed.
    SoundLevel {
        side: SoundSide,
        level: Option<Audio>,
    },
    Brightness(i32),
    Bluetooth(Bluetooth),
    PowerMode(Option<PowerMode>),
    Network(Network),
    Tray(Vec<TrayItem>),
    TrayMenu {
        service: String,
        menu: String,
        items: Vec<TrayMenuItem>,
    },
    Notify {
        notification: Notification,
        timeout: Option<Duration>,
    },
    CloseNotification(u32),
    Wallpaper {
        output: String,
        path: PathBuf,
        size_px: (i32, i32),
        pixels: Vec<u8>,
    },
    ScreenshotSaved(PathBuf),
    /// Text for the user about something that did not work.
    Failed(String),
    /// A new reading for the system monitor.
    System(Box<SystemSample>),
    SleepStarting,
    SleepEnded,
}

/// Why a notification went away, with the numbers of the notification protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    Requested = 3,
}

/// Work for the thread that runs system commands.
type Task = Box<dyn FnOnce(&Sender<ServiceEvent>) + Send>;

pub struct Services {
    pub sound: Sound,
    pub bluetooth: Bluetooth,
    pub power_mode: Option<PowerMode>,
    /// Brightness of the built-in screen. None when it cannot be changed.
    pub brightness_percent: Option<i32>,
    system: Option<Connection>,
    pub network: Network,
    pub battery: Option<Battery>,
    pub tray: Vec<TrayItem>,
    /// The newest reading for the system monitor while it is on.
    pub system_sample: Option<Box<SystemSample>>,
    /// Stops the system monitor readings when dropped.
    monitor_stop: Option<mpsc::Sender<()>>,
    events: Sender<ServiceEvent>,
    tasks: mpsc::Sender<Task>,
    tray_commands: Option<mpsc::Sender<TrayCommand>>,
    notifications: Option<NotificationBus>,
    power: Option<PowerBus>,
}

impl Services {
    /// Starts the threads behind the services. They sleep until something happens.
    pub fn start() -> (Self, Channel<ServiceEvent>) {
        let (events, receiver) = channel();
        let tasks = start_worker("tasks", &events);
        let session = Connection::session()
            .inspect_err(|error| warn!(%error, "There is no session bus"))
            .ok();
        let system = Connection::system()
            .inspect_err(|error| warn!(%error, "There is no system bus"))
            .ok();
        let services = Self {
            sound: Sound::default(),
            bluetooth: Bluetooth::default(),
            power_mode: None,
            brightness_percent: power::brightness_percent(),
            system: system.clone(),
            network: Network::default(),
            battery: battery::read(),
            tray: Vec::new(),
            system_sample: None,
            monitor_stop: None,
            tasks,
            tray_commands: session.clone().and_then(|session| tray::start(session, events.clone())),
            notifications: session.and_then(|session| NotificationBus::start(session, events.clone())),
            power: system.clone().map(|system| PowerBus::start(system, events.clone())),
            events,
        };
        audio::watch(services.tasks.clone());
        // Looking for networks can take seconds, so it has its own thread.
        network::watch(system.clone(), start_worker("network-tasks", &services.events));
        let bus_tasks = start_worker("bus-tasks", &services.events);
        bluetooth::watch(system.clone(), bus_tasks.clone());
        power_mode::watch(system, bus_tasks);
        (services, receiver)
    }

    fn run(&self, task: impl FnOnce(&Sender<ServiceEvent>) + Send + 'static) {
        if self.tasks.send(Box::new(task)).is_err() {
            warn!("The service thread has stopped");
        }
    }

    /// Starts or stops the readings of the system monitor.
    pub fn set_system_monitor(&mut self, is_on: bool) {
        if is_on == self.monitor_stop.is_some() {
            return;
        }
        if is_on {
            let (stop, stopped) = mpsc::channel();
            self.monitor_stop = Some(stop);
            self.run_alone("system-monitor", move |events| system_info::run(&stopped, events));
        } else {
            self.monitor_stop = None;
            self.system_sample = None;
        }
    }

    /// Keeps a reading unless the monitor was turned off after it was taken.
    pub fn take_system_sample(&mut self, sample: Box<SystemSample>) {
        if self.monitor_stop.is_some() {
            self.system_sample = Some(sample);
        }
    }

    /// Runs slow work on its own thread, so quick tasks do not wait for it.
    pub fn run_alone(&self, name: &str, work: impl FnOnce(&Sender<ServiceEvent>) + Send + 'static) {
        let events = self.events.clone();
        spawn(name, move || work(&events));
    }

    pub fn change_volume(&self, side: SoundSide, percent: i32) {
        self.run(move |events| audio::change_volume(events, side, percent));
    }

    pub fn set_volume(&self, side: SoundSide, percent: i32) {
        self.run(move |events| audio::set_volume(events, side, percent));
    }

    pub fn toggle_mute(&self, side: SoundSide) {
        self.run(move |events| audio::toggle_mute(events, side));
    }

    pub fn set_sound_device(&self, side: SoundSide, name: String) {
        self.run(move |events| audio::set_device(events, side, &name));
    }

    /// Runs slow Bluetooth work, such as waiting for a device to answer.
    pub fn run_bluetooth(&self, work: impl FnOnce(&Connection, &Sender<ServiceEvent>) + Send + 'static) {
        if let Some(system) = self.system.clone() {
            self.run_alone("bluetooth-work", move |events| work(&system, events));
        }
    }

    pub fn set_power_mode(&self, mode: String) {
        if let Some(system) = self.system.clone() {
            self.run(move |events| power_mode::set(&system, events, &mode));
        }
    }

    pub fn set_brightness(&self, percent: i32) {
        if let Some(power) = self.power.clone() {
            self.run(move |events| power.set_brightness(events, percent));
        }
    }

    /// Asks the system not to sleep by itself, or allows it again.
    pub fn keep_awake(&self, is_on: bool) {
        if let Some(power) = self.power.clone() {
            self.run(move |events| power.keep_awake(events, is_on));
        }
    }

    pub fn connect_wifi(&self, name: String, password: Option<String>) {
        self.run_alone("wifi", move |events| network::connect(events, &name, password.as_deref()));
    }

    pub fn set_wifi(&self, is_on: bool) {
        self.run_alone("wifi", move |events| network::set_wifi(events, is_on));
    }

    pub fn change_brightness(&self, percent: i32) {
        if let Some(power) = &self.power {
            let power = power.clone();
            self.run(move |events| power.change_brightness(events, percent));
        }
    }

    pub fn control_media(&self, command: &'static str) {
        if let Some(bus) = &self.notifications {
            let connection = bus.connection().clone();
            self.run(move |_| power::control_media(&connection, command));
        }
    }

    pub fn power(&self, verb: &'static str) {
        self.run_alone("power", move |events| power::run(events, verb));
    }

    /// Lets the computer sleep now that the screen is locked.
    pub fn allow_sleep(&self) {
        if let Some(power) = &self.power {
            power.allow_sleep();
        }
    }

    pub fn load_wallpaper(&self, output: String, path: PathBuf, size_px: (i32, i32)) {
        self.run_alone("wallpaper", move |events| wallpaper::load(events, output, path, size_px));
    }

    pub fn notification_closed(&self, id: u32, reason: CloseReason) {
        if let Some(bus) = self.notifications.clone() {
            self.run(move |_| bus.send_closed(id, reason));
        }
    }

    pub fn notification_action(&self, id: u32, action: String) {
        if let Some(bus) = self.notifications.clone() {
            self.run(move |_| bus.send_action(id, &action));
        }
    }

    pub fn click_tray(&self, index: usize, click: TrayClick, position: Point<i32, Logical>) {
        if let Some(item) = self.tray.get(index) {
            self.send_to_tray(TrayCommand::Click {
                service: item.service.clone(),
                click,
                x: position.x,
                y: position.y,
            });
        }
    }

    pub fn click_tray_menu(&self, service: String, menu: String, id: i32) {
        self.send_to_tray(TrayCommand::ChooseMenuItem { service, menu, id });
    }

    fn send_to_tray(&self, command: TrayCommand) {
        if let Some(commands) = &self.tray_commands
            && commands.send(command).is_err()
        {
            warn!("The tray thread has stopped");
        }
    }
}

/// Starts a thread that runs tasks one after another.
fn start_worker(name: &str, events: &Sender<ServiceEvent>) -> mpsc::Sender<Task> {
    let (tasks, waiting_tasks) = mpsc::channel::<Task>();
    let events = events.clone();
    spawn(name, move || {
        for task in waiting_tasks {
            task(&events);
        }
    });
    tasks
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    const STACK_BYTES: usize = 1024 * 1024;
    let builder = thread::Builder::new().name(name.to_owned()).stack_size(STACK_BYTES);
    if let Err(error) = builder.spawn(work) {
        warn!(%error, name, "Could not start a service thread");
    }
}

pub fn send(events: &Sender<ServiceEvent>, event: ServiceEvent) {
    if events.send(event).is_err() {
        debug!("The desktop has stopped");
    }
}

/// Prepares a program that is stopped when it takes too long, so a hanging one cannot block the desktop.
fn limited_command(program: &str, limit: Duration) -> Command {
    /// Time a program has to clean up before it is killed.
    const KILL_DELAY_SECONDS: &str = "1";
    let mut command = Command::new("timeout");
    command
        .args(["-k", KILL_DELAY_SECONDS, &limit.as_secs().to_string(), program])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null());
    command
}

/// Runs a program that answers quickly and returns what it printed, or its error message.
fn output_of(program: &str, arguments: &[&str]) -> Result<String, String> {
    output_within(QUICK_ANSWER, program, arguments)
}

fn output_within(limit: Duration, program: &str, arguments: &[&str]) -> Result<String, String> {
    let output = limited_command(program, limit)
        .args(arguments)
        .output()
        .map_err(|error| format!("{program} could not be started. {error}"))?;
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(TIMED_OUT) => Err(format!("{program} did not answer")),
        _ => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hanging_programs_are_stopped() {
        let result = output_within(Duration::from_secs(1), "sleep", &["30"]);
        assert_eq!(result, Err("sleep did not answer".to_owned()));
    }

    #[test]
    fn programs_return_their_output() {
        assert_eq!(output_of("echo", &["hello"]), Ok("hello\n".to_owned()));
    }
}
