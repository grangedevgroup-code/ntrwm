//! Tray icons of programs through the StatusNotifierItem protocol.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::{Arc, mpsc},
};

use resvg::tiny_skia::{ColorU8, Pixmap};
use smithay::reexports::calloop::channel::Sender;
use tracing::{debug, info, warn};
use zbus::{
    blocking::{Connection, MessageIterator},
    interface,
    message::Header,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use super::{ServiceEvent, notifications::own_name, send, spawn};
use crate::ui::taskbar::{TrayImage, TrayPicture};

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const DEFAULT_ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
const ITEM_RULE: &str = "type='signal',interface='org.kde.StatusNotifierItem'";
const OWNER_RULE: &str = "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged'";
const PROTOCOL_VERSION: i32 = 0;
const MAX_PICTURE_PX: i32 = 512;
const MAX_MENU_DEPTH: usize = 8;

/// One icon in the tray.
#[derive(Clone)]
pub struct TrayItem {
    /// Address of the program on the bus with the path of the item.
    pub service: String,
    pub title: String,
    pub picture: TrayPicture,
}

/// One row of a menu that a program provides.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrayMenuItem {
    pub id: i32,
    pub label: String,
    pub is_enabled: bool,
    pub is_separator: bool,
    pub is_on: bool,
    pub is_radio: bool,
    pub children: Vec<TrayMenuItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayClick {
    Primary,
    Secondary,
    Menu,
}

pub enum TrayCommand {
    Register(String),
    /// A program changed its icon, title or status.
    Changed(String),
    /// A program left the bus.
    Gone(String),
    Click {
        service: String,
        click: TrayClick,
        x: i32,
        y: i32,
    },
    ChooseMenuItem {
        service: String,
        menu: String,
        id: i32,
    },
}

/// Where programs announce their tray icons.
struct Watcher {
    commands: mpsc::Sender<TrayCommand>,
    items: Vec<String>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(
        &mut self,
        service: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) {
        // Some programs send their bus name and others only the path of the item.
        let sender = header.sender().map(ToString::to_string).unwrap_or_default();
        let address = if service.starts_with('/') {
            format!("{sender}{service}")
        } else {
            format!("{service}{DEFAULT_ITEM_PATH}")
        };
        if !self.items.contains(&address) {
            self.items.push(address.clone());
        }
        announce(&connection.clone().into(), "StatusNotifierItemRegistered", &address);
        if self.commands.send(TrayCommand::Register(address)).is_err() {
            warn!("The tray thread has stopped");
        }
    }

    fn register_status_notifier_host(&self, _service: String) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        PROTOCOL_VERSION
    }
}

fn announce(connection: &Connection, signal: &str, address: &str) {
    if let Err(error) = connection.emit_signal(None::<&str>, WATCHER_PATH, WATCHER_NAME, signal, &address) {
        warn!(%error, signal, "Could not announce a tray change");
    }
}

/// Starts the tray. Returns nothing when another desktop already has one.
pub fn start(connection: Connection, events: Sender<ServiceEvent>) -> Option<mpsc::Sender<TrayCommand>> {
    let (commands, waiting) = mpsc::channel();
    let watcher = Watcher {
        commands: commands.clone(),
        items: Vec::new(),
    };
    if let Err(error) = connection.object_server().at(WATCHER_PATH, watcher) {
        warn!(%error, "There will be no tray icons");
        return None;
    }
    if !own_name(&connection, WATCHER_NAME) {
        return None;
    }
    follow_signals(&connection, ITEM_RULE, commands.clone(), |message| {
        message.header().sender().map(|sender| TrayCommand::Changed(sender.to_string()))
    });
    follow_signals(&connection, OWNER_RULE, commands.clone(), |message| {
        let (name, _, new_owner) = message.body().deserialize::<(String, String, String)>().ok()?;
        new_owner.is_empty().then_some(TrayCommand::Gone(name))
    });
    spawn("tray", move || {
        let mut tray = Tray {
            connection,
            events,
            items: Vec::new(),
        };
        for command in waiting {
            tray.handle(command);
        }
    });
    Some(commands)
}

