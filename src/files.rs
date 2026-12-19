//! Creating, copying, renaming and deleting files on the desktop.

use std::{
    ffi::OsStr,
    fs, io,
    os::{
        fd::OwnedFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, percent_encode};
use rustix::fs::{CWD, RenameFlags, inotify, renameat_with};

/// Characters that stay readable in file addresses.
const ADDRESS_CHARACTERS: &AsciiSet = &NON_ALPHANUMERIC.remove(b'/').remove(b'-').remove(b'_').remove(b'.').remove(b'~');
const FILE_SCHEME: &str = "file://";
pub const FILE_LIST_TYPE: &str = "text/uri-list";
/// Tells file managers whether the files were copied or cut.
pub const COPIED_FILES_TYPE: &str = "x-special/gnome-copied-files";

/// Files that were cut or copied.
#[derive(Clone, Debug, PartialEq)]
pub struct CopiedFiles {
    pub paths: Vec<PathBuf>,
    pub is_cut: bool,
}

impl CopiedFiles {
    /// Returns the clipboard text for a kind of data.
    pub fn to_text(&self, kind: &str) -> String {
        let addresses: Vec<String> = self.paths.iter().map(|path| file_address(path)).collect();
        match kind {
            COPIED_FILES_TYPE => format!("{}\n{}", if self.is_cut { "cut" } else { "copy" }, addresses.join("\n")),
            FILE_LIST_TYPE => addresses.iter().map(|address| format!("{address}\r\n")).collect(),
            _ => self.paths.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>().join("\n"),
        }
    }

    /// Reads the list of files another program put in the clipboard.
    pub fn from_text(text: &str) -> Option<Self> {
        let paths: Vec<PathBuf> = text.lines().filter_map(|line| path_from_address(line.trim())).collect();
        (!paths.is_empty()).then(|| Self {
            paths,
            is_cut: text.lines().next() == Some("cut"),
        })
    }
}

fn file_address(path: &Path) -> String {
    format!("{FILE_SCHEME}{}", percent_encode(path.as_os_str().as_bytes(), ADDRESS_CHARACTERS))
}

fn path_from_address(address: &str) -> Option<PathBuf> {
    let rest = address.strip_prefix(FILE_SCHEME)?;
    let path = &rest[rest.find('/')?..];
    let bytes = percent_decode_str(path).collect::<Vec<u8>>();
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// Returns a path in a folder that is not taken, adding a number to the name if needed.
pub fn free_path(folder: &Path, name: &OsStr) -> PathBuf {
    let wanted = folder.join(name);
    if fs::symlink_metadata(&wanted).is_err() {
        return wanted;
    }
    let is_folder = wanted.is_dir();
    let stem = if is_folder {
        name
    } else {
        Path::new(name).file_stem().unwrap_or(name)
    };
    let ending = Path::new(name).extension().filter(|_| !is_folder);
    let numbered = |number: u32| {
        let mut numbered = stem.to_os_string();
        numbered.push(format!(" ({number})"));
        if let Some(ending) = ending {
            numbered.push(".");
            numbered.push(ending);
        }
        folder.join(numbered)
    };
    (2..)
        .map(numbered)
        .find(|path| fs::symlink_metadata(path).is_err())
        .unwrap_or(wanted)
}

/// Checks a name the user typed for a file.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    const MAX_NAME_BYTES: usize = 255;
    match name {
        "" => Err("Type a name."),
        "." | ".." => Err("This name is reserved. Choose another one."),
        _ if name.contains('/') => Err("A name cannot contain a slash."),
        _ if name.len() > MAX_NAME_BYTES => Err("This name is too long."),
        _ => Ok(()),
    }
}

/// Renames a file and refuses to replace another one.
pub fn rename(path: &Path, name: &str) -> io::Result<PathBuf> {
    let target = path.with_file_name(name);
    if target != path {
        renameat_with(CWD, path, CWD, &target, RenameFlags::NOREPLACE)?;
    }
    Ok(target)
}

pub fn create_file(path: &Path) -> io::Result<()> {
    fs::File::create_new(path).map(|_| ())
}

/// Copies or moves files into a folder. Returns the first problem.
pub fn paste(files: &CopiedFiles, folder: &Path) -> Result<(), String> {
    for source in &files.paths {
        let Some(name) = source.file_name() else {
            continue;
        };
        if folder.starts_with(source) {
            return Err(format!("\"{}\" cannot be pasted into itself.", name.to_string_lossy()));
        }
        if files.is_cut && source.parent() == Some(folder) {
            continue;
        }
        let target = free_path(folder, name);
        if files.is_cut {
            run("mv", &["-nT", "--"], &[source, &target])?;
        } else {
            run("cp", &["-anT", "--"], &[source, &target])?;
        }
    }
    Ok(())
}

pub fn move_to_trash(path: &Path) -> Result<(), String> {
    run("gio", &["trash", "--"], &[path])
}

pub fn empty_trash() -> Result<(), String> {
    run("gio", &["trash", "--empty"], &[])
}

fn run(program: &str, options: &[&str], paths: &[&Path]) -> Result<(), String> {
    let output = Command::new(program)
        .args(options)
        .args(paths)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{program} could not be started. {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
}

/// Returns the picture that fits a file.
pub fn picture_for(path: &Path) -> &'static str {
    if path.is_dir() {
        return "folder";
    }
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match ending.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tif" | "tiff" | "avif" | "heic" => "image",
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => "audio",
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" => "video",
        "zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "deb" | "rpm" => "archive",
        "pdf" => "pdf",
        _ => "file",
    }
}

