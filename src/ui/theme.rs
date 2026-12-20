//! Colors and sizes of every look, each in light and dark.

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

    pub fn darker(self) -> Self {
        let dim = |value: u8| u32::from(value) * 4 / 5;
        Self(dim(self.red()) << 16 | dim(self.green()) << 8 | dim(self.blue()))
    }
}

/// The generation of desktop the windows, taskbar and Start menu look like.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    Classic,
    Seven,
    Eight,
    #[default]
    Ten,
    Eleven,
    Cinnamon,
}

impl Look {
    pub const ALL: [Look; 6] = [Look::Classic, Look::Seven, Look::Eight, Look::Ten, Look::Eleven, Look::Cinnamon];

    pub fn name(self) -> &'static str {
        match self {
            Look::Classic => "classic",
            Look::Seven => "7",
            Look::Eight => "8",
            Look::Ten => "10",
            Look::Eleven => "11",
            Look::Cinnamon => "cinnamon",
        }
    }

    /// Returns the name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Look::Classic => "Classic 95 style",
            Look::Seven => "Windows 7 style",
            Look::Eight => "Windows 8 style",
            Look::Ten => "Windows 10 style",
            Look::Eleven => "Windows 11 style",
            Look::Cinnamon => "Cinnamon style",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|look| look.name() == name)
    }

    pub fn metrics(self) -> &'static Metrics {
        match self {
            Look::Classic => &CLASSIC_METRICS,
            Look::Seven => &SEVEN_METRICS,
            Look::Eight => &EIGHT_METRICS,
            Look::Ten => &TEN_METRICS,
            Look::Eleven => &ELEVEN_METRICS,
            Look::Cinnamon => &CINNAMON_METRICS,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    Light,
    #[default]
    Dark,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 2] = [ThemeKind::Light, ThemeKind::Dark];

    pub fn name(self) -> &'static str {
        match self {
            ThemeKind::Light => "light",
            ThemeKind::Dark => "dark",
        }
    }

    /// Returns the name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Light => "Light",
            ThemeKind::Dark => "Dark",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// A look in light or dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    pub look: Look,
    pub kind: ThemeKind,
}

impl Theme {
    pub fn metrics(self) -> &'static Metrics {
        self.look.metrics()
    }

    pub fn palette(self) -> &'static Palette {
        match (self.look, self.kind) {
            (Look::Classic, ThemeKind::Light) => &CLASSIC_LIGHT,
            (Look::Classic, ThemeKind::Dark) => &CLASSIC_DARK,
            (Look::Seven, ThemeKind::Light) => &SEVEN_LIGHT,
            (Look::Seven, ThemeKind::Dark) => &SEVEN_DARK,
            (Look::Eight, ThemeKind::Light) => &EIGHT_LIGHT,
            (Look::Eight, ThemeKind::Dark) => &EIGHT_DARK,
            (Look::Ten, ThemeKind::Light) => &TEN_LIGHT,
            (Look::Ten, ThemeKind::Dark) => &TEN_DARK,
            (Look::Eleven, ThemeKind::Light) => &ELEVEN_LIGHT,
            (Look::Eleven, ThemeKind::Dark) => &ELEVEN_DARK,
            (Look::Cinnamon, ThemeKind::Light) => &CINNAMON_LIGHT,
            (Look::Cinnamon, ThemeKind::Dark) => &CINNAMON_DARK,
        }
    }
}

/// A soft shadow in logical pixels, with its opacity from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub reach_px: i32,
    pub drop_px: i32,
    pub strength: f32,
}

/// Sizes in logical pixels that differ between looks.
#[derive(Debug, PartialEq)]
pub struct Metrics {
    pub title_bar_px: i32,
    pub border_px: i32,
    pub title_button_px: (i32, i32),
    /// Width of the close button, which is wider in some looks.
    pub close_button_px: i32,
    pub taskbar_px: i32,
    /// Width of a task button. Zero means it shows the title and shrinks to fit.
    pub task_px: i32,
    pub window_corner_px: i32,
    pub menu_corner_px: i32,
    pub control_corner_px: i32,
    pub menu_row_px: i32,
    pub font_px: f32,
    /// Opacity of surfaces, where 255 hides what is behind them.
    pub taskbar_opacity: u8,
    pub frame_opacity: u8,
    pub menu_opacity: u8,
    /// Opacity of the Start menu and the panels above the taskbar.
    pub flyout_opacity: u8,
    pub window_shadow: Option<Shadow>,
    pub menu_shadow: Option<Shadow>,
    pub has_centered_taskbar: bool,
    pub has_centered_title: bool,
}

