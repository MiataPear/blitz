//! What a frame consists of, and finding out what changed since the last one.
//!
//! The painter does not draw. It records every shape, icon and line of text in a [`DrawList`].
//! Comparing two lists takes a few microseconds, and tells which parts of the window have to be
//! drawn again.

use femtovg::{Canvas, Color, LineCap, LineJoin, Paint, Path, Renderer, Transform2D, Verb};

use crate::geometry::{Corner, Rect, line_reach, path_bounds, rounded_rect_corners};
use crate::icons::{Icon, IconSet};
use crate::text::{PlacedLine, TextEngine};
use crate::theme::with_alpha;

/// Shades of brightness [`DrawList::letters`] tells apart. Each takes one draw call.
const SHADES: f32 = 64.0;
/// How many items may come and go in one place before the rest of the list counts as changed.
const SEARCH: usize = 64;
/// Changed areas to draw at most. Beyond this the ones closest together become one.
const MAX_AREAS: usize = 6;
/// Pixels worth drawing again to have one area less.
const JOIN: i64 = 64 * 64;
/// `FemtoVG` ignores a clip that cuts off less than this from a shape, in pixels.
const SLACK: f32 = 1.0 / 64.0;
/// How far the soft edge of such a shape can stick out of the clip, in whole pixels.
const BLEED: i32 = 1;

/// Whole device pixels, up to but not including `right` and `bottom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Area {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) right: i32,
    pub(super) bottom: i32,
}

impl Area {
    pub(super) const fn window((width, height): (u32, u32)) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width.cast_signed(),
            bottom: height.cast_signed(),
        }
    }

    /// Every pixel that `[left, top, right, bottom]` touches.
    fn around([left, top, right, bottom]: [f32; 4]) -> Self {
        Self {
            left: left.floor() as i32,
            top: top.floor() as i32,
            right: right.ceil() as i32,
            bottom: bottom.ceil() as i32,
        }
    }

    pub(super) const fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    /// With `by` more pixels on every side.
    const fn grown(self, by: i32) -> Self {
        Self {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }

    /// Number of pixels.
    pub(super) fn size(self) -> i64 {
        i64::from((self.right - self.left).max(0)) * i64::from((self.bottom - self.top).max(0))
    }

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn shared(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    const fn contains(self, other: Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }
}

/// Paint for a shape: over all of it, or along its edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Ink {
    Fill(Color),
    Line {
        color: Color,
        width: f32,
        cap: LineCap,
        join: LineJoin,
    },
}

impl Ink {
    /// A line with straight ends and sharp corners.
    pub(crate) const fn line(color: Color, width: f32) -> Self {
        Self::Line {
            color,
            width,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
        }
    }

    pub(crate) const fn round_ends(self) -> Self {
        match self {
            Self::Line {
                color, width, join, ..
            } => Self::Line {
                color,
                width,
                cap: LineCap::Round,
                join,
            },
            Self::Fill(_) => self,
        }
    }

    pub(crate) const fn round_corners(self) -> Self {
        match self {
            Self::Line {
                color, width, cap, ..
            } => Self::Line {
                color,
                width,
                cap,
                join: LineJoin::Round,
            },
            Self::Fill(_) => self,
        }
    }

    /// Half the width of a line: how far it reaches from a path without sharp corners.
    fn half(self) -> f32 {
        match self {
            Self::Fill(_) => 0.0,
            Self::Line { width, .. } => width / 2.0,
        }
    }

    fn apply<R: Renderer>(self, canvas: &mut Canvas<R>, path: &Path) {
        match self {
            Self::Fill(color) => canvas.fill_path(path, &Paint::color(color)),
            Self::Line {
                color,
                width,
                cap,
                join,
            } => {
                let paint = Paint::color(color)
                    .with_line_width(width)
                    .with_line_cap(cap)
                    .with_line_join(join);
                canvas.stroke_path(path, &paint);
            }
        }
    }
}

/// A free shape. Two are equal when they have the same points.
#[derive(Debug)]
struct Outline(Path);

