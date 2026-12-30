//! Paints the butterflies of [`Flock`](crate::flock::Flock) on the new tab page.
//!
//! Each character is drawn once in every brightness, into a small texture. A frame is then a single
//! batch of squares, however many characters there are.

use femtovg::{
    Canvas, Color, DrawCommand, GlyphDrawCommands, ImageFlags, ImageId, Paint, PixelFormat, Quad,
    RenderTarget, Renderer,
};

use crate::flock::{Flock, TONES};
use crate::geometry::Rect;
use crate::scene::StartPage;
use crate::text::{Face, TextEngine, TextStyle};
use crate::theme;
use crate::wings::GLYPHS;

/// Room for one character, in logical pixels.
const CELL: (f32, f32) = (6.0, 9.0);
const TEXT_SIZE: f32 = 9.0;
/// The block behind a character comes after the characters.
const BLOCK: usize = GLYPHS.len();

/// The characters and the block side by side in one texture, with a row for each brightness.
#[derive(Debug)]
pub(crate) struct GlyphSheet {
    pub(crate) image: ImageId,
    scale: f32,
    /// Size of a character's room in whole device pixels, so characters stay sharp.
    cell: (f32, f32),
    /// The characters on the page, and what they were arranged for.
    quads: Vec<Quad>,
    arranged: Option<Arrangement>,
}

/// What decides where characters go.
#[derive(Debug, PartialEq)]
struct Arrangement {
    /// [`Flock::moment`].
    moment: u32,
    page: Rect,
    /// Parts of the page that must stay easy to read.
    quiet: Vec<Rect>,
}

impl GlyphSheet {
    pub(crate) fn fits(&self, scale: f32) -> bool {
        self.scale.to_bits() == scale.to_bits()
    }

    pub(crate) fn new<R: Renderer>(
        canvas: &mut Canvas<R>,
        text: &mut TextEngine,
        scale: f32,
    ) -> Option<Self> {
        let cell = (
            (CELL.0 * scale).round().max(1.0),
            (CELL.1 * scale).round().max(1.0),
        );
        let (width, height) = Self::size(cell);
        let (width, height) = (width as usize, height as usize);
        let flags = ImageFlags::PREMULTIPLIED;
        let image = canvas
            .create_image_empty(width, height, PixelFormat::Rgba8, flags)
            .ok()?;
        let sheet = Self {
            image,
            scale,
            cell,
            quads: Vec::new(),
            arranged: None,
        };
        canvas.save();
        canvas.reset();
        canvas.set_render_target(RenderTarget::Image(image));
        let clear = Color::rgba(0, 0, 0, 0);
        canvas.clear_rect(0, 0, width as u32, height as u32, clear);
        let style = TextStyle::new(Face::MonoSemiBold, TEXT_SIZE * scale);
        let lift = (cell.1 - style.line_height()) / 2.0;
        // A thin gap on two sides keeps the blocks apart.
        let gap = scale.round().max(1.0);
        for tone in 0..TONES {
            let color = shade(tone);
            for (index, glyph) in GLYPHS.iter().enumerate() {
                let glyph = char::from(*glyph).to_string();
                let (left, top) = sheet.corner(index, tone);
                let left = left + (cell.0 - text.width(&glyph, style)) / 2.0;
                text.draw(canvas, &glyph, style, color, left, top + lift);
            }
            let (left, top) = sheet.corner(BLOCK, tone);
            canvas.clear_rect(
                left as u32,
                top as u32,
                (cell.0 - gap) as u32,
                (cell.1 - gap) as u32,
                color,
            );
        }
        canvas.set_render_target(RenderTarget::Screen);
        canvas.restore();
        Some(sheet)
    }

    /// Size of the texture for characters with this much room.
    fn size(cell: (f32, f32)) -> (f32, f32) {
        (
            (cell.0 + 2.0) * (BLOCK + 1) as f32,
            (cell.1 + 2.0) * TONES as f32,
        )
    }

