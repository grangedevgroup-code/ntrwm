//! Task View and the window pictures above the taskbar.

use smithay::input::keyboard::Keysym;

use crate::{
    action::WindowId,
    input::MouseButton,
    state::Rwm,
    ui::{
        gallery::{Gallery, GalleryEntry, GalleryKind, GalleryPart},
        taskbar::TaskbarPart,
        theme::Look,
    },
    windows::ManagedWindow,
};

pub fn gallery_entry(managed: &ManagedWindow) -> GalleryEntry {
    GalleryEntry {
        window: managed.id,
        title: managed.title.clone(),
        icon: managed.icon.clone(),
        size: managed.window.geometry().size,
    }
}

impl Rwm {
    pub fn toggle_task_view(&mut self) {
        let was_open = self.shell.has_gallery(GalleryKind::Overview);
        self.hide_hover();
        self.close_popups();
        self.shell.needs_update = true;
        if was_open {
            return;
        }
        let entries = self.windows.recent().map(gallery_entry).collect();
        self.shell.gallery = Some(Gallery::new(GalleryKind::Overview, entries));
    }

    pub fn task_view_key_pressed(&mut self, key: Keysym) {
        let Some(gallery) = &mut self.shell.gallery else {
            return;
        };
        self.shell.needs_update = true;
        match key {
            Keysym::Right | Keysym::Down | Keysym::Tab => gallery.step(true),
            Keysym::Left | Keysym::Up | Keysym::ISO_Left_Tab => gallery.step(false),
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                let chosen = gallery.selected();
                self.choose_from_gallery(chosen);
            }
            Keysym::Escape => self.choose_from_gallery(None),
            _ => {}
        }
    }

    /// Closes the window pictures and brings the chosen window to the front.
    fn choose_from_gallery(&mut self, chosen: Option<WindowId>) {
        self.shell.gallery = None;
        self.shell.needs_update = true;
        self.hide_hover();
        if chosen.is_some() {
            self.shell.is_dialog_active = false;
            self.focus_window(chosen);
        }
    }

    pub fn gallery_clicked(&mut self, part: GalleryPart, button: MouseButton) {
        match (part, button) {
            (GalleryPart::Window(id), MouseButton::Left) => self.choose_from_gallery(Some(id)),
            (GalleryPart::Close(id), MouseButton::Left) | (GalleryPart::Window(id), MouseButton::Middle) => self.close_window(id),
            (GalleryPart::Background, _) => self.choose_from_gallery(None),
            _ => {}
        }
    }

    /// Shows a window above its taskbar button. Returns false when the look only has text there.
    pub fn show_preview(&mut self, id: WindowId) -> bool {
        if self.theme().look == Look::Classic {
            return false;
        }
        let part = TaskbarPart::Task(id);
        let taskbar = self.active_output().and_then(|output| self.shell.taskbars.get(&output.name()));
        let anchor = taskbar.and_then(|taskbar| taskbar.part_rect(part));
        let entry = self.windows.get(id).map(gallery_entry);
        let (Some(anchor), Some(entry)) = (anchor, entry) else {
            return false;
        };
        self.shell.gallery = Some(Gallery::new(GalleryKind::Preview, vec![entry]).above(anchor));
        self.shell.needs_update = true;
        true
    }
}