const fn shadow(reach_px: i32, drop_px: i32, strength: f32) -> Option<Shadow> {
    Some(Shadow {
        reach_px,
        drop_px,
        strength,
    })
}

const CLASSIC_METRICS: Metrics = Metrics {
    title_bar_px: 22,
    border_px: 4,
    title_button_px: (18, 16),
    close_button_px: 18,
    taskbar_px: 34,
    task_px: 0,
    window_corner_px: 0,
    menu_corner_px: 0,
    control_corner_px: 0,
    menu_row_px: 22,
    font_px: 13.0,
    taskbar_opacity: 255,
    frame_opacity: 255,
    menu_opacity: 255,
    flyout_opacity: 255,
    window_shadow: None,
    menu_shadow: None,
    has_centered_taskbar: false,
    has_centered_title: false,
};
static SEVEN_METRICS: Metrics = Metrics {
    title_bar_px: 22,
    border_px: 8,
    title_button_px: (28, 19),
    close_button_px: 47,
    taskbar_px: 40,
    task_px: 62,
    window_corner_px: 7,
    menu_corner_px: 0,
    control_corner_px: 3,
    menu_row_px: 22,
    font_px: 12.0,
    taskbar_opacity: 150,
    frame_opacity: 150,
    flyout_opacity: 165,
    window_shadow: shadow(16, 3, 0.55),
    menu_shadow: shadow(5, 2, 0.4),
    ..CLASSIC_METRICS
};
static EIGHT_METRICS: Metrics = Metrics {
    title_bar_px: 23,
    border_px: 7,
    title_button_px: (28, 20),
    close_button_px: 45,
    taskbar_px: 40,
    task_px: 62,
    menu_row_px: 22,
    font_px: 12.0,
    taskbar_opacity: 215,
    has_centered_title: true,
    ..CLASSIC_METRICS
};
static TEN_METRICS: Metrics = Metrics {
    title_bar_px: 30,
    border_px: 1,
    title_button_px: (46, 30),
    close_button_px: 46,
    taskbar_px: 40,
    task_px: 48,
    menu_row_px: 24,
    font_px: 12.0,
    taskbar_opacity: 210,
    flyout_opacity: 215,
    window_shadow: shadow(18, 4, 0.4),
    menu_shadow: shadow(8, 3, 0.4),
    ..CLASSIC_METRICS
};
static ELEVEN_METRICS: Metrics = Metrics {
    title_bar_px: 32,
    border_px: 1,
    title_button_px: (46, 32),
    close_button_px: 46,
    taskbar_px: 48,
    task_px: 44,
    window_corner_px: 8,
    menu_corner_px: 8,
    control_corner_px: 4,
    menu_row_px: 32,
    font_px: 12.0,
    taskbar_opacity: 215,
    menu_opacity: 225,
    flyout_opacity: 225,
    window_shadow: shadow(28, 8, 0.4),
    menu_shadow: shadow(16, 5, 0.35),
    has_centered_taskbar: true,
    ..CLASSIC_METRICS
};
static CINNAMON_METRICS: Metrics = Metrics {
    title_bar_px: 36,
    border_px: 1,
    title_button_px: (24, 24),
    close_button_px: 24,
    taskbar_px: 40,
    task_px: 44,
    window_corner_px: 6,
    menu_corner_px: 6,
    control_corner_px: 4,
    menu_row_px: 28,
    font_px: 13.0,
    window_shadow: shadow(20, 5, 0.4),
    menu_shadow: shadow(10, 3, 0.35),
    has_centered_title: true,
    ..CLASSIC_METRICS
};

/// The colors one look is made of.
#[derive(Debug)]
pub struct Palette {
    /// Buttons, menus, window frames and dialogs.
    pub face: Color,
    pub face_text: Color,
    pub disabled_text: Color,
    /// The four shades that make classic edges look raised or sunken.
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
    /// Selected text, switches and sliders.
    pub selection: Color,
    pub selection_text: Color,
    /// The entry under the pointer in menus and panels.
    pub hover: Color,
    pub hover_text: Color,
    pub button: Color,
    pub outline: Color,
    pub taskbar: Color,
    pub taskbar_text: Color,
    pub desktop: Color,
    pub desktop_text: Color,
    pub tooltip: Color,
    pub tooltip_text: Color,
    pub menu: Color,
    pub menu_hover: Color,
    pub menu_outline: Color,
    /// The Start menu and the panels above the taskbar.
    pub flyout: Color,
    pub flyout_outline: Color,
    /// Tiles on the Start menu and buttons on the panels above the taskbar.
    pub tile: Color,
}

