//! What Blitz's butterflies look like, on the new tab page, beside Bolt, and on error pages.
//!
//! Adapted from [ascii-animals](https://github.com/DesignerStephen1/ascii-animals) by Stephen Zhang
//! and drewdi. MIT licensed, see `licenses/ascii-animals-MIT.txt`.
//!
//! Wings are seen from above. Each wing is a fan around its root on the body, so its outline is a
//! radius per angle. Raised wings look narrower, so a point is moved out by how open the wings are
//! before it is tested against the outline. That one division is the flap.

use std::f32::consts::PI;
use std::ops::Range;
use std::sync::LazyLock;

/// Characters the butterflies are made of. Glyphs are indices into this.
pub(crate) const GLYPHS: &[u8] = b".:;=+*%#@'`,-\\|/8o";
/// Wing characters from lightest to heaviest, as indices.
pub(crate) const RAMP: [u8; 9] = [0, 1, 2, 3, 4, 5, 6, 7, 8];
pub(crate) const EDGE_HEAVY: [u8; 2] = [1, 2];
pub(crate) const EDGE_LIGHT: [u8; 4] = [0, 9, 10, 11];
pub(crate) const MARGIN: [u8; 3] = [7, 6, 8];
pub(crate) const BODY: [u8; 3] = [16, 7, 8];
pub(crate) const CLUB: u8 = 17;

/// One fan-shaped wing.
pub(crate) struct Wing {
    /// Angles in radians: 0 points straight out sideways, positive towards the head.
    pub(crate) from: f32,
    pub(crate) to: f32,
    /// Longest radius, as a fraction of the wingspan.
    pub(crate) reach: f32,
    /// Where between `from` and `to` it is longest.
    pub(crate) peak: f32,
    /// Below 1 the fan is blunt and rounded.
    round: f32,
    /// Depth of the waves in its edge.
    scallop: f32,
    /// Where it joins the body, ahead of the middle.
    pub(crate) root: f32,
}

pub(crate) const FORE: Wing = Wing {
    from: -0.12,
    to: 1.22,
    reach: 0.6,
    peak: 0.62,
    round: 0.62,
    scallop: 0.0,
    root: 0.06,
};
const HIND: Wing = Wing {
    from: -1.42,
    to: 0.0,
    reach: 0.47,
    peak: 0.42,
    round: 0.72,
    scallop: 0.06,
    root: -0.03,
};

impl Wing {
    /// Where a point falls: how far across the fan, and how far from root to edge, both 0 to 1.
    fn at(&self, u: f32, v: f32) -> Option<(f32, f32)> {
        let u = u - self.root;
        let across = (u.atan2(v) - self.from) / (self.to - self.from);
        if across <= 0.0 || across >= 1.0 {
            return None;
        }
        let bend = if across < self.peak {
            across / self.peak * 0.5
        } else {
            0.5 + (across - self.peak) / (1.0 - self.peak) * 0.5
        };
        let waves = 1.0 - self.scallop * (0.5 + 0.5 * (across * PI * 14.0).cos());
        let edge = self.reach * (PI * bend).sin().powf(self.round) * waves;
        let out = u.hypot(v) / edge;
        (out <= 1.0).then_some((across, out))
    }
}

/// Half the body's width where it is widest.
const BODY_MOST: f32 = 0.034;

/// Half the body's width at `u`: round head, chest, and a tapering tail.
fn body_half_width(u: f32) -> f32 {
    if !(-0.32..=0.17).contains(&u) {
        0.0
    } else if u > 0.11 {
        (0.03_f32.powi(2) - (u - 0.14).powi(2)).max(0.0).sqrt()
    } else if u > -0.04 {
        0.034
    } else {
        0.03 * (1.0 - 0.6 * ((-0.04 - u) / 0.28))
    }
}