/// Returns the start of the file types that programs for this kind of file list.
pub fn file_type_for(picture: &str) -> &'static str {
    match picture {
        "folder" => "inode/directory",
        "image" => "image/",
        "audio" => "audio/",
        "video" => "video/",
        "archive" => "application/zip",
        "pdf" => "application/pdf",
        _ => "text/plain",
    }
}

/// Returns a size such as 1.5 MB.
pub fn size_label(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    const STEP: f64 = 1024.0;
    let mut amount = bytes as f64;
    let mut unit = 0;
    while amount >= STEP && unit < UNITS.len() - 1 {
        amount /= STEP;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} bytes")
    } else {
        format!("{amount:.1} {}", UNITS[unit])
    }
}

/// Watches folders for files that appear, change their name or go away.
pub fn watch_folders(folders: &[PathBuf]) -> io::Result<OwnedFd> {
    use inotify::{CreateFlags, WatchFlags};
    let watch = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    let changes = WatchFlags::CREATE | WatchFlags::DELETE | WatchFlags::MOVED_FROM | WatchFlags::MOVED_TO | WatchFlags::CLOSE_WRITE;
    for folder in folders.iter().filter(|folder| folder.is_dir()) {
        inotify::add_watch(&watch, folder, changes)?;
    }
    Ok(watch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("ntrwm-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn copied_files_survive_the_clipboard() {
        let files = CopiedFiles {
            paths: vec!["/home/me/My File #1.txt".into(), "/tmp/é".into()],
            is_cut: true,
        };
        let text = files.to_text(COPIED_FILES_TYPE);
        assert!(text.contains("My%20File%20%231.txt"));
        assert_eq!(CopiedFiles::from_text(&text), Some(files));
        assert_eq!(CopiedFiles::from_text("hello"), None);
    }

    #[test]
    fn pasting_never_replaces_a_file() {
        let folder = test_folder("paste");
        let file = folder.join("note.txt");
        fs::write(&file, "one").unwrap();
        let copied = CopiedFiles {
            paths: vec![file.clone()],
            is_cut: false,
        };
        paste(&copied, &folder).unwrap();
        paste(&copied, &folder).unwrap();
        assert_eq!(fs::read_to_string(folder.join("note (2).txt")).unwrap(), "one");
        assert!(folder.join("note (3).txt").exists());
        assert!(rename(&file, "note (2).txt").is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn folders_cannot_be_pasted_into_themselves() {
        let folder = test_folder("inside");
        let copied = CopiedFiles {
            paths: vec![folder.clone()],
            is_cut: true,
        };
        assert!(paste(&copied, &folder).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn names_with_slashes_are_refused() {
        assert!(check_name("../evil").is_err());
        assert!(check_name("Report 2026.txt").is_ok());
    }

    #[test]
    fn sizes_are_easy_to_read() {
        assert_eq!(size_label(12), "12 bytes");
        assert_eq!(size_label(1_572_864), "1.5 MB");
    }
}
