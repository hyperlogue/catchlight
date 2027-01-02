//! The hairs that stand off the lash of an open eye. Each is found from its tip down, and
//! drawn again with smooth edges.

use std::ops::Range;

use glam::{DMat2, DVec2, Vec3, Vec4, dvec2, vec3};

use crate::grid::Grid;
use crate::ops::label::runs;
use crate::ops::math::percentile;

/// What is rooted this far in from the outer end of a lash is a strand that it runs out
/// in, and not a hair.
const STRANDS: f64 = 0.56;
/// How long hairs and strands are at least and at most, and how wide one is at most, in
/// widths of the lash.
const LEAST: [f64; 2] = [0.05, 0.07];
const MOST: [f64; 2] = [0.11, 0.25];
const WIDE: f64 = 0.12;
/// How long one is drawn at least, in pixels. What is shorter may be a bump of a coarse
/// edge.
const SEEN: f64 = 3.0;
/// How many times as large as it a square is at least that is as wide as it is long.
/// What is smaller is a blot.
const SLENDER: f64 = 2.2;
/// How much wider than below it may get on its way up, as a share of that and in pixels.
/// Where it gets wider than that, another line crosses it, past which it goes on
/// straight up to so many pixels aside.
const WIDER: [f64; 2] = [1.5, 2.0];
const ASIDE: f64 = 2.0;
/// How far out of the rest of it its front may start, in pixels. Farther out is that of
/// something else.
const OTHER: f64 = 3.0;
/// How much of a place is of a hair at least, and how much of it one covers.
const INKED: [f64; 2] = [0.4, 0.25];
/// How much of the middle of it is covered at least, all in all. What is paler is no hair.
const SOLID: f64 = 0.55;
/// How far past what can be seen of it its tip is at least, in pixels.
const TIP: f64 = 1.5;
/// How far its sides may be off those that were found, as a share of how wide it is.
const OFF: f64 = 0.4;
/// How far past both ends of a lash they are looked for, in its lengths.
const PAST: f64 = 0.05;

/// A thorn with a back that leaves the stroke along it. Places are as far along the lash
/// as `x` says, and as far above its stroke as `y` says.
#[derive(Debug, Clone)]
pub struct Hair {
    tip: DVec2,
    /// Where its front starts on the stroke, and how far it bows out on the way up.
    front: DVec2,
    /// Where its back starts there, and where that bends up.
    back: DVec2,
    /// Which way its tip is from there.
    lean: f64,
    pub tone: Vec3,
    solid: f64,
}

impl Hair {
    /// Through the sides of `rows`, up to its `tip`.
    fn through(rows: &[Row], tip: DVec2, lean: f64) -> Self {
        let off = |row: &Row, way: f64| row.side(way) - row.high / tip.y * tip.x;
        let front = rows
            .iter()
            .map(|row| (Self::front(row.high / tip.y), off(row, lean)));
        let front = fit(front, DMat2::from_diagonal(dvec2(0.0, 0.02)));
        let back = rows
            .iter()
            .map(|row| (Self::back(row.high / tip.y), off(row, -lean)));
        let even = 0.01 * DMat2::from_cols(dvec2(1.0, -1.0), dvec2(-1.0, 1.0));
        let mut back = fit(back, even);
        if (back.x - back.y) * lean > 0.0 {
            // It does not turn back in below.
            let straight = rows
                .iter()
                .map(|row| (dvec2(1.0 - row.high / tip.y, 0.0), off(row, -lean)));
            back = DVec2::splat(fit(straight, DMat2::from_diagonal(DVec2::Y)).x);
        }
        let paint: Vec4 = rows.iter().map(|row| row.paint).sum();
        Self {
            tip,
            front,
            back,
            lean,
            tone: paint.truncate() / paint.w.max(1e-6),
            solid: rows.iter().map(|row| row.solid).fold(0.0, f64::max),
        }
    }

    /// How high it stands off the stroke.
    pub const fn high(&self) -> f64 {
        self.tip.y
    }

    /// Where its front starts.
    pub const fn root(&self) -> f64 {
        self.front.x
    }

