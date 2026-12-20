//! Installed applications, read from desktop entry files.

use std::{
    collections::{HashMap, HashSet},
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{config::config_folder, ui::icons::data_folders};

const DESKTOP_NAME: &str = "ntrwm";
const FOLDER_TYPE: &str = "inode/directory";
const WEB_LINK_TYPE: &str = "x-scheme-handler/https";
const TERMINALS: &[&str] = &[
    "foot",
    "alacritty",
    "kitty",
    "wezterm",
    "konsole",
    "gnome-terminal",
    "xfce4-terminal",
    "lxterminal",
    "xterm",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Accessories,
    Games,
    Graphics,
    Internet,
    Multimedia,
    Office,
    Programming,
    Settings,
    System,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Accessories => "Accessories",
            Category::Games => "Games",
            Category::Graphics => "Graphics",
            Category::Internet => "Internet",
            Category::Multimedia => "Multimedia",
            Category::Office => "Office",
            Category::Programming => "Programming",
            Category::Settings => "Settings",
            Category::System => "System Tools",
        }
    }

    fn from_list(categories: &str) -> Self {
        let has = |name: &str| categories.split(';').any(|category| category == name);
        match () {
            () if has("Settings") => Category::Settings,
            () if has("Game") => Category::Games,
            () if has("Development") => Category::Programming,
            () if has("Graphics") => Category::Graphics,
            () if has("Network") => Category::Internet,
            () if has("AudioVideo") || has("Audio") || has("Video") => Category::Multimedia,
            () if has("Office") => Category::Office,
            () if has("System") => Category::System,
            () => Category::Accessories,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// File name without its extension.
    pub id: String,
    pub name: String,
    pub icon: String,
    pub command: Vec<String>,
    pub folder: Option<PathBuf>,
    pub category: Category,
    pub in_terminal: bool,
    /// Extra words the search looks at.
    pub keywords: String,
    window_class: String,
    is_hidden: bool,
    opens_web_links: bool,
    /// Whether the entry says it is a program for browsing folders.
    is_file_manager: bool,
    /// Kinds of files the program opens, each followed by a semicolon.
    file_types: String,
    starts_with_session: bool,
}

/// All applications, sorted by name.
#[derive(Default)]
pub struct AppList {
    apps: Vec<App>,
    folders: Vec<(PathBuf, Option<SystemTime>)>,
}

impl AppList {
    pub fn load() -> Self {
        let mut list = Self::default();
        list.reload();
        list
    }

    /// Reads the files again if a program was installed or removed.
    pub fn refresh(&mut self) {
        if self.folders.iter().any(|(folder, changed)| modified(folder) != *changed) {
            self.reload();
        }
    }

    pub fn visible(&self) -> impl Iterator<Item = &App> {
        self.apps.iter().filter(|app| !app.is_hidden)
    }

    pub fn get(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.id == id)
    }

    pub fn browser(&self) -> Option<&App> {
        let chosen = chosen_apps(&[config_folder()], WEB_LINK_TYPE).into_iter().next();
        chosen
            .and_then(|id| self.get(&id))
            .or_else(|| self.visible().find(|app| app.opens_web_links))
    }

    /// Returns visible applications that open a kind of file.
    pub fn that_open(&self, file_type: &str) -> impl Iterator<Item = &App> {
        self.visible()
            .filter(move |app| app.file_types.split(';').any(|kind| kind.starts_with(file_type)))
    }

    /// Returns the folder browser the user or the system prefers, never a tool that only measures or packs folders.
    pub fn file_manager(&self) -> Option<&App> {
        self.file_manager_from(&chosen_apps(&mime_list_folders(), FOLDER_TYPE))
    }

    fn file_manager_from(&self, preferred: &[String]) -> Option<&App> {
        let is_usable = |app: &&App| app.is_file_manager && !app.is_hidden;
        let chosen = preferred.iter().filter_map(|id| self.get(id)).find(is_usable);
        chosen.or_else(|| self.that_open(FOLDER_TYPE).find(is_usable))
    }

    pub fn terminal(&self) -> Option<&App> {
        let is_terminal = |name: &&str| {
            self.visible()
                .find(|app| app.command.first().is_some_and(|command| command == name))
        };
        TERMINALS.iter().find_map(is_terminal)
    }

    /// Finds the application a window belongs to.
    pub fn for_window(&self, app_id: &str) -> Option<&App> {
        if app_id.is_empty() {
            return None;
        }
        let matches = |text: &str| text.eq_ignore_ascii_case(app_id);
        let last_part = |id: &str| id.rsplit('.').next().is_some_and(matches);
        let exact = self.apps.iter().find(|app| matches(&app.id) || matches(&app.window_class));
        exact.or_else(|| self.apps.iter().find(|app| last_part(&app.id)))
    }

    /// Returns visible applications whose name starts with the text, then those that contain it.
    pub fn search(&self, text: &str) -> Vec<&App> {
        let wanted = text.to_lowercase();
        let rank = |app: &App| {
            let name = app.name.to_lowercase();
            if name.starts_with(&wanted) {
                return Some(0);
            }
            if name.split_whitespace().any(|word| word.starts_with(&wanted)) {
                return Some(1);
            }
            let is_mentioned = name.contains(&wanted) || app.id.to_lowercase().contains(&wanted) || app.keywords.contains(&wanted);
            is_mentioned.then_some(2)
        };
        let mut found: Vec<_> = self.visible().filter_map(|app| Some((rank(app)?, app))).collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, app)| app).collect()
    }

    fn reload(&mut self) {
        let folders: Vec<_> = data_folders().into_iter().map(|folder| folder.join("applications")).collect();
        let mut seen = HashSet::new();
        self.apps.clear();
        for folder in &folders {
            let mut files = Vec::new();
            collect_entries(folder, folder, &mut files);
            for (id, path) in files {
                if !seen.insert(id.clone()) {
                    continue;
                }
                if let Some(app) = fs::read_to_string(path).ok().and_then(|text| parse_app(id, &text)) {
                    self.apps.push(app);
                }
            }
        }
        self.apps.sort_by_key(|app| app.name.to_lowercase());
        self.folders = folders.into_iter().map(|folder| (folder.clone(), modified(&folder))).collect();
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

fn collect_entries(root: &Path, folder: &Path, files: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_entries(root, &path, files);
            continue;
        }
        if path.extension().is_some_and(|extension| extension == "desktop")
            && let Ok(relative) = path.strip_prefix(root)
        {
            let id = relative.with_extension("").to_string_lossy().replace('/', "-");
            files.push((id, path));
        }
    }
}

