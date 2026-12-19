//! Power modes such as power saver, balanced and performance.

use std::{collections::HashMap, sync::mpsc};

use smithay::reexports::calloop::channel::Sender;
use tracing::info;
use zbus::{
    blocking::{Connection, MessageIterator, Proxy},
    zvariant::OwnedValue,
};

use super::{ServiceEvent, Task, send, spawn};

/// Name, path and interface of the service, newest first.
const SERVICES: [(&str, &str); 2] = [
    ("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles"),
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct PowerMode {
    pub active: String,
    pub choices: Vec<String>,
}

impl PowerMode {
    /// Returns the name of a mode shown to the user.
    pub fn label(name: &str) -> String {
        match name {
            "power-saver" => "Power saver".to_owned(),
            "balanced" => "Balanced".to_owned(),
            "performance" => "Best performance".to_owned(),
            other => other.to_owned(),
        }
    }
}

fn read_from(system: &Connection, (name, path): (&str, &str)) -> Option<PowerMode> {
    let service = Proxy::new(system, name, path, name).ok()?;
    let profiles: Vec<HashMap<String, OwnedValue>> = service.get_property("Profiles").ok()?;
    let name_of = |profile: &HashMap<String, OwnedValue>| profile.get("Profile")?.downcast_ref::<String>().ok();
    Some(PowerMode {
        active: service.get_property("ActiveProfile").ok()?,
        choices: profiles.iter().filter_map(name_of).collect(),
    })
}

fn report(system: &Connection, events: &Sender<ServiceEvent>) {
    let mode = SERVICES.into_iter().find_map(|service| read_from(system, service));
    send(events, ServiceEvent::PowerMode(mode));
}

pub fn set(system: &Connection, events: &Sender<ServiceEvent>, mode: &str) {
    let change = |(name, path): (&'static str, &'static str)| {
        let service = Proxy::new(system, name, path, name).ok()?;
        service.set_property("ActiveProfile", mode).ok()
    };
    if SERVICES.into_iter().find_map(change).is_none() {
        send(events, ServiceEvent::Failed("The power mode could not be changed.".to_owned()));
    }
    report(system, events);
}

/// Reads the mode now and again when it changes.
pub fn watch(system: Option<Connection>, tasks: mpsc::Sender<Task>) {
    let Some(system) = system else {
        return;
    };
    spawn("power-mode", move || {
        let refresh = || {
            let system = system.clone();
            tasks.send(Box::new(move |events| report(&system, events))).is_ok()
        };
        refresh();
        let rule = "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path_namespace='/org/freedesktop/UPower/PowerProfiles'";
        match MessageIterator::for_match_rule(rule, &system, None) {
            Ok(mut changes) => while changes.next().is_some_and(|change| change.is_ok()) && refresh() {},
            Err(error) => info!(%error, "Power mode changes will not be followed"),
        }
    });
}
