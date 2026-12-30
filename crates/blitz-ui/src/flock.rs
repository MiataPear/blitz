//! The butterflies that cross the new tab page: how they fly, and which character goes where.
//!
//! Adapted from [ascii-animals](https://github.com/DesignerStephen1/ascii-animals) by Stephen Zhang
//! and drewdi. MIT licensed, see `licenses/ascii-animals-MIT.txt`.
//!
//! What a butterfly looks like is in `wings.rs`.
//!
//! Size stands in for distance: small butterflies are farther away, slower, and fainter.

use std::f32::consts::{PI, TAU};

use crate::geometry::Rect;
use crate::wings::{
    BODY, CLUB, Cover, EDGE_HEAVY, EDGE_LIGHT, FORE, MARGIN, Part, RAMP, WINGS, hash, line, pick,
};

/// Brightness steps from the page's background (0) to white.
pub(crate) const TONES: usize = 16;

const STEP: f32 = 1.0 / 60.0;
/// Steps between updates of the dust, which moves slowly.
const DUST_EVERY: u32 = 4;
/// Which way they travel: up and to the right.
const COURSE: f32 = -0.62;
/// Page area per butterfly.
const AREA: f32 = 95_000.0;
/// Speed of the nearest, in pixels per second.
const SPEED: f32 = 62.0;
const FLAPS_PER_SECOND: f32 = 2.1;
/// Depth of the farthest. The nearest has 1.
const FARTHEST: f32 = 0.3;
const STARTLE_RADIUS: f32 = 260.0;
/// How bright they stay behind the clock and the shortcuts.
const QUIET: f32 = 0.2;
/// Distance over which they dim.
const QUIET_EDGE: f32 = 70.0;

/// Less dust than this does not show.
const LEAST_DUST: f32 = 0.06;
/// Places on the page that are checked for dust at once.
const CHUNK: usize = 64;

/// Small random numbers, the same on every start.
#[derive(Debug)]
struct Random(u32);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1_u32 << 24) as f32
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + self.next() * (high - low)
    }
}

#[derive(Debug, Clone)]
struct Butterfly {
    id: i32,
    /// 0 far and faint, 1 near.
    depth: f32,
    span: f32,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    heading: f32,
    /// How its own course differs from the others', from -1 to 1.
    bias: f32,
    /// Where it is in a wing beat.
    phase: f32,
    /// How open its wings look from above.
    open: f32,
    /// 0 flapping, 1 gliding.
    glide: f32,
    glide_until: f32,
    flutter: (f32, f32),
    startled_until: f32,
}

/// One character on the page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cell {
    pub(crate) column: u16,
    pub(crate) row: u16,
    pub(crate) glyph: u8,
    /// Brightness of the character, below [`TONES`].
    pub(crate) tone: u8,
    /// Brightness of the block behind it. 0 for none.
    pub(crate) block: u8,
}

/// What a butterfly has at one place on the page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Ink {
    glyph: u8,
    tone: u8,
    block: u8,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Empty,
    /// A bare character. Never covers a solid one.
    Soft,
    /// A character on a block.
    Solid,
}

/// What there is to draw at every place on the page, row by row.
#[derive(Debug, Default)]
struct Sheet {
    places: Vec<Ink>,
    /// A bit for every place with something, so the empty ones need no look.
    drawn: Vec<u64>,
}

impl Sheet {
    fn put(&mut self, index: usize, ink: Ink) {
        self.places[index] = ink;
        self.drawn[index / 64] |= 1 << (index % 64);
    }

    fn is_solid(&self, index: usize) -> bool {
        self.places[index].kind == Kind::Solid
    }
}

/// The butterflies on the new tab page, and the dust they leave behind.
#[derive(Debug)]
pub(crate) struct Flock {
    size: (f32, f32),
    cell: (f32, f32),
    columns: usize,
    rows: usize,
    time: f32,
    steps: u32,
    moment: u32,
    /// Time that did not fill a whole step yet.
    rest: f32,
    /// Farthest first, so near ones are drawn over them.
    butterflies: Vec<Butterfly>,
    born: i32,
    random: Random,
    dust: Vec<f32>,
    spare: Vec<f32>,
    ink: Sheet,
}

