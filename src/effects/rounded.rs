//! Window contents with round corners.

use smithay::{
    backend::renderer::{
        ImportAll, Renderer,
        element::{Element, Id, Kind, RenderElement, UnderlyingStorage, surface::WaylandSurfaceRenderElement},
        gles::{GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType},
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    utils::{Buffer, Physical, Rectangle, Scale, Transform, user_data::UserDataMap},
};
use tracing::warn;

use super::{BufferArea, GlesAccess};

const SHADER: &str = include_str!("rounded.frag");

struct Program(Option<GlesTexProgram>);

/// Returns the shader that cuts corners. It is compiled once for each graphics card.
fn program(renderer: &mut GlesRenderer) -> Option<GlesTexProgram> {
    if let Some(program) = renderer.egl_context().user_data().get::<Program>() {
        return program.0.clone();
    }
    let uniforms = [
        UniformName::new("clip", UniformType::_4f),
        UniformName::new("radius", UniformType::_1f),
    ];
    let program = renderer
        .compile_custom_texture_shader(SHADER, &uniforms)
        .inspect_err(|error| warn!(%error, "Windows will have square corners"))
        .ok();
    let data = renderer.egl_context().user_data();
    data.insert_if_missing(|| Program(program.clone()));
    program
}

/// The shape a window is cut to.
#[derive(Clone)]
pub struct Clip {
    program: GlesTexProgram,
    area: Rectangle<i32, Physical>,
    radius_px: i32,
}

impl Clip {
    pub fn new<R: GlesAccess>(renderer: &mut R, area: Rectangle<i32, Physical>, radius_px: i32) -> Option<Self> {
        let program = (radius_px > 0).then(|| program(renderer.gles())).flatten()?;
        Some(Self { program, area, radius_px })
    }

    fn corners(&self) -> [Rectangle<i32, Physical>; 4] {
        let Rectangle { loc, size } = self.area;
        let radius = self.radius_px;
        let corner = |x: i32, y: i32| Rectangle::new((x, y).into(), (radius, radius).into());
        let (right, bottom) = (loc.x + size.w - radius, loc.y + size.h - radius);
        [
            corner(loc.x, loc.y),
            corner(right, loc.y),
            corner(loc.x, bottom),
            corner(right, bottom),
        ]
    }
}

pub struct RoundedSurface<R: Renderer> {
    surface: WaylandSurfaceRenderElement<R>,
    clip: Clip,
}

impl<R: Renderer> RoundedSurface<R> {
    pub fn new(surface: WaylandSurfaceRenderElement<R>, clip: Clip) -> Self {
        Self { surface, clip }
    }
}

impl<R: Renderer + ImportAll> Element for RoundedSurface<R> {
    fn id(&self) -> &Id {
        self.surface.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.surface.current_commit()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.surface.src()
    }

    fn transform(&self) -> Transform {
        self.surface.transform()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.surface.geometry(scale)
    }

    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.surface.damage_since(scale, commit)
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        let origin = self.geometry(scale).loc;
        let corners = self.clip.corners().map(|corner| Rectangle::new(corner.loc - origin, corner.size));
        Rectangle::subtract_rects_many(self.surface.opaque_regions(scale), corners)
            .into_iter()
            .collect()
    }

    fn alpha(&self) -> f32 {
        self.surface.alpha()
    }

    fn kind(&self) -> Kind {
        self.surface.kind()
    }
}

impl<R> RenderElement<R> for RoundedSurface<R>
where
    R: ImportAll + GlesAccess,
    R::TextureId: 'static,
{
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        cache: Option<&UserDataMap>,
    ) -> Result<(), R::Error> {
        let area = BufferArea::find(R::gles_frame(frame), self.clip.area).map_err(R::wrap_error)?;
        let [left, top, right, bottom] = area.to_array();
        let uniforms = vec![
            Uniform::new("clip", (left, top, right, bottom)),
            Uniform::new("radius", self.clip.radius_px as f32),
        ];
        R::gles_frame(frame).override_default_tex_program(self.clip.program.clone(), uniforms);
        let drawn = self.surface.draw(frame, src, dst, damage, opaque_regions, cache);
        R::gles_frame(frame).clear_tex_program_override();
        drawn
    }

    fn underlying_storage(&self, _renderer: &mut R) -> Option<UnderlyingStorage<'_>> {
        None
    }
}
