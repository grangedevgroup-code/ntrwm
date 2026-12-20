//! A Wayland window manager with a classic desktop built in.

mod action;
mod agenda;
mod apps;
mod arrange;
mod backend;
mod capture;
mod clipboard;
mod clock;
mod config;
mod cursor;
mod effects;
mod files;
mod focus;
mod handlers;
mod idle;
mod input;
mod lock;
mod new_files;
mod night_light;
mod outputs;
mod render;
mod services;
mod shell;
mod state;
mod ui;
mod windows;
mod x11_scale;
mod xwayland;

use std::{env, process::ExitCode};

use smithay::reexports::{
    calloop::{EventLoop, channel::Event},
    wayland_server::Display,
};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use crate::{
    backend::{NestedBackend, ScreenBackend},
    config::Config,
    services::Services,
    state::Rwm,
};

const HELP: &str = "ntrwm, a Wayland window manager with a classic desktop built in

Usage: ntrwm [option]

  --nested    Run in a window of another desktop
  --screens   Run on the real screens, even if another desktop was found
  --version   Show the version
  --help      Show this text

Without an option, ntrwm runs on the real screens when it is started from a login screen or a text console.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Nested,
    Screens,
}

fn main() -> ExitCode {
    let mode = match env::args().nth(1).as_deref() {
        None => default_mode(),
        Some("--nested") => Mode::Nested,
        Some("--screens") => Mode::Screens,
        Some("--version") => {
            println!("ntrwm {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Some(unknown) => {
            eprintln!("ntrwm does not know the option {unknown}.\n\n{HELP}");
            return ExitCode::FAILURE;
        }
    };
    let filter = EnvFilter::try_from_env("NTRWM_LOG").unwrap_or_else(|_| EnvFilter::new("info,smithay=warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    match run(mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "ntrwm could not start");
            ExitCode::FAILURE
        }
    }
}

fn default_mode() -> Mode {
    let has_desktop = env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some();
    if has_desktop { Mode::Nested } else { Mode::Screens }
}

fn run(mode: Mode) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop: EventLoop<'static, Rwm> = EventLoop::try_new()?;
    let display: Display<Rwm> = Display::new()?;
    let (services, service_events) = Services::start();
    let mut state = Rwm::new(display, event_loop.handle(), event_loop.get_signal(), Config::load(), services)?;
    event_loop.handle().insert_source(service_events, |event, (), state| {
        if let Event::Msg(event) = event {
            state.handle_service_event(event);
        }
    })?;

    match mode {
        Mode::Nested => NestedBackend::start(&mut state)?,
        Mode::Screens => ScreenBackend::start(&mut state)?,
    }
    state.outputs_changed();
    state.load_wallpapers();
    state.watch_desktop_folder();
    state.start_clock();
    state.restart_idle_timer();
    state.start_xwayland();
    info!(?mode, "ntrwm is running");

    event_loop.run(None, &mut state, Rwm::after_events)?;
    info!("ntrwm is closing");
    Ok(())
}
