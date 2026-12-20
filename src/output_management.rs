use std::sync::{Arc, Mutex};

use smithay::{
    output::{Mode, Output, WeakOutput},
    reexports::{
        wayland_protocols_wlr::{
            output_management::v1::server::{
                zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
                zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
                zwlr_output_head_v1::{self, AdaptiveSyncState, ZwlrOutputHeadV1},
                zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
                zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
            },
            output_power_management::v1::server::{
                zwlr_output_power_manager_v1::{self, ZwlrOutputPowerManagerV1},
                zwlr_output_power_v1::{self, ZwlrOutputPowerV1},
            },
        },
        wayland_server::{Client, DataInit, DisplayHandle, New, Resource, WEnum, backend::ClientId},
    },
    utils::{Logical, Point, Transform},
    wayland::{Dispatch2, GlobalDispatch2},
};
use tracing::{info, warn};

use crate::{
    config::{Display, MAX_SCALE, MIN_SCALE},
    state::{Rwm, is_trusted},
};

/// Version 4 adds adaptive sync, which ntrwm reports as off.
const MANAGER_VERSION: u32 = 4;
const MAKE_VERSION: u32 = 2;
const ADAPTIVE_SYNC_VERSION: u32 = 4;
const POWER_VERSION: u32 = 1;
/// How far a requested refresh rate may be from a real one.
const REFRESH_TOLERANCE_MHZ: u32 = 1000;

/// What display setup tools see of a screen.
#[derive(Clone, Debug, PartialEq)]
struct HeadSnapshot {
    name: String,
    description: String,
    physical_size: (i32, i32),
    make: String,
    model: String,
    serial_number: String,
    modes: Vec<Mode>,
    preferred: Option<Mode>,
    current: Option<Mode>,
    position: Point<i32, Logical>,
    transform: Transform,
    scale: f64,
}

struct HeadEntry {
    output: Output,
    head: ZwlrOutputHeadV1,
    modes: Vec<(Mode, ZwlrOutputModeV1)>,
    sent: HeadSnapshot,
}

struct ManagerEntry {
    manager: ZwlrOutputManagerV1,
    heads: Vec<HeadEntry>,
}

struct PowerEntry {
    resource: ZwlrOutputPowerV1,
    output: WeakOutput,
    sent_is_on: Option<bool>,
}

/// Screens as display setup and screen power tools see them.
#[derive(Default)]
pub struct OutputManagement {
    serial: u32,
    snapshots: Vec<(Output, HeadSnapshot)>,
    managers: Vec<ManagerEntry>,
    powers: Vec<PowerEntry>,
}

pub fn create_globals(display: &DisplayHandle) {
    display.create_global::<Rwm, ZwlrOutputManagerV1, _>(MANAGER_VERSION, ManagerGlobal);
    display.create_global::<Rwm, ZwlrOutputPowerManagerV1, _>(POWER_VERSION, PowerGlobal);
}

fn snapshot(output: &Output) -> HeadSnapshot {
    let properties = output.physical_properties();
    HeadSnapshot {
        name: output.name(),
        description: output.description(),
        physical_size: (properties.size.w, properties.size.h),
        make: properties.make,
        model: properties.model,
        serial_number: properties.serial_number,
        modes: output.modes(),
        preferred: output.preferred_mode(),
        current: output.current_mode(),
        position: output.current_location(),
        transform: output.current_transform(),
        scale: output.current_scale().fractional_scale(),
    }
}

/// One screen in a configuration, with the changes a tool asked for.
#[derive(Default)]
struct HeadChanges {
    mode: Option<Mode>,
    custom_mode: Option<(i32, i32, i32)>,
    position: Option<Point<i32, Logical>>,
    transform: Option<Transform>,
    scale: Option<f64>,
    adaptive_sync: Option<bool>,
}

enum HeadPlan {
    Enabled(Arc<Mutex<HeadChanges>>),
    Disabled,
}

struct ConfigurationState {
    serial: u32,
    heads: Vec<(WeakOutput, HeadPlan)>,
    is_used: bool,
}

impl Rwm {
    /// Tells display setup tools about new, changed or removed screens.
    pub fn publish_output_heads(&mut self) {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        let snapshots: Vec<(Output, HeadSnapshot)> = outputs.iter().map(|output| (output.clone(), snapshot(output))).collect();
        if snapshots != self.output_management.snapshots {
            self.output_management.snapshots = snapshots;
            self.output_management.serial = self.output_management.serial.wrapping_add(1);
            for index in 0..self.output_management.managers.len() {
                self.sync_manager(index);
            }
        }
        self.publish_power_modes();
    }