const WHITE: Color = Color(0xFFFFFF);
const BLACK: Color = Color(0x000000);

static CLASSIC_LIGHT: Palette = Palette {
    face: Color(0xC0C0C0),
    face_text: BLACK,
    disabled_text: Color(0x808080),
    edge_highlight: WHITE,
    edge_light: Color(0xDFDFDF),
    edge_shadow: Color(0x808080),
    edge_dark: BLACK,
    active_title: Color(0x000080),
    active_title_text: WHITE,
    inactive_title: Color(0x808080),
    inactive_title_text: Color(0xD6D6D6),
    field: WHITE,
    field_text: BLACK,
    selection: Color(0x000080),
    selection_text: WHITE,
    hover: Color(0x000080),
    hover_text: WHITE,
    button: Color(0xC0C0C0),
    outline: Color(0x808080),
    taskbar: Color(0xC0C0C0),
    taskbar_text: BLACK,
    desktop: Color(0x008080),
    desktop_text: WHITE,
    tooltip: Color(0xFFFFE1),
    tooltip_text: BLACK,
    menu: Color(0xC0C0C0),
    menu_hover: Color(0x000080),
    menu_outline: Color(0x808080),
    flyout: Color(0xC0C0C0),
    flyout_outline: Color(0x808080),
    tile: Color(0xDFDFDF),
};

static CLASSIC_DARK: Palette = Palette {
    face: Color(0x1F2024),
    face_text: Color(0xE8E8EA),
    disabled_text: Color(0x75767E),
    edge_highlight: Color(0x565862),
    edge_light: Color(0x34363D),
    edge_shadow: Color(0x101114),
    edge_dark: BLACK,
    active_title: Color(0x10409C),
    active_title_text: WHITE,
    inactive_title: Color(0x34363D),
    inactive_title_text: Color(0x9A9CA6),
    field: Color(0x0C0D0F),
    field_text: Color(0xE8E8EA),
    selection: Color(0x10409C),
    selection_text: WHITE,
    hover: Color(0x10409C),
    hover_text: WHITE,
    button: Color(0x1F2024),
    outline: Color(0x565862),
    taskbar: Color(0x1F2024),
    taskbar_text: Color(0xE8E8EA),
    desktop: BLACK,
    desktop_text: WHITE,
    tooltip: Color(0x2A2C33),
    tooltip_text: Color(0xE8E8EA),
    menu: Color(0x1F2024),
    menu_hover: Color(0x10409C),
    menu_outline: Color(0x565862),
    flyout: Color(0x1F2024),
    flyout_outline: Color(0x565862),
    tile: Color(0x34363D),
};

/// Colors the flat light looks share.
const FLAT_LIGHT: Palette = Palette {
    face: Color(0xF2F2F2),
    face_text: Color(0x1A1A1A),
    disabled_text: Color(0x8A8A8A),
    edge_highlight: Color(0xF2F2F2),
    edge_light: Color(0xE6E6E6),
    edge_shadow: Color(0xC8C8C8),
    edge_dark: Color(0xA0A0A0),
    active_title: WHITE,
    active_title_text: Color(0x1A1A1A),
    inactive_title: Color(0xF2F2F2),
    inactive_title_text: Color(0x8A8A8A),
    field: WHITE,
    field_text: Color(0x1A1A1A),
    selection: Color(0x0067C0),
    selection_text: WHITE,
    hover: Color(0xDADADA),
    hover_text: Color(0x1A1A1A),
    button: Color(0xE1E1E1),
    outline: Color(0xADADAD),
    taskbar: Color(0xE9E9E9),
    taskbar_text: Color(0x1A1A1A),
    desktop: BLACK,
    desktop_text: WHITE,
    tooltip: Color(0xF9F9F9),
    tooltip_text: Color(0x3C3C3C),
    menu: Color(0xEEEEEE),
    menu_hover: Color(0xFFFFFF),
    menu_outline: Color(0xA0A0A0),
    flyout: Color(0xE4E4E4),
    flyout_outline: Color(0xC6C6C6),
    tile: Color(0xF2F2F2),
};

