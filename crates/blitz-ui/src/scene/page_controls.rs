//! What Blitz draws for a page: the list of a dropdown.
//!
//! A page decides how many choices there are, so only those in view are laid out.

use accesskit::Role;

use super::{LABEL, PopoverEntry, PopoverView, ROW_HEIGHT, Row, RowAction, Scene, Target};
use crate::geometry::Rect;
use crate::model::{PageDropdown, UiModel};
use crate::state::{PopoverKind, UiState};
use crate::text::TextEngine;

const MIN_WIDTH: f32 = 200.0;
const MAX_WIDTH: f32 = 420.0;
/// Rows that fit in the tallest list.
const MAX_ROWS: f32 = 10.0;
/// Rows that a list has room for even where that means covering its field.
const MIN_ROWS: f32 = 3.0;
/// Space above and below the rows, and between the list and the window.
const PADDING: f32 = 8.0;
const SECTION_HEIGHT: f32 = 32.0;
const SEPARATOR_HEIGHT: f32 = 13.0;

/// One line of the list, before it is laid out.
#[derive(Debug, Clone, Copy)]
enum Line<'a> {
    Group(&'a str),
    /// Between a group and what follows it outside any group.
    Separator,
    /// A choice, by its place in the dropdown.
    Choice(usize),
}

impl Line<'_> {
    const fn height(self) -> f32 {
        match self {
            Self::Group(_) => SECTION_HEIGHT,
            Self::Separator => SEPARATOR_HEIGHT,
            Self::Choice(_) => ROW_HEIGHT,
        }
    }
}

fn lines(dropdown: &PageDropdown) -> Vec<Line<'_>> {
    let mut lines = Vec::with_capacity(dropdown.choices.len());
    let mut group = None;
    for (index, choice) in dropdown.choices.iter().enumerate() {
        let next = choice.group.as_deref();
        if next != group {
            lines.push(next.map_or(Line::Separator, Line::Group));
            group = next;
        }
        lines.push(Line::Choice(index));
    }
    lines
}

/// The height of the list's rows in view, out of `total`.
fn room(window: f32, field: Rect, total: f32) -> f32 {
    let space = (window - field.bottom()).max(field.y) - 3.0 * PADDING;
    let most = space
        .clamp(MIN_ROWS * ROW_HEIGHT, MAX_ROWS * ROW_HEIGHT)
        .min(window - 4.0 * PADDING);
    total.min(most)
}

/// How far to scroll, from `scroll`, so that the choice at `index` is in view. A choice that is far
/// off lands in the middle.
pub(crate) fn scroll_to(dropdown: &PageDropdown, window: f32, scroll: f32, index: usize) -> f32 {
    let lines = lines(dropdown);
    let total: f32 = lines.iter().map(|line| line.height()).sum();
    let room = room(window, dropdown.at, total);
    let Some(at) = lines
        .iter()
        .position(|line| matches!(line, Line::Choice(one) if *one == index))
    else {
        return scroll;
    };
    let top: f32 = lines[..at].iter().map(|line| line.height()).sum();
    let bottom = top + ROW_HEIGHT;
    let shown: f32 = lines[..first_line(&lines, scroll)]
        .iter()
        .map(|line| line.height())
        .sum();
    let to = if top >= shown && bottom <= shown + room {
        scroll
    } else if top < shown && shown - top <= ROW_HEIGHT + SECTION_HEIGHT {
        top
    } else if bottom > shown + room && bottom - shown - room <= ROW_HEIGHT + SECTION_HEIGHT {
        bottom - room
    } else {
        top - (room - ROW_HEIGHT) / 2.0
    };
    to.clamp(0.0, total - room)
}

/// The furthest the list scrolls.
pub(crate) fn max_scroll(dropdown: &PageDropdown, window: f32) -> f32 {
    let total: f32 = lines(dropdown).iter().map(|line| line.height()).sum();
    total - room(window, dropdown.at, total)
}

/// The first line that starts at or below `scroll`.
fn first_line(lines: &[Line<'_>], scroll: f32) -> usize {
    let mut top = 0.0;
    for (index, line) in lines.iter().enumerate() {
        if top >= scroll - 0.5 {
            return index;
        }
        top += line.height();
    }
    lines.len().saturating_sub(1)
}

impl Scene {
    pub(super) fn place_dropdown(
        &mut self,
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) {
        let (Some(dropdown), Some(list)) = (&model.dropdown, &state.dropdown) else {
            return;
        };
        let (width, height) = self.size;
        let lines = lines(dropdown);
        let total: f32 = lines.iter().map(|line| line.height()).sum();
        // An empty list has one line, to say so.
        let room = if lines.is_empty() {
            ROW_HEIGHT
        } else {
            room(height, dropdown.at, total)
        };
        let w = dropdown
            .at
            .w
            .clamp(MIN_WIDTH, MAX_WIDTH)
            .min(width - 2.0 * PADDING);
        let (rect, origin) = self.beside(dropdown.at, w, room + 2.0 * PADDING);
        let mut view = PopoverView {
            kind: PopoverKind::PageDropdown,
            rect,
            origin,
            has_header: false,
            title: "Choices".to_string(),
            subtitle: "",
            close: None,
            entries: Vec::new(),
            rows: Vec::new(),
            downloads: Vec::new(),
            empty: "Nothing to choose.",
        };
        self.add_popover_surface(&view);

        let mut y = rect.y + PADDING;
        for &line in &lines[first_line(&lines, list.scroll)..] {
            if y + line.height() > rect.bottom() - PADDING + 0.5 {
                break;
            }
            match line {
                Line::Group(label) => {
                    let label = text.fit(label, LABEL, rect.w - 44.0);
                    view.entries.push(PopoverEntry::Section(label));
                }
                Line::Separator => view.entries.push(PopoverEntry::Separator),
                Line::Choice(index) => {
                    let choice = &dropdown.choices[index];
                    let checked = dropdown.several.then(|| list.picked.contains(&choice.id));
                    let leading = if checked.is_some() { 40.0 } else { 14.0 };
                    let row = Row {
                        rect: Rect::new(rect.x + PADDING, y, w - 2.0 * PADDING, ROW_HEIGHT),
                        label: text.fit(
                            &choice.label,
                            LABEL,
                            (w - 2.0 * PADDING - leading - 14.0).max(40.0),
                        ),
                        detail: String::new(),
                        icon: None,
                        checkbox: checked,
                        switch: None,
                        enabled: choice.enabled,
                        action: RowAction::Choice(index),
                    };
                    let target = Target::Row(view.rows.len());
                    if let Some(checked) = checked {
                        self.add(target, row.rect, Role::CheckBox, row.label.clone());
                        self.set_last(row.enabled, Some(checked));
                    } else {
                        let current = dropdown.chosen.contains(&choice.id);
                        self.add(target, row.rect, Role::ListBoxOption, row.label.clone());
                        self.set_last(row.enabled, Some(current));
                    }
                    view.entries.push(PopoverEntry::Row(row.clone()));
                    view.rows.push(row);
                }
            }
            y += line.height();
        }
        self.popover = Some(view);
    }
}
