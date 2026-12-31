//! The agents' cursors, name tags, and item outlines on a page.

use femtovg::{Color, Path};

use crate::agent::{Agent, CursorStyle};
use crate::cursor::PageCursor;
use crate::geometry::Rect;
use crate::paint::Painter;
use crate::paint::list::Ink;
use crate::scene::LABEL;
use crate::theme::with_alpha;

const PAPER: Color = Color::white();
const INK: Color = grey(0.07);
const MID: Color = grey(0.32);

/// Widest name beside a cursor, and widest text about what it does. A model chooses them.
const MAX_NAME: f32 = 180.0;

pub(crate) const fn grey(v: f32) -> Color {
    Color {
        r: v,
        g: v,
        b: v,
        a: 1.0,
    }
}

/// The pointer's outline with its tip at `(x, y)`.
pub(crate) fn cursor_path(x: f32, y: f32, scale: f32) -> Path {
    let mut path = Path::new();
    path.move_to(x, y);
    for (px, py) in [
        (0.0, 13.0),
        (3.6, 9.9),
        (5.9, 14.6),
        (8.1, 13.5),
        (5.9, 9.0),
        (10.4, 8.7),
    ] {
        path.line_to(x + px * scale, y + py * scale);
    }
    path.close();
    path
}

/// The left half of the pointer, split cleanly from tip `(0, 0)` to tail centre `(7.0, 14.05)`.
pub(crate) fn half_cursor_path(x: f32, y: f32, scale: f32) -> Path {
    let mut path = Path::new();
    path.move_to(x, y);
    for (px, py) in [(0.0, 13.0), (3.6, 9.9), (5.9, 14.6), (7.0, 14.05)] {
        path.line_to(x + px * scale, y + py * scale);
    }
    path.close();
    path
}

impl Painter<'_> {
    /// Every agent's cursor on the page being shown, above its content.
    pub(crate) fn page_cursors(&mut self) {
        let Some(active_tab) = self.model.active_tab else {
            return;
        };
        let Some(task) = self.ui.state.tasks.last() else {
            return;
        };
        let view = self.scene.visible_page();
        if view.w <= 0.0 || view.h <= 0.0 {
            return;
        }
        let agents = task.agents.clone();
        let page = self.scene.page;
        let still = self.ui.state.reduced_motion;

        self.list.save();
        self.list.clip(view);
        for cursor in self.ui.state.cursors.clone() {
            if cursor.tab != active_tab {
                continue;
            }
            let Some(agent) = agents.get(cursor.agent) else {
                continue;
            };
            let goal = self.scene.cursor_goal(&cursor);
            let size = self.scene.page_size();
            let Some((x, y)) = cursor.position(goal, size, still, self.now) else {
                continue;
            };
            let name = cursor.element().filter(|_| goal.is_some());
            let element = name.and_then(|name| self.scene.page_element(cursor.tab, name));
            self.list.save();
            self.list.set_alpha(cursor.opacity(self.now));
            if let Some(element) = element
                && (still || cursor.arrived(self.now))
            {
                let (dark_w, inner_w) = match agent.cursor {
                    CursorStyle::Solid => (2.0, 1.5),
                    CursorStyle::Outlined => (1.5, 1.5),
                    CursorStyle::Half => (1.75, 1.5),
                };
                // Follow the element's own shape: buttons on the sample page are round.
                let sample = self.scene.expenses.is_some();
                let round = sample && matches!(name, Some("submit" | "export"));
                let (gap, radius) = if round {
                    (3.0, element.h / 2.0 + 3.0)
                } else {
                    (1.0, 6.0)
                };
                // White line inside a dark line so the outline reads on both white and black pages.
                self.outline(
                    element.inset(-gap - inner_w - dark_w),
                    radius + inner_w + dark_w,
                    INK,
                    dark_w,
                );
                self.outline(
                    element.inset(-gap - inner_w),
                    radius + inner_w,
                    PAPER,
                    inner_w,
                );
            }
            let tip = (page.x + x, page.y + y);
            self.page_cursor(tip, agent, &cursor, view);
            self.list.restore();
        }
        self.list.restore();
    }

    /// Solid dark with white rim, outlined white with dark rim, or half-filled with dark rim:
    /// all three read clearly on both white and black pages.
    fn page_cursor(&mut self, (x, y): (f32, f32), agent: &Agent, cursor: &PageCursor, view: Rect) {
        let style = agent.cursor;
        if let Some(ring) = cursor
            .click(self.now)
            .filter(|_| !self.ui.state.reduced_motion)
        {
            // Two rings, the second a little later.
            for ring in [ring, ring * 1.4 - 0.4] {
                if ring < 0.0 {
                    continue;
                }
                let fade = 1.0 - ring;
                let out = 1.0 - fade * fade;
                for ink in [
                    Ink::line(with_alpha(PAPER, 0.6 * fade), 4.0),
                    Ink::line(with_alpha(INK, 0.75 * fade), 2.0),
                ] {
                    self.list.circle(x, y, 4.0 + 22.0 * out, ink);
                }
            }
        }
        let (tag_fill, tag_text, rim) = match style {
            CursorStyle::Solid => (INK, PAPER, PAPER),
            CursorStyle::Outlined => (PAPER, INK, INK),
            CursorStyle::Half => (MID, PAPER, INK),
        };
        let fill = if style == CursorStyle::Solid {
            INK
        } else {
            PAPER
        };
        let press = if self.ui.state.reduced_motion {
            0.0
        } else {
            cursor.press(self.now)
        };
        let scale = 1.35 * (1.0 - 0.2 * press);
        // A light halo keeps the dark rim visible on dark pages.
        for ink in [
            Ink::line(PAPER, 5.0).round_corners(),
            Ink::line(rim, 3.0).round_corners(),
            Ink::Fill(fill),
        ] {
            self.list.path(cursor_path(x, y, scale), ink);
        }
        if style == CursorStyle::Half {
            self.list
                .path(half_cursor_path(x, y, scale), Ink::Fill(INK));
        }

        let mut label = self.ui.text.fit(&agent.name, LABEL, MAX_NAME);
        if cursor.is_held() {
            label.push_str(", paused");
        } else if !agent.activity.is_empty() {
            // What it is doing there.
            label.push_str(" · ");
            let doing = self.ui.text.fit(&agent.activity, LABEL, MAX_NAME);
            label.push_str(&doing);
        }
        let w = (self.ui.text.width(&label, LABEL).ceil() + 20.0).min((view.w - 8.0).max(0.0));
        // Below and to the right, or on the other side near an edge.
        let left = if x + 12.0 + w > view.right() - 4.0 {
            x - w - 4.0
        } else {
            x + 12.0
        }
        .clamp(view.x + 4.0, (view.right() - 4.0 - w).max(view.x + 4.0));
        let top = if y + 44.0 > view.bottom() {
            y - 30.0
        } else {
            y + 18.0
        }
        .clamp(view.y + 4.0, (view.bottom() - 28.0).max(view.y + 4.0));
        let tag = Rect::new(left, top, w, 24.0);
        self.rounded(tag.inset(-1.5), 13.5, PAPER);
        self.bordered(tag, 12.0, tag_fill, INK, 1.0);
        let fitted = self.ui.text.fit(&label, LABEL, (w - 20.0).max(0.0));
        self.text(&fitted, LABEL, tag_text, tag.x + 10.0, tag.y + 4.0);
    }
}
