//! A vertical scroll bar for lists that show only part of their rows.

use smithay::utils::{Logical, Point};

use super::{
    canvas::{Canvas, Edge, Rect, inset},
    theme::{Color, Look},
};

/// Width of the boxed bars and of the newer bars under the pointer.
pub const WIDTH_PX: i32 = 16;
/// Width of the newer bars while the pointer is elsewhere.
const THIN_WIDTH_PX: i32 = 4;
const MIN_THUMB_PX: i32 = 20;
/// Space between the thin bar and the edge of the list.
const THIN_GAP_PX: i32 = 2;
/// Space around the thumb inside the wide bar.
const THUMB_INSET_PX: i32 = 4;
/// The arrow buttons take at most this share of a short bar.
const BUTTON_SHARE: i32 = 3;
const ELEVEN_CORNER_PX: i32 = 4;
const GRIP_LINES: i32 = 3;
const GRIP_LINE_WIDTH_PX: i32 = 7;
/// Distance from one grip line to the next, a line and a gap.
const GRIP_SPACING_PX: i32 = 2;
/// Room a thumb needs above and below its grip.
const GRIP_ROOM_PX: i32 = 20;
const THUMB_OPACITY: u8 = 110;
const HOT_THUMB_OPACITY: u8 = 200;
const HOT_TRACK_OPACITY: u8 = 235;

/// The part of a scroll bar under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollHit {
    Up,
    Down,
    PageUp,
    PageDown,
    /// The thumb and how far below its top it was grabbed.
    Thumb {
        grab_px: i32,
    },
}

/// A scroll bar along the right edge of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollBar {
    /// The whole bar with its arrow buttons.
    pub rect: Rect,
    first: usize,
    /// The largest first row, which shows the last row at the bottom.
    last_first: usize,
    shown: usize,
}

impl ScrollBar {
    /// Returns a bar for a list area, or None when every row fits.
    pub fn new(list: Rect, first: usize, last_first: usize, shown: usize) -> Option<Self> {
        if shown == 0 || last_first == 0 {
            return None;
        }
        let rect = Rect::new(
            (list.loc.x + list.size.w - WIDTH_PX, list.loc.y).into(),
            (WIDTH_PX, list.size.h).into(),
        );
        Some(Self {
            rect,
            first,
            last_first,
            shown,
        })
    }

    fn last_first(&self) -> usize {
        self.last_first
    }

    fn total(&self) -> usize {
        self.last_first + self.shown
    }

    fn button_px(&self) -> i32 {
        WIDTH_PX.min(self.rect.size.h / BUTTON_SHARE)
    }

    /// Returns the area the thumb moves in between the arrow buttons.
    fn track(&self) -> Rect {
        let button = self.button_px();
        Rect::new(
            self.rect.loc + Point::from((0, button)),
            (self.rect.size.w, self.rect.size.h - 2 * button).into(),
        )
    }

    fn up_button(&self) -> Rect {
        Rect::new(self.rect.loc, (self.rect.size.w, self.button_px()).into())
    }

    fn down_button(&self) -> Rect {
        let track = self.track();
        Rect::new(track.loc + Point::from((0, track.size.h)), self.up_button().size)
    }

    fn thumb_px(&self) -> i32 {
        let track = self.track().size.h;
        (track * self.shown as i32 / self.total() as i32).clamp(MIN_THUMB_PX.min(track), track)
    }

    pub fn thumb(&self) -> Rect {
        let track = self.track();
        let travel = track.size.h - self.thumb_px();
        let top = travel * self.first.min(self.last_first()) as i32 / self.last_first() as i32;
        Rect::new(track.loc + Point::from((0, top)), (track.size.w, self.thumb_px()).into())
    }

    pub fn hit(&self, position: Point<f64, Logical>) -> Option<ScrollHit> {
        if !self.rect.to_f64().contains(position) {
            return None;
        }
        let (track, thumb) = (self.track(), self.thumb());
        let y = position.y as i32;
        let hit = if y < track.loc.y {
            ScrollHit::Up
        } else if y >= track.loc.y + track.size.h {
            ScrollHit::Down
        } else if y < thumb.loc.y {
            ScrollHit::PageUp
        } else if y >= thumb.loc.y + thumb.size.h {
            ScrollHit::PageDown
        } else {
            ScrollHit::Thumb { grab_px: y - thumb.loc.y }
        };
        Some(hit)
    }

    /// Returns the first row that puts the top of the thumb closest to a height on the screen.
    pub fn first_for_thumb_at(&self, top_y: i32) -> usize {
        let track = self.track();
        let travel = track.size.h - self.thumb_px();
        if travel <= 0 {
            return 0;
        }
        let along = (top_y - track.loc.y).clamp(0, travel);
        (f64::from(along) * self.last_first() as f64 / f64::from(travel)).round() as usize
    }

    /// Returns how many rows a click above or below the thumb moves.
    pub fn page_rows(&self) -> i32 {
        self.shown.saturating_sub(1).max(1) as i32
    }