fn follow_signals(
    connection: &Connection,
    rule: &'static str,
    commands: mpsc::Sender<TrayCommand>,
    read: impl Fn(&zbus::Message) -> Option<TrayCommand> + Send + 'static,
) {
    let connection = connection.clone();
    spawn("tray signals", move || {
        let messages = match MessageIterator::for_match_rule(rule, &connection, None) {
            Ok(messages) => messages,
            Err(error) => {
                warn!(%error, "Tray icons will not change");
                return;
            }
        };
        for message in messages.map_while(Result::ok) {
            if let Some(command) = read(&message)
                && commands.send(command).is_err()
            {
                break;
            }
        }
    });
}

/// A tray icon with the details the desktop does not need to know.
struct KnownItem {
    /// Unique bus name of the program, which its signals carry.
    owner: String,
    menu: Option<String>,
    opens_menu_on_click: bool,
    is_hidden: bool,
    shown: TrayItem,
}

struct Tray {
    connection: Connection,
    events: Sender<ServiceEvent>,
    items: Vec<KnownItem>,
}

/// Splits an address into the bus name and the object path.
fn split_address(address: &str) -> (&str, &str) {
    address
        .find('/')
        .map_or((address, DEFAULT_ITEM_PATH), |start| address.split_at(start))
}

impl Tray {
    fn handle(&mut self, command: TrayCommand) {
        match command {
            TrayCommand::Register(address) => {
                self.items.retain(|item| item.shown.service != address);
                self.items.extend(self.read_item(&address));
                self.publish();
            }
            TrayCommand::Changed(owner) => {
                let addresses: Vec<String> = self
                    .items
                    .iter()
                    .filter(|item| item.owner == owner)
                    .map(|item| item.shown.service.clone())
                    .collect();
                for address in addresses {
                    if let Some(changed) = self.read_item(&address)
                        && let Some(item) = self.items.iter_mut().find(|item| item.shown.service == address)
                    {
                        *item = changed;
                    }
                }
                self.publish();
            }
            TrayCommand::Gone(name) => self.remove_program(&name),
            TrayCommand::Click { service, click, x, y } => self.click(&service, click, x, y),
            TrayCommand::ChooseMenuItem { service, menu, id } => {
                let arguments = (id, "clicked", Value::from(0), 0_u32);
                if let Err(error) = self.call(&service, &menu, MENU_INTERFACE, "Event", &arguments) {
                    warn!(%error, service, "The tray menu did not react");
                }
            }
        }
    }

    fn remove_program(&mut self, name: &str) {
        let is_from = |item: &KnownItem| item.owner == name || split_address(&item.shown.service).0 == name;
        let removed: Vec<String> = self
            .items
            .iter()
            .filter(|item| is_from(item))
            .map(|item| item.shown.service.clone())
            .collect();
        if removed.is_empty() {
            return;
        }
        self.items.retain(|item| !removed.contains(&item.shown.service));
        if let Ok(watcher) = self.connection.object_server().interface::<_, Watcher>(WATCHER_PATH) {
            watcher.get_mut().items.retain(|address| !removed.contains(address));
        }
        for address in &removed {
            announce(&self.connection, "StatusNotifierItemUnregistered", address);
        }
        self.publish();
    }

    fn publish(&self) {
        let shown = self
            .items
            .iter()
            .filter(|item| !item.is_hidden)
            .map(|item| item.shown.clone())
            .collect();
        send(&self.events, ServiceEvent::Tray(shown));
    }

