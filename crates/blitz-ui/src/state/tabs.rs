//! Movement in the tab strip. New tabs slide out from behind the tab before them and closed ones
//! slide back, while the rest make room or close the gap. Highlights fade with the pointer.

use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::TabId;

use crate::geometry::Rect;
use crate::model::UiModel;
use crate::motion::{self, Easing, Transition};
use crate::scene::{Scene, TAB_CLOSE_INSET, TAB_GAP, TAB_WIDTH, TabItem, Target};
use crate::state::Ui;

/// How far a selected tab's shoulder reaches over the tab before it.
const SHOULDER_OVERLAP: f32 = 6.0;

/// The most a single frame moves the slide along, so a slow frame pauses it instead of skipping it.
const LONGEST_STEP: Duration = Duration::from_millis(34);

/// Keeps the tabs the size they were when the mouse closed one, until it leaves the title bar.
/// The next tab then lands where the closed one was, with its close button under the pointer.
#[derive(Debug, Clone)]
pub(crate) struct TabHold {
    /// The tabs that are left. With any others, the hold is over.
    tabs: Vec<TabId>,
    width: f32,
    scroll: f32,
    /// The look of the closed tab, so that the close buttons of the others stay in the same place.
    pub(crate) narrow: bool,
    /// The middle of the close button of the closed tab, if that was the last one. The new last tab
    /// must have its own there too.
    close: Option<f32>,
}

impl TabHold {
    /// Width and scroll for `count` tabs starting at `left`.
    pub(crate) fn fit(&self, count: f32, left: f32) -> (f32, f32) {
        let Some(close) = self.close else {
            return (self.width, self.scroll);
        };
        // The close button is this part of the width, and that many pixels, into its tab.
        let (part, offset) = if self.narrow {
            (0.5, 0.0)
        } else {
            (1.0, -TAB_CLOSE_INSET)
        };
        let widths = count - 1.0 + part;
        let rest = left + (count - 1.0) * TAB_GAP + offset;
        let scroll = widths * self.width + rest - close;
        if scroll >= 0.0 {
            return (self.width, scroll);
        }
        // The first tab may have nothing before it that could grow.
        let width = (close - rest) / widths.max(0.01);
        (width.min(TAB_WIDTH), 0.0)
    }
}

/// The tab strip on its way to the layout in [`Scene`]. Clicks already use the final layout.
#[derive(Debug)]
pub(crate) struct TabSlide {
    /// Where each tab was drawn when the last one opened or closed.
    from: Vec<(TabId, Rect)>,
    button_from: Rect,
    /// Tabs still coming out from behind their neighbour.
    entering: Vec<TabId>,
    /// Closed tabs still going back behind theirs.
    leaving: Vec<Leaving>,
    elapsed: Duration,
    /// When the last frame was drawn. `None` until the first one, however long that takes.
    drawn: Option<Instant>,
}

#[derive(Debug)]
struct Leaving {
    /// The tab as it was last drawn.
    item: TabItem,
    /// The tab it goes behind, or `None` for the edge of the window.
    behind: Option<TabId>,
    opacity: f32,
}

/// The tab strip as it should be drawn right now.
#[derive(Debug, Clone)]
pub(crate) struct ShownTabs {
    pub(crate) tabs: Vec<ShownTab>,
    pub(crate) new_tab: Rect,
}

#[derive(Debug, Clone)]
pub(crate) struct ShownTab {
    pub(crate) item: TabItem,
    /// Nothing left of this may be drawn, so the tab stays behind its neighbour.
    pub(crate) clip_left: Option<f32>,
    pub(crate) opacity: f32,
}

/// How strongly a tab or its close button shows that the pointer is on it.
#[derive(Debug)]
pub(crate) struct HoverFade {
    target: Target,
    amount: Transition,
}

impl HoverFade {
    pub(crate) fn is_active(&self, now: Instant) -> bool {
        self.amount.is_active(now)
    }
}

/// `item` moved to `rect`, with its close button at the same distance from the right edge, or still
/// in the place of the icon.
fn moved(item: &TabItem, rect: Rect) -> TabItem {
    let mut moved = item.clone();
    moved.close.x = if item.narrow {
        rect.x + (item.close.x - item.rect.x)
    } else {
        rect.right() - (item.rect.right() - item.close.x)
    };
    moved.rect = rect;
    moved
}