    /// It with what is along the lash and above it `scaled`.
    pub fn scaled(&self, by: DVec2) -> Self {
        Self {
            tip: self.tip * by,
            front: self.front * by.x,
            back: self.back * by.x,
            ..*self
        }
    }

    /// Where its front and its back are that `high` up.
    fn sides(&self, high: f64) -> [f64; 2] {
        let t = (high / self.tip.y).clamp(0.0, 1.0);
        let [front, back] = [(Self::front(t), self.front), (Self::back(t), self.back)]
            .map(|(terms, side)| terms.dot(side) + t * self.tip.x);
        [front, back]
    }

    /// How much of both numbers of its front, or of its back, is in where that is a share
    /// `t` of the way up.
    fn front(t: f64) -> DVec2 {
        dvec2(1.0 - t, t * (1.0 - t))
    }

    fn back(t: f64) -> DVec2 {
        let s = t.sqrt();
        dvec2((1.0 - s) * (1.0 - s), 2.0 * s * (1.0 - s))
    }

    /// How much it covers of what is around `p`, which is as large as its edges are
    /// `soft`.
    pub fn covers(&self, p: DVec2, soft: f64) -> f64 {
        if p.y > self.tip.y {
            return 0.0;
        }
        let (high, by) = (p.y.max(0.0), 0.02 * self.tip.y);
        let low = (high - by).max(0.0);
        let [on, below, above] = [high, low, high + by].map(|high| self.sides(high));
        let within = |side: usize, way: f64| {
            let slope = (above[side] - below[side]) / (high + by - low);
            (way * (on[side] - p.x) / slope.hypot(1.0)).min(0.5 * soft)
        };
        let across = within(0, self.lean) + within(1, -self.lean);
        self.solid * (across / soft).clamp(0.0, 1.0)
    }
}

/// What a place above the stroke shows: whether it is of a hair, how much of it one
/// covers, how solid it is, and its colour.
pub type Shown = [f64; 6];

/// By which cells of each row a hair goes down from its tip.
type Traced = Vec<(usize, Range<usize>)>;

/// A row of a hair.
#[derive(Debug, Clone, Copy)]
struct Row {
    high: f64,
    middle: f64,
    wide: f64,
    /// How much of its middle it covers.
    covers: f64,
    /// Its colours times how much they count, and the sum of that.
    paint: Vec4,
    solid: f64,
}

impl Row {
    const fn place(&self) -> DVec2 {
        dvec2(self.middle, self.high)
    }

    /// Where it ends that `way`.
    const fn side(&self, way: f64) -> f64 {
        self.middle + way * 0.5 * self.wide
    }
}

/// What is above the stroke of a lash, laid out straight.
pub struct Above {
    /// By how far up and how far along.
    cells: Grid<Shown>,
    /// How large a cell is, and how far before the lash the first one is.
    step: f64,
    past: f64,
    width: f64,
    long: f64,
}

impl Above {
    /// Of a lash `width` wide and `long` along its middle, of pixels as large as `pixel`.
    /// `shown` has what is there that far along it and that far above its stroke.
    pub fn of(
        [width, long]: [f64; 2],
        pixel: f64,
        shown: impl Fn(DVec2) -> Shown + Send + Sync,
    ) -> Self {
        let (step, past) = (0.5 * pixel, PAST * long);
        let count = |far: f64| (far / step).ceil() as usize;
        let at = |i: usize| (i as f64 + 0.5) * step;
        let (h, w) = (count(1.1 * MOST[1] * width), count(long + 2.0 * past));
        let mut cells = Grid::par_from_fn(h, w, |y, x| shown(dvec2(at(x) - past, at(y))));
        let inside = count(2.0 * past)..w - count(2.0 * past);
        for y in 0..h {
            // The stroke has a soft edge, which is there from end to end.
            let row = cells.row_mut(y);
            let edge: Vec<f64> = row[inside.clone()].iter().map(|cell| cell[1]).collect();
            let edge = percentile(&edge, 50.0).min(0.9);
            for cell in row {
                cell[1] = ((cell[1] - edge) / (1.0 - edge)).max(0.0);
            }
        }
        Self {
            cells,
            step,
            past,
            width,
            long,
        }
    }

