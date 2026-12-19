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
    services::{CloseReason, audio::Audio},
    state::Rwm,
    ui::{
        overlays::{Notification, NotificationPanel, NotificationPart},
        panel::Painter,
        taskbar::TaskbarPart,
    },
};

const MAX_SHOWN: usize = 5;
const GAP_PX: i32 = 6;
const VOLUME_LEVEL_TIME: Duration = Duration::from_millis(1500);

pub struct ShownNotification {
    pub content: NotificationPanel,
    timer: Option<RegistrationToken>,
}

impl Rwm {
    /// Shows a notification, replacing the one with the same number.
    pub fn show_notification(&mut self, notification: Notification, timeout: Option<Duration>) {
        let id = notification.id;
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

    fn stop_timer(&self, timer: Option<RegistrationToken>) {
        if let Some(timer) = timer {
            self.handle.remove(timer);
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

    /// Shows the volume for a moment above its icon.
    pub fn show_volume_level(&mut self, audio: Audio) {
        let text = if audio.is_muted {
            "Muted".to_owned()
        } else {
            format!("Volume: {}%", audio.percent)
        };
        let name = if audio.is_muted { "volume-muted" } else { "volume" };
        // The icon may have changed with the volume, so the taskbar is painted first.
        self.update_shell();
        self.show_tooltip(text, TaskbarPart::Status(name));
        self.hide_tooltip_after(VOLUME_LEVEL_TIME);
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
