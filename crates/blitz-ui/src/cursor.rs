//! The agents' own cursors on a page.
//!
//! Agents point at page elements, not pixels, so a cursor stays on its element when the window
//! changes size. Between two actions a cursor doesn't vanish: it goes over the page while its agent
//! reads, and stays near where it was while its agent thinks.
//!
//! Where a cursor is follows from when it set off, so nothing has to run for it between frames, and
//! one that rests needs no frames at all.

use std::time::{Duration, Instant};

use blitz_runtime::blitz_core::TabId;

use crate::geometry::Rect;
use crate::motion::EXIT;

/// The longest a cursor travels to its next element. Agents wait this long before they act, so
/// that people can follow what they are about to touch.
pub const TRAVEL: Duration = Duration::from_millis(600);
/// The rings after a click.
pub const CLICK: Duration = Duration::from_millis(480);
/// How long the pointer goes down for a click, and up again. It is down at the click itself.
const PRESS: Duration = Duration::from_millis(200);
/// How long a new cursor takes to appear.
const ENTER: Duration = Duration::from_millis(180);

/// How far a cursor's path bends at most, as a share of its length and in pixels.
const BEND: (f32, f32) = (0.16, 64.0);
/// How far it goes past its goal before it settles there.
const OVERSHOOT: (f32, f32) = (0.05, 18.0);
/// As fast as a cursor can be when it is sent elsewhere, in pixels per second.
const MAX_SPEED: f32 = 3_000.0;
/// Room that is kept between a cursor and the edges of the page: at the left and top, where only
/// its tip is, and at the right and bottom.
const EDGE: (f32, f32) = (10.0, 34.0);

/// What an agent does without pointing at an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Roam {
    /// Its model works on the next reply.
    Thinking,
    /// It goes over the page the way eyes do.
    Reading,
    /// It scrolls the page down, or up.
    Scrolling { down: bool },
}

impl Roam {
    /// When it sets off to its next place, in seconds, and when it comes to the last one.
    fn sets_off(self, hop: u16) -> f32 {
        let hop = f32::from(hop);
        match self {
            Self::Thinking if hop < 1.0 => 0.0,
            Self::Thinking => 1.4 + (hop - 1.0) * 2.4,
            // Pages are read in no time, but then the model has to take them in.
            Self::Reading => hop.min(9.0) * 0.8 + (hop - 9.0).max(0.0) * 2.2,
            Self::Scrolling { .. } => hop * 0.3,
        }
    }

    /// After so many hops it rests, for an agent that waits for long.
    const fn last_hop(self) -> u16 {
        match self {
            Self::Thinking | Self::Reading => 40,
            Self::Scrolling { .. } => 1,
        }
    }

