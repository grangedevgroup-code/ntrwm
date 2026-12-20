//! The desktop menu and what it does with files.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use rustix::buffer::spare_capacity;
use smithay::{
    reexports::calloop::{Interest, Mode, PostAction, generic::Generic},
    utils::{Logical, Point},
};
use tracing::{debug, warn};

use crate::{
    action::{Action, FileCommand, NewItem},
    clock,
    config::{DesktopSettings, home_folder},
    files::{self, COPIED_FILES_TYPE, CopiedFiles, FILE_LIST_TYPE, file_type_for, free_path, picture_for, size_label},
    new_files::{self, FileGroup, FileType, GROUPS},
    services::ServiceEvent,
    state::Rwm,
    ui::{
        desktop::{Desktop, IconKind, IconTarget, desktop_folder, trash_folder},
        menu::{Anchor, MenuIcon, MenuItem, MenuStyle},
    },
};

const ICON_SIZES: [(&str, i32); 3] = [("Large icons", 64), ("Medium icons", 48), ("Small icons", 32)];
const SORT_ORDERS: [(&str, &str); 4] = [("Name", "name"), ("Size", "size"), ("Item type", "type"), ("Date modified", "date")];
const MAX_OPEN_WITH: usize = 10;
const MAX_TEMPLATES: usize = 20;

fn file_type_named(extension: &str) -> Option<&'static FileType> {
    new_files::all().find(|file_type| file_type.extension == extension)
}

/// Creates a file or folder. An existing one is never replaced.
fn write_item(new: &NewItem, path: &Path) -> io::Result<()> {
    match new {
        NewItem::Folder => fs::create_dir(path),
        NewItem::TextDocument => files::create_file(path),
        NewItem::File(extension) => file_type_named(extension).ok_or(io::ErrorKind::NotFound)?.create(path),
        NewItem::FromTemplate(template) => files::copy_new(template, path),
        NewItem::Shortcut => Err(io::ErrorKind::Unsupported.into()),
    }
}

fn item(label: &str, icon: &'static str, action: Action) -> MenuItem {
    MenuItem::new(label, MenuIcon::BuiltIn(icon), action)
}

fn plain(label: &str, action: Action) -> MenuItem {
    MenuItem::new(label, MenuIcon::None, action)
}

fn marked(label: &str, is_marked: bool, mark: MenuIcon, action: Action) -> MenuItem {
    MenuItem::new(label, if is_marked { mark } else { MenuIcon::None }, action)
}

fn templates() -> Vec<MenuItem> {
    let files = fs::read_dir(home_folder().join("Templates")).into_iter().flatten().flatten();
    let mut paths: Vec<PathBuf> = files.map(|file| file.path()).filter(|path| path.is_file()).collect();
    paths.sort();
    paths.truncate(MAX_TEMPLATES);
    let template = |path: PathBuf| {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        item(&name, picture_for(&path), Action::New(NewItem::FromTemplate(path)))
    };
    paths.into_iter().map(template).collect()
}

/// Returns the menu of one group of file types.
fn file_group(group: &'static FileGroup) -> MenuItem {
    let types = group.types.iter().map(|file_type| {
        let picture = picture_for(Path::new(&file_type.file_name()));
        item(file_type.label, picture, Action::New(NewItem::File(file_type.extension)))
    });
    MenuItem::submenu(group.label, MenuIcon::BuiltIn(group.icon), types.collect())
}

/// Reads the waiting messages of a folder watch. Returns whether there were any.
fn read_changes(watch: &std::os::fd::OwnedFd) -> bool {
    let mut buffer = Vec::with_capacity(4096);
    let mut has_changes = false;
    while rustix::io::read(watch, spare_capacity(&mut buffer)).is_ok_and(|count| count > 0) {
        has_changes = true;
        buffer.clear();
    }
    has_changes
}

impl Rwm {
    pub fn reload_desktop(&mut self) {
        self.shell.desktop.reload(&self.config.desktop);
        self.shell.needs_update = true;
    }

    /// Updates the desktop whenever its files or the trash change.
    pub fn watch_desktop_folder(&mut self) {
        if let Err(error) = fs::create_dir_all(desktop_folder()) {
            warn!(%error, "Could not create the desktop folder");
        }
        let started = files::watch_folders(&[desktop_folder(), trash_folder()]).and_then(|watch| {
            let source = Generic::new(watch, Interest::READ, Mode::Level);
            let inserted = self.handle.insert_source(source, |_, watch, state| {
                if read_changes(watch) {
                    state.reload_desktop();
                }
                Ok(PostAction::Continue)
            });
            inserted.map_err(|error| io::Error::other(error.to_string()))
        });
        if let Err(error) = started {
            warn!(%error, "The desktop will not update by itself");
        }
    }

