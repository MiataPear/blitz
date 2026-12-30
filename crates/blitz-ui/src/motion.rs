//! Timing, easing, rolling digits, and arc flights from the "Motion" page.

use std::time::{Duration, Instant};

use crate::geometry::Rect;
use crate::icons::Icon;

/// Popovers and panels appearing.
pub const ENTER: Duration = Duration::from_millis(180);
/// Popovers and panels leaving.
pub const EXIT: Duration = Duration::from_millis(140);
/// Elements travelling between two visible positions.
pub const MOVE: Duration = Duration::from_millis(220);
/// Tabs making room for a new one, or closing the gap an old one left.
pub const TAB_SLIDE: Duration = Duration::from_millis(260);
/// Highlights and lines in the tab strip following the pointer.
pub const HOVER: Duration = Duration::from_millis(160);
/// The mic stretching into the voice pill and back.
pub const VOICE_MORPH: Duration = Duration::from_millis(280);
/// Toolbar press feedback.
pub const PRESS: Duration = Duration::from_millis(80);
/// Only the changed digit rolls over this duration.
pub const DIGIT_ROLL: Duration = Duration::from_millis(180);
/// Delay before the first tooltip appears.
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
/// Time after a tooltip closes during which the next opens immediately.
pub const TOOLTIP_GRACE: Duration = Duration::from_millis(300);
/// Stagger delay between entering AI suggestions.
pub const STAGGER_STEP: Duration = Duration::from_millis(70);
/// Maximum total duration for staggered suggestions.
pub const STAGGER_MAX: Duration = Duration::from_millis(250);
/// How long "Copied" feedback stays visible.
pub const COPIED_FEEDBACK: Duration = Duration::from_millis(2000);

/// Visual size of a pressed toolbar button.
pub const PRESS_SCALE: f32 = 0.97;
/// Starting scale of an entering popover.
pub const ENTER_SCALE: f32 = 0.95;
/// Peak scale of a tab travelling in an arc to the AI message box.
pub const TAB_ARC_PEAK_SCALE: f32 = 1.30;

/// Easing curves defined by the design system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Out,
    /// Slows down more evenly than `Out`, for movement the eye should be able to follow.
    Glide,
    InOut,
}

impl Easing {
    /// Evaluate the curve at linear progress `t` in `0.0..=1.0`.
    #[must_use]
    pub fn apply(self, t: f32) -> f32 {
        match self {
            Self::Out => cubic_bezier(0.23, 1.0, 0.32, 1.0, t),
            Self::Glide => cubic_bezier(0.215, 0.61, 0.355, 1.0, t),
            Self::InOut => cubic_bezier(0.645, 0.045, 0.355, 1.0, t),
        }
    }
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let axis = |a: f32, b: f32, s: f32| {
        let inv = 1.0 - s;
        3.0 * inv * inv * s * a + 3.0 * inv * s * s * b + s * s * s
    };
    // x(s) is monotonic for valid easing curves, so bisection always converges.
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..20 {
        let mid = f32::midpoint(lo, hi);
        if axis(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    axis(y1, y2, f32::midpoint(lo, hi))
}

/// A value travelling to a target over a fixed time.
#[derive(Debug, Clone, Copy)]
pub struct Transition {
    from: f32,
    to: f32,
    started: Option<Instant>,
    duration: Duration,
    easing: Easing,
}

impl Transition {
    /// A transition already resting at `value`.
    #[must_use]
    pub const fn at(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            started: None,
            duration: Duration::ZERO,
            easing: Easing::Out,
        }
    }

    /// Head for `to`, continuing smoothly from wherever the value is now.
    pub fn go(&mut self, to: f32, duration: Duration, easing: Easing, now: Instant) {
        self.from = self.value(now);
        self.to = to;
        self.duration = duration;
        self.easing = easing;
        self.started = (!duration.is_zero()).then_some(now);
    }

    #[must_use]
    pub const fn target(&self) -> f32 {
        self.to
    }

    #[must_use]
    pub fn value(&self, now: Instant) -> f32 {
        let Some(started) = self.started else {
            return self.to;
        };
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= self.duration {
            return self.to;
        }
        let progress = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        self.from + (self.to - self.from) * self.easing.apply(progress)
    }

    #[must_use]
    pub fn is_active(&self, now: Instant) -> bool {
        self.started
            .is_some_and(|started| now.saturating_duration_since(started) < self.duration)
    }
}

/// Tracks a numeric counter so only the changed digits roll vertically.
#[derive(Debug, Clone)]
pub struct RollingCounter {
    previous: String,
    current: String,
    value: u32,
    started: Option<Instant>,
    initialized: bool,
}

impl Default for RollingCounter {
    fn default() -> Self {
        Self {
            previous: "0".to_string(),
            current: "0".to_string(),
            value: 0,
            started: None,
            initialized: false,
        }
    }
}

impl RollingCounter {
    /// Update the displayed value. Only animates after the first value is set.
    pub fn set(&mut self, value: u32, animate: bool, now: Instant) {
        if !self.initialized {
            self.value = value;
            self.current = value.to_string();
            self.previous = self.current.clone();
            self.initialized = true;
            return;
        }
        if value == self.value {
            return;
        }
        self.previous = self.current.clone();
        self.current = value.to_string();
        self.value = value;
        self.started = animate.then_some(now);
    }