    fn sync_manager(&mut self, index: usize) {
        let management = &mut self.output_management;
        let entry = &mut management.managers[index];
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut entry.heads)
            .into_iter()
            .partition(|head| management.snapshots.iter().any(|(output, _)| *output == head.output));
        entry.heads = kept;
        for head in gone {
            for (_, mode) in &head.modes {
                mode.finished();
            }
            head.head.finished();
        }
        for (output, snapshot) in &management.snapshots {
            match entry.heads.iter_mut().find(|head| head.output == *output) {
                Some(head) => send_head_changes(head, snapshot),
                None => {
                    if let Some(head) = new_head(&self.display, &entry.manager, output, snapshot) {
                        entry.heads.push(head);
                    }
                }
            }
        }
        entry.manager.done(management.serial);
    }

    fn publish_power_modes(&mut self) {
        self.output_management.powers.retain(|power| power.resource.is_alive());
        for index in 0..self.output_management.powers.len() {
            let power = &self.output_management.powers[index];
            let Some(output) = power.output.upgrade() else {
                power.resource.failed();
                continue;
            };
            let is_on = self.backend.is_screen_on(&output);
            if power.sent_is_on != Some(is_on) {
                power.resource.mode(power_mode(is_on));
                self.output_management.powers[index].sent_is_on = Some(is_on);
            }
        }
    }

    /// Checks a configuration and returns the saved settings it gives each screen.
    fn plan_configuration(&self, configuration: &ConfigurationState) -> Result<Vec<(String, Display)>, String> {
        let mut displays = Vec::new();
        for (output, plan) in &configuration.heads {
            let output = output.upgrade().ok_or("a screen was disconnected")?;
            let HeadPlan::Enabled(changes) = plan else {
                return Err(format!(
                    "{} cannot be turned off, because ntrwm keeps every connected screen on",
                    output.name()
                ));
            };
            let changes = changes.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let mode = match (changes.mode, changes.custom_mode) {
                (Some(mode), _) => Some(mode),
                (None, Some((width, height, refresh))) => Some(matching_mode(&output, width, height, refresh)?),
                (None, None) => output.current_mode(),
            };
            if changes.transform.is_some_and(|transform| transform != output.current_transform()) {
                return Err(format!("{} cannot be rotated", output.name()));
            }
            if changes.adaptive_sync == Some(true) {
                return Err(format!("{} does not support adaptive sync", output.name()));
            }
            let scale = changes.scale.unwrap_or_else(|| output.current_scale().fractional_scale());
            if !(MIN_SCALE..=MAX_SCALE).contains(&scale) {
                return Err(format!("the scale of {} must be from {MIN_SCALE} to {MAX_SCALE}", output.name()));
            }
            let position = changes.position.unwrap_or_else(|| output.current_location());
            let display = Display {
                scale: Some(scale),
                width_px: mode.map(|mode| mode.size.w),
                height_px: mode.map(|mode| mode.size.h),
                refresh_mhz: mode.map(|mode| mode.refresh),
                x: Some(position.x),
                y: Some(position.y),
            };
            displays.push((output.name(), display));
        }
        Ok(displays)
    }

    fn apply_configuration(&mut self, displays: Vec<(String, Display)>) {
        for (name, settings) in displays {
            info!(name, ?settings, "A program changed the display settings");
            self.config.displays.insert(name.clone(), settings);
            self.apply_display_settings(&name);
        }
    }

    /// Answers a configuration that a tool wants to test or apply.
    fn finish_configuration(&mut self, resource: &ZwlrOutputConfigurationV1, configuration: &ConfigurationState, should_apply: bool) {
        if configuration.serial != self.output_management.serial {
            info!("A display configuration came after the screens changed");
            resource.cancelled();
            return;
        }
        match self.plan_configuration(configuration) {
            Ok(displays) => {
                if should_apply {
                    self.apply_configuration(displays);
                }
                resource.succeeded();
            }
            Err(reason) => {
                warn!(reason, "A program asked for display settings ntrwm cannot use");
                resource.failed();
            }
        }
    }
}

