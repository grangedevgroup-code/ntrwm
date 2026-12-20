//! Screenshots and screen sharing.

use std::{fs, io, path::PathBuf, time::SystemTime};

use smithay::{
    backend::{
        allocator::{Fourcc, Modifier},
        drm::DrmNode,
        renderer::{
            Bind, Blit, Color32F, ExportMem, Offscreen, TextureFilter,
            damage::OutputDamageTracker,
            gles::{GlesRenderbuffer, GlesRenderer},
        },
    },
    output::{Output, WeakOutput},
    reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm::Format},
    utils::{Buffer, Physical, Rectangle, Size, Transform},
    wayland::{
        dmabuf::get_dmabuf,
        foreign_toplevel_list::ForeignToplevelHandle,
        image_capture_source::{
            ImageCaptureSource, ImageCaptureSourceHandler, OutputCaptureSourceHandler, OutputCaptureSourceState,
            ToplevelCaptureSourceHandler, ToplevelCaptureSourceState,
        },
        image_copy_capture::{
            BufferConstraints, CaptureFailureReason, DmabufConstraints, Frame, ImageCopyCaptureHandler, ImageCopyCaptureState, Session,
            SessionRef,
        },
        shm::with_buffer_contents_mut,
    },
};
use tracing::{debug, warn};

use crate::services::{ServiceEvent, send};
use crate::{action::WindowId, config::home_folder, state::Rwm, ui::canvas::BYTES_PER_PIXEL};

/// Pixel formats a graphics card can draw, each with its memory layouts.
pub type GpuFormats = Vec<(Fourcc, Vec<Modifier>)>;
type CaptureError = Box<dyn std::error::Error>;

/// Why a frame could not be captured.
pub(crate) enum CaptureFailure {
    /// The window changed size, so the program needs a new buffer.
    Resized,
    /// The window closed.
    Gone,
    Other(CaptureError),
}

impl From<CaptureError> for CaptureFailure {
    fn from(error: CaptureError) -> Self {
        Self::Other(error)
    }
}

impl From<&str> for CaptureFailure {
    fn from(error: &str) -> Self {
        Self::Other(error.into())
    }
}

/// What a program captures, kept in the user data of its capture source.
#[derive(Clone)]
pub enum CaptureTarget {
    Screen(WeakOutput),
    Window(WindowId),
}

struct Request {
    target: CaptureTarget,
    session: SessionRef,
    frame: Frame,
    /// The first frame is taken at once. Later ones wait until the screen changes.
    is_first: bool,
}

#[derive(Default)]
pub struct Captures {
    sessions: Vec<Session>,
    seen: Vec<SessionRef>,
    requests: Vec<Request>,
    /// Graphics card and formats for sharing frames without copying them.
    pub gpu: Option<(DrmNode, GpuFormats)>,
}

impl Rwm {
    /// Answers the requests for a screen, and for the windows on it, after it was drawn.
    pub fn complete_captures(&mut self, output: &Output, has_changed: bool) {
        let requests = std::mem::take(&mut self.captures.requests);
        let (due, waiting): (Vec<_>, Vec<_>) = requests
            .into_iter()
            .partition(|request| self.is_capture_due(request, output, has_changed));
        self.captures.requests = waiting;
        for request in due {
            let with_cursor = request.session.draw_cursor();
            let buffer = request.frame.buffer();
            let result = match &request.target {
                CaptureTarget::Screen(_) => self.draw_to_buffer(output, None, &buffer, with_cursor),
                CaptureTarget::Window(id) => self.draw_window_to_buffer(*id, &request.session, &buffer),
            };
            match result {
                Ok(()) => request.frame.success(Transform::Normal, None, self.now()),
                Err(CaptureFailure::Resized) => request.frame.fail(CaptureFailureReason::BufferConstraints),
                Err(CaptureFailure::Gone) => request.frame.fail(CaptureFailureReason::Stopped),
                Err(CaptureFailure::Other(error)) => {
                    warn!(%error, "Could not capture the screen");
                    request.frame.fail(CaptureFailureReason::Unknown);
                }
            }
        }
        self.complete_screencopies(output, has_changed);
    }

    fn is_capture_due(&self, request: &Request, output: &Output, has_changed: bool) -> bool {
        let is_fresh = has_changed || request.is_first;
        match &request.target {
            CaptureTarget::Screen(screen) => screen.upgrade().as_ref() == Some(output) && is_fresh,
            CaptureTarget::Window(id) => match self.windows.get(*id) {
                None => true,
                Some(_) => self.output_of(*id).as_ref() == Some(output) && is_fresh,
            },
        }
    }

