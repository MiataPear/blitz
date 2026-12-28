//! Timing and easing from the "Motion and input" page of the design system.

use std::time::{Duration, Instant};

/// Popovers and panels appearing.
pub const ENTER: Duration = Duration::from_millis(180);
/// Popovers and panels leaving.
pub const EXIT: Duration = Duration::from_millis(140);
/// Elements travelling between two visible positions.
pub const MOVE: Duration = Duration::from_millis(220);
/// Toolbar press feedback.
pub const PRESS: Duration = Duration::from_millis(80);
/// Visual size of a pressed toolbar button.
pub const PRESS_SCALE: f32 = 0.97;
/// Starting scale of an entering popover.
pub const ENTER_SCALE: f32 = 0.95;

/// Easing curves defined by the design system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Out,
    InOut,
}

impl Easing {
    /// Evaluate the curve at linear progress `t` in `0.0..=1.0`.
    #[must_use]
    pub fn apply(self, t: f32) -> f32 {
        match self {
            Self::Out => cubic_bezier(0.23, 1.0, 0.32, 1.0, t),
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
        for duration in [ENTER, EXIT, MOVE, PRESS] {
            assert!(duration < Duration::from_millis(300));
        }
    }
}
