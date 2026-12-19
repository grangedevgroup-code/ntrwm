//! Screenshots and screen sharing.

use std::{fs, io, path::PathBuf, time::SystemTime};

use smithay::{
    backend::{
        allocator::{Fourcc, Modifier},
        drm::DrmNode,
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderbuffer, GlesRenderer},
        },
    },
    output::{Output, WeakOutput},
    reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm::Format},
    utils::{Buffer, Physical, Rectangle, Size, Transform},
    wayland::{
        dmabuf::get_dmabuf,
        image_capture_source::{ImageCaptureSource, ImageCaptureSourceHandler, OutputCaptureSourceHandler, OutputCaptureSourceState},
        image_copy_capture::{
            BufferConstraints, CaptureFailureReason, DmabufConstraints, Frame, ImageCopyCaptureHandler, ImageCopyCaptureState, Session,
            SessionRef,
        },
        shm::with_buffer_contents_mut,
    },
};
use tracing::{debug, warn};

use crate::services::{ServiceEvent, send};
use crate::{config::home_folder, state::Rwm, ui::canvas::BYTES_PER_PIXEL};

/// Pixel formats a graphics card can draw, each with its memory layouts.
pub type GpuFormats = Vec<(Fourcc, Vec<Modifier>)>;
type CaptureError = Box<dyn std::error::Error>;

struct Request {
    output: Output,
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
    /// Answers the requests for a screen after it was drawn.
    pub fn complete_captures(&mut self, output: &Output, has_changed: bool) {
        let requests = std::mem::take(&mut self.captures.requests);
        let is_due = |request: &Request| request.output == *output && (has_changed || request.is_first);
        let (due, waiting): (Vec<_>, Vec<_>) = requests.into_iter().partition(is_due);
        self.captures.requests = waiting;
        for request in due {
            let with_cursor = request.session.draw_cursor();
            let buffer = request.frame.buffer();
            match self.draw_to_buffer(output, &buffer, with_cursor) {
                Ok(()) => request.frame.success(Transform::Normal, None, self.now()),
                Err(error) => {
                    warn!(%error, "Could not capture the screen");
                    request.frame.fail(CaptureFailureReason::Unknown);
                }
            }
        }
    }

    fn draw_to_buffer(&mut self, output: &Output, buffer: &WlBuffer, with_cursor: bool) -> Result<(), CaptureError> {
        let size = screen_pixels(output).ok_or("the screen has no mode")?;
        let mut backend = std::mem::take(&mut self.backend);
        let result = backend.with_renderer(|renderer| {
            if let Ok(dmabuf) = get_dmabuf(buffer) {
                return self.draw_screen(renderer, &mut dmabuf.clone(), output, size, with_cursor);
            }
            let pixels = self.read_screen(renderer, output, size, with_cursor)?;
            with_buffer_contents_mut(buffer, |target, length, data| copy_rows(&pixels, size, target, length, &data))?
        });
        self.backend = backend;
        result.unwrap_or_else(|| Err("no graphics card is available".into()))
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

fn screen_pixels(output: &Output) -> Option<Size<i32, Physical>> {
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
        source.user_data().insert_if_missing(|| output.downgrade());
    }
}

fn captured_output(source: &ImageCaptureSource) -> Option<Output> {
    source.user_data().get::<WeakOutput>()?.upgrade()
}

impl ImageCopyCaptureHandler for Rwm {
    fn image_copy_capture_state(&mut self) -> &mut ImageCopyCaptureState {
        &mut self.protocols.image_copy_capture
    }

    fn capture_constraints(&mut self, source: &ImageCaptureSource) -> Option<BufferConstraints> {
        let size = screen_pixels(&captured_output(source)?)?;
        let dma = self.captures.gpu.clone().map(|(node, formats)| DmabufConstraints { node, formats });
        Some(BufferConstraints {
            size: (size.w, size.h).into(),
            shm: vec![Format::Argb8888, Format::Xrgb8888],
            dma,
        })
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
        let Some(output) = captured_output(&session.source()) else {
            frame.fail(CaptureFailureReason::Stopped);
            return;
        };
        let is_first = !self.captures.seen.contains(session);
        if is_first {
            self.captures.seen.push(session.clone());
            debug!(output = output.name(), "A program started to capture the screen");
            self.backend.queue_redraw(&output);
        }
        self.captures.requests.push(Request {
            output,
            session: session.clone(),
            frame,
            is_first,
        });
    }
}
