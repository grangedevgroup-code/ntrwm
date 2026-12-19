//! Local dates and times.

use std::{mem::MaybeUninit, time::Duration};

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const SECONDS_PER_MINUTE: u32 = 60;
const MINUTES_PER_HOUR: i32 = 60;
const NOON_HOUR: i32 = 12;

fn local_time(unix_seconds: i64) -> libc::tm {
    let mut time = MaybeUninit::zeroed();
    // localtime_r only writes to the structure it is given, which is valid when zeroed.
    unsafe {
        libc::localtime_r(&unix_seconds, time.as_mut_ptr());
        time.assume_init()
    }
}

fn unix_time() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
}

fn now() -> libc::tm {
    local_time(unix_time().as_secs() as i64)
}

/// Reads the time zone again, in case the user travelled or changed it.
pub fn refresh_time_zone() {
    unsafe extern "C" {
        fn tzset();
    }
    // tzset reads TZ and the system time zone file. No other thread changes TZ.
    unsafe { tzset() }
}

/// Returns the time for the taskbar, such as 15:07:09 or 3:07:09 PM.
pub fn time_label(use_24_hours: bool) -> String {
    format_time(&now(), use_24_hours)
}

fn format_time(time: &libc::tm, use_24_hours: bool) -> String {
    if use_24_hours {
        return format!("{:02}:{:02}:{:02}", time.tm_hour, time.tm_min, time.tm_sec);
    }
    let hour = match time.tm_hour % NOON_HOUR {
        0 => NOON_HOUR,
        hour => hour,
    };
    let half = if time.tm_hour < NOON_HOUR { "AM" } else { "PM" };
    format!("{hour}:{:02}:{:02} {half}", time.tm_min, time.tm_sec)
}

/// Returns the date for the clock tooltip, such as Friday, December 18, 2026.
pub fn date_label() -> String {
    format_date(&now())
}

fn format_date(time: &libc::tm) -> String {
    format!(
        "{}, {} {}, {}",
        DAYS[time.tm_wday as usize],
        MONTHS[time.tm_mon as usize],
        time.tm_mday,
        time.tm_year + 1900
    )
}

/// Returns the date for the taskbar, such as 12/18/2026.
pub fn short_date_label() -> String {
    let time = now();
    format!("{:02}/{:02}/{}", time.tm_mon + 1, time.tm_mday, time.tm_year + 1900)
}

/// Returns the date and time of a file.
pub fn moment_label(unix_seconds: i64, use_24_hours: bool) -> String {
    let time = local_time(unix_seconds);
    format!("{}, {}", format_date(&time), format_time(&time, use_24_hours))
}

pub fn current_minute() -> u64 {
    unix_time().as_secs() / u64::from(SECONDS_PER_MINUTE)
}