    /// Where a character starts in the texture. There is an empty pixel around each.
    fn corner(&self, index: usize, tone: usize) -> (f32, f32) {
        (
            index as f32 * (self.cell.0 + 2.0) + 1.0,
            tone as f32 * (self.cell.1 + 2.0) + 1.0,
        )
    }

    /// Size of a character's room in logical pixels.
    pub(crate) fn cell(&self) -> (f32, f32) {
        (self.cell.0 / self.scale, self.cell.1 / self.scale)
    }

    /// A character with its top left corner at a device pixel.
    fn quad(&self, index: usize, tone: u8, (x, y): (f32, f32)) -> Quad {
        let (width, height) = Self::size(self.cell);
        let (left, top) = self.corner(index, usize::from(tone));
        Quad {
            x0: x,
            y0: y,
            x1: x + self.cell.0,
            y1: y + self.cell.1,
            s0: left / width,
            s1: (left + self.cell.0) / width,
            // Textures are stored bottom up.
            t0: 1.0 - top / height,
            t1: 1.0 - (top + self.cell.1) / height,
        }
    }

    /// Put the characters where the butterflies are. Returns whether anything moved.
    pub(crate) fn arrange(&mut self, flock: &mut Flock, page: Rect, start: &StartPage) -> bool {
        // Characters sit on whole device pixels.
        let left = (page.x * self.scale).round();
        let top = (page.y * self.scale).round();

        // The time and the names under the shortcuts must stay easy to read.
        let on_page = |rect: Rect| {
            let (x, y) = (left / self.scale, top / self.scale);
            Rect::new(rect.x - x, rect.y - y, rect.w, rect.h)
        };
        let mut quiet = vec![on_page(start.clock)];
        let tiles = start.shortcuts.iter().map(|tile| tile.rect);
        let all = tiles.reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            let (right, bottom) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
            Rect::new(x, y, right - x, bottom - y)
        });
        quiet.extend(all.map(on_page));
        let wanted = Arrangement {
            moment: flock.moment(),
            page,
            quiet,
        };
        if self.arranged.as_ref() == Some(&wanted) {
            return false;
        }

        let cells = flock.cells(&wanted.quiet);
        let place = |column: u16, row: u16| {
            let x = left + f32::from(column) * self.cell.0;
            (x, top + f32::from(row) * self.cell.1)
        };
        // Blocks go behind all characters.
        let blocks = cells
            .iter()
            .filter(|cell| cell.block > 0)
            .map(|cell| self.quad(BLOCK, cell.block, place(cell.column, cell.row)));
        let glyphs = cells
            .iter()
            .map(|cell| self.quad(cell.glyph.into(), cell.tone, place(cell.column, cell.row)));
        self.quads = blocks.chain(glyphs).collect();
        self.arranged = Some(wanted);
        true
    }

    /// Draw the characters on a canvas that counts in device pixels.
    pub(crate) fn draw<R: Renderer>(&self, canvas: &mut Canvas<R>) {
        let Some(arranged) = self.arranged.as_ref().filter(|_| !self.quads.is_empty()) else {
            return;
        };
        let page = arranged.page;
        canvas.save();
        canvas.scale(self.scale, self.scale);
        canvas.scissor(page.x, page.y, page.w, page.h);
        canvas.reset_transform();
        let batch = GlyphDrawCommands {
            alpha_glyphs: Vec::new(),
            color_glyphs: vec![DrawCommand {
                image_id: self.image,
                quads: self.quads.clone(),
            }],
        };
        canvas.draw_glyph_commands(batch, &Paint::color(Color::white()));
        canvas.restore();
    }
}

/// A shade of the page's grey, from its background up to white.
fn shade(tone: usize) -> Color {
    let t = tone as f32 / (TONES - 1) as f32;
    let (from, to) = (theme::SURFACE_PAGE, theme::ACCENT_MAIN);
    let mix = |from: f32, to: f32| from + (to - from) * t;
    Color::rgbf(mix(from.r, to.r), mix(from.g, to.g), mix(from.b, to.b))
}
