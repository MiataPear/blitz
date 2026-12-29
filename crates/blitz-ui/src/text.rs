//! Text shaping with Cosmic Text, drawn through `FemtoVG`'s glyph atlas.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use cosmic_text::fontdb::{Database, ID, Source};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight, Wrap};
use femtovg::{Canvas, Color, FontId, Paint, PositionedGlyph, Renderer, TextContext};
use unicode_segmentation::UnicodeSegmentation;

const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const INTER_SEMI_BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const PLEX_MONO: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");
const PLEX_MONO_SEMI_BOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-SemiBold.ttf");

/// Shaped lines kept before the cache is dropped and rebuilt.
const MAX_CACHED_LINES: usize = 512;

/// Font faces used by the design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Regular,
    Medium,
    SemiBold,
    Mono,
    /// Only covers Latin text. Used by the clock.
    MonoSemiBold,
}

impl Face {
    const fn family(self) -> &'static str {
        match self {
            Self::Mono => "IBM Plex Mono",
            // This file names its weight as part of the family.
            Self::MonoSemiBold => "IBM Plex Mono SemiBold",
            _ => "Inter",
        }
    }

    const fn weight(self) -> Weight {
        match self {
            Self::Regular | Self::Mono => Weight::NORMAL,
            Self::Medium => Weight::MEDIUM,
            Self::SemiBold | Self::MonoSemiBold => Weight::SEMIBOLD,
        }
    }

    /// Ascent and descent as a fraction of the font size, from each font's `hhea` table.
    const fn vertical_metrics(self) -> (f32, f32) {
        match self {
            Self::Mono | Self::MonoSemiBold => (1.025, 0.275),
            _ => (0.968_75, 0.241_477),
        }
    }
}

/// A font face at a size, with optional tracking, all in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub face: Face,
    pub size: f32,
    pub tracking: f32,
}

impl TextStyle {
    #[must_use]
    pub const fn new(face: Face, size: f32) -> Self {
        Self {
            face,
            size,
            tracking: 0.0,
        }
    }

    #[must_use]
    pub const fn tracked(mut self, tracking: f32) -> Self {
        self.tracking = tracking;
        self
    }

    /// Height of one line, matching Figma's automatic line height.
    #[must_use]
    pub const fn line_height(&self) -> f32 {
        let (ascent, descent) = self.face.vertical_metrics();
        (ascent + descent) * self.size
    }

    /// Distance from the top of the text box to the baseline. Figma rounds the automatic line
    /// height to whole pixels and centres the font's natural height in it.
    fn baseline(&self) -> f32 {
        let (ascent, _) = self.face.vertical_metrics();
        let natural = self.line_height();
        (natural.round() - natural) / 2.0 + ascent * self.size
    }
}

#[derive(Debug)]
struct GlyphRun {
    font: ID,
    glyphs: Vec<PositionedGlyph>,
}

/// One shaped line of text.
#[derive(Debug)]
pub struct Line {
    pub width: f32,
    runs: Vec<GlyphRun>,
    /// `(byte offset, x)` after each cluster, in logical order.
    stops: Vec<(usize, f32)>,
}

impl Line {
    /// Horizontal position of the caret at `byte`.
    #[must_use]
    pub fn caret_x(&self, byte: usize) -> f32 {
        self.stops
            .iter()
            .take_while(|(end, _)| *end <= byte)
            .last()
            .map_or(0.0, |(_, x)| *x)
    }

    /// Byte offset of the caret position closest to `x`.
    #[must_use]
    pub fn byte_at(&self, x: f32) -> usize {
        let mut previous = (0, 0.0);
        for &(end, stop) in &self.stops {
            if x < f32::midpoint(previous.1, stop) {
                return previous.0;
            }
            previous = (end, stop);
        }
        previous.0
    }
}

type CacheKey = (Face, u32, u32);

