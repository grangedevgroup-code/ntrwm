//! The locked screen. A separate program asks for the password.

use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::PathBuf,
    time::Duration,
};

use smithay::{
    output::Output,
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    },
    wayland::session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
};
use tracing::warn;

use crate::state::Rwm;

/// How long the lock program may take until its window appears.
const LOCK_PROGRAM_START_TIME: Duration = Duration::from_secs(3);
const LOCK_MARKER_NAME: &str = "ntrwm-locked";

/// Returns the file whose presence means the screen was locked when the desktop stopped.
fn lock_marker() -> Option<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR").map(|folder| PathBuf::from(folder).join(LOCK_MARKER_NAME))
}

#[derive(Default)]
pub struct Lock {
    is_locked: bool,
    surfaces: HashMap<String, LockSurface>,
    /// Waits until every screen hides the desktop.
    confirmation: Option<(SessionLocker, HashSet<String>)>,
    is_restart_planned: bool,
}

impl Lock {
    pub fn is_locked(&self) -> bool {
        self.is_locked
    }

    pub fn surface(&self, output: &Output) -> Option<&WlSurface> {
        self.surfaces
            .get(&output.name())
            .filter(|surface| surface.alive())
            .map(LockSurface::wl_surface)
    }

    pub fn focus_surface(&self, output: Option<&Output>) -> Option<WlSurface> {
        let preferred = output.and_then(|output| self.surface(output));
        preferred
            .or_else(|| self.surfaces.values().find(|surface| surface.alive()).map(LockSurface::wl_surface))
            .cloned()
    }

    /// Returns whether the program that asks for the password is gone.
    pub fn is_abandoned(&self) -> bool {
        self.is_locked && !self.surfaces.values().any(LockSurface::alive)
    }

    /// Tells the lock program that the desktop is hidden once all screens have been drawn. Returns whether it did.
    pub fn output_drawn(&mut self, output: &Output) -> bool {
        let Some((_, waiting)) = &mut self.confirmation else {
            return false;
        };
        waiting.remove(&output.name());
        if waiting.is_empty()
            && let Some((locker, _)) = self.confirmation.take()
        {
            locker.lock();
            return true;
        }
        false
    }

    pub fn output_removed(&mut self, output: &Output) {
        self.surfaces.remove(&output.name());
        self.output_drawn(output);
    }
}

impl Rwm {
    /// Locks the screen at start when the desktop stopped while it was locked.
    pub fn resume_lock(&mut self) {
        let was_locked = lock_marker().is_some_and(|marker| marker.exists());
        if self.backend.is_nested() || !was_locked {
            return;
        }
        warn!("The desktop started again while the screen was locked, so it stays locked");
        self.lock.is_locked = true;
        self.start_lock_program();
    }

    /// Removes the lock mark when the desktop closes on purpose.
    pub fn forget_lock(&self) {
        self.remember_lock(false);
    }

    fn remember_lock(&self, is_locked: bool) {
        let Some(marker) = lock_marker().filter(|_| !self.backend.is_nested()) else {
            return;
        };
        let result = if is_locked {
            fs::write(&marker, b"")
        } else {
            fs::remove_file(&marker)
        };
        match result {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                warn!(%error, "Could not note whether the screen is locked");
            }
            _ => {}
        }
    }

    /// Starts the lock program again if it crashed, so the user can still type the password.
    pub fn restart_lock_program_if_gone(&mut self) {
        if !self.lock.is_abandoned() || std::mem::replace(&mut self.lock.is_restart_planned, true) {
            return;
        }
        let timer = self
            .handle
            .insert_source(Timer::from_duration(LOCK_PROGRAM_START_TIME), |_, (), state| {
                state.lock.is_restart_planned = false;
                if state.lock.is_abandoned() {
                    state.start_lock_program();
                }
                TimeoutAction::Drop
            });
        if let Err(error) = timer {
            warn!(%error, "Could not watch the lock program");
        }
    }
}

impl SessionLockHandler for Rwm {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.protocols.session_lock
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        self.close_popups();
        self.cancel_drag();
        self.lock.is_locked = true;
        self.remember_lock(true);
        self.lock.surfaces.clear();
        let screens = self.space.outputs().map(Output::name).collect();
        self.lock.confirmation = Some((confirmation, screens));
        self.update_keyboard_focus();
        self.queue_redraw_all();
    }

    fn unlock(&mut self) {
        self.lock = Lock::default();
        self.remember_lock(false);
        self.update_keyboard_focus();
        self.refresh_pointer_focus();
        self.queue_redraw_all();
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(output) = Output::from_resource(&output) else {
            return;
        };
        let Some(screen) = self.space.output_geometry(&output) else {
            return;
        };
        surface.with_pending_state(|state| state.size = Some((screen.size.w as u32, screen.size.h as u32).into()));
        surface.send_configure();
        self.lock.surfaces.insert(output.name(), surface);
        self.update_keyboard_focus();
    }
}
