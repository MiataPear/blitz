//! Painting for the browser chrome, organized into component modules matching the Figma file.

mod ai;
mod bolt;
mod chats;
mod chrome;
mod composer;
mod connect;
mod expenses;
mod kept;
mod list;
mod page;
mod popovers;
mod wallpaper;

use std::time::Instant;

use femtovg::{Canvas, Color, ImageFlags, ImageId, PixelFormat, RenderTarget, Renderer};

use crate::geometry::{Corner, Rect};
use crate::icons::{Icon, IconSet};
use crate::model::UiModel;
use crate::paint::kept::{Kept, Place};
use crate::paint::list::{DrawList, Ink, Shadow};
use crate::paint::wallpaper::GlyphSheet;
use crate::scene::{BODY_TEXT, LABEL, Scene, Target, TooltipView};
use crate::state::Ui;
use crate::text::{TextEngine, TextStyle};
use crate::theme::{self, with_alpha};

/// IBM Plex Mono advances 0.6 em per character, and Figma sets the art at 1.04 line height.
pub(crate) const CELL: (f32, f32) = (0.6, 1.04);

/// Cached ASCII clock texture rendered once per minute at the active display scale.
#[derive(Debug)]
pub(crate) struct ClockImage {
    pub(crate) time: String,
    pub(crate) scale: f32,
    pub(crate) image: ImageId,
}

/// GPU resources that belong to one canvas: icons, pre-rendered start page art and the last frame.
#[derive(Debug, Default)]
pub struct Artwork {
    pub(crate) icons: IconSet,
    pub(crate) glyphs: Option<GlyphSheet>,
    pub(crate) clock: Option<ClockImage>,
    kept: Kept,
}

impl Artwork {
    /// Free the wallpaper's characters when the window is occluded or on a live page.
    pub fn release_wallpaper<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        if let Some(glyphs) = self.glyphs.take() {
            canvas.delete_image(glyphs.image);
        }
    }

    /// Free the cached Start Page clock texture.
    pub fn release_clock<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        if let Some(clock) = self.clock.take() {
            canvas.delete_image(clock.image);
        }
    }

    /// Free all Start Page textures when navigating to live web pages or occluding the window.
    pub fn release_start_page<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        self.release_wallpaper(canvas);
        self.release_clock(canvas);
    }

    /// Draw all of the next frame, because what was painted before may be gone.
    pub const fn repaint(&mut self) {
        self.kept.forget();
    }

    /// Free every image that can be drawn again, for as long as the window can't be seen.
    pub fn release<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        self.release_start_page(canvas);
        self.kept.release(canvas);
    }

    /// Render the wallpaper's characters once, and fit the butterflies to the page.
    fn prepare<R: Renderer>(&mut self, canvas: &mut Canvas<R>, ui: &mut Ui, scale: f32) {
        if !self
            .glyphs
            .as_ref()
            .is_some_and(|glyphs| glyphs.fits(scale))
        {
            self.release_wallpaper(canvas);
            self.glyphs = GlyphSheet::new(canvas, &mut ui.text, scale);
        }
        if let Some(glyphs) = &self.glyphs {
            let page = ui.scene.page;
            ui.flock.resize((page.w, page.h), glyphs.cell());
        }
    }

    /// Render the ASCII clock once per minute to a texture (avoiding ~600 glyph draws per frame).
    fn prepare_clock<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        ui: &mut Ui,
        time: &str,
        rect: Rect,
        scale: f32,
    ) {
        let art_scale = rect.w / crate::clock::width(time).max(1.0);
        let tex_scale = (scale * art_scale).max(0.5);
        if self
            .clock
            .as_ref()
            .is_some_and(|c| c.time == time && c.scale.to_bits() == tex_scale.to_bits())
        {
            return;
        }
        self.release_clock(canvas);
        let base_w = crate::clock::width(time);
        if base_w <= 0.0 {
            return;
        }
        let width = ((base_w + 4.0) * tex_scale).ceil() as usize;
        let height = (crate::clock::HEIGHT * tex_scale).ceil() as usize;
        if width == 0 || height == 0 {
            return;
        }
        let flags = ImageFlags::FLIP_Y | ImageFlags::PREMULTIPLIED;
        let Ok(image) = canvas.create_image_empty(width, height, PixelFormat::Rgba8, flags) else {
            return;
        };
        canvas.save();
        canvas.reset();
        canvas.set_render_target(RenderTarget::Image(image));
        canvas.clear_rect(
            0,
            0,
            width as u32,
            height as u32,
            Color::rgbaf(0.0, 0.0, 0.0, 0.0),
        );
        canvas.scale(tex_scale, tex_scale);
        let style = crate::clock::DIGIT_TEXT;
        let lift = (crate::clock::ROW_HEIGHT - style.line_height().round()) / 2.0;
        let mut x = 0.0;
        for digit in crate::clock::digits(time) {
            for (row, letters) in digit.rows.iter().enumerate() {
                if !letters.is_empty() {
                    let top = digit.top + row as f32 * crate::clock::ROW_HEIGHT + lift;
                    let left = x + digit.left;
                    ui.text
                        .draw(canvas, letters, style, theme::TEXT_CLOCK, left, top);
                }
            }
            x += digit.width;
        }
        canvas.set_render_target(RenderTarget::Screen);
        canvas.restore();
        self.clock = Some(ClockImage {
            time: time.to_string(),
            scale: tex_scale,
            image,
        });
    }
}

