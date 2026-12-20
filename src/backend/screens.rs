//! Drives real screens, graphics cards and input devices.

use std::{collections::HashMap, num::NonZeroUsize, path::Path, time::Duration};

use smithay::{
    backend::{
        SwapBuffersError,
        allocator::{
            Format, Fourcc, Modifier,
            dmabuf::Dmabuf,
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmEvent, DrmEventMetadata, DrmEventTime, DrmNode, DrmSurface, NodeType,
            compositor::{FrameFlags, RenderFrameError},
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{EGLContext, EGLDevice, EGLDisplay, context::ContextPriority},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            ImportDma, ImportMemWl,
            damage::Error as DamageError,
            element::RenderElementStates,
            gles::GlesRenderer,
            multigpu::{GpuManager, MultiRenderer, gbm::GbmGlesBackend},
        },
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu},
    },
    desktop::utils::OutputPresentationFeedback,
    input::keyboard::LedState,
    output::{Mode, Output, PhysicalProperties, Scale},
    reexports::{
        calloop::{
            RegistrationToken,
            timer::{TimeoutAction, Timer},
        },
        drm::{
            Device as _,
            control::{Device as ControlDevice, Mode as DrmMode, ModeTypeFlags, connector, crtc},
        },
        input::{Device as InputDevice, DeviceCapability, Libinput},
        rustix::fs::OFlags,
        wayland_protocols::wp::{
            linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags, presentation_time::server::wp_presentation_feedback,
        },
        wayland_server::{backend::GlobalId, protocol::wl_surface::WlSurface},
    },
    utils::DeviceFd,
    wayland::{
        dmabuf::{DmabufFeedback, DmabufFeedbackBuilder},
        drm_syncobj::{DrmSyncobjState, supports_syncobj_eventfd},
        presentation::Refresh,
    },
};
use smithay_drm_extras::{
    display_info,
    drm_scanner::{DrmScanEvent, DrmScanner},
};
use tracing::{error, info, warn};

use super::Backend;
use crate::{
    config::{Display, Pointer},
    gamma_control::GammaTables,
    night_light::{NEUTRAL, Warmth, gamma_table},
    render::ScreenElement,
    state::Rwm,
};

type AnyError = Box<dyn std::error::Error>;
type Renderer<'a> = MultiRenderer<'a, 'a, GbmGlesBackend<GlesRenderer, DrmDeviceFd>, GbmGlesBackend<GlesRenderer, DrmDeviceFd>>;
type Feedback = Option<OutputPresentationFeedback>;
type Allocator = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;

/// Wide color first, then the formats every card supports.
const COLOR_FORMATS: [Fourcc; 4] = [Fourcc::Abgr2101010, Fourcc::Argb2101010, Fourcc::Abgr8888, Fourcc::Argb8888];
const MILLIMETERS_PER_INCH: f64 = 25.4;
/// Screens up to this density are shown without scaling.
const COMFORTABLE_DPI: f64 = 120.0;
const SCALE_STEP: f64 = 0.25;
const MAX_AUTOMATIC_SCALE: f64 = 3.0;
const MILLIHERTZ_PER_HERTZ: f64 = 1000.0;
const DEFAULT_REFRESH_MHZ: i32 = 60_000;

