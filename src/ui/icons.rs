//! Built-in pictures and the icons of installed applications.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::OnceLock,
};

use image::{
    RgbaImage,
    imageops::{self, FilterType},
};
use resvg::{
    tiny_skia::{IntSize, Pixmap, PixmapPaint, Transform},
    usvg::{Options, Resolvers, Tree},
};
use tracing::debug;

use super::theme::{Color, ThemeKind};

/// A square picture with premultiplied alpha, red, green and blue pixels.
pub struct Bitmap {
    pub pixels: Vec<u32>,
    pub size_px: i32,
}

impl Bitmap {
    /// Returns the same shape in one color.
    fn in_color(&self, color: Color) -> Self {
        let part = |value: u8, alpha: u32| u32::from(value) * alpha / 255;
        let paint = |pixel: &u32| {
            let alpha = pixel >> 24;
            alpha << 24 | part(color.red(), alpha) << 16 | part(color.green(), alpha) << 8 | part(color.blue(), alpha)
        };
        Self {
            pixels: self.pixels.iter().map(paint).collect(),
            size_px: self.size_px,
        }
    }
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
    "microphone",
    "microphone-muted",
    "brightness",
    "bluetooth",
    "bell",
    "clipboard",
    "awake",
    "power",
    "user",
    "glyph-documents",
    "glyph-pictures",
    "glyph-settings",
    "wifi",
    "wifi-good",
    "wifi-weak",
    "volume-medium",
    "volume-low",
    "battery-charging",
    "bell-off",
    "search",
    "task-view",
    "gear",
    "power-mode",
    "back",
    "chevron",
    "chevron-down",
    "check",
    "pencil",
    "cut",
    "copy",
    "paste",
    "delete",
    "refresh",
    "properties",
    "new-folder",
    "new-file",
    "forward",
    "monitor",
    "night-light",
    "start-bright",
    "start-orb",
    "menu-grid",
];

/// Names of built-in pictures, the theme icons that replace them, and the picture used without a theme.
const THEMED: &[(&str, &str, &str)] = &[
    ("computer", "computer", "computer"),
    ("folder", "folder", "folder"),
    ("documents", "folder-documents", "documents"),
    ("pictures", "folder-pictures", "folder"),
    ("music", "folder-music", "folder"),
    ("downloads", "folder-download", "folder"),
    ("home", "user-home", "home"),
    ("desktop", "user-desktop", "desktop"),
    ("trash", "user-trash", "trash"),
    ("trash-full", "user-trash-full", "trash"),
    ("program", "application-x-executable", "program"),
    ("settings", "preferences-system", "settings"),
    ("find", "system-search", "find"),
    ("run", "system-run", "run"),
    ("terminal", "utilities-terminal", "terminal"),
    ("display", "preferences-desktop-display", "display"),
    ("warning", "dialog-warning", "warning"),
    ("error", "dialog-error", "error"),
    ("question", "dialog-question", "question"),
    ("file", "text-x-generic", "file"),
    ("image", "image-x-generic", "file"),
    ("audio", "audio-x-generic", "file"),
    ("video", "video-x-generic", "file"),
    ("archive", "package-x-generic", "file"),
    ("pdf", "application-pdf", "file"),
    ("vector", "image-svg+xml", "file"),
    ("word", "application-msword", "file"),
    ("excel", "application-vnd.ms-excel", "file"),
    ("powerpoint", "application-vnd.ms-powerpoint", "file"),
    ("writer", "application-vnd.oasis.opendocument.text", "file"),
    ("calc", "application-vnd.oasis.opendocument.spreadsheet", "file"),
    ("impress", "application-vnd.oasis.opendocument.presentation", "file"),
    ("draw", "application-vnd.oasis.opendocument.graphics", "file"),
    ("rich-text", "application-rtf", "file"),
    ("table", "text-csv", "file"),
    ("latex", "text-x-tex", "file"),
    ("markdown", "text-markdown", "file"),
    ("html", "text-html", "file"),
    ("css", "text-css", "file"),
    ("javascript", "application-javascript", "file"),
    ("typescript", "text-x-typescript", "file"),
    ("json", "application-json", "file"),
    ("xml", "application-xml", "file"),
    ("settings-file", "application-toml", "file"),
    ("script", "application-x-shellscript", "file"),
    ("python", "text-x-python", "file"),
    ("perl", "application-x-perl", "file"),
    ("ruby", "application-x-ruby", "file"),
    ("lua", "text-x-lua", "file"),
    ("php", "application-x-php", "file"),
    ("sql", "application-sql", "file"),
    ("c", "text-x-csrc", "file"),
    ("cpp", "text-x-c++src", "file"),
    ("csharp", "text-x-csharp", "file"),
    ("java", "text-x-java", "file"),
    ("kotlin", "text-x-kotlin", "file"),
    ("rust", "text-rust", "file"),
    ("go", "text-x-go", "file"),
    ("calendar", "text-calendar", "file"),
    ("contact", "text-vcard", "file"),
    ("playlist", "audio-x-mpegurl", "file"),
    ("link", "emblem-symbolic-link", "file"),
];