/// Reads the main section of a desktop entry. Returns nothing for entries that are not programs.
pub fn parse_app(id: String, text: &str) -> Option<App> {
    let lines = text.lines().map(str::trim).skip_while(|line| *line != "[Desktop Entry]").skip(1);
    let section = lines.take_while(|line| !line.starts_with('['));
    let values: HashMap<&str, &str> = section
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim(), value.trim()))
        .collect();
    let get = |key: &str| values.get(key).copied().unwrap_or_default();
    let is_true = |key: &str| get(key) == "true";
    if get("Type") != "Application" || get("Name").is_empty() || is_true("Hidden") {
        return None;
    }
    let is_missing = !get("TryExec").is_empty() && find_program(get("TryExec")).is_none();
    let is_listed = |key: &str| get(key).split(';').any(|desktop| desktop == DESKTOP_NAME);
    let is_for_others = !get("OnlyShowIn").is_empty() && !is_listed("OnlyShowIn");
    let command = split_command(get("Exec"), get("Name"), get("Icon"));
    let can_run = !is_missing && !is_for_others && !is_listed("NotShowIn") && !command.is_empty();
    Some(App {
        name: localized(&values, "Name").to_owned(),
        icon: get("Icon").to_owned(),
        folder: Some(get("Path")).filter(|path| !path.is_empty()).map(PathBuf::from),
        category: Category::from_list(get("Categories")),
        in_terminal: is_true("Terminal"),
        keywords: format!("{} {}", localized(&values, "Keywords"), get("GenericName")).to_lowercase(),
        window_class: get("StartupWMClass").to_owned(),
        is_hidden: is_true("NoDisplay") || !can_run,
        file_types: get("MimeType").to_owned(),
        opens_web_links: get("MimeType").split(';').any(|kind| kind == WEB_LINK_TYPE),
        is_file_manager: get("Categories").split(';').any(|category| category == "FileManager"),
        starts_with_session: can_run && get("X-GNOME-Autostart-enabled") != "false",
        id,
        command,
    })
}

/// Returns the web address of a desktop entry that is only a link.
pub fn link_address(text: &str) -> Option<&str> {
    let is_link = text.lines().any(|line| line.trim() == "Type=Link");
    let address = text.lines().find_map(|line| line.trim().strip_prefix("URL="))?;
    let is_web = address.starts_with("https://") || address.starts_with("http://");
    (is_link && is_web).then_some(address)
}