/// Picture formats programs should use so their windows can be shown without copying.
struct SurfaceFeedback {
    render: DmabufFeedback,
    scanout: DmabufFeedback,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ScreenId {
    card: DrmNode,
    crtc: crtc::Handle,
}

struct Screen {
    output: Output,
    global: GlobalId,
    drm_output: DrmOutput<Allocator, Exporter, Feedback, DrmDeviceFd>,
    connector: connector::Info,
    feedback: Option<SurfaceFeedback>,
    needs_redraw: bool,
    /// Set from drawing a frame until the screen shows it.
    is_waiting: bool,
    /// Set while a program keeps this screen turned off.
    is_powered_off: bool,
    /// Color tables a program set, which replace night light on this screen.
    program_gamma: Option<GammaTables>,
}

struct Card {
    event_source: RegistrationToken,
    manager: DrmOutputManager<Allocator, Exporter, Feedback, DrmDeviceFd>,
    scanner: DrmScanner,
    render_node: Option<DrmNode>,
    screens: HashMap<crtc::Handle, Screen>,
}

pub struct ScreenBackend {
    session: LibSeatSession,
    gpus: GpuManager<GbmGlesBackend<GlesRenderer, DrmDeviceFd>>,
    primary: DrmNode,
    cards: HashMap<DrmNode, Card>,
    devices: Vec<InputDevice>,
    pointer_settings: Pointer,
    /// False while another virtual terminal is shown.
    is_active: bool,
    is_off: bool,
    warmth: Warmth,
}

impl ScreenBackend {
    pub fn start(state: &mut Rwm) -> Result<(), AnyError> {
        let (session, session_events) = LibSeatSession::new()?;
        let seat = session.seat();
        let primary = choose_gpu(&seat)?;
        info!(%primary, "Using this graphics card");
        let gpus = GpuManager::new(GbmGlesBackend::with_factory(|display: &EGLDisplay| {
            let context = EGLContext::new_with_priority(display, ContextPriority::High)?;
            // The context is new and only used by this renderer.
            Ok(unsafe { GlesRenderer::new(context)? })
        }))?;

        let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
        libinput.udev_assign_seat(&seat).map_err(|()| "could not open the input devices")?;
        let input = LibinputInputBackend::new(libinput.clone());
        let udev = UdevBackend::new(&seat)?;

        state.backend = Backend::Screens(Box::new(Self {
            session,
            gpus,
            primary,
            cards: HashMap::new(),
            devices: Vec::new(),
            pointer_settings: state.config.pointer.clone(),
            is_active: true,
            is_off: false,
            warmth: NEUTRAL,
        }));
        state.handle.insert_source(input, |event, _, state| {
            match &event {
                InputEvent::DeviceAdded { device } => state.input_device_added(device.clone()),
                InputEvent::DeviceRemoved { device } => state.input_device_removed(device),
                _ => {}
            }
            state.process_input(event);
        })?;
        state.handle.insert_source(session_events, move |event, (), state| match event {
            SessionEvent::PauseSession => {
                libinput.suspend();
                state.with_screens(|_, screens| screens.pause());
            }
            SessionEvent::ActivateSession => {
                if libinput.resume().is_err() {
                    error!("Could not open the input devices again");
                }
                state.with_screens(|_, screens| screens.resume());
                state.note_activity();
            }
        })?;

        let mut cards: Vec<_> = udev.device_list().map(|(id, path)| (id, path.to_owned())).collect();
        let primary_card = primary.node_with_type(NodeType::Primary).and_then(Result::ok).unwrap_or(primary);
        // The main card comes first because screens on other cards may need it for drawing.
        cards.sort_by_key(|(id, _)| *id != primary_card.dev_id());
        for (id, path) in cards {
            state.card_added(id, &path);
        }
        let mut has_card = false;
        state.with_screens(|state, screens| {
            has_card = !screens.cards.is_empty();
            screens.share_formats(state, primary_card);
        });
        if !has_card {
            return Err("no graphics card could be used. The messages above say why".into());
        }
        state.handle.insert_source(udev, |event, _, state| match event {
            UdevEvent::Added { device_id, path } => state.card_added(device_id, &path),
            UdevEvent::Changed { device_id } => state.card_changed(device_id),
            UdevEvent::Removed { device_id } => state.card_removed(device_id),
        })?;
        if state.space.outputs().next().is_none() {
            warn!("No screen is connected yet");
        }
        Ok(())
    }

    /// Tells programs which picture formats the main card reads.
    fn share_formats(&mut self, state: &mut Rwm, primary_card: DrmNode) {
        let Ok(mut renderer) = self.gpus.single_renderer(&self.primary) else {
            error!("The graphics card cannot draw, so programs will use slower shared memory");
            return;
        };
        state.protocols.shm.update_formats(renderer.shm_formats());
        let formats = renderer.dmabuf_formats();
        state.captures.gpu = Some((
            self.primary,
            group_formats(&renderer.as_mut().egl_context().dmabuf_render_formats().clone()),
        ));
        match DmabufFeedbackBuilder::new(self.primary.dev_id(), formats).build() {
            Ok(feedback) => {
                let global = state
                    .protocols
                    .dmabuf
                    .create_global_with_default_feedback::<Rwm>(&state.display, &feedback);
                state.protocols.dmabuf_global = Some(global);
            }
            Err(error) => error!(%error, "Programs cannot share pictures with the graphics card"),
        }
        if let Some(card) = self.cards.get(&primary_card) {
            let device = card.manager.device().device_fd().clone();
            if supports_syncobj_eventfd(&device) {
                state.protocols.syncobj = Some(DrmSyncobjState::new::<Rwm>(&state.display, device));
            }
        }
    }

    pub fn queue_redraw(&mut self, output: &Output) {
        for screen in self.screens_mut().filter(|screen| screen.output == *output) {
            screen.needs_redraw = true;
        }
    }

    pub fn queue_redraw_all(&mut self) {
        for screen in self.screens_mut() {
            screen.needs_redraw = true;
        }
    }

    fn screens_mut(&mut self) -> impl Iterator<Item = &mut Screen> {
        self.cards.values_mut().flat_map(|card| card.screens.values_mut())
    }