impl PartialEq for Outline {
    fn eq(&self, other: &Self) -> bool {
        let points = |verb| match verb {
            Verb::MoveTo(x, y) => (0, [x, y, 0.0, 0.0, 0.0, 0.0]),
            Verb::LineTo(x, y) => (1, [x, y, 0.0, 0.0, 0.0, 0.0]),
            Verb::BezierTo(a, b, c, d, e, f) => (2, [a, b, c, d, e, f]),
            Verb::Solid => (3, [0.0; 6]),
            Verb::Hole => (4, [0.0; 6]),
            Verb::Close => (5, [0.0; 6]),
        };
        self.0.verbs().map(points).eq(other.0.verbs().map(points))
    }
}

/// The soft shadow of a box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shadow {
    /// The box that throws it, already moved to where the shadow falls.
    pub(crate) from: Rect,
    /// Everything the shadow is drawn on.
    pub(crate) area: Rect,
    pub(crate) radius: f32,
    pub(crate) feather: f32,
    pub(crate) color: Color,
}

/// A character of [`DrawList::letters`], and which of the [`SHADES`] it has.
#[derive(Debug, PartialEq)]
struct Letter {
    shade: u8,
    place: PlacedLine,
}

#[derive(Debug, PartialEq)]
enum Draw {
    Rect(Rect, Color),
    Rounded(Rect, [f32; 4], Corner, Ink),
    Circle([f32; 3], Ink),
    Line([(f32, f32); 2], Ink),
    Path(Outline, Ink),
    Cells(Vec<Rect>, Color),
    Shadow(Shadow),
    Text(PlacedLine, Color, Option<(f32, f32)>),
    Letters(Vec<Letter>, Color),
    Icon(Icon, Rect, Option<Color>),
    SolidIcon(Icon, Rect, Color),
}

/// Something to draw, with all that decides what it looks like.
#[derive(Debug, PartialEq)]
struct Item {
    /// Every pixel it can change. First, because most items that differ are elsewhere.
    bounds: Area,
    state: State,
    draw: Draw,
}

/// How the items that follow are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct State {
    transform: Transform2D,
    /// Nothing shows outside of this: left, top, right and bottom in device pixels.
    clip: Option<[f32; 4]>,
    alpha: f32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            transform: Transform2D::identity(),
            clip: None,
            alpha: 1.0,
        }
    }
}

/// Everything in a frame, from back to front.
#[derive(Debug, Default)]
pub(crate) struct DrawList {
    items: Vec<Item>,
    state: State,
    saved: Vec<State>,
    window: Area,
}

impl DrawList {
    /// Forget everything, and start on a window of `size` pixels.
    pub(super) fn start(&mut self, size: (u32, u32), scale: f32) {
        self.window = Area::window(size);
        self.items.clear();
        self.saved.clear();
        self.state = State::default();
        self.scale(scale, scale);
    }

    // --- State ---------------------------------------------------------------------------------

    /// Remember how things are drawn now, until [`Self::restore`].
    pub(crate) fn save(&mut self) {
        self.saved.push(self.state);
    }

    pub(crate) fn restore(&mut self) {
        self.state = self.saved.pop().unwrap_or_default();
    }

    pub(crate) const fn transform(&self) -> &Transform2D {
        &self.state.transform
    }

    pub(crate) fn translate(&mut self, x: f32, y: f32) {
        let by = Transform2D::translation(x, y);
        self.state.transform.premultiply(&by);
    }

    pub(crate) fn scale(&mut self, x: f32, y: f32) {
        let by = Transform2D::scaling(x, y);
        self.state.transform.premultiply(&by);
    }

    pub(crate) fn rotate(&mut self, radians: f32) {
        let by = Transform2D::rotation(radians);
        self.state.transform.premultiply(&by);
    }

    /// Set how see-through everything after this is.
    pub(crate) const fn set_alpha(&mut self, alpha: f32) {
        self.state.alpha = alpha;
    }

