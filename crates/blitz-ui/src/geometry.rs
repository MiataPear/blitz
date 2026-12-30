//! Logical-pixel rectangles, smoothed corners, and the angled Blitz tab shoulder path.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};

use femtovg::{LineJoin, Path, Verb};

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

    /// The smallest rectangle around this one and `other`.
    #[must_use]
    pub fn union(&self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self::new(x, y, right - x, bottom - y)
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

/// The box around every point of `path`. Its curves stay inside this box too.
#[must_use]
pub fn path_bounds(path: &Path) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    let mut include = |x, y| {
        let point = Rect::new(x, y, 0.0, 0.0);
        bounds = Some(bounds.map_or(point, |all| all.union(point)));
    };
    for verb in path.verbs() {
        match verb {
            Verb::MoveTo(x, y) | Verb::LineTo(x, y) => include(x, y),
            Verb::BezierTo(ax, ay, bx, by, x, y) => {
                include(ax, ay);
                include(bx, by);
                include(x, y);
            }
            Verb::Solid | Verb::Hole | Verb::Close => {}
        }
    }
    bounds
}

/// How far a line along a path can reach from it. A sharp corner sticks out at a miter join.
#[must_use]
pub fn line_reach(width: f32, join: LineJoin) -> f32 {
    // `FemtoVG` cuts a miter off at 10 times half the width.
    let corner = if join == LineJoin::Miter { 10.0 } else { 1.0 };
    width / 2.0 * corner
}

/// Build a rounded rectangle with the same radius on all four corners.
///
/// Smoothing shrinks automatically when the radius leaves no room for it, as Figma does.
#[must_use]
pub fn rounded_rect(rect: Rect, radius: f32, corner: Corner) -> Path {
    rounded_rect_corners(rect, [radius; 4], corner)
}

/// Build a rounded rectangle with per-corner radii `[top_left, top_right, bottom_right, bottom_left]`.
#[must_use]
pub fn rounded_rect_corners(rect: Rect, radii: [f32; 4], corner: Corner) -> Path {
    let mut path = Path::new();
    let budget = rect.w.min(rect.h) / 2.0;
    let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, budget));
    if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
        path.rect(rect.x, rect.y, rect.w, rect.h);
        return path;
    }

    let corners = [
        ((rect.right(), rect.y), (1.0, 0.0), tr),
        ((rect.right(), rect.bottom()), (0.0, 1.0), br),
        ((rect.x, rect.bottom()), (-1.0, 0.0), bl),
        ((rect.x, rect.y), (0.0, -1.0), tl),
    ];

    for (index, ((ox, oy), (ux, uy), r)) in corners.into_iter().enumerate() {
        let map = |(px, py): (f32, f32)| (ox + px * ux - py * uy, oy + px * uy + py * ux);
        if r <= 0.0 {
            let (px, py) = (ox, oy);
            if index == 0 {
                path.move_to(px, py);
            } else {
                path.line_to(px, py);
            }
            continue;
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

        let start = (-p, 0.0);
        let arc_start = (-p + a + b + c, d);
        let arc_end = (arc_start.0 + arc_len, arc_start.1 + arc_len);
        let curves = [
            [(-p + a, 0.0), (-p + a + b, 0.0), arc_start],
            [
                (arc_start.0 + handle * cos, arc_start.1 + handle * sin),
                (arc_end.0 - handle * sin, arc_end.1 - handle * cos),
                arc_end,
            ],
            [(0.0, p - a - b), (0.0, p - a), (0.0, p)],
        ];
        let (sx, sy) = map(start);
        if index == 0 {
            path.move_to(sx, sy);
        } else {
            path.line_to(sx, sy);
        }
        for curve in curves {
            let [(x1, y1), (x2, y2), (x3, y3)] = curve.map(map);
            path.bezier_to(x1, y1, x2, y2, x3, y3);
        }
    }
    path.close();
    path
}