/// Whether a point is on the body, which is at least `min_body` wide to each side.
fn on_body(u: f32, side: f32, min_body: f32) -> bool {
    // Most points are too far out for any part of the body.
    side <= BODY_MOST.max(min_body) && {
        let body = body_half_width(u);
        body > 0.0 && side <= body.max(min_body)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Part {
    Wing,
    /// The dark edge of a wing.
    Margin,
    /// The pale dots in that edge.
    Spot,
    Body,
}

/// What an open wing has at a point, and how bright that is. `u` runs forward and `v` sideways from
/// the body, as fractions of the wingspan.
fn wing(u: f32, v: f32) -> Option<(Part, f32)> {
    let (fore, (across, out)) = match FORE.at(u, v) {
        Some(at) => (true, at),
        None => (false, HIND.at(u, v)?),
    };
    if out > 0.87 {
        let dot = fore && out < 0.96 && ((across * 5.0).fract() - 0.5).abs() < 0.15;
        return Some(if dot {
            (Part::Spot, 1.0)
        } else {
            (Part::Margin, 0.4)
        });
    }
    if out < 0.1 {
        return Some((Part::Margin, 0.25));
    }
    // Veins run from the root to the edge.
    let vein = out > 0.35 && ((across * 4.0).fract() - 0.5).abs() > 0.44;
    let light = (0.3 + 0.7 * out * out.sqrt()) * if fore { 1.0 } else { 0.8 };
    Some((Part::Wing, if vein { light * 0.62 } else { light }))
}

/// Points in the wing's map, along and across.
const MAP: (usize, usize) = (288, 160);
/// The part of a butterfly the map covers: `u` from the first number to the second.
const MAP_U: (f32, f32) = (-0.5, 0.66);
const MAP_V: f32 = 0.64;

/// An open wing, worked out once. Its shape takes slow maths, and every frame needs it at tens of
/// thousands of points.
#[derive(Debug)]
pub(crate) struct WingMap {
    points: Vec<Option<(Part, f32)>>,
    /// The first point of the wing for every step along the map, and the end of its last.
    start: [u8; MAP.0],
    end: [u8; MAP.0],
    /// Where the part without gaps starts that goes on to the end.
    whole: [u8; MAP.0],
}

/// Points along the map for each unit of `u`.
const STEPS: f32 = MAP.0 as f32 / (MAP_U.1 - MAP_U.0);
/// Parts of a point. Walking over the map in whole numbers of these is faster than in fractions.
const PARTS: f32 = 65_536.0;

/// How much of a small area a butterfly covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cover {
    None,
    /// Maybe a part of it.
    Some,
    All,
}

/// Where a butterfly is, to tell what a character has without looking at each of its points. For
/// every step along the map, and in points across, with the steps nearby taken into account.
#[derive(Debug)]
pub(crate) struct Outline {
    /// Where the wing can start, and where it or the body can end.
    start: [u8; MAP.0],
    end: [i32; MAP.0],
    /// The part that is sure to have no gaps.
    whole: [u8; MAP.0],
    whole_end: [u8; MAP.0],
    /// Where the body can end.
    body: i32,
    /// Points across for each unit of `v`.
    scale: f32,
    /// How far across to look around a point, in parts.
    slack: i32,
    /// The least and the most `u` can be, and the most `v`.
    reach: (f32, f32, f32),
}

impl Outline {
    /// The characters of a row that may have something. Column 0 is at `start`, and every column is
    /// `step` further.
    pub(crate) fn row(
        &self,
        start: (f32, f32),
        step: (f32, f32),
        columns: &Range<usize>,
    ) -> impl Iterator<Item = (usize, Cover)> {
        let within = |start: f32, step: f32, low: f32, high: f32| {
            if step.abs() < 0.0001 {
                return (0.0, f32::MAX);
            }
            let (a, b) = ((low - start) / step, (high - start) / step);
            (a.min(b), a.max(b))
        };
        let along = within(start.0, step.0, self.reach.0, self.reach.1);
        let across = within(start.1, step.1, -self.reach.2, self.reach.2);
        // One more on both sides, for rounding.
        let from = columns.start.max((along.0.max(across.0) - 1.0) as usize);
        let to = columns.end.min((along.1.min(across.1) + 2.0) as usize);

        let parts = |u: f32, v: f32| ((u * STEPS * PARTS) as i32, (v * self.scale * PARTS) as i32);
        let step_parts = parts(step.0, step.1);
        let mut at = parts(
            start.0 + from as f32 * step.0 - MAP_U.0,
            start.1 + from as f32 * step.1,
        );
        let covers = (from..to).map(move |column| {
            let cover = self.cover(at);
            at = (at.0 + step_parts.0, at.1 + step_parts.1);
            (column, cover)
        });
        covers.filter(|(_, cover)| *cover != Cover::None)
    }

    fn cover(&self, (along, across): (i32, i32)) -> Cover {
        let at = (along.max(0) as usize >> 16).min(MAP.0 - 1);
        let near = (across.abs() - self.slack) >> 16;
        if near >= self.end[at] {
            return Cover::None;
        }
        let far = (across.abs() + self.slack) >> 16;
        if near >= i32::from(self.whole[at]) && far < i32::from(self.whole_end[at]) {
            Cover::All
        } else if far >= i32::from(self.start[at]) || near < self.body {
            Cover::Some
        } else {
            Cover::None
        }
    }
}

/// Every value replaced by the best of those at most `around` away.
fn spread(line: &[u8; MAP.0], around: usize, best: impl Fn(u8, u8) -> u8) -> [u8; MAP.0] {
    let mut spread = *line;
    for step in 1..=around.min(MAP.0) {
        let take = |(to, from): (&mut u8, &u8)| *to = best(*to, *from);
        spread[step..].iter_mut().zip(line).for_each(take);
        spread.iter_mut().zip(&line[step..]).for_each(take);
    }
    spread
}

/// Where `u` is in the map.
fn steps_along(u: f32) -> f32 {
    (u - MAP_U.0) / (MAP_U.1 - MAP_U.0) * MAP.0 as f32
}

/// Where a point this far to the side is in the map.
fn steps_across(side: f32, open: f32) -> f32 {
    side / open / MAP_V * MAP.1 as f32
}

/// The wing all butterflies share.
pub(crate) static WINGS: LazyLock<WingMap> = LazyLock::new(WingMap::new);

/// Work out the wings on another thread. The first frame with butterflies then need not wait.
pub fn warm_up() {
    let thread = std::thread::Builder::new().name("butterflies".into());
    // Without a thread, the first frame does it.
    let _ = thread.spawn(|| LazyLock::force(&WINGS));
}

impl WingMap {
    fn new() -> Self {
        let along = |i: usize| (i as f32 + 0.5) / MAP.0 as f32 * (MAP_U.1 - MAP_U.0) + MAP_U.0;
        let across = |i: usize| (i as f32 + 0.5) / MAP.1 as f32 * MAP_V;
        let points = (0..MAP.0).flat_map(|u| (0..MAP.1).map(move |v| (u, v)));
        let points: Vec<_> = points.map(|(u, v)| wing(along(u), across(v))).collect();
        let line = |u: usize| &points[u * MAP.1..][..MAP.1];
        let first = |u| line(u).iter().position(Option::is_some);
        let last = |u| line(u).iter().rposition(Option::is_some);
        let end = std::array::from_fn(|u| last(u).map_or(0, |v| v + 1) as u8);
        let last_gap = |u| {
            let wing = &line(u)[..usize::from(end[u])];
            wing.iter().rposition(Option::is_none)
        };
        Self {
            start: std::array::from_fn(|u| first(u).unwrap_or(MAP.1) as u8),
            end,
            whole: std::array::from_fn(|u| last_gap(u).map_or(0, |v| v + 1) as u8),
            points,
        }
    }

    /// The outline of a butterfly, for characters that reach `slack` along and across from their
    /// middle.
    pub(crate) fn outline(&self, open: f32, min_body: f32, slack: (f32, f32)) -> Outline {
        let scale = MAP.1 as f32 / MAP_V / open;
        // A tenth of a point more, for rounding.
        let around = (slack.0 * STEPS + 0.1) as usize + 1;
        let mut end = spread(&self.end, around, u8::max).map(i32::from);
        let body = (min_body.max(BODY_MOST) * scale + 1.0) as i32;
        let (tail, head) = (steps_along(-0.32) as usize, steps_along(0.17) as usize);
        for end in &mut end[tail.saturating_sub(around)..=(head + around).min(MAP.0 - 1)] {
            *end = body.max(*end);
        }
        let widest = end.iter().copied().fold(0, i32::max) as f32 / scale;
        Outline {
            start: spread(&self.start, around, u8::min),
            end,
            whole: spread(&self.whole, around, u8::max),
            whole_end: spread(&self.end, around, u8::min),
            body,
            scale,
            slack: ((slack.1 * scale + 0.1) * PARTS) as i32,
            reach: (MAP_U.0 - slack.0, MAP_U.1 + slack.0, widest + slack.1),
        }
    }

    /// What a butterfly with wings this `open` has at a point.
    pub(crate) fn sample(&self, u: f32, v: f32, open: f32, min_body: f32) -> Option<(Part, f32)> {
        let side = v.abs();
        if on_body(u, side, min_body) {
            return Some((Part::Body, 0.85));
        }
        self.points[Self::index(steps_along(u), steps_across(side, open))]
    }

    /// At how many of four points [`Self::sample`] finds something. Has no jump for each of them,
    /// because at an edge those are hard to predict.
    pub(crate) fn count(&self, u: [f32; 4], v: [f32; 4], open: f32, min_body: f32) -> u8 {
        let side = v.map(f32::abs);
        let along = u.map(steps_along);
        let across = side.map(|side| steps_across(side, open));
        let hit = |i: usize| {
            let at = Self::index(along[i], across[i]);
            self.points[at].is_some() | on_body(u[i], side[i], min_body)
        };
        (0..4).map(|i| u8::from(hit(i))).sum()
    }

    /// Outside the map this is a point on its rim, where there is nothing.
    fn index(along: f32, across: f32) -> usize {
        let along = usize::from(along as u16).min(MAP.0 - 1);
        along * MAP.1 + usize::from(across as u16).min(MAP.1 - 1)
    }
}

/// A number in `0.0..1.0` that is always the same for the same input, so textures hold still.
pub(crate) fn hash(x: i32, y: i32, z: i32) -> f32 {
    let mut h =
        x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ z.wrapping_mul(1_442_695_041);
    h = (h ^ (h.cast_unsigned() >> 13).cast_signed()).wrapping_mul(1_274_126_177);
    let h = h as u32;
    ((h ^ (h >> 16)) >> 8) as f32 / (1_u32 << 24) as f32
}

/// Take one of `set` for a number in `0.0..1.0`.
pub(crate) fn pick(set: &[u8], at: f32) -> u8 {
    let index = usize::from((at.clamp(0.0, 1.0) * set.len() as f32) as u8);
    set[index.min(set.len() - 1)]
}

/// The character closest to a line's direction.
pub(crate) fn line(dx: f32, dy: f32) -> u8 {
    match dy.atan2(dx).rem_euclid(PI) / PI * 8.0 {
        t if !(1.0..7.0).contains(&t) => 12,
        t if t < 3.0 => 13,
        t if t < 5.0 => 14,
        _ => 15,
    }
}

/// One character of a butterfly that sits still, facing up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mark {
    pub(crate) column: usize,
    pub(crate) row: usize,
    pub(crate) glyph: char,
    /// Brightness in `0.0..=1.0`.
    pub(crate) light: f32,
    pub(crate) on_wing: bool,
    /// Covers its whole place, unlike the characters along the edge.
    pub(crate) solid: bool,
}

