//! A blurred picture of whatever is behind glass.

use std::{cell::RefCell, rc::Rc};

use smithay::{
    backend::renderer::{
        element::{Element, Id, RenderElement},
        gles::{
            GlesError, GlesFrame,
            ffi::{self, Gles2},
        },
        utils::CommitCounter,
    },
    utils::{Buffer, Physical, Rectangle, Scale, user_data::UserDataMap},
};
use tracing::warn;

use super::{
    BufferArea, GlesAccess,
    program::{Program, draw_rectangle, targets, with_corners},
};

const SHRINK_SHADER: &str = include_str!("blur_shrink.frag");
const GROW_SHADER: &str = include_str!("blur_grow.frag");
const SHOW_SHADER: &str = include_str!("blur_show.frag");
/// Each picture has half the size of the one before it, and the first has half the size of the screen.
const LEVEL_COUNT: usize = 4;
const WHOLE_TARGET: [f32; 4] = [-1.0, -1.0, 1.0, 1.0];

struct Programs {
    shrink: Program,
    grow: Program,
    show: Program,
}

#[derive(Debug)]
struct Level {
    texture: u32,
    framebuffer: u32,
    width: i32,
    height: i32,
}

/// The pictures of one piece of glass, from large to small.
#[derive(Debug)]
struct Levels {
    list: Vec<Level>,
    captured: BufferArea,
}

/// Everything the effect keeps for one graphics card.
struct Blur {
    /// Missing when the graphics driver is too old.
    programs: Option<Programs>,
    /// Pictures stay here until the glass that uses them is gone, because deleting them needs the graphics card.
    live: RefCell<Vec<Rc<Levels>>>,
}

type Cache = RefCell<Option<Rc<Levels>>>;

impl Blur {
    fn new(gl: &Gles2) -> Self {
        let programs = gl.BlitFramebuffer.is_loaded().then(|| {
            Some(Programs {
                shrink: Program::link(gl, SHRINK_SHADER)?,
                grow: Program::link(gl, GROW_SHADER)?,
                show: Program::link(gl, SHOW_SHADER)?,
            })
        });
        let programs = programs.flatten();
        if programs.is_none() {
            warn!("This graphics driver cannot blur what is behind glass");
        }
        Self {
            programs,
            live: RefCell::default(),
        }
    }

    /// Deletes the pictures nothing uses anymore.
    fn clean_up(&self, gl: &Gles2) {
        self.live.borrow_mut().retain(|levels| {
            let is_used = Rc::strong_count(levels) > 1;
            if !is_used {
                for level in &levels.list {
                    unsafe {
                        gl.DeleteFramebuffers(1, &level.framebuffer);
                        gl.DeleteTextures(1, &level.texture);
                    }
                }
            }
            is_used
        });
    }
}

impl Level {
    fn new(gl: &Gles2, width: i32, height: i32) -> Self {
        let (mut texture, mut framebuffer) = (0, 0);
        unsafe {
            gl.GenTextures(1, &mut texture);
            gl.BindTexture(ffi::TEXTURE_2D, texture);
            for (setting, value) in [
                (ffi::TEXTURE_MIN_FILTER, ffi::LINEAR),
                (ffi::TEXTURE_MAG_FILTER, ffi::LINEAR),
                (ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE),
                (ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE),
            ] {
                gl.TexParameteri(ffi::TEXTURE_2D, setting, value as i32);
            }
            gl.TexImage2D(
                ffi::TEXTURE_2D,
                0,
                ffi::RGBA8 as i32,
                width,
                height,
                0,
                ffi::RGBA,
                ffi::UNSIGNED_BYTE,
                std::ptr::null(),
            );
            gl.GenFramebuffers(1, &mut framebuffer);
            gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, framebuffer);
            gl.FramebufferTexture2D(ffi::DRAW_FRAMEBUFFER, ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D, texture, 0);
        }
        Self {
            texture,
            framebuffer,
            width,
            height,
        }
    }
}