    fn change_desktop_settings(&mut self, change: impl FnOnce(&mut DesktopSettings)) {
        let mut config = self.config.clone();
        change(&mut config.desktop);
        self.apply_config(config);
    }

    pub fn sort_desktop(&mut self, order: &str) {
        self.change_desktop_settings(|desktop| order.clone_into(&mut desktop.sort_by));
    }

    pub fn set_icon_size(&mut self, icon_px: i32) {
        self.change_desktop_settings(|desktop| desktop.icon_px = icon_px);
    }

    pub fn toggle_desktop_icons(&mut self) {
        self.change_desktop_settings(|desktop| desktop.show_icons = !desktop.show_icons);
    }

    pub fn toggle_system_monitor(&mut self) {
        self.change_desktop_settings(|desktop| desktop.show_system_monitor = !desktop.show_system_monitor);
    }

    pub fn open_desktop_menu(&mut self, position: Point<i32, Logical>) {
        let desktop = &self.config.desktop;
        let mut view: Vec<MenuItem> = ICON_SIZES
            .iter()
            .map(|(label, size)| marked(label, *size == desktop.icon_px, MenuIcon::Radio, Action::SetIconSize(*size)))
            .collect();
        view.push(MenuItem::separator());
        view.push(marked(
            "Show desktop icons",
            desktop.show_icons,
            MenuIcon::Check,
            Action::ToggleDesktopIcons,
        ));
        view.push(marked(
            "Show system monitor",
            desktop.show_system_monitor,
            MenuIcon::Check,
            Action::ToggleSystemMonitor,
        ));
        let sort = SORT_ORDERS
            .iter()
            .map(|(label, order)| marked(label, *order == desktop.sort_by, MenuIcon::Radio, Action::SortDesktop(order)))
            .collect();
        let mut new = vec![
            item("Folder", "folder", Action::New(NewItem::Folder)),
            item("Text Document", "file", Action::New(NewItem::TextDocument)),
        ];
        new.insert(1, item("Shortcut", "link", Action::New(NewItem::Shortcut)));
        new.push(MenuItem::separator());
        new.extend(GROUPS.iter().map(file_group));
        let templates = templates();
        if !templates.is_empty() {
            new.push(MenuItem::submenu("Templates", MenuIcon::BuiltIn("documents"), templates));
        }
        let items = vec![
            MenuItem::submenu("View", MenuIcon::None, view),
            MenuItem::submenu("Sort by", MenuIcon::None, sort),
            item("Refresh", "refresh", Action::RefreshDesktop),
            MenuItem::separator(),
            item("Paste", "paste", Action::PasteFiles).enabled_if(self.can_paste_files()),
            MenuItem::submenu("New", MenuIcon::BuiltIn("new-file"), new),
            MenuItem::separator(),
            item("Open Desktop Folder", "folder", Action::OpenPath(desktop_folder())),
            item("Open in Terminal", "terminal", Action::OpenTerminalIn(desktop_folder())),
            MenuItem::submenu(
                "Windows",
                MenuIcon::None,
                vec![
                    plain("Cascade", Action::CascadeWindows),
                    plain("Tile", Action::TileWindows),
                    plain("Show desktop", Action::ShowDesktop),
                ],
            ),
            MenuItem::separator(),
            item("Display Settings", "display", Action::ShowSettings),
            item("Personalize", "settings", Action::ShowSettings),
        ];
        self.open_menu(items, MenuStyle::Compact, Anchor::Below(position), None);
    }

    /// Opens the menu for the selected desktop icons, or for the desktop when none is selected.
    pub fn open_selection_menu(&mut self, position: Point<i32, Logical>) {
        let selection = self.shell.desktop.selection();
        let items = match selection.as_slice() {
            [] => return self.open_desktop_menu(position),
            [icon] => self.icon_items(icon),
            _ => self.selection_items(),
        };
        self.open_menu(items, MenuStyle::Compact, Anchor::Below(position), None);
    }