impl Default for Flock {
    fn default() -> Self {
        Self {
            size: (0.0, 0.0),
            cell: (6.0, 9.0),
            columns: 0,
            rows: 0,
            time: 0.0,
            steps: 0,
            moment: 0,
            rest: 0.0,
            butterflies: Vec::new(),
            born: 0,
            random: Random(0x2F6E_2B1D),
            dust: Vec::new(),
            spare: Vec::new(),
            ink: Sheet::default(),
        }
    }
}

impl Flock {
    /// Fit the page, with characters of size `cell`.
    pub(crate) fn resize(&mut self, size: (f32, f32), cell: (f32, f32)) {
        if self.size == size && self.cell == cell || size.0 < 1.0 || size.1 < 1.0 {
            return;
        }
        let first = self.columns == 0;
        self.moment = self.moment.wrapping_add(1);
        self.size = size;
        self.cell = cell;
        self.columns = (size.0 / cell.0).ceil() as usize;
        self.rows = (size.1 / cell.1).ceil() as usize;
        let cells = self.columns * self.rows;
        self.dust = vec![0.0; cells];
        self.spare = vec![0.0; cells];
        self.ink = Sheet {
            places: vec![Ink::default(); cells],
            drawn: vec![0; cells.div_ceil(64)],
        };

        let count = ((size.0 * size.1 / AREA).round() as usize).clamp(3, 18);
        self.butterflies.truncate(count);
        for butterfly in &mut self.butterflies {
            butterfly.span = span(size, butterfly.depth);
        }
        while self.butterflies.len() < count {
            let new = self.hatch();
            let at = self.butterflies.iter().position(|b| b.depth > new.depth);
            self.butterflies
                .insert(at.unwrap_or(self.butterflies.len()), new);
        }
        if first {
            // Start in the middle of the flight, not with everyone doing the same.
            for _ in 0..120 {
                self.step();
            }
        }
    }

    /// A number that changes whenever [`Self::cells`] might.
    pub(crate) const fn moment(&self) -> u32 {
        self.moment
    }

    /// Let `seconds` pass.
    pub(crate) fn advance(&mut self, seconds: f32) {
        self.rest += seconds.min(0.1);
        while self.rest >= STEP {
            self.rest -= STEP;
            self.moment = self.moment.wrapping_add(1);
            self.step();
        }
    }

    /// Scare away the ones near a point on the page.
    pub(crate) fn startle(&mut self, x: f32, y: f32) {
        for b in &mut self.butterflies {
            let (dx, dy) = (b.x - x, b.y - y);
            let distance = dx.hypot(dy).max(1.0);
            if distance > STARTLE_RADIUS {
                continue;
            }
            let push = (1.0 - distance / STARTLE_RADIUS) * 460.0 * b.depth;
            b.vx += dx / distance * push;
            b.vy += dy / distance * push;
            b.startled_until = self.time + self.random.between(0.6, 1.2);
            b.glide_until = 0.0;
        }
        self.puff(x, y);
        self.moment = self.moment.wrapping_add(1);
    }

    /// Dust where the page was clicked.
    fn puff(&mut self, x: f32, y: f32) {
        for row in -5..=5_i32 {
            for column in -7..=7_i32 {
                let distance = (column as f32 / 7.0).hypot(row as f32 / 5.0);
                if distance <= 1.0 {
                    let x = x + column as f32 * self.cell.0;
                    let y = y + row as f32 * self.cell.1;
                    let grain = self.random.next();
                    self.shed(x, y, 1.6 * grain * (1.0 - distance));
                }
            }
        }
    }

    /// A new butterfly somewhere on the page, away from the others.
    fn hatch(&mut self) -> Butterfly {
        self.born += 1;
        let id = self.born;
        // Steps of the golden ratio give every few butterflies a good mix of near and far.
        let roll = (id as f32 * 0.618_034).fract();
        let depth = FARTHEST + (1.0 - FARTHEST) * roll.powf(1.5);
        let spots: [(f32, f32); 12] = std::array::from_fn(|_| {
            let x = self.random.between(0.0, self.size.0);
            (x, self.random.between(0.0, self.size.1))
        });
        let room = |spot: &(f32, f32)| {
            let others = self.butterflies.iter();
            others
                .map(|b| (b.x - spot.0).hypot(b.y - spot.1))
                .fold(f32::MAX, f32::min)
        };
        let best = spots.iter().max_by(|a, b| room(a).total_cmp(&room(b)));
        let (x, y) = best.copied().unwrap_or_default();
        let speed = cruise(depth);
        Butterfly {
            id,
            depth,
            span: span(self.size, depth),
            x,
            y,
            vx: COURSE.cos() * speed,
            vy: COURSE.sin() * speed,
            heading: COURSE,
            bias: self.random.between(-1.0, 1.0),
            phase: self.random.between(0.0, TAU),
            open: 1.0,
            glide: 0.0,
            glide_until: 0.0,
            flutter: (0.0, 0.0),
            startled_until: 0.0,
        }
    }