    /// Draws a screen, or the part of it in a region, into a buffer that a program shared.
    pub(crate) fn draw_to_buffer(
        &mut self,
        output: &Output,
        region: Option<Rectangle<i32, Physical>>,
        buffer: &WlBuffer,
        with_cursor: bool,
    ) -> Result<(), CaptureFailure> {
        let size = screen_pixels(output).ok_or("the screen has no mode")?;
        let region = region.unwrap_or(Rectangle::from_size(size));
        let mut backend = std::mem::take(&mut self.backend);
        let result = backend.with_renderer(|renderer| {
            let dmabuf = get_dmabuf(buffer).ok().cloned();
            if region.size == size
                && let Some(mut dmabuf) = dmabuf
            {
                return self.draw_screen(renderer, &mut dmabuf, output, size, with_cursor);
            }
            let screen_area = Rectangle::from_size(Size::<i32, Buffer>::from((size.w, size.h)));
            let mut screen: GlesRenderbuffer = renderer.create_buffer(Fourcc::Argb8888, screen_area.size)?;
            self.draw_screen(renderer, &mut screen, output, size, with_cursor)?;
            let from = renderer.bind(&mut screen)?;
            if let Some(mut dmabuf) = dmabuf {
                let mut to = renderer.bind(&mut dmabuf)?;
                let target = Rectangle::from_size(region.size);
                renderer.blit(&from, &mut to, region, target, TextureFilter::Nearest)?.wait()?;
                return Ok(());
            }
            let area = Rectangle::new((region.loc.x, region.loc.y).into(), (region.size.w, region.size.h).into());
            let mapping = renderer.copy_framebuffer(&from, area, Fourcc::Argb8888)?;
            let pixels = renderer.map_texture(&mapping)?.to_vec();
            with_buffer_contents_mut(buffer, |target, length, data| {
                copy_rows(&pixels, region.size, target, length, &data)
            })?
        });
        self.backend = backend;
        Ok(result.unwrap_or_else(|| Err("no graphics card is available".into()))?)
    }

    /// Draws one window, without the desktop around it, into a buffer of its size.
    fn draw_window_to_buffer(&mut self, id: WindowId, session: &SessionRef, buffer: &WlBuffer) -> Result<(), CaptureFailure> {
        let Some(size) = self.window_pixels(id) else {
            return Err(CaptureFailure::Gone);
        };
        if buffer_size(buffer) != Some(size) {
            if let Some(constraints) = self.window_constraints(id) {
                session.update_constraints(constraints);
            }
            return Err(CaptureFailure::Resized);
        }
        let mut backend = std::mem::take(&mut self.backend);
        let result = backend.with_renderer(|renderer| {
            if let Ok(dmabuf) = get_dmabuf(buffer) {
                return self.draw_window(renderer, &mut dmabuf.clone(), id, size);
            }
            let area = Rectangle::from_size(Size::<i32, Buffer>::from((size.w, size.h)));
            let mut target: GlesRenderbuffer = renderer.create_buffer(Fourcc::Argb8888, area.size)?;
            self.draw_window(renderer, &mut target, id, size)?;
            let framebuffer = renderer.bind(&mut target)?;
            let mapping = renderer.copy_framebuffer(&framebuffer, area, Fourcc::Argb8888)?;
            let pixels = renderer.map_texture(&mapping)?.to_vec();
            with_buffer_contents_mut(buffer, |target, length, data| copy_rows(&pixels, size, target, length, &data))?
        });
        self.backend = backend;
        Ok(result.unwrap_or_else(|| Err("no graphics card is available".into()))?)
    }

    fn draw_window<T>(
        &mut self,
        renderer: &mut GlesRenderer,
        target: &mut T,
        id: WindowId,
        size: Size<i32, Physical>,
    ) -> Result<(), CaptureError>
    where
        GlesRenderer: Bind<T>,
    {
        let scale = self.window_scale(id);
        let elements = self.window_elements(renderer, id, scale);
        let mut tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
        let mut framebuffer = renderer.bind(target)?;
        let drawn = tracker.render_output(renderer, &mut framebuffer, 0, &elements, Color32F::TRANSPARENT)?;
        drawn.sync.wait()?;
        Ok(())
    }

