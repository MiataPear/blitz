//! Text shaping with Cosmic Text, drawn through `FemtoVG`'s glyph atlas.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use cosmic_text::fontdb::{Database, ID, Source};
use cosmic_text::skrifa::instance::{LocationRef, Size};
use cosmic_text::skrifa::{FontRef, GlyphId, MetadataProvider};
use cosmic_text::{Attrs, Buffer, Family, Font, FontSystem, Metrics, Shaping, Weight, Wrap};
use femtovg::{Canvas, Color, FontId, Paint, PositionedGlyph, Renderer, TextContext, Transform2D};
use unicode_segmentation::UnicodeSegmentation;

use crate::geometry::Rect;
use crate::rich::{Rich, lay_out};

const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const INTER_SEMI_BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const PLEX_MONO: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");
const PLEX_MONO_SEMI_BOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-SemiBold.ttf");

/// Lines, words and wrapped texts to keep before those that are no longer in use make room.
const MAX_LINES: usize = 512;
const MAX_WORDS: usize = 4096;
const MAX_WRAPPED: usize = 64;

/// How much the words of a line can move closer together or further apart, in font sizes: at every
/// space, and where a word touches the next one, like in "and/or".
const SLACK_AT_SPACE: f32 = 0.02;
const SLACK_AT_WORD: f32 = 0.5;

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

    fn key(self) -> StyleKey {
        (self.face, self.size.to_bits(), self.tracking.to_bits())
    }

    /// Height of one line, matching Figma's automatic line height.
    #[must_use]
    pub const fn line_height(&self) -> f32 {
        let (ascent, descent) = self.face.vertical_metrics();
        (ascent + descent) * self.size
    }

    /// Distance from the top of the text box to the baseline. Figma rounds the automatic line
    /// height to whole pixels and centres the font's natural height in it.
    pub(crate) fn baseline(&self) -> f32 {
        let (ascent, _) = self.face.vertical_metrics();
        let natural = self.line_height();
        (natural.round() - natural) / 2.0 + ascent * self.size
    }
}

#[derive(Debug)]
struct GlyphRun {
    font: ID,
    weight: Weight,
    glyphs: Vec<PositionedGlyph>,
}

/// One shaped line of text.
#[derive(Debug)]
pub struct Line {
    pub width: f32,
    runs: Vec<GlyphRun>,
    /// `(byte offset, x)` after each cluster, in logical order.
    stops: Vec<(usize, f32)>,
    /// What the characters can cover, measured from the start of the baseline.
    ink: Rect,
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

/// A line of text at its place: everything a canvas needs to draw it, except the colour.
#[derive(Debug, Clone)]
pub(crate) struct PlacedLine {
    line: Rc<Line>,
    size: f32,
    x: f32,
    baseline: f32,
}

impl PartialEq for PlacedLine {
    /// The cache hands out the same line for the same text, so there is no need to look inside.
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.line, &other.line)
            && (self.size, self.x, self.baseline) == (other.size, other.x, other.baseline)
    }
}

impl PlacedLine {
    pub(crate) fn width(&self) -> f32 {
        self.line.width
    }

    /// Everything the characters can cover.
    pub(crate) fn ink(&self) -> Rect {
        let ink = self.line.ink;
        Rect::new(self.x + ink.x, self.baseline + ink.y, ink.w, ink.h)
    }
}

/// Font data the shaper has already loaded, so that drawing with it does not take a copy.
struct SharedFont(Arc<Font>);

impl AsRef<[u8]> for SharedFont {
    fn as_ref(&self) -> &[u8] {
        self.0.data()
    }
}

/// Text broken into lines.
#[derive(Debug, Default)]
pub struct Wrapped {
    text: Rc<str>,
    /// Where each line starts and ends. Together they cover all of the text.
    pub ranges: Vec<Range<usize>>,
}

impl Wrapped {
    /// What each line shows, which leaves out the spaces at its end.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        let line = |range: &Range<usize>| self.text[range.clone()].trim_end();
        self.ranges.iter().map(line)
    }
}

/// How wide a line is going by its words. The words of a language are few, and their widths are
/// quick to look up, while every line is a new one.
#[derive(Debug, Clone, Copy, Default)]
struct Estimate {
    /// With the spaces at its end, and without them.
    full: f32,
    width: f32,
    /// How far off that can be.
    slack: f32,
    ends_in_space: bool,
}