    fn step(&mut self) {
        self.time += STEP;
        self.steps += 1;
        if self.steps.is_multiple_of(DUST_EVERY) {
            self.settle_dust();
        }
        let others: Vec<_> = self
            .butterflies
            .iter()
            .map(|b| (b.id, b.x, b.y, b.depth, b.span))
            .collect();
        let sway = 0.1 * ((self.time * 0.13).sin() + 0.5 * (self.time * 0.31 + 1.7).sin());
        let mut butterflies = std::mem::take(&mut self.butterflies);
        for b in &mut butterflies {
            self.fly(b, sway, &others);
        }
        self.butterflies = butterflies;
    }

    fn fly(&mut self, b: &mut Butterfly, sway: f32, others: &[(i32, f32, f32, f32, f32)]) {
        let speed = cruise(b.depth);
        let course = COURSE + sway + b.bias * 0.3;
        let mut ax = (course.cos() * speed - b.vx) * 2.4;
        let mut ay = (course.sin() * speed - b.vy) * 2.4;

        // A random walk that keeps returning to zero, so the path zigzags without drifting off.
        let kick = STEP.sqrt() * 330.0 * (1.0 - 0.8 * b.glide) * (0.5 + 0.5 * b.depth);
        b.flutter.0 += -b.flutter.0 * 3.0 * STEP + self.random.between(-1.0, 1.0) * kick;
        b.flutter.1 += -b.flutter.1 * 3.0 * STEP + self.random.between(-1.0, 1.0) * kick;
        ax += b.flutter.0;
        ay += b.flutter.1;

        // Every downstroke pushes it on a little.
        let down = (-b.phase.sin()).max(0.0) * (1.0 - b.glide);
        ax += b.heading.cos() * down * speed * 1.4;
        ay += b.heading.sin() * down * speed * 1.4;

        for &(id, x, y, depth, span) in others {
            if id == b.id || (depth - b.depth).abs() > 0.25 {
                continue;
            }
            let (dx, dy) = (b.x - x, b.y - y);
            let distance = dx.hypot(dy);
            let reach = (b.span + span) * 0.5;
            if distance > 0.001 && distance < reach {
                let push = (1.0 - distance / reach) * 260.0;
                ax += dx / distance * push;
                ay += dy / distance * push;
            }
        }

        b.vx += ax * STEP;
        b.vy += ay * STEP;
        let startled = self.time < b.startled_until;
        let limit = speed * 2.2 + if startled { 300.0 } else { 0.0 };
        let fast = b.vx.hypot(b.vy);
        if fast > limit {
            b.vx *= limit / fast;
            b.vy *= limit / fast;
        }
        b.x += b.vx * STEP;
        b.y += b.vy * STEP;
        let fast = fast.min(limit);
        if self.has_crossed(b) {
            self.reenter(b, others);
        }
        if fast > 12.0 {
            let turn = (b.vy.atan2(b.vx) - b.heading + PI).rem_euclid(TAU) - PI;
            b.heading += turn.clamp(-3.0 * STEP, 3.0 * STEP);
        }

        if b.glide < 0.5 && self.time > b.glide_until && self.random.next() < 0.5 * STEP {
            b.glide_until = self.time + self.random.between(0.6, 1.6);
        }
        let gliding = if self.time < b.glide_until { 1.0 } else { 0.0 };
        b.glide += (gliding - b.glide) * 6.0 * STEP;
        let hurry = (fast / (speed * 2.0)).clamp(0.0, 1.0);
        // Small wings beat faster.
        let rate = FLAPS_PER_SECOND * (1.25 - 0.25 * b.depth) * (0.8 + 0.6 * hurry);
        b.phase = (b.phase + STEP * TAU * rate * (1.0 - 0.9 * b.glide)) % TAU;
        let beat = (0.5 + 0.5 * b.phase.cos()).powf(0.8);
        b.open = 0.14 + 0.86 * (beat * (1.0 - b.glide) + 0.96 * b.glide);

        // Downstrokes shake dust from the wing tips.
        let tip = FORE.from + (FORE.to - FORE.from) * FORE.peak;
        let out = FORE.reach * 0.95;
        let turn = b.heading.sin_cos();
        for side in [-1.0, 1.0] {
            let (x, y) = to_page(
                b,
                turn,
                FORE.root + tip.sin() * out,
                tip.cos() * out * b.open * side,
            );
            self.shed(x, y, (0.01 + 0.09 * down) * b.depth);
        }
    }

