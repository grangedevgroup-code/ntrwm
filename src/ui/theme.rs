//! Colors and sizes of the light and dark looks.

/// An opaque color with the red, green and blue bytes in that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub u32);

impl Color {
    pub fn red(self) -> u8 {
        (self.0 >> 16) as u8
    }

    pub fn green(self) -> u8 {
        (self.0 >> 8) as u8
    }

    pub fn blue(self) -> u8 {
        self.0 as u8
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    #[default]
    Light,
    Dark,
}

impl ThemeKind {
    pub fn name(self) -> &'static str {
        match self {
            ThemeKind::Light => "light",
            ThemeKind::Dark => "dark",
        }
    }

    /// Returns the name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Light => "Classic Light",
            ThemeKind::Dark => "Midnight Blue",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "light" => Some(ThemeKind::Light),
            "dark" => Some(ThemeKind::Dark),
            _ => None,
        }
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            ThemeKind::Light => &LIGHT,
            ThemeKind::Dark => &DARK,
        }
    }
}

/// The colors one look is made of.
#[derive(Debug)]
pub struct Palette {
    /// Buttons, menus, window frames and the taskbar.
    pub face: Color,
    pub face_text: Color,
    pub disabled_text: Color,
    /// The four shades that make edges look raised or sunken.
    pub edge_highlight: Color,
    pub edge_light: Color,
    pub edge_shadow: Color,
    pub edge_dark: Color,
    pub active_title: Color,
    pub active_title_text: Color,
    pub inactive_title: Color,
    pub inactive_title_text: Color,
    /// Text boxes and lists.
    pub field: Color,
    pub field_text: Color,
    pub selection: Color,
    pub selection_text: Color,
    pub desktop: Color,
    pub desktop_text: Color,
    pub tooltip: Color,
    pub tooltip_text: Color,
}

static LIGHT: Palette = Palette {
    face: Color(0xC0C0C0),
    face_text: Color(0x000000),
    disabled_text: Color(0x808080),
    edge_highlight: Color(0xFFFFFF),
    edge_light: Color(0xDFDFDF),
    edge_shadow: Color(0x808080),
    edge_dark: Color(0x000000),
    active_title: Color(0x000080),
    active_title_text: Color(0xFFFFFF),
    inactive_title: Color(0x808080),
    inactive_title_text: Color(0xD6D6D6),
    field: Color(0xFFFFFF),
    field_text: Color(0x000000),
    selection: Color(0x000080),
    selection_text: Color(0xFFFFFF),
    desktop: Color(0x008080),
    desktop_text: Color(0xFFFFFF),
    tooltip: Color(0xFFFFE1),
    tooltip_text: Color(0x000000),
};

static DARK: Palette = Palette {
    face: Color(0x1F2024),
    face_text: Color(0xE8E8EA),
    disabled_text: Color(0x75767E),
    edge_highlight: Color(0x565862),
    edge_light: Color(0x34363D),
    edge_shadow: Color(0x101114),
    edge_dark: Color(0x000000),
    active_title: Color(0x10409C),
    active_title_text: Color(0xFFFFFF),
    inactive_title: Color(0x34363D),
    inactive_title_text: Color(0x9A9CA6),
    field: Color(0x0C0D0F),
    field_text: Color(0xE8E8EA),
    selection: Color(0x10409C),
    selection_text: Color(0xFFFFFF),
    desktop: Color(0x0A1733),
    desktop_text: Color(0xFFFFFF),
    tooltip: Color(0x2A2C33),
    tooltip_text: Color(0xE8E8EA),
};

/// Sizes in logical pixels, shared by every part of the desktop.
pub mod metrics {
    pub const FONT_PX: f32 = 13.0;
    pub const TITLE_BAR_PX: i32 = 22;
    pub const TITLE_BUTTON_WIDTH_PX: i32 = 18;
    pub const TITLE_BUTTON_HEIGHT_PX: i32 = 16;
    pub const FRAME_BORDER_PX: i32 = 4;
    pub const TASKBAR_PX: i32 = 34;
    pub const SMALL_ICON_PX: i32 = 16;
    pub const LARGE_ICON_PX: i32 = 32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brightness(color: Color) -> i32 {
        i32::from(color.red()) + i32::from(color.green()) + i32::from(color.blue())
    }

    #[test]
    fn text_stands_out_from_its_background_in_both_themes() {
        const READABLE_DIFFERENCE: i32 = 250;
        for palette in [&LIGHT, &DARK] {
            let pairs = [
                (palette.face, palette.face_text),
                (palette.field, palette.field_text),
                (palette.active_title, palette.active_title_text),
                (palette.selection, palette.selection_text),
                (palette.tooltip, palette.tooltip_text),
            ];
            for (background, text) in pairs {
                assert!((brightness(background) - brightness(text)).abs() > READABLE_DIFFERENCE);
            }
        }
    }

    #[test]
    fn theme_names_survive_saving_and_loading() {
        for kind in [ThemeKind::Light, ThemeKind::Dark] {
            assert_eq!(ThemeKind::from_name(kind.name()), Some(kind));
        }
        assert_eq!(ThemeKind::from_name("pink"), None);
    }
}
