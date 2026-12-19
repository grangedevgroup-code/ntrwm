//! Receives notifications from programs over the session bus.

use std::{collections::HashMap, time::Duration};

use smithay::reexports::calloop::channel::Sender;
use tracing::{info, warn};
use zbus::{
    blocking::{Connection, fdo::DBusProxy},
    fdo::{RequestNameFlags, RequestNameReply},
    interface,
    names::WellKnownName,
    zvariant::OwnedValue,
};

use super::{CloseReason, ServiceEvent, send};
use crate::ui::overlays::Notification;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const DEFAULT_TIME: Duration = Duration::from_secs(6);
const CRITICAL_URGENCY: u8 = 2;
/// Larger numbers are kept for notifications of the desktop itself.
const LAST_ID: u32 = u32::MAX - 1;

#[derive(Clone)]
pub struct NotificationBus {
    connection: Connection,
}

struct Server {
    events: Sender<ServiceEvent>,
    last_id: u32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id > 0 { replaces_id } else { self.next_id() };
        let hint = |name: &str| hints.get(name).and_then(|value| value.downcast_ref::<String>().ok());
        let icon = hint("image-path")
            .or_else(|| hint("image_path"))
            .filter(|icon| !icon.is_empty())
            .unwrap_or(app_icon);
        let is_critical = hints.get("urgency").and_then(|value| value.downcast_ref::<u8>().ok()) == Some(CRITICAL_URGENCY);
        let timeout = match expire_timeout {
            0 => None,
            milliseconds if milliseconds > 0 => Some(Duration::from_millis(milliseconds.unsigned_abs().into())),
            _ if is_critical => None,
            _ => Some(DEFAULT_TIME),
        };
        let notification = Notification {
            id,
            app: app_name,
            icon: icon.trim_start_matches("file://").to_owned(),
            title: plain_text(&summary),
            body: plain_text(&body),
            actions: actions
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[key, label]| (key.clone(), label.clone()))
                .collect(),
        };
        send(&self.events, ServiceEvent::Notify { notification, timeout });
        id
    }

    fn close_notification(&self, id: u32, #[zbus(connection)] connection: &zbus::Connection) {
        send(&self.events, ServiceEvent::CloseNotification(id));
        emit(
            &connection.clone().into(),
            "NotificationClosed",
            &(id, CloseReason::Requested as u32),
        );
    }

    fn get_capabilities(&self) -> Vec<&str> {
        vec!["actions", "body", "icon-static"]
    }

    fn get_server_information(&self) -> (&str, &str, &str, &str) {
        ("95rwm", "95rwm", env!("CARGO_PKG_VERSION"), "1.2")
    }
}

impl Server {
    fn next_id(&mut self) -> u32 {
        self.last_id = if self.last_id >= LAST_ID { 1 } else { self.last_id + 1 };
        self.last_id
    }
}

fn emit<B>(connection: &Connection, signal: &str, body: &B)
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    if let Err(error) = connection.emit_signal(None::<&str>, PATH, NAME, signal, body) {
        warn!(%error, signal, "Could not answer a program");
    }
}

impl NotificationBus {
    pub fn start(connection: Connection, events: Sender<ServiceEvent>) -> Option<Self> {
        if let Err(error) = connection.object_server().at(PATH, Server { events, last_id: 0 }) {
            warn!(%error, "Notifications will not be shown");
            return None;
        }
        own_name(&connection, NAME);
        Some(Self { connection })
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn send_closed(&self, id: u32, reason: CloseReason) {
        emit(&self.connection, "NotificationClosed", &(id, reason as u32));
    }

    pub fn send_action(&self, id: u32, action: &str) {
        emit(&self.connection, "ActionInvoked", &(id, action));
    }
}

/// Takes a name on the bus unless another desktop already has it.
pub fn own_name(connection: &Connection, name: &'static str) -> bool {
    let request = DBusProxy::new(connection)
        .and_then(|bus| Ok(bus.request_name(WellKnownName::from_static_str(name)?, RequestNameFlags::DoNotQueue.into())?));
    match request {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => true,
        Ok(_) => {
            info!(name, "Another program already provides this service");
            false
        }
        Err(error) => {
            warn!(%error, name, "Could not provide a service");
            false
        }
    }
}

/// Removes the tags some programs put into their text.
fn plain_text(text: &str) -> String {
    const TAGS: [&str; 5] = ["b", "i", "u", "a", "img"];
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let (before, tail) = rest.split_at(start);
        result.push_str(before);
        let name: String = tail[1..]
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect();
        match tail.find('>').filter(|_| TAGS.contains(&name.as_str()) || name == "br") {
            Some(end) => {
                result.push_str(if name == "br" { "\n" } else { "" });
                rest = &tail[end + 1..];
            }
            None => {
                result.push('<');
                rest = &tail[1..];
            }
        }
    }
    result.push_str(rest);
    let entities = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ];
    entities
        .into_iter()
        .fold(result, |text, (entity, character)| text.replace(entity, character))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_tags_and_keeps_other_text() {
        assert_eq!(plain_text("<b>Ann</b>: 1 < 2 &amp; <a href=\"x\">link</a>"), "Ann: 1 < 2 & link");
        assert_eq!(plain_text("one<br/>two"), "one\ntwo");
        assert_eq!(plain_text("a <unfinished"), "a <unfinished");
    }
}
