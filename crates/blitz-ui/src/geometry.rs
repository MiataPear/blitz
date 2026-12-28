//! Logical-pixel rectangles and the smoothed-corner ("squircle") path used by Blitz controls.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};

use femtovg::Path;

/// Corner smoothing used for Blitz controls in the Figma foundations page.
const CORNER_SMOOTHING: f32 = 0.85;

/// Axis-aligned rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// A rectangle of the given size centred on a point.
    #[must_use]
    pub const fn centered(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self::new(cx - w / 2.0, cy - h / 2.0, w, h)
    }

    #[must_use]
    pub const fn right(&self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub const fn bottom(&self) -> f32 {
        self.y + self.h
    }

    #[must_use]
    pub const fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    #[must_use]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Shrink the rectangle by `d` on every side.
    #[must_use]
    pub fn inset(&self, d: f32) -> Self {
        Self::new(
            self.x + d,
            self.y + d,
            (self.w - 2.0 * d).max(0.0),
            (self.h - 2.0 * d).max(0.0),
        )
    }

    /// A child rectangle positioned relative to this one.
    #[must_use]
    pub const fn child(&self, x: f32, y: f32, w: f32, h: f32) -> Self {
        Self::new(self.x + x, self.y + y, w, h)
    }
}

/// How a rounded corner is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    /// Smoothed "squircle" corners, used by controls.
    Smooth,
    /// Circular corners, used by panels, cards, and popovers.
    Round,
}

/// Build a rounded rectangle.
///
/// Smoothing shrinks automatically when the radius leaves no room for it, as Figma does.
#[must_use]
pub fn rounded_rect(rect: Rect, radius: f32, corner: Corner) -> Path {
    let mut path = Path::new();
    let budget = rect.w.min(rect.h) / 2.0;
    let r = radius.min(budget);
    if r <= 0.0 {
        path.rect(rect.x, rect.y, rect.w, rect.h);
        return path;
    }

    let smoothing = match corner {
        Corner::Smooth => CORNER_SMOOTHING.min(budget / r - 1.0).max(0.0),
        Corner::Round => 0.0,
    };
    let p = ((1.0 + smoothing) * r).min(budget);
    let arc = FRAC_PI_2 * (1.0 - smoothing);
    let arc_len = (arc / 2.0).sin() * r * SQRT_2;
    let alpha = (FRAC_PI_2 - arc) / 2.0;
    let beta = FRAC_PI_4 * smoothing;
    let c = r * (alpha / 2.0).tan() * beta.cos();
    let d = c * beta.tan();
    let b = (p - arc_len - c - d) / 3.0;
    let a = 2.0 * b;
    let handle = 4.0 / 3.0 * (arc / 4.0).tan() * r;
    let (sin, cos) = alpha.sin_cos();

    // Points of the top-right corner, relative to the corner itself, with x pointing along the
    // top edge towards the corner and y pointing down the right edge.
    let start = (-p, 0.0);
    let arc_start = (-p + a + b + c, d);
    let arc_end = (arc_start.0 + arc_len, arc_start.1 + arc_len);
    let corner = [
        [(-p + a, 0.0), (-p + a + b, 0.0), arc_start],
        [
            (arc_start.0 + handle * cos, arc_start.1 + handle * sin),
            (arc_end.0 - handle * sin, arc_end.1 - handle * cos),
            arc_end,
        ],
        [(0.0, p - a - b), (0.0, p - a), (0.0, p)],
    ];

    let corners = [
        ((rect.right(), rect.y), (1.0, 0.0)),
        ((rect.right(), rect.bottom()), (0.0, 1.0)),
        ((rect.x, rect.bottom()), (-1.0, 0.0)),
        ((rect.x, rect.y), (0.0, -1.0)),
    ];
    for (index, ((ox, oy), (ux, uy))) in corners.into_iter().enumerate() {
        // (ux, uy) is the direction of travel; the second axis is that direction turned right.
        let map = |(px, py): (f32, f32)| (ox + px * ux - py * uy, oy + px * uy + py * ux);
        let (sx, sy) = map(start);
        if index == 0 {
            path.move_to(sx, sy);
        } else {
            path.line_to(sx, sy);
        }
        for curve in corner {
            let [(x1, y1), (x2, y2), (x3, y3)] = curve.map(map);
            path.bezier_to(x1, y1, x2, y2, x3, y3);
        }
    }
    path.close();
    path
}

#[cfg(test)]
mod tests {
    use femtovg::Verb;

    use super::*;

    #[test]
    fn contains_excludes_far_edges() {
        let r = Rect::new(10.0, 10.0, 20.0, 20.0);
        assert!(r.contains(10.0, 10.0));
        assert!(!r.contains(30.0, 10.0));
        assert!(!r.contains(10.0, 30.0));
    }

    #[test]
    fn rounded_rects_stay_inside_their_bounds() {
        for (w, h, radius) in [
            (364.0, 244.0, 20.0),
            (38.0, 38.0, 17.0),
            (25.0, 13.0, 40.0),
            (658.0, 70.0, 32.0),
        ] {
            let rect = Rect::new(5.0, 7.0, w, h);
            let smooth = rounded_rect(rect, radius, Corner::Smooth);
            let round = rounded_rect(rect, radius, Corner::Round);
            for verb in smooth.verbs().chain(round.verbs()) {
                let points = match verb {
                    Verb::MoveTo(x, y) | Verb::LineTo(x, y) => vec![(x, y)],
                    Verb::BezierTo(a, b, c, d, e, f) => vec![(a, b), (c, d), (e, f)],
                    _ => Vec::new(),
                };
                for (x, y) in points {
                    assert!(x >= rect.x - 0.01 && x <= rect.right() + 0.01, "x {x}");
                    assert!(y >= rect.y - 0.01 && y <= rect.bottom() + 0.01, "y {y}");
                }
            }
        }
    }
}
