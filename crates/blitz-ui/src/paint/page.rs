//! New tab page, monochrome ASCII butterfly wallpaper, and page error view.

use femtovg::Path;

use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::model::host;
use crate::motion;
use crate::paint::Painter;
use crate::paint::list::Ink;
use crate::scene::{
    BODY_TEXT, CLOCK_TEXT, HEADING_TEXT, LABEL, READING_TEXT, SEARCH_TEXT, ShortcutTile, StartPage,
    TILE, Target,
};
use crate::state::ShownTile;
use crate::text::{Face, TextStyle};
use crate::theme;

/// Height and width of the butterfly on pages that can't be shown.
const BUTTERFLY: f32 = 88.0;
/// The first letter of a shortcut without an icon.
const LETTER_TEXT: TextStyle = TextStyle::new(Face::Medium, 20.0);
/// Height of its capitals: 0.727 of the font size in Inter.
const LETTER_HEIGHT: f32 = 14.5;

impl Painter<'_> {
    pub(crate) fn page(&mut self) {
        let scene = self.scene;
        let page = scene.page;
        self.list.save();
        self.list.clip(page);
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
        self.list.restore();
    }

    /// Shown for real pages until the engine paints them.
    fn page_placeholder(&mut self, page: Rect) {
        let url = self.model.active().map_or("", |tab| &tab.url);
        let (cx, cy) = page.center();
        self.still_butterfly((cx, cy - 112.0, BUTTERFLY), theme::DECOR_BUTTERFLY);
        let name = self.ui.text.fit(host(url), HEADING_TEXT, page.w - 80.0);
        self.text_centered(&name, HEADING_TEXT, theme::TEXT_PRIMARY, cx, cy - 14.0);
        let waiting = "The web engine isn’t connected yet, so this page can’t be shown.";
        let detail = self.model.engine_problem.as_deref().unwrap_or(waiting);
        let detail = self.ui.text.fit(detail, READING_TEXT, page.w - 40.0);
        self.text_centered(&detail, READING_TEXT, theme::TEXT_SECONDARY, cx, cy + 30.0);
    }

    /// Figma screen: `6 When something goes wrong, page can't load`.
    fn error_page(&mut self, page: Rect, err_host: &str, detail: &str) {
        let (cx, cy) = page.center();
        let block_top = cy - 114.0;
        self.still_butterfly((cx, block_top - 2.0, BUTTERFLY), theme::ACCENT_MAIN);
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
        let (offset, tiles) = self.ui.shown_shortcuts(start, self.now);
        self.list.save();
        self.list.translate(0.0, offset);
        // Digits have no room above them in `start.clock`, but the font does.
        let top = start.clock.bottom() - CLOCK_TEXT.baseline();
        let time = self.model.clock.as_str();
        self.text(time, CLOCK_TEXT, theme::TEXT_CLOCK, start.clock.x, top);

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
                search.child(22.0, 16.0, 20.0, 20.0),
                Some(theme::TEXT_SECONDARY),
            );
        } else {
            self.icon(
                Icon::Search,
                search.child(22.0, 16.0, 20.0, 20.0),
                Some(theme::TEXT_SECONDARY),
            );
        }
        self.single_line_field(
            Target::Search,
            self.model.search_engine.search_placeholder(),
            search.y + (search.h - SEARCH_TEXT.line_height().round()) / 2.0,
            SEARCH_TEXT.line_height(),
        );

        self.list.restore();
        for shown in &tiles {
            self.shortcut(shown);
        }
        self.wallpaper_controls(start.controls);
    }

    fn shortcut(&mut self, shown: &ShownTile) {
        let minimal = self.ui.state.minimal_shortcuts;
        let ShortcutTile {
            target, rect, icon, ..
        } = shown.tile;
        let label = shown.tile.label.as_str();
        let tile = rect.child((rect.w - TILE) / 2.0, 0.0, TILE, TILE);
        let hovered = self.hovered(target);
        let appear = motion::ENTER_SCALE + (1.0 - motion::ENTER_SCALE) * shown.amount;
        let scale = self.press_scale(target) * appear;
        self.list.save();
        self.list.set_alpha(shown.amount);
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
            if let Some(icon) = icon {
                p.icon(icon, tile.child(13.0, 13.0, 22.0, 22.0), None);
            } else {
                let letter = label.chars().find(|c| c.is_alphanumeric()).unwrap_or('?');
                let letter: String = letter.to_uppercase().collect();
                let (cx, cy) = tile.center();
                let top = cy + LETTER_HEIGHT / 2.0 - LETTER_TEXT.baseline();
                p.text_centered(&letter, LETTER_TEXT, theme::TEXT_PRIMARY, cx, top);
            }
        });
        let top = rect.y + if minimal { 43.0 } else { 56.0 };
        let color = if minimal && hovered {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SHORTCUT
        };
        self.text_centered(label, BODY_TEXT, color, rect.center().0, top);
        self.list.restore();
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
            path.move_to(rect.x + 19.0, rect.y + 17.5);
            path.line_to(rect.x + 28.0, rect.y + 23.0);
            path.line_to(rect.x + 19.0, rect.y + 28.5);
            path.close();
            self.list.path(path, Ink::Fill(theme::ICON_NEUTRAL));
        } else {
            for x in [18.0, 22.5] {
                self.rect(rect.child(x, 17.0, 1.5, 12.0), theme::ICON_NEUTRAL);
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
