//! Paints the butterflies of [`Flock`](crate::flock::Flock) on the new tab page.
//!
//! Each character is drawn once into a small texture. A frame is then one batch of squares per
//! brightness, however many characters there are.

use femtovg::{
    Canvas, Color, DrawCommand, GlyphDrawCommands, ImageFlags, ImageId, Paint, PixelFormat, Quad,
    RenderTarget, Renderer,
};

use crate::flock::TONES;
use crate::geometry::Rect;
use crate::paint::Painter;
use crate::scene::StartPage;
use crate::state::Ui;
use crate::text::{Face, TextStyle};
use crate::theme;
use crate::wings::GLYPHS;

/// Room for one character, in logical pixels.
const CELL: (f32, f32) = (6.0, 9.0);
const TEXT_SIZE: f32 = 9.0;
/// The block behind a character comes after the characters.
const BLOCK: usize = GLYPHS.len();

/// The characters and the block, side by side in one texture.
#[derive(Debug)]
pub(crate) struct GlyphSheet {
    pub(crate) image: ImageId,
    scale: f32,
    /// Size of a character's room in whole device pixels, so characters stay sharp.
    cell: (f32, f32),
}

impl GlyphSheet {
    pub(crate) fn fits(&self, scale: f32) -> bool {
        self.scale.to_bits() == scale.to_bits()
    }

    pub(crate) fn new<R: Renderer>(
        canvas: &mut Canvas<R>,
        ui: &mut Ui,
        scale: f32,
    ) -> Option<Self> {
        let cell = (
            (CELL.0 * scale).round().max(1.0),
            (CELL.1 * scale).round().max(1.0),
        );
        let sheet = Self {
            image: canvas
                .create_image_empty(
                    ((cell.0 + 2.0) * (BLOCK + 1) as f32) as usize,
                    (cell.1 + 2.0) as usize,
                    PixelFormat::Rgba8,
                    ImageFlags::PREMULTIPLIED,
                )
                .ok()?,
            scale,
            cell,
        };
        let (width, height) = sheet.size();
        canvas.save();
        canvas.reset();
        canvas.set_render_target(RenderTarget::Image(sheet.image));
        let clear = Color::rgba(0, 0, 0, 0);
        canvas.clear_rect(0, 0, width as u32, height as u32, clear);
        let style = TextStyle::new(Face::MonoSemiBold, TEXT_SIZE * scale);
        let top = 1.0 + (cell.1 - style.line_height()) / 2.0;
        for (index, glyph) in GLYPHS.iter().enumerate() {
            let text = char::from(*glyph).to_string();
            let left = sheet.left(index) + (cell.0 - ui.text.width(&text, style)) / 2.0;
            ui.text
                .draw(canvas, &text, style, Color::white(), left, top);
        }
        // A thin gap on two sides keeps the blocks apart.
        let left = sheet.left(BLOCK) as u32;
        let gap = scale.round().max(1.0);
        let (width, height) = ((cell.0 - gap) as u32, (cell.1 - gap) as u32);
        canvas.clear_rect(left, 1, width, height, Color::white());
        canvas.set_render_target(RenderTarget::Screen);
        canvas.restore();
        Some(sheet)
    }

    /// Size of the texture.
    fn size(&self) -> (f32, f32) {
        ((self.cell.0 + 2.0) * (BLOCK + 1) as f32, self.cell.1 + 2.0)
    }

    /// Where a character starts in the texture. There is an empty pixel around each.
    fn left(&self, index: usize) -> f32 {
        index as f32 * (self.cell.0 + 2.0) + 1.0
    }

    /// Size of a character's room in logical pixels.
    pub(crate) fn cell(&self) -> (f32, f32) {
        (self.cell.0 / self.scale, self.cell.1 / self.scale)
    }

    fn quad(&self, index: usize, x: f32, y: f32) -> Quad {
        let (width, height) = self.size();
        let (cell_w, cell_h) = self.cell();
        let left = self.left(index);
        Quad {
            x0: x,
            y0: y,
            x1: x + cell_w,
            y1: y + cell_h,
            s0: left / width,
            s1: (left + self.cell.0) / width,
            // Textures are stored bottom up.
            t0: 1.0 - 1.0 / height,
            t1: 1.0 / height,
        }
    }
}

/// A shade of the page's grey, from its background up to white.
fn shade(tone: usize) -> Color {
    let t = tone as f32 / (TONES - 1) as f32;
    let (from, to) = (theme::SURFACE_PAGE, theme::ACCENT_MAIN);
    let mix = |from: f32, to: f32| from + (to - from) * t;
    Color::rgbf(mix(from.r, to.r), mix(from.g, to.g), mix(from.b, to.b))
}

impl<R: Renderer> Painter<'_, R> {
    pub(crate) fn wallpaper(&mut self, start: &StartPage) {
        let Some(sheet) = &self.art.glyphs else {
            return;
        };
        let page = self.scene.page;
        let snap = |at: f32| (at * sheet.scale).round() / sheet.scale;
        let (left, top) = (snap(page.x), snap(page.y));

        // The time and the names under the shortcuts must stay easy to read.
        let on_page = |rect: Rect| Rect::new(rect.x - left, rect.y - top, rect.w, rect.h);
        let mut quiet = vec![on_page(start.clock)];
        if let (Some(first), Some(last)) = (start.shortcuts.first(), start.shortcuts.last()) {
            let width = last.right() - first.x;
            quiet.push(on_page(Rect::new(first.x, first.y, width, first.h)));
        }

        let mut blocks: [Vec<Quad>; TONES] = std::array::from_fn(|_| Vec::new());
        let mut glyphs = blocks.clone();
        let cell_size = sheet.cell();
        for cell in self.ui.flock.cells(&quiet) {
            let x = left + f32::from(cell.column) * cell_size.0;
            let y = top + f32::from(cell.row) * cell_size.1;
            if cell.block > 0 {
                blocks[usize::from(cell.block)].push(sheet.quad(BLOCK, x, y));
            }
            glyphs[usize::from(cell.tone)].push(sheet.quad(usize::from(cell.glyph), x, y));
        }
        for layer in [blocks, glyphs] {
            for (tone, quads) in layer.into_iter().enumerate() {
                if quads.is_empty() {
                    continue;
                }
                let batch = GlyphDrawCommands {
                    alpha_glyphs: vec![DrawCommand {
                        image_id: sheet.image,
                        quads,
                    }],
                    color_glyphs: Vec::new(),
                };
                let paint = Paint::color(shade(tone));
                self.canvas.draw_glyph_commands(batch, &paint);
            }
        }
    }
}
