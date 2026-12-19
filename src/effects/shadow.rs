//! Soft shadows around windows and menus.

use std::rc::Rc;

use smithay::{
    backend::renderer::{
        element::{Element, Id, RenderElement},
        gles::{GlesError, GlesFrame},
        utils::CommitCounter,
    },
    utils::{Buffer, Physical, Point, Rectangle, Scale, user_data::UserDataMap},
};

use super::{
    BufferArea, GlesAccess,
    program::{Program, draw_rectangle, targets, with_corners},
};

const SHADER: &str = include_str!("shadow.frag");

/// How a shadow looks, in pixels of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowShape {
    pub radius_px: i32,
    /// Distance at which the shadow has faded away.
    pub reach_px: i32,
    /// Distance the shadow is moved down.
    pub drop_px: i32,
    /// Opacity next to the window, from 0 to 1.
    pub strength: f32,
}

pub struct ShadowElement {
    id: Id,
    window: Rectangle<i32, Physical>,
    shape: ShadowShape,
}

struct ShadowProgram(Option<Program>);

impl ShadowElement {
    /// The identifier has to stay the same for the same window.
    pub fn new(id: Id, window: Rectangle<i32, Physical>, shape: ShadowShape) -> Self {
        Self { id, window, shape }
    }

    fn draw_shadow(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let mut program = frame.egl_context().user_data().get::<Rc<ShadowProgram>>().cloned();
        if program.is_none() {
            let linked = Rc::new(ShadowProgram(frame.with_context(|gl| Program::link(gl, SHADER))?));
            frame.egl_context().user_data().insert_if_missing(|| linked.clone());
            program = Some(linked);
        }
        let Some(program) = program.as_ref().and_then(|program| program.0.as_ref()) else {
            return Ok(());
        };
        let shape = self.shape;
        // The middle is always behind the window, so it is left out.
        let hidden = Rectangle::new(
            self.window.loc + Point::from((shape.radius_px, shape.radius_px)),
            (
                (self.window.size.w - 2 * shape.radius_px).max(0),
                (self.window.size.h - 2 * shape.radius_px).max(0),
            )
                .into(),
        );
        let damaged = damage.iter().map(|part| Rectangle::new(dst.loc + part.loc, part.size));
        let targets = targets(frame, Rectangle::subtract_rects_many(damaged, [hidden]))?;
        let clip = BufferArea::find(frame, self.window)?.to_array();
        let moved = Rectangle::new(self.window.loc + Point::from((0, shape.drop_px)), self.window.size);
        let source = BufferArea::find(frame, moved)?.to_array();
        frame.with_context(|gl| {
            with_corners(gl, || {
                unsafe {
                    gl.UseProgram(program.id);
                    gl.Uniform4f(program.clip, clip[0], clip[1], clip[2], clip[3]);
                    gl.Uniform4f(program.source, source[0], source[1], source[2], source[3]);
                    gl.Uniform1f(program.radius, shape.radius_px as f32);
                    gl.Uniform1f(program.reach, shape.reach_px as f32);
                    gl.Uniform1f(program.strength, shape.strength);
                }
                for target in targets {
                    draw_rectangle(gl, program, target);
                }
            });
        })
    }
}

impl Element for ShadowElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        CommitCounter::default()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size((1.0, 1.0).into())
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        let margin = self.shape.reach_px + self.shape.drop_px;
        Rectangle::new(
            self.window.loc - Point::from((margin, margin)),
            (self.window.size.w + 2 * margin, self.window.size.h + 2 * margin).into(),
        )
    }
}

impl<R: GlesAccess> RenderElement<R> for ShadowElement {
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
        _cache: Option<&UserDataMap>,
    ) -> Result<(), R::Error> {
        self.draw_shadow(R::gles_frame(frame), dst, damage).map_err(R::wrap_error)
    }
}
