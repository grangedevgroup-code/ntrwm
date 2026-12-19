//! Small shader programs that fill rectangles.

use std::ffi::CStr;

use smithay::{
    backend::renderer::gles::{
        GlesError, GlesFrame,
        ffi::{self, Gles2},
    },
    utils::{Physical, Rectangle},
};

use super::BufferArea;

const VERTEX_SHADER: &str = include_str!("rectangle.vert");
const CORNERS: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];

/// A linked program. Settings a shader does not have are negative and ignored by OpenGL.
pub struct Program {
    pub id: u32,
    target: i32,
    pub step_size: i32,
    pub captured: i32,
    pub clip: i32,
    pub radius: i32,
    pub source: i32,
    pub reach: i32,
    pub strength: i32,
}

fn compile(gl: &Gles2, kind: u32, source: &str) -> Option<u32> {
    unsafe {
        let shader = gl.CreateShader(kind);
        let length = source.len() as i32;
        gl.ShaderSource(shader, 1, &source.as_ptr().cast(), &length);
        gl.CompileShader(shader);
        let mut is_compiled = 0;
        gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut is_compiled);
        (is_compiled != 0).then_some(shader)
    }
}

impl Program {
    pub fn link(gl: &Gles2, fragment: &str) -> Option<Self> {
        let vertex = compile(gl, ffi::VERTEX_SHADER, VERTEX_SHADER)?;
        let fragment = compile(gl, ffi::FRAGMENT_SHADER, fragment)?;
        unsafe {
            let id = gl.CreateProgram();
            gl.AttachShader(id, vertex);
            gl.AttachShader(id, fragment);
            gl.BindAttribLocation(id, 0, c"corner".as_ptr());
            gl.LinkProgram(id);
            gl.DeleteShader(vertex);
            gl.DeleteShader(fragment);
            let mut is_linked = 0;
            gl.GetProgramiv(id, ffi::LINK_STATUS, &mut is_linked);
            let uniform = |name: &CStr| gl.GetUniformLocation(id, name.as_ptr());
            (is_linked != 0).then(|| Self {
                id,
                target: uniform(c"target"),
                step_size: uniform(c"step_size"),
                captured: uniform(c"captured"),
                clip: uniform(c"clip"),
                radius: uniform(c"radius"),
                source: uniform(c"source"),
                reach: uniform(c"reach"),
                strength: uniform(c"strength"),
            })
        }
    }
}

/// Draws a rectangle with the program in use.
pub fn draw_rectangle(gl: &Gles2, program: &Program, target: [f32; 4]) {
    unsafe {
        gl.Uniform4f(program.target, target[0], target[1], target[2], target[3]);
        gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);
    }
}

/// Runs drawing commands with the corners of a rectangle as their input.
pub fn with_corners(gl: &Gles2, draw: impl FnOnce()) {
    unsafe {
        gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
        gl.EnableVertexAttribArray(0);
        gl.VertexAttribDivisor(0, 0);
        gl.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, 0, CORNERS.as_ptr().cast());
        draw();
        gl.DisableVertexAttribArray(0);
        gl.BindTexture(ffi::TEXTURE_2D, 0);
        gl.UseProgram(0);
    }
}

/// Converts parts of the screen to the positions shaders use, from -1 to 1.
pub fn targets(
    frame: &mut GlesFrame<'_, '_>,
    parts: impl IntoIterator<Item = Rectangle<i32, Physical>>,
) -> Result<Vec<[f32; 4]>, GlesError> {
    let mut viewport = [0; 4];
    frame.with_context(|gl| unsafe { gl.GetIntegerv(ffi::VIEWPORT, viewport.as_mut_ptr()) })?;
    let across = |x: f32| (x - viewport[0] as f32) / viewport[2] as f32 * 2.0 - 1.0;
    let down = |y: f32| (y - viewport[1] as f32) / viewport[3] as f32 * 2.0 - 1.0;
    let mut targets = Vec::new();
    for part in parts {
        let [left, top, right, bottom] = BufferArea::find(frame, part)?.to_array();
        targets.push([across(left), down(top), across(right), down(bottom)]);
    }
    Ok(targets)
}