    fn screen_mut(&mut self, id: ScreenId) -> Option<&mut Screen> {
        self.cards.get_mut(&id.card)?.screens.get_mut(&id.crtc)
    }

    pub fn early_import(&mut self, surface: &WlSurface) {
        if let Err(error) = self.gpus.early_import(self.primary, surface) {
            warn!(%error, "Could not read a program's picture");
        }
    }

    pub fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        let imported = self
            .gpus
            .single_renderer(&self.primary)
            .and_then(|mut renderer| renderer.import_dmabuf(dmabuf, None));
        if imported.is_ok() && dmabuf.node().is_none() {
            dmabuf.set_node(self.primary);
        }
        imported.is_ok()
    }

    pub fn with_renderer<T>(&mut self, work: impl FnOnce(&mut GlesRenderer) -> T) -> Option<T> {
        let mut renderer = self.gpus.single_renderer(&self.primary).ok()?;
        Some(work(renderer.as_mut()))
    }

    pub fn update_leds(&mut self, leds: LedState) {
        for device in &mut self.devices {
            device.led_update(leds.into());
        }
    }

    pub fn apply_pointer_settings(&mut self, settings: &Pointer) {
        self.pointer_settings = settings.clone();
        for device in &mut self.devices {
            configure_pointer(device, settings);
        }
    }

    pub fn switch_terminal(&mut self, number: i32) {
        if let Err(error) = self.session.change_vt(number) {
            warn!(%error, number, "Could not switch the virtual terminal");
        }
    }

    fn pause(&mut self) {
        self.is_active = false;
        for card in self.cards.values_mut() {
            card.manager.pause();
        }
    }

    pub fn set_warmth(&mut self, warmth: Warmth) {
        self.warmth = warmth;
        self.apply_warmth();
    }

    fn apply_warmth(&self) {
        for card in self.cards.values() {
            for (crtc, screen) in &card.screens {
                let device = card.manager.device();
                let result = match &screen.program_gamma {
                    Some([red, green, blue]) => device.set_gamma(*crtc, red, green, blue),
                    None => set_gamma(device, *crtc, self.warmth),
                };
                if let Err(error) = result {
                    warn!(%error, name = screen.output.name(), "The colors of a screen could not be changed");
                }
            }
        }
    }

    fn resume(&mut self) {
        self.is_active = true;
        for card in self.cards.values_mut() {
            if let Err(error) = card.manager.lock().activate(false) {
                error!(%error, "Could not use the screens again");
            }
            for screen in card.screens.values_mut() {
                // The frame that was on its way when the session paused never arrives.
                screen.is_waiting = false;
                screen.needs_redraw = true;
            }
        }
        // Another session may have changed the colors.
        self.apply_warmth();
    }

    pub fn turn_off(&mut self) -> bool {
        self.is_off = true;
        for screen in self.screens_mut() {
            if let Err(error) = screen.drm_output.with_compositor(|compositor| compositor.clear()) {
                warn!(%error, "Could not turn a screen off");
            }
            screen.is_waiting = false;
        }
        true
    }

    /// Returns whether a screen shows a picture.
    pub fn is_screen_on(&self, output: &Output) -> bool {
        let screen = self
            .cards
            .values()
            .flat_map(|card| card.screens.values())
            .find(|screen| screen.output == *output);
        !self.is_off && screen.is_none_or(|screen| !screen.is_powered_off)
    }

    /// Turns one screen off or on and returns whether that screen exists.
    pub fn set_screen_power(&mut self, output: &Output, should_be_on: bool) -> bool {
        let Some(screen) = self.screens_mut().find(|screen| screen.output == *output) else {
            return false;
        };
        screen.is_powered_off = !should_be_on;
        if should_be_on {
            screen.drm_output.reset_buffers();
            screen.needs_redraw = true;
        } else {
            if let Err(error) = screen.drm_output.with_compositor(|compositor| compositor.clear()) {
                warn!(%error, "Could not turn a screen off");
            }
            screen.is_waiting = false;
        }
        true
    }

    /// Returns how many entries each color table of a screen has.
    pub fn gamma_size(&self, output: &Output) -> Option<u32> {
        self.cards.values().find_map(|card| {
            let (crtc, _) = card.screens.iter().find(|(_, screen)| screen.output == *output)?;
            let length = card.manager.device().get_crtc(*crtc).ok()?.gamma_length();
            (length > 0).then_some(length)
        })
    }

