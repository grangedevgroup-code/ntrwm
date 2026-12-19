//! What the keyboard can be focused on.

use std::borrow::Cow;

use smithay::{
    backend::input::{InputTime, KeyState},
    desktop::PopupKind,
    input::{
        Seat,
        keyboard::{KeyboardTarget, KeysymHandle, ModifiersState},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Serial},
    wayland::seat::WaylandFocus,
    xwayland::X11Surface,
};

use crate::state::Rwm;

#[derive(Clone, Debug, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "only a few exist at a time")]
pub enum KeyboardFocus {
    Surface(WlSurface),
    /// X11 windows need extra messages to accept the keyboard.
    X11(X11Surface),
}

impl KeyboardFocus {
    fn target(&self) -> &dyn KeyboardTarget<Rwm> {
        match self {
            KeyboardFocus::Surface(surface) => surface,
            KeyboardFocus::X11(surface) => surface,
        }
    }
}

impl IsAlive for KeyboardFocus {
    fn alive(&self) -> bool {
        match self {
            KeyboardFocus::Surface(surface) => surface.alive(),
            KeyboardFocus::X11(surface) => surface.alive(),
        }
    }
}

impl WaylandFocus for KeyboardFocus {
    fn wl_surface(&self) -> Option<Cow<'_, WlSurface>> {
        match self {
            KeyboardFocus::Surface(surface) => Some(Cow::Borrowed(surface)),
            KeyboardFocus::X11(surface) => surface.wl_surface().map(Cow::Owned),
        }
    }
}

impl From<PopupKind> for KeyboardFocus {
    fn from(popup: PopupKind) -> Self {
        KeyboardFocus::Surface(popup.wl_surface().clone())
    }
}

impl From<KeyboardFocus> for WlSurface {
    fn from(focus: KeyboardFocus) -> Self {
        focus.wl_surface().expect("a focused window has a surface").into_owned()
    }
}

impl KeyboardTarget<Rwm> for KeyboardFocus {
    fn enter(&self, seat: &Seat<Rwm>, state: &mut Rwm, keys: Vec<KeysymHandle<'_>>, serial: Serial) {
        self.target().enter(seat, state, keys, serial);
    }

    fn leave(&self, seat: &Seat<Rwm>, state: &mut Rwm, serial: Serial) {
        self.target().leave(seat, state, serial);
    }

    fn key(&self, seat: &Seat<Rwm>, state: &mut Rwm, key: KeysymHandle<'_>, key_state: KeyState, serial: Serial, time: InputTime) {
        self.target().key(seat, state, key, key_state, serial, time);
    }

    fn key_repeat(&self, seat: &Seat<Rwm>, state: &mut Rwm, key: KeysymHandle<'_>, serial: Serial, time: InputTime) {
        self.target().key_repeat(seat, state, key, serial, time);
    }

    fn modifiers(&self, seat: &Seat<Rwm>, state: &mut Rwm, modifiers: ModifiersState, serial: Serial) {
        self.target().modifiers(seat, state, modifiers, serial);
    }
}