pub fn until_next_second() -> Duration {
    Duration::from_secs(1) - Duration::from_nanos(u64::from(unix_time().subsec_nanos()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day {
    pub year: i32,
    /// From 1 for January to 12.
    pub month: i32,
    pub day: i32,
}

impl Day {
    fn of(time: &libc::tm) -> Self {
        Self {
            year: time.tm_year + 1900,
            month: time.tm_mon + 1,
            day: time.tm_mday,
        }
    }

    pub fn today() -> Self {
        Self::of(&now())
    }

    /// Returns the date in words, such as Friday, December 18, 2026.
    pub fn label(self) -> String {
        let month = Month::new(self.year, self.month);
        let weekday = (month.first_column + self.day - 1) as usize % DAYS.len();
        format!("{}, {} {}, {}", DAYS[weekday], MONTHS[self.month as usize - 1], self.day, self.year)
    }
}

/// Returns today and the minutes since midnight.
pub fn now_in_minutes() -> (Day, u32) {
    let time = now();
    (Day::of(&time), time.tm_hour as u32 * SECONDS_PER_MINUTE + time.tm_min as u32)
}

/// Returns a time of day such as 15:30 or 3:30 PM.
pub fn minute_label(minute: u32, use_24_hours: bool) -> String {
    let (hour, minute) = (minute as i32 / MINUTES_PER_HOUR, minute as i32 % MINUTES_PER_HOUR);
    if use_24_hours {
        return format!("{hour:02}:{minute:02}");
    }
    let half = if hour < NOON_HOUR { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + NOON_HOUR - 1) % NOON_HOUR + 1)
}

/// The days of a month as a calendar shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Month {
    pub year: i32,
    pub month: i32,
    pub title: String,
    /// Column of the first day, where Sunday is zero.
    pub first_column: i32,
    pub day_count: i32,
}

impl Month {
    pub fn new(year: i32, month: i32) -> Self {
        let is_leap_year = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let day_count = match month {
            2 if is_leap_year => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        let mut first = local_time(0);
        (first.tm_year, first.tm_mon, first.tm_mday, first.tm_hour) = (year - 1900, month - 1, 1, NOON_HOUR);
        // mktime only reads the structure and fills in its weekday.
        unsafe { libc::mktime(&mut first) };
        Self {
            year,
            month,
            title: format!("{} {year}", MONTHS[month as usize - 1]),
            first_column: first.tm_wday,
            day_count,
        }
    }
}

/// The month and the day a calendar shows.
#[derive(Clone, Copy, Debug)]
pub struct CalendarView {
    pub year: i32,
    pub month: i32,
    pub selected: Day,
}

impl CalendarView {
    pub fn on(day: Day) -> Self {
        Self {
            year: day.year,
            month: day.month,
            selected: day,
        }
    }

    /// Goes forward by some months, or back when the number is negative.
    pub fn turn(&mut self, months: i32) {
        const MONTHS_PER_YEAR: i32 = MONTHS.len() as i32;
        let total = self.year * MONTHS_PER_YEAR + self.month - 1 + months;
        (self.year, self.month) = (total.div_euclid(MONTHS_PER_YEAR), total.rem_euclid(MONTHS_PER_YEAR) + 1);
    }
}

pub fn file_name_time(unix_seconds: u64) -> String {
    let time = local_time(unix_seconds as i64);
    let (year, month) = (time.tm_year + 1900, time.tm_mon + 1);
    format!(
        "{year}-{month:02}-{:02} {:02}-{:02}-{:02}",
        time.tm_mday, time.tm_hour, time.tm_min, time.tm_sec
    )
}

/// Returns how long to wait until the shown minute changes.
pub fn until_next_minute() -> Duration {
    let now = unix_time();
    let into_minute = Duration::new(now.as_secs() % u64::from(SECONDS_PER_MINUTE), now.subsec_nanos());
    Duration::from_secs(u64::from(SECONDS_PER_MINUTE)) - into_minute
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: i32, minute: i32) -> libc::tm {
        let mut time = local_time(0);
        (time.tm_hour, time.tm_min, time.tm_mday, time.tm_mon, time.tm_year, time.tm_wday) = (hour, minute, 18, 11, 126, 5);
        time
    }

    #[test]
    fn midnight_and_noon_are_twelve() {
        assert_eq!(format_time(&at(0, 5), false), "12:05:00 AM");
        assert_eq!(format_time(&at(12, 0), false), "12:00:00 PM");
        assert_eq!(format_time(&at(15, 7), false), "3:07:00 PM");
        assert_eq!(format_time(&at(0, 5), true), "00:05:00");
    }

    #[test]
    fn the_calendar_starts_on_the_right_day() {
        let month = Month::new(2026, 12);
        assert_eq!((month.first_column, month.day_count), (2, 31));
        assert_eq!(Month::new(2028, 2).day_count, 29);
        let day = Day {
            year: 2026,
            month: 12,
            day: 18,
        };
        assert_eq!(day.label(), "Friday, December 18, 2026");
    }

    #[test]
    fn months_turn_into_the_next_year() {
        let mut view = CalendarView::on(Day {
            year: 2026,
            month: 12,
            day: 18,
        });
        view.turn(1);
        assert_eq!((view.year, view.month), (2027, 1));
        view.turn(-2);
        assert_eq!((view.year, view.month), (2026, 11));
    }

    #[test]
    fn minutes_are_shown_as_times() {
        assert_eq!(minute_label(930, true), "15:30");
        assert_eq!(minute_label(930, false), "3:30 PM");
        assert_eq!(minute_label(5, false), "12:05 AM");
    }

    #[test]
    fn dates_are_written_out() {
        assert_eq!(format_date(&at(0, 0)), "Friday, December 18, 2026");
    }
}
