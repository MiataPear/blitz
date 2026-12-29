//! The list of a page's dropdown: opening it, moving through it, and what it answers.

use std::time::Instant;

use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::ControlId;

use super::{Key, PageCommand, PopoverKind, Ui, UiCommand};
use crate::geometry::Rect;
use crate::model::{PageDropdown, UiModel};
use crate::scene::{Target, page_controls};

/// What the open list needs beside the dropdown itself.
#[derive(Debug, Clone)]
pub(crate) struct DropdownList {
    id: ControlId,
    /// What was on screen when it opened. If that changes, the list is out of place.
    tab: Option<TabId>,
    page: Rect,
    /// How far down the list is scrolled.
    pub(crate) scroll: f32,
    furthest: f32,
    several: bool,
    /// What is ticked, where several can be chosen.
    pub(crate) picked: Vec<usize>,
    /// The choice that the arrow keys move from, by its place in the dropdown.
    at: usize,
}

impl Ui {
    /// Show the list of [`UiModel::dropdown`], in place of any popover, with the current choice
    /// focused. Not while one of Blitz's own fields is being typed in: the next Enter or Space is
    /// meant for that.
    pub fn open_dropdown(&mut self, model: &UiModel, now: Instant) {
        if self.focused_field().is_some() {
            return;
        }
        let Some(dropdown) = &model.dropdown else {
            return;
        };
        let current = dropdown
            .choices
            .iter()
            .position(|choice| choice.enabled && dropdown.chosen.contains(&choice.id))
            .or_else(|| dropdown.choices.iter().position(|choice| choice.enabled));
        self.open_popover(PopoverKind::PageDropdown, now);
        self.popover_trigger = None;
        self.state.dropdown = Some(DropdownList {
            id: dropdown.id,
            tab: model.active_tab,
            page: self.scene.page,
            scroll: 0.0,
            furthest: page_controls::max_scroll(dropdown, self.scene.size.1),
            several: dropdown.several,
            picked: dropdown.chosen.clone(),
            at: current.unwrap_or(0),
        });
        self.blur();
        self.show_choice(current.unwrap_or(0), model, now);
    }

    /// Whether the open list no longer belongs to what is on screen.
    pub(super) fn dropdown_is_stale(&self, model: &UiModel) -> bool {
        self.state.dropdown.as_ref().is_some_and(|list| {
            model.dropdown.as_ref().map(|d| d.id) != Some(list.id)
                || model.active_tab != list.tab
                || self.scene.page != list.page
        })
    }

    /// Forget the list as its popover goes, however it goes.
    pub(super) fn leave_dropdown(&mut self) {
        if self.state.dropdown.take().is_some() && matches!(self.focus, Some(Target::Row(_))) {
            self.blur();
        }
    }

