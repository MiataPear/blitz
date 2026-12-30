//! Adding, changing and removing shortcuts, and how the others make room.

use std::time::Instant;

use blitz_runtime::blitz_config::Shortcut;

use super::{PopoverKind, Ui, UiCommand};
use crate::field::TextField;
use crate::geometry::Rect;
use crate::model::{MAX_SHORTCUTS, UiModel, host, web_address};
use crate::motion::{self, Easing, Transition};
use crate::scene::{Scene, ShortcutTile, StartPage, Target};

/// Longer names are cut off when they are saved.
const MAX_NAME: usize = 80;

/// What has been typed into the form.
#[derive(Debug, Clone, Default)]
pub struct ShortcutForm {
    pub name: TextField,
    pub address: TextField,
    /// Why it could not be saved.
    pub(crate) problem: Option<&'static str>,
}

/// The new tab page on its way to the layout in [`Scene`].
#[derive(Debug)]
pub(crate) struct ShortcutSlide {
    /// How far the clock and the search field were from where they go.
    offset: f32,
    /// Where each shortcut was.
    from: Vec<(String, Rect)>,
    leaving: Vec<ShortcutTile>,
    progress: Transition,
}

/// A shortcut as it should be drawn right now.
#[derive(Debug, Clone)]
pub(crate) struct ShownTile {
    pub(crate) tile: ShortcutTile,
    /// 1 when it is completely there.
    pub(crate) amount: f32,
}

impl ShortcutSlide {
    pub(crate) fn is_active(&self, now: Instant) -> bool {
        self.progress.is_active(now)
    }
}

impl Ui {
    /// How far to move the clock and the search field, and all shortcuts.
    pub(crate) fn shown_shortcuts(&self, start: &StartPage, now: Instant) -> (f32, Vec<ShownTile>) {
        let shown = |tile: &ShortcutTile, amount| ShownTile {
            tile: tile.clone(),
            amount,
        };
        let Some(slide) = self.shortcut_slide.as_ref().filter(|s| s.is_active(now)) else {
            return (0.0, start.shortcuts.iter().map(|t| shown(t, 1.0)).collect());
        };
        let t = slide.progress.value(now);
        let leaving = slide.leaving.iter().map(|tile| shown(tile, 1.0 - t));
        let staying = start.shortcuts.iter().map(|tile| {
            let Some((_, from)) = slide.from.iter().find(|(url, _)| *url == tile.url) else {
                return shown(tile, t);
            };
            let mut moved = shown(tile, 1.0);
            moved.tile.rect.x = from.x + (tile.rect.x - from.x) * t;
            moved.tile.rect.y = from.y + (tile.rect.y - from.y) * t;
            moved
        });
        (slide.offset * (1.0 - t), leaving.chain(staying).collect())
    }

    /// Start moving when shortcuts came or went since `before`.
    pub(super) fn slide_shortcuts(&mut self, before: &Scene, now: Instant) {
        let (Some(old), Some(new)) = (&before.start, &self.scene.start) else {
            self.shortcut_slide = None;
            return;
        };
        if before.page != self.scene.page || self.state.reduced_motion {
            self.shortcut_slide = None;
            return;
        }
        let urls = new.shortcuts.iter().map(|tile| &tile.url);
        if urls.eq(old.shortcuts.iter().map(|tile| &tile.url)) {
            return;
        }
        let within = |tiles: &[ShortcutTile], url: &str| tiles.iter().any(|t| t.url == url);
        let (offset, shown) = self.shown_shortcuts(old, now);
        let (staying, mut leaving): (Vec<_>, Vec<_>) = shown
            .into_iter()
            .map(|shown| shown.tile)
            .partition(|tile| within(&new.shortcuts, &tile.url));
        // Those that were already on their way out are gone.
        leaving.retain(|tile| within(&old.shortcuts, &tile.url));
        let mut progress = Transition::at(0.0);
        progress.go(1.0, motion::MOVE, Easing::Glide, now);
        self.shortcut_slide = Some(ShortcutSlide {
            offset: old.search.y + offset - new.search.y,
            from: staying.into_iter().map(|t| (t.url, t.rect)).collect(),
            leaving,
            progress,
        });
    }

    /// Open the form for a new shortcut, or for the one at `index`. If it is open, close it.
    pub(super) fn open_shortcut_form(
        &mut self,
        index: Option<usize>,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        let kind = PopoverKind::Shortcut(index);
        let opens = self.state.popover != Some(kind);
        if opens {
            let mut form = ShortcutForm::default();
            if let Some(shortcut) = index.and_then(|index| model.shortcuts.get(index)) {
                form.name.set(&shortcut.name);
                form.name.select_all();
                form.address.set(&shortcut.url);
            }
            self.state.shortcut = form;
        }
        let trigger = index.map_or(Target::AddShortcut, Target::Shortcut);
        let commands = self.toggle_popover(kind, trigger, now);
        if opens {
            self.focus_on(Target::ShortcutName, false, model, now);
        }
        commands
    }

    /// Keep what the form says, or say why that is not possible.
    pub(super) fn save_shortcut(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        let Some(PopoverKind::Shortcut(index)) = self.state.popover else {
            return Vec::new();
        };
        let form = &self.state.shortcut;
        let taken = |url: &str| {
            let same = |other: &str| other.trim_end_matches('/') == url.trim_end_matches('/');
            let mut others = model.shortcuts.iter().enumerate();
            others.any(|(at, other)| Some(at) != index && same(&other.url))
        };
        let url = match web_address(form.address.text()) {
            Some(url) if !taken(&url) => url,
            wrong => {
                self.state.shortcut.problem = Some(if wrong.is_some() {
                    "Already a shortcut"
                } else {
                    "Enter a web address"
                });
                self.state.shortcut.address.select_all();
                self.focus_on(Target::ShortcutAddress, false, model, now);
                return Vec::new();
            }
        };
        let mut name: String = form.name.text().trim().chars().take(MAX_NAME).collect();
        if name.is_empty() {
            name = host(&url).to_string();
        }
        let mut shortcuts = model.shortcuts.clone();
        let shortcut = Shortcut { name, url };
        if let Some(old) = index.and_then(|index| shortcuts.get_mut(index)) {
            *old = shortcut;
        } else if shortcuts.len() < MAX_SHORTCUTS {
            shortcuts.push(shortcut);
        }
        // People who use the keyboard go on from what opened the form.
        let trigger = self.popover_trigger.filter(|_| self.focus_visible);
        self.close_popover(now);
        self.blur();
        if let Some(trigger) = trigger {
            self.focus_on(trigger, true, model, now);
        }
        vec![UiCommand::SetShortcuts(shortcuts)]
    }

    pub(super) fn remove_shortcut(
        &mut self,
        index: usize,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        self.close_popover(now);
        self.blur();
        let mut shortcuts = model.shortcuts.clone();
        if index >= shortcuts.len() {
            return Vec::new();
        }
        shortcuts.remove(index);
        vec![UiCommand::SetShortcuts(shortcuts)]
    }
}