    /// Sets or clears the color tables a program chose for a screen and returns whether the card took them.
    pub fn set_program_gamma(&mut self, output: &Output, tables: Option<GammaTables>) -> bool {
        let warmth = self.warmth;
        for card in self.cards.values_mut() {
            let device = card.manager.device();
            let Some((crtc, screen)) = card.screens.iter_mut().find(|(_, screen)| screen.output == *output) else {
                continue;
            };
            let result = match &tables {
                Some([red, green, blue]) => device.set_gamma(*crtc, red, green, blue),
                None => set_gamma(device, *crtc, warmth),
            };
            screen.program_gamma = tables;
            if let Err(error) = &result {
                warn!(%error, name = output.name(), "The colors of a screen could not be changed");
            }
            return result.is_ok();
        }
        false
    }

    pub fn turn_on(&mut self) {
        self.is_off = false;
        for screen in self.screens_mut() {
            screen.drm_output.reset_buffers();
            screen.needs_redraw = true;
        }
        self.apply_warmth();
    }

    /// Draws every screen that is due. Returns those that were drawn and whether their picture changed.
    pub fn draw_queued(&mut self, state: &mut Rwm) -> Vec<(Output, bool)> {
        if !self.is_active || self.is_off {
            return Vec::new();
        }
        let mut drawn = Vec::new();
        for (node, card) in &mut self.cards {
            for (crtc, screen) in &mut card.screens {
                if !screen.needs_redraw || screen.is_waiting || screen.is_powered_off {
                    continue;
                }
                screen.needs_redraw = false;
                let render_node = card.render_node.unwrap_or(self.primary);
                let renderer = if render_node == self.primary {
                    self.gpus.single_renderer(&render_node)
                } else {
                    self.gpus.renderer(&self.primary, &render_node, screen.drm_output.format())
                };
                let id = ScreenId { card: *node, crtc: *crtc };
                let result = renderer
                    .map_err(AnyError::from)
                    .and_then(|mut renderer| draw_screen(state, screen, &mut renderer));
                match result {
                    Ok(has_changed) => {
                        screen.is_waiting = true;
                        if !has_changed {
                            wait_one_frame(state, screen, id);
                        }
                        drawn.push((screen.output.clone(), has_changed));
                    }
                    Err(error) => {
                        warn!(%error, output = screen.output.name(), "Could not draw a screen, trying again");
                        screen.is_waiting = true;
                        screen.needs_redraw = true;
                        screen.drm_output.reset_buffers();
                        wait_one_frame(state, screen, id);
                    }
                }
            }
        }
        drawn
    }

    /// Records that a screen shows its last frame.
    fn frame_shown(&mut self, id: ScreenId, metadata: Option<&DrmEventMetadata>, now: Duration) {
        let Some(screen) = self.screen_mut(id) else {
            return;
        };
        screen.is_waiting = false;
        let hardware_time = metadata.and_then(|metadata| match metadata.time {
            DrmEventTime::Monotonic(time) if !time.is_zero() => Some(time),
            _ => None,
        });
        let mut kind = wp_presentation_feedback::Kind::Vsync;
        if hardware_time.is_some() {
            kind |= wp_presentation_feedback::Kind::HwClock | wp_presentation_feedback::Kind::HwCompletion;
        }
        let sequence = metadata.map_or(0, |metadata| u64::from(metadata.sequence));
        let refresh = Refresh::fixed(frame_time(&screen.output));
        match screen.drm_output.frame_submitted() {
            Ok(feedback) => {
                if let Some(mut feedback) = feedback.flatten() {
                    feedback.presented::<_, smithay::utils::Monotonic>(hardware_time.unwrap_or(now), refresh, sequence, kind);
                }
            }
            Err(error) => {
                warn!(%error, "A frame was not shown");
                screen.needs_redraw = true;
            }
        }
    }
}

fn draw_screen(state: &mut Rwm, screen: &mut Screen, renderer: &mut Renderer<'_>) -> Result<bool, AnyError> {
    let output = screen.output.clone();
    let (elements, background) = state.screen_elements(renderer, &output, true);
    let frame = screen
        .drm_output
        .render_frame(renderer, &elements, background, FrameFlags::DEFAULT)
        .map_err(|error| match error {
            RenderFrameError::PrepareFrame(error) => AnyError::from(SwapBuffersError::from(error)),
            RenderFrameError::RenderFrame(DamageError::Rendering(error)) => AnyError::from(SwapBuffersError::from(error)),
            RenderFrameError::RenderFrame(error) => AnyError::from(error.to_string()),
        })?;
    if frame.needs_sync()
        && let smithay::backend::drm::compositor::PrimaryPlaneElement::Swapchain(element) = &frame.primary_element
    {
        element.sync.wait()?;
    }
    let has_changed = !frame.is_empty;
    let states: RenderElementStates = frame.states;
    if has_changed {
        let feedback = state.presentation_feedback(&output, &states);
        screen.drm_output.queue_frame(Some(feedback)).map_err(SwapBuffersError::from)?;
    }
    state.output_drawn(&output, &states);
    if let Some(feedback) = &screen.feedback {
        state.send_format_feedback(&output, &states, &feedback.render, &feedback.scanout);
    }
    Ok(has_changed)
}

