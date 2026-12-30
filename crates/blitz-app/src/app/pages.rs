//! What pages ask of the person, and the answers that go back to them.

use blitz_runtime::blitz_core::page::{ControlId, PageNews};
use blitz_ui::geometry::Rect;
use blitz_ui::{PageCommand, PageDialog, PageDropdown, PopoverKind};

use super::agents::{Bolt, page_is_live};

impl Bolt<'_> {
    /// Show what a page asks of the person, or take it away again.
    pub(super) fn show(&mut self, news: PageNews) {
        match news {
            PageNews::Dropdown {
                tab,
                id,
                at,
                choices,
                chosen,
                several,
            } => {
                let free = self.backend.model.dialog.is_none()
                    && self
                        .ui
                        .state
                        .open_popover()
                        .is_none_or(|open| open == PopoverKind::PageDropdown);
                let shown = self.backend.model.active_tab == Some(tab)
                    && page_is_live(self.ui, self.backend);
                if !(free && shown) {
                    self.backend.answer_dropdown(id, None);
                    return;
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
                self.ui.open_dropdown(&self.backend.model, self.now);
            }
            PageNews::Dialog {
                tab,
                id,
                site,
                kind,
                message,
            } => self.dialogs.push(PageDialog {
                id,
                tab,
                site,
                kind,
                message,
            }),
            PageNews::ControlGone { id, .. } => {
                self.forget_dialog(id);
                self.backend
                    .model
                    .dropdown
                    .take_if(|dropdown| dropdown.id == id);
            }
            PageNews::Answer { .. }
            | PageNews::Pressing { .. }
            | PageNews::Held { .. }
            | PageNews::Opened { .. } => {}
        }
    }

    pub(super) fn page_command(&mut self, command: PageCommand) {
        match command {
            PageCommand::Choose { id, chosen } => {
                let was_shown = self.backend.model.dropdown.take_if(|one| one.id == id);
                // A choice changes the page, as a click on it does.
                if was_shown.is_some()
                    && chosen.is_some()
                    && let Some(tab) = self.backend.model.active_tab
                {
                    self.person_acts(tab);
                }
                self.backend.answer_dropdown(id, chosen);
            }
            PageCommand::Answer { id, answer } => {
                self.forget_dialog(id);
                self.backend.answer_dialog(id, answer);
            }
        }
    }

    fn forget_dialog(&mut self, id: ControlId) {
        self.dialogs.retain(|dialog| dialog.id != id);
        self.backend.model.dialog.take_if(|one| one.id == id);
    }

    /// Put up the first pop-up of the tab that is showing. Those of other tabs wait.
    pub(super) fn choose_dialog(&mut self) {
        let model = &mut self.backend.model;
        self.dialogs
            .retain(|dialog| model.tabs.iter().any(|tab| tab.id == dialog.tab));
        let shows = |dialog: &PageDialog| Some(dialog.tab) == model.active_tab;
        if model.dialog.as_ref().is_some_and(shows) {
            return;
        }
        let next = self.dialogs.iter().position(shows);
        let next = next.map(|at| self.dialogs.remove(at));
        if let Some(before) = std::mem::replace(&mut model.dialog, next) {
            // Still the first of its own tab.
            self.dialogs.insert(0, before);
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