/// Finds the screen mode with a size and the nearest refresh rate, where a refresh rate of zero takes the fastest.
fn matching_mode(output: &Output, width: i32, height: i32, refresh_mhz: i32) -> Result<Mode, String> {
    let fits = |mode: &Mode| mode.size == (width, height).into();
    let distance = |mode: &Mode| mode.refresh.abs_diff(refresh_mhz);
    let modes = output.modes().into_iter().filter(fits);
    let chosen = match refresh_mhz {
        0 => modes.max_by_key(|mode| mode.refresh),
        _ => modes.min_by_key(distance).filter(|mode| distance(mode) <= REFRESH_TOLERANCE_MHZ),
    };
    chosen.ok_or_else(|| format!("{} has no {width}x{height} mode at {refresh_mhz} mHz", output.name()))
}

fn power_mode(is_on: bool) -> zwlr_output_power_v1::Mode {
    match is_on {
        true => zwlr_output_power_v1::Mode::On,
        false => zwlr_output_power_v1::Mode::Off,
    }
}

fn new_head(display: &DisplayHandle, manager: &ZwlrOutputManagerV1, output: &Output, snapshot: &HeadSnapshot) -> Option<HeadEntry> {
    let client = manager.client()?;
    let version = manager.version();
    let head = client
        .create_resource::<ZwlrOutputHeadV1, _, Rwm>(display, version, HeadData(output.downgrade()))
        .ok()?;
    manager.head(&head);
    head.name(snapshot.name.clone());
    head.description(snapshot.description.clone());
    head.physical_size(snapshot.physical_size.0, snapshot.physical_size.1);
    let mut modes = Vec::new();
    for mode in &snapshot.modes {
        let Ok(resource) = client.create_resource::<ZwlrOutputModeV1, _, Rwm>(display, version, ModeData(*mode)) else {
            continue;
        };
        head.mode(&resource);
        resource.size(mode.size.w, mode.size.h);
        resource.refresh(mode.refresh);
        if snapshot.preferred == Some(*mode) {
            resource.preferred();
        }
        modes.push((*mode, resource));
    }
    head.enabled(1);
    if version >= MAKE_VERSION {
        head.make(snapshot.make.clone());
        head.model(snapshot.model.clone());
        head.serial_number(snapshot.serial_number.clone());
    }
    if version >= ADAPTIVE_SYNC_VERSION {
        head.adaptive_sync(AdaptiveSyncState::Disabled);
    }
    let entry = HeadEntry {
        output: output.clone(),
        head,
        modes,
        sent: snapshot.clone(),
    };
    send_current_state(&entry);
    Some(entry)
}

fn send_current_state(entry: &HeadEntry) {
    let sent = &entry.sent;
    if let Some((_, mode)) = entry.modes.iter().find(|(mode, _)| Some(*mode) == sent.current) {
        entry.head.current_mode(mode);
    }
    entry.head.position(sent.position.x, sent.position.y);
    entry.head.transform(sent.transform.into());
    entry.head.scale(sent.scale);
}

fn send_head_changes(entry: &mut HeadEntry, snapshot: &HeadSnapshot) {
    if entry.sent == *snapshot {
        return;
    }
    if entry.sent.description != snapshot.description {
        entry.head.description(snapshot.description.clone());
    }
    entry.sent = snapshot.clone();
    send_current_state(entry);
}

pub struct ManagerGlobal;

pub struct PowerGlobal;

pub struct ManagerData;

pub struct PowerManagerData;

pub struct HeadData(WeakOutput);

pub struct ModeData(Mode);

pub struct ConfigurationData(Mutex<ConfigurationState>);

pub struct ConfigurationHeadData(Arc<Mutex<HeadChanges>>);

pub struct PowerData;

impl GlobalDispatch2<ZwlrOutputManagerV1, Rwm> for ManagerGlobal {
    fn bind(
        &self,
        state: &mut Rwm,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrOutputManagerV1>,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        let manager = data_init.init(resource, ManagerData);
        state.output_management.managers.push(ManagerEntry {
            manager,
            heads: Vec::new(),
        });
        let index = state.output_management.managers.len() - 1;
        state.sync_manager(index);
    }

    fn can_view(&self, client: &Client) -> bool {
        is_trusted(client)
    }
}