fn frame_time(output: &Output) -> Duration {
    let refresh_mhz = output.current_mode().map_or(DEFAULT_REFRESH_MHZ, |mode| mode.refresh.max(1));
    Duration::from_secs_f64(MILLIHERTZ_PER_HERTZ / f64::from(refresh_mhz))
}

/// Waits as long as a frame would take, so programs cannot make the desktop draw without pause.
fn wait_one_frame(state: &Rwm, screen: &mut Screen, id: ScreenId) {
    let timer = Timer::from_duration(frame_time(&screen.output));
    let is_scheduled = state.handle.insert_source(timer, move |_, _, state| {
        state.with_screens(|_, screens| {
            if let Some(screen) = screens.screen_mut(id) {
                screen.is_waiting = false;
            }
        });
        TimeoutAction::Drop
    });
    if let Err(error) = is_scheduled {
        warn!(%error, "Could not schedule the next frame");
        screen.is_waiting = false;
    }
}

fn choose_gpu(seat: &str) -> Result<DrmNode, AnyError> {
    let to_node = |path: &Path| {
        let node = DrmNode::from_path(path).ok()?;
        Some(node.node_with_type(NodeType::Render).and_then(Result::ok).unwrap_or(node))
    };
    if let Some(node) = primary_gpu(seat)?.and_then(|path| to_node(&path)) {
        return Ok(node);
    }
    all_gpus(seat)?
        .iter()
        .find_map(|path| to_node(path))
        .ok_or_else(|| "no graphics card was found".into())
}

fn group_formats(formats: &FormatSet) -> Vec<(Fourcc, Vec<Modifier>)> {
    let mut groups: HashMap<Fourcc, Vec<Modifier>> = HashMap::new();
    for Format { code, modifier } in formats
        .iter()
        .filter(|format| matches!(format.code, Fourcc::Argb8888 | Fourcc::Xrgb8888))
    {
        groups.entry(*code).or_default().push(*modifier);
    }
    groups.into_iter().collect()
}

fn configure_pointer(device: &mut InputDevice, settings: &Pointer) {
    // Devices that lack a feature report an error, which is fine to ignore.
    if device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(settings.tap_to_click);
        let _ = device.config_tap_set_drag_enabled(settings.tap_to_click);
    }
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(settings.natural_scroll);
    }
    if device.config_accel_is_available() {
        let _ = device.config_accel_set_speed(settings.speed.clamp(-1.0, 1.0));
    }
}

/// Picks a scale that keeps text readable on dense screens.
fn automatic_scale(mode: Mode, size_mm: (u32, u32)) -> f64 {
    if size_mm.0 == 0 || size_mm.1 == 0 {
        return 1.0;
    }
    let dpi = f64::from(mode.size.w) / (f64::from(size_mm.0) / MILLIMETERS_PER_INCH);
    let steps = (dpi / COMFORTABLE_DPI / SCALE_STEP).round();
    (steps * SCALE_STEP).clamp(1.0, MAX_AUTOMATIC_SCALE)
}

/// Returns the mode from the settings if the screen has it, and the preferred one otherwise.
fn choose_mode(modes: &[DrmMode], saved: Option<&Display>) -> Option<DrmMode> {
    let saved_size = saved.and_then(|display| Some((display.width_px?, display.height_px?)));
    let refresh = saved.and_then(|display| display.refresh_mhz);
    let matches_size = |mode: &&DrmMode| saved_size.is_some_and(|size| (i32::from(mode.size().0), i32::from(mode.size().1)) == size);
    let distance = |mode: &&DrmMode| refresh.map_or(0, |refresh| Mode::from(**mode).refresh.abs_diff(refresh));
    let chosen = modes.iter().filter(matches_size).min_by_key(distance);
    chosen
        .or_else(|| modes.iter().find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED)))
        .or_else(|| modes.first())
        .copied()
}

impl Rwm {
    fn input_device_added(&mut self, mut device: InputDevice) {
        if device.has_capability(DeviceCapability::Keyboard) {
            device.led_update(self.keyboard.led_state().into());
        }
        if let Backend::Screens(screens) = &mut self.backend {
            configure_pointer(&mut device, &screens.pointer_settings);
            screens.devices.push(device);
        }
    }

    fn input_device_removed(&mut self, device: &InputDevice) {
        if let Backend::Screens(screens) = &mut self.backend {
            screens.devices.retain(|known| known != device);
        }
    }

