//! Arranges all windows at once.

use smithay::{
    output::Output,
    utils::{Point, Size},
};

use crate::{
    action::WindowId,
    state::Rwm,
    ui::{canvas::Rect, menu::keep_inside},
    windows::{ManagedWindow, Placement},
};

pub const CASCADE_STEP_PX: i32 = 26;
pub const CASCADE_STEPS: i32 = 8;
/// How much of a title bar always stays on screen.
const VISIBLE_TITLE_PX: i32 = 60;

impl Rwm {
    /// Hides every window, or brings back the ones that were hidden.
    pub fn toggle_show_desktop(&mut self) {
        let visible: Vec<_> = self
            .windows
            .recent()
            .filter(|window| !window.is_minimized)
            .map(|window| window.id)
            .collect();
        if visible.is_empty() {
            let hidden = std::mem::take(&mut self.windows.hidden_by_show_desktop);
            for id in hidden.into_iter().rev() {
                self.focus_window(Some(id));
            }
            return;
        }
        for id in &visible {
            self.minimize_window(*id);
        }
        self.windows.hidden_by_show_desktop = visible;
    }

    fn visible_on(&self, output: &Output) -> Vec<WindowId> {
        let is_there = |window: &&ManagedWindow| !window.is_minimized && self.output_of(window.id).as_ref() == Some(output);
        self.windows
            .recent()
            .filter(is_there)
            .filter(|window| window.can_resize())
            .map(|window| window.id)
            .collect()
    }

    pub fn cascade_windows(&mut self) {
        let Some(output) = self.active_output() else {
            return;
        };
        let area = self.work_area(&output);
        let size = Size::from((area.size.w * 2 / 3, area.size.h * 2 / 3));
        for (index, id) in self.visible_on(&output).into_iter().rev().enumerate() {
            let step = (index as i32 % CASCADE_STEPS) * CASCADE_STEP_PX;
            self.arrange_window(id, Rect::new(area.loc + Point::from((step, step)), size));
            self.focus_window(Some(id));
        }
    }

    pub fn tile_windows(&mut self) {
        let Some(output) = self.active_output() else {
            return;
        };
        let area = self.work_area(&output);
        let ids = self.visible_on(&output);
        for (id, rect) in ids.iter().zip(tiles(area, ids.len() as i32)) {
            self.arrange_window(*id, rect);
        }
    }

    fn arrange_window(&mut self, id: WindowId, frame: Rect) {
        self.set_placement(id, Placement::Normal);
        if let Some(managed) = self.windows.get(id) {
            let content = managed.extents(self.shell.painter.theme).within(frame);
            let size = managed.limit_size(content.size);
            self.configure_content(id, Rect::new(content.loc, size));
        }
    }

    /// Fits windows to the screens again after a screen changed.
    pub fn refit_windows(&mut self) {
        let ids: Vec<_> = self
            .windows
            .list
            .iter()
            .filter(|window| window.is_mapped)
            .map(|window| (window.id, window.placement))
            .collect();
        for (id, placement) in ids {
            if placement != Placement::Normal {
                self.set_placement(id, placement);
                continue;
            }
            let (Some(frame), Some(output)) = (self.frame_rect(id), self.output_of(id)) else {
                continue;
            };
            let area = self.work_area(&output);
            let reach = Rect::new(
                area.loc - Point::from((frame.size.w - VISIBLE_TITLE_PX, 0)),
                (
                    area.size.w + 2 * (frame.size.w - VISIBLE_TITLE_PX),
                    area.size.h + frame.size.h - VISIBLE_TITLE_PX,
                )
                    .into(),
            );
            let moved = keep_inside(frame, reach);
            if moved != frame
                && let Some(managed) = self.windows.get(id)
            {
                let content = managed.extents(self.shell.painter.theme).within(moved);
                self.place_window(id, content.loc);
            }
        }
    }
}

/// Splits an area into a grid with one tile per window.
fn tiles(area: Rect, count: i32) -> Vec<Rect> {
    if count == 0 {
        return Vec::new();
    }
    let columns = f64::from(count).sqrt().ceil() as i32;
    let rows = (count + columns - 1) / columns;
    let tile = |index: i32| {
        let row = index / columns;
        let in_row = if row == rows - 1 { count - row * columns } else { columns };
        let column = index % columns;
        let start = (area.size.w * column / in_row, area.size.h * row / rows);
        let end = (area.size.w * (column + 1) / in_row, area.size.h * (row + 1) / rows);
        Rect::new(area.loc + Point::from(start), (end.0 - start.0, end.1 - start.1).into())
    };
    (0..count).map(tile).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_whole_area_without_overlap() {
        let area = Rect::new((0, 0).into(), (1001, 701).into());
        for count in 1..12 {
            let tiles = tiles(area, count);
            let covered: i32 = tiles.iter().map(|tile| tile.size.w * tile.size.h).sum();
            assert_eq!(covered, 1001 * 701, "{count} windows");
        }
    }
}
