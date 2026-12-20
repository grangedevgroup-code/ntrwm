use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    backend::allocator::Fourcc,
    output::{Output, WeakOutput},
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource,
            protocol::{wl_buffer::WlBuffer, wl_shm::Format},
        },
    },
    utils::{Logical, Physical, Rectangle},
    wayland::{Dispatch2, GlobalDispatch2},
};
use tracing::warn;

use crate::{
    capture::{CaptureFailure, buffer_size, screen_pixels},
    state::{Rwm, is_trusted},
    ui::canvas::BYTES_PER_PIXEL,
};

/// Version 3 adds frames copied straight into graphics memory.
const MANAGER_VERSION: u32 = 3;
const DAMAGE_VERSION: u32 = 2;
const DMABUF_VERSION: u32 = 3;

/// Copies of a screen that programs asked for with the older wlroots protocol.
#[derive(Default)]
pub struct Screencopies {
    requests: Vec<CopyRequest>,
}

struct CopyRequest {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    /// The copy waits until the screen changes.
    waits_for_change: bool,
}

pub struct ManagerGlobal;

pub struct ManagerData;

pub struct FrameData {
    output: WeakOutput,
    region: Rectangle<i32, Physical>,
    with_cursor: bool,
    is_used: AtomicBool,
}

pub fn create_global(display: &DisplayHandle) {
    display.create_global::<Rwm, ZwlrScreencopyManagerV1, _>(MANAGER_VERSION, ManagerGlobal);
}

/// Turns a region in screen coordinates into the pixels it covers, cut to the screen.
fn region_pixels(output: &Output, region: Option<Rectangle<i32, Logical>>) -> Option<Rectangle<i32, Physical>> {
    let screen = Rectangle::from_size(screen_pixels(output)?);
    let Some(region) = region else {
        return Some(screen);
    };
    let scale = output.current_scale().fractional_scale();
    let pixels = region.to_f64().to_physical_precise_round(scale).intersection(screen)?;
    (!pixels.is_empty()).then_some(pixels)
}

impl Rwm {
    fn start_screencopy(
        &mut self,
        frame: New<ZwlrScreencopyFrameV1>,
        output: &smithay::reexports::wayland_server::protocol::wl_output::WlOutput,
        region: Option<Rectangle<i32, Logical>>,
        with_cursor: bool,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        let output = Output::from_resource(output);
        let pixels = output.as_ref().and_then(|output| region_pixels(output, region));
        let data = FrameData {
            output: output.as_ref().map(Output::downgrade).unwrap_or_default(),
            region: pixels.unwrap_or_default(),
            with_cursor,
            is_used: AtomicBool::new(false),
        };
        let frame = data_init.init(frame, data);
        let Some(pixels) = pixels else {
            frame.failed();
            return;
        };
        let (width, height) = (pixels.size.w as u32, pixels.size.h as u32);
        frame.buffer(Format::Argb8888, width, height, width * BYTES_PER_PIXEL as u32);
        if frame.version() >= DMABUF_VERSION {
            if self.captures.gpu.is_some() {
                frame.linux_dmabuf(Fourcc::Argb8888 as u32, width, height);
            }
            frame.buffer_done();
        }
    }

    fn queue_screencopy(&mut self, frame: &ZwlrScreencopyFrameV1, data: &FrameData, buffer: WlBuffer, waits_for_change: bool) {
        if data.is_used.swap(true, Ordering::Relaxed) {
            frame.post_error(zwlr_screencopy_frame_v1::Error::AlreadyUsed, "the frame was already copied");
            return;
        }
        if buffer_size(&buffer) != Some(data.region.size) {
            frame.post_error(zwlr_screencopy_frame_v1::Error::InvalidBuffer, "the buffer does not fit the frame");
            return;
        }
        let Some(output) = data.output.upgrade() else {
            frame.failed();
            return;
        };
        self.screencopies.requests.push(CopyRequest {
            frame: frame.clone(),
            buffer,
            waits_for_change,
        });
        self.backend.queue_redraw(&output);
    }

    /// Answers the copies of a screen after it was drawn.
    pub fn complete_screencopies(&mut self, output: &Output, has_changed: bool) {
        let requests = std::mem::take(&mut self.screencopies.requests);
        let (due, waiting): (Vec<_>, Vec<_>) = requests
            .into_iter()
            .filter(|request| request.frame.is_alive())
            .partition(|request| {
                let data = request.frame.data::<FrameData>();
                let is_on_output = data.is_some_and(|data| data.output.upgrade().as_ref() == Some(output));
                is_on_output && (has_changed || !request.waits_for_change)
            });
        self.screencopies.requests = waiting;
        for request in due {
            let Some(data) = request.frame.data::<FrameData>() else {
                continue;
            };
            match self.draw_to_buffer(output, Some(data.region), &request.buffer, data.with_cursor) {
                Ok(()) => {
                    let frame = &request.frame;
                    frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
                    if request.waits_for_change && frame.version() >= DAMAGE_VERSION {
                        frame.damage(0, 0, data.region.size.w as u32, data.region.size.h as u32);
                    }
                    let time = self.now();
                    let seconds = time.as_secs();
                    frame.ready((seconds >> u32::BITS) as u32, seconds as u32, time.subsec_nanos());
                }
                Err(CaptureFailure::Other(error)) => {
                    warn!(%error, "Could not copy the screen");
                    request.frame.failed();
                }
                Err(_) => request.frame.failed(),
            }
        }
    }
}

impl GlobalDispatch2<ZwlrScreencopyManagerV1, Rwm> for ManagerGlobal {
    fn bind(
        &self,
        _state: &mut Rwm,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        data_init.init(resource, ManagerData);
    }

    fn can_view(&self, client: &Client) -> bool {
        is_trusted(client)
    }
}

impl Dispatch2<ZwlrScreencopyManagerV1, Rwm> for ManagerData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        _resource: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        use zwlr_screencopy_manager_v1::Request;
        match request {
            Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => {
                state.start_screencopy(frame, &output, None, overlay_cursor != 0, data_init);
            }
            Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => {
                let region = Rectangle::new((x, y).into(), (width, height).into());
                state.start_screencopy(frame, &output, Some(region), overlay_cursor != 0, data_init);
            }
            _ => {}
        }
    }
}

impl Dispatch2<ZwlrScreencopyFrameV1, Rwm> for FrameData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
        use zwlr_screencopy_frame_v1::Request;
        match request {
            Request::Copy { buffer } => state.queue_screencopy(resource, self, buffer, false),
            Request::CopyWithDamage { buffer } => state.queue_screencopy(resource, self, buffer, true),
            _ => {}
        }
    }
}
