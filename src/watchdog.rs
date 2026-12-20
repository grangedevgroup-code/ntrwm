use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use smithay::reexports::calloop::{
    LoopHandle,
    timer::{TimeoutAction, Timer},
};

/// How often the event loop shows that it still runs.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
/// How long the event loop may be stuck before the desktop is ended.
const STALL_LIMIT: Duration = Duration::from_secs(10);
const MILLISECONDS_PER_SECOND: u64 = 1000;

/// Returns the milliseconds since the watchdog started.
fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Writes to standard error without the log lock that a stuck thread may hold.
fn write_unlocked(message: &str) {
    // The buffer is valid for its length and standard error stays open while the desktop runs.
    unsafe {
        libc::write(libc::STDERR_FILENO, message.as_ptr().cast(), message.len());
    }
}

/// Starts the heartbeat in the event loop and a thread that aborts the desktop when the heartbeat stops.
pub fn start<Data: 'static>(handle: &LoopHandle<'static, Data>) -> Result<(), Box<dyn std::error::Error>> {
    start_with_timing(handle, HEARTBEAT_INTERVAL, STALL_LIMIT)
}

fn start_with_timing<Data: 'static>(
    handle: &LoopHandle<'static, Data>,
    heartbeat_interval: Duration,
    stall_limit: Duration,
) -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let last_beat_ms = Arc::new(AtomicU64::new(0));
    let beat = Arc::clone(&last_beat_ms);
    handle.insert_source(Timer::immediate(), move |_, (), _| {
        beat.store(elapsed_ms(started), Ordering::Relaxed);
        TimeoutAction::ToDuration(heartbeat_interval)
    })?;
    thread::Builder::new().name("watchdog".to_owned()).spawn(move || {
        loop {
            thread::sleep(heartbeat_interval);
            let silent_ms = elapsed_ms(started).saturating_sub(last_beat_ms.load(Ordering::Relaxed));
            if Duration::from_millis(silent_ms) > stall_limit {
                let seconds = silent_ms / MILLISECONDS_PER_SECOND;
                write_unlocked(&format!(
                    "ntrwm stopped responding for {seconds} seconds and is ended so it can start again\n"
                ));
                std::process::abort();
            }
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{env, os::unix::process::ExitStatusExt, process::Command};

    use smithay::reexports::calloop::EventLoop;

    use super::*;

    /// Tells a copy of the test program which event loop to run.
    const CHILD_MODE: &str = "NTRWM_WATCHDOG_TEST_CHILD";
    const TEST_HEARTBEAT: Duration = Duration::from_millis(50);
    const TEST_STALL_LIMIT: Duration = Duration::from_millis(400);
    const CHILD_RUN_TIME: Duration = Duration::from_secs(2);

    /// Runs an event loop that either keeps going or gets stuck, then exits normally.
    fn run_child(mode: &str) {
        let mut event_loop = EventLoop::<()>::try_new().unwrap();
        start_with_timing(&event_loop.handle(), TEST_HEARTBEAT, TEST_STALL_LIMIT).unwrap();
        let until = Instant::now() + CHILD_RUN_TIME;
        event_loop.dispatch(Duration::ZERO, &mut ()).unwrap();
        while Instant::now() < until {
            if mode == "stuck" {
                thread::sleep(CHILD_RUN_TIME);
            } else {
                event_loop.dispatch(TEST_HEARTBEAT, &mut ()).unwrap();
            }
        }
        std::process::exit(0);
    }

    /// Runs this test again in a new process with the given event loop.
    fn child_status(mode: &str, test_name: &str) -> std::process::ExitStatus {
        Command::new(env::current_exe().unwrap())
            .args(["--exact", test_name, "--test-threads=1"])
            .env(CHILD_MODE, mode)
            .output()
            .unwrap()
            .status
    }

    #[test]
    fn a_stuck_event_loop_aborts_the_process() {
        if let Ok(mode) = env::var(CHILD_MODE) {
            run_child(&mode);
        }
        let status = child_status("stuck", "watchdog::tests::a_stuck_event_loop_aborts_the_process");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?}");
    }

    #[test]
    fn a_running_event_loop_is_left_alone() {
        if let Ok(mode) = env::var(CHILD_MODE) {
            run_child(&mode);
        }
        let status = child_status("running", "watchdog::tests::a_running_event_loop_is_left_alone");
        assert_eq!(status.code(), Some(0), "{status:?}");
    }
}