    /// Whether it has left by the far side, or got lost.
    fn has_crossed(&self, b: &Butterfly) -> bool {
        let edge = b.span * 0.7;
        b.x > self.size.0 + edge
            || b.y < -edge
            || b.x < -2.0 * edge
            || b.y > self.size.1 + 2.0 * edge
    }

    /// Bring it back in from the left or from below, where there is the most room.
    fn reenter(&mut self, b: &mut Butterfly, others: &[(i32, f32, f32, f32, f32)]) {
        let (width, height) = self.size;
        let edge = b.span * 0.6;
        let left = height * COURSE.cos();
        let below = width * -COURSE.sin();
        let mut most = -1.0;
        for _ in 0..8 {
            let (x, y) = if self.random.next() * (left + below) < left {
                (-edge, self.random.between(height * 0.15, height))
            } else {
                (self.random.between(0.0, width * 0.85), height + edge)
            };
            let others = others.iter().filter(|other| other.0 != b.id);
            let room = others.map(|other| (other.1 - x).hypot(other.2 - y));
            let room = room.fold(f32::MAX, f32::min);
            if room > most {
                most = room;
                (b.x, b.y) = (x, y);
            }
        }
        let speed = cruise(b.depth);
        (b.vx, b.vy) = (COURSE.cos() * speed, COURSE.sin() * speed);
        b.heading = COURSE;
        b.flutter = (0.0, 0.0);
        b.bias = self.random.between(-1.0, 1.0);
    }

    fn index(&self, x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (column, row) = ((x / self.cell.0) as usize, (y / self.cell.1) as usize);
        (column < self.columns && row < self.rows).then(|| row * self.columns + column)
    }

    fn shed(&mut self, x: f32, y: f32, amount: f32) {
        if let Some(index) = self.index(x, y) {
            self.dust[index] = (self.dust[index] + amount).min(1.2);
        }
    }

    /// Dust spreads a little and fades.
    fn settle_dust(&mut self) {
        let (columns, rows) = (self.columns, self.rows);
        let keep = (-STEP * DUST_EVERY as f32 * 1.1).exp();
        for row in 0..rows {
            let line = |row: usize| &self.dust[row * columns..][..columns];
            let here = line(row);
            let above = line(row.saturating_sub(1));
            let below = line((row + 1).min(rows - 1));
            let spare = &mut self.spare[row * columns..][..columns];
            let mut settle = |at: usize, left: f32, right: f32| {
                let around = left + right + above[at] + below[at];
                spare[at] = (here[at] * 12.0 + around) / 16.0 * keep;
            };
            let last = columns - 1;
            settle(0, here[0], here[last.min(1)]);
            for at in 1..last {
                settle(at, here[at - 1], here[at + 1]);
            }
            settle(last, here[last.saturating_sub(1)], here[last]);
        }
        std::mem::swap(&mut self.dust, &mut self.spare);
    }

    /// The characters to draw now. They dim near the `quiet` parts of the page.
    pub(crate) fn cells(&mut self, quiet: &[Rect]) -> Vec<Cell> {
        // Taken out, to write to it while the rest of `self` is read.
        let mut ink = std::mem::take(&mut self.ink);
        for b in &self.butterflies {
            self.draw(b, quiet, &mut ink);
        }
        self.show_dust(&mut ink, quiet);
        let mut cells = Vec::new();
        for (word, drawn) in ink.drawn.iter_mut().enumerate() {
            let mut left = std::mem::take(drawn);
            while left != 0 {
                let index = word * 64 + left.trailing_zeros() as usize;
                left &= left - 1;
                // Leaves the place empty for the next time.
                let ink = std::mem::take(&mut ink.places[index]);
                if ink.tone > 0 {
                    cells.push(Cell {
                        column: (index % self.columns) as u16,
                        row: (index / self.columns) as u16,
                        glyph: ink.glyph,
                        tone: ink.tone,
                        block: ink.block,
                    });
                }
            }
        }
        self.ink = ink;
        cells
    }