impl Estimate {
    /// Put `word`, which moves the next one by `advance`, at the end.
    fn add(&mut self, word: &str, advance: f32, style: TextStyle) {
        let is_space = word.starts_with(char::is_whitespace);
        if self.full > 0.0 {
            self.slack += style.size
                * if is_space || self.ends_in_space {
                    SLACK_AT_SPACE
                } else {
                    SLACK_AT_WORD
                };
        }
        if word.contains(depends_on_neighbours) {
            self.slack = f32::INFINITY;
        }
        self.full += advance;
        if !is_space {
            self.width = self.full - style.tracking;
        }
        self.ends_in_space = is_space;
    }
}

/// What is known about texts, sorted by all it depends on apart from the text.
#[derive(Debug)]
struct Known<S, T> {
    in_use: HashMap<S, HashMap<Rc<str>, T>>,
    /// Not asked for since the last [`Self::tidy`] that had something to do.
    unused: HashMap<S, HashMap<Rc<str>, T>>,
    /// How many are in use.
    count: usize,
}

impl<S, T> Default for Known<S, T> {
    fn default() -> Self {
        Self {
            in_use: HashMap::new(),
            unused: HashMap::new(),
            count: 0,
        }
    }
}

impl<S: Copy + Eq + Hash, T: Clone> Known<S, T> {
    fn get(&mut self, style: S, text: &str) -> Option<T> {
        if let Some(found) = self.in_use.get(&style).and_then(|texts| texts.get(text)) {
            return Some(found.clone());
        }
        let (text, found) = self.unused.get_mut(&style)?.remove_entry(text)?;
        self.insert(style, text, found.clone());
        Some(found)
    }

    fn insert(&mut self, style: S, text: Rc<str>, value: T) {
        self.in_use.entry(style).or_default().insert(text, value);
        self.count += 1;
    }

    /// With more than `most` in use, forget those that were not since the last time.
    fn tidy(&mut self, most: usize) {
        if self.count > most {
            self.unused = std::mem::take(&mut self.in_use);
            self.count = 0;
        }
    }
}

/// Bits of a [`TextStyle`], which can be looked up.
type StyleKey = (Face, u32, u32);

