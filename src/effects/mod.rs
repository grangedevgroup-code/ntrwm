//! Drawing that only the graphics card can do fast enough.

pub mod blur;
mod program;
pub mod rounded;
pub mod shadow;

use smithay::{
    backend::{
        drm::DrmDeviceFd,
        renderer::{
            Renderer,
            gles::{GlesError, GlesFrame, GlesRenderer, ffi},
            multigpu::{self, MultiRenderer, gbm::GbmGlesBackend},
        },
    },
    utils::{Physical, Rectangle},
};

/// Renderers that draw with OpenGL in the end.
pub trait GlesAccess: Renderer {
    fn gles(&mut self) -> &mut GlesRenderer;
    fn gles_frame<'a, 'frame, 'buffer>(frame: &'a mut Self::Frame<'frame, 'buffer>) -> &'a mut GlesFrame<'frame, 'buffer>;
    fn wrap_error(error: GlesError) -> Self::Error;
}

impl GlesAccess for GlesRenderer {
    fn gles(&mut self) -> &mut GlesRenderer {
        self
    }

    fn gles_frame<'a, 'frame, 'buffer>(frame: &'a mut Self::Frame<'frame, 'buffer>) -> &'a mut GlesFrame<'frame, 'buffer> {
        frame
    }

    fn wrap_error(error: GlesError) -> Self::Error {
        error
    }
}

type CardBackend = GbmGlesBackend<GlesRenderer, DrmDeviceFd>;

impl GlesAccess for MultiRenderer<'_, '_, CardBackend, CardBackend> {
    fn gles(&mut self) -> &mut GlesRenderer {
        self.as_mut()
    }

    fn gles_frame<'a, 'frame, 'buffer>(frame: &'a mut Self::Frame<'frame, 'buffer>) -> &'a mut GlesFrame<'frame, 'buffer> {
        frame.as_mut()
    }

    fn wrap_error(error: GlesError) -> Self::Error {
        multigpu::Error::Render(error)
    }
}

/// An area of the framebuffer in its own pixels, where the first row may be at the bottom of the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BufferArea {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl BufferArea {
    /// Finds where a part of the screen is in the framebuffer.
    fn find(frame: &mut GlesFrame<'_, '_>, area: Rectangle<i32, Physical>) -> Result<Self, GlesError> {
        let mut viewport = [0; 4];
        frame.with_context(|gl| unsafe { gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr()) })?;
        let matrix = *frame.projection();
        let place = |x: i32, y: i32| {
            let (x, y) = (x as f32, y as f32);
            let across = matrix[0] * x + matrix[3] * y + matrix[6];
            let down = matrix[1] * x + matrix[4] * y + matrix[7];
            (
                viewport[0] as f32 + (across + 1.0) / 2.0 * viewport[2] as f32,
                viewport[1] as f32 + (down + 1.0) / 2.0 * viewport[3] as f32,
            )
        };
        let first = place(area.loc.x, area.loc.y);
        let last = place(area.loc.x + area.size.w, area.loc.y + area.size.h);
        Ok(Self {
            left: first.0.min(last.0).round(),
            top: first.1.min(last.1).round(),
            right: first.0.max(last.0).round(),
            bottom: first.1.max(last.1).round(),
        })
    }

    fn within(self, width: f32, height: f32) -> Self {
        Self {
            left: self.left.clamp(0.0, width),
            top: self.top.clamp(0.0, height),
            right: self.right.clamp(0.0, width),
            bottom: self.bottom.clamp(0.0, height),
        }
    }

    fn width(self) -> f32 {
        self.right - self.left
    }

    fn height(self) -> f32 {
        self.bottom - self.top
    }

    fn to_array(self) -> [f32; 4] {
        [self.left, self.top, self.right, self.bottom]
    }
}