impl TabSlide {
    fn show(&self, scene: &Scene) -> ShownTabs {
        let t = self.elapsed.as_secs_f32() / motion::TAB_SLIDE.as_secs_f32();
        let t = Easing::Glide.apply(t);
        let mix = |from: f32, to: f32| from + (to - from) * t;

        // Closed tabs go behind `edge`, which itself ends up at `edge_to`.
        let leave = |tabs: &mut Vec<ShownTab>, behind: Option<TabId>, edge: f32, edge_to: f32| {
            for closed in self.leaving.iter().filter(|c| c.behind == behind) {
                let from = closed.item.rect;
                let x = mix(from.x, edge_to - from.w);
                tabs.push(ShownTab {
                    item: moved(&closed.item, Rect { x, ..from }),
                    clip_left: Some(edge - SHOULDER_OVERLAP * (1.0 - t)),
                    opacity: closed.opacity * (1.0 - t),
                });
            }
        };

        let mut tabs = Vec::with_capacity(scene.tabs.len() + self.leaving.len());
        let start = scene.tabs.first().map_or(0.0, |tab| tab.rect.x);
        leave(&mut tabs, None, start, start);
        let mut edge = None;
        for tab in &scene.tabs {
            let to = tab.rect;
            let from = self.from.iter().find(|(id, _)| *id == tab.id);
            let from = from.map_or(to, |(_, rect)| *rect);
            let rect = Rect::new(mix(from.x, to.x), to.y, mix(from.w, to.w), to.h);
            tabs.push(ShownTab {
                item: moved(tab, rect),
                clip_left: edge
                    .filter(|_| self.entering.contains(&tab.id))
                    .map(|edge: f32| edge - SHOULDER_OVERLAP * t),
                opacity: 1.0,
            });
            leave(&mut tabs, Some(tab.id), rect.right(), to.right());
            edge = Some(rect.right());
        }
        ShownTabs {
            tabs,
            new_tab: Rect {
                x: mix(self.button_from.x, scene.new_tab.x),
                ..scene.new_tab
            },
        }
    }
}

impl Ui {
    /// The tab strip of `scene`, moved while a tab opens or closes.
    pub(crate) fn shown_tabs(&self, scene: &Scene) -> ShownTabs {
        if let Some(slide) = &self.tab_slide {
            return slide.show(scene);
        }
        let resting = |item: &TabItem| ShownTab {
            item: item.clone(),
            clip_left: None,
            opacity: 1.0,
        };
        ShownTabs {
            tabs: scene.tabs.iter().map(resting).collect(),
            new_tab: scene.new_tab,
        }
    }

    /// Move the slide along by the time since the last frame. The first frame shows its start.
    pub(crate) fn advance_tab_slide(&mut self, now: Instant) {
        let Some(slide) = &mut self.tab_slide else {
            return;
        };
        if let Some(drawn) = slide.drawn {
            slide.elapsed += now.saturating_duration_since(drawn).min(LONGEST_STEP);
        }
        slide.drawn = Some(now);
        if slide.elapsed >= motion::TAB_SLIDE {
            self.tab_slide = None;
        }
    }

    /// Hold the tabs in place while the mouse closes `id`.
    pub(crate) fn hold_tabs(&mut self, id: TabId) {
        let tabs = &self.scene.tabs;
        let Some(closed) = tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        let last = tabs.last().is_some_and(|tab| tab.id == id);
        self.state.tab_hold = Some(TabHold {
            tabs: tabs.iter().map(|tab| tab.id).filter(|t| *t != id).collect(),
            width: closed.rect.w,
            scroll: self.scene.tab_scroll,
            narrow: closed.narrow,
            close: last.then(|| closed.close.center().0),
        });
    }

    /// Stop holding the tabs once the pointer has left the title bar or something else changed them.
    /// Returns `true` if they were held until now.
    pub(crate) fn let_go_of_tabs(&mut self, size: (f32, f32), model: &UiModel) -> bool {
        let (x, y) = self.pointer;
        let stay = self.scene.size == size && self.scene.title_bar.contains(x, y);
        let over =
            |hold: &mut TabHold| !stay || !model.tabs.iter().map(|tab| &tab.id).eq(&hold.tabs);
        self.state.tab_hold.take_if(over).is_some()
    }

