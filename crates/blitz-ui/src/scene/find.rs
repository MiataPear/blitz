//! Where the bar for finding text in a page goes.

use accesskit::Role;
use blitz_runtime::blitz_engine::MAX_MATCHES;

use super::{CAPTION_TEXT, Region, Scene, Target};
use crate::geometry::Rect;
use crate::model::UiModel;
use crate::state::UiState;
use crate::text::TextEngine;

const WIDTH: f32 = 384.0;
const HEIGHT: f32 = 48.0;

/// The find bar, over the top right corner of the page.
#[derive(Debug, Clone)]
pub struct FindView {
    pub rect: Rect,
    /// Where the typed text goes.
    pub text: Rect,
    /// Such as `3 of 12`. Empty while nothing was looked for.
    pub count: String,
    pub previous: Rect,
    pub next: Rect,
    pub close: Rect,
}

impl Scene {
    pub(super) fn place_find(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        if !state.find_open() {
            return;
        }
        let page = self.visible_page();
        let width = WIDTH.min(page.w - 24.0);
        let rect = Rect::new(page.right() - width - 16.0, page.y + 12.0, width, HEIGHT);
        let button = |from_right: f32| rect.child(width - from_right, 4.0, 40.0, 40.0);
        let (previous, next, close) = (button(128.0), button(88.0), button(46.0));

        let any = !state.find.text().trim().is_empty();
        let count = match model.found.filter(|_| any) {
            None => String::new(),
            Some(found) if found.total == 0 => "No results".to_string(),
            Some(found) if found.total == MAX_MATCHES => {
                format!("{} of {}+", found.current, found.total)
            }
            Some(found) => format!("{} of {}", found.current, found.total),
        };
        let count_w = text.width(&count, CAPTION_TEXT).ceil();
        let left = rect.x + 18.0;
        let room = previous.x - left - count_w - 16.0;
        let field = Rect::new(left, rect.y, room, HEIGHT);

        // Presses beside the buttons must not reach the page.
        self.regions.push(Region {
            target: None,
            rect,
            role: Role::Group,
            label: String::new(),
            enabled: true,
            selected: None,
        });
        let label = if count.is_empty() {
            "Find in page".to_string()
        } else {
            format!("Find in page, {count}")
        };
        let hit = Rect::new(rect.x, rect.y, previous.x - rect.x, HEIGHT);
        self.add(Target::Find, hit, Role::SearchInput, label);
        self.add(
            Target::FindPrevious,
            previous,
            Role::Button,
            "Previous match",
        );
        self.set_last(any, None);
        self.add(Target::FindNext, next, Role::Button, "Next match");
        self.set_last(any, None);
        self.add(Target::CloseFind, close, Role::Button, "Close find bar");

        self.find = Some(FindView {
            rect,
            text: field,
            count,
            previous,
            next,
            close,
        });
    }
}