    /// Returns the scale of the screen a window is on, which its pictures are drawn for.
    fn window_scale(&self, id: WindowId) -> f64 {
        let output = self.output_of(id).or_else(|| self.active_output());
        output.map_or(1.0, |output| output.current_scale().fractional_scale())
    }

    fn window_pixels(&self, id: WindowId) -> Option<Size<i32, Physical>> {
        let size = self.windows.get(id)?.window.geometry().size;
        let pixels = size.to_f64().to_physical(self.window_scale(id)).to_i32_round();
        (pixels.w > 0 && pixels.h > 0).then_some(pixels)
    }

    fn window_constraints(&self, id: WindowId) -> Option<BufferConstraints> {
        let size = self.window_pixels(id)?;
        Some(self.constraints_for(size))
    }

    pub(crate) fn constraints_for(&self, size: Size<i32, Physical>) -> BufferConstraints {
        let dma = self.captures.gpu.clone().map(|(node, formats)| DmabufConstraints { node, formats });
        BufferConstraints {
            size: (size.w, size.h).into(),
            shm: vec![Format::Argb8888, Format::Xrgb8888],
            dma,
        }
    }

    fn draw_screen<T>(
        &mut self,
        renderer: &mut GlesRenderer,
        target: &mut T,
        output: &Output,
        size: Size<i32, Physical>,
        with_cursor: bool,
    ) -> Result<(), CaptureError>
    where
        GlesRenderer: Bind<T>,
    {
        let (elements, background) = self.screen_elements(renderer, output, with_cursor);
        let mut tracker = OutputDamageTracker::new(size, output.current_scale().fractional_scale(), Transform::Normal);
        let mut framebuffer = renderer.bind(target)?;
        let drawn = tracker.render_output(renderer, &mut framebuffer, 0, &elements, background)?;
        drawn.sync.wait()?;
        Ok(())
    }

    /// Draws a screen and returns its pixels as blue, green, red and alpha bytes.
    fn read_screen(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        size: Size<i32, Physical>,
        with_cursor: bool,
    ) -> Result<Vec<u8>, CaptureError> {
        let area = Rectangle::from_size(Size::<i32, Buffer>::from((size.w, size.h)));
        let mut target: GlesRenderbuffer = renderer.create_buffer(Fourcc::Argb8888, area.size)?;
        self.draw_screen(renderer, &mut target, output, size, with_cursor)?;
        let framebuffer = renderer.bind(&mut target)?;
        let mapping = renderer.copy_framebuffer(&framebuffer, area, Fourcc::Argb8888)?;
        Ok(renderer.map_texture(&mapping)?.to_vec())
    }

    /// Takes a picture of the screen the pointer is on and saves it in the background.
    pub fn save_screenshot(&mut self) -> Result<(), CaptureError> {
        let output = self.active_output().ok_or("no screen is connected")?;
        let size = screen_pixels(&output).ok_or("the screen has no mode")?;
        let mut backend = std::mem::take(&mut self.backend);
        let pixels = backend.with_renderer(|renderer| self.read_screen(renderer, &output, size, false));
        self.backend = backend;
        let pixels = pixels.unwrap_or_else(|| Err("no graphics card is available".into()))?;
        self.services.run_alone("screenshot", move |events| {
            let event = match write_screenshot(pixels, size) {
                Ok(path) => ServiceEvent::ScreenshotSaved(path),
                Err(error) => ServiceEvent::Failed(format!("The screenshot could not be saved. {error}")),
            };
            send(events, event);
        });
        Ok(())
    }
}

fn write_screenshot(mut pixels: Vec<u8>, size: Size<i32, Physical>) -> Result<PathBuf, CaptureError> {
    for pixel in pixels.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
        pixel.swap(0, 2);
        pixel[3] = u8::MAX;
    }
    let path = screenshot_path()?;
    image::save_buffer(&path, &pixels, size.w as u32, size.h as u32, image::ExtendedColorType::Rgba8)?;
    Ok(path)
}

/// Returns the size of a buffer that a program shares for a capture.
pub(crate) fn buffer_size(buffer: &WlBuffer) -> Option<Size<i32, Physical>> {
    if let Ok(dmabuf) = get_dmabuf(buffer) {
        let size = smithay::backend::allocator::Buffer::size(dmabuf);
        return Some((size.w, size.h).into());
    }
    smithay::wayland::shm::with_buffer_contents(buffer, |_, _, data| Size::from((data.width, data.height))).ok()
}

