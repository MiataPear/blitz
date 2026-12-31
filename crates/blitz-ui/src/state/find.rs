//! Finding text in the active page.

use std::time::Instant;

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_engine::FindStep;

use super::{Ui, UiCommand, UiState};
use crate::model::UiModel;
use crate::scene::Target;

impl UiState {
    #[must_use]
    pub const fn find_open(&self) -> bool {
        self.find_tab.is_some()
    }
}

impl Ui {
    /// Show the find bar with its text selected, so typing replaces it. Only web pages have one.
    pub(super) fn open_find(&mut self, model: &UiModel, now: Instant) {
        if model.zoom_percent.is_none() {
            return;
        }
        self.close_popover(now);
        if !self.state.find_open() {
            self.state.find_tab = model.active_tab;
            self.searched.clear();
        }
        self.state.find.select_all();
        self.focus_on(Target::Find, false, model, now);
    }

    /// Hide the find bar. The match stays selected in the page.
    pub(super) fn close_find(&mut self) {
        self.state.find_tab = None;
        if self.focus.is_some_and(Target::is_in_find_bar) {
            self.blur();
        }
    }

    /// The bar belongs to one tab, and goes away with it or its web page.
    pub(super) fn check_find(&mut self, model: &UiModel) {
        let gone = self.state.find_tab != model.active_tab || model.zoom_percent.is_none();
        if self.state.find_open() && gone {
            self.close_find();
        }
    }

    /// Go to another match, or open the bar if there is nothing to look for yet.
    pub(super) fn find_step(
        &mut self,
        step: FindStep,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        let text = self.state.find.text().to_string();
        if !self.state.find_open() {
            self.open_find(model, now);
        }
        if !self.state.find_open() || text.trim().is_empty() {
            return Vec::new();
        }
        self.searched.clone_from(&text);
        vec![UiCommand::Browser(BrowserCommand::Find { text, step })]
    }

    /// The search to run if the text in the bar changed since the last one, however it changed.
    pub fn changed_search(&mut self) -> Option<BrowserCommand> {
        let text = self.state.find.text();
        if !self.state.find_open() || text == self.searched {
            return None;
        }
        self.searched = text.to_string();
        Some(BrowserCommand::Find {
            text: self.searched.clone(),
            step: FindStep::Stay,
        })
    }
}