    /// Keep everything after this inside `rect`. Must not be used while rotated.
    pub(crate) fn clip(&mut self, rect: Rect) {
        let rect = Rect::new(rect.x, rect.y, rect.w.max(0.0), rect.h.max(0.0));
        let edges = transformed(rect, &self.state.transform);
        self.state.clip = Some(self.state.clip.map_or(edges, |clip| overlap(clip, edges)));
    }

    /// Whether anything inside `rect` would show.
    pub(crate) fn shows(&self, rect: Rect) -> bool {
        let edges = transformed(rect, &self.state.transform);
        let clip = self.state.clip.unwrap_or(edges);
        let bounds = Area::around(edges).shared(Area::around(clip));
        !bounds.shared(self.window).is_empty()
    }

    // --- Items ---------------------------------------------------------------------------------

    /// Add something that stays inside `reach`. `margin` is room for soft edges, in device pixels.
    fn add(&mut self, reach: Rect, margin: f32, draw: Draw) {
        let mut state = self.state;
        let reach = transformed(reach, &state.transform);
        // `FemtoVG` doesn't clip a shape that is inside of the clip. That has to stay so when only
        // a part of the shape is drawn.
        let is_text = matches!(draw, Draw::Text(..) | Draw::Letters(..));
        state.clip = state.clip.filter(|clip| is_text || !holds(*clip, reach));
        let [left, top, right, bottom] = reach;
        let edges = [left - margin, top - margin, right + margin, bottom + margin];
        let mut bounds = Area::around(edges).shared(self.window);
        if let Some(clip) = state.clip {
            bounds = bounds.shared(Area::around(clip).grown(BLEED));
        }
        if !bounds.is_empty() && state.alpha > 0.0 {
            self.items.push(Item {
                bounds,
                state,
                draw,
            });
        }
    }

    pub(crate) fn rect(&mut self, rect: Rect, color: Color) {
        self.add(rect, 1.0, Draw::Rect(rect, color));
    }

    /// A box with rounded corners `[top_left, top_right, bottom_right, bottom_left]`.
    pub(crate) fn rounded(&mut self, rect: Rect, radii: [f32; 4], corner: Corner, ink: Ink) {
        let reach = rect.inset(-ink.half());
        self.add(reach, 1.0, Draw::Rounded(rect, radii, corner, ink));
    }

    pub(crate) fn circle(&mut self, cx: f32, cy: f32, r: f32, ink: Ink) {
        let size = 2.0 * (r + ink.half());
        let reach = Rect::centered(cx, cy, size, size);
        self.add(reach, 1.0, Draw::Circle([cx, cy, r], ink));
    }

    pub(crate) fn line(&mut self, points: [(f32, f32); 2], ink: Ink) {
        let [from, to] = points.map(|(x, y)| Rect::new(x, y, 0.0, 0.0));
        let reach = from.union(to).inset(-ink.half());
        self.add(reach, 1.0, Draw::Line(points, ink));
    }

    pub(crate) fn path(&mut self, path: Path, ink: Ink) {
        let Some(bounds) = path_bounds(&path) else {
            return;
        };
        let reach = match ink {
            Ink::Fill(_) => 0.0,
            Ink::Line { width, join, .. } => line_reach(width, join),
        };
        let draw = Draw::Path(Outline(path), ink);
        self.add(bounds.inset(-reach), 1.0, draw);
    }

    /// Boxes that touch, in one colour. Their edges stay hard, so no lines show between them.
    pub(crate) fn cells(&mut self, cells: Vec<Rect>, color: Color) {
        let reach = cells.iter().copied().reduce(|all, cell| all.union(cell));
        if let Some(reach) = reach {
            self.add(reach, 1.0, Draw::Cells(cells, color));
        }
    }

    pub(crate) fn shadow(&mut self, shadow: Shadow) {
        self.add(shadow.area, 1.0, Draw::Shadow(shadow));
    }

    pub(crate) fn text(&mut self, line: PlacedLine, color: Color) {
        // Characters are drawn at whole pixels, up to one away from where they belong.
        self.add(line.ink(), 2.0, Draw::Text(line, color, None));
    }