    fn card_added(&mut self, id: u64, path: &Path) {
        let node = match DrmNode::from_dev_id(id) {
            Ok(node) => node,
            Err(error) => {
                warn!(%error, ?path, "Skipped a graphics card");
                return;
            }
        };
        self.with_screens(|state, screens| match screens.open_card(state, node, path) {
            Ok(card) => {
                screens.cards.insert(node, card);
                screens.scan(state, node);
            }
            Err(error) => warn!(%error, ?path, "Could not use a graphics card"),
        });
        self.outputs_changed();
    }

    fn card_changed(&mut self, id: u64) {
        if let Ok(node) = DrmNode::from_dev_id(id) {
            self.with_screens(|state, screens| screens.scan(state, node));
            self.outputs_changed();
        }
    }

    fn card_removed(&mut self, id: u64) {
        let Ok(node) = DrmNode::from_dev_id(id) else {
            return;
        };
        self.with_screens(|state, screens| {
            let Some(card) = screens.cards.remove(&node) else {
                return;
            };
            for screen in card.screens.into_values() {
                remove_output(state, screen);
            }
            if let Some(render_node) = card.render_node {
                screens.gpus.as_mut().remove_node(&render_node);
            }
            state.handle.remove(card.event_source);
        });
        self.outputs_changed();
    }

    /// Applies the saved resolution and scale of a screen.
    pub fn apply_display_settings(&mut self, name: &str) {
        let saved = self.config.displays.get(name).cloned();
        let name = name.to_owned();
        if let Backend::Nested(nested) = &self.backend {
            nested.apply_scale(self.config.display_scale(&name).unwrap_or(1.0));
        }
        self.with_screens(|state, screens| screens.apply_mode(state, &name, saved.as_ref()));
        self.outputs_changed();
    }
}

impl ScreenBackend {
    fn open_card(&mut self, state: &mut Rwm, node: DrmNode, path: &Path) -> Result<Card, AnyError> {
        let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK;
        let file = DrmDeviceFd::new(DeviceFd::from(self.session.open(path, flags)?));
        let (drm, events) = DrmDevice::new(file.clone(), true)?;
        let gbm = GbmDevice::new(file)?;
        let render_node = match self.prepare_gpu(node, &gbm) {
            Ok(render_node) => Some(render_node),
            Err(error) if self.cards.is_empty() => return Err(error),
            Err(error) => {
                info!(%error, ?path, "This card only shows pictures drawn by the main card");
                None
            }
        };
        let event_source = state.handle.insert_source(events, move |event, metadata, state| match event {
            DrmEvent::VBlank(crtc) => {
                let now = state.now();
                let id = ScreenId { card: node, crtc };
                state.with_screens(|_, screens| screens.frame_shown(id, metadata.as_ref(), now));
            }
            DrmEvent::Error(error) => error!(%error, "The graphics card reported an error"),
        })?;

        let allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
        let exporter = GbmFramebufferExporter::new(gbm.clone(), render_node.into());
        let mut renderer = self.gpus.single_renderer(&render_node.unwrap_or(self.primary))?;
        let formats = renderer.as_mut().egl_context().dmabuf_render_formats().clone();
        let is_usable = |format: &&Format| render_node.is_some() || format.modifier == Modifier::Linear;
        let formats: Vec<Format> = formats.iter().filter(is_usable).copied().collect();
        Ok(Card {
            event_source,
            manager: DrmOutputManager::new(drm, allocator, exporter, Some(gbm), COLOR_FORMATS, formats),
            scanner: DrmScanner::new(),
            render_node,
            screens: HashMap::new(),
        })
    }

    fn prepare_gpu(&mut self, node: DrmNode, gbm: &GbmDevice<DrmDeviceFd>) -> Result<DrmNode, AnyError> {
        // The display is created from an open card and dropped before it.
        let display = unsafe { EGLDisplay::new(gbm.clone())? };
        let device = EGLDevice::device_for_display(&display)?;
        let render_node = if device.is_software() {
            if !self.cards.is_empty() {
                return Err("the card has no hardware drawing".into());
            }
            warn!("This card has no hardware drawing, so the processor draws the desktop");
            node.node_with_type(NodeType::Render).and_then(Result::ok).unwrap_or(node)
        } else {
            device.try_get_render_node().ok().flatten().unwrap_or(node)
        };
        self.gpus.as_mut().add_node(render_node, gbm.clone())?;
        if self.cards.is_empty() {
            self.primary = render_node;
        }
        Ok(render_node)
    }

