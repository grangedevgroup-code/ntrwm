//! Moving and resizing windows with the pointer.

use smithay::{
    backend::input::InputTime,
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::{
    action::{SnapArea, WindowId},
    shell::pointer::Target,
    state::Rwm,
    ui::{
        canvas::Rect,
        frame::{FramePart, Sides},
    },
    windows::{Placement, snap_rect},
};

/// How far the pointer moves before a click becomes a drag.
const START_DISTANCE_PX: f64 = 4.0;
/// Length of the screen edges near a corner that snap to a quarter.
const CORNER_PX: i32 = 80;

#[derive(Clone, Debug)]
pub enum Drag {
    Move {
        id: WindowId,
        start: Point<f64, Logical>,
        /// From the content corner to the pointer. Known once the window really moves.
        offset: Option<Point<f64, Logical>>,
        snap: Option<Placement>,
    },
    Resize {
        id: WindowId,
        start: Point<f64, Logical>,
        content: Rect,
        sides: Sides,
    },
    /// A box on the desktop that selects the icons it touches.
    Select { start: Point<f64, Logical> },
    /// A pinned program carried along the taskbar to a new place.
    Pin {
        app: String,
        start: Point<f64, Logical>,
        has_moved: bool,
    },
}

impl Drag {
    fn window(&self) -> Option<WindowId> {
        match self {
            Drag::Move { id, .. } | Drag::Resize { id, .. } => Some(*id),
            Drag::Select { .. } | Drag::Pin { .. } => None,
        }
    }

    pub fn frame_part(&self) -> Option<FramePart> {
        match self {
            Drag::Move { .. } => Some(FramePart::Title),
            Drag::Resize { sides, .. } => Some(FramePart::Border(*sides)),
            Drag::Select { .. } | Drag::Pin { .. } => None,
        }
    }

    /// Returns whether the pointer has moved far enough from where the drag began.
    fn has_left(start: Point<f64, Logical>, pointer: Point<f64, Logical>) -> bool {
        (pointer.x - start.x).hypot(pointer.y - start.y) >= START_DISTANCE_PX
    }
}

/// Returns where a window goes when it is dropped with the pointer at a screen edge.
fn snap_at(pointer: Point<f64, Logical>, screen: Rect) -> Option<Placement> {
    let (x, y) = (pointer.x as i32 - screen.loc.x, pointer.y as i32 - screen.loc.y);
    let is_left = x <= 0;
    let is_right = x >= screen.size.w - 1;
    if !is_left && !is_right {
        return (y <= 0).then_some(Placement::Maximized);
    }
    let area = match (is_left, y < CORNER_PX, y >= screen.size.h - CORNER_PX) {
        (true, true, _) => SnapArea::TopLeft,
        (true, _, true) => SnapArea::BottomLeft,
        (true, _, _) => SnapArea::Left,
        (false, true, _) => SnapArea::TopRight,
        (false, _, true) => SnapArea::BottomRight,
        (false, _, _) => SnapArea::Right,
    };
    Some(Placement::Snapped(area))
}

impl Rwm {
    pub fn start_move(&mut self, id: WindowId) {
        let is_fullscreen = self
            .windows
            .get(id)
            .is_some_and(|managed| managed.placement == Placement::Fullscreen);
        if !is_fullscreen {
            self.input.drag = Some(Drag::Move {
                id,
                start: self.pointer.current_location(),
                offset: None,
                snap: None,
            });
        }
    }

    pub fn start_resize(&mut self, id: WindowId, sides: Sides) {
        let can_resize = self
            .windows
            .get(id)
            .is_some_and(|managed| managed.can_resize() && managed.placement == Placement::Normal);
        if can_resize && let Some(content) = self.content_rect(id) {
            self.input.drag = Some(Drag::Resize {
                id,
                start: self.pointer.current_location(),
                content,
                sides,
            });
        }
    }

    /// Starts a move that a program asked for, and takes the pointer away from it.
    pub fn start_client_move(&mut self, id: WindowId) {
        self.take_pointer_from_client();
        self.start_move(id);
    }

    pub fn start_client_resize(&mut self, id: WindowId, sides: Sides) {
        self.take_pointer_from_client();
        self.start_resize(id, sides);
    }

    fn take_pointer_from_client(&mut self) {
        let pointer = self.pointer.clone();
        pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), InputTime::now());
        self.send_pointer_motion(None, pointer.current_location(), InputTime::now());
        self.input.pressed = Some(Target::Nothing);
    }

    pub fn continue_drag(&mut self, pointer: Point<f64, Logical>) {
        match self.input.drag.clone() {
            None => {}
            Some(Drag::Select { start }) => {
                self.shell.desktop.stretch_box(start, pointer);
                self.shell.needs_update = true;
            }
            Some(Drag::Resize { id, start, content, sides }) => {
                self.resize_window(id, content, sides, (pointer - start).to_i32_round());
            }
            Some(Drag::Pin { app, start, has_moved }) => {
                if !has_moved && !Drag::has_left(start, pointer) {
                    return;
                }
                let target = match self.target_at(pointer) {
                    Target::Taskbar(part) => self.pinned_app_at(part),
                    _ => None,
                };
                if let Some(target) = target {
                    self.move_pin_onto(&app, &target);
                }
                self.input.drag = Some(Drag::Pin {
                    app,
                    start,
                    has_moved: true,
                });
            }
            Some(Drag::Move { id, start, offset, .. }) => {
                if offset.is_none() && !Drag::has_left(start, pointer) {
                    return;
                }
                if offset.is_none() {
                    self.detach_for_move(id, start);
                }
                let Some(content) = self.content_rect(id) else {
                    self.input.drag = None;
                    return;
                };
                let offset = offset.unwrap_or_else(|| start - content.loc.to_f64());
                self.place_window(id, (pointer - offset).to_i32_round());
                let snap = self.snap_under_pointer(id, pointer);
                self.input.drag = Some(Drag::Move {
                    id,
                    start,
                    offset: Some(offset),
                    snap,
                });
            }
        }
    }

    /// Finds the snap area at the pointer and outlines it.
    fn snap_under_pointer(&mut self, id: WindowId, pointer: Point<f64, Logical>) -> Option<Placement> {
        let can_snap = self.windows.get(id).is_some_and(|managed| managed.can_maximize());
        let output = self.active_output().filter(|_| can_snap)?;
        let snap = self.space.output_geometry(&output).and_then(|screen| snap_at(pointer, screen));
        let area = self.work_area(&output);
        let outline = match snap {
            Some(Placement::Snapped(snap)) => Some(snap_rect(area, snap)),
            Some(_) => Some(area),
            None => None,
        };
        self.shell.set_snap_outline(outline);
        snap
    }

    pub fn finish_drag(&mut self) {
        match self.input.drag.take() {
            Some(Drag::Move {
                id, snap: Some(placement), ..
            }) => self.set_placement(id, placement),
            Some(Drag::Resize { id, .. }) => self.finish_resize(id),
            Some(Drag::Select { .. }) => {
                self.shell.desktop.finish_box();
                self.shell.needs_update = true;
            }
            Some(Drag::Pin { has_moved: true, .. }) => self.save_config(),
            Some(Drag::Move { .. } | Drag::Pin { .. }) | None => {}
        }
        self.shell.set_snap_outline(None);
        self.queue_redraw_all();
    }

    pub fn cancel_drag(&mut self) {
        if let Some(Drag::Move { snap, .. }) = &mut self.input.drag {
            *snap = None;
        }
        if self.input.drag.is_some() {
            self.finish_drag();
        }
    }

    pub fn drag_window_gone(&mut self, id: WindowId) {
        if self.input.drag.as_ref().is_some_and(|drag| drag.window() == Some(id)) {
            self.input.drag = None;
            self.shell.set_snap_outline(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_edges_choose_the_snap_area() {
        let screen = Rect::new((100, 0).into(), (1000, 700).into());
        let at = |x: f64, y: f64| snap_at((x, y).into(), screen);
        assert_eq!(at(600.0, 0.0), Some(Placement::Maximized));
        assert_eq!(at(100.0, 350.0), Some(Placement::Snapped(SnapArea::Left)));
        assert_eq!(at(1099.0, 690.0), Some(Placement::Snapped(SnapArea::BottomRight)));
        assert_eq!(at(600.0, 350.0), None);
    }
}