    pub(crate) fn faded_text(&mut self, line: PlacedLine, color: Color, start: f32, end: f32) {
        self.add(line.ink(), 2.0, Draw::Text(line, color, Some((start, end))));
    }

    /// Characters in one style and colour, each with its own brightness from 0 to 1.
    pub(crate) fn letters(
        &mut self,
        letters: impl IntoIterator<Item = (PlacedLine, f32)>,
        color: Color,
    ) {
        let mut letters: Vec<_> = letters
            .into_iter()
            .map(|(place, light)| Letter {
                shade: (light * SHADES).round() as u8,
                place,
            })
            .collect();
        letters.sort_by_key(|letter| letter.shade);
        let inks = letters.iter().map(|letter| letter.place.ink());
        if let Some(reach) = inks.reduce(|all, ink| all.union(ink)) {
            self.add(reach, 2.0, Draw::Letters(letters, color));
        }
    }

    /// An icon stretched to `rect`. `tint` replaces every colour in it.
    pub(crate) fn icon(&mut self, icons: &IconSet, icon: Icon, rect: Rect, tint: Option<Color>) {
        self.add(icons.ink(icon, rect), 1.0, Draw::Icon(icon, rect, tint));
    }

    /// An icon with its outline filled.
    pub(crate) fn solid_icon(&mut self, icons: &IconSet, icon: Icon, rect: Rect, color: Color) {
        let reach = icons.ink(icon, rect);
        self.add(reach, 1.0, Draw::SolidIcon(icon, rect, color));
    }

    // --- Drawing -------------------------------------------------------------------------------

    /// Every part of the window that looks different from `before`.
    pub(super) fn changes(&self, before: &Self) -> Vec<Area> {
        let (mut old, mut new) = (&before.items[..], &self.items[..]);
        while let ([.., a], [.., b]) = (old, new)
            && a == b
        {
            old = &old[..old.len() - 1];
            new = &new[..new.len() - 1];
        }
        let mut changes = Changes::default();
        while let ([a, ..], [b, ..]) = (old, new) {
            let (gone, added) = if a == b { (0, 0) } else { differ(old, new) };
            for item in old[..gone].iter().chain(&new[..added]) {
                changes.add(item.bounds);
            }
            // The items after those are the same.
            old = old.get(gone + 1..).unwrap_or_default();
            new = new.get(added + 1..).unwrap_or_default();
        }
        for item in old.iter().chain(new) {
            changes.add(item.bounds);
        }
        let areas = changes.areas.into_iter();
        areas.map(|area| self.whole(area)).collect()
    }

    /// `area`, and all of what ends right behind its edges.
    ///
    /// Only `area` is cleared, but the soft edge of a shape that fits in it is drawn past it. That
    /// edge would become darker with every change.
    fn whole(&self, mut area: Area) -> Area {
        let edge = |edge: i32, end: i32| {
            let near = (0..=1 + BLEED).contains(&(end - edge));
            if near { end } else { edge }
        };
        loop {
            let before = area;
            for Item { bounds, .. } in &self.items {
                if !bounds.shared(area).is_empty() {
                    area = Area {
                        left: -edge(-area.left, -bounds.left),
                        top: -edge(-area.top, -bounds.top),
                        right: edge(area.right, bounds.right),
                        bottom: edge(area.bottom, bounds.bottom),
                    };
                }
            }
            if area == before {
                return area;
            }
        }
    }

    /// Draw everything that shows in `area`.
    pub(super) fn draw<R: Renderer>(
        &self,
        canvas: &mut Canvas<R>,
        icons: &IconSet,
        text: &mut TextEngine,
        area: Area,
    ) {
        canvas.save();
        for item in &self.items {
            if item.misses(area) {
                continue;
            }
            canvas.reset_transform();
            match item.visible(area) {
                Some([left, top, right, bottom]) => {
                    canvas.scissor(left, top, right - left, bottom - top);
                }
                None => canvas.reset_scissor(),
            }
            canvas.set_transform(&item.state.transform);
            canvas.set_global_alpha(item.state.alpha);
            item.draw.apply(canvas, icons, text);
        }
        canvas.restore();
    }
}

