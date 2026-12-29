//! Decides when to draw the next frame.
//!
//! While something moves, frames come as fast as the screen shows them and no faster. At rest there
//! are none.

use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Pace {
    /// When the last frame was drawn.
    last: Instant,
    /// The least time between two frames.
    interval: Duration,
    /// Something may have changed since the last frame.
    wanted: bool,
    /// The next redraw is ours. Others come from the system.
    asked: bool,
}

impl Pace {
    pub const fn new(now: Instant) -> Self {
        Self {
            last: now,
            interval: Duration::from_millis(15),
            wanted: false,
            asked: false,
        }
    }

    pub const fn last(&self) -> Instant {
        self.last
    }

    /// Keep up with a screen that shows this many frames in 1000 seconds.
    pub fn follow(&mut self, rate: Option<u32>) {
        let rate = rate.filter(|rate| *rate > 0).unwrap_or(60_000);
        // A little ahead of the screen, so it never has to show a frame twice.
        self.interval = Duration::from_secs_f64(900.0 / f64::from(rate));
    }

    /// Draw a frame as soon as the screen can show one.
    pub const fn want(&mut self) {
        self.wanted = true;
    }

    /// When to draw, for an interface that moves on at `due`. `None` if there is nothing to draw.
    pub fn next(&self, due: Option<Instant>) -> Option<Instant> {
        let due = if self.wanted { Some(self.last) } else { due };
        due.map(|due| due.max(self.last + self.interval))
    }

    /// We are asking the system for a redraw.
    pub const fn ask(&mut self) {
        self.asked = true;
    }

    /// A frame is drawn now. Returns whether we asked for it. If not, the system did, because it
    /// has lost what the window showed.
    pub const fn start(&mut self, now: Instant) -> bool {
        self.last = now;
        self.wanted = false;
        std::mem::replace(&mut self.asked, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_as_fast_as_the_screen_and_no_faster() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        for (rate, least, most) in [
            (Some(144_000), 6.0, 6.95),
            (Some(60_000), 14.5, 16.7),
            (Some(0), 14.5, 16.7),
            (None, 14.5, 16.7),
        ] {
            pace.follow(rate);
            let frame = pace.next(Some(start)).expect("something moves");
            let millis = (frame - start).as_secs_f64() * 1000.0;
            assert!((least..most).contains(&millis), "{rate:?}: {millis}");
        }
        // Anything later than that is on time.
        let later = start + Duration::from_millis(500);
        assert_eq!(pace.next(Some(later)), Some(later));
    }

    #[test]
    fn nothing_is_drawn_at_rest() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        assert_eq!(pace.next(None), None);
        pace.want();
        let frame = pace.next(None).expect("something changed");
        // A change does not wait for the next blink of the caret.
        assert_eq!(pace.next(Some(start + Duration::from_secs(1))), Some(frame));
        pace.start(frame);
        assert_eq!(pace.next(None), None);
    }

    #[test]
    fn a_redraw_nobody_asked_for_is_the_systems() {
        let mut pace = Pace::new(Instant::now());
        pace.want();
        assert!(!pace.start(Instant::now()));
        pace.ask();
        assert!(pace.start(Instant::now()));
        assert!(!pace.start(Instant::now()));
    }
}