/// Closed path for the angled Blitz tab (used in both the tab strip and AI message box).
///
/// The slanted shoulders flare `10 px` outside `rect.x` and `rect.right()`, matching Figma.
#[must_use]
pub fn angled_tab_path(rect: Rect) -> Path {
    let mut path = angled_tab_top_stroke(rect);
    path.close();
    path
}

/// Closed path for a rounded box with an angled tab standing on it, so one line can go around both.
///
/// The tab has the shape of [`angled_tab_path`]. Its foot must stand clear of the box's corner.
#[must_use]
pub fn tabbed_box_path(rect: Rect, tab: Rect, radius: f32) -> Path {
    let (x, y) = (rect.x, rect.y);
    let (right, bottom) = (rect.right(), rect.bottom());
    let (start, end, top) = (tab.x, tab.right(), tab.y);
    let mut path = Path::new();
    path.move_to(x, y + radius);
    path.arc_to(x, y, x + radius, y, radius);
    path.line_to(start - 10.0, y);
    path.bezier_to(start - 5.0, y, start - 3.0, y - 2.0, start - 1.0, y - 8.0);
    path.line_to(start + 7.0, top + 8.0);
    path.bezier_to(start + 9.0, top + 2.0, start + 12.0, top, start + 19.0, top);
    path.line_to(end - 19.0, top);
    path.bezier_to(end - 12.0, top, end - 9.0, top + 2.0, end - 7.0, top + 8.0);
    path.line_to(end + 1.0, y - 8.0);
    path.bezier_to(end + 3.0, y - 2.0, end + 5.0, y, end + 10.0, y);
    path.line_to(right - radius, y);
    path.arc_to(right, y, right, y + radius, radius);
    path.line_to(right, bottom - radius);
    path.arc_to(right, bottom, right - radius, bottom, radius);
    path.line_to(x + radius, bottom);
    path.arc_to(x, bottom, x, bottom - radius, radius);
    path.close();
    path
}

/// Open path tracing the slanted shoulders and top edge of an angled Blitz tab.
#[must_use]
pub fn angled_tab_top_stroke(rect: Rect) -> Path {
    let x = rect.x - 10.0;
    let y = rect.y;
    let h = rect.h;
    // Offset of the right shoulder from its position on the 227 px wide original (rect.w = 207).
    let r = x + rect.w + 20.0 - 227.0;
    let mut path = Path::new();
    path.move_to(x, y + h);
    path.bezier_to(x + 5.0, y + h, x + 7.0, y + h - 2.0, x + 9.0, y + h - 8.0);
    path.line_to(x + 17.0, y + 8.0);
    path.bezier_to(x + 19.0, y + 2.0, x + 22.0, y, x + 29.0, y);
    path.line_to(r + 198.0, y);
    path.bezier_to(r + 205.0, y, r + 208.0, y + 2.0, r + 210.0, y + 8.0);
    path.line_to(r + 218.0, y + h - 8.0);
    path.bezier_to(r + 220.0, y + h - 2.0, r + 222.0, y + h, r + 227.0, y + h);
    path
}