/// The settings of the graphics card that blurring changes and puts back.
struct SavedState {
    draw_framebuffer: i32,
    read_framebuffer: i32,
    viewport: [i32; 4],
    has_scissor: bool,
    has_blend: bool,
}

impl SavedState {
    fn take(gl: &Gles2) -> Self {
        let mut state = Self {
            draw_framebuffer: 0,
            read_framebuffer: 0,
            viewport: [0; 4],
            has_scissor: false,
            has_blend: false,
        };
        unsafe {
            gl.GetIntegerv(ffi::DRAW_FRAMEBUFFER_BINDING, &mut state.draw_framebuffer);
            gl.GetIntegerv(ffi::READ_FRAMEBUFFER_BINDING, &mut state.read_framebuffer);
            gl.GetIntegerv(ffi::VIEWPORT, state.viewport.as_mut_ptr());
            state.has_scissor = gl.IsEnabled(ffi::SCISSOR_TEST) != 0;
            state.has_blend = gl.IsEnabled(ffi::BLEND) != 0;
        }
        state
    }

    fn restore(self, gl: &Gles2) {
        let [x, y, width, height] = self.viewport;
        unsafe {
            gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, self.draw_framebuffer as u32);
            gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, self.read_framebuffer as u32);
            gl.Viewport(x, y, width, height);
            if self.has_scissor {
                gl.Enable(ffi::SCISSOR_TEST);
            }
            if self.has_blend {
                gl.Enable(ffi::BLEND);
            }
        }
    }
}

fn pass(gl: &Gles2, program: &Program, from: &Level, to: &Level) {
    unsafe {
        gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, to.framebuffer);
        gl.Viewport(0, 0, to.width, to.height);
        gl.BindTexture(ffi::TEXTURE_2D, from.texture);
        gl.UseProgram(program.id);
        gl.Uniform2f(program.step_size, 0.5 / from.width as f32, 0.5 / from.height as f32);
    }
    draw_rectangle(gl, program, WHOLE_TARGET);
}

/// Copies an area of the screen and blurs it.
fn capture(gl: &Gles2, blur: &Blur, programs: &Programs, area: BufferArea, old: Option<Rc<Levels>>) -> Option<Rc<Levels>> {
    let saved = SavedState::take(gl);
    let captured = area.within(
        (saved.viewport[0] + saved.viewport[2]) as f32,
        (saved.viewport[1] + saved.viewport[3]) as f32,
    );
    let (width, height) = (captured.width() as i32, captured.height() as i32);
    if width < 2 || height < 2 {
        return None;
    }
    unsafe {
        gl.Disable(ffi::SCISSOR_TEST);
        gl.Disable(ffi::BLEND);
        gl.ActiveTexture(ffi::TEXTURE0);
    }
    let levels = old.filter(|old| old.captured == captured).unwrap_or_else(|| {
        let size = |length: i32, level: usize| (length >> (level + 1)).max(1);
        let list = (0..LEVEL_COUNT).map(|level| Level::new(gl, size(width, level), size(height, level)));
        let levels = Rc::new(Levels {
            list: list.collect(),
            captured,
        });
        blur.live.borrow_mut().push(levels.clone());
        levels
    });
    let first = &levels.list[0];
    unsafe {
        gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, saved.draw_framebuffer as u32);
        gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, first.framebuffer);
        gl.BlitFramebuffer(
            captured.left as i32,
            captured.top as i32,
            captured.right as i32,
            captured.bottom as i32,
            0,
            0,
            first.width,
            first.height,
            ffi::COLOR_BUFFER_BIT,
            ffi::LINEAR,
        );
    }
    with_corners(gl, || {
        for pair in levels.list.windows(2) {
            pass(gl, &programs.shrink, &pair[0], &pair[1]);
        }
        for pair in levels.list.windows(2).rev() {
            pass(gl, &programs.grow, &pair[1], &pair[0]);
        }
    });
    saved.restore(gl);
    Some(levels)
}