    /// Dust shows where nothing else is, and twinkles.
    fn show_dust(&self, ink: &mut Sheet, quiet: &[Rect]) {
        for (chunk, dust) in self.dust.chunks(CHUNK).enumerate() {
            // Most places have too little, and looking at all of a chunk is faster than one by one.
            let shows = |shows, dust: &f32| shows | (*dust >= LEAST_DUST);
            if !dust.iter().fold(false, shows) {
                continue;
            }
            for (at, dust) in dust.iter().enumerate() {
                let index = chunk * CHUNK + at;
                if *dust < LEAST_DUST || ink.places[index].kind != Kind::Empty {
                    continue;
                }
                let own = hash(i32::try_from(index).unwrap_or(0), 3, 7) * 40.0;
                let light = dust * (0.7 + 0.3 * (self.time * 4.0 + own).sin()) * 0.7;
                let dim = self.dim(index % self.columns, index / self.columns, quiet);
                ink.put(index, soft(0, light, dim));
            }
        }
    }

    /// How much of the brightness is left at a character.
    fn dim(&self, column: usize, row: usize, quiet: &[Rect]) -> f32 {
        let x = (column as f32 + 0.5) * self.cell.0;
        let y = (row as f32 + 0.5) * self.cell.1;
        let dim = quiet.iter().map(|rect| dimming(*rect, x, y));
        dim.fold(1.0, f32::min)
    }

    /// Work out the characters of one butterfly.
    fn draw(&self, b: &Butterfly, quiet: &[Rect], ink: &mut Sheet) {
        // The body turns a little with every beat.
        let (sin, cos) = (b.heading + 0.06 * b.phase.sin()).sin_cos();
        let fade = 1.0 - 0.72 * (1.0 - b.depth);
        let light = fade * (0.7 + 0.3 * b.open);
        let min_body = self.cell.0 * 0.4 / b.span;
        let reach = 0.62 * b.span;
        let first = |at: f32, size: f32| ((at - reach) / size).floor().max(0.0) as usize;
        let end = |at: f32, size: f32| ((at + reach) / size).ceil().max(0.0) as usize;
        let place = |x: f32, y: f32| {
            let (dx, dy) = (x - b.x, y - b.y);
            let u = (dx * cos + dy * sin) / b.span;
            (u, (dy * cos - dx * sin) / b.span)
        };
        let wings = &*WINGS;

        // How far the corners below are from the middle of a character.
        let (wide, tall) = (0.25 * self.cell.0 / b.span, 0.22 * self.cell.1 / b.span);
        let along = wide * cos.abs() + tall * sin.abs();
        let across = wide * sin.abs() + tall * cos.abs();
        let outline = wings.outline(b.open, min_body, (along, across));

        // One character to the right, and one down.
        let right = (self.cell.0 * cos / b.span, -self.cell.0 * sin / b.span);
        let down = (self.cell.1 * sin / b.span, self.cell.1 * cos / b.span);
        let corner = place(self.cell.0 / 2.0, self.cell.1 / 2.0);
        let columns = first(b.x, self.cell.0)..end(b.x, self.cell.0).min(self.columns);
        for row in first(b.y, self.cell.1)..end(b.y, self.cell.1).min(self.rows) {
            let below = row as f32;
            let start = (corner.0 + below * down.0, corner.1 + below * down.1);
            for (column, cover) in outline.row(start, right, &columns) {
                let (left, top) = (column as f32 * self.cell.0, row as f32 * self.cell.1);
                let (u, v) = place(left + self.cell.0 / 2.0, top + self.cell.1 / 2.0);
                let mut hits = 4;
                if cover == Cover::Some {
                    let xs = [0.25, 0.75, 0.25, 0.75].map(|part| left + part * self.cell.0);
                    let ys = [0.28, 0.28, 0.72, 0.72].map(|part| top + part * self.cell.1);
                    let us = std::array::from_fn(|i| place(xs[i], ys[i]).0);
                    let vs = std::array::from_fn(|i| place(xs[i], ys[i]).1);
                    hits = wings.count(us, vs, b.open, min_body);
                }
                let middle = wings.sample(u, v, b.open, min_body);
                hits += u8::from(middle.is_some());
                if hits == 0 {
                    continue;
                }
                let index = row * self.columns + column;
                // Tied to the body, so characters ride along with the butterfly.
                let own = |at: f32| nearest(at * b.span / (self.cell.0 * 0.9));
                let key = hash(own(u), own(v), b.id);
                let dim = self.dim(column, row, quiet);
                if let Some((part, bright)) = middle.filter(|_| hits >= 3) {
                    ink.put(
                        index,
                        self.solid(b, part, bright, (light, dim), (u, v, key)),
                    );
                } else if !ink.is_solid(index) {
                    let set: &[u8] = if hits >= 3 { &EDGE_HEAVY } else { &EDGE_LIGHT };
                    let light = light * (0.2 + 0.07 * f32::from(hits));
                    ink.put(index, soft(pick(set, key), light, dim));
                }
            }
        }
        self.feelers(b, fade, quiet, ink);
    }

