//! Painting for the browser chrome, matching the Figma frames for design 07.

use std::time::Instant;

use femtovg::{
    Canvas, Color, ImageFlags, ImageId, LineCap, Paint, Path, PixelFormat, RenderTarget, Renderer,
};

use crate::clock;
use crate::geometry::{Corner, Rect, rounded_rect};
use crate::icons::{Icon, IconSet};
use crate::model::{NEW_TAB_URL, SHORTCUTS, UiModel, display_url, host};
use crate::motion;
use crate::scene::{
    ADDRESS_TEXT, AiPanel, LABEL, MESSAGE_TEXT, PROMPT_TEXT, PopoverView, SEARCH_TEXT, SUGGESTIONS,
    Scene, StartPage, Target,
};
use crate::state::{PROMPT_LINE, PopoverKind, Ui, first_visible_line, line_of};
use crate::text::{Face, TextStyle};
use crate::theme::{self, with_alpha};

const CLOCK: TextStyle = TextStyle::new(Face::MonoSemiBold, clock::SIZE);
const PANEL_TITLE: TextStyle = TextStyle::new(Face::SemiBold, 18.0);
const AI_TITLE: TextStyle = TextStyle::new(Face::SemiBold, 17.0);
const HEADING: TextStyle = TextStyle::new(Face::Medium, 28.0);
const BODY: TextStyle = TextStyle::new(Face::Regular, 14.0);
const BODY_MEDIUM: TextStyle = TextStyle::new(Face::Medium, 14.0);
const NUMBER: TextStyle = TextStyle::new(Face::SemiBold, 14.0);
const CAPTION: TextStyle = TextStyle::new(Face::Regular, 13.0);
const STATUS: TextStyle = TextStyle::new(Face::SemiBold, 15.0);
const EYEBROW: TextStyle = TextStyle::new(Face::Mono, 11.0);
const CLOSE_GLYPH: TextStyle = TextStyle::new(Face::Regular, 21.0);
const PLUS_GLYPH: TextStyle = TextStyle::new(Face::Regular, 22.0);
const SEND_GLYPH: TextStyle = TextStyle::new(Face::Medium, 22.0);
const ARROW_GLYPH: TextStyle = TextStyle::new(Face::Regular, 18.0);

const BUTTERFLY: [&str; 12] = [
    ".::..                     ..::.",
    " :+*##*:.             .:*##*+: ",
    " .+%@@@%#+.   . .   .+#%@@@%+. ",
    "  *#%@@%#%#:  / \\  :#%#%@@%#*  ",
    "  .:##%#++*#:/   \\:#*++#%##:.  ",
    "    .+**+==+#| # |#+==+**+.    ",
    "    .-==++*#%| # |%#*++==-.    ",
    "   :#%###**+#| # |#+**###%#:   ",
    "  .+%@@%#**: | # | :**#%@@%+.  ",
    "   =#%%#**.  .   .  .**#%%#=   ",
    "   .**#*:             :*#**.   ",
    "    :+.                 .+:    ",
];
const BUTTERFLY_COLUMNS: f32 = 31.0;
/// Columns 13 to 18 are the body; the wings fold towards them.
const BODY_COLUMNS: (f32, f32) = (13.0, 18.0);
/// IBM Plex Mono advances 0.6 em per character, and Figma sets the art at 1.04 line height.
const CELL: (f32, f32) = (0.6, 1.04);

struct Butterfly {
    size: f32,
    /// Centre on the 1440 x 758 start page.
    center: (f32, f32),
    degrees: f32,
    opacity: f32,
}

const fn butterfly(size: f32, center: (f32, f32), degrees: f32, opacity: f32) -> Butterfly {
    Butterfly {
        size,
        center,
        degrees,
        opacity,
    }
}

/// Positions from the "ASCII wallpaper / still" layer (node 35:622).
const BUTTERFLIES: [Butterfly; 7] = [
    butterfly(18.3, (172.5, 198.6), -17.0, 0.93),
    butterfly(13.44, (1190.6, 157.2), 21.0, 0.85),
    butterfly(11.04, (1075.9, 676.7), -19.0, 0.62),
    butterfly(8.75, (220.5, 655.2), 15.0, 0.57),
    butterfly(6.25, (589.4, 78.8), 15.0, 0.24),
    butterfly(8.1, (1402.1, 446.7), -17.0, 0.30),
    butterfly(4.0, (95.4, 435.2), -14.0, 0.31),
];

/// The clock's art, rendered for one time at one scale.
#[derive(Debug)]
struct ClockImage {
    time: String,
    scale: f32,
    image: ImageId,
}

/// GPU resources that belong to one canvas: icons and pre-rendered new tab page art.
#[derive(Debug, Default)]
pub struct Artwork {
    icons: IconSet,
    butterflies: Vec<ImageId>,
    butterfly_scale: f32,
    clock: Option<ClockImage>,
}

impl Artwork {
    /// Free everything pre-rendered for the new tab page, for when it is not on screen.
    pub fn release_start_page<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        self.release_wallpaper(canvas);
        self.release_clock(canvas);
    }

    fn release_clock<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        if let Some(clock) = self.clock.take() {
            canvas.delete_image(clock.image);
        }
    }

    /// Free pre-rendered wallpaper textures when the wallpaper is not showing.
    fn release_wallpaper<R: Renderer>(&mut self, canvas: &mut Canvas<R>) {
        if !self.butterflies.is_empty() {
            for image in self.butterflies.drain(..) {
                canvas.delete_image(image);
            }
            self.butterfly_scale = 0.0;
        }
    }

    /// Render each butterfly once, upright, capped at 3x to minimize GPU texture VRAM.
    ///
    /// Rotated text has to be filled glyph by glyph (about 1,400 paths for the whole wallpaper),
    /// so animating textures instead keeps a wallpaper frame down to 21 textured quads.
    fn prepare<R: Renderer>(&mut self, canvas: &mut Canvas<R>, ui: &mut Ui, scale: f32) {
        let scale = (scale * 1.5).min(3.0);
        if self.butterflies.len() == BUTTERFLIES.len()
            && self.butterfly_scale.to_bits() == scale.to_bits()
        {
            return;
        }
        self.release_wallpaper(canvas);
        self.butterfly_scale = scale;
        for art in &BUTTERFLIES {
            let size = (
                BUTTERFLY_COLUMNS * CELL.0 * art.size,
                BUTTERFLY.len() as f32 * CELL.1 * art.size,
            );
            let style = TextStyle::new(Face::Mono, art.size);
            let image = render_image(canvas, size, scale, |canvas| {
                draw_art(canvas, ui, &BUTTERFLY, style, theme::WALLPAPER, (0.0, 0.0));
            });
            // Without the texture the wallpaper is simply absent.
            let Some(image) = image else {
                return;
            };
            self.butterflies.push(image);
        }
    }

    /// Render the clock once per minute. Drawing it directly takes about 600 glyphs per frame.
    fn prepare_clock<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        ui: &mut Ui,
        time: &str,
        scale: f32,
    ) {
        if self
            .clock
            .as_ref()
            .is_some_and(|c| c.time == time && c.scale.to_bits() == scale.to_bits())
        {
            return;
        }
        self.release_clock(canvas);
        if clock::width(time) <= 0.0 {
            return;
        }
        let size = (clock::width(time) + clock::OVERHANG, clock::HEIGHT);
        let image = render_image(canvas, size, scale, |canvas| {
            let mut x = 0.0;
            for glyph in time.chars().filter_map(clock::glyph) {
                let origin = (x + glyph.offset.0, glyph.offset.1);
                draw_art(canvas, ui, &glyph.rows, CLOCK, theme::TEXT_CLOCK, origin);
                x += glyph.advance;
            }
        });
        self.clock = image.map(|image| ClockImage {
            time: time.to_string(),
            scale,
            image,
        });
    }
}

