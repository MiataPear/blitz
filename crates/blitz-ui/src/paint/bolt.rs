//! Bolt's butterfly and the tasks its agents work on.

use femtovg::{Color, LineJoin, Paint, Path, Renderer};

use crate::agent::{Agent, CursorStyle, Step, StepState, Task, TaskStatus};
use crate::butterfly::Mood;
use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::paint::expenses::cursor_path;
use crate::paint::{BODY_COLUMNS, BUTTERFLY, BUTTERFLY_COLUMNS, CELL, Painter};
use crate::scene::{
    AiPanel, BODY_TEXT, CAPTION_TEXT, LABEL, MESSAGE_TEXT, READING_LINE, READING_TEXT, Target,
    TaskView, TextBlock,
};
use crate::text::{Face, TextStyle};
use crate::theme::{self, mix, with_alpha};

/// Height over which text on the approval card fades out where it goes on.
const FADE: f32 = 18.0;

impl<R: Renderer> Painter<'_, R> {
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
        let style = TextStyle::new(Face::Mono, view.size);
        let (cell_w, cell_h) = (CELL.0 * view.size, CELL.1 * view.size);
        let middle_row = BUTTERFLY.len() as f32 / 2.0;
        let mut letter = [0_u8; 4];

        for (row, line) in BUTTERFLY.iter().enumerate() {
            let top = view.top + row as f32 * cell_h;
            for (column, original) in line.chars().enumerate() {
                if original == ' ' {
                    continue;
                }
                // Wings fold towards the edges of the body, which keeps its width.
                let column = column as f32;
                let folded = if column < BODY_COLUMNS.0 {
                    BODY_COLUMNS.0 - (BODY_COLUMNS.0 - column) * wings
                } else if column >= BODY_COLUMNS.1 {
                    BODY_COLUMNS.1 + (column - BODY_COLUMNS.1) * wings
                } else {
                    column
                };
                let x = view.cx + (folded - BUTTERFLY_COLUMNS / 2.0) * cell_w;
                let distance = (column - BUTTERFLY_COLUMNS / 2.0)
                    .hypot((row as f32 - middle_row) * CELL.1 / CELL.0);
                let (shown, glow) = if still && mood != Mood::Asking {
                    (original, 0.0)
                } else {
                    mood.cell(original, distance, time)
                };
                let color = mix(theme::DECOR_BUTTERFLY, theme::ACCENT_MAIN, glow);
                self.text(shown.encode_utf8(&mut letter), style, color, x, top);
            }
        }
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

    /// The agent's own pointer: solid or outlined, so agents differ without colour.
    fn agent_cursor(&mut self, x: f32, y: f32, style: CursorStyle) {
        let path = cursor_path(x, y, 1.0);
        match style {
            CursorStyle::Solid => {
                let paint = Paint::color(theme::ACCENT_MAIN);
                self.canvas.fill_path(&path, &paint);
            }
            CursorStyle::Outlined => {
                let paint = Paint::color(theme::ACCENT_MAIN)
                    .with_line_width(1.3)
                    .with_line_join(LineJoin::Round);
                self.canvas.stroke_path(&path, &paint);
            }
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
        self.canvas.save();
        self.canvas
            .intersect_scissor(area.x, area.y, area.w, area.h);
        if view.title_scrolls {
            self.lines_in(&view.title, BODY_TEXT, theme::TEXT_PRIMARY, area);
        }
        self.lines_in(&view.detail, READING_TEXT, theme::TEXT_SECONDARY, area);
        // Text fades out towards where there is more of it.
        if view.scroll > 0.5 {
            self.fade(area.child(0.0, 0.0, area.w, FADE), true);
        }
        if view.scroll < view.max_scroll - 0.5 {
            self.fade(area.child(0.0, area.h - FADE, area.w, FADE), false);
        }
        self.canvas.restore();
        if view.max_scroll > 0.0 {
            let track = Rect::new(area.right() + 6.0, area.y, 4.0, area.h);
            self.shape(track, 2.0, Corner::Round, theme::SURFACE_CONTROL);
            let length = (area.h * area.h / (area.h + view.max_scroll)).max(24.0);
            let along = view.scroll / view.max_scroll * (area.h - length);
            let thumb = Rect::new(track.x, area.y + along, track.w, length);
            self.shape(thumb, 2.0, Corner::Round, theme::TEXT_SECONDARY);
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
        for (row, line) in block.lines.iter().enumerate() {
            let top = block.top + row as f32 * READING_LINE;
            if top + READING_LINE > area.y && top < area.bottom() {
                self.text(line, style, color, block.x, top);
            }
        }
    }

    /// Cover text with the card's own colour, more and more towards the top or the bottom.
    fn fade(&mut self, rect: Rect, to_top: bool) {
        let clear = with_alpha(theme::SURFACE_PANEL, 0.0);
        let (top, bottom) = if to_top {
            (theme::SURFACE_PANEL, clear)
        } else {
            (clear, theme::SURFACE_PANEL)
        };
        let paint = Paint::linear_gradient(rect.x, rect.y, rect.x, rect.bottom(), top, bottom);
        let mut path = Path::new();
        path.rect(rect.x, rect.y, rect.w, rect.h);
        self.canvas.fill_path(&path, &paint);
    }
}
