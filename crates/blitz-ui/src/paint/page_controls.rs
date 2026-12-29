//! Pop-ups of web pages.

use femtovg::{Color, Renderer};

use crate::geometry::{Corner, Rect};
use crate::paint::Painter;
use crate::scene::page_controls::{DialogView, MESSAGE_LINE};
use crate::scene::{BODY_TEXT, READING_TEXT, STATUS_TEXT, Target};
use crate::theme;

impl<R: Renderer> Painter<'_, R> {
    pub(crate) fn dialog(&mut self, view: &DialogView) {
        let page = view.page;
        self.canvas.save();
        self.canvas
            .intersect_scissor(page.x, page.y, page.w, page.h);
        // The page can't be used meanwhile.
        self.rect(page, Color::rgbaf(0.0, 0.0, 0.0, 0.45));
        self.drop_shadow(view.rect, theme::RADIUS_POPOVER, 30.0, 0.38);
        self.canvas.restore();
        self.card(
            view.rect,
            theme::RADIUS_POPOVER,
            theme::SURFACE_PANEL,
            theme::STROKE_PANEL,
            1.0,
        );
        let (x, top) = (view.message.x, view.message.y - 30.0);
        self.text(&view.heading, STATUS_TEXT, theme::TEXT_PRIMARY, x, top);
        self.dialog_message(view);
        if let Some(rect) = view.field {
            self.shape(
                rect,
                theme::RADIUS_ROW,
                Corner::Round,
                theme::SURFACE_TOOLBAR,
            );
            let (color, width) = if self.ui.editing() == Some(Target::DialogField) {
                (theme::ACCENT_MAIN, 2.0)
            } else {
                (theme::STROKE_SEARCH, 1.0)
            };
            self.border(rect, theme::RADIUS_ROW, Corner::Round, color, width);
            self.single_line_field(Target::DialogField, "", rect.y + 13.0, 18.0);
        }
        self.primary_button(Target::DialogOk, view.ok, "OK");
        if let Some(rect) = view.cancel {
            self.dialog_cancel(rect);
        }
    }

    /// The lines in view. A page's text never leaves its place.
    fn dialog_message(&mut self, view: &DialogView) {
        let area = view.message;
        let Some(dialog) = &self.ui.state.dialog else {
            return;
        };
        let first = (view.scroll / MESSAGE_LINE) as usize;
        let count = (area.h / MESSAGE_LINE).ceil() as usize + 1;
        let lines: Vec<String> = dialog
            .lines
            .iter()
            .skip(first)
            .take(count)
            .cloned()
            .collect();
        self.canvas.save();
        self.canvas
            .intersect_scissor(area.x, area.y, area.w, area.h);
        let top = area.y - view.scroll + first as f32 * MESSAGE_LINE;
        for (row, line) in lines.iter().enumerate() {
            let y = top + row as f32 * MESSAGE_LINE + 1.0;
            self.text(line, READING_TEXT, theme::TEXT_SECONDARY, area.x, y);
        }
        self.canvas.restore();
        if view.max_scroll > 0.0 {
            // Shows that there is more, and how far along this is.
            let length = (area.h * area.h / (area.h + view.max_scroll)).max(24.0);
            let along = view.scroll / view.max_scroll * (area.h - length);
            let thumb = Rect::new(area.right() + 9.0, area.y + along, 3.0, length);
            self.shape(thumb, 1.5, Corner::Round, theme::TEXT_MUTED);
        }
    }

    fn dialog_cancel(&mut self, rect: Rect) {
        let (cx, cy) = rect.center();
        let visual = Rect::centered(cx, cy, rect.w, 40.0);
        let fill = if self.hovered(Target::DialogCancel) {
            theme::STROKE_WINDOW
        } else {
            theme::SURFACE_CONTROL
        };
        let scale = self.press_scale(Target::DialogCancel);
        self.scaled((cx, cy), scale, |p| {
            p.shape(visual, theme::RADIUS_CARD, Corner::Round, fill);
            p.text_centered(
                "Cancel",
                BODY_TEXT,
                theme::TEXT_PRIMARY,
                cx,
                visual.y + 11.5,
            );
        });
    }
}