    fn call<B>(&self, address: &str, path: &str, interface: &str, method: &str, arguments: &B) -> zbus::Result<zbus::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.connection
            .call_method(Some(split_address(address).0), path, Some(interface), method, arguments)
    }

    fn read_item(&self, address: &str) -> Option<KnownItem> {
        let (name, path) = split_address(address);
        let reply = self.call(address, path, "org.freedesktop.DBus.Properties", "GetAll", &ITEM_INTERFACE);
        let properties: HashMap<String, OwnedValue> = match reply.and_then(|reply| reply.body().deserialize()) {
            Ok(properties) => properties,
            Err(error) => {
                info!(%error, address, "Skipped a tray icon");
                return None;
            }
        };
        let text = |key: &str| {
            properties
                .get(key)
                .and_then(|value| value.downcast_ref::<String>().ok())
                .unwrap_or_default()
        };
        let owner = self.owner_of(name).unwrap_or_else(|| name.to_owned());
        let needs_attention = text("Status") == "NeedsAttention";
        let picture = needs_attention
            .then(|| read_picture(&properties, "AttentionIcon"))
            .flatten()
            .or_else(|| read_picture(&properties, "Icon"));
        let title = [tooltip_title(&properties), text("Title"), text("Id")]
            .into_iter()
            .find(|title| !title.is_empty());
        let menu = properties
            .get("Menu")
            .and_then(|value| value.try_clone().ok())
            .and_then(|value| OwnedObjectPath::try_from(value).ok());
        Some(KnownItem {
            owner,
            menu: menu
                .map(|menu| menu.to_string())
                .filter(|menu| menu != "/NO_DBUSMENU" && menu != "/"),
            opens_menu_on_click: properties
                .get("ItemIsMenu")
                .and_then(|value| value.downcast_ref::<bool>().ok())
                .unwrap_or(false),
            is_hidden: text("Status") == "Passive",
            shown: TrayItem {
                service: address.to_owned(),
                title: title.unwrap_or_default(),
                picture: picture.unwrap_or_else(|| TrayPicture {
                    key: "unknown".to_owned(),
                    image: TrayImage::Named("program".to_owned()),
                }),
            },
        })
    }

    fn owner_of(&self, name: &str) -> Option<String> {
        if name.starts_with(':') {
            return Some(name.to_owned());
        }
        let bus = "org.freedesktop.DBus";
        let reply = self
            .connection
            .call_method(Some(bus), "/org/freedesktop/DBus", Some(bus), "GetNameOwner", &name)
            .ok()?;
        reply.body().deserialize().ok()
    }

    fn click(&self, address: &str, click: TrayClick, x: i32, y: i32) {
        let Some(item) = self.items.iter().find(|item| item.shown.service == address) else {
            return;
        };
        let path = split_address(address).1;
        let wants_menu = click == TrayClick::Menu || (click == TrayClick::Primary && item.opens_menu_on_click);
        if wants_menu && let Some(menu) = &item.menu {
            self.open_menu(address, menu);
            return;
        }
        let method = match click {
            TrayClick::Primary => "Activate",
            TrayClick::Secondary => "SecondaryActivate",
            TrayClick::Menu => "ContextMenu",
        };
        if let Err(error) = self.call(address, path, ITEM_INTERFACE, method, &(x, y)) {
            debug!(%error, method, "The tray icon did not react");
            // Programs without a click action expect their menu to open.
            if let Some(menu) = &item.menu {
                self.open_menu(address, menu);
            }
        }
    }

    fn open_menu(&self, address: &str, menu: &str) {
        // Some programs fill their menu only after this call. The answer does not matter.
        let _ = self.call(address, menu, MENU_INTERFACE, "AboutToShow", &0_i32);
        let arguments = (0_i32, -1_i32, Vec::<&str>::new());
        let layout = self.call(address, menu, MENU_INTERFACE, "GetLayout", &arguments).and_then(|reply| {
            reply
                .body()
                .deserialize::<(u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>))>()
        });
        match layout {
            Ok((_, (_, _, children))) => {
                let items = children.iter().filter_map(|child| read_menu_item(child, 1)).collect();
                send(
                    &self.events,
                    ServiceEvent::TrayMenu {
                        service: address.to_owned(),
                        menu: menu.to_owned(),
                        items,
                    },
                );
            }
            Err(error) => warn!(%error, address, "Could not read a tray menu"),
        }
    }
}

fn tooltip_title(properties: &HashMap<String, OwnedValue>) -> String {
    let Some(Value::Structure(tooltip)) = properties.get("ToolTip").map(|value| &**value) else {
        return String::new();
    };
    tooltip
        .fields()
        .get(2)
        .and_then(|title| title.downcast_ref::<String>().ok())
        .unwrap_or_default()
}