    /// Start sliding when the layout that replaced `before` has other tabs, or when the tabs were
    /// `let_go` and get their usual size back.
    pub(crate) fn slide_tabs(&mut self, before: &Scene, let_go: bool) {
        let after = &self.scene.tabs;
        let has = |tabs: &[TabItem], id: TabId| tabs.iter().any(|tab| tab.id == id);
        let kept = before.tabs.iter().filter(|tab| has(after, tab.id)).count();
        // Nothing slides when the window opens or is resized.
        if kept == 0 || before.size != self.scene.size || self.state.reduced_motion {
            self.tab_slide = None;
            return;
        }
        if kept == before.tabs.len() && kept == after.len() {
            let mut pairs = before.tabs.iter().zip(after);
            if !let_go || pairs.all(|(old, new)| old.rect == new.rect) {
                return;
            }
        }

        // Tabs that were still sliding continue from wherever they had got to.
        let shown = self.shown_tabs(before);
        let mut entering: Vec<TabId> = after
            .iter()
            .map(|tab| tab.id)
            .filter(|id| !has(&before.tabs, *id))
            .collect();
        if let Some(slide) = self.tab_slide.take() {
            entering.extend(slide.entering);
        }

        let mut leaving = Vec::new();
        let mut behind = None;
        for tab in &shown.tabs {
            if has(after, tab.item.id) {
                behind = Some(tab.item.id);
            } else {
                leaving.push(Leaving {
                    item: tab.item.clone(),
                    behind,
                    opacity: tab.opacity,
                });
            }
        }

        let mut from: Vec<(TabId, Rect)> = Vec::with_capacity(after.len());
        for tab in after {
            let known = shown.tabs.iter().find(|old| old.item.id == tab.id);
            let start = known.map_or_else(
                || Rect {
                    // Hidden behind the tab before it, right edges together.
                    x: from.last().map_or(tab.rect.x, |(_, rect)| rect.right()) - tab.rect.w,
                    ..tab.rect
                },
                |old| old.item.rect,
            );
            from.push((tab.id, start));
        }
        self.tab_slide = Some(TabSlide {
            from,
            button_from: shown.new_tab,
            entering,
            leaving,
            elapsed: Duration::ZERO,
            drawn: None,
        });
    }

    /// Follow the pointer to another tab or close button.
    pub(crate) fn fade_tab_hover(&mut self, now: Instant) {
        let pointed = match self.hovered {
            Some(Target::Tab(id)) => [Some(Target::Tab(id)), None],
            Some(Target::CloseTab(id)) => [Some(Target::Tab(id)), Some(Target::CloseTab(id))],
            _ => [None, None],
        };
        self.tab_hover
            .retain(|fade| fade.amount.target() > 0.0 || fade.is_active(now));
        for target in pointed.into_iter().flatten() {
            if !self.tab_hover.iter().any(|fade| fade.target == target) {
                self.tab_hover.push(HoverFade {
                    target,
                    amount: Transition::at(0.0),
                });
            }
        }
        for fade in &mut self.tab_hover {
            let to = if pointed.contains(&Some(fade.target)) {
                1.0
            } else {
                0.0
            };
            if fade.amount.target().to_bits() != f32::to_bits(to) {
                fade.amount.go(to, motion::HOVER, Easing::Glide, now);
            }
        }
    }

    /// From 0 to 1: whether the pointer is on a tab or its close button.
    pub(crate) fn hover_amount(&self, target: Target, now: Instant) -> f32 {
        self.tab_hover
            .iter()
            .find(|fade| fade.target == target)
            .map_or(0.0, |fade| fade.amount.value(now))
    }

    /// From 0 to 1: how much of a tab's close button shows. Sleeping tabs have a moon there and
    /// narrow ones their icon, so theirs comes up when the pointer is anywhere on the tab or the
    /// keyboard gets to it.
    pub(crate) fn close_amount(&self, tab: &TabItem, now: Instant) -> f32 {
        let focused = self.focus_visible && self.focus == Some(Target::CloseTab(tab.id));
        let always = !tab.narrow && (tab.selected || !tab.sleeping);
        if always || focused {
            1.0
        } else {
            self.hover_amount(Target::Tab(tab.id), now)
        }
    }