impl Ui {
    /// Paint a frame directly to the screen framebuffer.
    ///
    /// Returns whether there is anything new to show.
    pub fn paint<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        artwork: &mut Artwork,
        model: &UiModel,
        scale: f32,
        now: Instant,
    ) -> bool {
        self.paint_to(canvas, artwork, model, scale, now, RenderTarget::Screen)
    }

    /// Paint a frame into an explicit `FemtoVG` [`RenderTarget`], sized and scaled like `canvas`.
    /// If that is bigger than the window, the frame goes to its top left.
    ///
    /// Returns `false` when the frame would look like the last one. Nothing has to be shown then,
    /// and `canvas` has nothing to flush. An image keeps what was painted before, so only what
    /// changed is drawn on it. The screen is always painted in full.
    ///
    /// When the live web engine paints the page area, clears to transparent `(0,0,0,0)` so
    /// Blitz chrome and popovers alpha-composite cleanly over the live web viewport.
    pub fn paint_to<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        artwork: &mut Artwork,
        model: &UiModel,
        scale: f32,
        now: Instant,
        target: RenderTarget,
    ) -> bool {
        self.text.tidy();
        self.advance_wallpaper(now);
        self.advance_butterfly(now);
        self.tick(model, now);
        self.advance_tab_slide(now);
        self.sync_cursors(now);
        if !self.popover_motion.is_active(now) {
            self.closing = None;
        }
        let pixels = |length: f32, most: u32| ((length * scale).round() as u32).min(most);
        let surface = (canvas.width(), canvas.height());
        let (width, height) = self.scene.size;
        let size = (pixels(width, surface.0), pixels(height, surface.1));
        let mut moved = false;
        if let Some(start) = self.scene.start.clone() {
            if self.state.wallpaper {
                artwork.prepare(canvas, self, scale);
            } else {
                artwork.release_wallpaper(canvas);
            }
            if let Some(glyphs) = &mut artwork.glyphs {
                moved = glyphs.arrange(&mut self.flock, self.scene.page, &start);
            }
            artwork.prepare_clock(canvas, self, &model.clock, start.clock, scale);
        } else {
            artwork.release_start_page(canvas);
        }

        let list = self.record(artwork, model, size, scale, now);
        let transparent_page = model.engine_paints_page
            && !model.on_new_tab_page()
            && self.scene.page_error.is_none()
            && self.scene.expenses.is_none();
        let place = Place {
            target,
            size,
            surface,
            scale,
            background: if transparent_page || artwork.glyphs.is_some() {
                Color::rgba(0, 0, 0, 0)
            } else {
                theme::SURFACE_PAGE
            },
            wallpaper: artwork.glyphs.is_some(),
        };
        artwork.show(canvas, &mut self.text, list, place, moved)
    }

    /// Everything in the frame at `now`, except for the wallpaper.
    fn record(
        &mut self,
        artwork: &mut Artwork,
        model: &UiModel,
        size: (u32, u32),
        scale: f32,
        now: Instant,
    ) -> DrawList {
        let mut list = artwork.kept.blank(size, scale);
        let scene = std::mem::take(&mut self.scene);
        Painter {
            list: &mut list,
            art: artwork,
            ui: self,
            model,
            scene: &scene,
            now,
        }
        .frame();
        self.scene = scene;
        list
    }
}

