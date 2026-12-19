//! Volume of the default speakers through the PipeWire session manager.

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::mpsc,
};

use smithay::reexports::calloop::channel::Sender;
use tracing::{debug, info};

use super::{ServiceEvent, Task, output_of, send, spawn};

const SPEAKERS: &str = "@DEFAULT_AUDIO_SINK@";
const MICROPHONE: &str = "@DEFAULT_AUDIO_SOURCE@";
const MAX_PERCENT: i32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Audio {
    pub percent: i32,
    pub is_muted: bool,
}

/// Reads a line such as Volume: 0.45 [MUTED].
fn parse(text: &str) -> Option<Audio> {
    let volume: f64 = text.strip_prefix("Volume:")?.split_whitespace().next()?.parse().ok()?;
    Some(Audio {
        percent: (volume * f64::from(MAX_PERCENT)).round() as i32,
        is_muted: text.contains("[MUTED]"),
    })
}

fn read() -> Option<Audio> {
    let text = output_of("wpctl", &["get-volume", SPEAKERS])
        .inspect_err(|error| debug!(error, "Could not read the volume"))
        .ok()?;
    parse(text.trim())
}

fn change(events: &Sender<ServiceEvent>, arguments: &[&str]) {
    if let Err(error) = output_of("wpctl", arguments) {
        info!(error, "Could not change the sound");
    }
    send(
        events,
        ServiceEvent::Audio {
            audio: read(),
            show_level: true,
        },
    );
}

pub fn change_volume(events: &Sender<ServiceEvent>, percent: i32) {
    let direction = if percent < 0 { '-' } else { '+' };
    change(
        events,
        &["set-volume", "--limit", "1.0", SPEAKERS, &format!("{}%{direction}", percent.abs())],
    );
}

pub fn set_volume(events: &Sender<ServiceEvent>, percent: i32) {
    change(events, &["set-volume", SPEAKERS, &format!("{}%", percent.clamp(0, MAX_PERCENT))]);
}

pub fn toggle_mute(events: &Sender<ServiceEvent>) {
    change(events, &["set-mute", SPEAKERS, "toggle"]);
}

pub fn toggle_microphone(events: &Sender<ServiceEvent>) {
    let result = output_of("wpctl", &["set-mute", MICROPHONE, "toggle"]);
    let state = result.and_then(|_| output_of("wpctl", &["get-volume", MICROPHONE]));
    let message = match state.as_deref().map(parse) {
        Ok(Some(Audio { is_muted: true, .. })) => "The microphone is off",
        Ok(Some(_)) => "The microphone is on",
        Ok(None) | Err(_) => "No microphone was found",
    };
    send(events, ServiceEvent::Failed(message.to_owned()));
}

/// Follows volume changes made by other programs.
pub fn watch(tasks: mpsc::Sender<Task>) {
    let refresh = move || {
        tasks
            .send(Box::new(|events| {
                send(
                    events,
                    ServiceEvent::Audio {
                        audio: read(),
                        show_level: false,
                    },
                )
            }))
            .is_ok()
    };
    refresh();
    spawn("sound", move || {
        let started = Command::new("pactl")
            .arg("subscribe")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match started {
            Ok(child) => child,
            Err(error) => {
                info!(%error, "Volume changes of other programs will not be followed");
                return;
            }
        };
        let lines = child
            .stdout
            .take()
            .into_iter()
            .flat_map(|output| BufReader::new(output).lines())
            .map_while(Result::ok);
        for line in lines {
            let is_volume = line.contains("on sink #") || line.contains("on server");
            if is_volume && !refresh() {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_volume_and_mute() {
        assert_eq!(
            parse("Volume: 0.45"),
            Some(Audio {
                percent: 45,
                is_muted: false
            })
        );
        assert_eq!(
            parse("Volume: 1.00 [MUTED]"),
            Some(Audio {
                percent: 100,
                is_muted: true
            })
        );
        assert_eq!(parse("No such device"), None);
    }
}