/// Owns fonts, the shaping cache, and the mapping between Cosmic Text and `FemtoVG` fonts.
#[derive(Debug)]
pub struct TextEngine {
    fonts: FontSystem,
    context: TextContext,
    registered: HashMap<ID, FontId>,
    cache: HashMap<CacheKey, HashMap<String, Rc<Line>>>,
    cached_lines: usize,
    system_fonts_loaded: bool,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEngine {
    /// Load the embedded fonts. System fonts wait until a character needs them.
    #[must_use]
    pub fn new() -> Self {
        let mut db = Database::new();
        let context = TextContext::default();
        let mut registered = HashMap::new();
        for data in [
            INTER_REGULAR,
            INTER_MEDIUM,
            INTER_SEMI_BOLD,
            PLEX_MONO,
            PLEX_MONO_SEMI_BOLD,
        ] {
            let ids = db.load_font_source(Source::Binary(std::sync::Arc::new(data)));
            if let (Some(id), Ok(font)) = (
                ids.first().copied(),
                context.add_shared_font_with_index(data, 0),
            ) {
                registered.insert(id, font);
            }
        }
        Self {
            fonts: FontSystem::new_with_locale_and_db("en-US".to_string(), db),
            context,
            registered,
            cache: HashMap::new(),
            cached_lines: 0,
            system_fonts_loaded: false,
        }
    }

    /// Text context to build the canvas with, so both share the same fonts.
    #[must_use]
    pub fn context(&self) -> TextContext {
        self.context.clone()
    }

    /// Drop cached shaped lines to reclaim heap memory when the window is hidden.
    pub fn trim_memory(&mut self) {
        self.cache.clear();
        self.cache.shrink_to_fit();
        self.cached_lines = 0;
    }

    /// Shape a single line, reusing the cached result when there is one.
    pub fn line(&mut self, text: &str, style: TextStyle) -> Rc<Line> {
        let key = (style.face, style.size.to_bits(), style.tracking.to_bits());
        if let Some(line) = self.cache.get(&key).and_then(|lines| lines.get(text)) {
            return Rc::clone(line);
        }

        let (mut line, missing) = self.shape(text, style);
        if missing && !self.system_fonts_loaded {
            // Scanning installed fonts is slow, so only pay for it once a page title or typed
            // text contains a script the embedded fonts do not cover.
            self.system_fonts_loaded = true;
            self.fonts.db_mut().load_system_fonts();
            line = self.shape(text, style).0;
        }

        if self.cached_lines >= MAX_CACHED_LINES {
            self.cache.clear();
            self.cached_lines = 0;
        }
        let line = Rc::new(line);
        self.cache
            .entry(key)
            .or_default()
            .insert(text.to_string(), Rc::clone(&line));
        self.cached_lines += 1;
        line
    }

    fn shape(&mut self, text: &str, style: TextStyle) -> (Line, bool) {
        let mut attrs = Attrs::new()
            .family(Family::Name(style.face.family()))
            .weight(style.face.weight());
        if style.tracking != 0.0 {
            attrs = attrs.letter_spacing(style.tracking / style.size);
        }
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(style.size, style.size));
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);

        let mut line = Line {
            width: 0.0,
            runs: Vec::new(),
            stops: Vec::new(),
        };
        let mut missing = false;
        for run in buffer.layout_runs().take(1) {
            for glyph in run.glyphs {
                missing |= glyph.glyph_id == 0;
                let positioned = PositionedGlyph {
                    x: glyph.x + glyph.font_size * glyph.x_offset,
                    y: glyph.y - glyph.font_size * glyph.y_offset,
                    glyph_id: glyph.glyph_id,
                };
                match line.runs.last_mut() {
                    Some(last) if last.font == glyph.font_id => last.glyphs.push(positioned),
                    _ => line.runs.push(GlyphRun {
                        font: glyph.font_id,
                        glyphs: vec![positioned],
                    }),
                }
                line.width = line.width.max(glyph.x + glyph.w);
                line.stops.push((glyph.end, glyph.x + glyph.w));
            }
        }
        // Tracking goes between characters, not after the last one.
        line.width -= style.tracking;
        line.stops.sort_by_key(|(end, _)| *end);
        (line, missing)
    }

    /// Width of `text` in logical pixels.
    pub fn width(&mut self, text: &str, style: TextStyle) -> f32 {
        self.line(text, style).width
    }

    /// Shorten `text` with an ellipsis so it fits in `max_width`.
    pub fn fit(&mut self, text: &str, style: TextStyle, max_width: f32) -> String {
        let line = self.line(text, style);
        if line.width <= max_width {
            return text.to_string();
        }
        let budget = max_width - self.width("…", style);
        let end = line
            .stops
            .iter()
            .take_while(|(_, x)| *x <= budget)
            .last()
            .map_or(0, |(end, _)| *end);
        if end == 0 {
            return String::new();
        }
        format!("{}…", text[..end].trim_end())
    }

    /// Break `text` into lines no wider than `max_width`, as byte ranges covering all of it.
    pub fn wrap(&mut self, text: &str, style: TextStyle, max_width: f32) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let mut start = 0;
        let mut end = 0;
        for word in words(text) {
            let next = end + word.len();
            if word.contains('\n') {
                lines.push(start..next);
                start = next;
            } else if self.width(text[start..next].trim_end(), style) > max_width {
                if end > start {
                    lines.push(start..end);
                    start = end;
                }
                // A single word wider than the line is split between characters.
                let mut offset = end;
                for grapheme in word.graphemes(true) {
                    let after = offset + grapheme.len();
                    if offset > start && self.width(&text[start..after], style) > max_width {
                        lines.push(start..offset);
                        start = offset;
                    }
                    offset = after;
                }
            }
            end = next;
        }
        lines.push(start..text.len());
        lines
    }

    fn font_for<R: Renderer>(&mut self, _canvas: &Canvas<R>, id: ID) -> Option<FontId> {
        if let Some(font) = self.registered.get(&id) {
            return Some(*font);
        }
        let context = &self.context;
        let font = self
            .fonts
            .db()
            .with_face_data(id, |data, index| {
                context.add_shared_font_with_index(Vec::from(data), index)
            })?
            .ok()?;
        self.registered.insert(id, font);
        Some(font)
    }

    /// Draw one line with its top-left corner at `(x, top)`, returning its width.
    pub fn draw<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        text: &str,
        style: TextStyle,
        color: Color,
        x: f32,
        top: f32,
    ) -> f32 {
        let line = self.line(text, style);
        let paint = Paint::color(color).with_font_size(style.size);
        // Snap the baseline to a device pixel so small text stays crisp.
        let transform = canvas.transform();
        let (_, device_y) = transform.transform_point(x, top + style.baseline());
        let baseline = top
            + style.baseline()
            + (device_y.round() - device_y) / transform.average_scale().max(0.01);
        for run in &line.runs {
            let Some(font) = self.font_for(canvas, run.font) else {
                continue;
            };
            let glyphs = run.glyphs.iter().map(|g| PositionedGlyph {
                x: x + g.x,
                y: baseline + g.y,
                glyph_id: g.glyph_id,
            });
            // A font that fails to rasterize leaves a gap; the rest of the interface still works.
            let _ = canvas.fill_glyph_run(font, &[], glyphs, &paint);
        }
        line.width
    }
}

