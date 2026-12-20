use std::{
    fs::File,
    io::Read,
    os::fd::{AsRawFd, OwnedFd},
};

use smithay::{
    output::{Output, WeakOutput},
    reexports::{
        wayland_protocols_wlr::gamma_control::v1::server::{
            zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
            zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
        },
        wayland_server::{Client, DataInit, DisplayHandle, New, Resource, backend::ClientId},
    },
    wayland::{Dispatch2, GlobalDispatch2},
};
use tracing::{info, warn};

use crate::state::{Rwm, is_trusted};

const MANAGER_VERSION: u32 = 1;
const BYTES_PER_ENTRY: usize = size_of::<u16>();
const COLORS: usize = 3;

/// Color tables that programs like wlsunset set for screens, which replace night light while they are held.
#[derive(Default)]
pub struct GammaControls {
    controls: Vec<(ZwlrGammaControlV1, WeakOutput)>,
}

pub fn create_global(display: &DisplayHandle) {
    display.create_global::<Rwm, ZwlrGammaControlManagerV1, _>(MANAGER_VERSION, ManagerGlobal);
}

/// The red, green and blue tables of a screen.
pub type GammaTables = [Vec<u16>; COLORS];

/// Reads the three color tables a program sent, without waiting for data that never comes.
fn read_tables(fd: OwnedFd, length: usize) -> std::io::Result<GammaTables> {
    // A program could send a pipe that it never writes to, which would block the whole desktop.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut bytes = vec![0; length * COLORS * BYTES_PER_ENTRY];
    File::from(fd).read_exact(&mut bytes)?;
    let entries: Vec<u16> = bytes
        .as_chunks::<BYTES_PER_ENTRY>()
        .0
        .iter()
        .map(|entry| u16::from_ne_bytes(*entry))
        .collect();
    let mut tables = entries.chunks_exact(length).map(<[u16]>::to_vec);
    Ok([(); COLORS].map(|_| tables.next().unwrap_or_default()))
}

impl Rwm {
    fn holder_of(&self, output: &Output) -> Option<&ZwlrGammaControlV1> {
        let controls = &self.gamma_controls.controls;
        controls
            .iter()
            .find(|(control, held)| control.is_alive() && held.upgrade().as_ref() == Some(output))
            .map(|(control, _)| control)
    }

    fn release_gamma(&mut self, resource: &ZwlrGammaControlV1) {
        let Some(index) = self.gamma_controls.controls.iter().position(|(control, _)| control == resource) else {
            return;
        };
        let (_, output) = self.gamma_controls.controls.remove(index);
        if let Some(output) = output.upgrade() {
            info!(name = output.name(), "A program gave back the colors of a screen");
            self.backend.set_program_gamma(&output, None);
        }
    }

    /// Tells programs that their screen is gone.
    pub fn drop_gamma_controls_of_removed_screens(&mut self) {
        self.gamma_controls.controls.retain(|(control, output)| {
            let is_kept = output.upgrade().is_some();
            if !is_kept && control.is_alive() {
                control.failed();
            }
            is_kept
        });
    }
}

pub struct ManagerGlobal;

pub struct ManagerData;

pub struct ControlData;

impl GlobalDispatch2<ZwlrGammaControlManagerV1, Rwm> for ManagerGlobal {
    fn bind(
        &self,
        _state: &mut Rwm,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrGammaControlManagerV1>,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        data_init.init(resource, ManagerData);
    }

    fn can_view(&self, client: &Client) -> bool {
        is_trusted(client)
    }
}

impl Dispatch2<ZwlrGammaControlManagerV1, Rwm> for ManagerData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        _resource: &ZwlrGammaControlManagerV1,
        request: zwlr_gamma_control_manager_v1::Request,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        let zwlr_gamma_control_manager_v1::Request::GetGammaControl { id, output } = request else {
            return;
        };
        let control = data_init.init(id, ControlData);
        let Some(output) = Output::from_resource(&output) else {
            control.failed();
            return;
        };
        let size = state.backend.gamma_size(&output);
        match size {
            Some(size) if state.holder_of(&output).is_none() => {
                control.gamma_size(size);
                state.gamma_controls.controls.push((control, output.downgrade()));
            }
            _ => control.failed(),
        }
    }
}

impl Dispatch2<ZwlrGammaControlV1, Rwm> for ControlData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrGammaControlV1,
        request: zwlr_gamma_control_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
        let zwlr_gamma_control_v1::Request::SetGamma { fd } = request else {
            return;
        };
        let held = state.gamma_controls.controls.iter().find(|(control, _)| control == resource);
        let Some(output) = held.and_then(|(_, output)| output.upgrade()) else {
            return;
        };
        let Some(size) = state.backend.gamma_size(&output) else {
            resource.failed();
            state.release_gamma(resource);
            return;
        };
        let tables = match read_tables(fd, size as usize) {
            Ok(tables) => tables,
            Err(error) => {
                warn!(%error, "A program sent color tables that could not be read");
                resource.post_error(zwlr_gamma_control_v1::Error::InvalidGamma, "the gamma tables could not be read");
                return;
            }
        };
        if !state.backend.set_program_gamma(&output, Some(tables)) {
            resource.failed();
            state.release_gamma(resource);
        }
    }

    fn destroyed(&self, state: &mut Rwm, _client: ClientId, resource: &ZwlrGammaControlV1) {
        state.release_gamma(resource);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn tables_are_split_into_red_green_and_blue() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let entries: Vec<u8> = [1u16, 2, 3, 4, 5, 6].iter().flat_map(|entry| entry.to_ne_bytes()).collect();
        writer.write_all(&entries).unwrap();
        let tables = read_tables(reader.into(), 2).unwrap();
        assert_eq!(tables, [vec![1, 2], vec![3, 4], vec![5, 6]]);
    }

    #[test]
    fn short_tables_fail_instead_of_waiting() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(&[0; 4]).unwrap();
        assert!(read_tables(reader.into(), 2).is_err());
    }
}