impl Dispatch2<ZwlrOutputManagerV1, Rwm> for ManagerData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                let configuration = ConfigurationState {
                    serial,
                    heads: Vec::new(),
                    is_used: false,
                };
                data_init.init(id, ConfigurationData(Mutex::new(configuration)));
            }
            zwlr_output_manager_v1::Request::Stop => {
                state.output_management.managers.retain(|entry| entry.manager != *resource);
                resource.finished();
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut Rwm, _client: ClientId, resource: &ZwlrOutputManagerV1) {
        state.output_management.managers.retain(|entry| entry.manager != *resource);
    }
}

impl Dispatch2<ZwlrOutputHeadV1, Rwm> for HeadData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrOutputHeadV1,
        request: zwlr_output_head_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
        if let zwlr_output_head_v1::Request::Release = request {
            for entry in &mut state.output_management.managers {
                entry.heads.retain(|head| head.head != *resource);
            }
        }
    }
}

impl Dispatch2<ZwlrOutputModeV1, Rwm> for ModeData {
    fn request(
        &self,
        _state: &mut Rwm,
        _client: &Client,
        _resource: &ZwlrOutputModeV1,
        _request: zwlr_output_mode_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
    }
}

impl Dispatch2<ZwlrOutputConfigurationV1, Rwm> for ConfigurationData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        use zwlr_output_configuration_v1::{Error, Request};
        let mut configuration = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if configuration.is_used && !matches!(request, Request::Destroy) {
            resource.post_error(Error::AlreadyUsed, "the configuration was already applied or tested");
            return;
        }
        let head_output = |head: &ZwlrOutputHeadV1| head.data::<HeadData>().map(|data| data.0.clone()).unwrap_or_default();
        let is_configured =
            |configuration: &ConfigurationState, output: &WeakOutput| configuration.heads.iter().any(|(known, _)| known == output);
        match request {
            Request::EnableHead { id, head } => {
                let output = head_output(&head);
                let changes = Arc::new(Mutex::new(HeadChanges::default()));
                data_init.init(id, ConfigurationHeadData(changes.clone()));
                if is_configured(&configuration, &output) {
                    resource.post_error(Error::AlreadyConfiguredHead, "the screen was already configured");
                    return;
                }
                configuration.heads.push((output, HeadPlan::Enabled(changes)));
            }
            Request::DisableHead { head } => {
                let output = head_output(&head);
                if is_configured(&configuration, &output) {
                    resource.post_error(Error::AlreadyConfiguredHead, "the screen was already configured");
                    return;
                }
                configuration.heads.push((output, HeadPlan::Disabled));
            }
            Request::Apply | Request::Test => {
                configuration.is_used = true;
                let is_complete = state
                    .space
                    .outputs()
                    .all(|output| is_configured(&configuration, &output.downgrade()));
                if !is_complete {
                    resource.post_error(Error::UnconfiguredHead, "every screen must be configured");
                    return;
                }
                state.finish_configuration(resource, &configuration, matches!(request, Request::Apply));
            }
            _ => {}
        }
    }
}

impl Dispatch2<ZwlrOutputConfigurationHeadV1, Rwm> for ConfigurationHeadData {
    fn request(
        &self,
        _state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
        use zwlr_output_configuration_head_v1::{Error, Request};
        let mut changes = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let has_mode = changes.mode.is_some() || changes.custom_mode.is_some();
        match request {
            Request::SetMode { .. } | Request::SetCustomMode { .. } if has_mode => {
                resource.post_error(Error::AlreadySet, "the mode was already set");
            }
            Request::SetMode { mode } => match mode.data::<ModeData>() {
                Some(data) => changes.mode = Some(data.0),
                None => resource.post_error(Error::InvalidMode, "the mode is unknown"),
            },
            Request::SetCustomMode { width, height, refresh } => {
                if width <= 0 || height <= 0 || refresh < 0 {
                    resource.post_error(Error::InvalidCustomMode, "the mode size must be positive");
                } else {
                    changes.custom_mode = Some((width, height, refresh));
                }
            }
            Request::SetPosition { .. } if changes.position.is_some() => {
                resource.post_error(Error::AlreadySet, "the position was already set");
            }
            Request::SetPosition { x, y } => changes.position = Some((x, y).into()),
            Request::SetTransform { .. } if changes.transform.is_some() => {
                resource.post_error(Error::AlreadySet, "the transform was already set");
            }
            Request::SetTransform { transform } => match transform {
                WEnum::Value(transform) => changes.transform = Some(transform.into()),
                WEnum::Unknown(_) => resource.post_error(Error::InvalidTransform, "the transform is unknown"),
            },
            Request::SetScale { .. } if changes.scale.is_some() => {
                resource.post_error(Error::AlreadySet, "the scale was already set");
            }
            Request::SetScale { scale } => {
                if scale.is_finite() && scale > 0.0 {
                    changes.scale = Some(scale);
                } else {
                    resource.post_error(Error::InvalidScale, "the scale must be positive");
                }
            }
            Request::SetAdaptiveSync { .. } if changes.adaptive_sync.is_some() => {
                resource.post_error(Error::AlreadySet, "adaptive sync was already set");
            }
            Request::SetAdaptiveSync { state } => match state {
                WEnum::Value(state) => changes.adaptive_sync = Some(state == AdaptiveSyncState::Enabled),
                WEnum::Unknown(_) => resource.post_error(Error::InvalidAdaptiveSyncState, "the adaptive sync state is unknown"),
            },
            _ => {}
        }
    }
}

