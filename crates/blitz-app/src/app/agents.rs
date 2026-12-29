//! What pages ask of the person, and the answers that go back to them.

use std::time::Instant;

use blitz_runtime::blitz_core::page::PageNews;
use blitz_ui::geometry::Rect;
use blitz_ui::{PageCommand, PageDropdown, PopoverKind};

use super::App;

impl App {
    pub(super) fn page_news(&mut self, news: Vec<PageNews>) {
        for news in news {
            match news {
                PageNews::Dropdown {
                    tab,
                    id,
                    at,
                    choices,
                    chosen,
                    several,
                } => {
                    let free = self
                        .ui
                        .state
                        .open_popover()
                        .is_none_or(|open| open == PopoverKind::PageDropdown);
                    let shown = self.backend.model.active_tab == Some(tab) && self.page_is_live();
                    if !(free && shown) {
                        self.backend.answer_dropdown(id, None);
                        continue;
                    }
                    let page = self.ui.scene().page;
                    let dropdown = PageDropdown {
                        id,
                        at: Rect::new(page.x + at.x, page.y + at.y, at.w, at.h),
                        choices,
                        chosen,
                        several,
                    };
                    if let Some(old) = self.backend.model.dropdown.replace(dropdown) {
                        self.backend.answer_dropdown(old.id, None);
                    }
                    self.ui.open_dropdown(&self.backend.model, Instant::now());
                }
                PageNews::ControlGone { id, .. } => {
                    self.backend
                        .model
                        .dropdown
                        .take_if(|dropdown| dropdown.id == id);
                }
                _ => {}
            }
        }
    }

    pub(super) fn page_command(&mut self, command: PageCommand) {
        match command {
            PageCommand::Choose { id, chosen } => {
                self.backend.model.dropdown.take_if(|one| one.id == id);
                self.backend.answer_dropdown(id, chosen);
            }
        }
    }

    /// Answer a dropdown whose list closed without a choice: it keeps its value. Returns whether
    /// there was one.
    pub(super) fn settle_dropdown(&mut self) -> bool {
        if self.ui.state.open_popover() == Some(PopoverKind::PageDropdown) {
            return false;
        }
        let Some(dropdown) = self.backend.model.dropdown.take() else {
            return false;
        };
        self.backend.answer_dropdown(dropdown.id, None);
        true
    }
}