impl Item {
    /// Whether it leaves `area` alone, by being elsewhere or by being a border around it.
    fn misses(&self, area: Area) -> bool {
        if self.bounds.shared(area).is_empty() {
            return true;
        }
        let Draw::Rounded(rect, radii, _, ink @ Ink::Line { .. }) = &self.draw else {
            return false;
        };
        let Transform2D([_, across, down, ..]) = self.state.transform;
        if across.abs() + down.abs() > 0.0 {
            return false; // The box around a turned hole is larger than the hole.
        }
        let corner = radii.iter().copied().fold(0.0, f32::max);
        let hole = rect.inset(corner + ink.half());
        let [left, top, right, bottom] = transformed(hole, &self.state.transform);
        let hole = Area {
            left: (left + 1.0).ceil() as i32,
            top: (top + 1.0).ceil() as i32,
            right: (right - 1.0).floor() as i32,
            bottom: (bottom - 1.0).floor() as i32,
        };
        hole.contains(area)
    }

    /// What to clip to when only `area` is drawn, if that is needed at all.
    fn visible(&self, area: Area) -> Option<[f32; 4]> {
        if area.contains(self.bounds) {
            return self.state.clip;
        }
        let edges = [area.left, area.top, area.right, area.bottom].map(|edge| edge as f32);
        Some(self.state.clip.map_or(edges, |clip| overlap(clip, edges)))
    }
}

impl Draw {
    fn apply<R: Renderer>(&self, canvas: &mut Canvas<R>, icons: &IconSet, text: &mut TextEngine) {
        let mut path = Path::new();
        match self {
            Self::Rect(rect, color) => {
                path.rect(rect.x, rect.y, rect.w, rect.h);
                canvas.fill_path(&path, &Paint::color(*color));
            }
            Self::Rounded(rect, radii, corner, ink) => {
                ink.apply(canvas, &rounded_rect_corners(*rect, *radii, *corner));
            }
            Self::Circle([cx, cy, r], ink) => {
                path.circle(*cx, *cy, *r);
                ink.apply(canvas, &path);
            }
            Self::Line([from, to], ink) => {
                path.move_to(from.0, from.1);
                path.line_to(to.0, to.1);
                ink.apply(canvas, &path);
            }
            Self::Path(outline, ink) => ink.apply(canvas, &outline.0),
            Self::Cells(cells, color) => {
                for cell in cells {
                    path.rect(cell.x, cell.y, cell.w, cell.h);
                }
                canvas.fill_path(&path, &Paint::color(*color).with_anti_alias(false));
            }
            Self::Shadow(shadow) => {
                let Rect { x, y, w, h } = shadow.area;
                path.rect(x, y, w, h);
                let Rect { x, y, w, h } = shadow.from;
                let paint = Paint::box_gradient(
                    x,
                    y,
                    w,
                    h,
                    shadow.radius,
                    shadow.feather,
                    shadow.color,
                    with_alpha(shadow.color, 0.0),
                );
                canvas.fill_path(&path, &paint);
            }
            Self::Text(line, color, fade) => {
                let paint = match *fade {
                    Some((start, end)) => Paint::linear_gradient(
                        start,
                        0.0,
                        end,
                        0.0,
                        *color,
                        with_alpha(*color, 0.0),
                    ),
                    None => Paint::color(*color),
                };
                text.fill(canvas, [line], paint);
            }
            Self::Letters(letters, color) => {
                for shade in letters.chunk_by(|a, b| a.shade == b.shade) {
                    let color = with_alpha(*color, f32::from(shade[0].shade) / SHADES);
                    text.fill(
                        canvas,
                        shade.iter().map(|letter| &letter.place),
                        Paint::color(color),
                    );
                }
            }
            Self::Icon(icon, rect, tint) => icons.draw(canvas, *icon, *rect, *tint),
            Self::SolidIcon(icon, rect, color) => icons.draw_solid(canvas, *icon, *rect, *color),
        }
    }
}

