//! Bluetooth devices through BlueZ.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError, mpsc},
};

use smithay::reexports::calloop::channel::Sender;
use tracing::{info, warn};
use zbus::{
    blocking::{Connection, MessageIterator, Proxy},
    fdo, interface,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use super::{ServiceEvent, Task, output_of, send, spawn};

const SERVICE: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const AGENT_PATH: &str = "/ntrwm/bluetooth";
const CHANGE_RULE: &str = "type='signal',sender='org.bluez'";

type Properties = HashMap<String, OwnedValue>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

/// The device the user is pairing now. Requests of any other device are refused.
static PAIRING: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bluetooth {
    pub has_adapter: bool,
    pub is_on: bool,
    pub is_searching: bool,
    pub devices: Vec<BluetoothDevice>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BluetoothDevice {
    pub path: String,
    pub name: String,
    pub is_paired: bool,
    pub is_connected: bool,
    pub battery_percent: Option<u8>,
}

fn flag(properties: &Properties, name: &str) -> bool {
    properties.get(name).is_some_and(|value| value.downcast_ref::<bool>() == Ok(true))
}

fn text(properties: &Properties, name: &str) -> Option<String> {
    properties.get(name)?.downcast_ref::<String>().ok()
}

fn objects(system: &Connection) -> zbus::Result<Objects> {
    Proxy::new(system, SERVICE, "/", "org.freedesktop.DBus.ObjectManager")?.call("GetManagedObjects", &())
}

fn summarize(objects: &Objects) -> Bluetooth {
    let Some(adapter) = objects.values().find_map(|interfaces| interfaces.get(ADAPTER)) else {
        return Bluetooth::default();
    };
    let device = |(path, interfaces): (&OwnedObjectPath, &HashMap<String, Properties>)| {
        let properties = interfaces.get(DEVICE)?;
        let battery = interfaces.get(BATTERY).and_then(|battery| battery.get("Percentage"));
        Some(BluetoothDevice {
            path: path.to_string(),
            name: text(properties, "Name")?,
            is_paired: flag(properties, "Paired"),
            is_connected: flag(properties, "Connected"),
            battery_percent: battery.and_then(|percent| percent.downcast_ref::<u8>().ok()),
        })
    };
    let mut devices: Vec<_> = objects.iter().filter_map(device).collect();
    devices.sort_by_key(|device| (!device.is_connected, !device.is_paired, device.name.to_lowercase()));
    Bluetooth {
        has_adapter: true,
        is_on: flag(adapter, "Powered"),
        is_searching: flag(adapter, "Discovering"),
        devices,
    }
}

fn report(system: &Connection, events: &Sender<ServiceEvent>) {
    let state = objects(system).map(|objects| summarize(&objects)).unwrap_or_default();
    send(events, ServiceEvent::Bluetooth(state));
}

fn adapter_path(system: &Connection) -> Option<OwnedObjectPath> {
    let objects = objects(system).ok()?;
    objects
        .into_iter()
        .find(|(_, interfaces)| interfaces.contains_key(ADAPTER))
        .map(|(path, _)| path)
}

/// Tells the user when something did not work, and reads the devices again.
fn finish(system: &Connection, events: &Sender<ServiceEvent>, result: zbus::Result<()>, problem: &str) {
    if let Err(error) = result {
        info!(%error, problem, "Bluetooth");
        send(events, ServiceEvent::Failed(problem.to_owned()));
    }
    report(system, events);
}

pub fn set_powered(system: &Connection, events: &Sender<ServiceEvent>, is_on: bool) {
    if is_on && let Err(error) = output_of("rfkill", &["unblock", "bluetooth"]) {
        info!(error, "Could not unblock the Bluetooth radio");
    }
    let result = adapter_path(system)
        .ok_or(zbus::Error::InterfaceNotFound)
        .and_then(|path| Ok(Proxy::new(system, SERVICE, path, ADAPTER)?.set_property("Powered", is_on)?));
    finish(system, events, result, "Bluetooth could not be switched.");
}

pub fn set_searching(system: &Connection, events: &Sender<ServiceEvent>, is_searching: bool) {
    let method = if is_searching { "StartDiscovery" } else { "StopDiscovery" };
    let result = adapter_path(system)
        .ok_or(zbus::Error::InterfaceNotFound)
        .and_then(|path| Proxy::new(system, SERVICE, path, ADAPTER)?.call::<_, _, ()>(method, &()));
    if let Err(error) = result {
        info!(%error, "Could not change the Bluetooth search");
    }
    report(system, events);
}

/// Connects a device and pairs it first when it is new.
pub fn connect(system: &Connection, events: &Sender<ServiceEvent>, path: &str) {
    let attempt = || -> zbus::Result<()> {
        let device = Proxy::new(system, SERVICE, path, DEVICE)?;
        if !device.get_property::<bool>("Paired")? {
            register_agent(system, events)?;
            *PAIRING.lock().unwrap_or_else(PoisonError::into_inner) = Some(path.to_owned());
            let paired = device.call::<_, _, ()>("Pair", &());
            *PAIRING.lock().unwrap_or_else(PoisonError::into_inner) = None;
            paired?;
            device.set_property("Trusted", true)?;
        }
        device.call::<_, _, ()>("Connect", &())
    };
    let result = attempt();
    finish(
        system,
        events,
        result,
        "The Bluetooth device could not be connected. Turn it on, bring it closer and try again.",
    );
}

pub fn disconnect(system: &Connection, events: &Sender<ServiceEvent>, path: &str) {
    let result = Proxy::new(system, SERVICE, path, DEVICE).and_then(|device| device.call::<_, _, ()>("Disconnect", &()));
    finish(system, events, result, "The Bluetooth device could not be disconnected.");
}

pub fn forget(system: &Connection, events: &Sender<ServiceEvent>, path: &str) {
    let remove = || -> zbus::Result<()> {
        let adapter = adapter_path(system).ok_or(zbus::Error::InterfaceNotFound)?;
        Proxy::new(system, SERVICE, adapter, ADAPTER)?.call("RemoveDevice", &(ObjectPath::try_from(path)?,))
    };
    finish(system, events, remove(), "The Bluetooth device could not be removed.");
}

/// Answers BlueZ while a device is being paired.
struct PairingAgent {
    events: Sender<ServiceEvent>,
}

impl PairingAgent {
    fn check(device: &ObjectPath<'_>) -> fdo::Result<()> {
        let pairing = PAIRING.lock().unwrap_or_else(PoisonError::into_inner);
        if pairing.as_deref() == Some(device.as_str()) {
            return Ok(());
        }
        Err(fdo::Error::AccessDenied("The user did not ask for this device".to_owned()))
    }

    fn show_code(&self, code: &str) {
        let message = format!("Type {code} on the Bluetooth device, then press Enter on it.");
        send(&self.events, ServiceEvent::Failed(message));
    }
}

#[interface(name = "org.bluez.Agent1")]
impl PairingAgent {
    fn release(&self) {}

    fn cancel(&self) {}

    fn display_pin_code(&self, device: ObjectPath<'_>, code: &str) -> fdo::Result<()> {
        Self::check(&device)?;
        self.show_code(code);
        Ok(())
    }

    fn display_passkey(&self, device: ObjectPath<'_>, code: u32, typed: u16) -> fdo::Result<()> {
        Self::check(&device)?;
        if typed == 0 {
            self.show_code(&format!("{code:06}"));
        }
        Ok(())
    }

    fn request_authorization(&self, device: ObjectPath<'_>) -> fdo::Result<()> {
        Self::check(&device)
    }

    fn authorize_service(&self, device: ObjectPath<'_>, _service: &str) -> fdo::Result<()> {
        Self::check(&device)
    }
}

fn register_agent(system: &Connection, events: &Sender<ServiceEvent>) -> zbus::Result<()> {
    let is_new = system.object_server().at(AGENT_PATH, PairingAgent { events: events.clone() })?;
    if is_new {
        let manager = Proxy::new(system, SERVICE, "/org/bluez", "org.bluez.AgentManager1")?;
        let path = ObjectPath::try_from(AGENT_PATH)?;
        manager.call::<_, _, ()>("RegisterAgent", &(&path, "DisplayOnly"))?;
        manager.call::<_, _, ()>("RequestDefaultAgent", &(&path,))?;
    }
    Ok(())
}

/// Reads the devices now and again whenever BlueZ reports a change.
pub fn watch(system: Option<Connection>, tasks: mpsc::Sender<Task>) {
    let Some(system) = system else {
        return;
    };
    spawn("bluetooth", move || {
        let refresh = || {
            let system = system.clone();
            tasks.send(Box::new(move |events| report(&system, events))).is_ok()
        };
        refresh();
        let changes = match MessageIterator::for_match_rule(CHANGE_RULE, &system, None) {
            Ok(changes) => changes,
            Err(error) => {
                warn!(%error, "Bluetooth changes will not be followed");
                return;
            }
        };
        for change in changes.map_while(Result::ok) {
            if !is_signal_strength(&change) && !refresh() {
                break;
            }
        }
    });
}

/// Devices nearby report their signal strength many times a second, which the desktop does not show.
fn is_signal_strength(change: &zbus::Message) -> bool {
    let body = change.body();
    let Ok((_, properties, _)) = body.deserialize::<(&str, HashMap<&str, Value<'_>>, Vec<&str>)>() else {
        return false;
    };
    properties
        .keys()
        .all(|name| matches!(*name, "RSSI" | "TxPower" | "ManufacturerData" | "ServiceData" | "AdvertisingFlags"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn properties(values: &[(&str, Value<'_>)]) -> Properties {
        values
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.try_to_owned().unwrap()))
            .collect()
    }

    #[test]
    fn connected_devices_come_first_and_nameless_ones_are_left_out() {
        let path = |name: &str| OwnedObjectPath::try_from(format!("/org/bluez/hci0/{name}")).unwrap();
        let device = |values: &[(&str, Value<'_>)]| HashMap::from([(DEVICE.to_owned(), properties(values))]);
        let objects = HashMap::from([
            (
                path("a"),
                HashMap::from([(ADAPTER.to_owned(), properties(&[("Powered", true.into())]))]),
            ),
            (path("b"), device(&[("Name", "Mouse".into()), ("Paired", true.into())])),
            (path("c"), device(&[("Name", "Speaker".into()), ("Connected", true.into())])),
            (path("d"), device(&[("Paired", false.into())])),
        ]);
        let state = summarize(&objects);
        assert!(state.is_on);
        let names: Vec<_> = state.devices.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["Speaker", "Mouse"]);
    }
}
