//! What Blitz draws for a page: the list of a dropdown, and pop-ups.
//!
//! A page decides how many choices there are, so only those in view are laid out.

use accesskit::Role;

use super::{
    LABEL, PopoverEntry, PopoverView, ROW_HEIGHT, Region, Row, RowAction, STATUS_TEXT, Scene,
    Target,
};
use crate::geometry::Rect;
use crate::model::{PageDropdown, UiModel};
use crate::state::{PopoverKind, UiState};
use crate::text::TextEngine;
use crate::theme;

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

const DIALOG_WIDTH: f32 = 420.0;
/// Space between a pop-up and the edge of the page.
const DIALOG_MARGIN: f32 = 16.0;
/// Space between the edge of a pop-up and what is in it.
const DIALOG_PADDING: f32 = 20.0;
const HEADING_HEIGHT: f32 = 20.0;
pub(crate) const MESSAGE_LINE: f32 = 20.0;
/// Longer messages scroll.
const MAX_MESSAGE_HEIGHT: f32 = 240.0;
const DIALOG_BUTTON_WIDTH: f32 = 96.0;

/// A page's pop-up. Only the text in it is the page's.
#[derive(Debug, Clone)]
pub struct DialogView {
    pub rect: Rect,
    /// The page, which can't be used meanwhile.
    pub page: Rect,
    pub heading: String,
    /// Where the message shows.
    pub message: Rect,
    pub scroll: f32,
    pub max_scroll: f32,
    pub field: Option<Rect>,
    pub ok: Rect,
    pub cancel: Option<Rect>,
}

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

/// The width of a pop-up's text in a window.
pub(crate) fn dialog_text_width(window: f32, bolt: bool) -> f32 {
    let covered = if bolt { theme::AI_PANEL_WIDTH } else { 0.0 };
    let most = (window - covered - 2.0 * DIALOG_MARGIN).max(DIALOG_BUTTON_WIDTH * 3.0);
    DIALOG_WIDTH.min(most) - 2.0 * DIALOG_PADDING
}

/// Who asks, in Blitz's own words. A long name loses its start, as its end tells whose it is.
pub(crate) fn dialog_heading(site: &str, width: f32, text: &mut TextEngine) -> String {
    let site = if site.is_empty() { "This page" } else { site };
    let whole = format!("{site} says");
    if text.width(&whole, STATUS_TEXT) <= width {
        return whole;
    }
    site.char_indices()
        .map(|(at, _)| format!("…{} says", &site[at..]))
        .find(|shorter| text.width(shorter, STATUS_TEXT) <= width)
        .unwrap_or(whole)
}

impl Scene {
    pub(super) fn place_dialog(&mut self, state: &UiState) {
        let Some(dialog) = &state.dialog else {
            return;
        };
        let page = self.visible_page();
        let inner = dialog.width;
        let field_height = if dialog.has_field { 44.0 + 12.0 } else { 0.0 };
        let around = DIALOG_PADDING + HEADING_HEIGHT + 10.0 + 14.0 + field_height + 44.0 + 14.0;
        let total = dialog.lines.len() as f32 * MESSAGE_LINE;
        let room = (page.h - 2.0 * DIALOG_MARGIN - around).clamp(MESSAGE_LINE, MAX_MESSAGE_HEIGHT);
        let shown = total.min(room);

        let (w, h) = (inner + 2.0 * DIALOG_PADDING, around + shown);
        let rect = Rect::new(
            (page.x + (page.w - w) / 2.0).round(),
            (page.y + ((page.h - h) / 3.0).max(DIALOG_MARGIN)).round(),
            w,
            h,
        );
        let left = rect.x + DIALOG_PADDING;
        let top = rect.y + DIALOG_PADDING + HEADING_HEIGHT + 10.0;
        let message = Rect::new(left, top, inner, shown);
        let mut y = message.bottom() + 14.0;
        // The surface, so that nothing reaches the page.
        self.regions.push(Region {
            target: None,
            rect: page,
            role: Role::AlertDialog,
            label: dialog.heading.clone(),
            enabled: true,
            selected: None,
        });
        let field = dialog.has_field.then(|| Rect::new(left, y, inner, 44.0));
        if let Some(field) = field {
            self.add(Target::DialogField, field, Role::TextInput, "Your answer");
            y += field_height;
        }
        let button = |place: f32| {
            let right = rect.right() - DIALOG_PADDING - place * (DIALOG_BUTTON_WIDTH + 8.0);
            Rect::new(right - DIALOG_BUTTON_WIDTH, y, DIALOG_BUTTON_WIDTH, 44.0)
        };
        let ok = button(if dialog.has_cancel { 1.0 } else { 0.0 });
        self.add(Target::DialogOk, ok, Role::Button, "OK");
        let cancel = dialog.has_cancel.then(|| button(0.0));
        if let Some(cancel) = cancel {
            self.add(Target::DialogCancel, cancel, Role::Button, "Cancel");
        }
        let max_scroll = total - shown;
        self.dialog = Some(DialogView {
            rect,
            page,
            heading: dialog.heading.clone(),
            message,
            scroll: dialog.scroll.clamp(0.0, max_scroll),
            max_scroll,
            field,
            ok,
            cancel,
        });
    }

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