/// Draw into a new transparent texture of `size` logical pixels.
fn render_image<R: Renderer>(
    canvas: &mut Canvas<R>,
    size: (f32, f32),
    scale: f32,
    draw: impl FnOnce(&mut Canvas<R>),
) -> Option<ImageId> {
    let width = (size.0 * scale).ceil() as usize;
    let height = (size.1 * scale).ceil() as usize;
    let flags = ImageFlags::FLIP_Y | ImageFlags::PREMULTIPLIED;
    let image = canvas
        .create_image_empty(width, height, PixelFormat::Rgba8, flags)
        .ok()?;
    canvas.save();
    canvas.reset();
    canvas.set_render_target(RenderTarget::Image(image));
    let clear = Color::rgbaf(0.0, 0.0, 0.0, 0.0);
    canvas.clear_rect(0, 0, width as u32, height as u32, clear);
    canvas.scale(scale, scale);
    draw(canvas);
    canvas.set_render_target(RenderTarget::Screen);
    canvas.restore();
    Some(image)
}

/// Draw rows of character art with their top-left corner at `origin`.
fn draw_art<R: Renderer>(
    canvas: &mut Canvas<R>,
    ui: &mut Ui,
    rows: &[&str],
    style: TextStyle,
    color: Color,
    origin: (f32, f32),
) {
    let pitch = style.size * CELL.1;
    let offset = (pitch - style.line_height()) / 2.0;
    for (row, line) in rows.iter().enumerate() {
        let top = origin.1 + row as f32 * pitch + offset;
        ui.text.draw(canvas, line, style, color, origin.0, top);
    }
}

impl Ui {
    /// Paint a frame to the default screen render target.
    pub fn paint<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        artwork: &mut Artwork,
        model: &UiModel,
        scale: f32,
        now: Instant,
    ) {
        self.paint_to(canvas, artwork, model, scale, now, RenderTarget::Screen);
    }

    /// Paint a frame into an explicit [`RenderTarget`] (e.g. an offscreen chrome texture
    /// composited over a live Servo web page).
    pub fn paint_to<R: Renderer>(
        &mut self,
        canvas: &mut Canvas<R>,
        artwork: &mut Artwork,
        model: &UiModel,
        scale: f32,
        now: Instant,
        target: RenderTarget,
    ) {
        self.advance_wallpaper(now);
        if !self.popover_motion.is_active(now) {
            self.closing = None;
        }
        if self.scene.start.is_some() && self.state.wallpaper {
            artwork.prepare(canvas, self, scale);
        } else {
            // Reclaim ~6-10 MiB of wallpaper GPU textures whenever browsing a web page.
            artwork.release_wallpaper(canvas);
        }
        if self.scene.start.is_some() {
            artwork.prepare_clock(canvas, self, &model.clock, scale);
        } else {
            artwork.release_clock(canvas);
        }

        canvas.set_render_target(target);
        let (width, height) = (canvas.width(), canvas.height());
        canvas.reset();
        // When a live web engine renders `Scene::page` beneath us into a separate target,
        // clear the chrome layer to transparent so web pixels show through cleanly.
        let clear = if model.engine_paints_page && !model.on_new_tab_page() {
            Color::rgba(0, 0, 0, 0)
        } else {
            theme::SURFACE_PAGE
        };
        canvas.clear_rect(0, 0, width, height, clear);
        canvas.scale(scale, scale);

        let scene = std::mem::take(&mut self.scene);
        Painter {
            canvas,
            art: artwork,
            ui: self,
            model,
            scene: &scene,
            now,
        }
        .frame();
        self.scene = scene;
    }
}

struct Painter<'a, R: Renderer> {
    canvas: &'a mut Canvas<R>,
    art: &'a Artwork,
    ui: &'a mut Ui,
    model: &'a UiModel,
    scene: &'a Scene,
    now: Instant,
}