/// Reads an icon given by name, or by its pixels in the largest size.
fn read_picture(properties: &HashMap<String, OwnedValue>, kind: &str) -> Option<TrayPicture> {
    let text = |key: &str| {
        properties
            .get(key)
            .and_then(|value| value.downcast_ref::<String>().ok())
            .filter(|text| !text.is_empty())
    };
    let pictures = match properties.get(&format!("{kind}Pixmap")).map(|value| &**value) {
        Some(Value::Array(pictures)) => pictures.iter().filter_map(read_pixels).max_by_key(Pixmap::width),
        _ => None,
    };
    if let Some(name) = text(&format!("{kind}Name")) {
        let in_folder = text("IconThemePath").and_then(|folder| {
            let path = |extension: &str| Path::new(&folder).join(format!("{name}.{extension}"));
            ["svg", "png"].map(path).into_iter().find(|path| path.exists())
        });
        let name = in_folder.map_or(name, |path| path.to_string_lossy().into_owned());
        let is_found = name.starts_with('/') || crate::ui::icons::is_in_theme(&name);
        if is_found || pictures.is_none() {
            return Some(TrayPicture {
                key: name.clone(),
                image: TrayImage::Named(name),
            });
        }
    }
    pictures.map(|pixmap| {
        let mut hasher = DefaultHasher::new();
        pixmap.data().hash(&mut hasher);
        TrayPicture {
            key: format!("pixels:{:x}", hasher.finish()),
            image: TrayImage::Pixels(Arc::new(pixmap)),
        }
    })
}

/// Reads width, height and alpha, red, green and blue bytes.
fn read_pixels(picture: &Value<'_>) -> Option<Pixmap> {
    let Value::Structure(picture) = picture else {
        return None;
    };
    let [width, height, Value::Array(bytes)] = picture.fields() else {
        return None;
    };
    let size = |value: &Value<'_>| {
        value
            .downcast_ref::<i32>()
            .ok()
            .filter(|size| (1..=MAX_PICTURE_PX).contains(size))
            .map(i32::unsigned_abs)
    };
    let mut pixmap = Pixmap::new(size(width)?, size(height)?)?;
    let bytes: Vec<u8> = bytes.iter().filter_map(|byte| byte.downcast_ref::<u8>().ok()).collect();
    if bytes.len() != pixmap.data().len() {
        return None;
    }
    for (pixel, argb) in pixmap.pixels_mut().iter_mut().zip(bytes.as_chunks::<4>().0) {
        *pixel = ColorU8::from_rgba(argb[1], argb[2], argb[3], argb[0]).premultiply();
    }
    Some(pixmap)
}

fn read_menu_item(value: &Value<'_>, depth: usize) -> Option<TrayMenuItem> {
    let value = if let Value::Value(inner) = value { inner } else { value };
    let Value::Structure(item) = value else {
        return None;
    };
    let [Value::I32(id), Value::Dict(properties), Value::Array(children)] = item.fields() else {
        return None;
    };
    let text = |key: &str| properties.get::<&str, String>(&key).ok().flatten();
    let is_on = |key: &str| properties.get::<&str, bool>(&key).ok().flatten().unwrap_or(true);
    if !is_on("visible") || depth > MAX_MENU_DEPTH {
        return None;
    }
    Some(TrayMenuItem {
        id: *id,
        label: without_shortcut_marks(&text("label").unwrap_or_default()),
        is_enabled: is_on("enabled"),
        is_separator: text("type").as_deref() == Some("separator"),
        is_on: properties.get::<&str, i32>(&"toggle-state").ok().flatten() == Some(1),
        is_radio: text("toggle-type").as_deref() == Some("radio"),
        children: children.iter().filter_map(|child| read_menu_item(child, depth + 1)).collect(),
    })
}

/// Removes the underscores that mark shortcut letters. Two in a row mean a real one.
fn without_shortcut_marks(label: &str) -> String {
    label.replace("__", "\0").replace('_', "").replace('\0', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_have_a_name_and_a_path() {
        assert_eq!(split_address(":1.5/org/ayatana/item"), (":1.5", "/org/ayatana/item"));
        assert_eq!(split_address("org.example"), ("org.example", DEFAULT_ITEM_PATH));
    }

    #[test]
    fn menu_labels_lose_their_shortcut_marks() {
        assert_eq!(without_shortcut_marks("_Open my__file"), "Open my_file");
    }
}