    fn icon_items(&self, icon: &IconTarget) -> Vec<MenuItem> {
        let mut items = vec![plain("Open", icon.action.clone())];
        match &icon.kind {
            IconKind::Place => {}
            IconKind::Trash => items.push(item("Empty Trash", "delete", Action::EmptyTrash)),
            IconKind::File(path) => items.extend(self.file_items(path)),
        }
        items
    }

    /// Returns the menu entries for several selected icons.
    fn selection_items(&self) -> Vec<MenuItem> {
        let files = self.shell.desktop.selected_files();
        let mut items = vec![plain("Open", Action::OpenSelectedIcons)];
        if files.is_empty() {
            return items;
        }
        let command = |command| Action::File(command, files.clone());
        items.extend([
            MenuItem::separator(),
            item("Cut", "cut", command(FileCommand::Cut)),
            item("Copy", "copy", command(FileCommand::Copy)),
            plain("Copy path", command(FileCommand::CopyPath)),
            MenuItem::separator(),
            item("Delete", "delete", command(FileCommand::Delete)),
        ]);
        items
    }

    fn file_items(&self, path: &Path) -> Vec<MenuItem> {
        let command = |command| Action::File(command, vec![path.to_owned()]);
        let apps = self.shell.apps.that_open(file_type_for(picture_for(path))).take(MAX_OPEN_WITH);
        let open_with = apps.map(|app| {
            let action = Action::OpenWith {
                app: app.id.clone(),
                path: path.to_owned(),
            };
            MenuItem::new(app.name.as_str(), MenuIcon::App(app.icon.clone()), action)
        });
        let mut items = vec![MenuItem::submenu("Open with", MenuIcon::None, open_with.collect())];
        if path.is_dir() {
            items.push(item("Open in Terminal", "terminal", Action::OpenTerminalIn(path.to_owned())));
        }
        items.extend([
            MenuItem::separator(),
            item("Cut", "cut", command(FileCommand::Cut)),
            item("Copy", "copy", command(FileCommand::Copy)),
            plain("Copy path", command(FileCommand::CopyPath)),
            MenuItem::separator(),
            item("Delete", "delete", command(FileCommand::Delete)),
            item("Rename", "rename", command(FileCommand::Rename)),
            MenuItem::separator(),
            item("Properties", "properties", command(FileCommand::Properties)),
        ]);
        items
    }

    pub fn run_file_command(&mut self, command: FileCommand, paths: Vec<PathBuf>) {
        let Some(first) = paths.first().cloned() else {
            return;
        };
        match command {
            FileCommand::Cut | FileCommand::Copy => self.copy_files(CopiedFiles {
                paths,
                is_cut: command == FileCommand::Cut,
            }),
            FileCommand::CopyPath => {
                let lines: Vec<String> = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
                self.copy_text(lines.join("\n"));
            }
            FileCommand::Delete => self.run_file_work(move || {
                let failures: Vec<String> = paths.iter().filter_map(|path| files::move_to_trash(path).err()).collect();
                failures.into_iter().next().map_or(Ok(()), Err)
            }),
            FileCommand::Rename => self.ask_file_name(first),
            FileCommand::Properties => self.show_properties(&first),
        }
    }

    /// Changes which desktop icons are selected and shows it.
    pub fn change_icons(&mut self, change: impl FnOnce(&mut Desktop)) {
        change(&mut self.shell.desktop);
        self.shell.needs_update = true;
    }

    /// Opens the menu of the selection below the icon the keyboard is on, as Shift+F10 does.
    pub fn open_icon_menu_from_keyboard(&mut self) {
        let corner = self
            .shell
            .desktop
            .focused_rect()
            .map(|rect| rect.loc + Point::from((rect.size.w / 2, rect.size.h / 2)));
        let fallback = || {
            self.active_output()
                .map(|output| self.work_area(&output).loc + Point::from((40, 40)))
        };
        if let Some(corner) = corner.or_else(fallback) {
            self.open_selection_menu(corner);
        }
    }

    /// Opens every selected desktop icon.
    pub fn open_selected_icons(&mut self) {
        for icon in self.shell.desktop.selection() {
            self.perform(icon.action);
        }
    }

    /// Changes files on another thread and tells the user if it did not work.
    fn run_file_work(&self, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.services.run_alone("files", move |events| {
            if let Err(error) = work() {
                crate::services::send(events, ServiceEvent::Failed(error));
            }
        });
    }

