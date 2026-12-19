//! Settings saved in the user's configuration folder.

use std::{collections::BTreeMap, env, fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::ui::theme::ThemeKind;

const FOLDER_NAME: &str = "ntrwm";
const FILE_NAME: &str = "config.toml";
const MIN_SCALE: f64 = 0.5;
const MAX_SCALE: f64 = 4.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Either light or dark.
    pub theme: String,
    /// Path of a PNG or JPEG picture. Empty means a plain color.
    pub wallpaper: String,
    /// Command that opens a terminal. Empty means the first installed one.
    pub terminal: String,
    pub clock_24_hours: bool,
    /// Minutes without input before the screen turns off. Zero means never.
    pub screen_off_minutes: u32,
    pub lock_with_screen_off: bool,
    pub keyboard: Keyboard,
    pub pointer: Pointer,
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

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Light.name().to_owned(),
            wallpaper: String::new(),
            terminal: String::new(),
            clock_24_hours: false,
            screen_off_minutes: 10,
            lock_with_screen_off: true,
            keyboard: Keyboard::default(),
            pointer: Pointer::default(),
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
    /// Reads the saved settings. A missing file means defaults, and a broken one is kept but not used.
    pub fn load() -> Self {
        let path = config_path();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                warn!(?path, %error, "Could not read the settings, using defaults");
                return Self::default();
            }
        };
        toml::from_str(&text).unwrap_or_else(|error| {
            warn!(?path, %error, "The settings file has a mistake, using defaults until it is fixed");
            Self::default()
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

    pub fn theme_kind(&self) -> ThemeKind {
        ThemeKind::from_name(&self.theme).unwrap_or_default()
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
            theme: "dark".into(),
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
        assert_eq!(config.theme_kind(), ThemeKind::Dark);
        assert!(config.pointer.tap_to_click);
    }

    #[test]
    fn unusable_scales_are_limited() {
        let config: Config = toml::from_str("[displays.A]\nscale = 90.0\n[displays.B]\nscale = nan").unwrap();
        assert_eq!(config.display_scale("A"), Some(MAX_SCALE));
        assert_eq!(config.display_scale("B"), None);
    }
}
