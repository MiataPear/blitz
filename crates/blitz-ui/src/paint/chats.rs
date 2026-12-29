//! The saved chats in Bolt's panel.

use femtovg::Renderer;

use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::paint::Painter;
use crate::scene::{CAPTION_TEXT, ChatList, LABEL, READING_TEXT, SECTION_TEXT, Target};
use crate::theme;

impl<R: Renderer> Painter<'_, R> {
    pub(crate) fn chat_list(&mut self, list: &ChatList, area: Rect) {
        self.canvas.save();
        self.canvas
            .intersect_scissor(area.x - 16.0, area.y, area.w + 32.0, area.h);
        for (top, label) in &list.sections {
            let color = theme::TEXT_SECONDARY;
            self.text(label, SECTION_TEXT, color, area.x, top + 11.0);
        }
        for row in &list.rows {
            let (open, delete) = (Target::AiChat(row.index), Target::AiDeleteChat(row.index));
            let confirm = Target::AiConfirmDelete(row.index);
            let hovered = self.hovered(open) || self.hovered(delete) || self.hovered(confirm);
            let card = row.rect.child(0.0, 2.0, row.rect.w, row.rect.h - 4.0);
            if row.current || hovered {
                let fill = if hovered {
                    theme::SURFACE_RAISED
                } else {
                    theme::SURFACE_ADDRESS
                };
                self.shape(card, theme::RADIUS_ROW, Corner::Round, fill);
            }
            let middle = row.rect.center().1;
            let title = if row.current || hovered {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_BOOKMARK
            };
            self.text(&row.title, READING_TEXT, title, area.x, middle - 9.0);
            if !row.time.is_empty() {
                let w = self.ui.text.width(&row.time, CAPTION_TEXT);
                let x = row.open.right() - w - 4.0;
                let color = theme::TEXT_MUTED;
                self.text(&row.time, CAPTION_TEXT, color, x, middle - 8.0);
            }
            if let Some(rect) = row.confirm {
                let color = if self.hovered(confirm) {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                };
                self.text_centered("Delete", LABEL, color, rect.center().0, middle - 8.0);
            }
            let tint = if self.hovered(delete) {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_MUTED
            };
            let (cx, cy) = row.delete.center();
            let icon = Rect::centered(cx, cy, 14.0, 14.0);
            self.icon(Icon::Close, icon, Some(tint));
        }
        self.canvas.restore();
    }
}