    /// Draws the bar the way the look draws it, wide while the pointer is on it.
    pub fn draw(&self, canvas: &mut Canvas, look: Look, is_hot: bool) {
        match look {
            Look::Classic | Look::Seven => self.draw_boxed(canvas, look),
            _ if is_hot => self.draw_wide(canvas, look),
            _ => self.draw_thin(canvas),
        }
    }

    /// Draws the bar with raised arrow buttons and a raised thumb.
    fn draw_boxed(&self, canvas: &mut Canvas, look: Look) {
        let palette = canvas.palette;
        if look == Look::Classic {
            canvas.checker(self.track(), palette.face, palette.edge_highlight);
        } else {
            canvas.fill(self.rect, palette.field);
            canvas.fill(Rect::new(self.rect.loc, (1, self.rect.size.h).into()), palette.outline);
        }
        for (button, points_up) in [(self.up_button(), true), (self.down_button(), false)] {
            canvas.panel(button, Edge::Raised);
            canvas.arrow_vertical(center(button), points_up, palette.face_text);
        }
        canvas.panel(self.thumb(), Edge::Raised);
        if look == Look::Seven {
            draw_grip(canvas, self.thumb(), palette.disabled_text);
        }
    }

    /// Draws the wide bar of the newer looks with arrows and a solid thumb.
    fn draw_wide(&self, canvas: &mut Canvas, look: Look) {
        let palette = canvas.palette;
        let corner_px = if look == Look::Eleven { ELEVEN_CORNER_PX } else { 0 };
        canvas.tint(self.rect, corner_px, palette.face, HOT_TRACK_OPACITY);
        canvas.arrow_vertical(center(self.up_button()), true, palette.disabled_text);
        canvas.arrow_vertical(center(self.down_button()), false, palette.disabled_text);
        canvas.tint(inset(self.thumb(), THUMB_INSET_PX), corner_px, palette.face_text, HOT_THUMB_OPACITY);
    }

    /// Draws the thin line the newer looks show while the pointer is elsewhere.
    fn draw_thin(&self, canvas: &mut Canvas) {
        let thumb = self.thumb();
        let line = Rect::new(
            (thumb.loc.x + thumb.size.w - THIN_WIDTH_PX - THIN_GAP_PX, thumb.loc.y).into(),
            (THIN_WIDTH_PX, thumb.size.h).into(),
        );
        canvas.tint(line, THIN_WIDTH_PX / 2, canvas.palette.face_text, THUMB_OPACITY);
    }
}

fn center(rect: Rect) -> Point<i32, Logical> {
    rect.loc + Point::from((rect.size.w / 2, rect.size.h / 2))
}

/// Draws the short lines in the middle of a Windows 7 thumb.
fn draw_grip(canvas: &mut Canvas, thumb: Rect, color: Color) {
    if thumb.size.h < GRIP_ROOM_PX {
        return;
    }
    let middle = center(thumb);
    for index in 0..GRIP_LINES {
        let y = middle.y - GRIP_LINES * GRIP_SPACING_PX / 2 + GRIP_SPACING_PX * index;
        let start = (middle.x - GRIP_LINE_WIDTH_PX / 2, y);
        canvas.fill(Rect::new(start.into(), (GRIP_LINE_WIDTH_PX, canvas.line_px()).into()), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(first: usize) -> ScrollBar {
        ScrollBar::new(Rect::from_size((200, 232).into()), first, 90, 10).unwrap()
    }

    #[test]
    fn no_bar_when_every_row_fits() {
        assert!(ScrollBar::new(Rect::from_size((200, 200).into()), 0, 0, 5).is_none());
    }

    #[test]
    fn the_thumb_moves_from_the_top_to_the_bottom_of_the_track() {
        assert_eq!(bar(0).thumb().loc.y, WIDTH_PX);
        let last = bar(90).thumb();
        assert_eq!(last.loc.y + last.size.h, 232 - WIDTH_PX);
    }

    #[test]
    fn dragging_the_thumb_to_a_height_picks_the_matching_row() {
        let bar = bar(0);
        assert_eq!(bar.first_for_thumb_at(0), 0);
        assert_eq!(bar.first_for_thumb_at(10_000), 90);
        let middle = bar.track().loc.y + (bar.track().size.h - bar.thumb_px()) / 2;
        assert_eq!(bar.first_for_thumb_at(middle), 45);
    }

    #[test]
    fn presses_find_arrows_track_and_thumb() {
        let bar = bar(45);
        let x = f64::from(bar.rect.loc.x + 4);
        assert_eq!(bar.hit((x, 2.0).into()), Some(ScrollHit::Up));
        assert_eq!(bar.hit((x, 230.0).into()), Some(ScrollHit::Down));
        assert_eq!(bar.hit((x, 20.0).into()), Some(ScrollHit::PageUp));
        assert_eq!(bar.hit((x, 210.0).into()), Some(ScrollHit::PageDown));
        let thumb = bar.thumb();
        let grabbed = bar.hit((x, f64::from(thumb.loc.y + 3)).into());
        assert_eq!(grabbed, Some(ScrollHit::Thumb { grab_px: 3 }));
        assert_eq!(bar.hit((5.0, 100.0).into()), None);
    }
}