    /// Its hairs, and the strands of its inner end.
    pub fn hairs(&self) -> [Vec<Hair>; 2] {
        let mut found = [Vec::new(), Vec::new()];
        for traced in self.traced() {
            if let Some((strand, hair)) = self.hair(&traced) {
                found[usize::from(strand)].push(hair);
            }
        }
        found
    }

    fn least(&self, strand: bool) -> f64 {
        (LEAST[usize::from(strand)] * self.width).max(2.0 * SEEN * self.step)
    }

    fn inked(&self, y: usize, x: usize) -> bool {
        let [own, covers, ..] = self.cells[(y, x)];
        own > INKED[0] && covers > INKED[1]
    }

    /// The middle of a run of cells.
    fn middle(&self, (y, run): &(usize, Range<usize>)) -> DVec2 {
        let along = 0.5 * (run.start + run.end) as f64 * self.step - self.past;
        dvec2(along, (*y as f64 + 0.5) * self.step)
    }

    /// Each from its tip down to the stroke, or to where it meets another.
    fn traced(&self) -> Vec<Traced> {
        let meet = |a: &Range<usize>, b: &Range<usize>| a.start <= b.end && b.start <= a.end;
        // What goes down to the stroke.
        let mut rooted: Vec<Vec<Range<usize>>> = Vec::new();
        for y in 0..self.cells.h() {
            let inked: Vec<bool> = (0..self.cells.w()).map(|x| self.inked(y, x)).collect();
            let mut own = runs(&inked);
            own.retain(|run| match rooted.last() {
                Some(under) if y > 3 => under.iter().any(|under| meet(under, run)),
                _ => {
                    let share = self.middle(&(y, run.clone())).x / self.long;
                    (0.03..0.97).contains(&share)
                }
            });
            rooted.push(own);
        }

        let long = |way: &Traced| {
            let [tip, root] = [0, way.len() - 1].map(|i| self.middle(&way[i]));
            tip.distance(root)
        };
        let (mut found, mut open) = (Vec::new(), Vec::<Traced>::new());
        for (y, row) in rooted.into_iter().enumerate().rev() {
            let mut next = Vec::new();
            for run in row {
                let mut over: Vec<&Traced> = open.iter().collect();
                over.retain(|way| meet(&way[way.len() - 1].1, &run));
                over.dedup_by_key(|way| way[0].clone());
                let whole = over.iter().filter(|way| long(way) >= self.least(false));
                let whole: Vec<Traced> = whole.map(|&way| way.clone()).collect();
                let longest = over.into_iter().max_by(|a, b| long(a).total_cmp(&long(b)));
                let mut way = if whole.len() > 1 {
                    found.extend(whole);
                    Vec::new()
                } else {
                    longest.cloned().unwrap_or_default()
                };
                way.push((y, run));
                next.push(way);
            }
            open = next;
        }
        found.extend(open);
        found
    }

    /// The hair that was `traced`, and whether it is a strand.
    fn hair(&self, traced: &Traced) -> Option<(bool, Hair)> {
        let rows = traced.iter().rev().map(|(y, run)| self.row(*y, run));
        let rows: Vec<Row> = rows.filter(|row| row.wide < WIDE * self.width).collect();
        let foot = rows.first()?.middle;
        let strand = foot > STRANDS * self.long;
        let most = MOST[usize::from(strand)] * self.width;
        let rows = self.uncrossed(&rows, |p| (p.x - foot).hypot(p.y) < most);
        let last = rows.last()?;
        let end = last.place();
        let lean = if end.x < foot { -1.0 } else { 1.0 };
        let pixel = 2.0 * self.step;
        let front = |row: &Row| lean * row.side(lean);
        let inmost = rows.iter().map(front).fold(f64::INFINITY, f64::min);
        // Where it starts far out of where it is on the way up, that is of something else.
        let other = rows
            .iter()
            .take_while(|row| front(row) > inmost + OTHER * pixel);
        let rows = &rows[other.count()..];
        if rows.len() < 3 || rows[0].high > 0.5 * end.y {
            return None;
        }

        // One that ends bluntly gets a tip too.
        let past = TIP * pixel + 0.5 * last.wide;
        let way = end - rows[rows.len() / 2].place();
        let mut tip = end + past * way.normalize();
        tip.y = tip.y.max(end.y + self.step);
        let all = |of: fn(&Row) -> f64| rows.iter().map(of).sum::<f64>() / rows.len() as f64;
        let (wide, covers) = (all(|row| row.wide), all(|row| row.covers));
        let long = tip.distance(dvec2(rows[0].middle, 0.0));
        if long < self.least(strand) || long * long < SLENDER * wide * tip.y || covers < SOLID {
            return None;
        }

        let hair = Hair::through(rows, tip, lean);
        let off = rows.iter().map(|row| {
            let [front, back] = hair.sides(row.high);
            (front - row.side(lean)).abs() + (back - row.side(-lean)).abs()
        });
        let off = off.sum::<f64>() / rows.len() as f64;
        (off < OFF * (wide + pixel)).then_some((strand, hair))
    }