fn localized<'a>(values: &HashMap<&str, &'a str>, key: &str) -> &'a str {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| env::var(name).ok().filter(|value| !value.is_empty()));
    let locale = locale.unwrap_or_default();
    let full = locale.split(['.', '@']).next().unwrap_or_default();
    let language = full.split('_').next().unwrap_or_default();
    let candidates = [format!("{key}[{full}]"), format!("{key}[{language}]"), key.to_owned()];
    candidates
        .iter()
        .find_map(|name| values.get(name.as_str()).copied())
        .unwrap_or_default()
}

/// Splits an Exec line into arguments and fills in its field codes.
fn split_command(exec: &str, name: &str, icon: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    for word in split_words(exec) {
        match word.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" | "%k" => {}
            "%i" if icon.is_empty() => {}
            "%i" => arguments.extend(["--icon".to_owned(), icon.to_owned()]),
            "%c" => arguments.push(name.to_owned()),
            _ => arguments.push(remove_field_codes(&word)),
        }
    }
    arguments
}

fn remove_field_codes(word: &str) -> String {
    let mut result = String::new();
    let mut characters = word.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            result.push(character);
        } else if characters.next() == Some('%') {
            result.push('%');
        }
    }
    result
}

/// Splits text into words. Quotes keep spaces, and a backslash keeps the next character.
pub fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' if quote != Some('\'') => word.get_or_insert_default().extend(characters.next()),
            _ if quote == Some(character) => quote = None,
            '"' | '\'' if quote.is_none() => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            _ if character.is_whitespace() && quote.is_none() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    words
}

/// Finds a program the way a shell would.
pub fn find_program(name: &str) -> Option<PathBuf> {
    let is_program = |path: &PathBuf| fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(is_program);
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(is_program)
}

/// Returns the terminal from the settings, or the first one that is installed.
pub fn find_terminal(preferred: &str) -> Option<Vec<String>> {
    let chosen = split_words(preferred);
    if chosen.first().is_some_and(|program| find_program(program).is_some()) {
        return Some(chosen);
    }
    TERMINALS
        .iter()
        .find(|terminal| find_program(terminal).is_some())
        .map(|terminal| vec![(*terminal).to_owned()])
}

/// Returns the words that run a command in a terminal.
pub fn terminal_command(terminal: &[String], command: &[String]) -> Vec<String> {
    let program = terminal
        .first()
        .map(Path::new)
        .and_then(Path::file_name)
        .unwrap_or_default()
        .to_string_lossy();
    let separator: &[&str] = match program.as_ref() {
        "foot" | "kitty" => &[],
        "wezterm" => &["start", "--"],
        "gnome-terminal" => &["--"],
        _ => &["-e"],
    };
    terminal
        .iter()
        .cloned()
        .chain(separator.iter().map(|word| (*word).to_owned()))
        .chain(command.iter().cloned())
        .collect()
}

/// Returns the programs that start with the session. Entries in the home folder replace system ones.
pub fn autostart_apps() -> Vec<App> {
    let system = env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|folders| !folders.is_empty())
        .unwrap_or_else(|| "/etc/xdg".to_owned());
    let folders = std::iter::once(config_folder()).chain(env::split_paths(&system));
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for folder in folders {
        let folder = folder.join("autostart");
        let mut files = Vec::new();
        collect_entries(&folder, &folder, &mut files);
        files.sort();
        files.retain(|(id, _)| seen.insert(id.clone()));
        let entries = files
            .into_iter()
            .filter_map(|(id, path)| parse_app(id, &fs::read_to_string(path).ok()?));
        apps.extend(entries.filter(|app| app.starts_with_session));
    }
    apps
}

/// Returns the folders that hold lists of default programs, the user's first.
fn mime_list_folders() -> Vec<PathBuf> {
    let data = data_folders().into_iter().map(|folder| folder.join("applications"));
    std::iter::once(config_folder()).chain(data).collect()
}

