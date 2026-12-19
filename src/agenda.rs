//! The events of the calendar, kept in a file that other calendar programs can read.

use std::{env, fs, io, path::PathBuf};

use tracing::warn;

use crate::{clock::Day, config::home_folder};

const MINUTES_PER_HOUR: u32 = 60;
const HOURS_PER_DAY: u32 = 24;
const NOON_HOUR: u32 = 12;
/// All-day events remind at nine in the morning.
const ALL_DAY_REMINDER_MINUTE: u32 = 9 * MINUTES_PER_HOUR;

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Zero until the event is saved.
    pub id: u64,
    pub day: Day,
    /// Minutes since midnight. None for events that last all day.
    pub minute: Option<u32>,
    pub title: String,
}

#[derive(Debug, Default)]
pub struct Agenda {
    events: Vec<Event>,
}

impl Agenda {
    pub fn load() -> Self {
        let path = agenda_path();
        match fs::read_to_string(&path) {
            Ok(text) => Self { events: parse(&text) },
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    warn!(?path, %error, "The calendar could not be read");
                }
                Self::default()
            }
        }
    }

    /// Writes to a second file first so a crash cannot leave half a file behind.
    fn save(&self) -> io::Result<()> {
        let path = agenda_path();
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let unfinished = path.with_extension("ics.new");
        fs::write(&unfinished, write(&self.events))?;
        fs::rename(unfinished, path)
    }

    pub fn get(&self, id: u64) -> Option<&Event> {
        self.events.iter().find(|event| event.id == id)
    }

    /// Returns the events of a day, with those that last all day first.
    pub fn on(&self, day: Day) -> impl Iterator<Item = &Event> {
        self.events.iter().filter(move |event| event.day == day)
    }

    /// Returns the days of a month that have events.
    pub fn days_with_events(&self, year: i32, month: i32) -> Vec<i32> {
        let in_month = self
            .events
            .iter()
            .filter(|event| (event.day.year, event.day.month) == (year, month));
        in_month.map(|event| event.day.day).collect()
    }

    /// Adds an event, or replaces the one with the same number.
    pub fn set(&mut self, mut event: Event) -> io::Result<()> {
        self.events.retain(|other| other.id != event.id);
        if event.id == 0 {
            event.id = 1 + self.events.iter().map(|event| event.id).max().unwrap_or(0);
        }
        self.events.push(event);
        self.events.sort_by_key(|event| (event.day, event.minute));
        self.save()
    }

    pub fn remove(&mut self, id: u64) -> io::Result<()> {
        self.events.retain(|event| event.id != id);
        self.save()
    }

    /// Returns the events that came due after one moment and up to another.
    pub fn due(&self, after: (Day, u32), until: (Day, u32)) -> Vec<Event> {
        let reminder = |event: &Event| (event.day, event.minute.unwrap_or(ALL_DAY_REMINDER_MINUTE));
        let is_due = |event: &&Event| reminder(event) > after && reminder(event) <= until;
        self.events.iter().filter(is_due).cloned().collect()
    }
}

fn agenda_path() -> PathBuf {
    let chosen = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    chosen
        .unwrap_or_else(|| home_folder().join(".local/share"))
        .join("ntrwm/calendar.ics")
}

fn write(events: &[Event]) -> String {
    let mut text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//ntrwm//Calendar//EN\r\n".to_owned();
    for Event { id, day, minute, title } in events {
        let date = format!("{:04}{:02}{:02}", day.year, day.month, day.day);
        let start = match minute {
            Some(minute) => format!("DTSTART:{date}T{:02}{:02}00", minute / MINUTES_PER_HOUR, minute % MINUTES_PER_HOUR),
            None => format!("DTSTART;VALUE=DATE:{date}"),
        };
        let title = title.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,");
        text += &format!("BEGIN:VEVENT\r\nUID:{id}@ntrwm\r\nDTSTAMP:{date}T000000Z\r\n{start}\r\nSUMMARY:{title}\r\nEND:VEVENT\r\n");
    }
    text + "END:VCALENDAR\r\n"
}

fn parse(text: &str) -> Vec<Event> {
    let mut events: Vec<Event> = text.split("BEGIN:VEVENT").skip(1).filter_map(parse_event).collect();
    events.sort_by_key(|event| (event.day, event.minute));
    events
}

fn parse_event(text: &str) -> Option<Event> {
    let value = |name: &str| text.lines().find_map(|line| line.trim_end().strip_prefix(name));
    let start = value("DTSTART")?.rsplit(':').next()?;
    let (date, time) = start.split_once('T').map_or((start, None), |(date, time)| (date, Some(time)));
    let day = Day {
        year: date.get(0..4)?.parse().ok()?,
        month: date.get(4..6)?.parse().ok()?,
        day: date.get(6..8)?.parse().ok()?,
    };
    let minute = match time {
        Some(time) => Some(time.get(0..2)?.parse::<u32>().ok()? * MINUTES_PER_HOUR + time.get(2..4)?.parse::<u32>().ok()?),
        None => None,
    };
    let title = value("SUMMARY:")?.replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\");
    Some(Event {
        id: value("UID:")?.split('@').next()?.parse().ok()?,
        day,
        minute,
        title,
    })
}

/// Reads a time such as 15:30, 3:30 PM or 9am. Returns minutes since midnight.
pub fn parse_time(text: &str) -> Option<u32> {
    let text = text.trim().to_lowercase();
    let (text, half) = match (text.strip_suffix("am"), text.strip_suffix("pm")) {
        (Some(rest), _) => (rest.trim(), Some(0)),
        (_, Some(rest)) => (rest.trim(), Some(NOON_HOUR)),
        _ => (text.as_str(), None),
    };
    let (hour, minute) = text.split_once(':').unwrap_or((text, "0"));
    let (hour, minute): (u32, u32) = (hour.parse().ok()?, minute.parse().ok()?);
    let hour = match half {
        Some(_) if !(1..=NOON_HOUR).contains(&hour) => return None,
        Some(half) => hour % NOON_HOUR + half,
        None => hour,
    };
    (hour < HOURS_PER_DAY && minute < MINUTES_PER_HOUR).then_some(hour * MINUTES_PER_HOUR + minute)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Day = Day {
        year: 2026,
        month: 12,
        day: 24,
    };

    fn event(id: u64, minute: Option<u32>, title: &str) -> Event {
        Event {
            id,
            day: DAY,
            minute,
            title: title.to_owned(),
        }
    }

    #[test]
    fn events_survive_saving_and_loading() {
        let events = [event(1, None, "Cook, bake; rest"), event(2, Some(930), r"C:\new")];
        assert_eq!(parse(&write(&events)), events);
    }

    #[test]
    fn reads_the_ways_people_write_times() {
        assert_eq!(parse_time("15:30"), Some(930));
        assert_eq!(parse_time("3:30 PM"), Some(930));
        assert_eq!(parse_time("12am"), Some(0));
        assert_eq!(parse_time("12 pm"), Some(720));
        assert_eq!(parse_time("9"), Some(540));
        for wrong in ["", "25:00", "10:75", "13 pm", "soon"] {
            assert_eq!(parse_time(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn every_event_reminds_once() {
        let agenda = Agenda {
            events: vec![event(1, None, "a"), event(2, Some(930), "b")],
        };
        assert_eq!(agenda.due((DAY, 929), (DAY, 930)).len(), 1);
        assert!(agenda.due((DAY, 930), (DAY, 931)).is_empty());
        assert_eq!(agenda.due((DAY, 0), (DAY, 1000)).len(), 2);
    }
}
