//! Settings saved in the user's configuration folder.

use std::{collections::BTreeMap, env, fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::clock;
use crate::ui::{
    taskbar::TaskbarSide,
    theme::{Look, Theme, ThemeKind},
};

const FOLDER_NAME: &str = "ntrwm";
const FILE_NAME: &str = "config.toml";
pub const MIN_SCALE: f64 = 0.5;
pub const MAX_SCALE: f64 = 4.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// One of classic, 7, 8, 10 and 11.
    pub look: String,
    /// Either light or dark.
    pub theme: String,
    /// One of bottom, top, left and right.
    pub taskbar_side: String,
    /// Path of a PNG or JPEG picture. Empty means a plain color.
    pub wallpaper: String,
    /// Command that opens a terminal. Empty means the first installed one.
    pub terminal: String,
    pub clock_24_hours: bool,
    /// Minutes without input before the screen turns off. Zero means never.
    pub screen_off_minutes: u32,
    pub lock_with_screen_off: bool,
    /// GitHub repository in the form owner/name that receives crash reports. Empty keeps reports on this computer.
    pub report_repository: String,
    /// Programs on the Start menu by the name of their desktop entry. Missing means a first selection.
    pub start_pins: Option<Vec<String>>,
    pub taskbar_pins: Option<Vec<String>>,
    pub desktop: DesktopSettings,
    pub keyboard: Keyboard,
    pub pointer: Pointer,
    pub night_light: NightLight,
    /// Display settings by connector name, such as eDP-1.
    pub displays: BTreeMap<String, Display>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keyboard {
    /// XKB layout names. Empty means the system default.
    pub layout: String,
    pub variant: String,
    pub options: String,
    pub repeat_delay_ms: i32,
    pub repeats_per_second: i32,
    pub num_lock: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pointer {
    /// From -1.0 for slow to 1.0 for fast.
    pub speed: f64,
    pub tap_to_click: bool,
    pub natural_scroll: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NightLight {
    pub is_on: bool,
    pub strength_percent: i32,
    pub follows_schedule: bool,
    pub starts_at: String,
    pub ends_at: String,
}

impl Default for NightLight {
    fn default() -> Self {
        Self {
            is_on: false,
            strength_percent: 50,
            follows_schedule: false,
            starts_at: "21:00".to_owned(),
            ends_at: "7:00".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    pub scale: Option<f64>,
    pub width_px: Option<i32>,
    pub height_px: Option<i32>,
    pub refresh_mhz: Option<i32>,
    pub x: Option<i32>,
    pub y: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopSettings {
    pub show_icons: bool,
    /// Shows the system monitor card in the top right corner.
    pub show_system_monitor: bool,
    pub icon_px: i32,
    /// One of name, size, type and date.
    pub sort_by: String,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            show_icons: true,
            show_system_monitor: true,
            icon_px: 40,
            sort_by: "name".to_owned(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            look: Look::default().name().to_owned(),
            theme: ThemeKind::default().name().to_owned(),
            taskbar_side: TaskbarSide::default().name().to_owned(),
            wallpaper: String::new(),
            terminal: String::new(),
            clock_24_hours: clock::locale_uses_24_hours(),
            screen_off_minutes: 10,
            lock_with_screen_off: true,
            report_repository: String::new(),
            start_pins: None,
            taskbar_pins: None,
            desktop: DesktopSettings::default(),
            keyboard: Keyboard::default(),
            pointer: Pointer::default(),
            night_light: NightLight::default(),
            displays: BTreeMap::new(),
        }
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            layout: String::new(),
            variant: String::new(),
            options: String::new(),
            repeat_delay_ms: 400,
            repeats_per_second: 30,
            num_lock: true,
        }
    }
}

impl Default for Pointer {
    fn default() -> Self {
        Self {
            speed: 0.0,
            tap_to_click: true,
            natural_scroll: false,
        }
    }
}

impl Config {
    /// Reads the saved settings. A broken file is kept but not used.
    pub fn load() -> Self {
        Self::read().unwrap_or_else(|error| {
            warn!(error, "Using the default settings");
            Self::default()
        })
    }

    /// Reads the saved settings or says what is wrong with the file. A missing file means defaults.
    pub fn read() -> Result<Self, String> {
        match fs::read_to_string(config_path()) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("The settings file could not be read.\n{error}")),
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|error| {
            let start = error.span().map_or(0, |span| span.start);
            let line = text.bytes().take(start).filter(|byte| *byte == b'\n').count() + 1;
            format!("Line {line} of the settings file has a mistake.\n{}", error.message())
        })
    }

    /// Writes to a second file first so a crash cannot leave half a file behind.
    pub fn save(&self) -> io::Result<()> {
        let path = config_path();
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let unfinished = path.with_extension("toml.new");
        fs::write(&unfinished, text)?;
        fs::rename(unfinished, path)
    }

    pub fn chosen_taskbar_side(&self) -> TaskbarSide {
        TaskbarSide::from_name(&self.taskbar_side).unwrap_or_default()
    }

    pub fn chosen_theme(&self) -> Theme {
        Theme {
            look: Look::from_name(&self.look).unwrap_or_default(),
            kind: ThemeKind::from_name(&self.theme).unwrap_or_default(),
        }
    }

    /// Returns the saved scale of a display, kept within usable limits.
    pub fn display_scale(&self, name: &str) -> Option<f64> {
        let scale = self.displays.get(name)?.scale?;
        scale.is_finite().then(|| scale.clamp(MIN_SCALE, MAX_SCALE))
    }
}

pub fn home_folder() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn config_folder() -> PathBuf {
    let chosen = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    chosen.unwrap_or_else(|| home_folder().join(".config"))
}

fn config_path() -> PathBuf {
    config_folder().join(FOLDER_NAME).join(FILE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_saving_and_loading() {
        let mut config = Config {
            theme: "light".into(),
            ..Config::default()
        };
        config.displays.insert(
            "eDP-1".into(),
            Display {
                scale: Some(1.25),
                ..Display::default()
            },
        );
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn missing_entries_use_defaults() {
        let config: Config = toml::from_str("theme = \"dark\"\n[pointer]\nspeed = 0.5").unwrap();
        assert_eq!(config.chosen_theme().kind, ThemeKind::Dark);
        assert!(config.pointer.tap_to_click);
    }

    #[test]
    fn mistakes_name_their_line() {
        let error = Config::parse("theme = \"dark\"\nlook = 10\n").unwrap_err();
        assert!(error.starts_with("Line 2 "), "{error}");
    }

    #[test]
    fn unusable_scales_are_limited() {
        let config: Config = toml::from_str("[displays.A]\nscale = 90.0\n[displays.B]\nscale = nan").unwrap();
        assert_eq!(config.display_scale("A"), Some(MAX_SCALE));
        assert_eq!(config.display_scale("B"), None);
    }
}
