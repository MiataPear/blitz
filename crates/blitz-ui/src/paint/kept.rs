//! Keeps the last frame in an image, so that only what changed has to be drawn.
//!
//! Asking the graphics driver to draw something takes far longer than finding out that nothing has
//! to be drawn. Moving the pointer onto a button, for example, draws that button and nothing else.

use femtovg::{
    Canvas, Color, ImageFlags, ImageId, Paint, Path, PixelFormat, RenderTarget, Renderer,
};

use crate::icons::IconSet;
use crate::paint::list::{Area, DrawList};
use crate::text::TextEngine;

/// Percentage of the window above which drawing all of it is simpler than drawing what changed.
const MOST: i64 = 60;

/// Where a frame is drawn, and on what. All of it is drawn again when any of this changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    pub(super) target: RenderTarget,
    /// The window.
    pub(super) size: (u32, u32),
    /// All of the render target, with the window in its top left.
    pub(super) surface: (u32, u32),
    pub(super) scale: f32,
    pub(super) background: Color,
    /// Whether the wallpaper is behind it.
    pub(super) wallpaper: bool,
}

/// The last frame, and an image to keep it in.
#[derive(Debug, Default)]
pub(super) struct Kept {
    list: DrawList,
    /// Where `list` was drawn. `None` when that is gone.
    place: Option<Place>,
    /// Whether the frame before that had the same size.
    settled: bool,
    /// The list before that. Its memory is used again.
    spare: DrawList,
    /// Shows `list`, on nothing. Not needed on a render target that keeps what it shows.
    image: Option<(ImageId, (u32, u32))>,
}

impl Kept {
    /// An empty list to record the next frame in.
    pub(super) fn blank(&mut self, size: (u32, u32), scale: f32) -> DrawList {
        let mut list = std::mem::take(&mut self.spare);
        list.start(size, scale);
        list
    }

    /// An image of the frame, once `areas` of it are drawn there.
    ///
    /// There is none without memory for it, and none for the first frame of a size. While the
    /// window is being resized, that is every frame.
    pub(super) fn image<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        icons: &IconSet,
        text: &mut TextEngine,
        areas: &[Area],
    ) -> Option<ImageId> {
        let size = self.place?.size;
        if self.image.is_some_and(|(_, of)| of != size) {
            self.release_image(canvas);
        }
        let all = [Area::window(size)];
        let areas = if self.image.is_some() { areas } else { &all };
        if self.image.is_none() && self.settled {
            // Every pixel of the image becomes one pixel of the window.
            let flags = ImageFlags::FLIP_Y | ImageFlags::PREMULTIPLIED | ImageFlags::NEAREST;
            let (width, height) = (size.0 as usize, size.1 as usize);
            let image = canvas.create_image_empty(width, height, PixelFormat::Rgba8, flags);
            self.image = image.ok().map(|image| (image, size));
        }
        let (image, _) = self.image?;
        if !areas.is_empty() {
            canvas.set_render_target(RenderTarget::Image(image));
            self.draw(canvas, icons, text, areas);
        }
        Some(image)
    }

    /// Whether there is an image of a window of this size.
    pub(super) fn has_image(&self, size: (u32, u32)) -> bool {
        self.image.is_some_and(|(_, of)| of == size)
    }

    pub(super) fn release_image<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        if let Some((image, _)) = self.image.take() {
            canvas.delete_image(image);
        }
    }

    /// Draw all of the next frame.
    pub(super) const fn forget(&mut self) {
        self.place = None;
    }

    /// Give back the memory of the last frame.
    pub(super) fn release<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        self.release_image(canvas);
        *self = Self::default();
    }

    /// Replace the last frame by `list`, and tell which parts of `place` have to be drawn for it.
    pub(super) fn turn(&mut self, list: DrawList, place: Place) -> Vec<Area> {
        let window = Area::window(place.size);
        let before = self.place.replace(place);
        self.settled = before.is_some_and(|before| before.size == place.size);
        self.spare = std::mem::replace(&mut self.list, list);
        if before != Some(place) {
            return vec![window];
        }
        let areas = self.list.changes(&self.spare);
        let changed: i64 = areas.iter().map(|area| area.size()).sum();
        if changed * 100 > window.size() * MOST {
            return vec![window];
        }
        areas
    }

    /// Draw `areas` of the frame on a render target that already shows the rest of it.
    pub(super) fn draw<R: Renderer>(
        &self,
        canvas: &mut Canvas<R>,
        icons: &IconSet,
        text: &mut TextEngine,
        areas: &[Area],
    ) {
        let Some(place) = self.place else {
            return;
        };
        for &area in areas {
            canvas.clear_rect(
                area.left as u32,
                area.top as u32,
                (area.right - area.left) as u32,
                (area.bottom - area.top) as u32,
                place.background,
            );
            self.list.draw(canvas, icons, text, area);
        }
    }

    /// Draw all of the frame over what is on the render target.
    pub(super) fn draw_over<R: Renderer>(
        &self,
        canvas: &mut Canvas<R>,
        icons: &IconSet,
        text: &mut TextEngine,
    ) {
        if let Some(place) = self.place {
            let window = Area::window(place.size);
            self.list.draw(canvas, icons, text, window);
        }
    }
}