impl GlobalDispatch2<ZwlrOutputPowerManagerV1, Rwm> for PowerGlobal {
    fn bind(
        &self,
        _state: &mut Rwm,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrOutputPowerManagerV1>,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        data_init.init(resource, PowerManagerData);
    }

    fn can_view(&self, client: &Client) -> bool {
        is_trusted(client)
    }
}

impl Dispatch2<ZwlrOutputPowerManagerV1, Rwm> for PowerManagerData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        _resource: &ZwlrOutputPowerManagerV1,
        request: zwlr_output_power_manager_v1::Request,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Rwm>,
    ) {
        if let zwlr_output_power_manager_v1::Request::GetOutputPower { id, output } = request {
            let resource = data_init.init(id, PowerData);
            let Some(output) = Output::from_resource(&output) else {
                resource.failed();
                return;
            };
            let is_on = state.backend.is_screen_on(&output);
            resource.mode(power_mode(is_on));
            state.output_management.powers.push(PowerEntry {
                resource,
                output: output.downgrade(),
                sent_is_on: Some(is_on),
            });
        }
    }
}

impl Dispatch2<ZwlrOutputPowerV1, Rwm> for PowerData {
    fn request(
        &self,
        state: &mut Rwm,
        _client: &Client,
        resource: &ZwlrOutputPowerV1,
        request: zwlr_output_power_v1::Request,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Rwm>,
    ) {
        let zwlr_output_power_v1::Request::SetMode { mode } = request else {
            return;
        };
        let power = state.output_management.powers.iter().find(|power| power.resource == *resource);
        let Some(output) = power.and_then(|power| power.output.upgrade()) else {
            return;
        };
        let WEnum::Value(mode) = mode else {
            resource.post_error(zwlr_output_power_v1::Error::InvalidMode, "the power mode is unknown");
            return;
        };
        let should_be_on = mode == zwlr_output_power_v1::Mode::On;
        if !state.backend.set_screen_power(&output, should_be_on) {
            resource.failed();
            return;
        }
        info!(name = output.name(), should_be_on, "A program changed the power of a screen");
        state.queue_redraw_all();
        state.publish_power_modes();
    }

    fn destroyed(&self, state: &mut Rwm, _client: ClientId, resource: &ZwlrOutputPowerV1) {
        state.output_management.powers.retain(|power| power.resource != *resource);
    }
}

#[cfg(test)]
mod tests {
    use smithay::output::{PhysicalProperties, Subpixel};

    use super::*;

    fn output_with_modes(modes: &[(i32, i32, i32)]) -> Output {
        let properties = PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: String::new(),
            model: String::new(),
            serial_number: String::new(),
        };
        let output = Output::new("test".into(), properties);
        for (width, height, refresh) in modes {
            output.add_mode(Mode {
                size: (*width, *height).into(),
                refresh: *refresh,
            });
        }
        output
    }

    #[test]
    fn custom_modes_pick_the_nearest_refresh_rate() {
        let output = output_with_modes(&[(1920, 1080, 60_000), (1920, 1080, 143_981), (1280, 720, 60_000)]);
        assert_eq!(matching_mode(&output, 1920, 1080, 144_000).unwrap().refresh, 143_981);
        assert_eq!(matching_mode(&output, 1920, 1080, 0).unwrap().refresh, 143_981);
        assert!(matching_mode(&output, 1920, 1080, 120_000).is_err());
        assert!(matching_mode(&output, 800, 600, 0).is_err());
    }
}