    fn solid(
        &self,
        b: &Butterfly,
        part: Part,
        bright: f32,
        (light, dim): (f32, f32),
        (u, v, key): (f32, f32, f32),
    ) -> Ink {
        let solid = |glyph: u8, bright: f32, block: f32| Ink {
            glyph,
            tone: tone(bright * light, dim),
            block: steps(block * light, dim),
            kind: Kind::Solid,
        };
        match part {
            Part::Wing => {
                let glint = hash(
                    (key * 9973.0) as i32,
                    (self.time * 2.4 + key * 9.0) as i32,
                    7,
                );
                if glint < 0.006 {
                    return solid(RAMP[5], 1.0, 0.5);
                }
                // Brightness rolls over the wings as they tilt, like on a real one.
                let roll = self.time * 2.0 + u * 9.0 + v * 6.0 + b.open * 3.0 + b.heading * 2.0;
                let shade = |sine: f32| {
                    let bright = bright * (0.9 + 0.14 * sine);
                    let weight = bright + (key - 0.5) * 0.08;
                    solid(pick(&RAMP, weight), bright, bright * bright * 0.34)
                };
                // More sine is never darker, so when a little less and a little more look the same,
                // the exact sine does too.
                let sine = quick_sine(roll);
                let (less, more) = (shade(sine - 0.00001), shade(sine + 0.00001));
                if less == more {
                    less
                } else {
                    shade(roll.sin())
                }
            }
            Part::Margin => solid(pick(&MARGIN, key), bright, 0.0),
            Part::Spot => solid(CLUB, bright, 0.0),
            Part::Body => solid(pick(&BODY, key), bright, 0.12),
        }
    }

    /// Two feelers with round tips.
    fn feelers(&self, b: &Butterfly, fade: f32, quiet: &[Rect], ink: &mut Sheet) {
        let turn = b.heading.sin_cos();
        let sway = 0.012 * (self.time * 3.0 + b.id as f32).sin();
        for side in [-1.0, 1.0] {
            let from = to_page(b, turn, 0.16, 0.012 * side);
            let to = to_page(b, turn, 0.42 + sway, (0.13 + sway) * side);
            let (dx, dy) = (to.0 - from.0, to.1 - from.1);
            let glyph = line(dx, dy);
            let steps = (dx.hypot(dy) / (self.cell.0 * 0.5)).ceil().max(1.0) as usize;
            let mut last = None;
            for step in 1..=steps {
                let at = step as f32 / steps as f32;
                let index = self.index(from.0 + dx * at, from.1 + dy * at);
                let index = index.filter(|i| last != Some(*i) && !ink.is_solid(*i));
                if let Some(index) = index {
                    let dim = self.dim(index % self.columns, index / self.columns, quiet);
                    ink.put(index, soft(glyph, fade * 0.7, dim));
                    last = Some(index);
                }
            }
            if let Some(index) = last.filter(|_| b.span > 110.0) {
                let dim = self.dim(index % self.columns, index / self.columns, quiet);
                ink.put(index, soft(CLUB, fade, dim));
            }
        }
    }
}