    /// What a press on `target` is meant for. In a narrow tab the close button comes up in the
    /// place of the icon, so a press that is quicker than that was aimed at the icon and selects the
    /// tab. While tabs are being closed one after the other, every press closes the next one.
    pub(crate) fn meant(&self, target: Target, now: Instant) -> Target {
        let Target::CloseTab(id) = target else {
            return target;
        };
        let tab = self.scene.tabs.iter().find(|tab| tab.id == id);
        let shows = tab.is_none_or(|tab| !tab.narrow || self.close_amount(tab, now) >= 0.5);
        if shows || self.state.tab_hold.is_some() {
            target
        } else {
            Target::Tab(id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NEW_TAB_URL;
    use crate::state::{UiCommand, WindowCommand};
    use crate::theme::bar;
    use blitz_runtime::blitz_core::TabState;
    use blitz_runtime::{BrowserCommand, TabSnapshot};

    const FRAME: Duration = Duration::from_millis(16);

    fn add_tab(model: &mut UiModel) {
        let id = TabId(model.tabs.iter().map(|tab| tab.id.0).max().unwrap_or(0) + 1);
        model.tabs.push(TabSnapshot {
            id,
            url: NEW_TAB_URL.to_string(),
            title: String::new(),
            state: TabState::Background,
            pinned: false,
            can_go_back: false,
            can_go_forward: false,
        });
        model.active_tab = Some(id);
    }

    fn open(count: usize) -> (Ui, UiModel) {
        let (mut ui, mut model) = (Ui::new(), UiModel::default());
        for _ in 0..count {
            add_tab(&mut model);
        }
        layout(&mut ui, &model);
        (ui, model)
    }

    fn layout(ui: &mut Ui, model: &UiModel) {
        ui.layout(1440.0, 900.0, model);
    }

    fn shown(ui: &Ui) -> ShownTabs {
        ui.shown_tabs(&ui.scene)
    }

    /// Draw `count` frames, one every 16 ms.
    fn frames(ui: &mut Ui, now: &mut Instant, count: usize) {
        for _ in 0..count {
            ui.advance_tab_slide(*now);
            *now += FRAME;
        }
    }

    /// How much of a tab sticks out from behind the one before it.
    fn visible_width(tab: &ShownTab) -> f32 {
        let left = tab.clip_left.unwrap_or(f32::MIN).max(tab.item.rect.x);
        tab.item.rect.right() - left
    }

    fn assert_at_rest(ui: &Ui) {
        assert!(ui.tab_slide.is_none());
        let end = shown(ui);
        assert_eq!(end.new_tab, ui.scene.new_tab);
        assert_eq!(end.tabs.len(), ui.scene.tabs.len());
        for (shown, tab) in end.tabs.iter().zip(&ui.scene.tabs) {
            assert_eq!(shown.item.rect, tab.rect);
            assert_eq!(shown.clip_left, None);
        }
    }

    #[test]
    fn a_new_tab_slides_out_from_behind_the_last_one() {
        // Tabs at full width, tabs that shrink to make room, and tabs that scroll.
        for count in [2, 9, 60] {
            let (mut ui, mut model) = open(count);
            assert!(ui.tab_slide.is_none(), "tabs from last time just appear");
            let before = ui.scene.clone();
            add_tab(&mut model);
            layout(&mut ui, &model);

            let start = shown(&ui);
            assert_eq!(start.new_tab, before.new_tab);
            for (shown, old) in start.tabs.iter().zip(&before.tabs) {
                assert_eq!(shown.item.rect, old.rect);
            }
            let [.., last, new] = start.tabs.as_slice() else {
                panic!("two tabs");
            };
            assert!((new.item.rect.right() - last.item.rect.right()).abs() < 0.01);
            assert_eq!(new.clip_left, Some(last.item.rect.right()));

            frames(&mut ui, &mut Instant::now(), 20);
            assert_at_rest(&ui);
        }
    }

    #[test]
    fn a_closed_tab_slides_back_while_the_rest_close_the_gap() {
        for count in [3, 9, 60] {
            for closed in [0, 1, count - 1] {
                let (mut ui, mut model) = open(count);
                let before = shown(&ui);
                let id = model.tabs.remove(closed).id;
                model.active_tab = Some(model.tabs[0].id);
                layout(&mut ui, &model);

                // At first everything is where it was, and the closed tab is still there.
                let start = shown(&ui);
                assert_eq!(start.new_tab, before.new_tab);
                assert_eq!(start.tabs.len(), count);
                for (now, old) in start.tabs.iter().zip(&before.tabs) {
                    assert_eq!(now.item.id, old.item.id);
                    assert!((now.item.rect.x - old.item.rect.x).abs() < 0.01);
                }

                let mut now = Instant::now();
                frames(&mut ui, &mut now, 6);
                let middle = shown(&ui);
                let ghost = &middle.tabs[closed];
                assert_eq!(ghost.item.id, id);
                assert!(visible_width(ghost) < ghost.item.rect.w * 0.9);
                assert!(ghost.opacity > 0.0 && ghost.opacity < 1.0);

                frames(&mut ui, &mut now, 20);
                assert_at_rest(&ui);
            }
        }
    }

    #[test]
    fn a_slow_first_frame_does_not_use_up_the_slide() {
        let (mut ui, mut model) = open(3);
        add_tab(&mut model);
        layout(&mut ui, &model);
        let start = shown(&ui).new_tab.x;
        let end = ui.scene.new_tab.x;

        // Measured on Windows: the frame after a new tab page's first one comes 99 ms later.
        let now = Instant::now() + Duration::from_millis(500);
        ui.advance_tab_slide(now);
        assert!((shown(&ui).new_tab.x - start).abs() < 0.01);
        ui.advance_tab_slide(now + Duration::from_millis(99));
        let progress = (shown(&ui).new_tab.x - start) / (end - start);
        assert!(progress > 0.0 && progress < 0.5, "{progress}");
        assert!(ui.next_frame(now).is_some());
    }

    #[test]
    fn opening_and_closing_quickly_does_not_make_tabs_jump() {
        let (mut ui, mut model) = open(4);
        let mut now = Instant::now();
        // Two new tabs, then two closed ones, each before the last movement is over.
        for step in 0..4 {
            if step < 2 {
                add_tab(&mut model);
            } else {
                model.tabs.remove(1);
            }
            let before = shown(&ui);
            layout(&mut ui, &model);
            let after = shown(&ui);
            assert!((after.new_tab.x - before.new_tab.x).abs() < 0.01);
            for old in &before.tabs {
                let same = after.tabs.iter().find(|tab| tab.item.id == old.item.id);
                let same = same.expect("a closed tab stays until it is out of sight");
                assert!((same.item.rect.x - old.item.rect.x).abs() < 0.01);
                assert!((same.opacity - old.opacity).abs() < 0.01);
            }
            frames(&mut ui, &mut now, 4);
        }
        frames(&mut ui, &mut now, 20);
        assert_at_rest(&ui);
    }

    /// Move the pointer there and wait until the close button has come up.
    fn point_at(ui: &mut Ui, (x, y): (f32, f32), now: &mut Instant) {
        ui.pointer_moved(x, y, *now);
        *now += motion::HOVER;
    }

    /// Click, and close the tab whose close button was hit, like the app does.
    fn click_close(ui: &mut Ui, model: &mut UiModel, now: Instant) {
        assert!(ui.pointer_down(1, false, model, now).is_empty());
        let commands = ui.pointer_up(model, now);
        let [UiCommand::Browser(BrowserCommand::CloseTab(id))] = commands.as_slice() else {
            panic!("not on a close button: {commands:?}");
        };
        let index = model.tabs.iter().position(|tab| tab.id == *id);
        let index = index.expect("still open");
        model.tabs.remove(index);
        if model.active_tab == Some(*id) {
            let next = index.min(model.tabs.len() - 1);
            model.active_tab = Some(model.tabs[next].id);
        }
        layout(ui, model);
    }

    #[test]
    fn clicking_in_one_spot_closes_one_tab_after_another() {
        // Tabs at full width, shrunken tabs, tiny tabs, and more tabs than fit.
        for count in [6, 12, 20, 60] {
            for (first, active) in [(1, 0), (1, 1), (1, 3), (count - 3, 0), (count - 1, 0)] {
                let (mut ui, mut model) = open(count);
                model.active_tab = Some(model.tabs[active].id);
                ui.state.tab_scroll = 0.0;
                layout(&mut ui, &model);
                if first > count / 2 {
                    // Bring the end of a long strip into view.
                    model.active_tab = Some(model.tabs[count - 1].id);
                    layout(&mut ui, &model);
                }
                let width = ui.scene.tabs[0].rect.w;
                // Full-width tabs cannot grow to reach the pointer once the last one is gone.
                let clicks = if width < TAB_WIDTH { 5 } else { count - first };
                let mut now = Instant::now();
                let close = ui.scene.tabs[first].close.center();
                point_at(&mut ui, close, &mut now);
                for _ in 0..clicks {
                    click_close(&mut ui, &mut model, now);
                    // Faster than the slide.
                    frames(&mut ui, &mut now, 5);
                }
                assert_eq!(model.tabs.len(), count - clicks);
            }
        }
    }

    #[test]
    fn tabs_grow_again_when_the_pointer_leaves_the_title_bar() {
        let (mut ui, mut model) = open(12);
        let width = |ui: &Ui| ui.scene.tabs[0].rect.w;
        let before = width(&ui);
        let mut now = Instant::now();
        let (x, y) = ui.scene.tabs[2].close.center();
        point_at(&mut ui, (x, y), &mut now);
        for _ in 0..3 {
            click_close(&mut ui, &mut model, now);
        }
        frames(&mut ui, &mut now, 20);
        assert_at_rest(&ui);
        assert!((width(&ui) - before).abs() < 0.01);

        // Moving along the tabs keeps them; leaving lets them slide to their usual size.
        ui.pointer_moved(x + 300.0, y, now);
        layout(&mut ui, &model);
        assert!((width(&ui) - before).abs() < 0.01);
        assert!(!ui.wants_layout());
        ui.pointer_moved(x + 300.0, 500.0, now);
        assert!(ui.wants_layout());
        layout(&mut ui, &model);
        assert!(!ui.wants_layout());
        assert!(width(&ui) > before + 10.0);
        assert!((shown(&ui).tabs[0].item.rect.w - before).abs() < 0.01);
        frames(&mut ui, &mut now, 20);
        assert_at_rest(&ui);

        // So does a new tab.
        let close = ui.scene.tabs[2].close.center();
        point_at(&mut ui, close, &mut now);
        click_close(&mut ui, &mut model, now);
        let held = width(&ui);
        add_tab(&mut model);
        add_tab(&mut model);
        layout(&mut ui, &model);
        assert!(ui.state.tab_hold.is_none() && width(&ui) < held);
    }

    #[test]
    fn a_second_quick_click_after_the_last_tab_does_not_maximize() {
        let (mut ui, mut model) = open(3);
        let now = Instant::now();
        let (x, y) = ui.scene.tabs[2].close.center();
        ui.pointer_moved(x, y, now);
        click_close(&mut ui, &mut model, now);
        let toggle = |commands: Vec<UiCommand>| {
            matches!(
                commands[..],
                [UiCommand::Window(WindowCommand::ToggleMaximize)]
            )
        };
        assert!(!toggle(ui.pointer_down(2, false, &model, now)));
        // A real double click there still does.
        ui.pointer_down(1, false, &model, now);
        assert!(toggle(ui.pointer_down(2, false, &model, now)));
    }

    #[test]
    fn nothing_slides_with_reduced_motion() {
        let (mut ui, mut model) = open(3);
        ui.state.reduced_motion = true;
        add_tab(&mut model);
        layout(&mut ui, &model);
        assert_at_rest(&ui);
        model.tabs.remove(0);
        layout(&mut ui, &model);
        assert_at_rest(&ui);
    }

    #[test]
    fn highlights_fade_from_one_tab_to_the_next() {
        let (mut ui, _) = open(4);
        let now = Instant::now();
        let [a, b] = [0, 1].map(|index| (ui.scene.tabs[index].id, ui.scene.tabs[index].rect));
        let amount = |ui: &Ui, id, at| ui.hover_amount(Target::Tab(id), at);

        ui.pointer_moved(a.1.x + 40.0, a.1.y + 20.0, now);
        assert!(amount(&ui, a.0, now) < 0.01);
        let half = now + motion::HOVER / 4;
        assert!((0.1..0.9).contains(&amount(&ui, a.0, half)));
        assert!(ui.next_frame(half).is_some());

        let later = now + motion::HOVER;
        ui.pointer_moved(b.1.x + 40.0, b.1.y + 20.0, later);
        let half = later + motion::HOVER / 4;
        assert!((0.1..0.9).contains(&amount(&ui, a.0, half)));
        assert!((0.1..0.9).contains(&amount(&ui, b.0, half)));

        // The close button belongs to its tab, so the tab stays highlighted.
        let close = ui.scene.tabs[1].close.center();
        let end = later + motion::HOVER;
        ui.pointer_moved(close.0, close.1, end);
        let end = end + motion::HOVER;
        assert!(amount(&ui, a.0, end) < 0.01 && amount(&ui, b.0, end) > 0.99);
        assert!(ui.hover_amount(Target::CloseTab(b.0), end) > 0.99);
    }

    #[test]
    fn pointing_anywhere_on_a_tab_shows_its_close_button() {
        // Sleeping tabs at full width, and tabs with only room for their icon.
        for count in [4, 40] {
            let (mut ui, mut model) = open(count);
            if count == 4 {
                let all = ui.scene.tabs.iter();
                let mut amounts = all.map(|tab| ui.close_amount(tab, Instant::now()));
                assert!(
                    amounts.all(|amount| amount > 0.99),
                    "awake tabs always have one"
                );
                for tab in &mut model.tabs[..count - 1] {
                    tab.state = TabState::Hibernated;
                    tab.url = "https://example.com".to_string();
                }
                layout(&mut ui, &model);
            }
            let mut now = Instant::now();
            let shown = |ui: &Ui, now| -> Vec<bool> {
                let tabs = ui.scene.tabs.iter();
                tabs.map(|tab| ui.close_amount(tab, now) > 0.99).collect()
            };
            let only = |indices: &[usize]| -> Vec<bool> {
                (0..count).map(|index| indices.contains(&index)).collect()
            };
            // The selected tab always has its close button, unless its icon needs the place.
            let last = count - 1;
            let resting: &[usize] = if count == 4 { &[last] } else { &[] };
            assert_eq!(shown(&ui, now), only(resting));

            let index = count - 3;
            let tab = ui.scene.tabs[index].clone();
            for x in [tab.rect.x + 2.0, tab.rect.center().0, tab.close.center().0] {
                ui.pointer_moved(x, tab.rect.y + 20.0, now);
                now += motion::HOVER;
                assert_eq!(shown(&ui, now), only(&[&[index], resting].concat()));
            }
            ui.pointer_moved(720.0, 600.0, now);
            now += motion::HOVER;
            assert_eq!(shown(&ui, now), only(resting));
        }
    }

    #[test]
    fn a_truncated_title_keeps_the_icon_separate_from_close() {
        let (mut ui, model) = open(13);
        let tab = ui.scene.tabs[0].clone();
        assert!(!tab.title.is_empty() && tab.rect.w < bar(120.0));
        let x = tab.rect.x + tab.icon_x + bar(8.0);
        let y = tab.rect.center().1;
        let now = Instant::now();
        ui.pointer_moved(x, y, now);
        let now = now + motion::HOVER;
        assert!(tab.close.x > x + bar(8.0));
        assert_eq!(
            ui.pointer_down(1, false, &model, now),
            [UiCommand::Browser(BrowserCommand::ActivateTab(tab.id))]
        );
    }

    #[test]
    fn a_quick_press_on_the_icon_of_a_narrow_tab_selects_it() {
        let (mut ui, model) = open(40);
        let tab = ui.scene.tabs[ui.scene.tabs.len() - 3].clone();
        assert!(tab.narrow && !tab.selected);
        let (x, y) = tab.close.center();
        let now = Instant::now();
        ui.pointer_moved(x, y, now);
        // The icon is still there.
        let commands = ui.pointer_down(1, false, &model, now);
        let select = BrowserCommand::ActivateTab(tab.id);
        assert_eq!(commands, [UiCommand::Browser(select)]);
        assert_eq!(ui.pointer_up(&model, now), []);
        // Now the close button has taken its place.
        let now = now + motion::HOVER;
        assert_eq!(ui.pointer_down(1, false, &model, now), []);
        let close = BrowserCommand::CloseTab(tab.id);
        assert_eq!(ui.pointer_up(&model, now), [UiCommand::Browser(close)]);
    }
}