/// Build a dashed polyline path from a sequence of sampled points.
#[must_use]
pub fn dashed_angled_tab_outline(rect: Rect, dash: f32, gap: f32) -> Path {
    let mut points = Vec::new();
    let x = rect.x - 10.0;
    let y = rect.y;
    let h = rect.h;
    let r = x + rect.w + 20.0 - 227.0;
    let sample_cubic = |pts: &mut Vec<(f32, f32)>,
                        p0: (f32, f32),
                        p1: (f32, f32),
                        p2: (f32, f32),
                        p3: (f32, f32),
                        steps: usize| {
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let px = u * u * u * p0.0
                + 3.0 * u * u * t * p1.0
                + 3.0 * u * t * t * p2.0
                + t * t * t * p3.0;
            let py = u * u * u * p0.1
                + 3.0 * u * u * t * p1.1
                + 3.0 * u * t * t * p2.1
                + t * t * t * p3.1;
            pts.push((px, py));
        }
    };
    points.push((x, y + h));
    sample_cubic(
        &mut points,
        (x, y + h),
        (x + 5.0, y + h),
        (x + 7.0, y + h - 2.0),
        (x + 9.0, y + h - 8.0),
        8,
    );
    points.push((x + 17.0, y + 8.0));
    sample_cubic(
        &mut points,
        (x + 17.0, y + 8.0),
        (x + 19.0, y + 2.0),
        (x + 22.0, y),
        (x + 29.0, y),
        8,
    );
    points.push((r + 198.0, y));
    sample_cubic(
        &mut points,
        (r + 198.0, y),
        (r + 205.0, y),
        (r + 208.0, y + 2.0),
        (r + 210.0, y + 8.0),
        8,
    );
    points.push((r + 218.0, y + h - 8.0));
    sample_cubic(
        &mut points,
        (r + 218.0, y + h - 8.0),
        (r + 220.0, y + h - 2.0),
        (r + 222.0, y + h),
        (r + 227.0, y + h),
        8,
    );

    let mut path = Path::new();
    let mut drawing = true;
    let mut remaining = dash;
    let mut prev = points[0];
    for &curr in &points[1..] {
        let dx = curr.0 - prev.0;
        let dy = curr.1 - prev.1;
        let mut seg_len = dx.hypot(dy);
        if seg_len < 1e-4 {
            continue;
        }
        let (ux, uy) = (dx / seg_len, dy / seg_len);
        let mut cur_start = prev;
        while seg_len > 0.0 {
            let step = seg_len.min(remaining);
            let cur_end = (cur_start.0 + ux * step, cur_start.1 + uy * step);
            if drawing {
                path.move_to(cur_start.0, cur_start.1);
                path.line_to(cur_end.0, cur_end.1);
            }
            cur_start = cur_end;
            seg_len -= step;
            remaining -= step;
            if remaining <= 1e-4 {
                drawing = !drawing;
                remaining = if drawing { dash } else { gap };
            }
        }
        prev = curr;
    }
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
            (658.0, 56.0, 26.0),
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

    #[test]
    fn a_box_with_a_tab_keeps_its_round_corner() {
        let rect = Rect::new(20.0, 100.0, 340.0, 56.0);
        let tab = Rect::new(48.0, 59.0, 196.0, 41.0);
        let mut points = Vec::new();
        for verb in tabbed_box_path(rect, tab, 18.0).verbs() {
            match verb {
                Verb::MoveTo(x, y) | Verb::LineTo(x, y) | Verb::BezierTo(.., x, y) => {
                    points.push((x, y));
                }
                _ => {}
            }
        }
        let has = |x: f32, y: f32| {
            let near = |p: &(f32, f32)| (p.0 - x).abs() < 0.1 && (p.1 - y).abs() < 0.1;
            points.iter().any(near)
        };
        // Both ends of the corner, which is where the tab's foot may start.
        assert!(has(20.0, 118.0) && has(38.0, 100.0));
        assert!(!has(20.0, 100.0));
    }

    #[test]
    fn asymmetric_corners_produce_valid_path() {
        let rect = Rect::new(0.0, 0.0, 340.0, 56.0);
        let path = rounded_rect_corners(rect, [4.0, 18.0, 18.0, 18.0], Corner::Round);
        assert!(!path.is_empty());
    }

    #[test]
    fn angled_tab_flares_ten_pixels_each_side() {
        let rect = Rect::new(10.0, 7.0, 207.0, 41.0);
        let path = angled_tab_path(rect);
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        for verb in path.verbs() {
            let xs = match verb {
                Verb::MoveTo(x, _) | Verb::LineTo(x, _) => vec![x],
                Verb::BezierTo(a, _, c, _, e, _) => vec![a, c, e],
                _ => Vec::new(),
            };
            for x in xs {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
            }
        }
        assert!((min_x - 0.0).abs() < 0.1, "min_x {min_x}");
        assert!((max_x - 227.0).abs() < 0.1, "max_x {max_x}");
    }
}
