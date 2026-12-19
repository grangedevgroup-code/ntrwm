//! The clipboard, its history, and files that were cut or copied on the desktop.

use std::{
    fs::File,
    io::{ErrorKind, Read, Write},
    os::fd::OwnedFd,
    thread,
};

use rustix::pipe::{PipeFlags, pipe_with};
use smithay::{
    reexports::calloop::{Interest, Mode, PostAction, generic::Generic},
    wayland::selection::{
        SelectionTarget,
        data_device::{
            SelectionRequestError, clear_data_device_selection, current_data_device_selection_userdata,
            request_data_device_client_selection, set_data_device_selection,
        },
    },
};
use tracing::{debug, warn};

use crate::{
    files::{COPIED_FILES_TYPE, CopiedFiles, FILE_LIST_TYPE},
    state::Rwm,
};

const TEXT_TYPES: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
/// Password managers mark their text with this type so that it is not kept.
const SECRET_TYPE: &str = "x-kde-passwordManagerHint";
const MAX_HISTORY: usize = 25;
const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;

/// Clipboard data that does not come from a Wayland program.
#[derive(Clone, Debug)]
pub enum ClipboardSource {
    X11,
    Files(CopiedFiles),
    Text(String),
}

impl Rwm {
    pub fn can_paste_files(&self) -> bool {
        self.clipboard_types
            .iter()
            .any(|kind| kind == COPIED_FILES_TYPE || kind == FILE_LIST_TYPE)
    }

    pub fn copy_files(&mut self, files: CopiedFiles) {
        let kinds = [COPIED_FILES_TYPE, FILE_LIST_TYPE, TEXT_TYPES[0]];
        self.offer_to_programs(&kinds, ClipboardSource::Files(files));
    }

    pub fn copy_text(&mut self, text: String) {
        self.remember_text(text.clone());
        self.offer_to_programs(&TEXT_TYPES, ClipboardSource::Text(text));
    }

    fn offer_to_programs(&mut self, kinds: &[&str], source: ClipboardSource) {
        let kinds: Vec<String> = kinds.iter().map(|kind| (*kind).to_owned()).collect();
        self.clipboard_types = kinds.clone();
        self.has_kept_text = false;
        self.xwayland.offer_selection(SelectionTarget::Clipboard, Some(kinds.clone()));
        set_data_device_selection(&self.display, &self.seat, kinds, source);
    }

    /// Notes what a program offers and keeps its text in the history.
    pub fn clipboard_changed(&mut self, kinds: Option<Vec<String>>) {
        self.clipboard_types = kinds.unwrap_or_default();
        let is_secret = self.clipboard_types.iter().any(|kind| kind == SECRET_TYPE);
        self.has_kept_text = false;
        if is_secret || self.clipboard_types.is_empty() || self.can_paste_files() {
            return;
        }
        self.handle.insert_idle(|state| {
            state.read_clipboard(&TEXT_TYPES, |state, text| {
                state.remember_text(text);
                state.has_kept_text = true;
            });
        });
    }

    /// Offers copied text again after the program it came from closed.
    pub fn keep_lost_clipboard(&mut self) {
        if !std::mem::take(&mut self.has_kept_text) {
            return;
        }
        let Ok(nowhere) = File::options().write(true).open("/dev/null") else {
            return;
        };
        // A program never offers an empty kind, so this only tells whether there is still a clipboard.
        let request = request_data_device_client_selection(&self.seat, String::new(), nowhere.into());
        if !matches!(request, Err(SelectionRequestError::NoSelection)) {
            self.has_kept_text = true;
        } else if let Some(text) = self.shell.clipboard_history.first().cloned() {
            self.copy_text(text);
        }
    }

    fn remember_text(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let history = &mut self.shell.clipboard_history;
        history.retain(|old| *old != text);
        history.insert(0, text);
        history.truncate(MAX_HISTORY);
        self.shell.needs_update = true;
    }

    pub fn clear_clipboard(&mut self) {
        self.shell.clipboard_history.clear();
        self.forget_clipboard();
        self.shell.needs_update = true;
    }

    /// Empties the clipboard and keeps the history.
    pub fn forget_clipboard(&mut self) {
        self.clipboard_types.clear();
        self.has_kept_text = false;
        clear_data_device_selection(&self.display, &self.seat);
        self.xwayland.offer_selection(SelectionTarget::Clipboard, None);
    }

    /// Gives clipboard data of the desktop or of an X11 program to a Wayland program.
    pub fn send_clipboard(&mut self, target: SelectionTarget, kind: String, writer: OwnedFd, source: &ClipboardSource) {
        let text = match source {
            ClipboardSource::X11 => {
                self.xwayland.send_selection(target, kind, writer);
                return;
            }
            ClipboardSource::Files(files) => files.to_text(&kind),
            ClipboardSource::Text(text) => text.clone(),
        };
        // A program that reads slowly only blocks this thread.
        thread::spawn(move || {
            if let Err(error) = File::from(writer).write_all(text.as_bytes()) {
                debug!(%error, "A program stopped reading the clipboard");
            }
        });
    }

    /// Reads the clipboard as the first of these kinds that it offers.
    pub fn read_clipboard(&mut self, kinds: &[&str], use_text: impl FnOnce(&mut Rwm, String) + 'static) {
        let Some(kind) = kinds
            .iter()
            .find(|kind| self.clipboard_types.iter().any(|offered| offered == *kind))
        else {
            return;
        };
        let own = current_data_device_selection_userdata(&self.seat).map(|source| source.clone());
        let from_x11 = match own {
            Some(ClipboardSource::Files(files)) => return use_text(self, files.to_text(kind)),
            Some(ClipboardSource::Text(text)) => return use_text(self, text),
            Some(ClipboardSource::X11) => true,
            None => false,
        };
        let Ok((reader, writer)) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK) else {
            return;
        };
        if from_x11 {
            self.xwayland.send_selection(SelectionTarget::Clipboard, (*kind).to_owned(), writer);
        } else if let Err(error) = request_data_device_client_selection(&self.seat, (*kind).to_owned(), writer) {
            debug!(%error, "The clipboard could not be read");
            return;
        }
        let mut collected = Vec::new();
        let mut use_text = Some(use_text);
        let source = Generic::new(File::from(reader), Interest::READ, Mode::Level);
        let is_reading = self.handle.insert_source(source, move |_, file, state| {
            let mut part = [0; 4096];
            // The file stays open until this source is removed.
            match unsafe { file.get_mut() }.read(&mut part) {
                Ok(0) => {
                    if let Some(use_text) = use_text.take() {
                        use_text(state, String::from_utf8_lossy(&collected).into_owned());
                    }
                    Ok(PostAction::Remove)
                }
                Ok(count) if collected.len() + count <= MAX_CLIPBOARD_BYTES => {
                    collected.extend_from_slice(&part[..count]);
                    Ok(PostAction::Continue)
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(PostAction::Continue),
                Ok(_) | Err(_) => Ok(PostAction::Remove),
            }
        });
        if let Err(error) = is_reading {
            warn!(%error, "Could not read the clipboard");
        }
    }

    /// Reads the clipboard into the text box in use.
    pub fn paste_into_dialog(&mut self) {
        self.read_clipboard(&TEXT_TYPES, |state, text| {
            if let Some(dialog) = state.shell.dialogs.last_mut() {
                dialog.insert_text(&text);
                state.shell.needs_update = true;
            }
        });
    }
}