    /// What a hair has in a row, of which that `run` is inked.
    fn row(&self, y: usize, run: &Range<usize>) -> Row {
        let covers = |x: usize| self.cells[(y, x)][1];
        let fades = |to: usize, from: usize| {
            let own = covers(to);
            !self.inked(y, to) && own > 0.05 && own < covers(from) + 0.02
        };
        let (mut from, mut to) = (run.start, run.end);
        while from > 0 && fades(from - 1, from) {
            from -= 1;
        }
        while to < self.cells.w() && fades(to, to - 1) {
            to += 1;
        }
        let high = (y as f64 + 0.5) * self.step;
        let (mut sum, mut all, mut most) = (0.0, 0.0, 0.0);
        let (mut paint, mut solid) = (Vec4::ZERO, 0.0);
        for x in from..to {
            let [_, covers, alpha, r, g, b] = self.cells[(y, x)];
            sum += covers;
            all += covers * (x as f64 + 0.5);
            most = f64::max(most, covers);
            // What is next to the stroke has some of its colour.
            let counts = (covers.powi(4) * high) as f32;
            paint += counts * vec3(r as f32, g as f32, b as f32).extend(1.0);
            if high > 2.0 * self.step {
                // Next to the stroke it is as solid as that.
                solid = f64::max(solid, alpha);
            }
        }
        Row {
            high,
            middle: all / sum * self.step - self.past,
            wide: sum * self.step,
            covers: most,
            paint,
            solid,
        }
    }

    /// Those `rows` of a hair in which nothing crosses it, as long as they are `within`
    /// what it may be.
    fn uncrossed(&self, rows: &[Row], within: impl Fn(DVec2) -> bool) -> Vec<Row> {
        let pixel = 2.0 * self.step;
        let mut narrowest = f64::INFINITY;
        let mut kept: Vec<Row> = Vec::new();
        for &row in rows.iter().take_while(|row| within(row.place())) {
            if row.wide > WIDER[0] * narrowest + WIDER[1] * pixel {
                continue;
            }
            if let Some(below) = kept
                .last()
                .filter(|below| row.high - below.high > 1.5 * self.step)
            {
                let way = way(&kept);
                let on = below.middle + way.x / way.y.max(self.step) * (row.high - below.high);
                if (row.middle - on).abs() > 0.5 * row.wide + ASIDE * pixel {
                    break;
                }
            }
            if row.high > pixel {
                narrowest = narrowest.min(row.wide);
            }
            kept.push(row);
        }
        kept
    }
}

/// Which way a hair goes on from the last of its `rows`.
fn way(rows: &[Row]) -> DVec2 {
    let last = rows.len() - 1;
    let from = last - (rows.len() / 4).max(1).min(last);
    rows[last].place() - rows[from].place()
}