impl Artwork {
    /// Bring `place` up to date with `list`, which goes in front of the wallpaper. `moved` tells
    /// whether that changed. Returns whether anything did.
    fn show<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        text: &mut TextEngine,
        list: DrawList,
        place: Place,
        moved: bool,
    ) -> bool {
        let areas = self.kept.turn(list, place);
        if areas.is_empty() && !moved {
            return false;
        }

        // The driver keeps a whole processor core busy from the first call of a frame until some
        // time after the last one, so nothing may talk to it before this point.
        let (width, height) = place.surface;
        canvas.set_size(width, height, place.scale);
        canvas.reset();
        if place.target != RenderTarget::Screen && !place.wallpaper {
            self.kept.release_image(canvas);
            canvas.set_render_target(place.target);
            self.kept.draw(canvas, &self.icons, text, &areas);
            return true;
        }

        // The screen forgets what was on it, and the wallpaper moves behind the rest of the frame.
        // An image of our own keeps that rest.
        let image = self.kept.image(canvas, &self.icons, text, &areas);
        canvas.set_render_target(place.target);
        if let Some(glyphs) = &self.glyphs {
            canvas.clear_rect(0, 0, width, height, theme::SURFACE_PAGE);
            glyphs.draw(canvas);
        } else {
            canvas.clear_rect(0, 0, width, height, place.background);
        }
        match image {
            Some(image) => kept::copy(canvas, image, place.size),
            None => self.kept.draw_over(canvas, &self.icons, text),
        }
        true
    }
}

pub(crate) struct Painter<'a> {
    pub(crate) list: &'a mut DrawList,
    pub(crate) art: &'a Artwork,
    pub(crate) ui: &'a mut Ui,
    pub(crate) model: &'a UiModel,
    pub(crate) scene: &'a Scene,
    pub(crate) now: Instant,
}