/// Pictures of this project that have one color.
const SYMBOLS: &[&str] = &[
    "awake",
    "menu-grid",
    "bell",
    "bell-off",
    "bluetooth",
    "brightness",
    "clipboard",
    "microphone",
    "microphone-muted",
    "power",
    "user",
    "glyph-documents",
    "glyph-pictures",
    "glyph-settings",
    "volume",
    "volume-medium",
    "volume-low",
    "volume-muted",
    "battery",
    "battery-charging",
    "network",
    "network-off",
    "wifi",
    "wifi-good",
    "wifi-weak",
    "lock",
    "forward",
    "monitor",
    "night-light",
    "search",
    "task-view",
    "gear",
    "power-mode",
    "back",
    "chevron",
    "chevron-down",
    "check",
    "pencil",
    "cut",
    "copy",
    "paste",
    "delete",
    "refresh",
    "properties",
    "new-folder",
    "new-file",
];

const DARK_THEME_FOLDERS: &[&str] = &[
    "We10X-dark",
    "We10X",
    "hicolor",
    "Adwaita",
    "breeze-dark",
    "breeze",
    "Papirus",
    "AdwaitaLegacy",
];
const LIGHT_THEME_FOLDERS: &[&str] = &["We10X", "hicolor", "Adwaita", "breeze", "Papirus", "AdwaitaLegacy"];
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
    "mimes",
    "preferences",
];

/// Name of an icon and its size in pixels.
type IconKey = (String, i32);

#[derive(Default)]
pub struct Icons {
    theme: Cell<ThemeKind>,
    cache: RefCell<HashMap<IconKey, Option<Rc<Bitmap>>>>,
}

impl Icons {
    /// Chooses icons that stand out on a light or dark background.
    pub fn set_theme(&self, theme: ThemeKind) {
        self.theme.set(theme);
        self.forget();
    }

    /// Looks for every icon again, such as after a program was installed.
    pub fn forget(&self) {
        self.cache.borrow_mut().clear();
    }

    /// Returns a picture of the desktop itself. Symbols are our own and get the color of the text, and the icon theme supplies the rest.
    pub fn built_in(&self, name: &str, size_px: i32, text_color: Color) -> Rc<Bitmap> {
        if !SYMBOLS.contains(&name) {
            return self.picture(name, size_px);
        }
        let symbol = self.drawn(name, size_px);
        let key = format!("symbol:{name}:{:06x}", text_color.0);
        self.cached(&key, size_px, || Some(symbol.in_color(text_color))).unwrap_or(symbol)
    }

    fn picture(&self, name: &str, size_px: i32) -> Rc<Bitmap> {
        let themed = THEMED.iter().find(|(icon, ..)| *icon == name);
        if let Some(found) = themed.and_then(|(_, theme_name, _)| self.named(theme_name, size_px)) {
            return found;
        }
        self.drawn(themed.map_or(name, |(.., fallback)| fallback), size_px)
    }

    /// Returns a picture drawn for this project.
    pub fn drawn(&self, name: &str, size_px: i32) -> Rc<Bitmap> {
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
        self.named(name, size_px).unwrap_or_else(|| self.picture("program", size_px))
    }

    /// Returns an icon by theme name or file path.
    pub fn named(&self, name: &str, size_px: i32) -> Option<Rc<Bitmap>> {
        if name.is_empty() {
            return None;
        }
        self.cached(name, size_px, || load_file(&find_icon(name, self.theme.get(), size_px)?, size_px))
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

/// A folder with icons of one theme and one size.
struct IconFolder {
    path: PathBuf,
    theme: &'static str,
    size_px: Option<i32>,
}

/// Returns every folder that holds icons of a theme, best match first. The list is made once.
fn icon_folders(theme: ThemeKind) -> &'static [IconFolder] {
    static LIGHT: OnceLock<Vec<IconFolder>> = OnceLock::new();
    static DARK: OnceLock<Vec<IconFolder>> = OnceLock::new();
    let (folders, names) = match theme {
        ThemeKind::Light => (&LIGHT, LIGHT_THEME_FOLDERS),
        ThemeKind::Dark => (&DARK, DARK_THEME_FOLDERS),
    };
    folders.get_or_init(|| {
        let mut found = Vec::new();
        let shared = data_folders();
        for theme in names {
            for data in &shared {
                let root = data.join("icons").join(theme);
                if !root.is_dir() {
                    continue;
                }
                for size in THEME_SIZES {
                    let by_size = THEME_GROUPS.iter().map(|group| root.join(size).join(group));
                    let by_group = THEME_GROUPS.iter().map(|group| root.join(group).join(short_size(size)));
                    let existing = by_size.chain(by_group).filter(|folder| folder.is_dir());
                    found.extend(existing.map(|path| IconFolder {
                        path,
                        theme,
                        size_px: short_size(size).parse().ok(),
                    }));
                }
            }
        }
        let pixmaps = shared.iter().map(|data| data.join("pixmaps")).filter(|folder| folder.is_dir());
        found.extend(pixmaps.map(|path| IconFolder {
            path,
            theme: "",
            size_px: None,
        }));
        found
    })
}

/// Turns a size such as 48x48 into the short form some themes use.
fn short_size(size: &str) -> &str {
    size.split_once('x')
        .filter(|(width, height)| width == height)
        .map_or(size, |(width, _)| width)
}

/// Finds the icon file that looks best at a size.
fn find_icon(name: &str, theme: ThemeKind, size_px: i32) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Some(PathBuf::from(name));
    }
    let name = name.trim_end_matches(".png").trim_end_matches(".svg").trim_end_matches(".xpm");
    if name.contains('/') || name.is_empty() {
        return None;
    }
    let folders = icon_folders(theme);
    let (first, path) = folders
        .iter()
        .find_map(|folder| Some((folder, existing_image(&folder.path.join(name))?)))?;
    if is_drawing(&path) {
        return Some(path);
    }
    // A picture made of pixels is sharpest when it is at least as large as needed and not much larger.
    let same_theme = folders.iter().filter(|folder| folder.theme == first.theme);
    let pictures = same_theme.filter_map(|folder| Some((folder.size_px?, existing_image(&folder.path.join(name))?)));
    let closest = pictures.min_by_key(|(size, _)| (*size < size_px, size.abs_diff(size_px)));
    Some(closest.map_or(path, |(_, closest)| closest))
}

