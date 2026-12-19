//! Shutting down, sleeping, brightness and media players.

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use smithay::reexports::calloop::channel::Sender;
use tracing::{info, warn};
use zbus::{
    blocking::{Connection, MessageIterator, fdo::DBusProxy},
    zvariant::OwnedFd,
};

use super::{SLOW_ANSWER, ServiceEvent, output_within, send, spawn};

const LOGIN_SERVICE: &str = "org.freedesktop.login1";
const LOGIN_PATH: &str = "/org/freedesktop/login1";
const LOGIN_MANAGER: &str = "org.freedesktop.login1.Manager";
const SLEEP_RULE: &str =
    "type='signal',sender='org.freedesktop.login1',interface='org.freedesktop.login1.Manager',member='PrepareForSleep'";
const BACKLIGHT_FOLDER: &str = "/sys/class/backlight";
const MIN_BRIGHTNESS_PERCENT: i64 = 1;
const PLAYER_PREFIX: &str = "org.mpris.MediaPlayer2.";
const PLAYER_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";

/// Powers off, restarts or suspends with the tool this system has.
pub fn run(events: &Sender<ServiceEvent>, verb: &str) {
    let result = output_within(SLOW_ANSWER, "systemctl", &[verb])
        .or_else(|error| output_within(SLOW_ANSWER, "loginctl", &[verb]).map_err(|_| error));
    if let Err(error) = result {
        warn!(error, verb, "The power command did not work");
        send(events, ServiceEvent::Failed(format!("The computer could not {verb}. {error}")));
    }
}

#[derive(Clone)]
pub struct PowerBus {
    system: Connection,
    /// While this is held, the computer waits for the screen to lock before it sleeps.
    sleep_delay: Arc<Mutex<Option<OwnedFd>>>,
    /// While this is held, the computer does not sleep because nobody uses it.
    idle_block: Arc<Mutex<Option<OwnedFd>>>,
}

impl PowerBus {
    pub fn start(system: Connection, events: Sender<ServiceEvent>) -> Self {
        let bus = Self {
            system,
            sleep_delay: Arc::default(),
            idle_block: Arc::default(),
        };
        bus.delay_sleep();
        let watcher = bus.clone();
        spawn("sleep", move || {
            let signals = match MessageIterator::for_match_rule(SLEEP_RULE, &watcher.system, None) {
                Ok(signals) => signals,
                Err(error) => {
                    warn!(%error, "The screen will not lock before sleep");
                    return;
                }
            };
            for message in signals.map_while(Result::ok) {
                let is_starting = message.body().deserialize::<bool>().unwrap_or(false);
                if !is_starting {
                    watcher.delay_sleep();
                }
                send(
                    &events,
                    if is_starting {
                        ServiceEvent::SleepStarting
                    } else {
                        ServiceEvent::SleepEnded
                    },
                );
            }
        });
        bus
    }

    fn delay_sleep(&self) {
        match self.inhibit(("sleep", "ntrwm", "Locks the screen first", "delay")) {
            Ok(delay) => *self.sleep_delay.lock().unwrap_or_else(PoisonError::into_inner) = Some(delay),
            Err(error) => info!(%error, "Sleep will not wait for the screen to lock"),
        }
    }

    /// Asks the login service to hold something back until the returned file is closed.
    fn inhibit(&self, arguments: (&str, &str, &str, &str)) -> zbus::Result<OwnedFd> {
        self.system
            .call_method(Some(LOGIN_SERVICE), LOGIN_PATH, Some(LOGIN_MANAGER), "Inhibit", &arguments)?
            .body()
            .deserialize()
    }

    /// Keeps the computer from sleeping while nobody uses it, or allows that again.
    pub fn keep_awake(&self, events: &Sender<ServiceEvent>, is_on: bool) {
        let block = is_on.then(|| self.inhibit(("idle", "ntrwm", "The user keeps the computer awake", "block")));
        if let Some(Err(error)) = &block {
            warn!(%error, "The computer may still sleep");
            send(
                events,
                ServiceEvent::Failed("The screen stays on, but the system may still put the computer to sleep.".to_owned()),
            );
        }
        *self.idle_block.lock().unwrap_or_else(PoisonError::into_inner) = block.and_then(Result::ok);
    }