    #[must_use]
    pub fn is_active(&self, now: Instant) -> bool {
        self.started
            .is_some_and(|started| now.saturating_duration_since(started) < DIGIT_ROLL)
    }

    /// Progress in `0.0..=1.0`, eased out.
    #[must_use]
    pub fn progress(&self, now: Instant) -> f32 {
        let Some(started) = self.started else {
            return 1.0;
        };
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= DIGIT_ROLL {
            return 1.0;
        }
        Easing::Out.apply(elapsed.as_secs_f32() / DIGIT_ROLL.as_secs_f32())
    }

    /// Returns `(previous_text, current_text, progress)`.
    #[must_use]
    pub fn digits(&self, now: Instant) -> (&str, &str, f32) {
        (
            self.previous.as_str(),
            self.current.as_str(),
            self.progress(now),
        )
    }
}

/// A tab flying along an arc from the checklist to the AI message box.
#[derive(Debug, Clone)]
pub struct TabFlight {
    pub start: Rect,
    pub end: Rect,
    pub icon: Icon,
    pub title: String,
    pub started: Instant,
}

impl TabFlight {
    #[must_use]
    pub fn is_active(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) < MOVE
    }

    /// Returns `(center_x, center_y, scale, shadow_alpha)` for the flying chip.
    #[must_use]
    pub fn sample(&self, now: Instant) -> (f32, f32, f32, f32) {
        let raw = (now.saturating_duration_since(self.started).as_secs_f32() / MOVE.as_secs_f32())
            .clamp(0.0, 1.0);
        let t = Easing::InOut.apply(raw);
        let (sx, sy) = self.start.center();
        let (ex, ey) = self.end.center();
        let arc = (t * std::f32::consts::PI).sin();
        let x = sx + (ex - sx) * t - arc * 28.0;
        let y = sy + (ey - sy) * t - arc * 16.0;
        let scale = 1.0 + (TAB_ARC_PEAK_SCALE - 1.0) * arc;
        let shadow = 0.25 + 0.35 * arc;
        (x, y, scale, shadow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_hits_both_ends_and_rises() {
        for easing in [Easing::Out, Easing::InOut] {
            assert!(easing.apply(0.0).abs() < 1e-6);
            assert!((easing.apply(1.0) - 1.0).abs() < 1e-6);
            let mut last = 0.0;
            for step in 1..=20_u8 {
                let value = easing.apply(f32::from(step) / 20.0);
                assert!(value >= last - 1e-4);
                last = value;
            }
        }
    }

    #[test]
    fn retargeting_mid_flight_does_not_jump() {
        let start = Instant::now();
        let mut t = Transition::at(0.0);
        t.go(1.0, MOVE, Easing::InOut, start);
        let mid = start + Duration::from_millis(110);
        let before = t.value(mid);
        assert!(t.is_active(mid));
        t.go(0.0, MOVE, Easing::InOut, mid);
        assert!((t.value(mid) - before).abs() < 1e-4);
        assert!(!t.is_active(mid + MOVE));
        assert!(t.value(mid + MOVE).abs() < 1e-6);
    }

    #[test]
    fn every_ui_animation_stays_under_300_ms() {
        for duration in [
            ENTER,
            EXIT,
            MOVE,
            VOICE_MORPH,
            PRESS,
            DIGIT_ROLL,
            STAGGER_MAX,
        ] {
            assert!(duration < Duration::from_millis(300));
        }
    }

    #[test]
    fn rolling_counter_animates_only_after_initial_value() {
        let now = Instant::now();
        let mut counter = RollingCounter::default();
        counter.set(24, true, now);
        assert!(!counter.is_active(now));
        counter.set(25, true, now);
        assert!(counter.is_active(now));
        assert_eq!(counter.digits(now).0, "24");
        assert_eq!(counter.digits(now).1, "25");
        assert!(!counter.is_active(now + DIGIT_ROLL));
    }
}