    /// Looks for screens that were connected or disconnected.
    fn scan(&mut self, state: &mut Rwm, node: DrmNode) {
        let Some(card) = self.cards.get_mut(&node) else {
            return;
        };
        let events = match card.scanner.scan_connectors(card.manager.device()) {
            Ok(events) => events,
            Err(error) => {
                warn!(%error, "Could not look for screens");
                return;
            }
        };
        for event in events {
            match event {
                DrmScanEvent::Connected {
                    connector,
                    crtc: Some(crtc),
                } => {
                    let name = connector_name(&connector);
                    if let Err(error) = self.add_screen(state, node, connector, crtc) {
                        error!(%error, name, "Could not use a screen");
                    }
                }
                DrmScanEvent::Connected { connector, crtc: None } => {
                    warn!(name = connector_name(&connector), "The graphics card cannot drive another screen");
                }
                DrmScanEvent::Disconnected { crtc: Some(crtc), .. } => self.remove_screen(state, node, crtc),
                _ => {}
            }
        }
    }

    fn add_screen(&mut self, state: &mut Rwm, node: DrmNode, connector: connector::Info, crtc: crtc::Handle) -> Result<(), AnyError> {
        let card = self.cards.get_mut(&node).ok_or("the card is gone")?;
        let device = card.manager.device();
        if is_headset(device, connector.handle()) {
            info!(name = connector_name(&connector), "Skipped a headset");
            return Ok(());
        }
        let name = connector_name(&connector);
        let saved = state.config.displays.get(&name).cloned();
        let drm_mode = choose_mode(connector.modes(), saved.as_ref()).ok_or("the screen has no modes")?;
        let mode = Mode::from(drm_mode);
        let info = display_info::for_connector(device, connector.handle());
        let size_mm = connector.size().unwrap_or((0, 0));
        let unknown = || "Unknown".to_owned();
        let properties = PhysicalProperties {
            size: (size_mm.0 as i32, size_mm.1 as i32).into(),
            subpixel: connector.subpixel().into(),
            make: info.as_ref().and_then(|info| info.make()).unwrap_or_else(unknown),
            model: info.as_ref().and_then(|info| info.model()).unwrap_or_else(unknown),
            serial_number: info.as_ref().and_then(|info| info.serial()).unwrap_or_else(unknown),
        };
        let output = Output::new(name.clone(), properties);
        for known in connector.modes() {
            output.add_mode(Mode::from(*known));
        }
        output.set_preferred(mode);
        let scale = state.config.display_scale(&name).unwrap_or_else(|| automatic_scale(mode, size_mm));
        output.change_current_state(Some(mode), None, Some(Scale::Fractional(scale)), None);

        let mut planes = device.planes(&crtc)?;
        let driver = device.get_driver()?;
        if driver.name().to_string_lossy().contains("nvidia") {
            // The NVIDIA driver shows overlay planes incorrectly.
            planes.overlay.clear();
        }
        let render_node = card.render_node.unwrap_or(self.primary);
        let mut renderer = self.gpus.single_renderer(&render_node)?;
        let drm_output = card
            .manager
            .lock()
            .initialize_output::<_, ScreenElement<Renderer<'_>>>(
                crtc,
                drm_mode,
                &[connector.handle()],
                &output,
                Some(planes),
                &mut renderer,
                &DrmOutputRenderElements::default(),
            )
            .map_err(|error| error.to_string())?;
        drop(renderer);
        let feedback = drm_output.with_compositor(|compositor| {
            surface_feedback(&mut self.gpus, self.primary, render_node, compositor.surface())
                .inspect_err(|error| warn!(%error, "Windows cannot be shown without copying"))
                .ok()
        });
        info!(name, width = mode.size.w, height = mode.size.h, scale, "Screen connected");
        let global = output.create_global::<Rwm>(&state.display);
        state.space.map_output(&output, state.position_for_new_output(saved.as_ref()));
        card.screens.insert(
            crtc,
            Screen {
                output,
                global,
                drm_output,
                connector,
                feedback,
                needs_redraw: true,
                is_waiting: false,
                is_powered_off: false,
                program_gamma: None,
            },
        );
        Ok(())
    }

    fn remove_screen(&mut self, state: &mut Rwm, node: DrmNode, crtc: crtc::Handle) {
        let Some(card) = self.cards.get_mut(&node) else {
            return;
        };
        let Some(screen) = card.screens.remove(&crtc) else {
            return;
        };
        remove_output(state, screen);
        let Ok(mut renderer) = self.gpus.single_renderer(&card.render_node.unwrap_or(self.primary)) else {
            return;
        };
        let nothing = DrmOutputRenderElements::<_, ScreenElement<Renderer<'_>>>::default();
        if let Err(error) = card.manager.lock().try_to_restore_modifiers(&mut renderer, &nothing) {
            warn!(error = error.to_string(), "The other screens keep their slower picture format");
        }
    }

    fn apply_mode(&mut self, state: &mut Rwm, name: &str, saved: Option<&Display>) {
        let card = self
            .cards
            .values_mut()
            .find(|card| card.screens.values().any(|screen| screen.output.name() == name));
        let Some(card) = card else {
            return;
        };
        let render_node = card.render_node.unwrap_or(self.primary);
        let Some(screen) = card.screens.values_mut().find(|screen| screen.output.name() == name) else {
            return;
        };
        let Some(drm_mode) = choose_mode(screen.connector.modes(), saved) else {
            return;
        };
        let mode = Mode::from(drm_mode);
        if screen.output.current_mode() != Some(mode) {
            let Ok(mut renderer) = self.gpus.single_renderer(&render_node) else {
                return;
            };
            let nothing = DrmOutputRenderElements::<_, ScreenElement<Renderer<'_>>>::default();
            if let Err(error) = screen.drm_output.use_mode(drm_mode, &mut renderer, &nothing) {
                warn!(error = error.to_string(), name, "The screen did not accept the resolution");
                return;
            }
        }
        let size_mm = screen.connector.size().unwrap_or((0, 0));
        let scale = state.config.display_scale(name).unwrap_or_else(|| automatic_scale(mode, size_mm));
        screen
            .output
            .change_current_state(Some(mode), None, Some(Scale::Fractional(scale)), None);
        screen.needs_redraw = true;
    }
}