/// Colors the flat dark looks share.
const FLAT_DARK: Palette = Palette {
    face: Color(0x202020),
    face_text: Color(0xF2F2F2),
    disabled_text: Color(0x7C7C7C),
    edge_highlight: Color(0x202020),
    edge_light: Color(0x2D2D2D),
    edge_shadow: Color(0x3D3D3D),
    edge_dark: Color(0x5A5A5A),
    active_title: BLACK,
    active_title_text: WHITE,
    inactive_title: Color(0x2B2B2B),
    inactive_title_text: Color(0x9A9A9A),
    field: Color(0x141414),
    field_text: Color(0xF2F2F2),
    selection: Color(0x0067C0),
    selection_text: WHITE,
    hover: Color(0x3A3A3A),
    hover_text: WHITE,
    button: Color(0x333333),
    outline: Color(0x5A5A5A),
    taskbar: Color(0x101010),
    taskbar_text: Color(0xF2F2F2),
    desktop: BLACK,
    desktop_text: WHITE,
    tooltip: Color(0x2B2B2B),
    tooltip_text: Color(0xF2F2F2),
    menu: Color(0x2B2B2B),
    menu_hover: Color(0x414141),
    menu_outline: Color(0x5C5C5C),
    flyout: Color(0x1F1F1F),
    flyout_outline: Color(0x3C3C3C),
    tile: Color(0x333333),
};

static SEVEN_LIGHT: Palette = Palette {
    face: Color(0xF0F0F0),
    active_title: Color(0xA9C6E4),
    active_title_text: BLACK,
    inactive_title: Color(0xC9D8E8),
    inactive_title_text: Color(0x404040),
    selection: Color(0x3399FF),
    selection_text: BLACK,
    hover: Color(0xD3E8FB),
    button: Color(0xEBEBEB),
    outline: Color(0x707070),
    taskbar: Color(0x28486B),
    taskbar_text: WHITE,
    tooltip: WHITE,
    tooltip_text: Color(0x4B4B4B),
    menu: Color(0xF1F1F1),
    menu_hover: Color(0xD6E6F7),
    menu_outline: Color(0x979797),
    flyout: Color(0x35577C),
    flyout_outline: Color(0x13263A),
    ..FLAT_LIGHT
};
static SEVEN_DARK: Palette = Palette {
    face: Color(0x1E2126),
    active_title: Color(0x16283E),
    inactive_title: Color(0x2A3340),
    inactive_title_text: Color(0xA9B2BE),
    selection: Color(0x2F7FC9),
    hover: Color(0x2B4867),
    button: Color(0x30353C),
    outline: Color(0x59636F),
    taskbar: Color(0x0B1522),
    menu: Color(0x23272D),
    menu_hover: Color(0x2B4867),
    menu_outline: Color(0x59636F),
    flyout: Color(0x12202F),
    flyout_outline: Color(0x3C4A5A),
    ..FLAT_DARK
};
static EIGHT_LIGHT: Palette = Palette {
    face: Color(0xF0F0F0),
    active_title: Color(0x6BADF6),
    active_title_text: BLACK,
    inactive_title: Color(0xEBEBEB),
    inactive_title_text: Color(0x404040),
    selection: Color(0x3399FF),
    selection_text: BLACK,
    hover: Color(0xD5E7F8),
    button: Color(0xE5E5E5),
    outline: Color(0xACACAC),
    taskbar: Color(0x2B5A8C),
    taskbar_text: WHITE,
    menu: Color(0xF0F0F0),
    menu_hover: Color(0xD1E2F2),
    flyout: Color(0xF0F0F0),
    ..FLAT_LIGHT
};
static EIGHT_DARK: Palette = Palette {
    active_title: Color(0x1B4F91),
    selection: Color(0x2672EC),
    hover: Color(0x2A3F5A),
    taskbar: Color(0x0B1B2E),
    menu_hover: Color(0x2A3F5A),
    ..FLAT_DARK
};
static TEN_LIGHT: Palette = Palette {
    selection: Color(0x0078D7),
    taskbar: Color(0xE6E6E6),
    ..FLAT_LIGHT
};
static TEN_DARK: Palette = Palette {
    selection: Color(0x0078D7),
    ..FLAT_DARK
};
static ELEVEN_LIGHT: Palette = Palette {
    face: Color(0xF3F3F3),
    edge_highlight: Color(0xF3F3F3),
    active_title: Color(0xF3F3F3),
    hover: Color(0xE9E9E9),
    button: Color(0xFDFDFD),
    outline: Color(0xD0D0D0),
    taskbar: Color(0xEEF2F8),
    menu: Color(0xF9F9F9),
    menu_hover: Color(0xECECEC),
    menu_outline: Color(0xD2D2D2),
    flyout: Color(0xF2F4F8),
    flyout_outline: Color(0xCBCDD1),
    tile: Color(0xFCFCFD),
    ..FLAT_LIGHT
};
static ELEVEN_DARK: Palette = Palette {
    face: Color(0x202020),
    active_title: Color(0x202020),
    inactive_title: Color(0x202020),
    selection: Color(0x4CC2FF),
    selection_text: BLACK,
    hover: Color(0x2D2D2D),
    button: Color(0x2D2D2D),
    outline: Color(0x454545),
    taskbar: Color(0x1C1C1C),
    tooltip: Color(0x2C2C2C),
    menu: Color(0x2C2C2C),
    menu_hover: Color(0x383838),
    menu_outline: Color(0x464646),
    flyout: Color(0x242424),
    flyout_outline: Color(0x464646),
    tile: Color(0x343434),
    ..FLAT_DARK
};

