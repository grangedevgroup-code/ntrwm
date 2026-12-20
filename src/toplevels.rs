use smithay::{
    reexports::{
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        wayland_server::{Client, DataInit, DisplayHandle, New, Resource, backend::ClientId},
    },
    wayland::{
        Dispatch2, GlobalDispatch2,
        foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState},
    },
};
use tracing::warn;

use crate::{
    action::WindowId,
    state::{Rwm, is_trusted},
    windows::Placement,
};

/// Version 3 adds the parent of a window.
const WLR_MANAGER_VERSION: u32 = 3;
const WLR_PARENT_VERSION: u32 = 3;

/// What other programs see of a window.
#[derive(Clone, Debug, Default, PartialEq)]
struct Snapshot {
    title: String,
    app_id: String,
    is_activated: bool,
    is_minimized: bool,
    is_maximized: bool,
    is_fullscreen: bool,
    outputs: Vec<String>,
    parent: Option<WindowId>,
}

struct Published {
    window: WindowId,
    snapshot: Snapshot,
    list_handle: ForeignToplevelHandle,
    wlr_handles: Vec<ZwlrForeignToplevelHandleV1>,
}

/// The windows that taskbars, docks, window switchers and screen sharing can see.
pub struct Toplevels {
    list: ForeignToplevelListState,
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    published: Vec<Published>,
}

/// Marks the window a list handle stands for.
struct WindowTag(WindowId);

/// Returns the window that a handle of the toplevel list stands for.
pub fn window_of(handle: &ForeignToplevelHandle) -> Option<WindowId> {
    handle.user_data().get::<WindowTag>().map(|tag| tag.0)
}

impl Toplevels {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Rwm, ZwlrForeignToplevelManagerV1, _>(WLR_MANAGER_VERSION, WlrManagerGlobal);
        Self {
            list: ForeignToplevelListState::new_with_filter::<Rwm>(display, is_trusted),
            managers: Vec::new(),
            published: Vec::new(),
        }
    }
}

impl ForeignToplevelListHandler for Rwm {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.toplevels.list
    }
}

impl Rwm {
    fn snapshot(&self, id: WindowId) -> Option<Snapshot> {
        let managed = self.windows.get(id)?;
        let outputs = self.space.outputs_for_element(&managed.window);
        Some(Snapshot {
            title: managed.title.clone(),
            app_id: managed.app_id.clone(),
            is_activated: self.windows.focused == Some(id),
            is_minimized: managed.is_minimized,
            is_maximized: managed.placement == Placement::Maximized,
            is_fullscreen: managed.placement == Placement::Fullscreen,
            outputs: outputs.iter().map(|output| output.name()).collect(),
            parent: self.parent_of(managed),
        })
    }

    /// Tells other programs which windows opened, changed or closed since the last time.
    pub fn publish_toplevels(&mut self) {
        let shown: Vec<WindowId> = self.windows.taskbar().map(|managed| managed.id).collect();
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.toplevels.published)
            .into_iter()
            .partition(|published| shown.contains(&published.window));
        self.toplevels.published = kept;
        for published in gone {
            published.list_handle.send_closed();
            self.toplevels.list.remove_toplevel(&published.list_handle);
            for handle in &published.wlr_handles {
                handle.closed();
            }
        }
        for id in shown {
            let Some(snapshot) = self.snapshot(id) else {
                continue;
            };
            match self.toplevels.published.iter().position(|published| published.window == id) {
                None => self.publish_toplevel(id, snapshot),
                Some(index) if self.toplevels.published[index].snapshot != snapshot => self.update_toplevel(index, snapshot),
                Some(_) => {}
            }
        }
    }

    fn publish_toplevel(&mut self, id: WindowId, snapshot: Snapshot) {
        let list_handle = self.toplevels.list.new_toplevel::<Rwm>(&snapshot.title, &snapshot.app_id);
        list_handle.user_data().insert_if_missing(|| WindowTag(id));
        self.toplevels.published.push(Published {
            window: id,
            snapshot: Snapshot::default(),
            list_handle,
            wlr_handles: Vec::new(),
        });
        let index = self.toplevels.published.len() - 1;
        for manager in self.toplevels.managers.clone() {
            self.add_wlr_handle(&manager, index);
        }
        self.update_toplevel(index, snapshot);
    }

    fn update_toplevel(&mut self, index: usize, snapshot: Snapshot) {
        let published = &self.toplevels.published[index];
        let before = published.snapshot.clone();
        if before.title != snapshot.title {
            published.list_handle.send_title(&snapshot.title);
        }
        if before.app_id != snapshot.app_id {
            published.list_handle.send_app_id(&snapshot.app_id);
        }
        published.list_handle.send_done();
        for handle in published.wlr_handles.clone() {
            self.send_wlr_changes(&handle, &before, &snapshot);
        }
        self.toplevels.published[index].snapshot = snapshot;
    }

    /// Creates the handle of a window for a program that watches windows.
    fn add_wlr_handle(&mut self, manager: &ZwlrForeignToplevelManagerV1, index: usize) {
        let Some(client) = manager.client() else {
            return;
        };
        let window = self.toplevels.published[index].window;
        let created =
            client.create_resource::<ZwlrForeignToplevelHandleV1, _, Rwm>(&self.display, manager.version(), WlrHandleData(window));
        let handle = match created {
            Ok(handle) => handle,
            Err(error) => {
                warn!(%error, "Could not tell a program about a window");
                return;
            }
        };
        manager.toplevel(&handle);
        let snapshot = self.toplevels.published[index].snapshot.clone();
        self.send_wlr_changes(&handle, &Snapshot::default(), &snapshot);
        self.toplevels.published[index].wlr_handles.push(handle);
    }

    fn send_wlr_changes(&self, handle: &ZwlrForeignToplevelHandleV1, before: &Snapshot, now: &Snapshot) {
        if before.title != now.title {
            handle.title(now.title.clone());
        }
        if before.app_id != now.app_id {
            handle.app_id(now.app_id.clone());
        }
        if let Some(client) = handle.client() {
            for output in self.space.outputs() {
                let (was_on, is_on) = (before.outputs.contains(&output.name()), now.outputs.contains(&output.name()));
                for wl_output in output.client_outputs(&client) {
                    match (was_on, is_on) {
                        (false, true) => handle.output_enter(&wl_output),
                        (true, false) => handle.output_leave(&wl_output),
                        _ => {}
                    }
                }
            }
        }
        if before.parent != now.parent && handle.version() >= WLR_PARENT_VERSION {
            let parent = now.parent.and_then(|parent| self.wlr_handle_for(parent, handle.client().as_ref()));
            handle.parent(parent.as_ref());
        }
        handle.state(wlr_states(now));
        handle.done();
    }

    fn wlr_handle_for(&self, window: WindowId, client: Option<&Client>) -> Option<ZwlrForeignToplevelHandleV1> {
        let published = self.toplevels.published.iter().find(|published| published.window == window)?;
        let client = client?;
        published
            .wlr_handles
            .iter()
            .find(|handle| handle.client().as_ref() == Some(client))
            .cloned()
    }

    fn forget_wlr_handle(&mut self, handle: &ZwlrForeignToplevelHandleV1) {
        for published in &mut self.toplevels.published {
            published.wlr_handles.retain(|known| known != handle);
        }
    }
}