/// Punctuation that belongs to the word before it.
const fn closes(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '%' | '…' | '’' | '”'
    )
}

/// Pieces of `text` that a line may end after: words with their closing punctuation, and spaces.
fn words(text: &str) -> impl Iterator<Item = &str> {
    let mut parts = text.split_word_bound_indices().peekable();
    std::iter::from_fn(move || {
        let (start, first) = parts.next()?;
        let mut end = start + first.len();
        if !first.contains(char::is_whitespace) {
            while let Some((at, part)) = parts.next_if(|(_, part)| part.starts_with(closes)) {
                end = at + part.len();
            }
        }
        Some(&text[start..end])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABEL: TextStyle = TextStyle::new(Face::Medium, 13.0);

    #[test]
    fn widths_match_the_figma_text_boxes() {
        let mut engine = TextEngine::new();
        // "New tab" is 56 px wide in the address bar (node 35:878).
        let width = engine.width("New tab", TextStyle::new(Face::Regular, 14.0));
        assert!((width - 56.0).abs() < 1.0, "{width}");
        // The plain clock the drawn one is traced from is 207 px wide with -4 px tracking
        // (node 39:108).
        let clock = engine.width("21:08", TextStyle::new(Face::Medium, 84.0).tracked(-4.0));
        assert!((clock - 207.0).abs() < 2.0, "{clock}");
    }

    #[test]
    fn fit_shortens_long_titles_only() {
        let mut engine = TextEngine::new();
        assert_eq!(engine.fit("Notes", LABEL, 200.0), "Notes");
        let short = engine.fit("The shape of letters and other stories", LABEL, 90.0);
        assert!(short.ends_with('…'));
        assert!(engine.width(&short, LABEL) <= 90.0);
        assert_eq!(engine.fit("Notes", LABEL, 2.0), "");
    }

    #[test]
    fn punctuation_never_starts_a_line() {
        let mut engine = TextEngine::new();
        let text = "Sent (twice), then done. “Really?” Yes, for $400.";
        assert_eq!(words(text).collect::<String>(), text);
        // Wide enough for the longest word, so nothing has to split.
        for width in 80..200_u8 {
            for line in engine.wrap(text, LABEL, f32::from(width)) {
                let first = text[line.clone()].chars().next();
                assert!(!first.is_some_and(closes), "{:?}", &text[line]);
            }
        }
    }

    #[test]
    fn wrap_covers_all_text_within_the_width() {
        let mut engine = TextEngine::new();
        let text = "Compare these two tabs and explain averyverylongunbrokenwordindeed please";
        let lines = engine.wrap(text, LABEL, 120.0);
        assert!(lines.len() > 2);
        assert_eq!(lines.first().map(|r| r.start), Some(0));
        assert_eq!(lines.last().map(|r| r.end), Some(text.len()));
        for pair in lines.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        for line in lines {
            assert!(engine.width(text[line].trim_end(), LABEL) <= 120.0);
        }
    }

    #[test]
    fn caret_and_hit_testing_agree() {
        let mut engine = TextEngine::new();
        let text = "Tiếng Việt";
        let line = engine.line(text, LABEL);
        for (byte, _) in text.char_indices() {
            assert_eq!(line.byte_at(line.caret_x(byte) + 0.01), byte);
        }
        assert_eq!(line.byte_at(10_000.0), text.len());
    }
}