/// What the terms of each row are times, so that their sums are closest to its value.
/// `held` keeps that from running off.
fn fit(rows: impl Iterator<Item = (DVec2, f64)>, held: DMat2) -> DVec2 {
    let (mut own, mut to) = (held, DVec2::ZERO);
    for (terms, value) in rows {
        own += DMat2::from_cols(terms.x * terms, terms.y * terms);
        to += value * terms;
    }
    own.inverse() * to
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Vec3 = vec3(60.0, 40.0, 30.0);

    /// One that leans to its `tip` from between the places where its sides start.
    fn thorn(tip: DVec2, [front, back]: [f64; 2]) -> Hair {
        Hair {
            tip,
            front: dvec2(front, 0.0),
            back: dvec2(back, back + 0.8 * (front - back)),
            lean: if tip.x < front { -1.0 } else { 1.0 },
            tone: INK,
            solid: 1.0,
        }
    }

    /// What of `covered` above a lash 100 wide are its hairs, and its strands.
    fn found(covered: impl Fn(DVec2) -> f64 + Send + Sync) -> [Vec<Hair>; 2] {
        found_of(move |p| (covered(p), INK))
    }

    fn found_of(shown: impl Fn(DVec2) -> (f64, Vec3) + Send + Sync) -> [Vec<Hair>; 2] {
        let above = Above::of([100.0, 110.0], 0.5, |p| {
            let (covered, colour) = shown(p);
            let [r, g, b] = colour.to_array().map(f64::from);
            [covered, covered, covered, r, g, b]
        });
        above.hairs()
    }

    /// Whether `p` is in a box.
    fn inside(p: DVec2, x: Range<f64>, y: Range<f64>) -> f64 {
        f64::from(u8::from(x.contains(&p.x) && y.contains(&p.y)))
    }

    /// Asserts that one is where the other is, but for its very tip, which is too thin to
    /// be seen.
    fn alike(found: &Hair, drawn: &Hair, by: f64) {
        assert!(found.tip.distance(drawn.tip) < 1.8, "{found:?}");
        let mut high = 0.5;
        while high < drawn.tip.y - 1.5 {
            let sides = [found, drawn].map(|hair| hair.sides(high));
            for (a, b) in sides[0].iter().zip(sides[1]) {
                assert!((a - b).abs() < by, "{high}: {sides:?}");
            }
            high += 0.5;
        }
    }

    #[test]
    fn a_hair_is_drawn_again_as_it_was_but_for_a_ragged_edge() {
        for (tip, root) in [
            (dvec2(20.0, 8.0), [24.0, 31.0]),
            (dvec2(44.0, 7.0), [40.0, 33.0]),
            (dvec2(30.0, 9.0), [31.0, 35.0]),
        ] {
            let drawn = thorn(tip, root);
            let [hairs, strands] = found(|p| drawn.covers(p, 0.5));
            assert!(hairs.len() == 1 && strands.is_empty(), "{hairs:?}");
            alike(&hairs[0], &drawn, 0.4);

            // Every other row of pixels is off to a side.
            let ragged = |p: DVec2| dvec2(p.x + 0.5 * (2.0 * p.y).floor().rem_euclid(2.0), p.y);
            let [hairs, _] = found(|p| drawn.covers(ragged(p), 0.5));
            assert_eq!(hairs.len(), 1);
            alike(&hairs[0], &drawn, 0.6);
        }
    }

    #[test]
    fn a_hair_covers_what_is_between_its_sides_and_all_below_its_root() {
        let hair = thorn(dvec2(20.0, 8.0), [24.0, 31.0]);
        for high in [-2.0, 0.0, 1.0, 4.0, 6.0] {
            let [front, back] = hair.sides(high);
            let at = |x: f64| hair.covers(dvec2(x, high), 0.2);
            assert!(at(f64::midpoint(front, back)) > 0.99, "{high}");
            assert!(at(front - 0.3) == 0.0 && at(back + 1.0) == 0.0, "{high}");
        }
        assert_eq!(hair.covers(dvec2(20.0, 8.1), 0.2), 0.0);
        let half = hair.scaled(dvec2(1.0, 0.5));
        assert_eq!((half.high(), half.root()), (4.0, 24.0));
        assert_eq!(half.sides(2.0), hair.sides(4.0));
    }

    #[test]
    fn a_hair_goes_on_past_a_line_that_crosses_it_and_has_none_of_its_colour() {
        let drawn = thorn(dvec2(20.0, 9.0), [24.0, 31.0]);
        let red = vec3(200.0, 60.0, 50.0);
        // One goes along the whole lash, and the other is a short one.
        for along in [0.0..110.0, 18.0..27.5] {
            let [hairs, _] = found_of(|p| {
                let line = inside(p, along.clone(), 4.5..5.5);
                if line > 0.0 {
                    (line, red)
                } else {
                    (drawn.covers(p, 0.5), INK)
                }
            });
            assert_eq!(hairs.len(), 1, "{along:?}");
            alike(&hairs[0], &drawn, 0.6);
            assert!(hairs[0].tone.distance(INK) < 1.0, "{}", hairs[0].tone);
        }
    }

    #[test]
    fn hairs_that_meet_at_their_roots_are_two() {
        let drawn = [
            thorn(dvec2(20.0, 8.0), [24.0, 30.0]),
            thorn(dvec2(25.0, 9.0), [27.0, 36.0]),
        ];
        let [hairs, _] = found(|p| f64::max(drawn[0].covers(p, 0.5), drawn[1].covers(p, 0.5)));
        assert_eq!(hairs.len(), 2);
        for drawn in &drawn {
            let same = |hair: &&Hair| hair.tip.distance(drawn.tip) < 1.0;
            alike(hairs.iter().find(same).unwrap(), drawn, 0.8);
        }
    }

    #[test]
    fn what_lies_at_the_foot_of_a_hair_is_not_of_it() {
        let drawn = thorn(dvec2(12.0, 7.0), [20.0, 28.0]);
        let [hairs, _] = found(|p| f64::max(drawn.covers(p, 0.5), inside(p, 10.0..20.0, 0.0..1.5)));
        assert_eq!(hairs.len(), 1);
        assert!(hairs[0].tip.distance(drawn.tip) < 1.0);
        assert!(hairs[0].sides(1.0)[0] > 16.0, "{:?}", hairs[0]);
        // Of one that is behind that up to its tip, too little is seen to draw it.
        let hidden = |p| f64::max(drawn.covers(p, 0.5), inside(p, 9.0..20.0, 0.0..4.5));
        let hairs = found(hidden).concat();
        assert!(hairs.is_empty(), "{hairs:?}");
    }

    #[test]
    fn what_is_short_wide_pale_or_apart_from_the_stroke_is_no_hair() {
        let count = |covered: &(dyn Fn(DVec2) -> f64 + Sync)| found(covered).concat().len();
        let drawn = thorn(dvec2(20.0, 8.0), [24.0, 31.0]);
        assert_eq!(count(&|p| drawn.covers(p, 0.5)), 1);
        let short = thorn(dvec2(22.0, 2.5), [24.0, 26.0]);
        assert_eq!(count(&|p| short.covers(p, 0.5)), 0);
        assert_eq!(count(&|p| inside(p, 20.0..27.0, 0.0..7.0)), 0);
        assert_eq!(count(&|p| 0.5 * drawn.covers(p, 0.5)), 0);
        let apart = |p: DVec2| if p.y < 2.0 { 0.0 } else { drawn.covers(p, 0.5) };
        assert_eq!(count(&apart), 0);
    }

    #[test]
    fn the_soft_edge_of_a_stroke_is_no_hair_and_hides_none() {
        let edge = |p: DVec2| (0.5 - 0.15 * p.y).max(0.0);
        assert!(found(edge).concat().is_empty());
        let drawn = thorn(dvec2(17.0, 4.5), [23.0, 29.0]);
        let [hairs, _] = found(|p| f64::max(edge(p), drawn.covers(p, 0.5)));
        assert_eq!(hairs.len(), 1);
        alike(&hairs[0], &drawn, 0.5);
    }

    #[test]
    fn what_is_rooted_toward_the_nose_is_a_strand_and_may_be_longer() {
        let long = |root: f64| {
            let line = |p: DVec2| inside(p, root + p.y..root + p.y + 2.0, 0.0..40.0);
            let found = found(line);
            let strand = usize::from(found[0].is_empty());
            let [hair] = &found[strand][..] else {
                panic!("{found:?}");
            };
            (strand, hair.tip.distance(dvec2(root, 0.0)))
        };
        for (root, strand) in [(30.0, 0), (75.0, 1)] {
            let (found, long) = long(root);
            assert_eq!(found, strand);
            assert!((long - 100.0 * MOST[strand]).abs() < 2.5, "{root}: {long}");
        }
    }
}