fn set_gamma(device: &DrmDevice, crtc: crtc::Handle, warmth: Warmth) -> std::io::Result<()> {
    let length = device.get_crtc(crtc)?.gamma_length();
    let Some(length) = NonZeroUsize::new(length as usize) else {
        return Err(std::io::ErrorKind::Unsupported.into());
    };
    let [red, green, blue] = warmth.map(|share| gamma_table(length, share));
    device.set_gamma(crtc, &red, &green, &blue)
}

fn connector_name(connector: &connector::Info) -> String {
    format!("{}-{}", connector.interface().as_str(), connector.interface_id())
}

fn remove_output(state: &mut Rwm, screen: Screen) {
    info!(name = screen.output.name(), "Screen disconnected");
    state.space.unmap_output(&screen.output);
    state.lock.output_removed(&screen.output);
    state.display.remove_global::<Rwm>(screen.global);
}

/// Returns whether a connector is a virtual reality headset instead of a screen.
fn is_headset(device: &DrmDevice, connector: connector::Handle) -> bool {
    let Ok(properties) = device.get_properties(connector) else {
        return false;
    };
    properties.into_iter().any(|(handle, value)| {
        let Ok(info) = device.get_property(handle) else {
            return false;
        };
        info.name().to_str() == Ok("non-desktop") && info.value_type().convert_value(value).as_boolean() == Some(true)
    })
}

fn surface_feedback(
    gpus: &mut GpuManager<GbmGlesBackend<GlesRenderer, DrmDeviceFd>>,
    primary: DrmNode,
    render_node: DrmNode,
    surface: &DrmSurface,
) -> Result<SurfaceFeedback, AnyError> {
    let primary_formats = gpus.single_renderer(&primary)?.dmabuf_formats();
    let render_formats = gpus.single_renderer(&render_node)?.dmabuf_formats();
    let drawable: FormatSet = primary_formats.iter().chain(render_formats.iter()).copied().collect();
    // Only formats that can also be drawn, because a window may stop covering the screen at any time.
    let overlay_formats = surface.planes().overlay.iter().flat_map(|plane| plane.formats.iter());
    let shown: FormatSet = surface.plane_info().formats.iter().chain(overlay_formats).copied().collect();
    let scanout_formats: FormatSet = shown.intersection(&drawable).copied().collect();

    let builder = DmabufFeedbackBuilder::new(primary.dev_id(), primary_formats);
    let render = builder
        .clone()
        .add_preference_tranche(render_node.dev_id(), TrancheFlags::Sampling, render_formats.clone(), 3..=6)
        .build()?;
    let scanout = builder
        .add_preference_tranche(surface.device_fd().dev_id()?, TrancheFlags::Scanout, scanout_formats, 4..=6)
        .add_preference_tranche(render_node.dev_id(), TrancheFlags::Sampling, render_formats, 4..=6)
        .build()?;
    Ok(SurfaceFeedback { render, scanout })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(width: i32, width_mm: u32) -> f64 {
        automatic_scale(
            Mode {
                size: (width, 1080).into(),
                refresh: DEFAULT_REFRESH_MHZ,
            },
            (width_mm, 200),
        )
    }

    #[test]
    fn dense_screens_are_scaled_up() {
        assert_eq!(scale(1920, 527), 1.0, "24 inch full HD");
        assert_eq!(scale(1920, 309), 1.25, "14 inch full HD");
        assert_eq!(scale(3840, 344), 2.25, "15 inch 4K");
        assert_eq!(scale(1920, 0), 1.0, "projector without a size");
    }
}