/// Returns the state flags of a window as the protocol sends them, one little endian number each.
fn wlr_states(snapshot: &Snapshot) -> Vec<u8> {
    use zwlr_foreign_toplevel_handle_v1::State;
    let flags = [
        (snapshot.is_maximized, State::Maximized),
        (snapshot.is_minimized, State::Minimized),
        (snapshot.is_activated, State::Activated),
        (snapshot.is_fullscreen, State::Fullscreen),
    ];
    flags
        .into_iter()
        .filter(|(is_set, _)| *is_set)
        .flat_map(|(_, state)| (state as u32).to_le_bytes())
        .collect()
}

pub struct WlrManagerGlobal;

pub struct WlrManagerData;

pub struct WlrHandleData(WindowId);

impl GlobalDispatch2<ZwlrForeignToplevelManagerV1, Rwm> for WlrManagerGlobal {
    fn bind(
        &self,
        state: &mut Rwm,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        let manager = data_init.init(resource, WlrManagerData);
        for index in 0..state.toplevels.published.len() {
            state.add_wlr_handle(&manager, index);
        }
        state.toplevels.managers.push(manager);
    }

    fn can_view(&self, client: &Client) -> bool {
        is_trusted(client)
    }
}

impl Dispatch2<ZwlrForeignToplevelManagerV1, Rwm> for WlrManagerData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            state.toplevels.managers.retain(|manager| manager != resource);
            resource.finished();
        }
    }

    fn destroyed(&self, state: &mut Rwm, _client: ClientId, resource: &ZwlrForeignToplevelManagerV1) {
        state.toplevels.managers.retain(|manager| manager != resource);
    }
}

impl Dispatch2<ZwlrForeignToplevelHandleV1, Rwm> for WlrHandleData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Request;
        let id = self.0;
        match request {
            Request::SetMaximized => state.set_placement(id, Placement::Maximized),
            Request::UnsetMaximized => state.set_placement(id, Placement::Normal),
            Request::UnsetFullscreen => state.leave_fullscreen(id),
            Request::SetFullscreen { .. } => state.set_placement(id, Placement::Fullscreen),
            Request::SetMinimized => state.minimize_window(id),
            Request::UnsetMinimized | Request::Activate { .. } => state.focus_window(Some(id)),
            Request::Close => state.close_window(id),
            Request::Destroy => state.forget_wlr_handle(resource),
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut Rwm, _client: ClientId, resource: &ZwlrForeignToplevelHandleV1) {
        state.forget_wlr_handle(resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_sent_as_little_endian_numbers() {
        let snapshot = Snapshot {
            is_activated: true,
            is_maximized: true,
            ..Snapshot::default()
        };
        assert_eq!(wlr_states(&snapshot), [0, 0, 0, 0, 2, 0, 0, 0]);
        assert!(wlr_states(&Snapshot::default()).is_empty());
    }
}
