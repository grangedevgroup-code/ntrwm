//! Text measuring and glyph drawing, with system fonts for characters the built-in font lacks.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs,
    process::Command,
    rc::Rc,
};

use fontdue::{Font, FontSettings, Metrics};
use tracing::warn;

const SELAWIK_REGULAR: &[u8] = include_bytes!("../../resources/fonts/Selawik-Regular.ttf");
const SELAWIK_SEMIBOLD: &[u8] = include_bytes!("../../resources/fonts/Selawik-Semibold.ttf");
const SELAWIK_LIGHT: &[u8] = include_bytes!("../../resources/fonts/Selawik-Light.ttf");
const REGULAR_FONT: &[u8] = include_bytes!("../../resources/fonts/LiberationSans-Regular.ttf");
const BOLD_FONT: &[u8] = include_bytes!("../../resources/fonts/LiberationSans-Bold.ttf");
const ELLIPSIS: char = '\u{2026}';
/// The cache is emptied at this size so unusual text cannot grow it forever.
const MAX_CACHED_GLYPHS: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Weight {
    #[default]
    Regular,
    Bold,
    /// Thin letters for large headings.
    Light,
}

/// One rasterized character. Coverage holds one opacity byte per pixel.
pub struct Glyph {
    pub metrics: Metrics,
    pub coverage: Vec<u8>,
}

#[derive(PartialEq, Eq, Hash)]
struct GlyphKey {
    character: char,
    weight: Weight,
    size_bits: u32,
}

/// The weights of one typeface.
struct Family {
    regular: Font,
    bold: Font,
    light: Font,
}

impl Family {
    fn load(regular: &[u8], bold: &[u8], light: &[u8]) -> Self {
        let parse = |bytes: &[u8]| Font::from_bytes(bytes, FontSettings::default()).expect("the built-in font is valid");
        Self {
            regular: parse(regular),
            bold: parse(bold),
            light: parse(light),
        }
    }

    fn font(&self, weight: Weight) -> &Font {
        match weight {
            Weight::Regular => &self.regular,
            Weight::Bold => &self.bold,
            Weight::Light => &self.light,
        }
    }
}

/// The fonts and the glyphs already drawn with them.
pub struct Fonts {
    classic: Family,
    modern: Family,
    is_modern: Cell<bool>,
    fallbacks: RefCell<Vec<Rc<Font>>>,
    fallback_for: RefCell<HashMap<char, Option<Rc<Font>>>>,
    glyphs: RefCell<HashMap<GlyphKey, Rc<Glyph>>>,
}

impl Fonts {
    pub fn load() -> Self {
        Self {
            classic: Family::load(REGULAR_FONT, BOLD_FONT, REGULAR_FONT),
            modern: Family::load(SELAWIK_REGULAR, SELAWIK_SEMIBOLD, SELAWIK_LIGHT),
            is_modern: Cell::new(false),
            fallbacks: RefCell::default(),
            fallback_for: RefCell::default(),
            glyphs: RefCell::default(),
        }
    }

    /// Chooses the typeface of the classic look or the one of the newer looks.
    pub fn set_modern(&self, is_modern: bool) {
        self.is_modern.set(is_modern);
        self.glyphs.borrow_mut().clear();
    }

    fn family(&self) -> &Family {
        if self.is_modern.get() { &self.modern } else { &self.classic }
    }

    pub fn glyph(&self, character: char, weight: Weight, size_px: f32) -> Rc<Glyph> {
        let key = GlyphKey {
            character,
            weight,
            size_bits: size_px.to_bits(),
        };
        if let Some(glyph) = self.glyphs.borrow().get(&key) {
            return glyph.clone();
        }
        let main_font = self.family().font(weight);
        let classic_font = self.classic.font(weight);
        let fallback = if main_font.has_glyph(character) || classic_font.has_glyph(character) {
            None
        } else {
            self.fallback(character)
        };
        let main_font = if main_font.has_glyph(character) { main_font } else { classic_font };
        let (metrics, coverage) = fallback.as_deref().unwrap_or(main_font).rasterize(character, size_px);
        let glyph = Rc::new(Glyph { metrics, coverage });
        let mut glyphs = self.glyphs.borrow_mut();
        if glyphs.len() >= MAX_CACHED_GLYPHS {
            glyphs.clear();
        }
        glyphs.insert(key, glyph.clone());
        glyph
    }

    /// Returns the distance from the top of a line to its baseline.
    pub fn ascent(&self, size_px: f32) -> f32 {
        self.family()
            .regular
            .horizontal_line_metrics(size_px)
            .map_or(size_px, |line| line.ascent)
    }