/// Owns fonts, everything shaped with them, and the mapping between Cosmic Text and `FemtoVG` fonts.
#[derive(Debug)]
pub struct TextEngine {
    fonts: FontSystem,
    context: TextContext,
    registered: HashMap<ID, FontId>,
    lines: Known<StyleKey, Rc<Line>>,
    /// How far each word moves the one after it.
    advances: Known<StyleKey, f32>,
    /// By style and width.
    wrapped: Known<(StyleKey, u32), Rc<Wrapped>>,
    /// Markdown, by width.
    rich: Known<u32, Rc<Rich>>,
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
            let ids = db.load_font_source(Source::Binary(Arc::new(data)));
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
            lines: Known::default(),
            advances: Known::default(),
            wrapped: Known::default(),
            rich: Known::default(),
            system_fonts_loaded: false,
        }
    }

    /// Text context to build the canvas with, so both share the same fonts.
    #[must_use]
    pub fn context(&self) -> TextContext {
        self.context.clone()
    }

    /// Drop everything shaped so far to reclaim heap memory when the window is hidden.
    pub fn trim_memory(&mut self) {
        self.lines = Known::default();
        self.advances = Known::default();
        self.wrapped = Known::default();
        self.rich = Known::default();
    }

    /// Forget texts that are no longer in use. Whatever one frame needs, the next one still finds,
    /// as long as this is only called between frames.
    pub(crate) fn tidy(&mut self) {
        self.lines.tidy(MAX_LINES);
        self.advances.tidy(MAX_WORDS);
        self.wrapped.tidy(MAX_WRAPPED);
        self.rich.tidy(MAX_WRAPPED);
    }

    /// Shape a single line, unless that has been done already.
    pub fn line(&mut self, text: &str, style: TextStyle) -> Rc<Line> {
        let key = style.key();
        if let Some(line) = self.lines.get(key, text) {
            return line;
        }
        let mut line = self.shape(text, style);
        line.ink = self.ink(&line, style.size);
        let line = Rc::new(line);
        self.lines.insert(key, text.into(), Rc::clone(&line));
        line
    }

    /// How far `word` moves the one after it.
    pub(crate) fn advance(&mut self, word: &str, style: TextStyle) -> f32 {
        let key = style.key();
        if let Some(advance) = self.advances.get(key, word) {
            return advance;
        }
        let advance = self.shape(word, style).width + style.tracking;
        self.advances.insert(key, word.into(), advance);
        advance
    }

    fn shape(&mut self, text: &str, style: TextStyle) -> Line {
        let (line, missing) = self.shape_with_loaded_fonts(text, style);
        if !missing || self.system_fonts_loaded {
            return line;
        }
        // Scanning installed fonts is slow, so only pay for it once a page title or typed text
        // contains a script the embedded fonts do not cover.
        self.system_fonts_loaded = true;
        self.fonts.db_mut().load_system_fonts();
        self.shape_with_loaded_fonts(text, style).0
    }

    /// Also tells whether there is a character that none of the fonts have.
    fn shape_with_loaded_fonts(&mut self, text: &str, style: TextStyle) -> (Line, bool) {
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
            ink: Rect::default(),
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
                        weight: glyph.font_weight,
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

    /// What the characters of `line` can cover, measured from the start of its baseline.
    fn ink(&mut self, line: &Line, size: f32) -> Rect {
        // The outline of a colour character says nothing about its picture, so start with a box
        // that has room for one.
        let (mut left, mut right) = (-0.25 * size, line.width + 0.25 * size);
        let (mut top, mut bottom) = (-1.15 * size, 0.45 * size);
        for run in &line.runs {
            let Some((font, index)) = self.font_data(run) else {
                continue;
            };
            let Ok(face) = FontRef::from_index(font.data(), index) else {
                continue;
            };
            let metrics = face.glyph_metrics(Size::new(size), LocationRef::default());
            for glyph in &run.glyphs {
                if let Some(shape) = metrics.bounds(GlyphId::new(glyph.glyph_id.into())) {
                    left = left.min(glyph.x + shape.x_min);
                    right = right.max(glyph.x + shape.x_max);
                    top = top.min(glyph.y - shape.y_max);
                    bottom = bottom.max(glyph.y - shape.y_min);
                }
            }
        }
        Rect::new(left, top, right - left, bottom - top)
    }

    /// The font the shaper used for a run, and which face of its file it is.
    fn font_data(&mut self, run: &GlyphRun) -> Option<(Arc<Font>, u32)> {
        let index = self.fonts.db().face(run.font)?.index;
        Some((self.fonts.get_font(run.font, run.weight)?, index))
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

    /// Break `text` into lines no wider than `max_width`, unless that has been done already.
    pub fn wrap(&mut self, text: &str, style: TextStyle, max_width: f32) -> Rc<Wrapped> {
        let key = (style.key(), max_width.to_bits());
        if let Some(wrapped) = self.wrapped.get(key, text) {
            return wrapped;
        }
        let ranges = self.break_lines(text, style, max_width);
        let text: Rc<str> = text.into();
        let wrapped = Rc::new(Wrapped {
            text: Rc::clone(&text),
            ranges,
        });
        self.wrapped.insert(key, text, Rc::clone(&wrapped));
        wrapped
    }

    /// Lay out Markdown in `width`, unless that has been done already.
    pub fn rich(&mut self, text: &str, width: f32) -> Rc<Rich> {
        if let Some(rich) = self.rich.get(width.to_bits(), text) {
            return rich;
        }
        let rich = Rc::new(lay_out(self, text, width));
        self.rich
            .insert(width.to_bits(), text.into(), Rc::clone(&rich));
        rich
    }

    fn break_lines(&mut self, text: &str, style: TextStyle, max_width: f32) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let (mut start, mut end) = (0, 0);
        let mut line = Estimate::default();
        for word in words(text) {
            let next = end + word.len();
            if word.contains('\n') {
                lines.push(start..next);
                start = next;
                line = Estimate::default();
                end = next;
                continue;
            }
            let advance = self.advance(word, style);
            line.add(word, advance, style);
            if !self.fits(&text[start..next], &line, style, max_width) {
                if end > start {
                    lines.push(start..end);
                    start = end;
                }
                line = Estimate::default();
                line.add(word, advance, style);
                if !self.fits(word, &line, style, max_width) {
                    self.split(text, start..next, style, max_width, &mut lines);
                    start = lines.last().map_or(start, |line| line.end);
                    let rest = &text[start..next];
                    line = Estimate::default();
                    line.add(rest, self.advance(rest, style), style);
                }
            }
            end = next;
        }
        lines.push(start..text.len());
        lines
    }

    /// Whether `line` fits in `max_width`. Shapes it only if `estimate` can't tell.
    fn fits(&mut self, line: &str, estimate: &Estimate, style: TextStyle, max_width: f32) -> bool {
        let Estimate { width, slack, .. } = *estimate;
        width + slack <= max_width
            || width - slack <= max_width && self.width(line.trim_end(), style) <= max_width
    }

    /// Split a word that is wider than a line between characters. The part that is left over for
    /// the next line is not added to `lines`.
    fn split(
        &mut self,
        text: &str,
        word: Range<usize>,
        style: TextStyle,
        max_width: f32,
        lines: &mut Vec<Range<usize>>,
    ) {
        let mut start = word.start;
        let ends: Vec<usize> = text[word]
            .grapheme_indices(true)
            .map(|(at, character)| start + at + character.len())
            .collect();
        let mut ends = ends.as_slice();
        loop {
            let mut fits = |count: usize| {
                let end = ends[count - 1];
                self.width(&text[start..end], style) <= max_width
            };
            // Every line has a character. Twice as many are tried until there are too many, so that
            // the end of a very long word doesn't matter.
            let (mut few, mut many) = (1, 2);
            while many < ends.len() && fits(many) {
                (few, many) = (many, 2 * many);
            }
            if many >= ends.len() {
                many = ends.len();
                if many <= few || fits(many) {
                    return;
                }
            }
            while many - few > 1 {
                let half = usize::midpoint(few, many);
                if fits(half) {
                    few = half;
                } else {
                    many = half;
                }
            }
            lines.push(start..ends[few - 1]);
            start = ends[few - 1];
            ends = &ends[few..];
        }
    }

    fn font_for(&mut self, run: &GlyphRun) -> Option<FontId> {
        if let Some(font) = self.registered.get(&run.font) {
            return Some(*font);
        }
        let (font, index) = self.font_data(run)?;
        let font = self
            .context
            .add_shared_font_with_index(SharedFont(font), index)
            .ok()?;
        self.registered.insert(run.font, font);
        Some(font)
    }

    /// Shape one line and put its top-left corner at `(x, top)`.
    pub(crate) fn place(
        &mut self,
        text: &str,
        style: TextStyle,
        (x, top): (f32, f32),
        transform: &Transform2D,
    ) -> PlacedLine {
        // Snap the baseline to a device pixel so small text stays crisp.
        let baseline = top + style.baseline();
        let (_, device_y) = transform.transform_point(x, baseline);
        let snap = (device_y.round() - device_y) / transform.average_scale().max(0.01);
        PlacedLine {
            line: self.line(text, style),
            size: style.size,
            x,
            baseline: baseline + snap,
        }
    }

    /// Draw lines in one colour. Neighbours in the same font are drawn together.
    pub(crate) fn fill<'a, R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        lines: impl IntoIterator<Item = &'a PlacedLine>,
        color: Color,
    ) {
        let mut batch: Option<(FontId, f32)> = None;
        let mut glyphs = Vec::new();
        let mut draw = |font: Option<(FontId, f32)>, glyphs: &mut Vec<PositionedGlyph>| {
            let glyphs = std::mem::take(glyphs);
            if let Some((font, size)) = font {
                let paint = Paint::color(color).with_font_size(size);
                // A font that fails to rasterize leaves a gap; the rest of the interface still works.
                let _ = canvas.fill_glyph_run(font, &[], glyphs, &paint);
            }
        };
        for placed in lines {
            for run in &placed.line.runs {
                let Some(font) = self.font_for(run) else {
                    continue;
                };
                let next = Some((font, placed.size));
                if batch != next {
                    draw(batch, &mut glyphs);
                    batch = next;
                }
                glyphs.extend(run.glyphs.iter().map(|g| PositionedGlyph {
                    x: placed.x + g.x,
                    y: placed.baseline + g.y,
                    glyph_id: g.glyph_id,
                }));
            }
        }
        draw(batch, &mut glyphs);
    }

    /// Draw one line with its top-left corner at `(x, top)`.
    pub(crate) fn draw<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        text: &str,
        style: TextStyle,
        color: Color,
        x: f32,
        top: f32,
    ) {
        let line = self.place(text, style, (x, top), &canvas.transform());
        self.fill(canvas, [&line], color);
    }
}

