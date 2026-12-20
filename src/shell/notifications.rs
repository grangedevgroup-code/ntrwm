//! Messages from programs in the corner above the clock.

use std::{path::PathBuf, time::Duration};

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    reexports::calloop::{
        RegistrationToken,
        timer::{TimeoutAction, Timer},
    },
    utils::{Point, Rectangle, Transform},
};
use tracing::warn;

use super::Wallpaper;
use crate::{
    clock,
    services::{Audio, CloseReason, SoundSide},
    state::Rwm,
    ui::{
        level::Level,
        overlays::{Notification, NotificationPanel, NotificationPart},
        panel::Painter,
    },
};

/// Programs get lower numbers, counted from one.
const FIRST_EVENT_ID: u32 = u32::MAX / 2;
const MAX_SHOWN: usize = 5;
const GAP_PX: i32 = 6;
const MAX_HISTORY: usize = 50;
const LEVEL_TIME: Duration = Duration::from_millis(1500);

pub struct ShownNotification {
    pub content: NotificationPanel,
    timer: Option<RegistrationToken>,
}

impl Rwm {
    /// Shows a notification, replacing the one with the same number.
    pub fn show_notification(&mut self, notification: Notification, timeout: Option<Duration>) {
        let id = notification.id;
        self.remember_notification(&notification);
        if self.shell.is_quiet {
            return;
        }
        let timer = timeout.and_then(|timeout| {
            let timer = Timer::from_duration(timeout);
            let expire = move |_, (): &mut (), state: &mut Rwm| {
                state.dismiss_notification(id, CloseReason::Expired);
                TimeoutAction::Drop
            };
            self.handle
                .insert_source(timer, expire)
                .inspect_err(|error| warn!(%error, "A notification will stay open"))
                .ok()
        });
        let shown = ShownNotification {
            content: NotificationPanel::new(notification),
            timer,
        };
        let existing = self
            .shell
            .notifications
            .iter()
            .position(|shown| shown.content.notification.id == id);
        match existing {
            Some(index) => {
                let old = std::mem::replace(&mut self.shell.notifications[index], shown);
                self.stop_timer(old.timer);
                self.queue_redraw_all();
            }
            None => self.shell.notifications.push(shown),
        }
        if self.shell.notifications.len() > MAX_SHOWN {
            let oldest = self.shell.notifications[0].content.notification.id;
            self.dismiss_notification(oldest, CloseReason::Expired);
        }
        self.shell.needs_update = true;
    }

    fn remember_notification(&mut self, notification: &Notification) {
        let history = &mut self.shell.notification_history;
        history.retain(|(_, old)| old.id != notification.id);
        history.push((
            clock::time_label(self.config.clock_24_hours, clock::Seconds::Hidden),
            notification.clone(),
        ));
        if history.len() > MAX_HISTORY {
            history.remove(0);
        }
        self.shell.needs_update = true;
    }

    fn stop_timer(&self, timer: Option<RegistrationToken>) {
        if let Some(timer) = timer {
            self.handle.remove(timer);
        }
    }

    /// Announces the events that started since the last call.
    pub fn remind_of_events(&mut self) {
        let now = clock::now_in_minutes();
        let last = std::mem::replace(&mut self.reminded_until, now);
        for event in self.shell.agenda.due(last, now) {
            let time = event.minute.map(|minute| clock::minute_label(minute, self.config.clock_24_hours));
            let notification = Notification {
                id: FIRST_EVENT_ID + event.id as u32,
                app: "Calendar".to_owned(),
                icon: "office-calendar".to_owned(),
                title: event.title,
                body: time.unwrap_or_else(|| "Today".to_owned()),
                actions: Vec::new(),
            };
            self.show_notification(notification, None);
        }
    }

    pub fn remove_notification(&mut self, id: u32) {
        let Some(index) = self
            .shell
            .notifications
            .iter()
            .position(|shown| shown.content.notification.id == id)
        else {
            return;
        };
        let removed = self.shell.notifications.remove(index);
        self.stop_timer(removed.timer);
        self.shell.needs_update = true;
    }

    fn dismiss_notification(&mut self, id: u32, reason: CloseReason) {
        self.remove_notification(id);
        self.services.notification_closed(id, reason);
    }

    pub fn notification_clicked(&mut self, id: u32, part: NotificationPart) {
        let Some(shown) = self.shell.notifications.iter().find(|shown| shown.content.notification.id == id) else {
            return;
        };
        let notification = &shown.content.notification;
        let action = match part {
            NotificationPart::Close => None,
            NotificationPart::Action(index) => notification.buttons().nth(index).map(|(name, _)| name.clone()),
            NotificationPart::Body => notification
                .actions
                .iter()
                .find(|(name, _)| name == "default")
                .map(|(name, _)| name.clone()),
        };
        if let Some(action) = action {
            self.services.notification_action(id, action);
        }
        self.dismiss_notification(id, CloseReason::Dismissed);
    }

    pub fn update_notifications(&mut self, painter: &Painter) -> bool {
        let Some(output) = self.space.outputs().next().cloned() else {
            return false;
        };
        let area = self.work_area(&output);
        let scale = output.current_scale().fractional_scale();
        let mut corner = area.loc + Point::from((area.size.w - GAP_PX, area.size.h - GAP_PX));
        let mut has_changed = false;
        for shown in self.shell.notifications.iter_mut().rev() {
            let (is_different, height) = shown.content.repaint(painter, corner, scale);
            has_changed |= is_different;
            corner.y -= height + GAP_PX;
        }
        has_changed
    }

    pub fn show_sound_level(&mut self, side: SoundSide, level: Audio) {
        let icon = match (side, level.is_muted) {
            (SoundSide::Speakers, false) => "volume",
            (SoundSide::Speakers, true) => "volume-muted",
            (SoundSide::Microphone, false) => "microphone",
            (SoundSide::Microphone, true) => "microphone-muted",
        };
        self.show_level(Level {
            icon,
            percent: level.percent,
            is_off: level.is_muted,
        });
    }

    /// Shows a level for a moment. The open tray panel already shows it.
    pub fn show_level(&mut self, level: Level) {
        let Some(output) = self.active_output().filter(|_| self.shell.flyout.is_none()) else {
            return;
        };
        let (area, scale) = (self.work_area(&output), output.current_scale().fractional_scale());
        let painter = self.shell.painter.clone();
        self.shell.level.show(&painter, level, area, scale);
        let old_timer = self.shell.level.timer.take();
        self.stop_timer(old_timer);
        let timer = self.handle.insert_source(Timer::from_duration(LEVEL_TIME), |_, (), state| {
            state.shell.level.timer = None;
            state.shell.level.panel.hide();
            state.queue_redraw_all();
            TimeoutAction::Drop
        });
        self.shell.level.timer = timer.inspect_err(|error| warn!(%error, "The level will stay open")).ok();
        self.queue_redraw_all();
    }

    pub fn wallpaper_loaded(&mut self, output: String, path: PathBuf, size_px: (i32, i32), pixels: &[u8]) {
        if path.as_os_str() != self.config.wallpaper.as_str() {
            return;
        }
        let opaque = Some(vec![Rectangle::from_size(size_px.into())]);
        let buffer = MemoryRenderBuffer::from_slice(pixels, Fourcc::Xrgb8888, size_px, 1, Transform::Normal, opaque);
        self.shell.wallpapers.insert(output, Wallpaper { path, size_px, buffer });
        self.queue_redraw_all();
    }
}