    /// How long it is on its way each time, in seconds.
    const fn hop_time(self) -> f32 {
        match self {
            Self::Thinking => 0.9,
            Self::Reading => 0.7,
            Self::Scrolling { .. } => 0.28,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Goal {
    Element {
        name: String,
        clicks: bool,
    },
    /// Around a point of the page.
    Roam(Roam, (f32, f32)),
}

/// Where a cursor sets off from, and how fast it is going there, in pixels per second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Start {
    pub at: (f32, f32),
    pub speed: (f32, f32),
}

/// One agent's cursor. Points are relative to the page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageCursor {
    /// Index into the task's agents.
    pub agent: usize,
    pub tab: TabId,
    goal: Goal,
    /// Where it set off from; `None` when that was never on screen.
    from: Option<Start>,
    /// Where its element was when that was last known.
    seen: Option<(f32, f32)>,
    started: Instant,
    /// How far along it was when the task paused.
    held: Option<Duration>,
    /// When it first showed.
    entered: Instant,
    /// When it began to fade out.
    leaving: Option<Instant>,
}

/// A number from 0 to 1 that is the same each time for the same `seed`.
fn chance(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    x ^= x >> 15;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    (x & 0xffff) as f32 / 65_535.0
}

/// How long a hand takes to get to something `length` away: far things take longer, but not as
/// much as they are farther. In seconds.
fn travel_time(length: f32) -> f32 {
    (0.24 + 0.075 * (1.0 + length / 24.0).log2()).clamp(0.24, 0.56)
}

/// Where something is that goes from `from` to `to`, at `t` from 0 to 1 of `seconds`. It takes up
/// the speed it had, gets there in a curve, goes a little too far and settles.
fn glide(from: Start, to: (f32, f32), t: f32, seconds: f32, seed: u32) -> (f32, f32) {
    if t >= 1.0 {
        return to;
    }
    let t = t.max(0.0);
    let (dx, dy) = (to.0 - from.at.0, to.1 - from.at.1);
    let length = dx.hypot(dy);
    let (t2, t3) = (t * t, t * t * t);
    // The smoothest way from rest to rest, which is how hands move.
    let along = t3 * (10.0 - 15.0 * t + 6.0 * t2);
    // The same for the speed at the start.
    let carried = (t - 6.0 * t3 + 8.0 * t3 * t - 3.0 * t3 * t2) * seconds;
    let mut x = from.at.0 + dx * along + from.speed.0 * carried;
    let mut y = from.at.1 + dy * along + from.speed.1 * carried;
    if length > 1.0 {
        let (ux, uy) = (dx / length, dy / length);
        let rest = (1.0 - t) * (1.0 - t);
        let side = if chance(seed) < 0.5 { -1.0 } else { 1.0 };
        let bend = (BEND.0 * length).min(BEND.1) * (0.4 + 0.6 * chance(seed ^ 0x55)) * side;
        let bend = bend * 16.0 * t2 * rest;
        // Nothing to notice on short ways.
        let past = (OVERSHOOT.0 * (length - 60.0).max(0.0)).min(OVERSHOOT.1);
        let past = past * t3 * t3 * t2 * rest / 0.006_71;
        x += ux * past - uy * bend;
        y += uy * past + ux * bend;
    }
    (x, y)
}

/// The closest point of a page of this size where a cursor can be seen well.
fn inside((x, y): (f32, f32), (w, h): (f32, f32)) -> (f32, f32) {
    let clamp = |at: f32, size: f32| at.clamp(EDGE.0, (size - EDGE.1).max(EDGE.0));
    (clamp(x, w), clamp(y, h))
}

impl PageCursor {
    fn new(agent: usize, tab: TabId, goal: Goal, from: Option<Start>, now: Instant) -> Self {
        Self {
            agent,
            tab,
            goal,
            from,
            seen: None,
            started: now,
            held: None,
            entered: now,
            leaving: None,
        }
    }

    /// One that goes to an element, and clicks it on arrival or not.
    #[must_use]
    pub(crate) fn to_element(
        agent: usize,
        tab: TabId,
        name: String,
        clicks: bool,
        from: Option<Start>,
        now: Instant,
    ) -> Self {
        Self::new(agent, tab, Goal::Element { name, clicks }, from, now)
    }

    /// One that moves around `anchor`.
    #[must_use]
    pub(crate) fn roaming(
        agent: usize,
        tab: TabId,
        roam: Roam,
        anchor: (f32, f32),
        from: Option<Start>,
        now: Instant,
    ) -> Self {
        Self::new(agent, tab, Goal::Roam(roam, anchor), from, now)
    }

    /// The same one, sent elsewhere. It has been on screen since `old` came.
    #[must_use]
    pub(crate) const fn after(mut self, old: &Self) -> Self {
        self.entered = old.entered;
        self
    }

    /// The element it points at.
    #[must_use]
    pub fn element(&self) -> Option<&str> {
        match &self.goal {
            Goal::Element { name, .. } => Some(name),
            Goal::Roam(..) => None,
        }
    }

    #[must_use]
    pub const fn roams(&self) -> Option<Roam> {
        match self.goal {
            Goal::Roam(roam, _) => Some(roam),
            Goal::Element { .. } => None,
        }
    }

    /// Where on an element the tip rests: in the middle, which is where agents press.
    #[must_use]
    pub fn tip(element: Rect) -> (f32, f32) {
        element.center()
    }

    /// Its element is at `at` now, so it stays there if the page changes under it.
    pub(crate) const fn see(&mut self, at: (f32, f32)) {
        self.seen = Some(at);
    }

    fn elapsed(&self, now: Instant) -> Duration {
        self.held
            .unwrap_or_else(|| now.saturating_duration_since(self.started))
    }

    fn seed(&self, hop: u16) -> u32 {
        // Agents don't move alike.
        (self.agent as u32 + 1)
            .wrapping_mul(7_919)
            .wrapping_add(u32::from(hop) * 31)
    }