/// Copy `image` to the render target, pixel for pixel.
pub(super) fn copy<R: Renderer>(canvas: &mut Canvas<R>, image: ImageId, size: (u32, u32)) {
    let (width, height) = (size.0 as f32, size.1 as f32);
    let mut path = Path::new();
    path.rect(0.0, 0.0, width, height);
    let paint = Paint::image(image, 0.0, 0.0, width, height, 0.0, 1.0);
    canvas.fill_path(&path, &paint.with_anti_alias(false));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;

    const PLACE: Place = Place {
        target: RenderTarget::Screen,
        size: (800, 600),
        surface: (800, 600),
        scale: 1.0,
        background: Color::black(),
        wallpaper: false,
    };

    fn turn(kept: &mut Kept, place: Place, rects: &[Rect]) -> Vec<Area> {
        let mut list = kept.blank(place.size, place.scale);
        for rect in rects {
            list.rect(*rect, Color::white());
        }
        kept.turn(list, place)
    }

    #[test]
    fn only_a_change_of_place_draws_everything() {
        let mut kept = Kept::default();
        let window = Area::window(PLACE.size);
        let button = Rect::new(10.0, 10.0, 20.0, 20.0);
        assert_eq!(turn(&mut kept, PLACE, &[button]), [window]);
        assert_eq!(turn(&mut kept, PLACE, &[button]), []);
        let [area] = turn(&mut kept, PLACE, &[])[..] else {
            panic!("one area");
        };
        assert!(area.size() < 30 * 30);

        let scaled = Place {
            scale: 1.25,
            ..PLACE
        };
        assert_eq!(turn(&mut kept, scaled, &[]), [window]);
        assert_eq!(turn(&mut kept, scaled, &[]), []);
        kept.forget();
        assert_eq!(turn(&mut kept, scaled, &[]), [window]);
    }

    #[test]
    fn an_image_only_counts_for_its_own_window_size() {
        let canvas = &mut Canvas::new(femtovg::renderer::Void).expect("canvas");
        let text = &mut TextEngine::new();
        let mut kept = Kept::default();
        for _ in 0..2 {
            assert!(!kept.has_image(PLACE.size));
            let areas = turn(&mut kept, PLACE, &[]);
            kept.image(canvas, &IconSet::default(), text, &areas);
        }
        assert!(kept.has_image(PLACE.size));
        assert!(!kept.has_image((800, 601)));
        kept.release(canvas);
        assert!(!kept.has_image(PLACE.size));
    }

    #[test]
    fn a_change_of_most_of_the_window_draws_everything() {
        let mut kept = Kept::default();
        turn(&mut kept, PLACE, &[]);
        let half = Rect::new(0.0, 0.0, 800.0, 300.0);
        let [area] = turn(&mut kept, PLACE, &[half])[..] else {
            panic!("one area");
        };
        assert_ne!(area, Area::window(PLACE.size));
        let most = Rect::new(0.0, 0.0, 800.0, 500.0);
        let areas = turn(&mut kept, PLACE, &[half, most]);
        assert_eq!(areas, [Area::window(PLACE.size)]);
    }
}