/// Whether what `c` measures depends on the rest of the line: tabs, line ends, and scripts that are
/// written from right to left.
fn depends_on_neighbours(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{590}'..='\u{8ff}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{fb1d}'..='\u{fdff}'
                | '\u{fe70}'..='\u{feff}'
        )
}

/// Punctuation that belongs to the word before it.
const fn closes(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '%' | '…' | '’' | '”'
    )
}

/// Pieces of `text` that a line may end after: words with their closing punctuation, and spaces.
pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    let mut parts = text.split_word_bound_indices().peekable();
    std::iter::from_fn(move || {
        let (start, first) = parts.next()?;
        let mut end = start + first.len();
        // An opening bracket or quote stays with what follows it.
        let opens = ['(', '[', '{', '“', '‘'];
        let mut last = first;
        while last.starts_with(opens)
            && let Some((at, part)) = parts.next_if(|(_, part)| !part.contains(char::is_whitespace))
        {
            end = at + part.len();
            last = part;
        }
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
        // The clock is 207 px wide with -4 px tracking (node 39:108).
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
    fn an_opening_bracket_never_ends_a_line() {
        let all: Vec<&str> = words("the (one) [“two”] ( (").collect();
        assert_eq!(
            all,
            ["the", " ", "(one)", " ", "[“two”]", " ", "(", " ", "("]
        );
    }

    #[test]
    fn punctuation_never_starts_a_line() {
        let mut engine = TextEngine::new();
        let text = "Sent (twice), then done. “Really?” Yes, for $400.";
        assert_eq!(words(text).collect::<String>(), text);
        // Wide enough for the longest word, so nothing has to split.
        for width in 80..200_u8 {
            for line in engine.wrap(text, LABEL, f32::from(width)).lines() {
                assert!(!line.starts_with(closes), "{line:?}");
            }
        }
    }

    #[test]
    fn wrap_covers_all_text_within_the_width() {
        let mut engine = TextEngine::new();
        let text = "Compare these two tabs and explain averyverylongunbrokenwordindeed please";
        let lines = engine.wrap(text, LABEL, 120.0).ranges.clone();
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

    /// The obvious way to wrap text, which shapes the line again for every word.
    fn wrap_slowly(
        engine: &mut TextEngine,
        text: &str,
        style: TextStyle,
        max_width: f32,
    ) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let mut start = 0;
        let mut end = 0;
        for word in words(text) {
            let next = end + word.len();
            if word.contains('\n') {
                lines.push(start..next);
                start = next;
            } else if engine.width(text[start..next].trim_end(), style) > max_width {
                if end > start {
                    lines.push(start..end);
                    start = end;
                }
                let mut offset = end;
                for grapheme in word.graphemes(true) {
                    let after = offset + grapheme.len();
                    if offset > start && engine.width(&text[start..after], style) > max_width {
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

    #[test]
    fn adding_up_words_breaks_lines_in_the_same_places() {
        let texts = [
            "The shape of letters isn’t only about looks (or is it?): “well-set” text reads 20% \
             faster — a claim from 1998/99 that never held up.",
            "Mở thẻ mới rồi dán địa chỉ vào ô tìm kiếm, sau đó nhấn Enter để bắt đầu.",
            "fn main() {\n\tlet total = a[0] -> b != c && d => e;\n}\n\nThat’s all.  Two  spaces. ",
            "https://example.com/a/very/long/path?with=many&parts=that#never_have_a_space_in_them",
            "東京都は日本の首都です。人口は約1400万人、面積は2194km²。 مرحبا بالعالم 👩‍💻🇻🇳 สวัสดี",
        ];
        let mut engine = TextEngine::new();
        let body = TextStyle::new(Face::Regular, 14.0);
        let code = TextStyle::new(Face::Mono, 12.0);
        for style in [body, LABEL.tracked(-0.3), code] {
            for text in texts {
                for width in [60.0, 97.5, 180.0, 256.0, 352.0] {
                    let slowly = wrap_slowly(&mut engine, text, style, width);
                    let wrapped = engine.wrap(text, style, width);
                    assert_eq!(wrapped.ranges, slowly, "{text:?} at {width}");
                }
            }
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