/// The box around `rect` after `transform`: left, top, right and bottom.
fn transformed(rect: Rect, transform: &Transform2D) -> [f32; 4] {
    let (right, bottom) = (rect.right(), rect.bottom());
    let corners = [
        (rect.x, rect.y),
        (right, rect.y),
        (rect.x, bottom),
        (right, bottom),
    ];
    let [(ax, ay), rest @ ..] = corners.map(|(x, y)| transform.transform_point(x, y));
    rest.iter()
        .fold([ax, ay, ax, ay], |[left, top, right, bottom], (x, y)| {
            [left.min(*x), top.min(*y), right.max(*x), bottom.max(*y)]
        })
}

/// Whether `clip` cuts nothing off a box, each given as left, top, right and bottom.
fn holds(clip: [f32; 4], [left, top, right, bottom]: [f32; 4]) -> bool {
    clip[0] <= left + SLACK
        && clip[1] <= top + SLACK
        && clip[2] >= right - SLACK
        && clip[3] >= bottom - SLACK
}

/// What two boxes have in common, each as left, top, right and bottom.
const fn overlap(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

/// How many items to skip in each list to get to one that is in both. Everything, if none is near.
fn differ(old: &[Item], new: &[Item]) -> (usize, usize) {
    for skipped in 1..=SEARCH {
        for gone in 0..=skipped {
            let added = skipped - gone;
            if let (Some(a), Some(b)) = (old.get(gone), new.get(added))
                && a == b
            {
                return (gone, added);
            }
        }
    }
    (old.len(), new.len())
}

/// Collects changed areas, and joins those that are cheaper to draw as one.
#[derive(Debug, Default)]
struct Changes {
    areas: Vec<Area>,
}

impl Changes {
    fn add(&mut self, mut area: Area) {
        let extra = |a: Area, b: Area| a.union(b).size() - a.size() - b.size();
        while let Some(at) = self.areas.iter().position(|&a| extra(a, area) <= JOIN) {
            area = area.union(self.areas.swap_remove(at));
        }
        if self.areas.len() < MAX_AREAS {
            self.areas.push(area);
            return;
        }
        if let Some(closest) = self.areas.iter_mut().min_by_key(|a| extra(**a, area)) {
            *closest = closest.union(area);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (u32, u32) = (800, 600);
    const RED: Color = Color::rgbf(0.8, 0.0, 0.0);
    const BLUE: Color = Color::rgbf(0.0, 0.0, 0.8);

    fn frame(record: impl FnOnce(&mut DrawList)) -> DrawList {
        let mut list = DrawList::default();
        list.start(WINDOW, 1.0);
        record(&mut list);
        list
    }

    fn square(x: f32, y: f32) -> Rect {
        Rect::new(x, y, 20.0, 20.0)
    }

    /// What has to be drawn again for a [`square`], with room for soft edges.
    const fn around(x: i32, y: i32) -> Area {
        Area {
            left: x - 1,
            top: y - 1,
            right: x + 21,
            bottom: y + 21,
        }
    }

    fn row(colors: &[Color]) -> DrawList {
        frame(|list| {
            for (color, x) in colors.iter().zip([0.0, 200.0, 400.0, 600.0]) {
                list.rect(square(x + 10.0, 10.0), *color);
            }
        })
    }

    #[test]
    fn the_same_frame_again_changes_nothing() {
        let draw = || {
            frame(|list| {
                list.rounded(square(0.0, 0.0), [4.0; 4], Corner::Smooth, Ink::Fill(RED));
                let mut path = Path::new();
                path.move_to(5.0, 5.0);
                path.bezier_to(5.0, 9.0, 9.0, 5.0, 9.0, 9.0);
                list.path(path, Ink::line(BLUE, 2.0).round_ends());
                list.save();
                list.rotate(0.3);
                list.set_alpha(0.5);
                list.circle(100.0, 100.0, 7.0, Ink::Fill(RED));
                list.restore();
            })
        };
        assert_eq!(draw().items.len(), 3);
        assert_eq!(draw().changes(&draw()), []);
    }

    #[test]
    fn only_what_changed_is_drawn_again() {
        let before = row(&[RED, RED, RED]);
        assert_eq!(row(&[RED, BLUE, RED]).changes(&before), [around(210, 10)]);
        // Something new at the end, at the start and in the middle.
        let added = row(&[RED, RED, RED, RED]);
        assert_eq!(added.changes(&before), [around(610, 10)]);
        assert_eq!(before.changes(&added), [around(610, 10)]);
        let first = frame(|list| {
            list.rect(square(10.0, 300.0), BLUE);
            for x in [10.0, 210.0, 410.0] {
                list.rect(square(x, 10.0), RED);
            }
        });
        assert_eq!(first.changes(&before), [around(10, 300)]);
        assert_eq!(before.changes(&first), [around(10, 300)]);
    }

    #[test]
    fn what_moves_is_drawn_where_it_was_and_where_it_is() {
        let at = |x| frame(|list| list.rect(square(x, 100.0), RED));
        let areas = at(500.0).changes(&at(100.0));
        assert_eq!(areas, [around(100, 100), around(500, 100)]);
        // Two that are close are cheaper as one.
        let [near] = at(104.0).changes(&at(100.0))[..] else {
            panic!("one area");
        };
        assert_eq!(near, around(100, 100).union(around(104, 100)));
    }

    #[test]
    fn swapping_two_things_that_overlap_draws_them_again() {
        let stack = |colors: [Color; 2]| {
            frame(|list| {
                list.rect(square(100.0, 100.0), colors[0]);
                list.rect(square(110.0, 100.0), colors[1]);
            })
        };
        let areas = stack([RED, BLUE]).changes(&stack([BLUE, RED]));
        assert_eq!(areas, [around(100, 100).union(around(110, 100))]);
        // The same two, one of them now in front of the other.
        let turned = frame(|list| {
            list.rect(square(110.0, 100.0), BLUE);
            list.rect(square(100.0, 100.0), RED);
        });
        let overlap = around(100, 100).shared(around(110, 100));
        let areas = turned.changes(&stack([RED, BLUE]));
        assert!(areas.iter().any(|area| area.contains(overlap)), "{areas:?}");
    }

    #[test]
    fn many_changes_become_a_few_areas_around_all_of_them() {
        let grid = |color| {
            frame(|list| {
                for x in 0..8_u8 {
                    for y in 0..6_u8 {
                        let (x, y) = (f32::from(x) * 100.0, f32::from(y) * 100.0);
                        list.rect(square(x + 40.0, y + 40.0), color);
                    }
                }
            })
        };
        let (before, after) = (grid(RED), grid(BLUE));
        let areas = after.changes(&before);
        assert!((1..=MAX_AREAS).contains(&areas.len()), "{areas:?}");
        for item in &after.items {
            let drawn = areas.iter().any(|area| area.contains(item.bounds));
            assert!(drawn, "{:?} is not in {areas:?}", item.bounds);
        }
    }

    #[test]
    fn a_list_with_nothing_in_common_is_drawn_whole() {
        let many = |color| {
            frame(|list| {
                for step in 0..200_u8 {
                    list.rect(square(f32::from(step) * 3.0, 10.0), color);
                }
            })
        };
        let areas = many(RED).changes(&many(BLUE));
        assert_eq!(areas.len(), 1);
        assert_eq!((areas[0].left, areas[0].right), (0, 618));
    }

    #[test]
    fn what_cannot_be_seen_is_left_out() {
        let list = frame(|list| {
            list.rect(square(-50.0, 0.0), RED);
            list.rect(square(0.0, 700.0), RED);
            list.save();
            list.set_alpha(0.0);
            list.rect(square(0.0, 0.0), RED);
            list.restore();
            list.clip(square(100.0, 100.0));
            list.rect(square(200.0, 100.0), RED);
            list.clip(square(110.0, 100.0));
            list.rect(square(80.0, 100.0), RED);
            list.rect(square(115.0, 100.0), RED);
        });
        // Only the last one is left, and only between the two clips. Soft edges can stick out.
        let bounds: Vec<_> = list.items.iter().map(|item| item.bounds).collect();
        let [left, top, right, bottom] = [114, 99, 121, 121];
        let seen = Area {
            left,
            top,
            right,
            bottom,
        };
        assert_eq!(bounds, [seen]);
    }

    #[test]
    fn a_clip_that_cuts_nothing_off_is_ignored() {
        let clipped = |x: f32| {
            let list = frame(|list| {
                list.clip(square(100.0, 100.0));
                list.rect(square(x, 100.0), RED);
            });
            list.items.into_iter().next().expect("a square")
        };
        let inside = clipped(100.0);
        assert_eq!(inside.bounds, around(100, 100));
        assert_eq!(inside.visible(Area::window(WINDOW)), None);
        // `FemtoVG` allows for rounding errors too.
        assert_eq!(clipped(100.01).visible(Area::window(WINDOW)), None);
        let cut = clipped(105.0);
        let clip = [100.0, 100.0, 120.0, 120.0];
        assert_eq!(cut.visible(Area::window(WINDOW)), Some(clip));
        let left = Area {
            left: 104,
            ..around(100, 100)
        };
        assert_eq!(cut.bounds, left);
    }

    #[test]
    fn a_part_takes_in_what_ends_right_behind_it() {
        let changed = |width: f32| {
            let draw = |color| {
                frame(|list| {
                    list.rect(Rect::new(50.0, 105.0, width, 5.0), BLUE);
                    list.rect(square(100.0, 100.0), color);
                })
            };
            let areas = draw(RED).changes(&draw(BLUE));
            let [area] = areas[..] else {
                panic!("one area, not {areas:?}");
            };
            area
        };
        let right = |right| Area {
            right,
            ..around(100, 100)
        };
        // The square is drawn up to 121, and the bar up to one pixel behind its end.
        assert_eq!(changed(60.0), right(121));
        assert_eq!(changed(70.5), right(122));
        assert_eq!(changed(72.0), right(123));
        // This one goes on for long enough to be cut.
        assert_eq!(changed(73.0), right(121));
    }

    #[test]
    fn bounds_follow_scale_and_rotation() {
        let list = frame(|list| {
            list.scale(2.0, 2.0);
            list.translate(100.0, 100.0);
            list.rotate(std::f32::consts::FRAC_PI_4);
            list.rect(Rect::centered(0.0, 0.0, 10.0, 10.0), RED);
        });
        // Half the diagonal of a square of 20 pixels is 14.1, and one more for the soft edge.
        let bounds = Area {
            left: 184,
            top: 184,
            right: 216,
            bottom: 216,
        };
        assert_eq!(list.items[0].bounds, bounds);
    }

    #[test]
    fn a_border_is_not_drawn_for_a_change_inside_of_it() {
        let border = |turn: f32| {
            let list = frame(|list| {
                list.translate(400.0, 300.0);
                list.rotate(turn);
                let rect = Rect::centered(0.0, 0.0, 400.0, 400.0);
                list.rounded(rect, [16.0; 4], Corner::Round, Ink::line(RED, 2.0));
            });
            list.items.into_iter().next().expect("a border")
        };
        let upright = border(0.0);
        assert!(upright.misses(around(400, 300)));
        assert!(upright.misses(around(10, 10)));
        // On its edge and in its corner.
        assert!(!upright.misses(around(195, 300)));
        assert!(!upright.misses(around(205, 105)));
        // Half turned, its corners are at the top and the sides.
        assert!(!border(std::f32::consts::FRAC_PI_4).misses(around(250, 150)));
    }

    #[test]
    fn a_part_is_drawn_inside_its_edges_only() {
        let list = frame(|list| list.rect(square(100.0, 100.0), RED));
        let item = &list.items[0];
        assert_eq!(item.visible(Area::window(WINDOW)), None);
        let left = Area {
            right: 110,
            ..around(100, 100)
        };
        assert_eq!(item.visible(left), Some([99.0, 99.0, 110.0, 121.0]));
        assert!(item.misses(around(200, 200)));
    }
}