/// Speed at a depth: far ones cross less of the page per second.
fn cruise(depth: f32) -> f32 {
    SPEED * (0.5 + 0.5 * depth)
}

/// Wingspan at a depth, in pixels.
fn span(size: (f32, f32), depth: f32) -> f32 {
    (size.0.min(size.1) * 0.36).clamp(140.0, 330.0) * depth
}

/// A point on a butterfly, as a point on the page. Takes the sine and cosine of its heading.
fn to_page(b: &Butterfly, (sin, cos): (f32, f32), u: f32, v: f32) -> (f32, f32) {
    (
        b.x + (u * cos - v * sin) * b.span,
        b.y + (u * sin + v * cos) * b.span,
    )
}

fn soft(glyph: u8, light: f32, dim: f32) -> Ink {
    Ink {
        glyph,
        tone: tone(light, dim),
        block: 0,
        kind: Kind::Soft,
    }
}

/// The tone of a character with this much light.
fn tone(light: f32, dim: f32) -> u8 {
    steps(light.sqrt() * light.sqrt().sqrt(), dim)
}

/// How many steps of brightness this much light is.
fn steps(light: f32, dim: f32) -> u8 {
    let steps = (TONES - 1) as f32;
    nearest((light * dim * steps).clamp(0.0, steps)) as u8
}

/// The sine, less than 0.00001 off. The exact one is slow on some systems.
fn quick_sine(at: f32) -> f32 {
    let half_turns = nearest(at * (1.0 / PI));
    let rest = f64::from(at) - f64::from(half_turns) * std::f64::consts::PI;
    let rest = rest as f32;
    let square = rest * rest;
    // The first terms of its Taylor series.
    let series = 1.0 / 120.0 - square * (1.0 / 5040.0 - square * (1.0 / 362_880.0));
    let sine = rest - rest * square * (1.0 / 6.0 - square * series);
    if half_turns % 2 == 0 { sine } else { -sine }
}

/// The same as `round` for numbers up to four million, without a slow call for most. Next to a half
/// it still takes the call, because systems do not agree on those.
fn nearest(at: f32) -> i32 {
    // Numbers this large have no room for a fraction, so adding one rounds.
    const LARGE: f32 = 12_582_912.0;
    let sum = at + LARGE;
    if (at - (sum - LARGE)).abs() > 0.499 {
        return at.round() as i32;
    }
    sum.to_bits().cast_signed() - LARGE.to_bits().cast_signed()
}