/// Shows what is behind an area with soft edges and no detail.
pub struct BlurElement {
    id: Id,
    area: Rectangle<i32, Physical>,
    /// The shape with round corners that the area is a part of.
    shape: Rectangle<i32, Physical>,
    radius_px: i32,
}

impl BlurElement {
    /// The identifier has to stay the same for the same piece of glass.
    pub fn new(id: Id, area: Rectangle<i32, Physical>, shape: Rectangle<i32, Physical>, radius_px: i32) -> Self {
        Self {
            id,
            area,
            shape,
            radius_px,
        }
    }

    fn draw_blurred(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        levels: &Levels,
    ) -> Result<(), GlesError> {
        let clip = BufferArea::find(frame, self.shape)?.to_array();
        let parts = damage.iter().map(|part| Rectangle::new(dst.loc + part.loc, part.size));
        let targets = targets(frame, parts)?;
        let blur = frame.egl_context().user_data().get::<Rc<Blur>>().cloned();
        let Some(blur) = blur else {
            return Ok(());
        };
        frame.with_context(|gl| {
            let Some(programs) = &blur.programs else {
                return;
            };
            let program = &programs.show;
            let captured = levels.captured.to_array();
            with_corners(gl, || {
                unsafe {
                    gl.ActiveTexture(ffi::TEXTURE0);
                    gl.BindTexture(ffi::TEXTURE_2D, levels.list[0].texture);
                    gl.UseProgram(program.id);
                    gl.Uniform4f(program.captured, captured[0], captured[1], captured[2], captured[3]);
                    gl.Uniform4f(program.clip, clip[0], clip[1], clip[2], clip[3]);
                    gl.Uniform1f(program.radius, self.radius_px as f32);
                }
                for target in targets {
                    draw_rectangle(gl, program, target);
                }
            });
        })
    }

    fn capture_blurred(&self, frame: &mut GlesFrame<'_, '_>, dst: Rectangle<i32, Physical>, cache: &Cache) -> Result<(), GlesError> {
        let area = BufferArea::find(frame, dst)?;
        let mut blur = frame.egl_context().user_data().get::<Rc<Blur>>().cloned();
        if blur.is_none() {
            let created = Rc::new(frame.with_context(Blur::new)?);
            frame.egl_context().user_data().insert_if_missing(|| created.clone());
            blur = Some(created);
        }
        let Some(blur) = blur else {
            return Ok(());
        };
        frame.with_context(|gl| {
            let old = cache.borrow_mut().take();
            let levels = blur.programs.as_ref().and_then(|programs| capture(gl, &blur, programs, area, old));
            *cache.borrow_mut() = levels;
            blur.clean_up(gl);
        })
    }
}

impl Element for BlurElement {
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
        self.area
    }

    fn is_framebuffer_effect(&self) -> bool {
        true
    }
}

impl<R: GlesAccess> RenderElement<R> for BlurElement {
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
        cache: Option<&UserDataMap>,
    ) -> Result<(), R::Error> {
        let levels = cache
            .and_then(|cache| cache.get::<Cache>())
            .and_then(|cache| cache.borrow().clone());
        let Some(levels) = levels else {
            return Ok(());
        };
        self.draw_blurred(R::gles_frame(frame), dst, damage, &levels).map_err(R::wrap_error)
    }

    fn capture_framebuffer(
        &self,
        frame: &mut R::Frame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        cache: &UserDataMap,
    ) -> Result<(), R::Error> {
        cache.insert_if_missing(Cache::default);
        let Some(cache) = cache.get::<Cache>() else {
            return Ok(());
        };
        self.capture_blurred(R::gles_frame(frame), dst, cache).map_err(R::wrap_error)
    }
}
