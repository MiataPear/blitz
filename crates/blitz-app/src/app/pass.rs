//! What the event loop does each time it has seen to everything that came in. The window is only one
//! that can do it, so that tests go through the same code.

use blitz_runtime::EngineSync;
#[cfg(feature = "capture")]
use blitz_runtime::blitz_core::TabId;
#[cfg(feature = "capture")]
use blitz_ui::{AgentCommand, AgentEvent};
use std::time::Instant;

use super::agents::Bolt;
#[cfg(feature = "capture")]
use crate::demo::{Cue, TAB_GONE};

/// Whether a window of this size gets anything painted. A minimized one has no size.
pub(super) const fn can_paint(is_visible: bool, size: (u32, u32)) -> bool {
    is_visible && size.0 > 0 && size.1 > 0
}

/// When the event loop wakes up if nothing happens before, and whether to paint now. `due` is when
/// tasks, pages or the clock need it, whether anybody can see them or not. `frame` is when the
/// interface needs its next frame, and `page_frame` when a moving page does. Neither ever comes while
/// the window can't paint, so waiting for one would keep the loop awake.
pub(super) fn wake_up(
    due: Instant,
    frame: Option<Instant>,
    page_frame: Option<Instant>,
    can_paint: bool,
    now: Instant,
) -> (Instant, bool) {
    if !can_paint {
        return (due, false);
    }
    let paints_now = frame.is_some_and(|at| at <= now);
    let frames = [frame.filter(|_| !paints_now), page_frame];
    let wake = frames.into_iter().flatten().fold(due, Instant::min);
    (wake, paints_now)
}

/// Whoever shows Blitz.
pub(super) trait Host {
    fn bolt(&mut self) -> Bolt<'_>;

    /// Lay out again and show it.
    fn refresh(&mut self);

    /// Show what is new of the page alone.
    fn show_page(&mut self, sync: &EngineSync);

    /// Whether a new frame of the page gets painted for the person to see.
    fn paints_page(&self) -> bool;

    /// Pump the engine, and show or pass on what it has to say.
    fn sync_engine(&mut self) {
        let mut sync = self.bolt().backend.spin_and_sync();
        if sync.ui_changed {
            // First, so that what the page asks for is placed on what is on screen now.
            self.refresh();
        }
        if sync.frame_ready && !self.paints_page() {
            self.bolt().take_frame();
        }
        let has_news = !sync.page.is_empty();
        self.bolt().take_in(&mut sync);
        if has_news {
            self.refresh();
        } else if !sync.ui_changed {
            self.show_page(&sync);
        }
    }

    /// Go on with the demo, and let pages and tasks answer each other until there is nothing new.
    /// What the engine has to say comes first, so that nobody is taken to be late who isn't.
    fn pass(&mut self) {
        #[cfg(feature = "capture")]
        {
            self.bolt().play_demo();
            if *self.bolt().stale {
                self.refresh();
            }
        }
        // The page may have more to say each time, and the window has to go on too.
        for _ in 0..8 {
            if self.bolt().backend.needs_sync() {
                self.sync_engine();
            }
            self.bolt().catch_up();
            if !self.bolt().backend.needs_sync() {
                break;
            }
        }
        if *self.bolt().stale {
            self.refresh();
        }
    }
}

impl Bolt<'_> {
    /// When the next pass is due, if nothing else happens before.
    pub(super) fn wakes_at(&self) -> Option<Instant> {
        if self.backend.needs_sync() {
            return Some(self.now);
        }
        let wakes = [self.backend.wakes_at(), self.runner.next_wake()];
        #[cfg(feature = "capture")]
        let wakes = wakes.into_iter().chain([self.demo.next()]);
        wakes.into_iter().flatten().min()
    }
}

#[cfg(feature = "capture")]
impl Bolt<'_> {
    pub(super) fn demo_command(&mut self, command: &AgentCommand) {
        if let AgentCommand::OpenFile(name) = command {
            self.ui.show_note(format!(
                "{name} is a sample from the demo, so there’s no file to open."
            ));
        }
        let tab = self.demo_tab();
        if let Some(reply) = self.demo.command(command, tab, self.now) {
            self.ui.agent_event(reply, self.now);
        }
    }

    /// The sample page's tab, if Bolt may use it.
    fn demo_tab(&self) -> Option<TabId> {
        let shared = &self.ui.state.shared_tabs;
        let tabs = &self.backend.model.tabs;
        let tab = tabs
            .iter()
            .find(|tab| tab.url == blitz_ui::EXPENSES_URL && shared.contains(&tab.id));
        tab.map(|tab| tab.id)
    }

    /// Show whatever the demo script has reached.
    fn play_demo(&mut self) {
        let working = self.ui.state.active_task().is_some();
        if working && self.demo.tab().is_some() && self.demo.tab() != self.demo_tab() {
            // Closed, taken to another address, or no longer shared.
            self.demo.stop();
            let result = TAB_GONE.to_string();
            let event = AgentEvent::Finished { result };
            self.ui.agent_event(event, self.now);
            *self.stale = true;
            return;
        }
        for cue in self.demo.poll(self.now) {
            *self.stale = true;
            match cue {
                Cue::Agent(event) => self.ui.agent_event(event, self.now),
                Cue::Page(change) => {
                    if let Some(page) = &mut self.backend.model.expenses {
                        change.apply(page);
                    }
                }
            }
        }
    }
}
