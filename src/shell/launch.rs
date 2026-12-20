//! Starting programs.

use std::{
    fs, io,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use tracing::{info, warn};

use crate::{
    apps::{App, autostart_apps, find_program, find_terminal, parse_app, split_words, terminal_command},
    config::home_folder,
    state::Rwm,
    ui::{icons::data_folders, theme::ThemeKind},
};

const DESKTOP_NAME: &str = "ntrwm";
const MAX_RUN_HISTORY: usize = 20;
const LOCK_PROGRAM: &str = "swaylock";
/// Programs that ask for an administrator password, best match first.
const PASSWORD_AGENTS: [&str; 4] = [
    "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
    "/usr/lib/policykit-1-gnome/polkit-gnome-authentication-agent-1",
    "/usr/libexec/polkit-gnome-authentication-agent-1",
    "/usr/bin/lxqt-policykit-agent",
];
/// Tray programs the desktop does not need, because it shows the same itself.
const REPLACED_PROGRAMS: [&str; 2] = ["nm-applet", "blueman"];
const SESSION_VARIABLES: [&str; 7] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "XDG_SESSION_TYPE",
    "QT_QPA_PLATFORM",
    "ELECTRON_OZONE_PLATFORM_HINT",
];

/// Returns whether a process of this user already runs the program file, such as one left from before a restart.
fn is_running(program: &Path) -> bool {
    let Ok(program) = fs::canonicalize(program) else {
        return false;
    };
    let Ok(processes) = fs::read_dir("/proc") else {
        return false;
    };
    processes
        .flatten()
        .filter(|process| {
            process
                .file_name()
                .to_str()
                .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .any(|process| fs::read_link(process.path().join("exe")).is_ok_and(|running| running == program))
}

impl Rwm {
    /// Returns a command that knows how to reach this desktop.
    fn program(&self, name: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(name);
        command
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env("XDG_CURRENT_DESKTOP", DESKTOP_NAME)
            .env("XDG_SESSION_DESKTOP", DESKTOP_NAME)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("QT_QPA_PLATFORM", "wayland;xcb")
            .env("ELECTRON_OZONE_PLATFORM_HINT", "auto")
            .env_remove("DISPLAY");
        if let Some(number) = self.xwayland.display_number {
            command.env("DISPLAY", format!(":{number}"));
        }
        command
    }

    /// Starts a program that keeps running on its own.
    fn start(&mut self, mut command: Command) -> io::Result<()> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        self.reap_children();
        let child = command.spawn()?;
        info!(program = ?command.get_program(), process = child.id(), "Started a program");
        self.children.push(child);
        Ok(())
    }

    /// Cleans up after programs that ended.
    pub fn reap_children(&mut self) {
        self.children.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    }

    fn start_words(&mut self, words: &[String], folder: Option<&Path>) {
        let Some((name, arguments)) = words.split_first() else {
            return;
        };
        let mut command = self.program(name);
        command
            .args(arguments)
            .current_dir(folder.filter(|folder| folder.is_dir()).unwrap_or(&home_folder()));
        if let Err(error) = self.start(command) {
            warn!(%error, name, "Could not start a program");
            self.show_message("error", name, &format!("\"{name}\" could not be started.\n{error}"));
        }
    }

    /// Shows a busy pointer until a window opens, or for a few seconds.
    fn show_start(&mut self) {
        const LONGEST: Duration = Duration::from_secs(6);
        self.shell.busy_until = Some(Instant::now() + LONGEST);
        self.refresh_pointer_focus();
        let timer = Timer::from_duration(LONGEST);
        let finish = |_, (): &mut (), state: &mut Rwm| {
            if state.shell.busy_until.is_some_and(|until| until <= Instant::now()) {
                state.start_finished();
            }
            TimeoutAction::Drop
        };
        if let Err(error) = self.handle.insert_source(timer, finish) {
            warn!(%error, "The pointer will not show that a program starts");
            self.start_finished();
        }
    }

    pub fn start_finished(&mut self) {
        if self.shell.busy_until.take().is_some() {
            self.refresh_pointer_focus();
        }
    }

    pub fn start_app(&mut self, app: &App) {
        self.show_start();
        let mut words = app.command.clone();
        if app.in_terminal {
            let Some(terminal) = self.terminal() else {
                return;
            };
            words = terminal_command(&terminal, &words);
        }
        self.start_words(&words, app.folder.as_deref());
    }

    pub fn launch_app(&mut self, id: &str) {
        if let Some(app) = self.shell.apps.get(id).cloned() {
            self.start_app(&app);
            return;
        }
        let path = Path::new(id);
        let Some(app) = fs::read_to_string(path).ok().and_then(|text| parse_app(id.to_owned(), &text)) else {
            self.show_message("error", "Shortcut", "The program of this shortcut is no longer installed.");
            return;
        };
        if is_trusted_shortcut(path) {
            self.start_app(&app);
        } else {
            let text = format!(
                "The shortcut \"{}\" is not marked as a program, so it was not started. Make the file executable if you trust it.",
                app.name
            );
            self.show_message("warning", "Shortcut", &text);
        }
    }

    fn terminal(&mut self) -> Option<Vec<String>> {
        let found = find_terminal(&self.config.terminal);
        if found.is_none() {
            self.show_message("error", "Terminal", "No terminal is installed. Install foot and try again.");
        }
        found
    }

    pub fn open_terminal(&mut self) {
        self.open_terminal_in(None);
    }

    pub fn open_terminal_in(&mut self, folder: Option<&Path>) {
        if let Some(words) = self.terminal() {
            self.start_words(&words, folder);
        }
    }

    pub fn open_with_default_program(&mut self, target: &str) {
        self.show_start();
        self.start_words(&["xdg-open".to_owned(), target.to_owned()], None);
    }

    pub fn open_browser(&mut self) {
        match self.shell.apps.browser().cloned() {
            Some(browser) => self.start_app(&browser),
            None => self.show_message("information", "Web Browser", "No web browser is installed."),
        }
    }

    pub fn open_path(&mut self, path: &Path) {
        if path.starts_with(home_folder())
            && !path.exists()
            && let Err(error) = fs::create_dir_all(path)
        {
            warn!(%error, ?path, "Could not create a folder");
        }
        let file_manager = self.shell.apps.file_manager().filter(|_| path.is_dir()).cloned();
        match file_manager {
            Some(app) => self.open_with(&app.id, path),
            None => self.open_with_default_program(&path.to_string_lossy()),
        }
    }

    pub fn open_network_editor(&mut self) {
        if find_program("nm-connection-editor").is_some() {
            self.start_words(&["nm-connection-editor".to_owned()], None);
        } else if let Some(terminal) = self.terminal() {
            self.start_words(&terminal_command(&terminal, &["nmtui".to_owned()]), None);
        }
    }

    /// Runs what the user typed, which can be a program, a path or a web address.
    pub fn run_command(&mut self, typed: &str) {
        if typed.is_empty() {
            return;
        }
        self.shell.run_history.retain(|old| old != typed);
        self.shell.run_history.push(typed.to_owned());
        if self.shell.run_history.len() > MAX_RUN_HISTORY {
            self.shell.run_history.remove(0);
        }
        let path = expand_home(typed);
        let words = split_words(typed);
        let is_program = words
            .first()
            .is_some_and(|name| find_program(&expand_home(name).to_string_lossy()).is_some());
        if is_program {
            let mut words = words;
            words[0] = expand_home(&words[0]).to_string_lossy().into_owned();
            self.start_words(&words, None);
        } else if path.is_absolute() && path.exists() {
            self.open_with_default_program(&path.to_string_lossy());
        } else if is_web_address(typed) {
            let address = if typed.contains("://") {
                typed.to_owned()
            } else {
                format!("https://{typed}")
            };
            self.open_with_default_program(&address);
        } else {
            self.show_message("error", typed, &format!("\"{typed}\" was not found. Check the name and try again."));
        }
    }

    pub fn start_lock_program(&mut self) {
        if self.lock.is_locked() && !self.lock.is_abandoned() {
            return;
        }
        if find_program(LOCK_PROGRAM).is_none() {
            self.show_message("error", "Lock", "The screen cannot be locked because swaylock is not installed.");
            return;
        }
        let palette = self.shell.painter.theme.palette();
        let hex = |color: crate::ui::theme::Color| format!("{:02x}{:02x}{:02x}", color.red(), color.green(), color.blue());
        let mut command = self.program(LOCK_PROGRAM);
        command.args([
            "--color",
            &hex(palette.desktop),
            "--inside-color",
            &hex(palette.face),
            "--ring-color",
            &hex(palette.active_title),
        ]);
        command.args([
            "--key-hl-color",
            &hex(palette.edge_highlight),
            "--text-color",
            &hex(palette.face_text),
            "--font",
            "Liberation Sans",
        ]);
        command.args(["--indicator-idle-visible", "--show-failed-attempts", "--ignore-empty-password"]);
        if let Err(error) = self.start(command) {
            warn!(%error, "Could not lock the screen");
        }
    }

    /// Runs once when programs can be started.
    pub fn session_ready(&mut self) {
        if std::mem::replace(&mut self.is_session_ready, true) {
            return;
        }
        info!(socket = self.socket_name, x11 = ?self.xwayland.display_number, "Ready for programs");
        if self.backend.is_nested() {
            return;
        }
        self.share_session_variables();
        self.apply_theme_to_programs();
        for app in autostart_apps() {
            let program = app.command.first().and_then(|name| find_program(name));
            let is_replaced = REPLACED_PROGRAMS.contains(&app.id.as_str());
            if program.as_deref().is_some_and(|program| !is_running(program)) && !is_replaced {
                self.start_app(&app);
            }
        }
        let agent = PASSWORD_AGENTS.into_iter().map(Path::new).find(|agent| agent.exists());
        if let Some(agent) = agent.filter(|agent| !is_running(agent)) {
            self.start_words(&[agent.to_string_lossy().into_owned()], None);
        }
    }

    /// Lets services that start later reach this desktop.
    fn share_session_variables(&mut self) {
        let mut command = self.program("dbus-update-activation-environment");
        if Path::new("/run/systemd/system").exists() {
            command.arg("--systemd");
        }
        command.args(SESSION_VARIABLES);
        if let Err(error) = self.start(command) {
            warn!(%error, "Background services may not find the screen");
        }
    }

    /// Asks programs to use light or dark colors that fit the desktop.
    pub fn apply_theme_to_programs(&mut self) {
        if self.backend.is_nested() || find_program("gsettings").is_none() {
            return;
        }
        let is_dark = self.theme().kind == ThemeKind::Dark;
        let scheme = if is_dark { "prefer-dark" } else { "prefer-light" };
        let icon_theme = if is_dark { "We10X-dark" } else { "We10X" };
        let (own_theme, standard_theme) = if is_dark {
            ("ntrwm-dark", "Adwaita-dark")
        } else {
            ("ntrwm", "Adwaita")
        };
        let is_installed = |folder: &str, name: &str| data_folders().iter().any(|data| data.join(folder).join(name).is_dir());
        let window_theme = if is_installed("themes", own_theme) {
            own_theme
        } else {
            standard_theme
        };
        let mut settings = vec![
            ("org.gnome.desktop.interface", "color-scheme", scheme),
            ("org.gnome.desktop.interface", "gtk-theme", window_theme),
            ("org.gnome.desktop.wm.preferences", "button-layout", "icon:minimize,maximize,close"),
        ];
        if is_installed("icons", icon_theme) {
            settings.push(("org.gnome.desktop.interface", "icon-theme", icon_theme));
        }
        for (schema, key, value) in settings {
            let mut command = self.program("gsettings");
            command.args(["set", schema, key, value]);
            if let Err(error) = self.start(command) {
                warn!(%error, key, "Could not change a program setting");
            }
        }
    }
}

/// Only files the user marked as executable are started from the desktop folder.
fn is_trusted_shortcut(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.permissions().mode() & 0o100 != 0)
}

fn expand_home(text: &str) -> PathBuf {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => home_folder().join(rest.trim_start_matches('/')),
        _ => PathBuf::from(text),
    }
}

fn is_web_address(text: &str) -> bool {
    let has_spaces = text.contains(char::is_whitespace);
    let host = text.split(['/', ':']).next().unwrap_or_default();
    let has_ending = host
        .rsplit_once('.')
        .is_some_and(|(name, ending)| !name.is_empty() && ending.len() > 1 && !ending.contains('-'));
    !has_spaces && (text.starts_with("http://") || text.starts_with("https://") || has_ending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_web_addresses() {
        assert!(is_web_address("archlinux.org/packages"));
        assert!(is_web_address("http://localhost:8080"));
        assert!(!is_web_address("firefox"));
        assert!(!is_web_address("look at this.txt"));
    }

    #[test]
    fn expands_the_home_folder_only_at_the_start() {
        assert_eq!(expand_home("~/notes"), home_folder().join("notes"));
        assert_eq!(expand_home("~other"), PathBuf::from("~other"));
    }
}