    fn open_list<'a>(&self, model: &'a UiModel) -> Option<&'a PageDropdown> {
        model
            .dropdown
            .as_ref()
            .filter(|_| self.state.dropdown.is_some())
    }

    /// Scroll to a choice and focus it.
    fn show_choice(&mut self, index: usize, model: &UiModel, now: Instant) {
        let (width, height) = self.scene.size;
        let (Some(dropdown), Some(list)) = (&model.dropdown, &mut self.state.dropdown) else {
            return;
        };
        list.scroll = page_controls::scroll_to(dropdown, height, list.scroll, index);
        list.at = index;
        self.layout(width, height, model);
        let row = self.row_of(index);
        if let Some(row) = row {
            self.focus_on(Target::Row(row), true, model, now);
        }
    }

    /// The row that shows a choice, if it is in view.
    fn row_of(&self, index: usize) -> Option<usize> {
        let rows = &self.scene.popover.as_ref()?.rows;
        rows.iter()
            .position(|row| row.action == crate::scene::RowAction::Choice(index))
    }

    /// The choice that has the focus, or else the last one that had it.
    fn current_choice(&self) -> usize {
        let focused = match self.focus {
            Some(Target::Row(row)) => self
                .scene
                .popover
                .as_ref()
                .and_then(|popover| popover.rows.get(row)),
            _ => None,
        };
        match focused.map(|row| &row.action) {
            Some(crate::scene::RowAction::Choice(index)) => *index,
            _ => self.state.dropdown.as_ref().map_or(0, |list| list.at),
        }
    }

    /// A key meant for the list, or `None` if it is one for anything else.
    pub(super) fn dropdown_key(
        &mut self,
        key: Key,
        model: &UiModel,
        now: Instant,
    ) -> Option<Vec<UiCommand>> {
        let dropdown = self.open_list(model)?;
        let enabled: Vec<usize> = dropdown
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| choice.enabled)
            .map(|(index, _)| index)
            .collect();
        let current = self.current_choice();
        let after = enabled.partition_point(|one| *one <= current);
        let before = enabled.partition_point(|one| *one < current);
        // A page at a time.
        let page = 9;
        let to = match key {
            Key::Down => enabled.get(after).or_else(|| enabled.last()),
            Key::Up => enabled.get(before.saturating_sub(1)),
            Key::PageDown => enabled.get((after + page - 1).min(enabled.len().saturating_sub(1))),
            Key::PageUp => enabled.get(before.saturating_sub(page)),
            Key::Home => enabled.first(),
            Key::End => enabled.last(),
            Key::Escape => return Some(self.finish_dropdown(None, now)),
            // Enter closes a list of several; Space ticks.
            Key::Enter if dropdown.several => {
                let picked = self.state.dropdown.as_ref()?.picked.clone();
                return Some(self.finish_dropdown(Some(picked), now));
            }
            _ => return None,
        };
        if let Some(&to) = to {
            self.show_choice(to, model, now);
        }
        Some(Vec::new())
    }

    /// A row of the list was chosen.
    pub(super) fn choose(&mut self, index: usize, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        let Some(dropdown) = self.open_list(model) else {
            return Vec::new();
        };
        let Some(choice) = dropdown.choices.get(index) else {
            return Vec::new();
        };
        if !dropdown.several {
            return self.finish_dropdown(Some(vec![choice.id]), now);
        }
        if let Some(list) = &mut self.state.dropdown {
            list.at = index;
            if let Some(at) = list.picked.iter().position(|one| *one == choice.id) {
                list.picked.remove(at);
            } else {
                list.picked.push(choice.id);
                list.picked.sort_unstable();
            }
        }
        Vec::new()
    }

    /// Close the list after a press on nothing: a list of several keeps what was ticked.
    pub(super) fn press_outside_dropdown(&mut self, now: Instant) -> Option<Vec<UiCommand>> {
        if self.state.popover != Some(PopoverKind::PageDropdown) {
            return None;
        }
        let list = self.state.dropdown.as_ref()?;
        let chosen = list.several.then(|| list.picked.clone());
        Some(self.finish_dropdown(chosen, now))
    }

    fn finish_dropdown(&mut self, chosen: Option<Vec<usize>>, now: Instant) -> Vec<UiCommand> {
        let Some(id) = self.state.dropdown.as_ref().map(|list| list.id) else {
            return Vec::new();
        };
        self.close_popover(now);
        vec![UiCommand::Page(PageCommand::Choose { id, chosen })]
    }

    /// Scroll the list under the pointer.
    pub(super) fn scroll_dropdown(&mut self, delta: f32) -> bool {
        let (x, y) = self.pointer;
        let inside = self
            .scene
            .popover
            .as_ref()
            .is_some_and(|popover| popover.rect.contains(x, y));
        let (Some(list), true) = (&mut self.state.dropdown, inside) else {
            return false;
        };
        let to = (list.scroll + delta).clamp(0.0, list.furthest);
        if (to - list.scroll).abs() < 0.5 {
            return false;
        }
        list.scroll = to;
        // The rows now stand for other choices.
        self.focus = None;
        true
    }
}