/// Returns the ids of the programs chosen for a kind of file, the most preferred first.
fn chosen_apps(folders: &[PathBuf], file_type: &str) -> Vec<String> {
    let names = [format!("{DESKTOP_NAME}-mimeapps.list"), "mimeapps.list".to_owned()];
    let lists = folders.iter().flat_map(|folder| names.iter().map(move |name| folder.join(name)));
    let mut ids = Vec::new();
    for text in lists.filter_map(|list| fs::read_to_string(list).ok()) {
        for id in default_apps_in(&text, file_type) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

/// Returns the programs a mimeapps list chooses for a kind of file.
fn default_apps_in(text: &str, file_type: &str) -> Vec<String> {
    let lines = text.lines().skip_while(|line| line.trim() != "[Default Applications]").skip(1);
    let mut section = lines.take_while(|line| !line.starts_with('['));
    let Some((_, files)) = section.find_map(|line| line.split_once('=').filter(|(kind, _)| kind.trim() == file_type)) else {
        return Vec::new();
    };
    let ids = files.split(';').map(|file| file.trim().trim_end_matches(".desktop"));
    ids.filter(|id| !id.is_empty()).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=Text Editor\nExec=editor --new \"a b\" %U\nIcon=edit\nCategories=GTK;Utility;\n\
        StartupWMClass=Editor\n[Desktop Action other]\nName=Other\nExec=wrong";

    fn list(entries: &[(&str, &str)]) -> AppList {
        AppList {
            apps: entries.iter().filter_map(|(id, text)| parse_app((*id).into(), text)).collect(),
            folders: Vec::new(),
        }
    }

    #[test]
    fn reads_the_main_section_only() {
        let app = parse_app("editor".into(), ENTRY).unwrap();
        assert_eq!(app.name, "Text Editor");
        assert_eq!(app.command, ["editor", "--new", "a b"]);
        assert_eq!(app.category, Category::Accessories);
        assert!(!app.is_hidden);
    }

    #[test]
    fn folders_open_in_a_file_manager_and_never_in_a_disk_tool() {
        let entry = |name: &str, categories: &str| {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=sh\nMimeType=inode/directory;\nCategories={categories}")
        };
        let disk_tool = entry("Disk Usage Analyzer", "GTK;System;Filesystem;Utility;");
        let archiver = entry("Ark", "Qt;KDE;Utility;Archiving;");
        let dolphin = entry("Dolphin", "Qt;KDE;System;FileTools;FileManager;");
        let nautilus = entry("Files", "GTK;GNOME;Utility;Core;FileManager;");
        let apps = list(&[
            ("baobab", &disk_tool),
            ("ark", &archiver),
            ("dolphin", &dolphin),
            ("nautilus", &nautilus),
        ]);
        let chosen = |preferred: &[&str]| {
            let preferred: Vec<String> = preferred.iter().map(|id| (*id).to_owned()).collect();
            apps.file_manager_from(&preferred).map(|app| app.id.clone())
        };
        assert_eq!(chosen(&[]).as_deref(), Some("dolphin"));
        assert_eq!(chosen(&["ark", "baobab", "nautilus"]).as_deref(), Some("nautilus"));
    }

    #[test]
    fn mimeapps_lists_keep_their_order() {
        let text = "[Added Associations]\ninode/directory=wrong.desktop\n[Default Applications]\ninode/directory=a.desktop; b.desktop;\n";
        assert_eq!(default_apps_in(text, FOLDER_TYPE), ["a", "b"]);
        assert!(default_apps_in(text, WEB_LINK_TYPE).is_empty());
    }

    #[test]
    fn hidden_entries_are_found_for_windows_but_not_listed() {
        let apps = list(&[(
            "org.example.Tool",
            "[Desktop Entry]\nType=Application\nName=Tool\nExec=tool\nNoDisplay=true",
        )]);
        assert_eq!(apps.visible().count(), 0);
        assert_eq!(apps.for_window("tool").unwrap().name, "Tool");
    }

    #[test]
    fn search_puts_names_that_start_with_the_text_first() {
        let entry = |name: &str| format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x");
        let apps = list(&[("a", &entry("My Files")), ("b", &entry("Files")), ("c", &entry("Profiles"))]);
        let names: Vec<_> = apps.search("fil").into_iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, ["Files", "My Files", "Profiles"]);
    }

    #[test]
    fn windows_match_by_class_and_by_the_end_of_the_id() {
        let apps = list(&[
            ("org.kde.konsole", "[Desktop Entry]\nType=Application\nName=Konsole\nExec=konsole"),
            ("edit", ENTRY),
        ]);
        assert_eq!(apps.for_window("konsole").unwrap().name, "Konsole");
        assert_eq!(apps.for_window("Editor").unwrap().name, "Text Editor");
        assert!(apps.for_window("").is_none());
    }

    #[test]
    fn quotes_and_backslashes_keep_characters_together() {
        assert_eq!(split_words(r#"run 'a b' "c \" d" e\ f "" "#), ["run", "a b", "c \" d", "e f", ""]);
    }

    #[test]
    fn percent_signs_survive() {
        assert_eq!(split_command("show 100%% %f", "", ""), ["show", "100%"]);
    }
}
