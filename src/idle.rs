//! Turns the screens off after a while without input.

use std::{collections::HashSet, time::Duration};

use smithay::reexports::{
    calloop::{
        RegistrationToken,
        timer::{TimeoutAction, Timer},
    },
    wayland_server::{Resource, protocol::wl_surface::WlSurface},
};
use tracing::warn;

use crate::{
    action::{Action, PowerCommand},
    state::Rwm,
};

const SECONDS_PER_MINUTE: u64 = 60;

#[derive(Default)]
pub struct Idle {
    /// Surfaces that keep the screen on, such as a playing video.
    pub inhibitors: HashSet<WlSurface>,
    last_input: Duration,
    timer: Option<RegistrationToken>,
    screens_are_off: bool,
    /// Set when the user chose to keep the computer awake and unlocked.
    pub is_kept_awake: bool,
}

impl Idle {
    pub fn screens_are_off(&self) -> bool {
        self.screens_are_off
    }
}

impl Rwm {
    /// Notes that the user did something and turns the screens back on.
    pub fn note_activity(&mut self) {
        self.idle.last_input = self.now();
        let seat = self.seat.clone();
        self.protocols.idle_notifier.notify_activity(&seat);
        if std::mem::take(&mut self.idle.screens_are_off) {
            self.backend.turn_screens_on();
            self.restart_idle_timer();
            self.start_clock();
        }
    }

    /// Keeps the screens on and unlocked until the user changes it back.
    pub fn keep_awake(&mut self, is_on: bool) {
        self.idle.is_kept_awake = is_on;
        self.services.keep_awake(is_on);
        self.update_idle_inhibition();
        self.shell.needs_update = true;
    }

    pub fn update_idle_inhibition(&mut self) {
        self.idle.inhibitors.retain(Resource::is_alive);
        self.protocols
            .idle_notifier
            .set_is_inhibited(self.idle.is_kept_awake || !self.idle.inhibitors.is_empty());
        self.idle.last_input = self.now();
    }

    fn screen_off_delay(&self) -> Option<Duration> {
        let minutes = u64::from(self.config.screen_off_minutes);
        (minutes > 0).then(|| Duration::from_secs(minutes * SECONDS_PER_MINUTE))
    }

    /// Starts one timer that checks the time of the last input when it ends.
    pub fn restart_idle_timer(&mut self) {
        if let Some(timer) = self.idle.timer.take() {
            self.handle.remove(timer);
        }
        let Some(delay) = self.screen_off_delay() else {
            return;
        };
        let timer = self
            .handle
            .insert_source(Timer::from_duration(delay), |_, _, state| state.idle_timer_ended());
        self.idle.timer = timer
            .inspect_err(|error| warn!(%error, "The screens will not turn off by themselves"))
            .ok();
    }

    fn idle_timer_ended(&mut self) -> TimeoutAction {
        let Some(delay) = self.screen_off_delay() else {
            self.idle.timer = None;
            return TimeoutAction::Drop;
        };
        self.idle.inhibitors.retain(Resource::is_alive);
        if self.idle.is_kept_awake || !self.idle.inhibitors.is_empty() {
            return TimeoutAction::ToDuration(delay);
        }
        let quiet_time = self.now().saturating_sub(self.idle.last_input);
        if quiet_time < delay {
            return TimeoutAction::ToDuration(delay - quiet_time);
        }
        self.idle.timer = None;
        if self.config.lock_with_screen_off && !self.lock.is_locked() {
            self.perform(Action::Power(PowerCommand::Lock));
        }
        self.idle.screens_are_off = self.backend.turn_screens_off();
        TimeoutAction::Drop
    }
}