impl<R: Renderer> Painter<'_, R> {
    fn frame(&mut self) {
        self.page();
        self.tab_strip();
        self.toolbar();
        self.bookmarks();
        if let Some(panel) = &self.scene.ai {
            self.ai_panel(panel);
        }
        if let Some(popover) = &self.scene.popover {
            self.popover(popover);
        } else if let Some(popover) = self.ui.closing.take() {
            self.popover(&popover);
            self.ui.closing = Some(popover);
        }
        self.focus_outline();
        if !self.model.maximized {
            self.window_outline();
        }
    }

    // --- Primitives ----------------------------------------------------------------------------

    fn rect(&mut self, rect: Rect, color: Color) {
        let mut path = Path::new();
        path.rect(rect.x, rect.y, rect.w, rect.h);
        self.canvas.fill_path(&path, &Paint::color(color));
    }

    fn shape(&mut self, rect: Rect, radius: f32, corner: Corner, fill: Color) {
        let path = rounded_rect(rect, radius, corner);
        self.canvas.fill_path(&path, &Paint::color(fill));
    }

    /// A border drawn inside the edge, like Figma's inside strokes.
    fn border(&mut self, rect: Rect, radius: f32, corner: Corner, color: Color, width: f32) {
        let half = width / 2.0;
        let path = rounded_rect(rect.inset(half), radius - half, corner);
        let paint = Paint::color(color).with_line_width(width);
        self.canvas.stroke_path(&path, &paint);
    }

    /// A control's background, with smoothed corners.
    fn rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        self.shape(rect, radius, Corner::Smooth, color);
    }

    fn bordered(&mut self, rect: Rect, radius: f32, fill: Color, border: Color, width: f32) {
        self.shape(rect, radius, Corner::Smooth, fill);
        self.border(rect, radius, Corner::Smooth, border, width);
    }

    /// A card or panel, with circular corners.
    fn card(&mut self, rect: Rect, radius: f32, fill: Color, border: Color, width: f32) {
        self.shape(rect, radius, Corner::Round, fill);
        self.border(rect, radius, Corner::Round, border, width);
    }

    fn outline(&mut self, rect: Rect, radius: f32, color: Color, width: f32) {
        self.border(rect, radius, Corner::Smooth, color, width);
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        let mut path = Path::new();
        path.circle(cx, cy, r);
        self.canvas.fill_path(&path, &Paint::color(color));
    }

    fn line(&mut self, points: [(f32, f32); 2], width: f32, color: Color) {
        let mut path = Path::new();
        path.move_to(points[0].0, points[0].1);
        path.line_to(points[1].0, points[1].1);
        let paint = Paint::color(color)
            .with_line_width(width)
            .with_line_cap(LineCap::Butt);
        self.canvas.stroke_path(&path, &paint);
    }

    fn cross(&mut self, cx: f32, cy: f32, half: f32, width: f32, color: Color) {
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

    fn text(&mut self, text: &str, style: TextStyle, color: Color, x: f32, top: f32) -> f32 {
        self.ui.text.draw(self.canvas, text, style, color, x, top)
    }

    fn text_centered(&mut self, text: &str, style: TextStyle, color: Color, cx: f32, top: f32) {
        let width = self.ui.text.width(text, style);
        self.text(text, style, color, cx - width / 2.0, top);
    }

    fn icon(&mut self, icon: Icon, rect: Rect, tint: Option<Color>) {
        self.art.icons.draw(self.canvas, icon, rect, tint);
    }

    /// The globe is exported without its padding, so it is inset inside the 16 px icon box.
    fn site_icon(&mut self, icon: Icon, x: f32, y: f32) {
        let rect = match icon {
            Icon::Web => Rect::new(x, y, 16.0, 16.0).inset(0.733),
            Icon::Folder => Rect::new(x - 2.0 + 1.125, y - 1.0 + 3.15, 15.75, 11.7),
            _ => Rect::new(x, y, 16.0, 16.0),
        };
        self.icon(icon, rect, None);
    }

    fn sparkle(&mut self, x: f32, y: f32, tint: Option<Color>) {
        let main = Rect::new(x + 1.833, y + 3.667, 15.583, 16.5);
        self.icon(Icon::SparkleMain, main, tint);
        let small = Rect::new(x + 15.583, y + 0.917, 5.5, 5.5);
        self.icon(Icon::SparkleSecondary, small, tint);
    }

    fn hovered(&self, target: Target) -> bool {
        self.ui.hovered == Some(target)
    }

    fn pressed(&self, target: Target) -> bool {
        self.ui.pressed == Some(target)
    }

    fn enabled(&self, target: Target) -> bool {
        self.scene.region(target).is_some_and(|r| r.enabled)
    }

    /// Run `draw` scaled around a point, for press feedback that leaves the hit area alone.
    fn scaled(&mut self, center: (f32, f32), scale: f32, draw: impl FnOnce(&mut Self)) {
        self.canvas.save();
        self.canvas.translate(center.0, center.1);
        self.canvas.scale(scale, scale);
        self.canvas.translate(-center.0, -center.1);
        draw(self);
        self.canvas.restore();
    }

    fn press_scale(&self, target: Target) -> f32 {
        if self.pressed(target) {
            self.ui.press.value(self.now)
        } else {
            1.0
        }
    }

    // --- Title bar -----------------------------------------------------------------------------

    fn tab_strip(&mut self) {
        let scene = self.scene;
        self.rect(scene.title_bar, theme::SURFACE_TABS);

        self.canvas.save();
        let clip = scene.tab_clip;
        self.canvas
            .intersect_scissor(clip.x, clip.y, clip.w, clip.h);
        for tab in &scene.tabs {
            let target = Target::Tab(tab.id);
            let hovered = self.hovered(target) || self.hovered(Target::CloseTab(tab.id));
            if tab.selected {
                self.selected_tab(tab.rect);
            } else if hovered {
                let hover = Rect::new(tab.rect.x, tab.rect.y, tab.rect.w, tab.rect.h - 6.0);
                self.rounded(hover, 12.0, theme::SURFACE_NEW_TAB);
            }
            if tab.separator {
                let rect = Rect::new(tab.rect.x - 3.0, 17.0, 1.0, 19.0);
                self.rect(rect, theme::SURFACE_CONTROL);
            }
            let icon_x = if tab.selected { 14.0 } else { 12.0 };
            self.site_icon(tab.icon, tab.rect.x + icon_x, tab.rect.y + 12.0);
            let color = if tab.selected {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_SECONDARY
            };
            self.text(
                &tab.title,
                LABEL,
                color,
                tab.rect.x + 36.0,
                tab.rect.y + 12.0,
            );
            if let Some(close) = tab.close {
                let (cx, cy) = (close.x + 18.0, tab.rect.y + 20.5);
                if self.hovered(Target::CloseTab(tab.id)) {
                    let circle = Rect::centered(cx, cy, 22.0, 22.0);
                    self.rounded(circle, 9.0, theme::STROKE_ADDRESS);
                }
                self.cross(cx, cy, 3.9, 0.9, theme::ICON_WINDOW);
            }
        }
        self.canvas.restore();

        let button = scene.new_tab;
        let color = if self.hovered(Target::NewTab) {
            theme::SURFACE_CONTROL
        } else {
            theme::SURFACE_NEW_TAB
        };
        let scale = self.press_scale(Target::NewTab);
        self.scaled(button.center(), scale, |p| {
            p.rounded(button, 13.0, color);
            p.text(
                "+",
                PLUS_GLYPH,
                theme::TEXT_PRIMARY,
                button.x + 8.0,
                button.y + 1.0,
            );
        });
        self.window_buttons();
    }

    /// The selected tab's angled shoulders (node 35:783), stretched only along the flat top.
    fn selected_tab(&mut self, rect: Rect) {
        let x = rect.x - 10.0;
        let y = rect.y;
        // Offset of the right shoulder from its position on the 227 px wide original.
        let r = x + rect.w + 20.0 - 227.0;
        let mut path = Path::new();
        path.move_to(x, y + 41.0);
        path.bezier_to(x + 5.0, y + 41.0, x + 7.0, y + 39.0, x + 9.0, y + 33.0);
        path.line_to(x + 17.0, y + 8.0);
        path.bezier_to(x + 19.0, y + 2.0, x + 22.0, y, x + 29.0, y);
        path.line_to(r + 198.0, y);
        path.bezier_to(r + 205.0, y, r + 208.0, y + 2.0, r + 210.0, y + 8.0);
        path.line_to(r + 218.0, y + 33.0);
        path.bezier_to(
            r + 220.0,
            y + 39.0,
            r + 222.0,
            y + 41.0,
            r + 227.0,
            y + 41.0,
        );
        path.close();
        self.canvas
            .fill_path(&path, &Paint::color(theme::SURFACE_TOOLBAR));
    }

    fn window_buttons(&mut self) {
        if self.model.window_controls == crate::model::WindowControlsStyle::MacOs {
            self.mac_window_buttons();
            return;
        }
        for target in [Target::Minimize, Target::Maximize, Target::CloseWindow] {
            let Some(region) = self.scene.region(target) else {
                continue;
            };
            let rect = region.rect;
            if self.hovered(target) {
                let color = if target == Target::CloseWindow {
                    theme::WINDOW_CLOSE_HOVER
                } else {
                    theme::SURFACE_CONTROL
                };
                self.rect(rect, color);
            }
            let color = theme::ICON_WINDOW;
            match target {
                Target::Minimize => self.rect(rect.child(18.0, 24.0, 10.0, 1.0), color),
                Target::Maximize if self.model.maximized => {
                    self.outline(rect.child(18.0, 21.0, 8.0, 8.0), 1.5, color, 1.0);
                    self.line(
                        [
                            (rect.x + 20.0, rect.y + 19.5),
                            (rect.x + 28.5, rect.y + 19.5),
                        ],
                        1.0,
                        color,
                    );
                    self.line(
                        [
                            (rect.x + 28.5, rect.y + 19.0),
                            (rect.x + 28.5, rect.y + 27.0),
                        ],
                        1.0,
                        color,
                    );
                }
                Target::Maximize => {
                    self.outline(rect.child(18.0, 19.0, 10.0, 10.0), 1.5, color, 1.0);
                }
                _ => self.cross(rect.x + 23.0, rect.y + 24.0, 4.95, 1.0, color),
            }
        }
    }

    fn mac_window_buttons(&mut self) {
        let group_hovered = self.hovered(Target::CloseWindow)
            || self.hovered(Target::Minimize)
            || self.hovered(Target::Maximize);
        let unfocused = Color::rgba(0x3D, 0x3F, 0x47, 0xFF);
        let glyph_color = Color::rgba(0x1E, 0x1E, 0x22, 0xD8);

        for (target, active_color) in [
            (Target::CloseWindow, Color::rgba(0xFF, 0x5F, 0x57, 0xFF)),
            (Target::Minimize, Color::rgba(0xFE, 0xBC, 0x2E, 0xFF)),
            (Target::Maximize, Color::rgba(0x28, 0xC8, 0x40, 0xFF)),
        ] {
            let Some(region) = self.scene.region(target) else {
                continue;
            };
            let (cx, cy) = region.rect.center();
            let fill = if self.ui.window_focused || group_hovered {
                active_color
            } else {
                unfocused
            };
            self.circle(cx, cy, 6.0, fill);
            if group_hovered {
                match target {
                    Target::CloseWindow => self.cross(cx, cy, 2.6, 1.25, glyph_color),
                    Target::Minimize => {
                        self.line([(cx - 3.2, cy), (cx + 3.2, cy)], 1.25, glyph_color);
                    }
                    Target::Maximize => {
                        self.line([(cx - 3.0, cy), (cx + 3.0, cy)], 1.25, glyph_color);
                        self.line([(cx, cy - 3.0), (cx, cy + 3.0)], 1.25, glyph_color);
                    }
                    _ => {}
                }
            }
        }
    }

    // --- Toolbar -------------------------------------------------------------------------------

    fn toolbar(&mut self) {
        let bar = self.scene.toolbar;
        self.rect(bar, theme::SURFACE_TOOLBAR);

        let pill = bar.child(14.0, 9.0, 88.0, 38.0);
        self.rounded(pill, theme::RADIUS_CONTROL, theme::SURFACE_CONTROL);
        for (target, x) in [(Target::Back, 0.0), (Target::Forward, 44.0)] {
            if self.hovered(target) {
                let color = if self.pressed(target) {
                    theme::STROKE_SEARCH
                } else {
                    theme::STROKE_ADDRESS
                };
                self.canvas.save();
                self.canvas
                    .intersect_scissor(pill.x + x, pill.y, 44.0, 38.0);
                self.rounded(pill, theme::RADIUS_CONTROL, color);
                self.canvas.restore();
            }
        }
        for (target, icon, x) in [
            (Target::Back, Icon::Back, 12.0),
            (Target::Forward, Icon::Forward, 56.0),
        ] {
            let tint = (!self.enabled(target)).then(|| with_alpha(theme::TEXT_SECONDARY, 0.4));
            let rect = pill.child(x, 9.0, 20.0, 20.0);
            let scale = self.press_scale(target);
            self.scaled(rect.center(), scale, |p| p.icon(icon, rect, tint));
        }
        self.rect(
            pill.child(43.0, 10.0, 1.0, 18.0),
            theme::STROKE_NAV_SEPARATOR,
        );

        self.toolbar_button(Target::Reload, true, |p, r| {
            let tint = (!p.enabled(Target::Reload)).then(|| with_alpha(theme::TEXT_SECONDARY, 0.4));
            let icon_rect = r.child(9.0, 9.0, 20.0, 20.0);
            let spin = if p.ui.reload_motion.is_active(p.now) {
                p.ui.reload_motion.value(p.now) * std::f32::consts::TAU
            } else {
                0.0
            };
            if spin > 0.0 {
                let (cx, cy) = icon_rect.center();
                p.canvas.save();
                p.canvas.translate(cx, cy);
                p.canvas.rotate(spin);
                p.canvas.translate(-cx, -cy);
                p.icon(Icon::Reload, icon_rect, tint);
                p.canvas.restore();
            } else {
                p.icon(Icon::Reload, icon_rect, tint);
            }
        });

        self.address();

        let paused = self.ui.state.blocking_paused;
        self.toolbar_button(Target::Shield, false, |p, r| {
            if paused {
                p.rounded(
                    Rect::centered(r.center().0, r.center().1, 38.0, 36.0),
                    12.0,
                    theme::SURFACE_SHIELD_PAUSED,
                );
                p.canvas.save();
                p.canvas.set_global_alpha(0.4);
            }
            p.icon(Icon::Shield, r.child(10.05, 8.55, 17.9, 20.9), None);
            if paused {
                p.canvas.restore();
                let badge = r.child(23.0, 21.0, 10.0, 10.0);
                let (cx, cy) = badge.center();
                p.circle(cx, cy, 5.0, theme::SURFACE_TOOLBAR);
                p.circle(cx, cy, 4.0, theme::STATUS_PAUSED);
            }
        });
        self.toolbar_button(Target::Ai, false, |p, r| {
            p.sparkle(r.x + 8.0, r.y + 8.0, None);
        });
        self.toolbar_button(Target::Downloads, false, |p, r| {
            p.icon(Icon::Download, r.child(9.0, 9.0, 20.0, 20.0), None);
        });
        self.toolbar_button(Target::Menu, false, |p, r| {
            let (cx, cy) = r.center();
            for offset in [-7.0, 0.0, 7.0] {
                p.circle(cx + offset, cy, 1.5, theme::ICON_NEUTRAL);
            }
        });
    }

    fn toolbar_button(
        &mut self,
        target: Target,
        always_filled: bool,
        draw: impl FnOnce(&mut Self, Rect),
    ) {
        let Some(region) = self.scene.region(target) else {
            return;
        };
        let (cx, cy) = region.rect.center();
        let rect = Rect::centered(cx, cy, 38.0, 38.0);
        let fill = if self.pressed(target) && self.hovered(target) {
            Some(theme::STROKE_ADDRESS)
        } else if self.hovered(target) || always_filled {
            Some(theme::SURFACE_CONTROL)
        } else {
            None
        };
        let scale = self.press_scale(target);
        self.scaled((cx, cy), scale, |p| {
            if let Some(fill) = fill {
                p.rounded(rect, theme::RADIUS_CONTROL, fill);
            }
            draw(p, rect);
        });
    }

    fn address(&mut self) {
        let rect = self.scene.address;
        let focused = self.ui.focus == Some(Target::Address);
        let (border, width) = if focused {
            (theme::ACCENT, 2.0)
        } else if self.hovered(Target::Address) {
            (theme::STROKE_WINDOW, 1.0)
        } else {
            (theme::STROKE_ADDRESS, 1.0)
        };
        self.bordered(
            rect,
            theme::RADIUS_ADDRESS,
            theme::SURFACE_ADDRESS,
            border,
            width,
        );

        if focused {
            self.single_line_field(
                Target::Address,
                "Search or enter address",
                rect.y + 11.0,
                18.0,
            );
        } else {
            let url = self.model.active().map_or(NEW_TAB_URL, |tab| &tab.url);
            let label = self
                .ui
                .text
                .fit(display_url(url), ADDRESS_TEXT, rect.w - 100.0);
            let cx = rect.center().0;
            self.text_centered(&label, ADDRESS_TEXT, theme::TEXT_ADDRESS, cx, rect.y + 11.0);
        }

        let star = rect.child(rect.w - 34.0, 10.0, 20.0, 20.0);
        let saved = self.scene.region(Target::Star).and_then(|r| r.selected) == Some(true);
        let tint = if saved {
            Some(theme::ACCENT)
        } else if self.hovered(Target::Star) {
            Some(theme::TEXT_PRIMARY)
        } else {
            None
        };
        let scale = self.press_scale(Target::Star);
        self.scaled(star.center(), scale, |p| p.icon(Icon::Star, star, tint));
    }

    /// Editable text with selection, caret, and horizontal scrolling.
    fn single_line_field(&mut self, target: Target, placeholder: &str, top: f32, caret_h: f32) {
        let (left, room, style) = self.scene.field_text(target);
        let field = self.ui.field(target).clone();
        let focused = self.ui.focus == Some(target);
        let shown = field.display();
        if shown.is_empty() {
            self.text(placeholder, style, theme::TEXT_SEARCH, left, top);
        }

        let line = self.ui.text.line(&shown, style);
        let caret = line.caret_x(field.caret() + field.preedit().len());
        let scroll = if focused {
            Ui::scroll_for(caret, room)
        } else {
            0.0
        };
        self.canvas.save();
        self.canvas
            .intersect_scissor(left - 1.0, top - 6.0, room + 2.0, caret_h + 14.0);
        let selection = field.selection();
        if focused && !selection.is_empty() && field.preedit().is_empty() {
            let from = line.caret_x(selection.start);
            let to = line.caret_x(selection.end);
            let highlight = Rect::new(left + from - scroll, top - 1.0, to - from, caret_h + 1.0);
            self.rect(highlight, with_alpha(theme::ACCENT, 0.28));
        }
        self.text(&shown, style, theme::TEXT_PRIMARY, left - scroll, top);
        if !field.preedit().is_empty() {
            let from = line.caret_x(field.caret());
            let underline = Rect::new(left + from - scroll, top + caret_h, caret - from, 1.0);
            self.rect(underline, theme::ACCENT);
        }
        if focused && self.ui.caret_visible(self.now) {
            let bar = Rect::new(left + caret - scroll, top - 1.0, 1.5, caret_h);
            self.rect(bar, theme::ACCENT);
        }
        self.canvas.restore();
    }

    // --- Bookmarks -----------------------------------------------------------------------------

    fn bookmarks(&mut self) {
        let scene = self.scene;
        let Some(bar) = scene.bookmarks_bar else {
            return;
        };
        self.rect(bar, theme::SURFACE_TOOLBAR);
        if scene.bar_items.is_empty() {
            let hint = "Star a page to keep it here.";
            self.text(
                hint,
                CAPTION,
                theme::TEXT_SECONDARY,
                bar.x + 22.0,
                bar.y + 9.0,
            );
        }
        if let Some(x) = scene.folder_divider {
            self.rect(
                Rect::new(x, bar.y + 8.0, 1.0, 18.0),
                theme::STROKE_BOOKMARK_DIVIDER,
            );
        }
        for item in &scene.bar_items {
            let rect = item.rect;
            if self.hovered(item.target) {
                let color = if self.pressed(item.target) {
                    theme::STROKE_ADDRESS
                } else {
                    theme::SURFACE_CONTROL
                };
                self.rounded(rect, 7.0, color);
            }
            self.site_icon(item.icon, rect.x + 6.0, rect.y + 7.0);
            self.text(
                &item.label,
                LABEL,
                theme::TEXT_BOOKMARK,
                rect.x + 30.0,
                rect.y + 7.0,
            );
        }
    }

    // --- Page ----------------------------------------------------------------------------------

    fn page(&mut self) {
        let scene = self.scene;
        let page = scene.page;
        self.canvas.save();
        self.canvas
            .intersect_scissor(page.x, page.y, page.w, page.h);
        if let Some(start) = &scene.start {
            self.start_page(start);
        } else if !self.model.engine_paints_page {
            self.page_placeholder(page);
        }
        self.canvas.restore();
    }

    /// Shown for real pages until the engine paints them.
    fn page_placeholder(&mut self, page: Rect) {
        let url = self.model.active().map_or("", |tab| &tab.url);
        let (cx, cy) = page.center();
        self.icon(Icon::Web, Rect::centered(cx, cy - 74.0, 44.0, 44.0), None);
        let name = self.ui.text.fit(host(url), HEADING, page.w - 80.0);
        self.text_centered(&name, HEADING, theme::TEXT_PRIMARY, cx, cy - 32.0);
        let detail = "The web engine isn’t connected yet, so this page can’t be shown.";
        self.text_centered(detail, BODY, theme::TEXT_SECONDARY, cx, cy + 14.0);
    }

    fn start_page(&mut self, start: &StartPage) {
        if self.ui.state.wallpaper {
            self.wallpaper();
        }
        let cx = self.scene.page.center().0;
        self.clock(cx, start.clock_top);

        let search = start.search;
        let focused = self.ui.focus == Some(Target::Search);
        let (border, width) = if focused {
            (theme::ACCENT, 2.0)
        } else if self.hovered(Target::Search) {
            (theme::STROKE_NAV_SEPARATOR, 1.0)
        } else {
            (theme::STROKE_SEARCH, 1.0)
        };
        self.bordered(
            search,
            theme::RADIUS_SEARCH,
            theme::SURFACE_SEARCH,
            border,
            width,
        );
        self.icon(Icon::Search, search.child(25.0, 19.0, 18.0, 18.0), None);
        self.single_line_field(
            Target::Search,
            "Search or enter address",
            search.y + 16.0,
            SEARCH_TEXT.line_height(),
        );

        let minimal = self.ui.state.minimal_shortcuts;
        for (index, (rect, shortcut)) in start.shortcuts.iter().zip(SHORTCUTS).enumerate() {
            let target = Target::Shortcut(index);
            let tile = rect.child(9.0, 0.0, 60.0, 60.0);
            let hovered = self.hovered(target);
            let scale = self.press_scale(target);
            self.scaled(tile.center(), scale, |p| {
                // Minimal shortcuts have no tile, even on hover.
                if !minimal {
                    let (fill, border) = if hovered {
                        (theme::SURFACE_CONTROL, theme::STROKE_SEARCH)
                    } else {
                        (theme::SURFACE_SEARCH, theme::SURFACE_CONTROL)
                    };
                    p.card(tile, tile.w / 2.0, fill, border, 1.0);
                }
                p.icon(shortcut.icon, tile.child(16.0, 16.0, 28.0, 28.0), None);
            });
            let top = rect.y + if minimal { 55.0 } else { 71.0 };
            let color = if hovered {
                theme::ACCENT
            } else {
                theme::TEXT_SHORTCUT
            };
            let color = if minimal { color } else { theme::TEXT_SHORTCUT };
            self.text_centered(shortcut.label, LABEL, color, rect.center().0, top);
        }
        self.wallpaper_controls(start.controls);
    }

    fn clock(&mut self, cx: f32, top: f32) {
        let Some(clock) = &self.art.clock else {
            return;
        };
        let (w, h) = (clock::width(&clock.time), clock::HEIGHT);
        // One texture pixel per screen pixel, or the small characters blur.
        let snap = |value: f32| (value * clock.scale).round() / clock.scale;
        let (x, y) = (snap(cx - w / 2.0), snap(top));
        let texture = |size: f32| (size * clock.scale).ceil() / clock.scale;
        let (w, h) = (texture(w + clock::OVERHANG), texture(h));
        let mut path = Path::new();
        path.rect(x, y, w, h);
        let paint = Paint::image(clock.image, x, y, w, h, 0.0, 1.0).with_anti_alias(false);
        self.canvas.fill_path(&path, &paint);
    }

    fn wallpaper(&mut self) {
        let page = self.scene.page;
        let time = self.ui.wallpaper_time;
        // Spread out on wide windows; on narrow ones keep the art centred and let it crop.
        let spread = (page.w / 1440.0).max(1.0);
        for (index, (art, image)) in BUTTERFLIES.iter().zip(&self.art.butterflies).enumerate() {
            let phase = time * (1.1 + index as f32 * 0.07);
            let fold = 1.0 - 0.16 * (1.0 - (phase * 2.0).cos());
            let drift = (phase * 0.5).sin() * art.size * 0.45;
            let width = BUTTERFLY_COLUMNS * CELL.0 * art.size;
            let height = BUTTERFLY.len() as f32 * CELL.1 * art.size;
            let cell = CELL.0 * art.size;
            let body_half = (BODY_COLUMNS.1 - BODY_COLUMNS.0) / 2.0 * cell;
            let wing = BODY_COLUMNS.0 * cell;
            let cx = page.center().0 + (art.center.0 - 720.0) * spread;
            let cy = page.y + art.center.1 * page.h / 758.0 + drift;

            self.canvas.save();
            self.canvas.translate(cx, cy);
            self.canvas.rotate(art.degrees.to_radians());
            let top = -height / 2.0;
            // Each strip samples the same texture, stretched so its inner edge meets the body.
            let mut strip = |x: f32, w: f32, image_x: f32, image_w: f32| {
                let mut path = Path::new();
                path.rect(x, top, w, height);
                let paint = Paint::image(*image, image_x, top, image_w, height, 0.0, art.opacity)
                    .with_anti_alias(false);
                self.canvas.fill_path(&path, &paint);
            };
            strip(-body_half, body_half * 2.0, -width / 2.0, width);
            strip(
                -body_half - wing * fold,
                wing * fold,
                -body_half - wing * fold,
                width * fold,
            );
            strip(
                body_half,
                wing * fold,
                body_half - BODY_COLUMNS.1 * cell * fold,
                width * fold,
            );
            self.canvas.restore();
        }
    }

    fn wallpaper_controls(&mut self, rect: Rect) {
        self.bordered(
            rect,
            21.0,
            theme::SURFACE_WALLPAPER_CONTROLS,
            theme::STROKE_WALLPAPER_CONTROLS,
            1.0,
        );
        let paused = self.ui.state.motion_paused || self.ui.state.reduced_motion;
        if paused {
            let mut path = Path::new();
            path.move_to(rect.x + 19.0, rect.y + 16.5);
            path.line_to(rect.x + 28.0, rect.y + 22.0);
            path.line_to(rect.x + 19.0, rect.y + 27.5);
            path.close();
            self.canvas
                .fill_path(&path, &Paint::color(theme::ICON_NEUTRAL));
        } else {
            for x in [18.0, 22.5] {
                self.rect(rect.child(x, 15.5, 1.5, 11.0), theme::ICON_NEUTRAL);
            }
        }
        let label = |hovered| {
            if hovered {
                theme::ACCENT
            } else {
                theme::TEXT_PRIMARY
            }
        };
        let color = label(self.hovered(Target::ToggleMotion));
        let motion = if paused {
            "Play motion"
        } else {
            "Pause motion"
        };
        self.text(motion, LABEL, color, rect.x + 42.0, rect.y + 14.0);
        self.rect(
            rect.child(144.0, 12.0, 1.0, 22.0),
            theme::STROKE_WALLPAPER_DIVIDER,
        );
        self.icon(Icon::Tune, rect.child(160.0, 13.0, 19.0, 19.0), None);
        let color = label(self.hovered(Target::EditStartPage));
        self.text("Edit", LABEL, color, rect.x + 189.0, rect.y + 14.0);
    }

    // --- AI panel ------------------------------------------------------------------------------

    fn ai_panel(&mut self, panel: &AiPanel) {
        let rect = panel.rect;
        self.rect(rect, theme::SURFACE_PANEL);
        self.rect(rect.child(0.0, 0.0, 1.0, rect.h), theme::STROKE_PANEL);

        let progress = self.ui.ai_motion.value(self.now);
        self.canvas.save();
        self.canvas
            .intersect_scissor(rect.x, rect.y, rect.w, rect.h);
        self.canvas.set_global_alpha(progress);
        self.canvas.translate((1.0 - progress) * 16.0, 0.0);

        self.sparkle(rect.x + 21.0, rect.y + 20.0, Some(theme::ACCENT));
        self.text(
            "Blitz AI",
            AI_TITLE,
            theme::TEXT_PRIMARY,
            rect.x + 54.0,
            rect.y + 20.0,
        );
        self.close_button(Target::CloseAi, rect.x + 342.0, rect.y + 16.0);
        self.rect(rect.child(20.0, 61.0, 340.0, 1.0), theme::STROKE_RULE);

        if self.ui.state.conversation.is_empty() {
            let (x, y) = (rect.x, rect.y);
            for (line, top) in [("What would you like", 119.0), ("to explore?", 153.0)] {
                self.text(line, HEADING, theme::TEXT_PRIMARY, x + 23.0, y + top);
            }
            let hint = "Add open tabs to give Blitz context.";
            self.text(hint, BODY, theme::TEXT_SECONDARY, x + 24.0, y + 207.0);
            for (index, (row, label)) in panel.suggestions.iter().zip(SUGGESTIONS).enumerate() {
                let hovered = self.hovered(Target::Suggestion(index));
                let fill = if hovered {
                    theme::SURFACE_CHIP
                } else {
                    theme::SURFACE_SEARCH
                };
                self.card(*row, 14.0, fill, theme::STROKE_SUGGESTION, 1.0);
                self.text(
                    label,
                    BODY_MEDIUM,
                    theme::TEXT_PRIMARY,
                    row.x + 15.0,
                    row.y + 13.0,
                );
                self.text(
                    "↗",
                    ARROW_GLYPH,
                    theme::TEXT_SECONDARY,
                    row.x + 305.0,
                    row.y + 10.0,
                );
            }
        } else {
            self.conversation(panel.conversation);
        }

        let shared = self.ui.text.fit(&panel.shared_label, CAPTION, 330.0);
        let top = rect.bottom() - 197.0;
        self.text(&shared, CAPTION, theme::TEXT_SECONDARY, rect.x + 23.0, top);
        self.composer(panel);
        self.canvas.restore();
    }

    fn composer(&mut self, panel: &AiPanel) {
        let rect = panel.composer;
        let focused = self.ui.focus == Some(Target::Prompt);
        let (border, width) = if focused {
            (theme::ACCENT, 2.0)
        } else {
            (theme::STROKE_COMPOSER, 1.0)
        };
        self.card(rect, 21.0, theme::SURFACE_COMPOSER, border, width);
        self.prompt(panel.prompt, focused);

        let fill = if self.hovered(Target::AddTab) {
            theme::STROKE_ADDRESS
        } else {
            theme::SURFACE_CHIP
        };
        let add = panel.add_tab;
        let scale = self.press_scale(Target::AddTab);
        self.scaled(add.center(), scale, |p| {
            p.shape(add, 13.0, Corner::Round, fill);
            p.text(
                "+  Add tab",
                BODY_MEDIUM,
                theme::TEXT_PRIMARY,
                add.x + 14.0,
                add.y + 9.0,
            );
        });

        let send = panel.send;
        let alpha = if self.enabled(Target::Send) || self.ui.state.prompt.text().is_empty() {
            1.0
        } else {
            0.5
        };
        let scale = self.press_scale(Target::Send);
        self.scaled(send.center(), scale, |p| {
            let (cx, cy) = send.center();
            p.circle(cx, cy, 19.0, with_alpha(theme::ACCENT, alpha));
            p.text(
                "↑",
                SEND_GLYPH,
                theme::SURFACE_PAGE,
                send.x + 8.5,
                send.y + 4.0,
            );
        });
    }

    fn prompt(&mut self, area: Rect, focused: bool) {
        let field = self.ui.state.prompt.clone();
        let shown = field.display();
        if shown.is_empty() {
            self.text(
                "Ask Blitz anything",
                PROMPT_TEXT,
                theme::TEXT_SECONDARY,
                area.x,
                area.y,
            );
        }
        let lines = self.ui.text.wrap(&shown, PROMPT_TEXT, area.w);
        let caret = field.caret() + field.preedit().len();
        let caret_line = line_of(&lines, caret);
        let selection = field.selection();
        for (row, range) in lines
            .iter()
            .skip(first_visible_line(caret_line))
            .take(3)
            .enumerate()
        {
            let index = first_visible_line(caret_line) + row;
            let top = area.y + row as f32 * PROMPT_LINE;
            let text = &shown[range.clone()];
            let line = self.ui.text.line(text, PROMPT_TEXT);
            let from = selection.start.clamp(range.start, range.end) - range.start;
            let to = selection.end.clamp(range.start, range.end) - range.start;
            if focused && from < to && field.preedit().is_empty() {
                let (from, to) = (line.caret_x(from), line.caret_x(to));
                let highlight = Rect::new(area.x + from, top - 1.0, to - from, PROMPT_LINE);
                self.rect(highlight, with_alpha(theme::ACCENT, 0.28));
            }
            self.text(text, PROMPT_TEXT, theme::TEXT_PRIMARY, area.x, top);
            if focused && index == caret_line && self.ui.caret_visible(self.now) {
                let x = area.x + line.caret_x(caret - range.start);
                self.rect(Rect::new(x, top, 1.5, 18.0), theme::ACCENT);
            }
        }
    }

    /// Messages, newest at the bottom. Older ones slide out of the top.
    fn conversation(&mut self, area: Rect) {
        const LINE: f32 = 20.0;
        const PAD: f32 = 12.0;
        self.canvas.save();
        self.canvas
            .intersect_scissor(area.x, area.y, area.w, area.h);
        let messages = self.ui.state.conversation.clone();
        let mut blocks = Vec::new();
        let mut total = 0.0;
        for message in messages.iter().rev() {
            let max = if message.from_user { 256.0 } else { area.w };
            let lines = self.ui.text.wrap(&message.text, MESSAGE_TEXT, max);
            let padding = if message.from_user { PAD * 2.0 } else { 0.0 };
            let height = lines.len() as f32 * LINE + padding;
            total += height + 16.0;
            blocks.push((message, lines, height));
            if total > area.h {
                break;
            }
        }
        // Short conversations start at the top of the panel.
        let mut bottom = area.y + total.min(area.h);
        for (message, lines, height) in blocks {
            let top = bottom - height;
            let mut widest = 0.0_f32;
            for line in &lines {
                let width = self
                    .ui
                    .text
                    .width(&message.text[line.clone()], MESSAGE_TEXT);
                widest = widest.max(width);
            }
            let (x, y, color) = if message.from_user {
                let bubble = Rect::new(
                    area.right() - widest - PAD * 2.0,
                    top,
                    widest + PAD * 2.0,
                    height,
                );
                self.rounded(bubble, 14.0, theme::SURFACE_CHIP);
                (bubble.x + PAD, top + PAD + 1.0, theme::TEXT_PRIMARY)
            } else {
                (area.x, top, theme::TEXT_SEARCH)
            };
            for (row, line) in lines.iter().enumerate() {
                let text = message.text[line.clone()].trim_end();
                self.text(text, MESSAGE_TEXT, color, x, y + row as f32 * LINE);
            }
            bottom = top - 16.0;
        }
        self.canvas.restore();
    }

    // --- Popovers ------------------------------------------------------------------------------

    /// The "×" shared by panels, with its glyph at the Figma offset.
    fn close_button(&mut self, target: Target, x: f32, y: f32) {
        let hovered = self.hovered(target);
        if hovered {
            let rect = Rect::new(x - 10.0, y - 3.0, 34.0, 34.0);
            self.rounded(rect, 11.0, theme::SURFACE_CONTROL);
        }
        let color = if hovered {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        self.text("×", CLOSE_GLYPH, color, x, y);
    }

    fn popover(&mut self, view: &PopoverView) {
        let progress = self.ui.popover_motion.value(self.now);
        let scale = motion::ENTER_SCALE + (1.0 - motion::ENTER_SCALE) * progress;
        self.canvas.save();
        self.canvas.set_global_alpha(progress);
        self.scaled(view.origin, scale, |p| {
            p.popover_shadow(view.rect);
            p.card(
                view.rect,
                theme::RADIUS_POPOVER,
                theme::SURFACE_POPOVER,
                theme::STROKE_POPOVER,
                1.0,
            );
            let rect = view.rect;
            let title = p.ui.text.fit(&view.title, PANEL_TITLE, rect.w - 90.0);
            p.text(
                &title,
                PANEL_TITLE,
                theme::TEXT_PRIMARY,
                rect.x + 22.0,
                rect.y + 20.0,
            );
            p.close_button(Target::ClosePopover, rect.right() - 38.0, rect.y + 16.0);
            if view.kind == PopoverKind::Shield {
                p.shield_panel(rect);
            } else {
                p.rows(view);
            }
        });
        self.canvas.restore();
    }

    /// 0 / 10 / 30 drop shadow at 38% black, drawn as one gradient quad.
    fn popover_shadow(&mut self, rect: Rect) {
        let spread = 40.0;
        let mut path = Path::new();
        path.rect(
            rect.x - spread,
            rect.y - spread,
            rect.w + spread * 2.0,
            rect.h + spread * 2.0 + 10.0,
        );
        let paint = Paint::box_gradient(
            rect.x,
            rect.y + 10.0,
            rect.w,
            rect.h,
            theme::RADIUS_POPOVER,
            30.0,
            Color::rgbaf(0.0, 0.0, 0.0, 0.38),
            Color::rgbaf(0.0, 0.0, 0.0, 0.0),
        );
        self.canvas.fill_path(&path, &paint);
    }

    fn switch(&mut self, rect: Rect, on: f32) {
        let track = mix(theme::SWITCH_TRACK_OFF, theme::STATUS_PROTECTED, on);
        self.rounded(rect, 13.0, track);
        let thumb = mix(theme::TEXT_PRIMARY, theme::SWITCH_THUMB_ON, on);
        // Scale the 44 x 25 design down for the smaller switches in lists.
        let unit = rect.h / 25.0;
        let x = rect.x + (12.5 + 19.0 * on) * unit;
        self.circle(x, rect.y + rect.h / 2.0, 9.5 * unit, thumb);
    }

    fn shield_panel(&mut self, rect: Rect) {
        let paused = self.ui.state.blocking_paused;
        let on = self.ui.switch_motion.value(self.now);
        let card = rect.child(16.0, 61.0, 332.0, 67.0);
        let fill = mix(
            theme::SURFACE_BLOCKING_PAUSED,
            theme::SURFACE_BLOCKING_ACTIVE,
            on,
        );
        self.shape(card, 14.0, Corner::Round, fill);
        let (label, color) = if paused {
            ("Blocking paused", theme::ACCENT)
        } else {
            ("Blocking active", theme::STATUS_PROTECTED)
        };
        self.text(label, STATUS, color, card.x + 15.0, card.y + 12.0);
        // Never claim protection the engine is not providing.
        let detail = if self.model.protection.connected {
            "All websites"
        } else {
            "Waiting for the web engine"
        };
        self.text(
            detail,
            CAPTION,
            theme::TEXT_STATUS_DETAIL,
            card.x + 15.0,
            card.y + 35.0,
        );
        self.switch(card.child(271.0, 21.0, 44.0, 25.0), on);

        self.text(
            "THIS SESSION",
            EYEBROW,
            theme::TEXT_SECONDARY,
            rect.x + 23.0,
            rect.y + 151.0,
        );
        let counts = [
            ("Ads blocked", self.model.protection.ads_blocked, 177.0),
            (
                "Trackers blocked",
                self.model.protection.trackers_blocked,
                205.0,
            ),
        ];
        for (label, count, top) in counts {
            self.text(
                label,
                BODY,
                theme::TEXT_PRIMARY,
                rect.x + 23.0,
                rect.y + top,
            );
            let count = count.to_string();
            let width = self.ui.text.width(&count, NUMBER);
            let x = rect.x + 339.0 - width;
            self.text(&count, NUMBER, theme::TEXT_PRIMARY, x, rect.y + top);
        }
    }

    fn rows(&mut self, view: &PopoverView) {
        if view.rows.is_empty() {
            let (x, y) = (view.rect.x + 23.0, view.rect.y + 66.0);
            self.text(view.empty, BODY, theme::TEXT_SECONDARY, x, y);
        }
        for (index, row) in view.rows.iter().enumerate() {
            let rect = row.rect;
            let target = Target::Row(index);
            if self.hovered(target) {
                let fill = if self.pressed(target) {
                    theme::STROKE_ADDRESS
                } else {
                    theme::SURFACE_CONTROL
                };
                self.rounded(rect, 12.0, fill);
            }
            let mut x = rect.x + 14.0;
            if let Some(icon) = row.icon {
                self.site_icon(icon, x, rect.y + 10.0);
                x += 24.0;
            }
            self.text(&row.label, LABEL, theme::TEXT_PRIMARY, x, rect.y + 10.0);
            if let Some(checked) = row.checked {
                let switch = Rect::new(rect.right() - 45.0, rect.y + 9.0, 31.7, 18.0);
                self.switch(switch, if checked { 1.0 } else { 0.0 });
            } else {
                let width = self.ui.text.width(row.detail, LABEL);
                let x = rect.right() - 14.0 - width;
                self.text(row.detail, LABEL, theme::TEXT_SECONDARY, x, rect.y + 10.0);
            }
        }
    }

    // --- Outlines ------------------------------------------------------------------------------

    /// Keyboard focus ring. Text fields draw their own.
    fn focus_outline(&mut self) {
        let Some(target) = self
            .ui
            .focus
            .filter(|t| !t.is_field() && self.ui.focus_visible)
        else {
            return;
        };
        if let Some(region) = self.scene.region(target) {
            let rect = region.rect.inset(1.0);
            self.outline(rect, 14.0, theme::ACCENT, 2.0);
        }
    }

    fn window_outline(&mut self) {
        let (w, h) = self.scene.size;
        let mut path = Path::new();
        path.rounded_rect(0.5, 0.5, w - 1.0, h - 1.0, theme::RADIUS_WINDOW - 0.5);
        self.canvas
            .stroke_path(&path, &Paint::color(theme::STROKE_WINDOW));
    }
}

fn mix(from: Color, to: Color, t: f32) -> Color {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Color::rgbaf(
        lerp(from.r, to.r),
        lerp(from.g, to.g),
        lerp(from.b, to.b),
        lerp(from.a, to.a),
    )
}