    /// The place it goes to on its `hop`th way around a page of this size.
    fn spot(&self, roam: Roam, anchor: (f32, f32), hop: u16, page: (f32, f32)) -> (f32, f32) {
        let seed = self.seed(hop);
        let (a, b) = (chance(seed), chance(seed ^ 0xabcd));
        let at = match roam {
            Roam::Thinking if hop == 0 => anchor,
            Roam::Thinking => {
                // Each time in another direction.
                let angle = f32::from(hop) * 2.4 + a;
                let far = 24.0 + 44.0 * b;
                (
                    anchor.0 + far * angle.cos(),
                    anchor.1 + 0.7 * far * angle.sin(),
                )
            }
            Roam::Reading => {
                let row = f32::from(hop % 9);
                let side = if hop.is_multiple_of(2) { 0.14 } else { 0.56 };
                let x = page.0 * (side + 0.24 * a);
                (x, page.1 * (0.1 + 0.09 * row + 0.05 * b))
            }
            Roam::Scrolling { down } => {
                let far = if down { 90.0 } else { -90.0 };
                (anchor.0, anchor.1 + if hop == 0 { far } else { 0.0 })
            }
        };
        inside(at, page)
    }

    /// The last way around it set off for.
    fn hop(&self, roam: Roam, now: Instant) -> u16 {
        let elapsed = self.elapsed(now).as_secs_f32();
        let mut hop = 0;
        while hop < roam.last_hop() && roam.sets_off(hop + 1) <= elapsed {
            hop += 1;
        }
        hop
    }

    /// Where the tip is on a page of this size, with its element at `element` if that is known.
    /// `None` if nothing says so. With `still`, it doesn't move on its way or around.
    #[must_use]
    pub fn position(
        &self,
        element: Option<(f32, f32)>,
        page: (f32, f32),
        still: bool,
        now: Instant,
    ) -> Option<(f32, f32)> {
        let elapsed = self.elapsed(now).as_secs_f32();
        match self.goal {
            Goal::Element { .. } => {
                let from = self.from;
                let to = element.or(self.seen).or(from.map(|from| from.at))?;
                // One that is out of view waits at the edge for its element.
                let to = inside(to, page);
                let Some(from) = from.filter(|_| !still) else {
                    return Some(to);
                };
                let length = (to.0 - from.at.0).hypot(to.1 - from.at.1);
                let seconds = travel_time(length);
                let seed = self.seed(0);
                Some(glide(from, to, elapsed / seconds, seconds, seed))
            }
            Goal::Roam(roam, anchor) => {
                if still {
                    return Some(self.spot(roam, anchor, 0, page));
                }
                let hop = self.hop(roam, now);
                let to = self.spot(roam, anchor, hop, page);
                let from = match hop {
                    0 => self.from,
                    _ => Some(Start {
                        at: self.spot(roam, anchor, hop - 1, page),
                        ..Start::default()
                    }),
                };
                let Some(from) = from else {
                    return Some(to);
                };
                let since = elapsed - roam.sets_off(hop);
                let seconds = roam.hop_time();
                Some(glide(from, to, since / seconds, seconds, self.seed(hop)))
            }
        }
    }

    /// Where it is and how fast it goes, for the way to somewhere else.
    #[must_use]
    pub(crate) fn motion(
        &self,
        element: Option<(f32, f32)>,
        page: (f32, f32),
        still: bool,
        now: Instant,
    ) -> Option<Start> {
        const STEP: Duration = Duration::from_millis(8);
        let at = self.position(element, page, still, now)?;
        let before = now
            .checked_sub(STEP)
            .filter(|before| *before >= self.started && self.held.is_none() && !still)
            .and_then(|before| self.position(element, page, still, before));
        let speed = before.map_or((0.0, 0.0), |before| {
            let speed = |at: f32, before: f32| (at - before) / STEP.as_secs_f32();
            let (x, y) = (speed(at.0, before.0), speed(at.1, before.1));
            let most = (x.hypot(y) / MAX_SPEED).max(1.0);
            (x / most, y / most)
        });
        Some(Start { at, speed })
    }

    /// Whether it has reached its element.
    #[must_use]
    pub fn arrived(&self, now: Instant) -> bool {
        self.element().is_some() && self.elapsed(now) >= TRAVEL
    }

    /// Progress of the rings after a click, in `0.0..1.0`, while they show.
    #[must_use]
    pub fn click(&self, now: Instant) -> Option<f32> {
        let since = self.elapsed(now).checked_sub(TRAVEL)?;
        (self.clicks() && since < CLICK).then(|| since.as_secs_f32() / CLICK.as_secs_f32())
    }

    const fn clicks(&self) -> bool {
        matches!(self.goal, Goal::Element { clicks: true, .. })
    }

