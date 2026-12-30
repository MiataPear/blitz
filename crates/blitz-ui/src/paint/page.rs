//! New tab page, monochrome ASCII butterfly wallpaper, and page error view.

use femtovg::{Paint, Path, Renderer};

use crate::clock;
use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::model::{SHORTCUTS, host};
use crate::paint::{BODY_COLUMNS, BUTTERFLIES, BUTTERFLY, BUTTERFLY_COLUMNS, CELL, Painter};
use crate::scene::{HEADING_TEXT, LABEL, READING_TEXT, SEARCH_TEXT, StartPage, Target};
use crate::text::TextStyle;
use crate::theme;

impl<R: Renderer> Painter<'_, R> {
    pub(crate) fn page(&mut self) {
        let scene = self.scene;
        let page = scene.page;
        self.canvas.save();
        self.canvas
            .intersect_scissor(page.x, page.y, page.w, page.h);
        if let Some(start) = &scene.start {
            self.start_page(start);
        } else if let Some(err) = &scene.page_error {
            self.error_page(page, &err.host, &err.detail);
        } else if let (Some(view), Some(page)) = (&scene.expenses, &self.model.expenses) {
            self.expenses_page(view, page);
        } else if !self.model.engine_paints_page {
            self.page_placeholder(page);
        }
        self.page_cursors();
        self.page_pill();
        self.canvas.restore();
    }

    /// Shown for real pages until the engine paints them.
    fn page_placeholder(&mut self, page: Rect) {
        let url = self.model.active().map_or("", |tab| &tab.url);
        let (cx, cy) = page.center();
        self.static_butterfly(cx, cy - 110.0, theme::DECOR_BUTTERFLY);
        let name = self.ui.text.fit(host(url), HEADING_TEXT, page.w - 80.0);
        self.text_centered(&name, HEADING_TEXT, theme::TEXT_PRIMARY, cx, cy - 14.0);
        let detail = "The web engine isn’t connected yet, so this page can’t be shown.";
        self.text_centered(detail, READING_TEXT, theme::TEXT_SECONDARY, cx, cy + 30.0);
    }

    /// Figma screen: `6 When something goes wrong, page can't load`.
    fn error_page(&mut self, page: Rect, err_host: &str, detail: &str) {
        let (cx, cy) = page.center();
        let block_top = cy - 114.0;
        self.static_butterfly(cx, block_top, theme::ACCENT_MAIN);
        let title = format!("Can’t reach {err_host}");
        let fitted = self.ui.text.fit(&title, HEADING_TEXT, page.w - 80.0);
        self.text_centered(
            &fitted,
            HEADING_TEXT,
            theme::TEXT_PRIMARY,
            cx,
            block_top + 102.0,
        );
        self.text_centered(
            detail,
            READING_TEXT,
            theme::TEXT_SECONDARY,
            cx,
            block_top + 146.0,
        );
        if let Some(retry) = self.scene.retry_button {
            self.primary_button(Target::RetryPage, retry, "Try again");
        }
    }

    fn start_page(&mut self, start: &StartPage) {
        if self.ui.state.wallpaper {
            self.wallpaper();
        }
        self.clock(start.clock);

        let search = start.search;
        let focused = self.ui.editing() == Some(Target::Search);
        let (border, width) = if focused {
            (theme::ACCENT_MAIN, 2.0)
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
        if focused {
            self.icon(
                Icon::SearchSmall,
                search.child(25.0, 19.0, 18.0, 18.0),
                Some(theme::TEXT_SECONDARY),
            );
        } else {
            self.icon(
                Icon::Search,
                search.child(25.0, 19.0, 18.0, 18.0),
                Some(theme::TEXT_SECONDARY),
            );
        }
        self.single_line_field(
            Target::Search,
            self.model.search_engine.search_placeholder(),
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
                if !minimal {
                    let (fill, stroke) = if hovered {
                        (theme::SURFACE_CONTROL, theme::STROKE_SEARCH)
                    } else {
                        (theme::SURFACE_SEARCH, theme::SURFACE_CONTROL)
                    };
                    p.shape(tile, theme::RADIUS_SHORTCUT, Corner::Round, fill);
                    p.border(tile, theme::RADIUS_SHORTCUT, Corner::Round, stroke, 1.0);
                }
                p.icon(shortcut.icon, tile.child(16.0, 16.0, 28.0, 28.0), None);
            });
            let top = rect.y + if minimal { 55.0 } else { 71.0 };
            let color = if minimal && hovered {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_SHORTCUT
            };
            self.text_centered(shortcut.label, LABEL, color, rect.center().0, top);
        }
        self.wallpaper_controls(start.controls);
    }

    /// Figma component: `Blitz / Clock digit` (rendered from the cached per-minute texture).
    fn clock(&mut self, rect: Rect) {
        if let Some(cached) = &self.art.clock {
            let base_w = clock::width(&cached.time).max(1.0);
            let scale = rect.w / base_w;
            let w = (base_w + 4.0) * scale;
            let h = clock::HEIGHT * scale;
            let mut path = Path::new();
            path.rect(rect.x, rect.y, w, h);
            let paint =
                Paint::image(cached.image, rect.x, rect.y, w, h, 0.0, 1.0).with_anti_alias(false);
            self.canvas.fill_path(&path, &paint);
            return;
        }
        let time = self.model.clock.as_str();
        let scale = rect.w / clock::width(time).max(1.0);
        let style = TextStyle {
            size: clock::DIGIT_TEXT.size * scale,
            ..clock::DIGIT_TEXT
        };
        // Rows sit closer together than the font's own line height, so centre each in its row.
        let lift = (clock::ROW_HEIGHT * scale - style.line_height().round()) / 2.0;
        let mut x = rect.x;
        for digit in clock::digits(time) {
            for (row, letters) in digit.rows.iter().enumerate() {
                if !letters.is_empty() {
                    let top = (digit.top + row as f32 * clock::ROW_HEIGHT) * scale + lift;
                    let left = x + digit.left * scale;
                    self.text(letters, style, theme::TEXT_CLOCK, left, rect.y + top);
                }
            }
            x += digit.width * scale;
        }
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
            theme::RADIUS_WALLPAPER_CONTROLS,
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
        let color_for = |hovered| {
            if hovered {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_BOOKMARK
            }
        };
        let motion = if paused {
            "Play motion"
        } else {
            "Pause motion"
        };
        self.text(
            motion,
            LABEL,
            color_for(self.hovered(Target::ToggleMotion)),
            rect.x + 42.0,
            rect.y + 14.0,
        );
        self.rect(
            rect.child(144.0, 12.0, 1.0, 22.0),
            theme::STROKE_WALLPAPER_DIVIDER,
        );
        self.icon(Icon::Tune, rect.child(160.0, 13.0, 19.0, 19.0), None);
        self.text(
            "Edit",
            LABEL,
            color_for(self.hovered(Target::EditStartPage)),
            rect.x + 189.0,
            rect.y + 14.0,
        );
    }
}
