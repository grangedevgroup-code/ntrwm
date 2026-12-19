//! Warmer screen colors for the evening.

use std::num::NonZeroUsize;

use crate::{agenda::parse_time, clock, config::NightLight, state::Rwm};

/// Share of red, green and blue light.
pub type Warmth = [f64; 3];

pub const NEUTRAL: Warmth = [1.0; 3];
const DAYLIGHT_K: f64 = 6500.0;
const WARMEST_K: f64 = 2000.0;
/// Color of white at some temperatures in kelvins.
const WHITE_POINTS: [(f64, Warmth); 6] = [
    (2000.0, [1.0, 0.54, 0.06]),
    (2700.0, [1.0, 0.66, 0.34]),
    (3400.0, [1.0, 0.76, 0.53]),
    (4200.0, [1.0, 0.84, 0.68]),
    (5200.0, [1.0, 0.91, 0.84]),
    (DAYLIGHT_K, NEUTRAL),
];

/// Returns the color of white for a strength between 0 and 100 percent.
pub fn warmth(strength_percent: i32) -> Warmth {
    let strength = f64::from(strength_percent.clamp(0, 100)) / 100.0;
    let temperature = DAYLIGHT_K - strength * (DAYLIGHT_K - WARMEST_K);
    for [(low, cold), (high, warm)] in WHITE_POINTS.array_windows() {
        if temperature <= *high {
            let share = (temperature - low) / (high - low);
            return std::array::from_fn(|index| cold[index] + share * (warm[index] - cold[index]));
        }
    }
    NEUTRAL
}

/// Returns the table a graphics card uses to change the brightness of one color.
pub fn gamma_table(length: NonZeroUsize, share: f64) -> Vec<u16> {
    let last = (length.get() - 1).max(1) as f64;
    let entry = |index| (f64::from(u16::MAX) * share * index as f64 / last).round() as u16;
    (0..length.get()).map(entry).collect()
}

/// Returns whether a minute is inside the hours of the schedule, which may go past midnight.
fn is_scheduled(settings: &NightLight, minute: u32) -> bool {
    let (Some(start), Some(end)) = (parse_time(&settings.starts_at), parse_time(&settings.ends_at)) else {
        return false;
    };
    if start <= end {
        (start..end).contains(&minute)
    } else {
        minute >= start || minute < end
    }
}

impl Rwm {
    /// Turns the night light on or off when the hours of the schedule start or end.
    pub fn follow_night_schedule(&mut self) {
        let settings = &self.config.night_light;
        if !settings.follows_schedule {
            self.night_is_scheduled = None;
            return;
        }
        let (_, minute) = clock::now_in_minutes();
        let is_scheduled = is_scheduled(settings, minute);
        if self.night_is_scheduled.replace(is_scheduled) != Some(is_scheduled) {
            self.change_night_light(|settings| settings.is_on = is_scheduled);
        }
    }

    pub fn change_night_light(&mut self, change: impl FnOnce(&mut NightLight)) {
        let mut config = self.config.clone();
        change(&mut config.night_light);
        self.apply_config(config);
        self.shell.needs_update = true;
    }

    pub fn apply_night_light(&mut self) {
        let settings = &self.config.night_light;
        let warmth = if settings.is_on {
            warmth(settings.strength_percent)
        } else {
            NEUTRAL
        };
        self.backend.set_warmth(warmth);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stronger_night_light_has_less_blue() {
        assert_eq!(warmth(0), NEUTRAL);
        for percent in 0..100 {
            let (weaker, stronger) = (warmth(percent), warmth(percent + 1));
            assert!(stronger[2] < weaker[2] && stronger[1] < weaker[1], "{percent}%");
        }
        assert_eq!(warmth(500), WHITE_POINTS[0].1);
    }

    #[test]
    fn gamma_tables_go_from_black_to_the_full_color() {
        let table = gamma_table(NonZeroUsize::new(256).unwrap(), 0.5);
        assert_eq!((table.len(), table[0], table[255]), (256, 0, 32768));
    }

    #[test]
    fn schedules_can_go_past_midnight() {
        let settings = NightLight::default();
        assert!(is_scheduled(&settings, 23 * 60) && is_scheduled(&settings, 60));
        assert!(!is_scheduled(&settings, 12 * 60));
    }
}