    /// How far down it is pressed, from 0 to 1. It is all the way down when the click happens.
    #[must_use]
    pub fn press(&self, now: Instant) -> f32 {
        let half = PRESS.as_secs_f32() / 2.0;
        let off = self.elapsed(now).as_secs_f32() - TRAVEL.as_secs_f32();
        if self.clicks() {
            (1.0 - off.abs() / half).max(0.0)
        } else {
            0.0
        }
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
        let share = |since: Instant, all: Duration| {
            now.saturating_duration_since(since).as_secs_f32() / all.as_secs_f32()
        };
        let left = self
            .leaving
            .map_or(1.0, |since| (1.0 - share(since, EXIT)).max(0.0));
        left * (0.2 + 0.8 * share(self.entered, ENTER)).min(1.0)
    }

    /// Faded out completely.
    #[must_use]
    pub fn is_gone(&self, now: Instant) -> bool {
        self.leaving
            .is_some_and(|since| now.saturating_duration_since(since) >= EXIT)
    }

    /// When it needs its next frame: now if it moves, or when it sets off again. `None` if it rests
    /// for good. With `still`, it only comes and goes.
    #[must_use]
    pub fn next_frame(&self, still: bool, now: Instant) -> Option<Instant> {
        let enters = now.saturating_duration_since(self.entered) < ENTER;
        if self.leaving.is_some() || enters {
            return Some(now);
        }
        if self.held.is_some() {
            return None;
        }
        let elapsed = self.elapsed(now);
        match self.goal {
            Goal::Element { clicks, .. } => {
                // Also with `still`, since its element is only marked when it is there.
                let busy = TRAVEL + if clicks { CLICK } else { Duration::ZERO };
                (elapsed < busy).then_some(now)
            }
            Goal::Roam(..) if still => None,
            Goal::Roam(roam, _) => {
                let hop = self.hop(roam, now);
                if elapsed.as_secs_f32() < roam.sets_off(hop) + roam.hop_time() {
                    return Some(now);
                }
                let next = Duration::from_secs_f32(roam.sets_off(hop + 1));
                (hop < roam.last_hop()).then(|| (self.started + next).max(now))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: (f32, f32) = (1_000.0, 700.0);
    const TO: Option<(f32, f32)> = Some((500.0, 300.0));

    #[expect(
        clippy::unnecessary_wraps,
        reason = "where cursors set off from is an option"
    )]
    const fn from(x: f32, y: f32) -> Option<Start> {
        Some(Start {
            at: (x, y),
            speed: (0.0, 0.0),
        })
    }

    fn cursor(now: Instant) -> PageCursor {
        let name = "submit".to_string();
        PageCursor::to_element(0, TabId(1), name, true, from(100.0, 100.0), now)
    }

    fn millis(all: u64) -> Duration {
        Duration::from_millis(all)
    }

    fn apart(a: (f32, f32), b: (f32, f32)) -> f32 {
        (a.0 - b.0).hypot(a.1 - b.1)
    }

    #[test]
    fn travels_clicks_and_then_rests() {
        let now = Instant::now();
        let cursor = cursor(now);
        assert_eq!(cursor.position(TO, PAGE, false, now), Some((100.0, 100.0)));
        assert_eq!(cursor.position(TO, PAGE, true, now), TO, "without motion");
        assert!(!cursor.arrived(now) && cursor.click(now).is_none());

        let there = now + TRAVEL;
        assert_eq!(cursor.position(TO, PAGE, false, there), TO);
        assert!(cursor.arrived(there) && cursor.click(there).is_some());
        assert!(cursor.press(there) > 0.99 && cursor.press(there + PRESS).abs() < 0.01);
        assert_eq!(cursor.next_frame(false, there), Some(there));
        let rests = there + CLICK;
        assert_eq!(cursor.next_frame(false, rests), None, "no new frames");
    }

    #[test]
    fn every_way_is_smooth_and_ends_in_time() {
        for (seed, to) in [
            (1, (103.0, 100.0)),
            (2, (500.0, 300.0)),
            (3, (950.0, 650.0)),
        ] {
            let from = Start {
                at: (100.0, 100.0),
                speed: (900.0, -300.0),
            };
            let length = apart(from.at, to);
            let seconds = travel_time(length);
            assert!(seconds < TRAVEL.as_secs_f32());
            let steps = 200;
            let step = seconds / 200.0;
            let mut before = from.at;
            let mut speed = from.speed;
            for index in 1..=steps {
                let at = glide(from, to, index as f32 / 200.0, seconds, seed);
                let now = ((at.0 - before.0) / step, (at.1 - before.1) / step);
                assert!(apart(now, speed) < 450.0, "{index}: {speed:?} to {now:?}");
                (before, speed) = (at, now);
            }
            assert_eq!(before, to);
            assert!(speed.0.hypot(speed.1) < 30.0, "it doesn't stop dead");
        }
    }

    #[test]
    fn sent_elsewhere_it_goes_on_from_where_it_is() {
        let now = Instant::now();
        let first = cursor(now);
        let turn = now + millis(200);
        let start = first.motion(TO, PAGE, false, turn).expect("somewhere");
        assert!(start.speed.0 > 200.0, "it is on its way: {start:?}");
        let name = "other".to_string();
        let next = PageCursor::to_element(0, TabId(1), name, false, Some(start), turn);
        let to = Some((120.0, 600.0));
        let at = |time| next.position(to, PAGE, false, time).expect("somewhere");
        assert_eq!(at(turn), start.at);
        let soon = at(turn + millis(16));
        let gone = (soon.0 - start.at.0) / 0.016;
        assert!((gone - start.speed.0).abs() < 200.0, "{gone} {start:?}");
    }

    #[test]
    fn it_reads_the_page_and_then_calms_down() {
        let now = Instant::now();
        let start = from(900.0, 300.0);
        let cursor = PageCursor::roaming(1, TabId(1), Roam::Reading, (0.0, 0.0), start, now);
        let (mut top, mut bottom, mut frames, mut late) = (f32::MAX, 0.0_f32, 0, 0);
        let mut time = now;
        while let Some(next) = cursor.next_frame(false, time) {
            time = next.max(time + millis(16));
            let at = cursor.position(None, PAGE, false, time).expect("somewhere");
            assert!(at.0 > -40.0 && at.0 < 1_000.0 && at.1 > -40.0 && at.1 < 700.0);
            top = top.min(at.1);
            bottom = bottom.max(at.1);
            frames += 1;
            late += usize::from(time > now + millis(10_000));
        }
        assert!(top < 150.0 && bottom > 500.0, "{top} to {bottom}");
        assert!(time < now + Duration::from_secs(120), "it rests at last");
        // It moves for a third of the time then.
        assert!(frames > late && late < 31 * 45, "{frames}, {late}");
        let still = |time| cursor.position(None, PAGE, true, time);
        assert_eq!(still(now), still(now + millis(5_000)));
        let entered = now + ENTER;
        assert_eq!(cursor.next_frame(true, entered), None);
    }

    #[test]
    fn thinking_stays_near_where_it_was() {
        let now = Instant::now();
        let anchor = (400.0, 300.0);
        let cursor =
            PageCursor::roaming(0, TabId(1), Roam::Thinking, anchor, from(400.0, 300.0), now);
        let mut furthest = 0.0_f32;
        for step in 0..600 {
            let at = cursor.position(None, PAGE, false, now + millis(50) * step);
            furthest = furthest.max(apart(at.expect("somewhere"), anchor));
        }
        assert!(furthest > 20.0 && furthest < 110.0, "{furthest}");
    }

    #[test]
    fn it_stays_when_its_element_goes() {
        let now = Instant::now();
        let mut cursor = PageCursor::to_element(0, TabId(1), "a".into(), false, None, now);
        assert_eq!(cursor.position(None, PAGE, false, now), None);
        cursor.see((50.0, 60.0));
        assert_eq!(cursor.position(None, PAGE, false, now), Some((50.0, 60.0)));
        // One that is scrolled away waits at the edge.
        let below = cursor.position(Some((50.0, 5_000.0)), PAGE, false, now);
        assert_eq!(below, Some((50.0, 700.0 - EDGE.1)));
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
        let half = now + TRAVEL / 2;
        let before = cursor.position(TO, PAGE, false, half);
        cursor.hold(true, half);
        let later = half + Duration::from_secs(60);
        assert_eq!(cursor.position(TO, PAGE, false, later), before);
        assert_eq!(cursor.next_frame(false, later), None);
        cursor.hold(false, later);
        assert_eq!(cursor.position(TO, PAGE, false, later), before);
        assert!(cursor.arrived(later + TRAVEL / 2));
    }

    #[test]
    fn fades_in_and_out_once() {
        let now = Instant::now();
        let mut cursor = cursor(now);
        assert!(cursor.opacity(now) < 0.3);
        let there = now + ENTER;
        assert!(cursor.opacity(there) > 0.99);
        cursor.leave(there);
        cursor.leave(there + EXIT / 2);
        assert!(cursor.next_frame(true, there).is_some() && cursor.opacity(there) > 0.99);
        assert!(cursor.is_gone(there + EXIT));
    }
}
