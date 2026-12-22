//! The state shared by every part of the window manager.

use std::{
    process::Child,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use smithay::{
    desktop::{PopupManager, Space, Window, layer_map_for_output},
    input::{
        Seat, SeatState,
        keyboard::{KeyboardHandle, XkbConfig},
        pointer::PointerHandle,
    },
    output::Output,
    reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeMode,
    reexports::{
        calloop::{
            Interest, LoopHandle, LoopSignal, Mode, PostAction, RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::{
            Client, Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Clock, Monotonic},
    wayland::{
        alpha_modifier::AlphaModifierState,
        compositor::{CompositorClientState, CompositorState},
        content_type::ContentTypeState,
        cursor_shape::CursorShapeManagerState,
        dmabuf::{DmabufGlobal, DmabufState},
        drm_syncobj::DrmSyncobjState,
        fifo::FifoManagerState,
        fixes::FixesState,
        fractional_scale::FractionalScaleManagerState,
        idle_inhibit::IdleInhibitManagerState,
        idle_notify::IdleNotifierState,
        image_capture_source::{ImageCaptureSourceState, OutputCaptureSourceState, ToplevelCaptureSourceState},
        image_copy_capture::ImageCopyCaptureState,
        input_method::InputMethodManagerState,
        keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState,
        output::OutputManagerState,
        pointer_constraints::PointerConstraintsState,
        pointer_gestures::PointerGesturesState,
        pointer_warp::PointerWarpManager,
        presentation::PresentationState,
        relative_pointer::RelativePointerManagerState,
        security_context::{SecurityContext, SecurityContextState},
        selection::{
            data_device::DataDeviceState, ext_data_control::DataControlState as ExtDataControlState,
            primary_selection::PrimarySelectionState, wlr_data_control::DataControlState,
        },
        session_lock::SessionLockManagerState,
        shell::{
            kde::decoration::KdeDecorationState,
            wlr_layer::WlrLayerShellState,
            xdg::{XdgShellState, decoration::XdgDecorationState},
        },
        shm::ShmState,
        single_pixel_buffer::SinglePixelBufferState,
        socket::ListeningSocketSource,
        tablet_manager::TabletManagerState,
        text_input::TextInputManagerState,
        viewporter::ViewporterState,
        virtual_keyboard::VirtualKeyboardManagerState,
        virtual_pointer::VirtualPointerManagerState,
        xdg_activation::XdgActivationState,
        xdg_foreign::XdgForeignState,
        xdg_system_bell::XdgSystemBellState,
        xdg_toplevel_icon::XdgToplevelIconManager,
        xdg_toplevel_tag::XdgToplevelTagManager,
        xwayland_keyboard_grab::XWaylandKeyboardGrabState,
        xwayland_shell::XWaylandShellState,
    },
};
use tracing::{error, warn};

use crate::{
    action::Page,
    backend::Backend,
    capture::Captures,
    clock::{self, Day},
    config::Config,
    cursor::Cursors,
    gamma_control::GammaControls,
    handlers::DndIcon,
    idle::Idle,
    input::InputState,
    lock::Lock,
    output_management::OutputManagement,
    screencopy::Screencopies,
    services::{Services, battery},
    shell::Shell,
    toplevels::Toplevels,
    ui::theme::Theme,
    windows::Windows,
    xwayland::Xwayland,
};

/// Set when a program closed and may have taken its clipboard with it.
static HAS_CLOSED_CLIENT: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct ClientState {
    pub compositor: CompositorClientState,
    /// Set for programs that run in a sandbox.
    pub security_context: Option<SecurityContext>,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}

    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {
        HAS_CLOSED_CLIENT.store(true, Ordering::Release);
    }
}

/// Sandboxed programs cannot watch the screen or other programs' input.
pub fn is_trusted(client: &Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_none_or(|state| state.security_context.is_none())
}

/// State the protocol library keeps for each Wayland interface.
pub struct Protocols {
    pub compositor: CompositorState,
    pub data_device: DataDeviceState,
    pub primary_selection: PrimarySelectionState,
    pub data_control: DataControlState,
    pub ext_data_control: ExtDataControlState,
    pub dmabuf: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    pub syncobj: Option<DrmSyncobjState>,
    pub idle_notifier: IdleNotifierState<Rwm>,
    pub image_copy_capture: ImageCopyCaptureState,
    pub kde_decoration: KdeDecorationState,
    pub layer_shell: WlrLayerShellState,
    pub output_capture_source: OutputCaptureSourceState,
    pub toplevel_capture_source: ToplevelCaptureSourceState,
    pub seat: SeatState<Rwm>,
    pub session_lock: SessionLockManagerState,
    pub shm: ShmState,
    pub shortcuts_inhibit: KeyboardShortcutsInhibitState,
    pub xdg_activation: XdgActivationState,
    pub xdg_foreign: XdgForeignState,
    pub xdg_shell: XdgShellState,
    pub xwayland_shell: XWaylandShellState,
}

impl Protocols {
    fn new(display: &DisplayHandle, handle: &LoopHandle<'static, Rwm>, clock: &Clock<Monotonic>) -> Self {
        // These keep working after their state object is dropped.
        AlphaModifierState::new::<Rwm>(display);
        ContentTypeState::new::<Rwm>(display);
        CursorShapeManagerState::new::<Rwm>(display);
        FifoManagerState::new::<Rwm>(display);
        FixesState::new::<Rwm>(display);
        FractionalScaleManagerState::new::<Rwm>(display);
        IdleInhibitManagerState::new::<Rwm>(display);
        ImageCaptureSourceState::new();
        InputMethodManagerState::new::<Rwm, _>(display, is_trusted);
        OutputManagerState::new_with_xdg_output::<Rwm>(display);
        PointerConstraintsState::new::<Rwm>(display);
        PointerGesturesState::new::<Rwm>(display);
        PointerWarpManager::new::<Rwm>(display);
        PresentationState::new::<Rwm>(display, clock.id() as u32);
        RelativePointerManagerState::new::<Rwm>(display);
        SecurityContextState::new::<Rwm, _>(display, is_trusted);
        SinglePixelBufferState::new::<Rwm>(display);
        TabletManagerState::new::<Rwm>(display);
        TextInputManagerState::new::<Rwm>(display);
        ViewporterState::new::<Rwm>(display);
        VirtualKeyboardManagerState::new::<Rwm, _>(display, is_trusted);
        VirtualPointerManagerState::new::<Rwm, _>(display, is_trusted);
        XWaylandKeyboardGrabState::new::<Rwm>(display);
        XdgDecorationState::new::<Rwm>(display);
        XdgSystemBellState::new::<Rwm>(display);
        XdgToplevelIconManager::new::<Rwm>(display);
        XdgToplevelTagManager::new::<Rwm>(display);

        let primary_selection = PrimarySelectionState::new::<Rwm>(display);
        Self {
            compositor: CompositorState::new::<Rwm>(display),
            data_device: DataDeviceState::new::<Rwm>(display),
            data_control: DataControlState::new::<Rwm, _>(display, Some(&primary_selection), is_trusted),
            ext_data_control: ExtDataControlState::new::<Rwm, _>(display, Some(&primary_selection), is_trusted),
            primary_selection,
            dmabuf: DmabufState::new(),
            dmabuf_global: None,
            syncobj: None,
            idle_notifier: IdleNotifierState::new(display, handle.clone()),
            image_copy_capture: ImageCopyCaptureState::new_with_filter::<Rwm, _>(display, is_trusted),
            kde_decoration: KdeDecorationState::new::<Rwm>(display, KdeMode::Server),
            layer_shell: WlrLayerShellState::new::<Rwm>(display),
            output_capture_source: OutputCaptureSourceState::new::<Rwm>(display),
            toplevel_capture_source: ToplevelCaptureSourceState::new_with_filter::<Rwm, _>(display, is_trusted),
            seat: SeatState::new(),
            session_lock: SessionLockManagerState::new::<Rwm, _>(display, is_trusted),
            shm: ShmState::new::<Rwm>(display, Vec::new()),
            shortcuts_inhibit: KeyboardShortcutsInhibitState::new::<Rwm>(display),
            xdg_activation: XdgActivationState::new::<Rwm>(display),
            xdg_foreign: XdgForeignState::new::<Rwm>(display),
            xdg_shell: XdgShellState::new::<Rwm>(display),
            xwayland_shell: XWaylandShellState::new::<Rwm>(display),
        }
    }
}

pub struct Rwm {
    pub display: DisplayHandle,
    pub handle: LoopHandle<'static, Rwm>,
    pub signal: LoopSignal,
    pub socket_name: String,
    pub backend: Backend,
    pub protocols: Protocols,
    pub clock: Clock<Monotonic>,
    pub space: Space<Window>,
    pub popups: PopupManager,
    pub seat: Seat<Rwm>,
    pub pointer: PointerHandle<Rwm>,
    pub keyboard: KeyboardHandle<Rwm>,
    pub input: InputState,
    pub cursors: Cursors,
    pub dnd_icon: Option<DndIcon>,
    pub windows: Windows,
    pub shell: Shell,
    pub lock: Lock,
    pub idle: Idle,
    pub captures: Captures,
    pub toplevels: Toplevels,
    pub screencopies: Screencopies,
    pub output_management: OutputManagement,
    pub gamma_controls: GammaControls,
    pub xwayland: Xwayland,
    pub services: Services,
    /// Programs started by the desktop that still run.
    pub children: Vec<Child>,
    pub is_session_ready: bool,
    clock_timer: Option<RegistrationToken>,
    /// The last minute whose events were announced.
    pub reminded_until: (Day, u32),
    /// Whether the night light schedule was on when it was last checked.
    pub night_is_scheduled: Option<bool>,
    /// The minute in which the battery and time zone were read.
    refreshed_minute: u64,
    /// Kinds of data the clipboard offers now.
    pub clipboard_types: Vec<String>,
    /// Set while the newest entry of the clipboard history is what a program offers.
    pub has_kept_text: bool,
    /// Set when a redraw was asked for while the screens were being drawn.
    is_redraw_waiting: bool,
    pub config: Config,
}

impl Rwm {
    pub fn new(
        display: Display<Rwm>,
        handle: LoopHandle<'static, Rwm>,
        signal: LoopSignal,
        config: Config,
        services: Services,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let display_handle = display.handle();
        let clock = Clock::new();
        let mut protocols = Protocols::new(&display_handle, &handle, &clock);
        let toplevels = Toplevels::new(&display_handle);
        crate::screencopy::create_global(&display_handle);
        crate::output_management::create_globals(&display_handle);
        crate::gamma_control::create_global(&display_handle);
        let socket_name = listen(display, &handle)?;

        let mut seat = protocols.seat.new_wl_seat(&display_handle, "seat0");
        let pointer = seat.add_pointer();
        seat.add_touch();
        let keys = &config.keyboard;
        let keyboard = seat
            .add_keyboard(xkb_config(&config), keys.repeat_delay_ms, keys.repeats_per_second)
            .or_else(|error| {
                warn!(%error, "The keyboard layout in the settings does not work, using the default");
                seat.add_keyboard(XkbConfig::default(), keys.repeat_delay_ms, keys.repeats_per_second)
            })?;

        Ok(Self {
            display: display_handle,
            signal,
            socket_name,
            backend: Backend::None,
            protocols,
            clock,
            space: Space::default(),
            popups: PopupManager::default(),
            seat,
            pointer,
            keyboard,
            input: InputState::default(),
            cursors: Cursors::load(),
            dnd_icon: None,
            windows: Windows::default(),
            shell: Shell::new(&config),
            lock: Lock::default(),
            idle: Idle::default(),
            captures: Captures::default(),
            toplevels,
            screencopies: Screencopies::default(),
            output_management: OutputManagement::default(),
            gamma_controls: GammaControls::default(),
            xwayland: Xwayland::default(),
            services,
            children: Vec::new(),
            is_session_ready: false,
            clock_timer: None,
            reminded_until: clock::now_in_minutes(),
            night_is_scheduled: None,
            refreshed_minute: 0,
            clipboard_types: Vec::new(),
            has_kept_text: false,
            is_redraw_waiting: false,
            config,
            handle,
        })
    }

    /// Runs after every batch of events. Nothing is drawn unless something changed.
    pub fn after_events(&mut self) {
        self.drop_dead_windows();
        self.space.refresh();
        self.popups.cleanup();
        if std::mem::take(&mut self.input.is_pointer_focus_stale) {
            self.refresh_pointer_focus();
        }
        self.update_pointer_constraint();
        let outputs: Vec<_> = self.space.outputs().cloned().collect();
        for output in &outputs {
            layer_map_for_output(output).cleanup();
        }
        if std::mem::take(&mut self.shell.needs_update) && self.update_shell() {
            self.queue_redraw_all();
        }
        self.draw_queued_outputs();
        if std::mem::take(&mut self.is_redraw_waiting) {
            self.queue_redraw_all();
        }
        self.restart_lock_program_if_gone();
        self.publish_toplevels();
        self.publish_output_heads();
        self.drop_gamma_controls_of_removed_screens();
        if HAS_CLOSED_CLIENT.swap(false, Ordering::AcqRel) {
            self.keep_lost_clipboard();
        }
        if let Err(error) = self.display.flush_clients() {
            error!(%error, "Could not send events to programs");
        }
    }

    pub fn queue_redraw_all(&mut self) {
        self.is_redraw_waiting |= self.backend.is_none();
        self.backend.queue_redraw_all();
    }

    /// Redraws the screens that show a surface.
    pub fn queue_redraw_for(&mut self, surface: &WlSurface) {
        let window = self.windows.by_surface(surface).map(|managed| managed.window.clone());
        let outputs = window.map(|window| self.space.outputs_for_element(&window)).unwrap_or_default();
        if outputs.is_empty() || self.backend.is_none() {
            self.queue_redraw_all();
        }
        for output in &outputs {
            self.backend.queue_redraw(output);
        }
    }

    /// Returns the screen the pointer is on.
    pub fn active_output(&self) -> Option<Output> {
        let position = self.pointer.current_location();
        self.space
            .output_under(position)
            .next()
            .or_else(|| self.space.outputs().next())
            .cloned()
    }

    /// Updates the clock, and once a minute what else changes with time.
    pub fn clock_ticked(&mut self) {
        self.shell.needs_update = true;
        let minute = clock::current_minute();
        if std::mem::replace(&mut self.refreshed_minute, minute) != minute {
            clock::refresh_time_zone();
            self.services.battery = battery::read();
            self.reap_children();
            self.remind_of_events();
            self.follow_night_schedule();
        }
    }

    /// Wakes up at the start of every minute, and every second while a clock with seconds is on screen.
    pub fn start_clock(&mut self) {
        if let Some(timer) = self.clock_timer.take() {
            self.handle.remove(timer);
        }
        let timer = Timer::from_duration(self.until_clock_changes());
        let started = self.handle.insert_source(timer, |_, (), state| {
            state.clock_ticked();
            TimeoutAction::ToDuration(state.until_clock_changes())
        });
        self.clock_timer = started.inspect_err(|error| error!(%error, "The clock will not change")).ok();
    }

    fn until_clock_changes(&self) -> Duration {
        let shows_seconds = self.shell.flyout.as_ref().is_some_and(|flyout| flyout.page() == Page::Calendar);
        if shows_seconds && !self.idle.screens_are_off() {
            clock::until_next_second()
        } else {
            clock::until_next_minute()
        }
    }

    pub fn theme(&self) -> Theme {
        self.shell.painter.theme
    }

    pub fn now(&self) -> Duration {
        self.clock.now().into()
    }
}

pub fn xkb_config(config: &Config) -> XkbConfig<'_> {
    let keys = &config.keyboard;
    XkbConfig {
        layout: &keys.layout,
        variant: &keys.variant,
        options: (!keys.options.is_empty()).then(|| keys.options.clone()),
        ..XkbConfig::default()
    }
}

/// Accepts programs on a new Wayland socket and returns its name.
fn listen(display: Display<Rwm>, handle: &LoopHandle<'static, Rwm>) -> Result<String, Box<dyn std::error::Error>> {
    let socket = ListeningSocketSource::new_auto()?;
    let name = socket.socket_name().to_string_lossy().into_owned();
    handle.insert_source(socket, |stream, _, state| {
        if let Err(error) = state.display.insert_client(stream, Arc::new(ClientState::default())) {
            warn!(%error, "A program could not connect");
        }
    })?;
    handle.insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, state| {
        // The display lives as long as the event source, so it is never dropped while in use.
        unsafe { display.get_mut() }.dispatch_clients(state)?;
        Ok(PostAction::Continue)
    })?;
    Ok(name)
}