/// The Windows blue that marks the selection and the item under the pointer in the Cinnamon look.
const CINNAMON_ACCENT: Color = Color(0x0078D7);

static CINNAMON_LIGHT: Palette = Palette {
    face: Color(0xF0F0F0),
    face_text: Color(0x303030),
    active_title: Color(0xE8E8E8),
    active_title_text: Color(0x303030),
    inactive_title: Color(0xF0F0F0),
    selection: CINNAMON_ACCENT,
    selection_text: WHITE,
    hover: CINNAMON_ACCENT,
    hover_text: WHITE,
    button: Color(0xFAFAFA),
    outline: Color(0xC4C4C4),
    taskbar: Color(0xEDEDED),
    taskbar_text: Color(0x303030),
    menu: Color(0xFAFAFA),
    menu_hover: CINNAMON_ACCENT,
    menu_outline: Color(0xCFCFCF),
    flyout: Color(0xF7F7F7),
    flyout_outline: Color(0xCFCFCF),
    tile: Color(0xEBEBEB),
    ..FLAT_LIGHT
};
static CINNAMON_DARK: Palette = Palette {
    face: Color(0x353535),
    face_text: Color(0xE8E8E8),
    active_title: Color(0x2F2F2F),
    active_title_text: Color(0xDADADA),
    inactive_title: Color(0x353535),
    inactive_title_text: Color(0x8C8C8C),
    field: Color(0x2B2B2B),
    field_text: Color(0xE8E8E8),
    selection: CINNAMON_ACCENT,
    selection_text: WHITE,
    hover: CINNAMON_ACCENT,
    hover_text: WHITE,
    button: Color(0x444444),
    outline: Color(0x505050),
    taskbar: Color(0x2B2B2B),
    taskbar_text: Color(0xE8E8E8),
    tooltip: Color(0x2B2B2B),
    menu: Color(0x383838),
    menu_hover: CINNAMON_ACCENT,
    menu_outline: Color(0x262626),
    flyout: Color(0x353535),
    flyout_outline: Color(0x262626),
    tile: Color(0x404040),
    ..FLAT_DARK
};

/// Sizes in logical pixels that every look shares.
pub mod metrics {
    pub const SMALL_ICON_PX: i32 = 16;
    pub const MEDIUM_ICON_PX: i32 = 24;
    pub const LARGE_ICON_PX: i32 = 32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brightness(color: Color) -> i32 {
        i32::from(color.red()) + i32::from(color.green()) + i32::from(color.blue())
    }

    fn themes() -> impl Iterator<Item = Theme> {
        Look::ALL
            .into_iter()
            .flat_map(|look| ThemeKind::ALL.into_iter().map(move |kind| Theme { look, kind }))
    }

    #[test]
    fn text_stands_out_from_its_background_in_every_theme() {
        const READABLE_DIFFERENCE: i32 = 240;
        for theme in themes() {
            let palette = theme.palette();
            let pairs = [
                (palette.face, palette.face_text),
                (palette.field, palette.field_text),
                (palette.active_title, palette.active_title_text),
                (palette.selection, palette.selection_text),
                (palette.hover, palette.hover_text),
                (palette.menu, palette.face_text),
                (palette.menu_hover, palette.hover_text),
                (palette.button, palette.face_text),
                (palette.taskbar, palette.taskbar_text),
                (palette.tooltip, palette.tooltip_text),
            ];
            for (index, (background, text)) in pairs.into_iter().enumerate() {
                let difference = (brightness(background) - brightness(text)).abs();
                assert!(
                    difference > READABLE_DIFFERENCE,
                    "pair {index} of {theme:?} differs by {difference}"
                );
            }
        }
    }

    #[test]
    fn names_survive_saving_and_loading() {
        for theme in themes() {
            assert_eq!(ThemeKind::from_name(theme.kind.name()), Some(theme.kind));
            assert_eq!(Look::from_name(theme.look.name()), Some(theme.look));
        }
        assert_eq!(ThemeKind::from_name("pink"), None);
    }
}
