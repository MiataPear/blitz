//! The agents' own cursors on a page.
//!
//! Agents point at page elements, not pixels, so a cursor stays on its element when the window
//! changes size.

use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::TabId;

use crate::geometry::Rect;
use crate::motion::{EXIT, Easing};

/// How long a cursor travels to its next element. Slower than the interface's own motion, so
/// people can follow what an agent is about to touch.
pub const TRAVEL: Duration = Duration::from_millis(600);
/// The ring after a click.
pub const CLICK: Duration = Duration::from_millis(280);
/// How far a cursor's path bends, as a share of its length.
const BEND: f32 = 0.08;

/// One agent's cursor. Points are relative to the page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageCursor {
    /// Index into the task's agents.
    pub agent: usize,
    pub tab: TabId,
    pub element: String,
    clicks: bool,
    /// Where it set off from; `None` when that was never on screen.
    from: Option<(f32, f32)>,
    started: Instant,
    /// How far along it was when the task paused.
    held: Option<Duration>,
    /// When it began to fade out.
    leaving: Option<Instant>,
}

impl PageCursor {
    #[must_use]
    pub const fn new(
        agent: usize,
        tab: TabId,
        element: String,
        clicks: bool,
        from: Option<(f32, f32)>,
        now: Instant,
    ) -> Self {
        Self {
            agent,
            tab,
            element,
            clicks,
            from,
            started: now,
            held: None,
            leaving: None,
        }
    }

    /// Where on an element the tip rests: in the middle, which is where agents press.
    #[must_use]
    pub fn tip(element: Rect) -> (f32, f32) {
        element.center()
    }

    fn elapsed(&self, now: Instant) -> Duration {
        self.held
            .unwrap_or_else(|| now.saturating_duration_since(self.started))
    }

    /// Where the tip is on its way to `to`. With `still`, it is already there.
    #[must_use]
    pub fn position(&self, to: (f32, f32), still: bool, now: Instant) -> (f32, f32) {
        let Some(from) = self.from.filter(|_| !still) else {
            return to;
        };
        let raw = self.elapsed(now).as_secs_f32() / TRAVEL.as_secs_f32();
        let t = Easing::InOut.apply(raw.min(1.0));
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        // A hand moves in a slight curve, not along a ruler.
        let bend = (t * std::f32::consts::PI).sin() * BEND;
        (from.0 + dx * t + dy * bend, from.1 + dy * t - dx * bend)
    }

    /// Whether it has reached its element.
    #[must_use]
    pub fn arrived(&self, now: Instant) -> bool {
        self.elapsed(now) >= TRAVEL
    }

    /// Progress of the ring after a click, in `0.0..1.0`, while it shows.
    #[must_use]
    pub fn click(&self, now: Instant) -> Option<f32> {
        let since = self.elapsed(now).checked_sub(TRAVEL)?;
        (self.clicks && since < CLICK).then(|| since.as_secs_f32() / CLICK.as_secs_f32())
    }

    #[must_use]
    pub const fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Stop where it is, or carry on from there.
    pub fn hold(&mut self, hold: bool, now: Instant) {
        match (hold, self.held) {
            (true, None) => self.held = Some(self.elapsed(now)),
            (false, Some(held)) => {
                self.started = now.checked_sub(held).unwrap_or(now);
                self.held = None;
            }
            _ => {}
        }
    }

    pub fn leave(&mut self, now: Instant) {
        self.leaving.get_or_insert(now);
    }

    #[must_use]
    pub const fn is_leaving(&self) -> bool {
        self.leaving.is_some()
    }

    #[must_use]
    pub fn opacity(&self, now: Instant) -> f32 {
        self.leaving.map_or(1.0, |since| {
            let gone = now.saturating_duration_since(since).as_secs_f32() / EXIT.as_secs_f32();
            (1.0 - gone).max(0.0)
        })
    }

    /// Faded out completely.
    #[must_use]
    pub fn is_gone(&self, now: Instant) -> bool {
        self.leaving
            .is_some_and(|since| now.saturating_duration_since(since) >= EXIT)
    }

    /// Whether it needs new frames.
    #[must_use]
    pub fn moves(&self, now: Instant) -> bool {
        let busy = TRAVEL + if self.clicks { CLICK } else { Duration::ZERO };
        self.leaving.is_some() || (self.held.is_none() && self.elapsed(now) < busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor(now: Instant) -> PageCursor {
        let from = Some((0.0, 0.0));
        PageCursor::new(0, TabId(1), "submit".to_string(), true, from, now)
    }

    #[test]
    fn travels_clicks_and_then_rests() {
        let now = Instant::now();
        let cursor = cursor(now);
        let to = (300.0, 100.0);
        assert_eq!(cursor.position(to, false, now), (0.0, 0.0));
        assert_eq!(cursor.position(to, true, now), to, "no motion when reduced");
        assert!(!cursor.arrived(now) && cursor.click(now).is_none());

        let there = now + TRAVEL;
        let (x, y) = cursor.position(to, false, there);
        assert!((x - to.0).abs() < 0.01 && (y - to.1).abs() < 0.01);
        assert!(cursor.arrived(there) && cursor.click(there).is_some());
        assert!(cursor.moves(there));
        assert!(!cursor.moves(there + CLICK), "rests without new frames");
    }

    #[test]
    fn rests_where_agents_press() {
        let button = Rect::new(20.0, 40.0, 60.0, 20.0);
        assert_eq!(PageCursor::tip(button), (50.0, 50.0));
    }

    #[test]
    fn a_pause_freezes_it_mid_way_and_resuming_carries_on() {
        let now = Instant::now();
        let mut cursor = cursor(now);
        let to = (300.0, 100.0);
        let half = now + TRAVEL / 2;
        let before = cursor.position(to, false, half);
        cursor.hold(true, half);
        let later = half + Duration::from_secs(60);
        assert_eq!(cursor.position(to, false, later), before);
        assert!(!cursor.moves(later));
        cursor.hold(false, later);
        assert_eq!(cursor.position(to, false, later), before);
        assert!(cursor.arrived(later + TRAVEL / 2));
    }

    #[test]
    fn fades_out_once() {
        let now = Instant::now();
        let mut cursor = cursor(now);
        cursor.leave(now);
        cursor.leave(now + EXIT / 2);
        assert!(cursor.moves(now) && cursor.opacity(now) > 0.99);
        assert!(cursor.is_gone(now + EXIT));
    }
}
