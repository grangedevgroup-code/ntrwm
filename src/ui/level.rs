//! The bar that shows volume, microphone and brightness for a moment while they change.

use smithay::{reexports::calloop::RegistrationToken, utils::Point};

use super::{
    canvas::{Align, Canvas, Rect, TextStyle, scaled},
    panel::{Painter, Panel, Surface},
    theme::metrics,
};

const SIZE_PX: (i32, i32) = (300, 52);
const ABOVE_TASKBAR_PX: i32 = 28;
const TRACK_PX: i32 = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub icon: &'static str,
    pub percent: i32,
    /// Muted levels are drawn without color.
    pub is_off: bool,
}

pub struct LevelBar {
    pub panel: Panel<Level>,
    /// Hides the bar when it ends.
    pub timer: Option<RegistrationToken>,
}

impl Default for LevelBar {
    fn default() -> Self {
        Self {
            panel: Panel::new(Surface::Flyout),
            timer: None,
        }
    }
}

impl LevelBar {
    /// Shows a level centered above the taskbar.
    pub fn show(&mut self, painter: &Painter, level: Level, area: Rect, scale: f64) -> bool {
        let corner = (
            area.loc.x + (area.size.w - SIZE_PX.0) / 2,
            area.loc.y + area.size.h - SIZE_PX.1 - ABOVE_TASKBAR_PX,
        );
        let rect = Rect::new(corner.into(), SIZE_PX.into());
        self.panel.show(painter, rect, scale, level, |canvas, level| {
            canvas.flyout_panel(rect);
            let icon = painter
                .icons
                .built_in(level.icon, scaled(metrics::MEDIUM_ICON_PX, canvas.scale), canvas.palette.face_text);
            canvas.bitmap(&icon, rect.loc + Point::from((16, 14)));
            let track = Rect::new(rect.loc + Point::from((56, 23)), (178, TRACK_PX).into());
            draw_track(canvas, track, level.percent, level.is_off);
            let label = Rect::new(rect.loc + Point::from((240, 0)), (46, rect.size.h).into());
            let text = if level.is_off {
                "Off".to_owned()
            } else {
                format!("{}%", level.percent)
            };
            canvas.text(&text, label, TextStyle::new(canvas.palette.face_text).aligned(Align::Right));
        })
    }
}

/// Draws a bar that is filled up to a percentage.
pub fn draw_track(canvas: &mut Canvas, track: Rect, percent: i32, is_off: bool) {
    let palette = canvas.palette;
    let corner_px = if canvas.metrics.control_corner_px > 0 {
        track.size.h / 2
    } else {
        0
    };
    canvas.round_fill(track, corner_px, palette.edge_dark);
    let width = track.size.w * percent.clamp(0, 100) / 100;
    let color = if is_off { palette.disabled_text } else { palette.selection };
    canvas.round_fill(Rect::new(track.loc, (width, track.size.h).into()), corner_px, color);
}
