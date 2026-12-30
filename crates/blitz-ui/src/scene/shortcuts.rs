//! The shortcuts on the new tab page, and the form that adds or changes one.

use accesskit::Role;

use super::{BODY_TEXT, FormField, PopoverView, Scene, Target};
use crate::geometry::Rect;
use crate::icons::Icon;
use crate::model::{MAX_SHORTCUTS, UiModel, shortcut_icon};
use crate::state::{PopoverKind, UiState};
use crate::text::TextEngine;

/// Diameter of the circle behind an icon.
pub(crate) const TILE: f32 = 48.0;
/// The part of a shortcut that can be clicked, which is wider than its circle.
const TILE_WIDTH: f32 = 70.0;
/// Shortcuts stay together when there are only a few of them.
const MOST_PITCH: f32 = 130.0;
/// More than this many go in two rows.
const ONE_ROW: usize = 6;
const ROW_GAP: f32 = 12.0;

const FORM_WIDTH: f32 = 340.0;
const FORM_HEIGHT: f32 = 218.0;
const FIELD: f32 = 44.0;

/// One shortcut, or the button that adds one.
#[derive(Debug, Clone, PartialEq)]
pub struct ShortcutTile {
    pub target: Target,
    pub rect: Rect,
    /// Empty for the button.
    pub url: String,
    pub label: String,
    /// Sites without an icon show the first letter of their name.
    pub icon: Option<Icon>,
}

/// The open form.
#[derive(Debug, Clone)]
pub struct ShortcutFormView {
    pub fields: [FormField; 2],
    pub save: Rect,
    pub save_label: &'static str,
    /// Missing while adding one.
    pub remove: Option<Rect>,
    pub problem: Option<&'static str>,
}

fn count(model: &UiModel) -> usize {
    let button = usize::from(model.shortcuts.len() < MAX_SHORTCUTS);
    model.shortcuts.len() + button
}

fn columns(count: usize) -> usize {
    if count <= ONE_ROW {
        count
    } else {
        count.div_ceil(2)
    }
}

fn row_height(state: &UiState) -> f32 {
    if state.minimal_shortcuts { 62.0 } else { 76.0 }
}

/// How tall all shortcuts are together.
pub(super) fn height(model: &UiModel, state: &UiState) -> f32 {
    let rows = if count(model) > ONE_ROW { 2.0 } else { 1.0 };
    rows * row_height(state) + (rows - 1.0) * ROW_GAP
}

impl Scene {
    /// Put the shortcuts below `top`, centred under the search field.
    pub(super) fn place_shortcuts(
        &mut self,
        (search, top): (Rect, f32),
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) -> Vec<ShortcutTile> {
        let count = count(model);
        let columns = columns(count);
        // The outer two of a full row end where the search field does.
        let pitch = ((search.w - TILE) / (columns.max(2) - 1) as f32).min(MOST_PITCH);
        let h = row_height(state);
        let mut tiles = Vec::with_capacity(count);
        for index in 0..count {
            let (row, column) = (index / columns, index % columns);
            let in_row = (count - row * columns).min(columns);
            let from_middle = column as f32 - (in_row - 1) as f32 / 2.0;
            let rect = Rect::new(
                search.center().0 + from_middle * pitch - TILE_WIDTH / 2.0,
                top + row as f32 * (h + ROW_GAP),
                TILE_WIDTH,
                h,
            );
            let (target, name, url, icon, role) = if let Some(shortcut) = model.shortcuts.get(index)
            {
                let icon = shortcut_icon(&shortcut.url);
                let (name, url) = (shortcut.name.as_str(), shortcut.url.as_str());
                (Target::Shortcut(index), name, url, icon, Role::Link)
            } else {
                let icon = Some(Icon::Plus);
                (Target::AddShortcut, "Add shortcut", "", icon, Role::Button)
            };
            self.add(target, rect, role, name);
            tiles.push(ShortcutTile {
                target,
                rect,
                url: url.to_string(),
                label: text.fit(name, BODY_TEXT, pitch - 10.0),
                icon,
            });
        }
        tiles
    }

    /// Open the form below the shortcut it is about, or above it where it would not fit.
    pub(super) fn place_shortcut_form(
        &mut self,
        editing: Option<usize>,
        state: &UiState,
        text: &mut TextEngine,
    ) {
        let (width, height) = self.size;
        let target = editing.map_or(Target::AddShortcut, Target::Shortcut);
        let (cx, cy) = self.page.center();
        let around = self
            .region(target)
            .map_or(Rect::centered(cx, cy, TILE, TILE), |region| Rect {
                h: TILE,
                ..region.rect
            });
        let cx = around.center().0;
        let below = around.bottom() + 8.0;
        let up = below + FORM_HEIGHT > height - 8.0;
        let y = if up {
            (around.y - 8.0 - FORM_HEIGHT).max(8.0)
        } else {
            below
        };
        let x = (cx - FORM_WIDTH / 2.0).clamp(8.0, (width - FORM_WIDTH - 8.0).max(8.0));
        let rect = Rect::new(x, y, FORM_WIDTH, FORM_HEIGHT);

        let field = |target, label, placeholder, top| FormField {
            target,
            rect: rect.child(16.0, top, FORM_WIDTH - 32.0, FIELD),
            label,
            placeholder,
        };
        let fields = [
            field(Target::ShortcutName, "Name", "Optional", 56.0),
            field(Target::ShortcutAddress, "Address", "example.com", 108.0),
        ];
        let (title, save_label) = if editing.is_some() {
            ("Edit shortcut", "Save")
        } else {
            ("Add shortcut", "Add")
        };
        let mut button = |label| (text.width(label, BODY_TEXT) + 36.0).ceil();
        let save = rect.child(16.0, 162.0, button(save_label), FIELD);
        let remove = editing.map(|_| {
            let w = button("Remove");
            rect.child(FORM_WIDTH - 16.0 - w, 162.0, w, FIELD)
        });
        let problem = state.shortcut.problem;
        let view = PopoverView {
            kind: PopoverKind::Shortcut(editing),
            rect,
            origin: (cx, if up { rect.bottom() } else { rect.y }),
            has_header: true,
            title: title.to_string(),
            subtitle: "",
            close: Some(rect.child(FORM_WIDTH - 52.0, 8.0, 44.0, 44.0)),
            entries: Vec::new(),
            rows: Vec::new(),
            downloads: Vec::new(),
            empty: "",
            form: Some(ShortcutFormView {
                fields: fields.clone(),
                save,
                save_label,
                remove,
                problem,
            }),
        };
        self.add_popover_surface(&view);
        for field in &fields {
            let label = match problem {
                Some(problem) if field.target == Target::ShortcutAddress => {
                    format!("{}. {problem}", field.label)
                }
                _ => field.label.to_string(),
            };
            self.add(field.target, field.rect, Role::TextInput, label);
        }
        self.add(Target::SaveShortcut, save, Role::Button, save_label);
        if let Some(remove) = remove {
            self.add(Target::RemoveShortcut, remove, Role::Button, "Remove");
        }
        self.popover = Some(view);
    }
}