    pub fn allow_sleep(&self) {
        self.sleep_delay.lock().unwrap_or_else(PoisonError::into_inner).take();
    }

    pub fn change_brightness(&self, events: &Sender<ServiceEvent>, percent: i32) {
        self.write_brightness(events, |current, max| changed_brightness(current, max, percent));
    }

    pub fn set_brightness(&self, events: &Sender<ServiceEvent>, percent: i32) {
        self.write_brightness(events, |_, max| changed_brightness(0, max, percent));
    }

    fn write_brightness(&self, events: &Sender<ServiceEvent>, wanted: impl FnOnce(i64, i64) -> u32) {
        let Some((name, current, max)) = backlight() else {
            send(events, ServiceEvent::Failed("This screen has no brightness control.".to_owned()));
            return;
        };
        let wanted = wanted(current, max);
        let arguments = ("backlight", name.as_str(), wanted);
        let interface = "org.freedesktop.login1.Session";
        let path = "/org/freedesktop/login1/session/auto";
        if let Err(error) = self
            .system
            .call_method(Some(LOGIN_SERVICE), path, Some(interface), "SetBrightness", &arguments)
        {
            warn!(%error, "Could not change the brightness");
        }
        if let Some(percent) = brightness_percent() {
            send(events, ServiceEvent::Brightness(percent));
        }
    }
}

/// Returns the brightness of the built-in screen. None when it cannot be changed.
pub fn brightness_percent() -> Option<i32> {
    let (_, current, max) = backlight().filter(|(_, _, max)| *max > 0)?;
    i32::try_from((current * 100 + max / 2) / max).ok()
}

/// Returns the name, current and highest brightness of the built-in screen.
fn backlight() -> Option<(String, i64, i64)> {
    let mut folders: Vec<PathBuf> = fs::read_dir(BACKLIGHT_FOLDER).ok()?.flatten().map(|entry| entry.path()).collect();
    folders.sort();
    let folder = folders.first()?;
    let number = |name: &str| fs::read_to_string(folder.join(name)).ok()?.trim().parse::<i64>().ok();
    Some((
        folder.file_name()?.to_string_lossy().into_owned(),
        number("brightness")?,
        number("max_brightness")?,
    ))
}

/// Returns the new brightness. The screen never goes completely dark.
fn changed_brightness(current: i64, max: i64, percent: i32) -> u32 {
    let lowest = (max * MIN_BRIGHTNESS_PERCENT / 100).max(1);
    let wanted = current + max * i64::from(percent) / 100;
    u32::try_from(wanted.clamp(lowest, max.max(lowest))).unwrap_or(u32::MAX)
}

/// Sends a command to the player that is playing, or to the first one.
pub fn control_media(session: &Connection, command: &str) {
    let names = DBusProxy::new(session).and_then(|bus| Ok(bus.list_names()?));
    let players: Vec<String> = match names {
        Ok(names) => names
            .iter()
            .map(|name| name.to_string())
            .filter(|name| name.starts_with(PLAYER_PREFIX))
            .collect(),
        Err(error) => {
            warn!(%error, "Could not look for media players");
            return;
        }
    };
    let is_playing = |player: &&String| {
        let arguments = (PLAYER_INTERFACE, "PlaybackStatus");
        let reply = session.call_method(
            Some(player.as_str()),
            PLAYER_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &arguments,
        );
        let status = reply.and_then(|reply| reply.body().deserialize::<zbus::zvariant::OwnedValue>());
        status.is_ok_and(|status| status.downcast_ref::<String>().is_ok_and(|status| status == "Playing"))
    };
    let Some(player) = players.iter().find(is_playing).or_else(|| players.first()) else {
        return;
    };
    if let Err(error) = session.call_method(Some(player.as_str()), PLAYER_PATH, Some(PLAYER_INTERFACE), command, &()) {
        warn!(%error, player, "The media player did not react");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_stays_between_dim_and_full() {
        assert_eq!(changed_brightness(500, 1000, 10), 600);
        assert_eq!(changed_brightness(990, 1000, 10), 1000);
        assert_eq!(changed_brightness(20, 1000, -10), 10);
        assert_eq!(changed_brightness(1, 7, -10), 1);
    }
}
