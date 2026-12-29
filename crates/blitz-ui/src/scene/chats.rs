//! Layout of the saved chats in Bolt's panel.

use accesskit::Role;

use super::ai::{AiPanel, visible_part};
use super::{LABEL, READING_TEXT, ROW_HEIGHT, Scene, Target, history_group_and_time};
use crate::geometry::Rect;
use crate::model::UiModel;
use crate::state::UiState;
use crate::text::TextEngine;

const SECTION_HEIGHT: f32 = 32.0;
/// Room for a time such as `14:05`.
const TIME_WIDTH: f32 = 44.0;
/// Rows reach this far past the text on both sides.
const OVERHANG: f32 = 12.0;

/// The saved chats that are in view, and where every one of them is.
#[derive(Debug, Clone, Default)]
pub struct ChatList {
    /// Day headings: baseline box top and text.
    pub sections: Vec<(f32, String)>,
    pub rows: Vec<ChatRow>,
    /// Distance of every row from the top of the list.
    pub offsets: Vec<f32>,
}

/// One saved chat.
#[derive(Debug, Clone)]
pub struct ChatRow {
    /// Place in `UiModel::chats`.
    pub index: usize,
    pub rect: Rect,
    /// The part that opens the chat.
    pub open: Rect,
    /// Asks whether to delete it, or takes that back.
    pub delete: Rect,
    /// Deletes it for good. Only there once asked for.
    pub confirm: Option<Rect>,
    pub title: String,
    /// Empty while the row asks whether to delete it.
    pub time: String,
    pub current: bool,
}

/// Whether there are saved chats and something to go on with them.
pub(crate) fn can_list_chats(model: &UiModel) -> bool {
    !model.agents_ready && model.assistant.is_some() && !model.chats.is_empty()
}

impl ChatList {
    /// Scroll position nearest to `scroll` that shows all of a row.
    pub(crate) fn scroll_to(&self, index: usize, scroll: f32, height: f32) -> f32 {
        let top = self.offsets.get(index).copied().unwrap_or_default();
        // The first row brings its heading along.
        let from = if index == 0 { 0.0 } else { top };
        scroll.max(top + ROW_HEIGHT - height).min(from)
    }
}

impl AiPanel {
    pub(super) fn place_chats(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let area = self.conversation;
        let mut list = ChatList::default();
        let (mut y, mut day) = (0.0, String::new());
        let mut sections = Vec::new();
        let mut times = Vec::with_capacity(model.chats.len());
        for chat in &model.chats {
            let (group, time) = history_group_and_time(chat.updated_at, model.now_unix_secs);
            if group != day {
                sections.push((y, group.clone()));
                y += SECTION_HEIGHT;
                day = group;
            }
            list.offsets.push(y);
            times.push(time);
            y += ROW_HEIGHT;
        }
        self.max_scroll = (y - area.h).max(0.0);
        self.scroll = state.chats_scroll.clamp(0.0, self.max_scroll);

        let top = area.y - self.scroll;
        let in_view = |y: f32, h: f32| y + h > area.y && y < area.bottom();
        list.sections = sections
            .into_iter()
            .map(|(y, label)| (top + y, label))
            .filter(|(y, _)| in_view(*y, SECTION_HEIGHT))
            .collect();
        for (index, ((chat, time), y)) in
            model.chats.iter().zip(times).zip(&list.offsets).enumerate()
        {
            let row = Rect::new(
                area.x - OVERHANG,
                top + y,
                area.w + 2.0 * OVERHANG,
                ROW_HEIGHT,
            );
            if !in_view(row.y, row.h) {
                continue;
            }
            let delete = row.child(row.w - 44.0, 0.0, 44.0, row.h);
            let asking = state.deleting_chat == Some(chat.id);
            let confirm = asking.then(|| {
                let w = (text.width("Delete", LABEL) + 24.0).ceil();
                Rect::new(delete.x - w, row.y, w, row.h)
            });
            let right = confirm.map_or(delete.x, |rect| rect.x);
            let open = Rect::new(row.x, row.y, right - row.x, row.h);
            let room = open.w - OVERHANG - if asking { 4.0 } else { TIME_WIDTH + 8.0 };
            list.rows.push(ChatRow {
                index,
                rect: row,
                open,
                delete,
                confirm,
                title: text.fit(&chat.title, READING_TEXT, room),
                time: if asking { String::new() } else { time },
                current: model.chat == Some(chat.id),
            });
        }
        self.chats = Some(list);
    }
}

impl Scene {
    pub(super) fn add_chat_regions(&mut self, list: &ChatList, area: Rect, model: &UiModel) {
        for row in &list.rows {
            let title = &model.chats[row.index].title;
            if let Some(rect) = visible_part(row.open, area) {
                // Marking it as selected would make it a switch for screen readers.
                let label = if row.current {
                    format!("{title}, current chat")
                } else {
                    title.clone()
                };
                self.add(Target::AiChat(row.index), rect, Role::Button, label);
            }
            if let Some(rect) = row.confirm.and_then(|rect| visible_part(rect, area)) {
                self.add(
                    Target::AiConfirmDelete(row.index),
                    rect,
                    Role::Button,
                    format!("Delete {title} for good"),
                );
            }
            if let Some(rect) = visible_part(row.delete, area) {
                let does = if row.confirm.is_some() {
                    "Keep"
                } else {
                    "Delete"
                };
                self.add(
                    Target::AiDeleteChat(row.index),
                    rect,
                    Role::Button,
                    format!("{does} {title}"),
                );
            }
        }
    }
}