    /// Asks for the name of a new item. Nothing is created until the user confirms it.
    pub fn create_item(&mut self, new: NewItem) {
        let name = match &new {
            NewItem::Folder => "New folder".to_owned(),
            NewItem::TextDocument => "New Text Document.txt".to_owned(),
            NewItem::File(extension) => {
                let Some(file_type) = file_type_named(extension) else {
                    return;
                };
                file_type.file_name()
            }
            NewItem::FromTemplate(template) => template.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            NewItem::Shortcut => {
                self.ask_shortcut();
                return;
            }
        };
        let path = free_path(&desktop_folder(), OsStr::new(&name));
        self.ask_new_name(new, &path);
    }

    /// Creates an item with the name the user typed. Returns the problem if there is one.
    pub fn create_named_item(&mut self, new: &NewItem, name: &str) -> Result<(), String> {
        files::check_name(name)?;
        write_item(new, &desktop_folder().join(name)).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => "Something else already has this name.".to_owned(),
            _ => format!("The item could not be created. {error}"),
        })?;
        self.reload_desktop();
        Ok(())
    }

    /// Creates a link to a file, a folder or a web address. Returns the problem if there is one.
    pub fn create_shortcut(&mut self, target: &str) -> Result<(), String> {
        files::create_shortcut(target, &desktop_folder())?;
        self.reload_desktop();
        Ok(())
    }

    pub fn paste_files(&mut self) {
        self.read_clipboard(&[COPIED_FILES_TYPE, FILE_LIST_TYPE], |state, text| {
            let Some(copied) = CopiedFiles::from_text(&text) else {
                debug!("The clipboard has no files");
                return;
            };
            if copied.is_cut {
                // Files that were moved are no longer where the clipboard says.
                state.forget_clipboard();
            }
            state.run_file_work(move || files::paste(&copied, &desktop_folder()));
        });
    }

    pub fn empty_trash(&mut self) {
        self.run_file_work(files::empty_trash);
    }

    /// Renames a file to what the user typed. Returns the problem if there is one.
    pub fn rename_file(&mut self, path: &Path, name: &str) -> Result<(), String> {
        files::check_name(name)?;
        files::rename(path, name).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => "Something else already has this name.".to_owned(),
            _ => format!("The name could not be changed. {error}"),
        })?;
        self.reload_desktop();
        Ok(())
    }

    fn show_properties(&mut self, path: &Path) {
        let Ok(details) = fs::symlink_metadata(path) else {
            self.show_message("error", "Properties", "This file no longer exists.");
            return;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let kind = match path.extension() {
            _ if details.is_dir() => "Folder".to_owned(),
            Some(ending) => format!("{} file", ending.to_string_lossy().to_uppercase()),
            None => "File".to_owned(),
        };
        let size = if details.is_dir() {
            let count = fs::read_dir(path).map_or(0, Iterator::count);
            format!("{count} items")
        } else {
            size_label(details.len())
        };
        let changed = details.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        let changed = changed.map_or_else(
            || "Unknown".to_owned(),
            |time| clock::moment_label(time.as_secs() as i64, self.config.clock_24_hours),
        );
        let folder = path.parent().unwrap_or(path).to_string_lossy().into_owned();
        let lines = [
            ("Name", name.as_str()),
            ("Type", &kind),
            ("Size", &size),
            ("Modified", &changed),
            ("Location", &folder),
        ];
        self.show_details(&format!("{name} Properties"), picture_for(path), &lines);
    }

    /// Opens a file with a program the user chose.
    pub fn open_with(&mut self, app: &str, path: &Path) {
        let Some(mut app) = self.shell.apps.get(app).cloned() else {
            return;
        };
        app.command.push(path.to_string_lossy().into_owned());
        self.start_app(&app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_items_never_replace_existing_files() {
        let folder = std::env::temp_dir().join(format!("ntrwm-items-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let template = folder.join("letter.txt");
        fs::write(&template, "Dear").unwrap();
        let taken = folder.join("taken");
        fs::write(&taken, "mine").unwrap();
        let items = [
            NewItem::Folder,
            NewItem::TextDocument,
            NewItem::File("md"),
            NewItem::FromTemplate(template),
        ];
        for (index, new) in items.iter().enumerate() {
            write_item(new, &folder.join(format!("item {index}"))).unwrap();
            assert_eq!(write_item(new, &taken).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(fs::read_to_string(&taken).unwrap(), "mine");
        assert_eq!(fs::read_to_string(folder.join("item 3")).unwrap(), "Dear");
        fs::remove_dir_all(folder).unwrap();
    }
}
