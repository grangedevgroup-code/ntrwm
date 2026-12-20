use std::{
    env, fs, io,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::config::{Config, home_folder};

/// How long systemd may take to store a crash before the report is saved without its stack.
const CORE_WAIT: Duration = Duration::from_secs(30);
const CORE_POLL_INTERVAL: Duration = Duration::from_secs(2);
const LOG_LINES: usize = 60;
const MAIN_THREAD_FRAMES: usize = 40;
const OTHER_THREAD_FRAMES: usize = 8;
const SIGNATURE_FRAMES: usize = 4;
const MAX_SENT_PER_RUN: usize = 5;
/// Shells report a process ended by signal N as status 128 plus N.
const SIGNAL_STATUS_BASE: i32 = 128;
/// The start of the line the session writes after each stop of the desktop.
const STOP_MARK: &str = "ntrwm stopped with status";
const STALL_MARK: &str = "stopped responding";
/// The start of every line this reporter writes to the log.
const REPORTER_MARK: &str = "ntrwm crash report: ";
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn state_folder() -> PathBuf {
    let chosen = env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    chosen.unwrap_or_else(|| home_folder().join(".local/state")).join("ntrwm")
}

fn reports_folder() -> PathBuf {
    state_folder().join("reports")
}

fn unix_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Saves a report about the desktop that stopped, then sends the saved reports when a repository is set.
pub fn run(crashed: Option<(u32, i32)>) {
    if let Some((process, status)) = crashed
        && let Err(error) = save(process, status)
    {
        eprintln!("{REPORTER_MARK}could not save one: {error}");
    }
    let repository = Config::load().report_repository;
    if !repository.is_empty() {
        send_saved(&repository);
    }
}

fn save(process: u32, status: i32) -> io::Result<()> {
    let log = fs::read_to_string(state_folder().join("session.log")).unwrap_or_default();
    let run_log = last_lines(stopped_run(&log), LOG_LINES);
    let run_log = without_home(&run_log, &home_folder().to_string_lossy());
    let stack = wait_for_stack(process);
    let threads = threads(&stack, process);
    let main_frames = threads.first().map(|(_, frames)| frames.as_slice()).unwrap_or_default();
    let signature = signature(main_frames);
    let reason = if run_log.contains(STALL_MARK) {
        "stopped responding"
    } else if status > SIGNAL_STATUS_BASE {
        "crashed"
    } else {
        "stopped with an error"
    };
    let place = main_frames
        .iter()
        .find(|frame| frame.contains("ntrwm::"))
        .map_or("an unknown place", String::as_str);
    let title = format!("ntrwm {reason} in {place} [{signature}]");
    let body = report_body(status, process, &threads, &run_log);
    fs::create_dir_all(reports_folder())?;
    let path = reports_folder().join(format!("{}-{process}-{signature}.md", unix_seconds()));
    fs::write(&path, format!("{title}\n{body}"))?;
    eprintln!("{REPORTER_MARK}saved {}", path.display());
    Ok(())
}

fn report_body(status: i32, process: u32, threads: &[(String, Vec<String>)], run_log: &str) -> String {
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let mut body = format!("ntrwm {VERSION} ended with status {status} on Linux {}.\n\n", kernel.trim());
    match threads.split_first() {
        None => body.push_str("No stack was stored for this crash.\n"),
        Some(((first, main_frames), others)) => {
            if *first == format!("thread {process}") {
                body.push_str("Main thread:\n```\n");
            } else {
                body.push_str(&format!("The stack of the main thread was not stored, so this is {first}:\n```\n"));
            }
            for frame in main_frames.iter().take(MAIN_THREAD_FRAMES) {
                body.push_str(&format!("{frame}\n"));
            }
            body.push_str("```\n\nOther threads:\n```\n");
            for (thread, frames) in others {
                let named: Vec<&str> = frames.iter().take(OTHER_THREAD_FRAMES).map(String::as_str).collect();
                body.push_str(&format!("{thread}: {}\n", named.join(" < ")));
            }
            body.push_str("```\n");
        }
    }
    body.push_str(&format!("\nEnd of the log:\n```\n{run_log}\n```\n"));
    body
}

/// Returns the stacks systemd stored for the process, waiting until the main thread is among them or time runs out.
fn wait_for_stack(process: u32) -> String {
    let deadline = Instant::now() + CORE_WAIT;
    let main_thread = format!("Stack trace of thread {process}:");
    loop {
        let output = Command::new("coredumpctl")
            .args(["info", &process.to_string(), "--no-pager"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let text = output
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default();
        if text.contains(&main_thread) || Instant::now() >= deadline {
            return text;
        }
        thread::sleep(CORE_POLL_INTERVAL);
    }
}

/// Returns the log of the run that ended at the last stop line of the session.
fn stopped_run(log: &str) -> &str {
    let Some(end) = log.rfind(STOP_MARK) else {
        return log;
    };
    let before = &log[..end];
    let start = before
        .rfind(STOP_MARK)
        .map_or(0, |mark| before[mark..].find('\n').map_or(end, |line_end| mark + line_end + 1));
    &log[start..end]
}

/// Returns the last lines of the log without the lines this reporter wrote.
fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|line| !line.starts_with(REPORTER_MARK)).collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

fn without_home(text: &str, home: &str) -> String {
    if home.len() <= 1 {
        return text.to_owned();
    }
    text.replace(home, "~")
}

/// Returns the function names of each thread in a coredumpctl stack, with the crashed process's main thread first.
fn threads(stack: &str, process: u32) -> Vec<(String, Vec<String>)> {
    let mut threads: Vec<(String, Vec<String>)> = Vec::new();
    for line in stack.lines().map(str::trim) {
        if let Some(thread) = line.strip_prefix("Stack trace of thread ") {
            threads.push((format!("thread {}", thread.trim_end_matches(':')), Vec::new()));
        } else if let Some((_, frames)) = threads.last_mut()
            && let Some(name) = frame_name(line)
        {
            frames.push(name);
        }
    }
    let main_name = format!("thread {process}");
    if let Some(index) = threads.iter().position(|(thread, _)| *thread == main_name) {
        threads[..=index].rotate_right(1);
    }
    threads
}

/// Returns the function of a frame line such as `#3  0x55d0 ntrwm::run (ntrwm + 0x4f)`, or the module when the name is unknown.
fn frame_name(line: &str) -> Option<String> {
    let mut words = line.strip_prefix('#')?.split_whitespace();
    let (_number, _address) = (words.next()?, words.next()?);
    let rest = words.collect::<Vec<_>>().join(" ");
    let (name, module) = rest.rsplit_once(" (").unwrap_or((&rest, ""));
    if name != "n/a" {
        return Some(name.to_owned());
    }
    let module = module.split(" + ").next().unwrap_or_default();
    Some(format!("?? in {module}"))
}

/// Returns a short code that is the same for crashes in the same place.
fn signature(frames: &[String]) -> String {
    let is_telling = |frame: &&String| {
        !frame.starts_with("??") && !frame.starts_with("std::") && !frame.starts_with("core::") && !frame.starts_with("__")
    };
    let telling: Vec<&str> = frames
        .iter()
        .filter(is_telling)
        .take(SIGNATURE_FRAMES)
        .map(String::as_str)
        .collect();
    format!("{:08x}", crc32fast::hash(telling.join("\n").as_bytes()))
}

fn gh(arguments: &[&str]) -> Option<String> {
    let output = Command::new("gh").args(arguments).stdin(Stdio::null()).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn open_issue_with(repository: &str, signature: &str) -> Option<String> {
    let search = format!("\"{signature}\" in:title");
    let arguments = [
        "issue",
        "list",
        "-R",
        repository,
        "--state",
        "open",
        "--search",
        &search,
        "--json",
        "number",
        "--jq",
        ".[0].number",
    ];
    gh(&arguments).filter(|number| !number.is_empty())
}

/// Files each saved report as an issue, or as a comment on the open issue about the same crash.
fn send_saved(repository: &str) {
    let Ok(entries) = fs::read_dir(reports_folder()) else {
        return;
    };
    let mut reports: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .collect();
    if reports.is_empty() {
        return;
    }
    if gh(&["auth", "status"]).is_none() {
        eprintln!("{REPORTER_MARK}{} kept until gh is signed in", reports.len());
        return;
    }
    reports.sort();
    let sent_folder = reports_folder().join("sent");
    for path in reports.into_iter().take(MAX_SENT_PER_RUN) {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
        let signature = title.rsplit_once('[').map_or("", |(_, rest)| rest.trim_end_matches(']'));
        let sent = match open_issue_with(repository, signature) {
            Some(number) => gh(&["issue", "comment", &number, "-R", repository, "--body", body]),
            None => gh(&["issue", "create", "-R", repository, "--title", title, "--body", body]),
        };
        if sent.is_none() {
            eprintln!("{REPORTER_MARK}could not send {}", path.display());
            return;
        }
        let moved =
            fs::create_dir_all(&sent_folder).and_then(|()| fs::rename(&path, sent_folder.join(path.file_name().unwrap_or_default())));
        if let Err(error) = moved {
            eprintln!("{REPORTER_MARK}sent one but could not move it: {error}");
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STACK: &str = "           PID: 1417 (ntrwm)
                Stack trace of thread 1421:
                #0  0x00007f325a31e9ad syscall (libc.so.6 + 0x11e9ad)
                #1  0x000055d05ce149d6 n/a (ntrwm + 0xbf89d6)

                Stack trace of thread 1417:
                #0  0x00007f325a31e9ad syscall (libc.so.6 + 0x11e9ad)
                #1  0x000055d05ce149d6 std::sys::sync::mutex::futex::Mutex::lock_contended (ntrwm + 0xbf89d6)
                #2  0x000055d05cd77e48 smithay::xwayland::xwm::surface::X11Surface::is_above (ntrwm + 0xb77e48)
                #3  0x000055d05c7aaa9f ntrwm::input::process_input (ntrwm + 0x5aaa9f)
";

    #[test]
    fn the_main_thread_comes_first_with_its_function_names() {
        let threads = threads(STACK, 1417);
        assert_eq!(threads[0].0, "thread 1417");
        assert_eq!(
            threads[0].1,
            [
                "syscall",
                "std::sys::sync::mutex::futex::Mutex::lock_contended",
                "smithay::xwayland::xwm::surface::X11Surface::is_above",
                "ntrwm::input::process_input",
            ]
        );
        assert_eq!(threads[1].1, ["syscall", "?? in ntrwm"]);
    }

    #[test]
    fn a_missing_main_thread_is_not_called_the_main_thread() {
        let body = report_body(6, 9999, &threads(STACK, 9999), "");
        assert!(body.contains("The stack of the main thread was not stored, so this is thread 1421:"));
        assert!(!body.contains("Main thread:"));
        assert!(report_body(6, 1417, &threads(STACK, 1417), "").contains("Main thread:"));
    }

    #[test]
    fn the_signature_ignores_addresses_and_library_frames() {
        let moved = STACK
            .replace("0x000055d05c7aaa9f", "0x000055d05c7bbb00")
            .replace("std::sys::sync", "std::sys::other");
        assert_eq!(signature(&threads(STACK, 1417)[0].1), signature(&threads(&moved, 1417)[0].1));
        let elsewhere = STACK.replace("process_input", "process_key");
        assert_ne!(signature(&threads(STACK, 1417)[0].1), signature(&threads(&elsewhere, 1417)[0].1));
    }

    #[test]
    fn only_the_run_that_stopped_is_kept() {
        let log = "first run\nntrwm stopped with status 134 and starts again\nsecond run\nlast line\nntrwm stopped with status 134 and starts again\nthird run";
        assert_eq!(stopped_run(log), "second run\nlast line\n");
        assert_eq!(
            stopped_run("first run\nntrwm stopped with status 1 and starts again\nnext"),
            "first run\n"
        );
        assert_eq!(stopped_run("only run"), "only run");
        assert_eq!(last_lines("a\nb\nc", 2), "b\nc");
        assert_eq!(last_lines("a\nntrwm crash report: saved x\nb", 5), "a\nb");
    }

    #[test]
    fn the_home_folder_is_hidden() {
        assert_eq!(without_home("/home/l/.cache/x and /home/l", "/home/l"), "~/.cache/x and ~");
        assert_eq!(without_home("/x", "/"), "/x");
    }
}
