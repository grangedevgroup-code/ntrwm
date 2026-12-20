//! Text measuring and glyph drawing, with system fonts for characters the built-in font lacks.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashMap,
    fs,
    process::Command,
    rc::Rc,
};

use swash::{
    CacheKey, FontRef,
    scale::{Render, ScaleContext, Source},
    zeno::Vector,
};
use tracing::warn;

const SELAWIK_REGULAR: &[u8] = include_bytes!("../../resources/fonts/Selawik-Regular.ttf");
const SELAWIK_SEMIBOLD: &[u8] = include_bytes!("../../resources/fonts/Selawik-Semibold.ttf");
const SELAWIK_LIGHT: &[u8] = include_bytes!("../../resources/fonts/Selawik-Light.ttf");
const REGULAR_FONT: &[u8] = include_bytes!("../../resources/fonts/LiberationSans-Regular.ttf");
const BOLD_FONT: &[u8] = include_bytes!("../../resources/fonts/LiberationSans-Bold.ttf");
const ELLIPSIS: char = '\u{2026}';
/// The cache is emptied at this size so unusual text cannot grow it forever.
const MAX_CACHED_GLYPHS: usize = 4096;
/// Letters are drawn at this many places within a pixel, so the gaps between them stay even.
const PLACES_PER_PIXEL: u8 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Weight {
    #[default]
    Regular,
    Bold,
    /// Thin letters for large headings.
    Light,
}

/// One rasterized character. Coverage holds one opacity byte per pixel.
#[derive(Default)]
pub struct Glyph {
    pub coverage: Vec<u8>,
    pub width: usize,
    /// Distance from the pen to the left edge.
    pub left: i32,
    /// Distance from the baseline up to the top edge.
    pub top: i32,
    /// How far the pen moves afterward.
    advance: f32,
}

#[derive(PartialEq, Eq, Hash)]
struct GlyphKey {
    character: char,
    weight: Weight,
    size_bits: u32,
    /// Place within a pixel, counted from its left edge.
    place: u8,
}

/// A font file kept in memory.
struct Font {
    data: Cow<'static, [u8]>,
    offset: u32,
    key: CacheKey,
}

impl Font {
    fn parse(data: impl Into<Cow<'static, [u8]>>, index: usize) -> Option<Self> {
        let data = data.into();
        let FontRef { offset, key, .. } = FontRef::from_index(&data, index)?;
        Some(Self { data, offset, key })
    }

    fn as_ref(&self) -> FontRef<'_> {
        FontRef {
            data: &self.data,
            offset: self.offset,
            key: self.key,
        }
    }

    fn has_glyph(&self, character: char) -> bool {
        self.as_ref().charmap().map(character) != 0
    }

    /// Draws a character with its horizontal strokes aligned to whole pixels.
    fn rasterize(&self, context: &mut ScaleContext, character: char, size_px: f32, shift_px: f32) -> Glyph {
        let font = self.as_ref();
        let id = font.charmap().map(character);
        let advance = font.glyph_metrics(&[]).scale(size_px).advance_width(id);
        let mut scaler = context.builder(font).size(size_px).hint(true).build();
        let image = Render::new(&[Source::Outline])
            .offset(Vector::new(shift_px, 0.0))
            .render(&mut scaler, id);
        let Some(image) = image else {
            return Glyph {
                advance,
                ..Glyph::default()
            };
        };
        Glyph {
            coverage: image.data,
            width: image.placement.width as usize,
            left: image.placement.left,
            top: image.placement.top,
            advance,
        }
    }
}

/// The weights of one typeface.
struct Family {
    regular: Font,
    bold: Font,
    light: Font,
}

impl Family {
    fn load(regular: &'static [u8], bold: &'static [u8], light: &'static [u8]) -> Self {
        let parse = |bytes: &'static [u8]| Font::parse(bytes, 0).expect("the built-in font is valid");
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
    context: RefCell<ScaleContext>,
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
            context: RefCell::new(ScaleContext::new()),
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

    /// Returns a character and the whole pixel it starts from, for a pen that can stand between two pixels.
    pub fn glyph_at(&self, character: char, weight: Weight, size_px: f32, pen_x: f32) -> (Rc<Glyph>, i32) {
        let places = (pen_x * f32::from(PLACES_PER_PIXEL)).round() as i32;
        let per_pixel = i32::from(PLACES_PER_PIXEL);
        let place = places.rem_euclid(per_pixel) as u8;
        (self.glyph(character, weight, size_px, place), places.div_euclid(per_pixel))
    }

    fn glyph(&self, character: char, weight: Weight, size_px: f32, place: u8) -> Rc<Glyph> {
        let key = GlyphKey {
            character,
            weight,
            size_bits: size_px.to_bits(),
            place,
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
        let shift_px = f32::from(place) / f32::from(PLACES_PER_PIXEL);
        let font = fallback.as_deref().unwrap_or(main_font);
        let glyph = Rc::new(font.rasterize(&mut self.context.borrow_mut(), character, size_px, shift_px));
        let mut glyphs = self.glyphs.borrow_mut();
        if glyphs.len() >= MAX_CACHED_GLYPHS {
            glyphs.clear();
        }
        glyphs.insert(key, glyph.clone());
        glyph
    }

    /// Returns the distance from the top of a line to its baseline.
    pub fn ascent(&self, size_px: f32) -> f32 {
        self.family().regular.as_ref().metrics(&[]).scale(size_px).ascent
    }

    pub fn line_height(&self, size_px: f32) -> f32 {
        let metrics = self.family().regular.as_ref().metrics(&[]).scale(size_px);
        metrics.ascent + metrics.descent
    }

    pub fn width(&self, text: &str, weight: Weight, size_px: f32) -> f32 {
        text.chars().map(|character| self.advance(character, weight, size_px)).sum()
    }

    /// Returns how far the pen moves after a character.
    pub fn advance(&self, character: char, weight: Weight, size_px: f32) -> f32 {
        self.glyph(character, weight, size_px, 0).advance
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
    let bytes = fs::read(path)
        .inspect_err(|error| warn!(path, %error, "Could not read a fallback font"))
        .ok()?;
    let font = Font::parse(bytes, index.trim().parse().unwrap_or(0));
    if font.is_none() {
        warn!(path, "Could not use a fallback font");
    }
    font.filter(|font| font.has_glyph(character))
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

    #[test]
    fn horizontal_strokes_are_sharp() {
        // A stroke split between two rows stays well below this.
        const ONE_ROW: u8 = 225;
        let fonts = Fonts::load();
        fonts.set_modern(true);
        for size_px in [12.0, 13.0, 15.0, 16.0, 18.0, 20.0] {
            let (glyph, _) = fonts.glyph_at('E', Weight::Regular, size_px, 0.0);
            let top_row = &glyph.coverage[..glyph.width];
            assert!(top_row.iter().any(|coverage| *coverage >= ONE_ROW), "{size_px} px is blurred");
        }
    }

    #[test]
    fn a_pen_between_pixels_moves_the_letter() {
        let fonts = Fonts::load();
        assert_eq!(fonts.glyph_at('l', Weight::Regular, SIZE_PX, 4.95).1, 5);
        assert_eq!(fonts.glyph_at('l', Weight::Regular, SIZE_PX, 4.5).1, 4);
        assert_eq!(fonts.glyph_at('l', Weight::Regular, SIZE_PX, -0.25).1, -1);
    }
}