fn is_drawing(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "svg")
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

/// Draws an SVG picture so that it covers an area.
pub fn render_background(svg: &[u8], (width, height): (u32, u32)) -> Option<Pixmap> {
    let tree = Tree::from_data(svg, &Options::default(), &Resolvers::default()).ok()?;
    let mut pixmap = Pixmap::new(width, height)?;
    let size = tree.size();
    let scale = (width as f32 / size.width()).max(height as f32 / size.height());
    let margin = |length: u32, drawn: f32| (length as f32 - drawn * scale) / 2.0;
    let transform = Transform::from_scale(scale, scale).post_translate(margin(width, size.width()), margin(height, size.height()));
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(pixmap)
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
    find_icon(name, ThemeKind::Dark, 32).is_some()
}

/// Scales a picture to fit a square and centers it. Every source pixel counts, so fine details stay smooth.
pub fn fit_pixmap(source: &Pixmap, size_px: i32) -> Option<Pixmap> {
    let side = u32::try_from(size_px).ok()?;
    let longest = source.width().max(source.height());
    if source.width() == side && source.height() == side {
        return Some(source.clone());
    }
    let fitted = |length: u32| ((f64::from(length) * f64::from(side) / f64::from(longest)).round() as u32).max(1);
    let (width, height) = (fitted(source.width()), fitted(source.height()));
    let picture = RgbaImage::from_raw(source.width(), source.height(), source.data().to_vec())?;
    let mut scaled = imageops::resize(&picture, width, height, FilterType::CatmullRom);
    for pixel in scaled.pixels_mut() {
        // Premultiplied colors can never be brighter than their opacity.
        let alpha = pixel[3];
        pixel.0 = pixel.0.map(|channel| channel.min(alpha));
    }
    let scaled = Pixmap::from_vec(scaled.into_raw(), IntSize::from_wh(width, height)?)?;
    let mut target = Pixmap::new(side, side)?;
    let (left, top) = ((side - width) / 2, (side - height) / 2);
    let paint = PixmapPaint::default();
    target.draw_pixmap(left as i32, top as i32, scaled.as_ref(), &paint, Transform::identity(), None);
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
            let bitmap = icons.drawn(name, 32);
            assert!(bitmap.pixels.iter().any(|pixel| pixel >> 24 > 0), "{name} is empty");
        }
    }

    #[test]
    fn unknown_applications_get_the_generic_picture() {
        let icons = Icons::default();
        assert_eq!(
            icons.application("no-such-application", 16).pixels,
            icons.picture("program", 16).pixels
        );
    }

    #[test]
    fn icon_names_cannot_leave_the_icon_folders() {
        assert_eq!(find_icon("../../../etc/passwd", ThemeKind::Dark, 16), None);
    }

    #[test]
    fn fine_details_survive_shrinking() {
        const SIDE: u32 = 256;
        let mut stripes = Pixmap::new(SIDE, SIDE).unwrap();
        for (index, pixel) in stripes.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let brightness = if index % 2 == 0 { 255 } else { 0 };
            *pixel = [brightness, brightness, brightness, 255];
        }
        let small = fit_pixmap(&stripes, 20).unwrap();
        assert!(
            small
                .pixels()
                .iter()
                .all(|pixel| pixel.red().abs_diff(127) < 12 && pixel.alpha() == 255)
        );
    }

    #[test]
    fn wide_pictures_are_centered() {
        let mut wide = Pixmap::new(40, 20).unwrap();
        wide.fill(resvg::tiny_skia::Color::WHITE);
        let square = fit_pixmap(&wide, 20).unwrap();
        assert_eq!(square.pixel(10, 4).unwrap().alpha(), 0);
        assert_eq!(square.pixel(10, 10).unwrap().alpha(), 255);
    }
}
