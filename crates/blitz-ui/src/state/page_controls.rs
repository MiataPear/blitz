//! What a page asks for: the list of its dropdown, and its pop-ups. How they take input, and what
//! they answer.

use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::{
    ControlId, DialogAnswer, DialogKind, MAX_DIALOG_CHARS, plain_words,
};

use super::{Key, PageCommand, PopoverKind, Ui, UiCommand};
use crate::geometry::Rect;
use crate::model::{PageDropdown, UiModel};
use crate::scene::{READING_TEXT, Target, page_controls};

/// How long a pop-up ignores keys and clicks after it came up. They were meant for the page.
const DIALOG_REST: Duration = Duration::from_millis(500);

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

/// The pop-up on screen.
#[derive(Debug, Clone)]
pub(crate) struct DialogState {
    id: ControlId,
    /// Width of the text that `heading` and `lines` are laid out for.
    pub(crate) width: f32,
    pub(crate) heading: String,
    message: String,
    pub(crate) lines: Vec<String>,
    pub(crate) scroll: f32,
    pub(crate) has_field: bool,
    pub(crate) has_cancel: bool,
    /// When it came up or got the keyboard, or something meant for the page last arrived after that.
    since: Instant,
}

impl DialogState {
    /// The page's message, as far as it is shown.
    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

impl Ui {
    /// Take up [`UiModel::dialog`] if its tab is showing, before a frame is laid out.
    pub(super) fn sync_dialog(&mut self, window: f32, model: &UiModel) {
        let shown = model
            .dialog
            .as_ref()
            .filter(|dialog| Some(dialog.tab) == model.active_tab);
        let before = self.state.dialog.as_ref().map(|dialog| dialog.id);
        if shown.map(|dialog| dialog.id) != before {
            // Nothing begun on one pop-up may go on to the next.
            if self.is_in_dialog() {
                self.blur();
            }
            self.pressed = self.pressed.filter(|target| !target.is_in_dialog());
            self.state.dialog_answer.clear();
            self.state.dialog = shown.map(|dialog| {
                if let DialogKind::Prompt { value } = &dialog.kind {
                    self.state.dialog_answer.set(value.as_str());
                }
                DialogState {
                    id: dialog.id,
                    width: 0.0,
                    heading: String::new(),
                    message: plain_words(&dialog.message, MAX_DIALOG_CHARS),
                    lines: Vec::new(),
                    scroll: 0.0,
                    has_field: matches!(dialog.kind, DialogKind::Prompt { .. }),
                    has_cancel: dialog.kind != DialogKind::Alert,
                    since: Instant::now(),
                }
            });
        }
        let width = page_controls::dialog_text_width(window, self.state.ai_open);
        if let (Some(dialog), Some(shown)) = (&mut self.state.dialog, shown)
            && dialog.width.to_bits() != width.to_bits()
        {
            dialog.width = width;
            dialog.heading = page_controls::dialog_heading(&shown.site, width, &mut self.text);
            let message = &dialog.message;
            let lines = if message.is_empty() {
                Vec::new()
            } else {
                self.text.wrap(message, READING_TEXT, width)
            };
            dialog.lines = lines
                .into_iter()
                .map(|line| message[line].trim_end().to_string())
                .collect();
        }
    }

    /// Give the pop-up the keyboard, unless something of Blitz's own has it. Bolt's panel itself only
    /// keeps it from the page.
    pub(super) fn focus_dialog(&mut self) {
        let is_taken = self.focus.is_some_and(|target| target != Target::AiPanel);
        if is_taken || self.state.popover.is_some() {
            return;
        }
        let Some(dialog) = &mut self.state.dialog else {
            return;
        };
        let now = Instant::now();
        dialog.since = now;
        self.focus = Some(if dialog.has_field {
            Target::DialogField
        } else {
            Target::DialogOk
        });
        self.focus_visible = false;
        self.caret_since = now;
    }

    /// Whether the pop-up has the keyboard.
    pub(super) fn is_in_dialog(&self) -> bool {
        self.focus.is_some_and(Target::is_in_dialog)
    }

    /// Whether the pop-up came up only just now, so that input was not meant for it. Someone who is
    /// still typing means the page too, so each time makes it start over.
    pub(super) fn dialog_is_new(&mut self, now: Instant) -> bool {
        let Some(dialog) = &mut self.state.dialog else {
            return false;
        };
        let new = now.saturating_duration_since(dialog.since) < DIALOG_REST;
        if new {
            dialog.since = dialog.since.max(now);
        }
        new
    }

    /// A key meant for the pop-up, or `None` if it is one for anything else.
    pub(super) fn dialog_key(&mut self, key: Key, now: Instant) -> Option<Vec<UiCommand>> {
        if !self.is_in_dialog() || self.state.popover.is_some() {
            return None;
        }
        if self.dialog_is_new(now) {
            return Some(Vec::new());
        }
        let page = self.scene.dialog.as_ref().map_or(0.0, |d| d.message.h) * 0.85;
        let by = match key {
            Key::Enter => {
                return Some(self.answer_dialog(self.focus != Some(Target::DialogCancel)));
            }
            Key::Escape => return Some(self.answer_dialog(false)),
            Key::Up => -page_controls::MESSAGE_LINE,
            Key::Down => page_controls::MESSAGE_LINE,
            Key::PageUp => -page,
            Key::PageDown => page,
            _ => return None,
        };
        self.scroll_dialog(by);
        Some(Vec::new())
    }

    pub(super) fn answer_dialog(&self, ok: bool) -> Vec<UiCommand> {
        let Some(dialog) = &self.state.dialog else {
            return Vec::new();
        };
        let answer = if ok {
            let text = self.state.dialog_answer.text().to_string();
            DialogAnswer::Ok(dialog.has_field.then_some(text))
        } else {
            DialogAnswer::Cancel
        };
        let id = dialog.id;
        vec![UiCommand::Page(PageCommand::Answer { id, answer })]
    }

    fn scroll_dialog(&mut self, by: f32) -> bool {
        let (Some(dialog), Some(view)) = (&mut self.state.dialog, &self.scene.dialog) else {
            return false;
        };
        let to = (view.scroll + by).clamp(0.0, view.max_scroll);
        dialog.scroll = to;
        (to - view.scroll).abs() >= 0.5
    }

    pub(super) fn scroll_dialog_under_pointer(&mut self, by: f32) -> bool {
        let (x, y) = self.pointer;
        let dialog = self.scene.dialog.as_ref();
        self.state.popover.is_none()
            && dialog.is_some_and(|dialog| dialog.rect.contains(x, y))
            && self.scroll_dialog(by)
    }
}