pub(crate) fn screen_pixels(output: &Output) -> Option<Size<i32, Physical>> {
    Some(output.current_transform().transform_size(output.current_mode()?.size))
}

fn screenshot_path() -> io::Result<PathBuf> {
    let folder = home_folder().join("Pictures/Screenshots");
    fs::create_dir_all(&folder)?;
    let seconds = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let name = crate::clock::file_name_time(seconds);
    Ok(folder.join(format!("Screenshot {name}.png")))
}

/// Copies rows into memory shared with another program after checking that they fit.
fn copy_rows(
    pixels: &[u8],
    size: Size<i32, Physical>,
    target: *mut u8,
    length: usize,
    data: &smithay::wayland::shm::BufferData,
) -> Result<(), CaptureError> {
    let row = size.w as usize * BYTES_PER_PIXEL;
    let offset = usize::try_from(data.offset)?;
    let stride = usize::try_from(data.stride)?;
    let is_big_enough = data.width >= size.w && data.height >= size.h && stride >= row;
    let end = stride.checked_mul(size.h as usize).and_then(|bytes| bytes.checked_add(offset));
    if !is_big_enough || end.is_none_or(|end| end > length) {
        return Err("the picture buffer has the wrong size".into());
    }
    for (index, source) in pixels.chunks_exact(row).enumerate() {
        // The checks above keep every row inside the shared memory.
        unsafe { std::ptr::copy_nonoverlapping(source.as_ptr(), target.add(offset + index * stride), row) };
    }
    Ok(())
}

impl ImageCaptureSourceHandler for Rwm {
    fn source_destroyed(&mut self, _source: ImageCaptureSource) {}
}

impl OutputCaptureSourceHandler for Rwm {
    fn output_capture_source_state(&mut self) -> &mut OutputCaptureSourceState {
        &mut self.protocols.output_capture_source
    }

    fn output_source_created(&mut self, source: ImageCaptureSource, output: &Output) {
        source.user_data().insert_if_missing(|| CaptureTarget::Screen(output.downgrade()));
    }
}

impl ToplevelCaptureSourceHandler for Rwm {
    fn toplevel_capture_source_state(&mut self) -> &mut ToplevelCaptureSourceState {
        &mut self.protocols.toplevel_capture_source
    }

    fn toplevel_source_created(&mut self, source: ImageCaptureSource, toplevel: ForeignToplevelHandle) {
        if let Some(id) = crate::toplevels::window_of(&toplevel) {
            source.user_data().insert_if_missing(|| CaptureTarget::Window(id));
        }
    }
}

fn capture_target(source: &ImageCaptureSource) -> Option<CaptureTarget> {
    source.user_data().get::<CaptureTarget>().cloned()
}

impl ImageCopyCaptureHandler for Rwm {
    fn image_copy_capture_state(&mut self) -> &mut ImageCopyCaptureState {
        &mut self.protocols.image_copy_capture
    }

    fn capture_constraints(&mut self, source: &ImageCaptureSource) -> Option<BufferConstraints> {
        match capture_target(source)? {
            CaptureTarget::Screen(output) => Some(self.constraints_for(screen_pixels(&output.upgrade()?)?)),
            CaptureTarget::Window(id) => self.window_constraints(id),
        }
    }

    fn new_session(&mut self, session: Session) {
        self.captures.sessions.push(session);
    }

    fn session_destroyed(&mut self, session: SessionRef) {
        self.captures.sessions.retain(|open| *open != session);
        self.captures.seen.retain(|seen| *seen != session);
        self.captures.requests.retain(|request| request.session != session);
    }

    fn frame(&mut self, session: &SessionRef, frame: Frame) {
        let Some(target) = capture_target(&session.source()) else {
            frame.fail(CaptureFailureReason::Stopped);
            return;
        };
        let output = match &target {
            CaptureTarget::Screen(output) => output.upgrade(),
            CaptureTarget::Window(id) => self.output_of(*id),
        };
        let is_first = !self.captures.seen.contains(session);
        if is_first {
            self.captures.seen.push(session.clone());
            debug!("A program started a capture");
        }
        match output {
            Some(output) => self.backend.queue_redraw(&output),
            None if matches!(target, CaptureTarget::Screen(_)) => {
                frame.fail(CaptureFailureReason::Stopped);
                return;
            }
            None => {}
        }
        self.captures.requests.push(Request {
            target,
            session: session.clone(),
            frame,
            is_first,
        });
    }
}