/// Height and half the width of an open butterfly, and where its middle is, in wingspans.
const TALL: f32 = 1.06;
const HALF_WIDE: f32 = 0.53;
const MIDDLE: f32 = 0.055;

/// A butterfly that fills a box of `columns` by `rows` characters when its wings are open.
pub(crate) fn portrait(columns: usize, rows: usize, open: f32) -> Vec<Mark> {
    let (wide, tall) = (columns as f32, rows as f32);
    let place = |x: f32, y: f32| {
        let u = MIDDLE + (0.5 - y / tall) * TALL;
        (u, (x / wide * 2.0 - 1.0) * HALF_WIDE)
    };
    // Even the smallest one has a body.
    let min_body = 1.2 * HALF_WIDE / wide;
    let whole = |at: usize| i32::try_from(at).unwrap_or(0);
    let mut marks = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            let probe = |fx: f32, fy: f32| {
                let (u, v) = place(column as f32 + fx, row as f32 + fy);
                WINGS.sample(u, v, open, min_body)
            };
            let middle = probe(0.5, 0.5);
            let corners = [(0.25, 0.28), (0.75, 0.28), (0.25, 0.72), (0.75, 0.72)];
            let corners = corners.map(|(fx, fy)| probe(fx, fy));
            let hits = corners.iter().flatten().count() + usize::from(middle.is_some());
            let Some((part, light)) = middle.or_else(|| corners.into_iter().flatten().next())
            else {
                continue;
            };
            // Both sides get the same characters.
            let from_middle = (column * 2 + 1).abs_diff(columns);
            let key = hash(whole(from_middle), whole(row), 5);
            let solid = middle.is_some() && hits >= 3;
            let (glyph, light) = if solid {
                match part {
                    Part::Wing => (pick(&RAMP, light), light),
                    Part::Margin => (pick(&MARGIN, key), light),
                    Part::Spot => (CLUB, light),
                    Part::Body => (pick(&BODY, key), light),
                }
            } else {
                let set: &[u8] = if hits >= 3 { &EDGE_HEAVY } else { &EDGE_LIGHT };
                (pick(set, key), 0.2 + 0.07 * hits as f32)
            };
            marks.push(Mark {
                column,
                row,
                glyph: char::from(GLYPHS[usize::from(glyph)]),
                light,
                on_wing: part != Part::Body,
                solid,
            });
        }
    }
    feelers(&mut marks, columns, rows);
    marks
}