impl Painter<'_> {
    fn frame(&mut self) {
        self.page();
        self.tab_strip();
        self.toolbar();
        self.bookmarks();
        if let Some(panel) = &self.scene.ai {
            self.ai_panel(panel);
        }
        if let Some(suggestions) = &self.scene.suggestions {
            self.suggestions(suggestions);
        }
        if let Some(popover) = &self.scene.popover {
            self.popover(popover);
        } else if let Some(popover) = self.ui.closing.take() {
            self.popover(&popover);
            self.ui.closing = Some(popover);
        }
        self.ai_tab_flight();
        if let Some(tooltip) = &self.scene.tooltip {
            self.tooltip(tooltip);
        }
        self.focus_outline();
        if !self.model.maximized {
            self.window_outline();
        }
    }

    // --- Primitives ----------------------------------------------------------------------------

    pub(crate) fn rect(&mut self, rect: Rect, color: Color) {
        self.list.rect(rect, color);
    }

    pub(crate) fn shape(&mut self, rect: Rect, radius: f32, corner: Corner, fill: Color) {
        self.shape_corners(rect, [radius; 4], corner, fill);
    }

    pub(crate) fn shape_corners(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        corner: Corner,
        fill: Color,
    ) {
        self.list.rounded(rect, radii, corner, Ink::Fill(fill));
    }

    /// A border drawn inside the edge, like Figma's inside strokes.
    pub(crate) fn border(
        &mut self,
        rect: Rect,
        radius: f32,
        corner: Corner,
        color: Color,
        width: f32,
    ) {
        let half = width / 2.0;
        let radii = [(radius - half).max(0.0); 4];
        self.list
            .rounded(rect.inset(half), radii, corner, Ink::line(color, width));
    }

    /// A control's background, with smoothed corners.
    pub(crate) fn rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        self.shape(rect, radius, Corner::Smooth, color);
    }

    pub(crate) fn bordered(
        &mut self,
        rect: Rect,
        radius: f32,
        fill: Color,
        border: Color,
        width: f32,
    ) {
        self.shape(rect, radius, Corner::Smooth, fill);
        self.border(rect, radius, Corner::Smooth, border, width);
    }

    /// A card or panel, with circular corners.
    pub(crate) fn card(&mut self, rect: Rect, radius: f32, fill: Color, border: Color, width: f32) {
        self.shape(rect, radius, Corner::Round, fill);
        self.border(rect, radius, Corner::Round, border, width);
    }

    pub(crate) fn outline(&mut self, rect: Rect, radius: f32, color: Color, width: f32) {
        self.border(rect, radius, Corner::Smooth, color, width);
    }

    pub(crate) fn circle(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        self.list.circle(cx, cy, r, Ink::Fill(color));
    }

    pub(crate) fn line(&mut self, points: [(f32, f32); 2], width: f32, color: Color) {
        self.list.line(points, Ink::line(color, width));
    }

    pub(crate) fn cross(&mut self, cx: f32, cy: f32, half: f32, width: f32, color: Color) {
        self.line(
            [(cx - half, cy - half), (cx + half, cy + half)],
            width,
            color,
        );
        self.line(
            [(cx - half, cy + half), (cx + half, cy - half)],
            width,
            color,
        );
    }

    pub(crate) fn text(
        &mut self,
        text: &str,
        style: TextStyle,
        color: Color,
        x: f32,
        top: f32,
    ) -> f32 {
        let transform = self.list.transform();
        let line = self.ui.text.place(text, style, (x, top), transform);
        let width = line.width();
        self.list.text(line, color);
        width
    }

    pub(crate) fn text_centered(
        &mut self,
        text: &str,
        style: TextStyle,
        color: Color,
        cx: f32,
        top: f32,
    ) {
        let width = self.ui.text.width(text, style);
        self.text(text, style, color, cx - width / 2.0, top);
    }

    pub(crate) fn icon(&mut self, icon: Icon, rect: Rect, tint: Option<Color>) {
        self.list.icon(&self.art.icons, icon, rect, tint);
    }

    pub(crate) fn icon_rotated(
        &mut self,
        icon: Icon,
        rect: Rect,
        radians: f32,
        tint: Option<Color>,
    ) {
        let (cx, cy) = rect.center();
        self.list.save();
        self.list.translate(cx, cy);
        self.list.rotate(radians);
        self.list.translate(-cx, -cy);
        self.icon(icon, rect, tint);
        self.list.restore();
    }

    pub(crate) fn site_icon(&mut self, icon: Icon, x: f32, y: f32) {
        let rect = Rect::new(x, y, 16.0, 16.0);
        self.icon(icon, rect, None);
    }

    /// Bolt's two sparkles, in a square like that of every other icon.
    pub(crate) fn sparkle(&mut self, rect: Rect, tint: Option<Color>) {
        let unit = rect.w / 24.0;
        let part =
            |x: f32, y: f32, w: f32, h: f32| rect.child(x * unit, y * unit, w * unit, h * unit);
        self.icon(Icon::SparkleMain, part(2.0, 4.0, 17.0, 18.0), tint);
        self.icon(Icon::SparkleSecondary, part(17.0, 1.0, 6.0, 6.0), tint);
    }

    pub(crate) fn spinner_angle(&self) -> f32 {
        if self.ui.state.reduced_motion {
            return 0.0;
        }
        // One full rotation per second while loading/reading.
        let since = self.now.saturating_duration_since(self.ui.started);
        since.subsec_millis() as f32 / 1000.0 * std::f32::consts::TAU
    }

    // --- Shared Figma components ---------------------------------------------------------------

    /// `Blitz / Checkbox` (18 x 18, r=5).
    pub(crate) fn checkbox(&mut self, rect: Rect, checked: bool) {
        if checked {
            self.shape(
                rect,
                theme::RADIUS_CHECKBOX,
                Corner::Round,
                theme::ACCENT_MAIN,
            );
            self.icon(Icon::Check, rect, Some(theme::ICON_ON_ACCENT));
        } else {
            self.border(
                rect,
                theme::RADIUS_CHECKBOX,
                Corner::Round,
                theme::TEXT_MUTED,
                1.5,
            );
        }
    }

    /// `Blitz / Switch` (32 x 18 in rows, 44 x 25 in the Ad blocker card).
    pub(crate) fn switch(&mut self, rect: Rect, on: f32) {
        let track = theme::mix(theme::SURFACE_OFF, theme::STATUS_PROTECTED, on);
        self.shape(rect, rect.h / 2.0, Corner::Round, track);
        let thumb = theme::mix(theme::TEXT_PRIMARY, theme::ICON_ON_ACCENT, on);
        let unit = rect.h / 25.0;
        let x = rect.x + (12.5 + 19.0 * on) * unit;
        self.circle(x, rect.y + rect.h / 2.0, 9.5 * unit, thumb);
    }

    /// `Blitz / Button` — primary solid white action (40 px visual inside 44 px target).
    pub(crate) fn primary_button(&mut self, target: Target, target_rect: Rect, label: &str) {
        let visual = Rect::centered(
            target_rect.center().0,
            target_rect.center().1,
            target_rect.w,
            40.0,
        );
        let scale = self.press_scale(target);
        let hovered = self.hovered(target);
        let pressed = self.pressed(target);
        self.scaled(visual.center(), scale, |p| {
            p.shape(
                visual,
                theme::RADIUS_CARD,
                Corner::Round,
                theme::ACCENT_MAIN,
            );
            if pressed {
                p.shape(
                    visual,
                    theme::RADIUS_CARD,
                    Corner::Round,
                    Color::rgbaf(0.0, 0.0, 0.0, 0.18),
                );
            } else if hovered {
                p.shape(
                    visual,
                    theme::RADIUS_CARD,
                    Corner::Round,
                    Color::rgbaf(0.0, 0.0, 0.0, 0.08),
                );
            }
            p.text_centered(
                label,
                BODY_TEXT,
                theme::ICON_ON_ACCENT,
                visual.center().0,
                visual.y + 11.5,
            );
        });
    }

    /// Close icon button shared by panels (`44 x 44` target, `16 x 16` `Icon::Close`).
    pub(crate) fn close_icon_button(&mut self, target: Target, rect: Rect) {
        let hovered = self.hovered(target);
        let (cx, cy) = rect.center();
        if hovered {
            let bg = Rect::centered(cx, cy, 34.0, 34.0);
            self.rounded(bg, 11.0, theme::SURFACE_CONTROL);
        }
        let tint = if hovered {
            theme::TEXT_PRIMARY
        } else {
            theme::ICON_NEUTRAL
        };
        let scale = self.press_scale(target);
        self.scaled((cx, cy), scale, |p| {
            p.icon(Icon::Close, Rect::centered(cx, cy, 16.0, 16.0), Some(tint));
        });
    }

    /// `Blitz / Tooltip` (`Surface/Raised`, `Stroke/Panel`, `r=8`, `h=30`).
    fn tooltip(&mut self, view: &TooltipView) {
        let rect = view.rect;
        self.drop_shadow(rect, theme::RADIUS_WINDOW, 20.0, 0.35);
        self.card(
            rect,
            theme::RADIUS_WINDOW,
            theme::SURFACE_RAISED,
            theme::STROKE_PANEL,
            1.0,
        );
        let x = rect.x + 10.0;
        let top = rect.y + 7.0;
        let label_w = self.text(&view.label, LABEL, theme::TEXT_PRIMARY, x, top);
        if let Some(shortcut) = view.shortcut {
            self.text(
                shortcut,
                LABEL,
                theme::TEXT_SECONDARY,
                x + label_w + 8.0,
                top,
            );
        }
    }

    pub(crate) fn drop_shadow(&mut self, rect: Rect, radius: f32, feather: f32, alpha: f32) {
        let spread = feather + 10.0;
        self.list.shadow(Shadow {
            from: rect.child(0.0, 10.0, rect.w, rect.h),
            area: rect.child(
                -spread,
                -spread,
                rect.w + spread * 2.0,
                rect.h + spread * 2.0 + 10.0,
            ),
            radius,
            feather,
            color: Color::rgbaf(0.0, 0.0, 0.0, alpha),
        });
    }

    // --- Interaction helpers -------------------------------------------------------------------

    pub(crate) fn hovered(&self, target: Target) -> bool {
        self.ui.hovered == Some(target)
    }

    pub(crate) fn pressed(&self, target: Target) -> bool {
        self.ui.pressed == Some(target)
    }

    pub(crate) fn enabled(&self, target: Target) -> bool {
        self.scene.region(target).is_some_and(|r| r.enabled)
    }

    /// Run `draw` scaled around a point, for press feedback that leaves the hit area alone.
    pub(crate) fn scaled(&mut self, center: (f32, f32), scale: f32, draw: impl FnOnce(&mut Self)) {
        self.list.save();
        self.list.translate(center.0, center.1);
        self.list.scale(scale, scale);
        self.list.translate(-center.0, -center.1);
        draw(self);
        self.list.restore();
    }

    pub(crate) fn press_scale(&self, target: Target) -> f32 {
        if self.pressed(target) {
            self.ui.press.value(self.now)
        } else {
            1.0
        }
    }

    // --- Outlines ------------------------------------------------------------------------------

    /// Solid white keyboard focus ring (2 px, instant — no animation).
    fn focus_outline(&mut self) {
        let Some(target) = self
            .ui
            .focus
            .filter(|t| !t.is_field() && self.ui.focus_visible)
        else {
            return;
        };
        if let Some(region) = self.scene.region(target) {
            let all = region.rect.inset(1.0);
            let (rect, radius) = match target {
                Target::Tab(_) => {
                    let highlight = self.tab_highlight(region.rect);
                    (highlight.inset(-2.0), theme::RADIUS_ROW)
                }
                // Just inside the button.
                Target::Back
                | Target::Forward
                | Target::Reload
                | Target::Shield
                | Target::Ai
                | Target::Downloads
                | Target::Menu => {
                    let (cx, cy) = region.rect.center();
                    (Rect::centered(cx, cy, 30.0, 30.0), theme::RADIUS_ROW)
                }
                Target::NewTab => (self.scene.new_tab.inset(-2.0), 14.0),
                Target::Row(_) | Target::AiTabCheck(_) | Target::AiSuggestion(_) => {
                    (all, theme::RADIUS_ROW)
                }
                Target::Send => (all, 18.0),
                _ => (all, theme::RADIUS_CARD),
            };
            self.border(rect, radius, Corner::Round, theme::ACCENT_MAIN, 2.0);
        }
    }

    fn window_outline(&mut self) {
        let (w, h) = self.scene.size;
        let window = Rect::new(0.0, 0.0, w, h);
        self.border(
            window,
            theme::RADIUS_WINDOW,
            Corner::Round,
            theme::STROKE_WINDOW,
            1.0,
        );
    }

    /// Editable single-line text with optional inline completion ("Suggested ending").
    pub(crate) fn single_line_field(
        &mut self,
        target: Target,
        placeholder: &str,
        top: f32,
        caret_h: f32,
    ) {
        let (left, room, style) = self.scene.field_text(target);
        let field = self.ui.shown_field(target);
        let focused = self.ui.editing() == Some(target);
        let shown = field.display();
        if shown.is_empty() {
            self.text(placeholder, style, theme::TEXT_PLACEHOLDER, left, top);
        }

        let completion = self
            .scene
            .suggestions
            .as_ref()
            .filter(|s| s.anchor == target && field.selection().is_empty())
            .and_then(|s| s.inline_completion.clone());

        let line = self.ui.text.line(&shown, style);
        let caret = line.caret_x(field.caret() + field.preedit().len());
        let scroll = if focused {
            Ui::scroll_for(caret, room)
        } else {
            0.0
        };
        self.list.save();
        self.list
            .clip(Rect::new(left - 1.0, top - 6.0, room + 2.0, caret_h + 14.0));
        let selection = field.selection();
        if focused && !selection.is_empty() && field.preedit().is_empty() {
            let from = line.caret_x(selection.start);
            let to = line.caret_x(selection.end);
            let highlight = Rect::new(left + from - scroll, top - 1.0, to - from, caret_h + 1.0);
            self.rect(highlight, with_alpha(theme::ACCENT_MAIN, 0.25));
        }
        let text_w = self.text(&shown, style, theme::TEXT_PRIMARY, left - scroll, top);
        if let Some(ending) = completion
            && !ending.is_empty()
        {
            let ex = left - scroll + text_w;
            let ew = self.ui.text.width(&ending, style);
            let bg = Rect::new(ex, top - 1.0, ew, caret_h + 2.0);
            self.shape(bg, 3.0, Corner::Round, theme::STROKE_ADDRESS);
            self.text(&ending, style, theme::TEXT_PRIMARY, ex, top);
        }
        if !field.preedit().is_empty() {
            let from = line.caret_x(field.caret());
            let underline = Rect::new(left + from - scroll, top + caret_h, caret - from, 1.0);
            self.rect(underline, theme::ACCENT_MAIN);
        }
        if focused && self.ui.caret_visible(self.now) {
            let bar = Rect::new(left + caret - scroll, top - 1.0, 1.5, caret_h);
            self.rect(bar, theme::ACCENT_MAIN);
        }
        self.list.restore();
    }
}
