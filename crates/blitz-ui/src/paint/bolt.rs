//! Bolt's butterfly and the tasks its agents work on.

use femtovg::Color;

use crate::agent::{Agent, CursorStyle, Step, StepState, Task, TaskStatus};
use crate::butterfly::Mood;
use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::paint::cursors::{cursor_path, half_cursor_path};
use crate::paint::list::Ink;
use crate::paint::{CELL, Painter};
use crate::scene::{
    AiPanel, BODY_TEXT, CAPTION_TEXT, LABEL, MESSAGE_TEXT, MORE_BELOW, READING_LINE, READING_TEXT,
    Target, TaskView, TextBlock,
};
use crate::text::{Face, TextStyle};
use crate::theme::{self, mix, with_alpha};
use crate::wings::{Mark, portrait};

impl Painter<'_> {
    /// Draw the butterfly one character at a time, so characters can ripple as the wings fold.
    ///
    /// Only draws the one that is, or is not, part of the scrolling conversation.
    pub(crate) fn butterfly(&mut self, panel: &AiPanel, in_conversation: bool) {
        let shown = panel.butterfly;
        let Some(view) = shown.filter(|view| view.in_conversation == in_conversation) else {
            return;
        };
        let mood = self.ui.state.mood(panel.connected);
        let still = self.ui.state.reduced_motion;
        let time = if still { 0.0 } else { self.ui.bolt_time };
        let wings = self.ui.bolt_wings.unwrap_or_else(|| mood.still_wings());
        let place = (view.cx, view.top, view.size);
        self.butterfly_art(place, wings, theme::ACCENT_MAIN, |mark, distance| {
            let (glyph, glow) = if still && mood != Mood::Asking {
                (mark.glyph, 0.0)
            } else {
                mood.cell(mark.glyph, distance, time)
            };
            (if mark.on_wing { glyph } else { mark.glyph }, glow)
        });
    }

    /// A butterfly that doesn't move. `place` is its middle, its top, and its height and width.
    pub(crate) fn still_butterfly(&mut self, place: (f32, f32, f32), color: Color) {
        self.butterfly_art(place, 1.0, color, |mark, _| (mark.glyph, 0.0));
    }

    /// Draw a butterfly with wings this `open`. `ink` picks the character for a place in it, and
    /// how much that glows, from its distance to the middle.
    fn butterfly_art(
        &mut self,
        (cx, top, size): (f32, f32, f32),
        open: f32,
        color: Color,
        ink: impl Fn(&Mark, f32) -> (char, f32),
    ) {
        // Small characters show more of the wings; below this size they turn to mush.
        let letters = (size * 0.06).max(3.4);
        let style = TextStyle::new(Face::Mono, letters);
        let (cell_w, cell_h) = (CELL.0 * letters, CELL.1 * letters);
        // An odd number of columns puts the body in the middle.
        let columns = (size / cell_w / 2.0).round() * 2.0 - 1.0;
        let rows = (size / cell_h).round();
        let left = cx - columns / 2.0 * cell_w;
        let mut letter = [0_u8; 4];
        // The fill behind the characters, in a few shades so each is a single shape.
        let mut fills: [Vec<Rect>; 6] = std::array::from_fn(|_| Vec::new());
        let mut shown = Vec::new();
        let transform = *self.list.transform();

        for mark in portrait(columns as usize, rows as usize, open) {
            let (column, row) = (mark.column as f32, mark.row as f32);
            let (x, y) = (left + column * cell_w, top + row * cell_h);
            // Measured in the 31 columns the moods are made for.
            let distance = ((column + 0.5 - columns / 2.0) * cell_w)
                .hypot((row + 0.5 - rows / 2.0) * cell_h)
                * 31.0
                / size;
            let (glyph, glow) = ink(&mark, distance);
            let calm = mark.light.sqrt() * 0.85;
            let bright = (0.72 + 0.28 * mark.light - calm).max(0.0);
            let light = calm + bright * glow;
            let shade = (light * fills.len() as f32) as usize;
            if mark.solid {
                fills[shade.min(5)].push(Rect::new(x, y, cell_w, cell_h));
            }
            let glyph = glyph.encode_utf8(&mut letter);
            let glyph = self.ui.text.place(glyph, style, (x, y), &transform);
            shown.push((glyph, light));
        }
        for (shade, fill) in fills.into_iter().enumerate() {
            let light = (shade as f32 + 0.5) / 6.0;
            self.list
                .cells(fill, with_alpha(color, light * light * 0.6));
        }
        self.list.letters(shown, color);
    }

    /// Every task in the conversation. The caller has clipped to the conversation.
    pub(crate) fn tasks(&mut self, panel: &AiPanel) {
        let tasks = self.ui.state.tasks.clone();
        for (index, (view, task)) in panel.tasks.iter().zip(&tasks).enumerate() {
            self.task(index, view, task);
        }
    }

    fn task(&mut self, index: usize, view: &TaskView, task: &Task) {
        let paused = task.status() == TaskStatus::Paused;
        for (rect, agent) in view.agents.iter().zip(&task.agents) {
            self.agent_row(*rect, agent, paused);
        }
        if !task.steps.is_empty() {
            let card = view.card;
            self.card(
                card,
                theme::RADIUS_CARD,
                theme::SURFACE_PANEL,
                theme::STROKE_ADDRESS,
                1.0,
            );
            let top = card.y + 14.0;
            self.text("Steps", BODY_TEXT, theme::TEXT_PRIMARY, card.x + 16.0, top);
            let count = format!("{} of {}", task.steps_done(), task.steps.len());
            let left = card.right() - 16.0 - self.ui.text.width(&count, LABEL);
            self.text(&count, LABEL, theme::TEXT_SECONDARY, left, top);
            for (rect, step) in view.steps.iter().zip(&task.steps) {
                self.step_row(*rect, step, paused);
            }
        }
        for (file_index, (rect, file)) in view.files.iter().zip(&task.files).enumerate() {
            let hovered = self.hovered(Target::AiTaskFile(index, file_index));
            let fill = if hovered {
                theme::SURFACE_TOOLBAR
            } else {
                theme::SURFACE_PANEL
            };
            self.card(*rect, theme::RADIUS_CARD, fill, theme::STROKE_ADDRESS, 1.0);
            self.icon(Icon::Document, rect.child(16.0, 20.0, 16.0, 16.0), None);
            let open_w = self.ui.text.width("Open", LABEL);
            let name = self.ui.text.fit(&file.name, LABEL, rect.w - 88.0 - open_w);
            let x = rect.x + 44.0;
            self.text(&name, LABEL, theme::TEXT_PRIMARY, x, rect.y + 11.0);
            let detail = self
                .ui
                .text
                .fit(&file.detail, CAPTION_TEXT, rect.w - 88.0 - open_w);
            self.text(
                &detail,
                CAPTION_TEXT,
                theme::TEXT_SECONDARY,
                x,
                rect.y + 30.0,
            );
            let color = if hovered {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_SECONDARY
            };
            let left = rect.right() - 16.0 - open_w;
            self.text("Open", LABEL, color, left, rect.y + 20.0);
        }
        if let Some(result) = &view.result {
            self.text_block(result, MESSAGE_TEXT, theme::TEXT_PRIMARY, READING_LINE);
        }
    }

    fn agent_row(&mut self, rect: Rect, agent: &Agent, paused: bool) {
        self.agent_cursor(rect.x + 2.0, rect.y + 6.0, agent.cursor);
        let top = rect.y + 6.0;
        let x = rect.x + 24.0;
        let name = self.ui.text.fit(&agent.name, LABEL, rect.w * 0.5);
        let name_w = self.text(&name, LABEL, theme::TEXT_PRIMARY, x, top);
        let left = x + name_w.max(64.0) + 12.0;
        let activity = if paused { "Paused" } else { &agent.activity };
        let activity = self.ui.text.fit(activity, LABEL, rect.right() - left);
        self.text(&activity, LABEL, theme::TEXT_SECONDARY, left, top);
    }

    /// The agent's own pointer: solid, outlined, or half-filled, so agents differ without colour.
    fn agent_cursor(&mut self, x: f32, y: f32, style: CursorStyle) {
        let path = |ink| (cursor_path(x, y, 1.0), ink);
        let fill = Ink::Fill(theme::ACCENT_MAIN);
        let line = Ink::line(theme::ACCENT_MAIN, 1.3).round_corners();
        let shapes = match style {
            CursorStyle::Solid => vec![path(fill)],
            CursorStyle::Outlined => vec![path(line)],
            CursorStyle::Half => vec![(half_cursor_path(x, y, 1.0), fill), path(line)],
        };
        for (path, ink) in shapes {
            self.list.path(path, ink);
        }
    }

    fn step_row(&mut self, rect: Rect, step: &Step, paused: bool) {
        let icon = rect.child(0.0, 4.0, 16.0, 16.0);
        let (cx, cy) = icon.center();
        let mut color = theme::TEXT_PRIMARY;
        match step.state {
            StepState::Waiting => {
                color = theme::TEXT_MUTED;
                self.circle(cx, cy, 2.0, theme::TEXT_MUTED);
            }
            StepState::Running if paused => {
                for x in [cx - 3.0, cx + 1.0] {
                    let bar = Rect::new(x, cy - 4.0, 2.0, 8.0);
                    self.rect(bar, theme::TEXT_SECONDARY);
                }
            }
            StepState::Running if self.ui.state.reduced_motion => {
                self.circle(cx, cy, 4.0, theme::ACCENT_MAIN);
            }
            StepState::Running => {
                let angle = (self.ui.bolt_time * std::f32::consts::TAU) % std::f32::consts::TAU;
                self.icon_rotated(Icon::Loading, icon, angle, Some(theme::TEXT_PRIMARY));
            }
            StepState::Done => {
                self.icon(Icon::CheckSmall, icon, Some(theme::TEXT_SECONDARY));
            }
            StepState::Flagged => self.icon(Icon::Flag, icon, Some(theme::ACCENT_MAIN)),
        }
        let mut room = rect.w - 28.0;
        if paused && step.state == StepState::Running {
            let w = self.ui.text.width("Paused", LABEL);
            let left = rect.right() - w;
            self.text("Paused", LABEL, theme::TEXT_SECONDARY, left, rect.y + 5.0);
            room -= w + 8.0;
        }
        let label = self.ui.text.fit(&step.label, LABEL, room);
        self.text(&label, LABEL, color, rect.x + 28.0, rect.y + 5.0);
    }

    /// The question waiting for a click. Its white edge marks it as the person's move.
    pub(crate) fn approval_card(&mut self, panel: &AiPanel) {
        let Some(view) = &panel.approval else {
            return;
        };
        self.card(
            view.rect,
            theme::RADIUS_CARD,
            theme::SURFACE_PANEL,
            theme::ACCENT_MAIN,
            1.5,
        );
        let area = view.text;
        if !view.title_scrolls {
            self.text_block(&view.title, BODY_TEXT, theme::TEXT_PRIMARY, READING_LINE);
        }
        self.list.save();
        self.list.clip(area);
        if view.title_scrolls {
            self.lines_in(&view.title, BODY_TEXT, theme::TEXT_PRIMARY, area);
        }
        self.lines_in(&view.detail, READING_TEXT, theme::TEXT_SECONDARY, area);
        self.list.restore();
        if view.max_scroll > 0.0 {
            let track = Rect::new(area.right() + 6.0, area.y, 4.0, area.h);
            self.shape(track, 2.0, Corner::Round, theme::SURFACE_CONTROL);
            let length = (area.h * area.h / (area.h + view.max_scroll)).max(24.0);
            let along = view.scroll / view.max_scroll * (area.h - length);
            let thumb = Rect::new(track.x, area.y + along, track.w, length);
            self.shape(thumb, 2.0, Corner::Round, theme::TEXT_SECONDARY);
        }
        if let Some(at) = view.more_below {
            self.text(MORE_BELOW, CAPTION_TEXT, theme::TEXT_SECONDARY, at.x, at.y);
        }
        for (target, rect, label, primary) in [
            (
                Target::AiApprove(view.id),
                view.submit,
                view.confirm.as_str(),
                true,
            ),
            (Target::AiDecline(view.id), view.decline, "Not yet", false),
        ] {
            let (cx, cy) = rect.center();
            let visual = Rect::centered(cx, cy, rect.w, 36.0);
            let hovered = self.hovered(target);
            let (fill, color) = match (primary, hovered) {
                (true, false) => (theme::ACCENT_MAIN, theme::ICON_ON_ACCENT),
                (true, true) => (
                    mix(theme::ACCENT_MAIN, Color::black(), 0.08),
                    theme::ICON_ON_ACCENT,
                ),
                (false, false) => (theme::SURFACE_CONTROL, theme::TEXT_PRIMARY),
                (false, true) => (theme::STROKE_WINDOW, theme::TEXT_PRIMARY),
            };
            let scale = self.press_scale(target);
            self.scaled((cx, cy), scale, |p| {
                p.shape(visual, theme::RADIUS_ROW, Corner::Round, fill);
                p.text_centered(label, BODY_TEXT, color, cx, visual.y + 9.0);
            });
        }
    }

    /// Draw only the lines of a block that show in `area`, as a page may have written the rest.
    fn lines_in(&mut self, block: &TextBlock, style: TextStyle, color: Color, area: Rect) {
        for (row, line) in block.text.lines().enumerate() {
            let top = block.top + row as f32 * READING_LINE;
            if top + READING_LINE > area.y && top < area.bottom() {
                self.text(line, style, color, block.x, top);
            }
        }
    }
}