/// Two feelers in the gap between the upper wings.
fn feelers(marks: &mut Vec<Mark>, columns: usize, rows: usize) {
    let row_of = |u: f32| (0.5 - (u - MIDDLE) / TALL) * rows as f32;
    let column_of = |v: f32| f32::midpoint(v / HALF_WIDE, 1.0) * columns as f32;
    let (top, bottom) = (row_of(0.44) as usize, row_of(0.17) as usize);
    for row in top..bottom {
        let up = (bottom - row) as f32 / (bottom - top) as f32;
        let column = column_of(0.02 + 0.12 * up) as usize;
        let twin = columns.saturating_sub(column + 1);
        for (column, lean) in [(twin, -1.0), (column, 1.0)] {
            if marks.iter().any(|m| (m.column, m.row) == (column, row)) {
                continue;
            }
            let glyph = if row == top { CLUB } else { line(lean, -1.6) };
            marks.push(Mark {
                column,
                row,
                glyph: char::from(GLYPHS[usize::from(glyph)]),
                light: 0.8,
                on_wing: false,
                solid: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rim_of_the_map_is_empty() {
        for (at, point) in WINGS.points.iter().enumerate() {
            let (along, across) = (at / MAP.1, at % MAP.1);
            let on_rim = along == 0 || along == MAP.0 - 1 || across == MAP.1 - 1;
            assert!(!on_rim || point.is_none());
        }
    }

    #[test]
    fn a_full_or_empty_area_is_so_at_every_point() {
        let slack = (0.012, 0.009);
        for open in [0.14, 0.4, 0.75, 1.0] {
            let outline = WINGS.outline(open, 0.02, slack);
            let mut covers = vec![Cover::None; 200 * 201];
            for row in 0..201_u16 {
                let start = (-0.7, f32::from(row) * 0.007 - 0.7);
                let covers = &mut covers[usize::from(row) * 200..];
                outline
                    .row(start, (0.007, 0.0), &(0..200))
                    .for_each(|(column, cover)| covers[column] = cover);
            }
            for (index, cover) in covers.iter().enumerate() {
                let (u, v) = ((index % 200) as f32, (index / 200) as f32);
                let hit = |along: f32, across: f32| {
                    let (u, v) = (u * 0.007 - 0.7 + along, v * 0.007 - 0.7 + across);
                    WINGS.sample(u, v, open, 0.02).is_some()
                };
                let places = (0..25_u8).map(|i| (f32::from(i % 5) / 2.0, f32::from(i / 5) / 2.0));
                let mut hits = places.map(|(u, v)| hit((u - 1.0) * slack.0, (v - 1.0) * slack.1));
                match cover {
                    Cover::None => assert!(!hits.any(|hit| hit), "{index} {open}"),
                    Cover::Some => {}
                    Cover::All => assert!(hits.all(|hit| hit), "{index} {open}"),
                }
            }
        }
    }

    #[test]
    fn folded_wings_are_narrower() {
        let width = |open| {
            let points = (0..100_u8).map(|i| f32::from(i) / 100.0);
            points
                .filter(|v| WINGS.sample(0.35, *v, open, 0.0).is_some())
                .count()
        };
        assert!(width(1.0) > 30 && width(0.3) < width(1.0) / 2);
    }

    #[test]
    fn a_portrait_fills_its_box_and_is_the_same_on_both_sides() {
        let marks = portrait(37, 15, 1.0);
        let columns = || marks.iter().map(|mark| mark.column);
        let rows = || marks.iter().map(|mark| mark.row);
        assert!(columns().min() <= Some(1) && columns().max() >= Some(35));
        assert!(rows().min() <= Some(1) && rows().max() >= Some(13));
        for mark in &marks {
            let other = 36 - mark.column;
            let twin = marks
                .iter()
                .find(|twin| (twin.column, twin.row) == (other, mark.row));
            let mirrored = match mark.glyph {
                '/' => '\\',
                '\\' if twin.is_some_and(|twin| twin.glyph == '/') => '/',
                same => same,
            };
            assert_eq!(twin.map(|twin| twin.glyph), Some(mirrored));
        }
        assert!(portrait(37, 15, 0.45).len() < marks.len() * 2 / 3);
    }
}
