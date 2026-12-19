//! Volume of the default speakers through the PipeWire session manager.

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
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

impl Audio {
    pub fn speaker_icon(self) -> &'static str {
        match self.percent {
            _ if self.is_muted => "volume-muted",
            66.. => "volume",
            33..66 => "volume-medium",
            _ => "volume-low",
        }
    }
}

/// Reads a line such as Volume: 0.45 [MUTED].
fn parse(text: &str) -> Option<Audio> {
    let volume: f64 = text.strip_prefix("Volume:")?.split_whitespace().next()?.parse().ok()?;
    Some(Audio {
        percent: (volume * f64::from(MAX_PERCENT)).round() as i32,
        is_muted: text.contains("[MUTED]"),
    })
}

/// A pair of speakers or a microphone that programs can use.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundDevice {
    pub name: String,
    pub label: String,
    pub is_default: bool,
}

/// Whether something is about the speakers or the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundSide {
    Speakers,
    Microphone,
}

impl SoundSide {
    fn target(self) -> &'static str {
        match self {
            SoundSide::Speakers => SPEAKERS,
            SoundSide::Microphone => MICROPHONE,
        }
    }

    fn pulse_name(self) -> &'static str {
        match self {
            SoundSide::Speakers => "sink",
            SoundSide::Microphone => "source",
        }
    }
}

/// Everything about sound the desktop shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sound {
    pub speakers: Option<Audio>,
    pub microphone: Option<Audio>,
    pub outputs: Vec<SoundDevice>,
    pub inputs: Vec<SoundDevice>,
}

fn read_level(side: SoundSide) -> Option<Audio> {
    let text = output_of("wpctl", &["get-volume", side.target()])
        .inspect_err(|error| debug!(error, "Could not read the volume"))
        .ok()?;
    parse(text.trim())
}

/// Reads the list that pactl prints, without the copies of speakers that look like microphones.
fn parse_devices(list: &str, default: &str) -> Vec<SoundDevice> {
    let names = list.lines().filter_map(|line| line.trim().strip_prefix("Name: "));
    let labels = list.lines().filter_map(|line| line.trim().strip_prefix("Description: "));
    names
        .zip(labels)
        .filter(|(name, _)| !name.ends_with(".monitor"))
        .map(|(name, label)| SoundDevice {
            name: name.to_owned(),
            label: label.to_owned(),
            is_default: name == default,
        })
        .collect()
}

fn read_devices(side: SoundSide) -> Vec<SoundDevice> {
    let kind = side.pulse_name();
    let list = output_of("pactl", &["list", &format!("{kind}s")]).unwrap_or_default();
    let default = output_of("pactl", &[&format!("get-default-{kind}")]).unwrap_or_default();
    parse_devices(&list, default.trim())
}

fn read() -> Sound {
    Sound {
        speakers: read_level(SoundSide::Speakers),
        microphone: read_level(SoundSide::Microphone),
        outputs: read_devices(SoundSide::Speakers),
        inputs: read_devices(SoundSide::Microphone),
    }
}

fn change(events: &Sender<ServiceEvent>, side: SoundSide, arguments: &[&str]) {
    if let Err(error) = output_of("wpctl", arguments) {
        info!(error, "Could not change the sound");
    }
    let level = read_level(side);
    send(events, ServiceEvent::SoundLevel { side, level });
}

/// Turns the sound back on, but never a muted microphone.
fn unmute_speakers(side: SoundSide) {
    if side == SoundSide::Speakers
        && let Err(error) = output_of("wpctl", &["set-mute", side.target(), "0"])
    {
        info!(error, "Could not turn the sound on");
    }
}

pub fn change_volume(events: &Sender<ServiceEvent>, side: SoundSide, percent: i32) {
    if percent > 0 {
        unmute_speakers(side);
    }
    let direction = if percent < 0 { '-' } else { '+' };
    let step = format!("{}%{direction}", percent.abs());
    change(events, side, &["set-volume", "--limit", "1.0", side.target(), &step]);
}

pub fn set_volume(events: &Sender<ServiceEvent>, side: SoundSide, percent: i32) {
    if percent > 0 {
        unmute_speakers(side);
    }
    let percent = format!("{}%", percent.clamp(0, MAX_PERCENT));
    change(events, side, &["set-volume", side.target(), &percent]);
}

pub fn toggle_mute(events: &Sender<ServiceEvent>, side: SoundSide) {
    change(events, side, &["set-mute", side.target(), "toggle"]);
}

pub fn set_device(events: &Sender<ServiceEvent>, side: SoundSide, name: &str) {
    if let Err(error) = output_of("pactl", &[&format!("set-default-{}", side.pulse_name()), name]) {
        info!(error, "Could not change the sound device");
        send(events, ServiceEvent::Failed("The sound device could not be changed.".to_owned()));
    }
    send(events, ServiceEvent::Sound(read()));
}

/// Follows changes made by other programs.
pub fn watch(tasks: mpsc::Sender<Task>) {
    let is_waiting = Arc::new(AtomicBool::new(false));
    let refresh = move || {
        // Changes come in groups, so one waiting task is enough for all of them.
        if is_waiting.swap(true, Ordering::AcqRel) {
            return true;
        }
        let is_waiting = is_waiting.clone();
        let task: Task = Box::new(move |events| {
            is_waiting.store(false, Ordering::Release);
            send(events, ServiceEvent::Sound(read()));
        });
        tasks.send(task).is_ok()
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
            let is_level = ["on sink #", "on source #", "on server"].iter().any(|part| line.contains(part));
            if is_level && !refresh() {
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

    #[test]
    fn lists_devices_without_monitors() {
        let list = "Source #1\n\tName: a.monitor\n\tDescription: Monitor of A\nSource #2\n\tName: mic\n\tDescription: Headset\n";
        let devices = parse_devices(list, "mic");
        assert_eq!(devices.len(), 1);
        assert!(devices[0].is_default && devices[0].label == "Headset");
    }
}
