//! Network status and Wi-Fi through NetworkManager.

use std::{
    collections::HashSet,
    fs,
    io::Write,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use smithay::reexports::calloop::channel::Sender;
use tracing::{info, warn};
use zbus::blocking::{Connection, MessageIterator};

use super::{SLOW_ANSWER, ServiceEvent, Task, limited_command, output_of, output_within, send, spawn};

const WIFI_TYPE: &str = "802-11-wireless";
const IGNORED_TYPES: [&str; 4] = ["loopback", "bridge", "tun", "veth"];
const CHANGE_RULE: &str = "type='signal',sender='org.freedesktop.NetworkManager',path='/org/freedesktop/NetworkManager',\
                           interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub has_manager: bool,
    pub is_connected: bool,
    /// Name of the active connection.
    pub connection: Option<String>,
    /// None when there is no Wi-Fi device.
    pub wifi_is_on: Option<bool>,
    pub wifi: Vec<Wifi>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wifi {
    pub name: String,
    pub strength_percent: u8,
    pub is_secured: bool,
    pub is_known: bool,
    pub is_active: bool,
}

impl Wifi {
    pub fn icon(&self) -> &'static str {
        match self.strength_percent {
            60.. => "wifi",
            30..60 => "wifi-good",
            _ => "wifi-weak",
        }
    }
}

impl Network {
    pub fn icon(&self) -> &'static str {
        let active_wifi = self.wifi.iter().find(|wifi| wifi.is_active);
        match (self.is_connected, active_wifi) {
            (true, Some(wifi)) => wifi.icon(),
            (true, None) => "network",
            (false, _) => "network-off",
        }
    }

    pub fn description(&self) -> String {
        match &self.connection {
            Some(name) => format!("Connected to {name}"),
            None if self.is_connected => "Connected".to_owned(),
            None => "Not connected".to_owned(),
        }
    }
}

/// Splits a line of nmcli output, where a backslash protects colons inside a value.
fn fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        match character {
            ':' => fields.push(String::new()),
            '\\' => fields.last_mut().expect("there is always one field").extend(characters.next()),
            _ => fields.last_mut().expect("there is always one field").push(character),
        }
    }
    fields
}

fn parse_wifi(text: &str, known: &HashSet<String>) -> Vec<Wifi> {
    let mut networks: Vec<Wifi> = Vec::new();
    for line in text.lines() {
        let [in_use, strength, security, name] = &fields(line)[..] else {
            continue;
        };
        // One network is listed once for each of its access points, strongest first.
        if name.is_empty() || networks.iter().any(|network| network.name == *name) {
            continue;
        }
        networks.push(Wifi {
            name: name.clone(),
            strength_percent: strength.parse().unwrap_or(0),
            is_secured: !security.is_empty() && security != "--",
            is_known: known.contains(name),
            is_active: in_use == "*",
        });
    }
    networks.sort_by_key(|network| (!network.is_active, std::cmp::Reverse(network.strength_percent)));
    networks
}

/// Returns type and name pairs of saved or active connections.
fn connections(arguments: &[&str]) -> Result<Vec<(String, String)>, String> {
    let text = output_of("nmcli", &[&["-t", "-f", "TYPE,NAME", "connection", "show"], arguments].concat())?;
    let pair = |line: &str| match &fields(line)[..] {
        [kind, name] => Some((kind.clone(), name.clone())),
        _ => None,
    };
    Ok(text.lines().filter_map(pair).collect())
}