    pub fn line_height(&self, size_px: f32) -> f32 {
        self.family()
            .regular
            .horizontal_line_metrics(size_px)
            .map_or(size_px, |line| line.ascent - line.descent)
    }

    pub fn width(&self, text: &str, weight: Weight, size_px: f32) -> f32 {
        text.chars().map(|character| self.advance(character, weight, size_px)).sum()
    }

    /// Returns how far the pen moves after a character, in whole pixels so letters stay evenly sharp.
    pub fn advance(&self, character: char, weight: Weight, size_px: f32) -> f32 {
        self.glyph(character, weight, size_px).metrics.advance_width.round()
    }

    /// Shortens text with an ellipsis until it fits.
    pub fn fit(&self, text: &str, weight: Weight, size_px: f32, max_width_px: f32) -> String {
        if self.width(text, weight, size_px) <= max_width_px {
            return text.to_owned();
        }
        let mut remaining = max_width_px - self.advance(ELLIPSIS, weight, size_px);
        let mut fitted = String::new();
        for character in text.chars() {
            remaining -= self.advance(character, weight, size_px);
            if remaining < 0.0 {
                break;
            }
            fitted.push(character);
        }
        fitted.truncate(fitted.trim_end().len());
        fitted.push(ELLIPSIS);
        fitted
    }

    /// Breaks text into lines at spaces, and inside words that are too long for one line.
    pub fn wrap(&self, text: &str, weight: Weight, size_px: f32, max_width_px: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.lines() {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                let separator = if line.is_empty() { "" } else { " " };
                if self.width(&format!("{line}{separator}{word}"), weight, size_px) <= max_width_px {
                    line.push_str(separator);
                    line.push_str(word);
                    continue;
                }
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                for character in word.chars() {
                    line.push(character);
                    if line.chars().count() > 1 && self.width(&line, weight, size_px) > max_width_px {
                        line.pop();
                        lines.push(std::mem::replace(&mut line, character.to_string()));
                    }
                }
            }
            lines.push(line);
        }
        lines
    }

    fn fallback(&self, character: char) -> Option<Rc<Font>> {
        if let Some(known) = self.fallback_for.borrow().get(&character) {
            return known.clone();
        }
        let loaded = self.fallbacks.borrow().iter().find(|font| font.has_glyph(character)).cloned();
        let font = loaded.or_else(|| {
            let font = Rc::new(system_font_with(character)?);
            self.fallbacks.borrow_mut().push(font.clone());
            Some(font)
        });
        self.fallback_for.borrow_mut().insert(character, font.clone());
        font
    }
}

/// Asks fontconfig which installed font can draw a character.
fn system_font_with(character: char) -> Option<Font> {
    let pattern = format!("sans:charset={:x}", u32::from(character));
    let output = Command::new("fc-match")
        .args(["--format", "%{file}\n%{index}", &pattern])
        .output()
        .ok()?;
    let answer = String::from_utf8(output.stdout).ok()?;
    let (path, index) = answer.split_once('\n')?;
    let settings = FontSettings {
        collection_index: index.trim().parse().unwrap_or(0),
        ..FontSettings::default()
    };
    let font = fs::read(path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| Font::from_bytes(bytes, settings).map_err(str::to_owned));
    match font {
        Ok(font) => font.has_glyph(character).then_some(font),
        Err(error) => {
            warn!(path, error, "Could not load a fallback font");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE_PX: f32 = 13.0;

    #[test]
    fn long_text_is_shortened_to_the_space_it_has() {
        let fonts = Fonts::load();
        let fitted = fonts.fit("A very long window title that cannot fit", Weight::Regular, SIZE_PX, 100.0);
        assert!(fitted.ends_with(ELLIPSIS));
        assert!(fonts.width(&fitted, Weight::Regular, SIZE_PX) <= 100.0);
    }

    #[test]
    fn short_text_is_left_alone() {
        assert_eq!(Fonts::load().fit("Start", Weight::Bold, SIZE_PX, 200.0), "Start");
    }

    #[test]
    fn wrapped_lines_fit_and_keep_every_word() {
        let fonts = Fonts::load();
        let text = "The battery is almost empty. Plug in the charger now.";
        let lines = fonts.wrap(text, Weight::Regular, SIZE_PX, 120.0);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| fonts.width(line, Weight::Regular, SIZE_PX) <= 120.0));
        assert_eq!(lines.join(" "), text);
    }

    #[test]
    fn a_word_longer_than_a_line_is_split() {
        let fonts = Fonts::load();
        let lines = fonts.wrap(
            "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz",
            Weight::Regular,
            SIZE_PX,
            60.0,
        );
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| fonts.width(line, Weight::Regular, SIZE_PX) <= 60.0));
    }
}
