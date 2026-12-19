//! Built-in pictures and the icons of installed applications.

use std::{
    cell::RefCell,
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use resvg::{
    tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform},
    usvg::{Options, Resolvers, Tree},
};
use tracing::debug;

/// A square picture with premultiplied alpha, red, green and blue pixels.
pub struct Bitmap {
    pub pixels: Vec<u32>,
    pub size_px: i32,
}

macro_rules! built_in_icons {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_bytes!(concat!("../../resources/icons/", $name, ".svg")))),+]
    };
}

/// Pictures drawn for this project, by name.
const BUILT_IN: &[(&str, &[u8])] = built_in_icons![
    "start",
    "computer",
    "folder",
    "documents",
    "program",
    "programs",
    "settings",
    "find",
    "help",
    "run",
    "shutdown",
    "trash",
    "terminal",
    "display",
    "volume",
    "volume-muted",
    "battery",
    "network",
    "network-off",
    "information",
    "warning",
    "error",
    "question",
    "globe",
    "file",
    "lock",
    "leave",
    "home",
    "desktop",
    "arrow",
];

const THEME_FOLDERS: &[&str] = &["hicolor", "Adwaita", "breeze", "Papirus", "AdwaitaLegacy"];
const THEME_SIZES: &[&str] = &[
    "scalable", "48x48", "64x64", "128x128", "256x256", "32x32", "512x512", "24x24", "22x22", "16x16", "symbolic",
];
const THEME_GROUPS: &[&str] = &[
    "apps",
    "legacy",
    "devices",
    "places",
    "status",
    "actions",
    "categories",
    "mimetypes",
];

/// Name of an icon and its size in pixels.
type IconKey = (String, i32);

#[derive(Default)]
pub struct Icons {
    cache: RefCell<HashMap<IconKey, Option<Rc<Bitmap>>>>,
}

impl Icons {
    /// Returns a built-in picture.
    pub fn built_in(&self, name: &str, size_px: i32) -> Rc<Bitmap> {
        self.cached(&format!("builtin:{name}"), size_px, || {
            let (_, svg) = BUILT_IN.iter().find(|(icon, _)| *icon == name)?;
            render_svg(svg, size_px)
        })
        .unwrap_or_else(|| {
            Rc::new(Bitmap {
                pixels: Vec::new(),
                size_px,
            })
        })
    }

    /// Returns the icon an application asks for, or the generic program picture.
    pub fn application(&self, name: &str, size_px: i32) -> Rc<Bitmap> {
        self.named(name, size_px).unwrap_or_else(|| self.built_in("program", size_px))
    }

    /// Returns an icon by theme name or file path.
    pub fn named(&self, name: &str, size_px: i32) -> Option<Rc<Bitmap>> {
        if name.is_empty() {
            return None;
        }
        self.cached(name, size_px, || load_file(&find_icon(name)?, size_px))
    }

    fn cached(&self, name: &str, size_px: i32, load: impl FnOnce() -> Option<Bitmap>) -> Option<Rc<Bitmap>> {
        let key = (name.to_owned(), size_px);
        if let Some(known) = self.cache.borrow().get(&key) {
            return known.clone();
        }
        let bitmap = load().map(Rc::new);
        self.cache.borrow_mut().insert(key, bitmap.clone());
        bitmap
    }
}

/// Returns the folders that hold shared application data, most important first.
pub fn data_folders() -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let personal = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let shared = env::var("XDG_DATA_DIRS").ok().filter(|value| !value.is_empty());
    let mut folders = vec![personal, home.join(".local/share/flatpak/exports/share")];
    folders.extend(
        shared
            .as_deref()
            .unwrap_or("/usr/local/share:/usr/share")
            .split(':')
            .map(PathBuf::from),
    );
    folders.push("/var/lib/flatpak/exports/share".into());
    folders.push("/var/lib/snapd/desktop".into());
    let mut unique = Vec::new();
    folders.retain(|folder| {
        let is_new = !unique.contains(folder);
        unique.push(folder.clone());
        is_new
    });
    folders
}

fn find_icon(name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Some(PathBuf::from(name));
    }
    let name = name.trim_end_matches(".png").trim_end_matches(".svg").trim_end_matches(".xpm");
    if name.contains('/') {
        return None;
    }
    for data in data_folders() {
        for theme in THEME_FOLDERS {
            let theme = data.join("icons").join(theme);
            if !theme.is_dir() {
                continue;
            }
            for size in THEME_SIZES {
                for group in THEME_GROUPS {
                    if let Some(found) = existing_image(&theme.join(size).join(group).join(name)) {
                        return Some(found);
                    }
                }
            }
        }
        if let Some(found) = existing_image(&data.join("pixmaps").join(name)) {
            return Some(found);
        }
    }
    None
}

fn existing_image(path_without_extension: &Path) -> Option<PathBuf> {
    ["svg", "png"]
        .into_iter()
        .map(|extension| PathBuf::from(format!("{}.{extension}", path_without_extension.display())))
        .find(|path| path.is_file())
}

fn load_file(path: &Path, size_px: i32) -> Option<Bitmap> {
    let bytes = fs::read(path)
        .inspect_err(|error| debug!(?path, %error, "Could not read an icon"))
        .ok()?;
    if path.extension().is_some_and(|extension| extension == "png") {
        return Some(fit_pixmap(&Pixmap::decode_png(&bytes).ok()?, size_px)?.into());
    }
    render_svg(&bytes, size_px)
}

fn render_svg(svg: &[u8], size_px: i32) -> Option<Bitmap> {
    let tree = Tree::from_data(svg, &Options::default(), &Resolvers::default())
        .inspect_err(|error| debug!(%error, "Could not read an SVG icon"))
        .ok()?;
    let mut pixmap = Pixmap::new(size_px as u32, size_px as u32)?;
    let scale = size_px as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(pixmap.into())
}

pub fn is_in_theme(name: &str) -> bool {
    find_icon(name).is_some()
}

/// Scales a picture to fit a square and centers it.
pub fn fit_pixmap(source: &Pixmap, size_px: i32) -> Option<Pixmap> {
    let mut target = Pixmap::new(size_px as u32, size_px as u32)?;
    let scale = size_px as f32 / source.width().max(source.height()) as f32;
    let margin = |length: u32| (size_px as f32 - length as f32 * scale) / 2.0;
    let transform = Transform::from_scale(scale, scale).post_translate(margin(source.width()), margin(source.height()));
    let paint = PixmapPaint {
        quality: FilterQuality::Bicubic,
        ..PixmapPaint::default()
    };
    target.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
    Some(target)
}

impl From<Pixmap> for Bitmap {
    fn from(pixmap: Pixmap) -> Self {
        let pixels = pixmap
            .pixels()
            .iter()
            .map(|pixel| u32::from_be_bytes([pixel.alpha(), pixel.red(), pixel.green(), pixel.blue()]))
            .collect();
        Bitmap {
            pixels,
            size_px: pixmap.width() as i32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_icon_draws_something() {
        let icons = Icons::default();
        for (name, _) in BUILT_IN {
            let bitmap = icons.built_in(name, 32);
            assert!(bitmap.pixels.iter().any(|pixel| pixel >> 24 > 0), "{name} is empty");
        }
    }

    #[test]
    fn unknown_applications_get_the_generic_picture() {
        let icons = Icons::default();
        assert_eq!(
            icons.application("no-such-application", 16).pixels,
            icons.built_in("program", 16).pixels
        );
    }

    #[test]
    fn icon_names_cannot_leave_the_icon_folders() {
        assert_eq!(find_icon("../../../etc/passwd"), None);
    }
}