/// How much of the brightness is left at a point: all of it far from `rect`, little inside.
fn dimming(rect: Rect, x: f32, y: f32) -> f32 {
    let dx = (rect.x - x).max(x - rect.right()).max(0.0);
    let dy = (rect.y - y).max(y - rect.bottom()).max(0.0);
    if dx.max(dy) >= QUIET_EDGE {
        return 1.0;
    }
    let t = ((dx * dx + dy * dy).sqrt() / QUIET_EDGE).min(1.0);
    QUIET + (1.0 - QUIET) * t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wings::GLYPHS;

    const SIZE: (f32, f32) = (1440.0, 758.0);
    const CELL: (f32, f32) = (6.0, 9.0);

    fn flock() -> Flock {
        let mut flock = Flock::default();
        flock.resize(SIZE, CELL);
        flock
    }

    fn places(flock: &Flock) -> Vec<(f32, f32)> {
        flock.butterflies.iter().map(|b| (b.x, b.y)).collect()
    }

    #[test]
    fn they_keep_crossing_the_page() {
        let mut flock = flock();
        let count = flock.butterflies.len();
        assert!((6..=18).contains(&count));
        for _ in 0..60 * 30 {
            flock.step();
            for b in &flock.butterflies {
                assert!(b.x.is_finite() && b.y.is_finite());
                assert!((0.1..=1.01).contains(&b.open));
                let edge = b.span * 1.5;
                assert!(b.x > -edge && b.x < SIZE.0 + edge);
                assert!(b.y > -edge && b.y < SIZE.1 + edge);
            }
        }
        assert_eq!(flock.butterflies.len(), count);
        assert!(flock.cells(&[]).len() > 300);
    }

    #[test]
    fn far_ones_are_drawn_first() {
        let depths: Vec<_> = flock().butterflies.iter().map(|b| b.depth).collect();
        assert!(depths.is_sorted());
    }

    #[test]
    fn cells_fit_the_page_and_dim_behind_the_clock() {
        let mut flock = flock();
        flock.advance(0.1);
        let page = Rect::new(0.0, 0.0, SIZE.0, SIZE.1);
        let brightest = |cells: &[Cell]| cells.iter().map(|cell| cell.tone).max();
        let bright = flock.cells(&[]);
        for cell in &bright {
            assert!(usize::from(cell.column) < flock.columns);
            assert!(usize::from(cell.row) < flock.rows);
            assert!(usize::from(cell.glyph) < GLYPHS.len());
            assert!(usize::from(cell.tone) < TONES && usize::from(cell.block) < TONES);
        }
        assert!(brightest(&bright) > Some(12));
        assert!(brightest(&flock.cells(&[page])) < Some(5));
    }

    /// Everything [`Flock::draw`] skips must be what looking at every point would find too.
    #[test]
    fn shortcuts_find_what_plain_sampling_finds() {
        let mut flock = flock();
        for pose in 0..8_u8 {
            flock.resize(SIZE, if pose < 4 { CELL } else { (7.2, 8.8) });
            flock.advance(0.1);
            for b in &flock.butterflies {
                let mut ink = Sheet {
                    places: vec![Ink::default(); flock.dust.len()],
                    drawn: vec![0; flock.dust.len()],
                };
                flock.draw(b, &[], &mut ink);
                let (sin, cos) = (b.heading + 0.06 * b.phase.sin()).sin_cos();
                let (wide, tall) = flock.cell;
                for (index, ink) in ink.places.iter().enumerate() {
                    let (column, row) = (index % flock.columns, index / flock.columns);
                    let hit = |fx: f32, fy: f32| {
                        let dx = column as f32 * wide + fx * wide - b.x;
                        let dy = row as f32 * tall + fy * tall - b.y;
                        let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
                        let min_body = wide * 0.4 / b.span;
                        WINGS.sample(u / b.span, v / b.span, b.open, min_body)
                    };
                    let corners = [(0.25, 0.28), (0.75, 0.28), (0.25, 0.72), (0.75, 0.72)];
                    let corners = corners.iter().filter(|(x, y)| hit(*x, *y).is_some());
                    let (hits, middle) = (corners.count(), hit(0.5, 0.5).is_some());
                    // Glyphs from 12 on are feelers.
                    let is_wing = ink.kind != Kind::Empty && ink.glyph < 12;
                    let is_solid = ink.kind == Kind::Solid;
                    assert_eq!(is_solid, middle && hits >= 2, "{column} {row} {b:?}");
                    assert!(is_wing <= (hits > 0 || middle), "{column} {row} {b:?}");
                    assert!(ink.kind != Kind::Empty || hits == 0 && !middle);
                }
            }
        }
    }

    #[test]
    fn quick_numbers_are_as_good_as_slow_ones() {
        for at in -32_000..32_000_i16 {
            let at = f32::from(at) * 0.0125;
            assert!((quick_sine(at) - at.sin()).abs() < 0.00001, "{at}");
            for at in [at, at.next_up(), at.next_down()] {
                assert_eq!(nearest(at), at.round() as i32, "{at}");
            }
        }
    }

    #[test]
    fn a_click_scares_the_ones_nearby_only() {
        let (mut calm, mut scared) = (flock(), flock());
        assert_eq!(places(&calm), places(&scared), "every start is the same");
        let target = scared.butterflies.last().expect("butterflies").clone();
        scared.startle(target.x - 30.0, target.y);
        let before = places(&calm);
        for _ in 0..20 {
            calm.step();
            scared.step();
        }
        let moved = places(&calm).into_iter().zip(places(&scared));
        for ((calm, scared), before) in moved.zip(before) {
            let away = (before.0 - target.x + 30.0).hypot(before.1 - target.y);
            let change = (calm.0 - scared.0).hypot(calm.1 - scared.1);
            if away < 60.0 {
                assert!(change > 30.0, "{change} at {away}");
            } else if away > STARTLE_RADIUS + 60.0 {
                assert!(change < 30.0, "{change} at {away}");
            }
        }
    }
}