fn read() -> Network {
    let Ok(active) = connections(&["--active"]) else {
        return Network {
            is_connected: has_link(),
            ..Network::default()
        };
    };
    let connection = active
        .into_iter()
        .find(|(kind, _)| !IGNORED_TYPES.contains(&kind.as_str()))
        .map(|(_, name)| name);
    let has_wifi = output_of("nmcli", &["-t", "-f", "TYPE", "device"]).is_ok_and(|devices| devices.lines().any(|kind| kind == "wifi"));
    let wifi_is_on = has_wifi.then(|| output_of("nmcli", &["radio", "wifi"]).is_ok_and(|state| state.trim() == "enabled"));
    let mut wifi = Vec::new();
    if wifi_is_on == Some(true) {
        let saved = connections(&[]).unwrap_or_default();
        let known = saved
            .into_iter()
            .filter(|(kind, _)| kind == WIFI_TYPE)
            .map(|(_, name)| name)
            .collect();
        let list = output_of(
            "nmcli",
            &[
                "-t",
                "-f",
                "IN-USE,SIGNAL,SECURITY,SSID",
                "device",
                "wifi",
                "list",
                "--rescan",
                "auto",
            ],
        );
        wifi = parse_wifi(&list.unwrap_or_default(), &known);
    }
    Network {
        has_manager: true,
        is_connected: connection.is_some() || has_link(),
        connection,
        wifi_is_on,
        wifi,
    }
}

/// Returns whether a cable or wireless link is up, for systems without NetworkManager.
fn has_link() -> bool {
    let links = fs::read_dir("/sys/class/net").into_iter().flatten().flatten();
    links.filter(|link| link.path().join("device").exists()).any(|link| {
        let state = fs::read_to_string(link.path().join("operstate")).unwrap_or_default();
        state.trim() == "up"
    })
}

pub fn connect(events: &Sender<ServiceEvent>, name: &str, password: Option<&str>) {
    let result = match password {
        Some(password) => connect_with_password(name, password),
        None => output_within(SLOW_ANSWER, "nmcli", &["connection", "up", "id", name])
            .or_else(|_| output_within(SLOW_ANSWER, "nmcli", &["device", "wifi", "connect", name]))
            .map(|_| ()),
    };
    if let Err(error) = result {
        info!(error, "Could not connect to Wi-Fi");
        send(
            events,
            ServiceEvent::Failed(format!("Could not connect to \"{name}\". Check the password and try again.")),
        );
    }
    send(events, ServiceEvent::Network(read()));
}

/// Passes the password through a pipe so other programs cannot see it in the process list.
fn connect_with_password(name: &str, password: &str) -> Result<(), String> {
    let mut command = limited_command("nmcli", SLOW_ANSWER);
    command.args(["--ask", "device", "wifi", "connect", name]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Some(mut input) = child.stdin.take() {
        writeln!(input, "{password}").map_err(|error| error.to_string())?;
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

pub fn set_wifi(events: &Sender<ServiceEvent>, is_on: bool) {
    if let Err(error) = output_of("nmcli", &["radio", "wifi", if is_on { "on" } else { "off" }]) {
        warn!(error, "Could not switch Wi-Fi");
    }
    send(events, ServiceEvent::Network(read()));
}

/// Reads the status now and again whenever NetworkManager reports a change.
pub fn watch(system: Option<Connection>, tasks: mpsc::Sender<Task>) {
    let is_waiting = Arc::new(AtomicBool::new(false));
    let refresh = move || {
        // Changes come in groups, so one waiting task is enough for all of them.
        if is_waiting.swap(true, Ordering::AcqRel) {
            return true;
        }
        let is_waiting = is_waiting.clone();
        let task: Task = Box::new(move |events| {
            is_waiting.store(false, Ordering::Release);
            send(events, ServiceEvent::Network(read()));
        });
        tasks.send(task).is_ok()
    };
    refresh();
    let Some(system) = system else {
        return;
    };
    spawn("network", move || {
        let changes = match MessageIterator::for_match_rule(CHANGE_RULE, &system, None) {
            Ok(changes) => changes,
            Err(error) => {
                info!(%error, "Network changes will not be followed");
                return;
            }
        };
        for _ in changes.map_while(Result::ok) {
            if !refresh() {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_each_network_once_with_the_active_one_first() {
        let text = " :90:WPA2:Cafe\\: upstairs\n*:60:WPA2:Home\n :40:WPA2:Home\n :30::Open\n :20:WPA2:\n";
        let known = HashSet::from(["Home".to_owned()]);
        let networks = parse_wifi(text, &known);
        let names: Vec<_> = networks.iter().map(|network| network.name.as_str()).collect();
        assert_eq!(names, ["Home", "Cafe: upstairs", "Open"]);
        assert!(networks[0].is_known && networks[0].is_active);
        assert!(!networks[2].is_secured);
    }
}
