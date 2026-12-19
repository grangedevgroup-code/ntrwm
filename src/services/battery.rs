//! Charge of the laptop battery.

use std::{fs, path::Path};

const POWER_FOLDER: &str = "/sys/class/power_supply";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub is_charging: bool,
}

impl Battery {
    pub fn description(self) -> String {
        let state = if self.is_charging { "plugged in" } else { "on battery" };
        format!("{}%, {state}", self.percent)
    }
}

pub fn read() -> Option<Battery> {
    read_from(Path::new(POWER_FOLDER))
}

/// Returns the average of all batteries that power the computer itself.
fn read_from(folder: &Path) -> Option<Battery> {
    let mut percents: Vec<u32> = Vec::new();
    let mut is_charging = false;
    for entry in fs::read_dir(folder).ok()?.flatten() {
        let value = |name: &str| {
            fs::read_to_string(entry.path().join(name))
                .map(|text| text.trim().to_owned())
                .unwrap_or_default()
        };
        // Mice and headsets also report batteries, with this scope.
        if value("type") != "Battery" || value("scope") == "Device" {
            continue;
        }
        if let Ok(percent) = value("capacity").parse::<u32>() {
            percents.push(percent.min(100));
            is_charging |= matches!(value("status").as_str(), "Charging" | "Full" | "Not charging");
        }
    }
    let count = u32::try_from(percents.len()).ok().filter(|count| *count > 0)?;
    Some(Battery {
        percent: (percents.iter().sum::<u32>() / count) as u8,
        is_charging,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_batteries_of_other_devices() {
        let folder = std::env::temp_dir().join(format!("95rwm-battery-{}", std::process::id()));
        for (name, scope, capacity) in [("BAT0", "System", "80"), ("mouse", "Device", "5")] {
            fs::create_dir_all(folder.join(name)).unwrap();
            for (file, value) in [
                ("type", "Battery"),
                ("scope", scope),
                ("capacity", capacity),
                ("status", "Discharging"),
            ] {
                fs::write(folder.join(name).join(file), value).unwrap();
            }
        }
        let battery = read_from(&folder);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(
            battery,
            Some(Battery {
                percent: 80,
                is_charging: false
            })
        );
    }
}
