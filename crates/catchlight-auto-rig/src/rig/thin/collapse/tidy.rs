//! Evens out the triangles of a thinned sheet, and drops each vertex that
//! this makes needless.

use glam::DVec2;

use super::{
    Face, NARROW, REACH, Sheet, Surface, Vertex, Work, area, folds, least, least_kept, packed,
    shares,
};
use crate::ops::mesh::{KdTree, Locator, Triangle};

/// A triangle with an angle of fewer degrees is a sliver.
const SHARP: f64 = 25.0;
/// Of the allowed error, what evening out may use. To mend a sliver it may
/// use all.
const EVEN: f64 = 0.5;
/// How many neighbours a vertex may have to be dropped.
const MOST: usize = 12;
const ROUNDS: usize = 6;

/// The sheet as it was given, which tells how any place on it moves.
pub(super) struct Ground {
    locator: Locator,
    /// The vertices, and the triangles around each.
    tree: KdTree,
    fans: Vec<Vec<usize>>,
}

impl Ground {
    pub(super) fn new(sheet: &Sheet) -> Self {
        let mut fans: Vec<Vec<usize>> = vec![Vec::new(); sheet.rest.len()];
        for (t, tri) in sheet.tris.iter().enumerate() {
            for &v in tri {
                fans[v].push(t);
            }
        }
        let used = fans
            .iter()
            .zip(&sheet.rest)
            .filter(|(fan, _)| !fan.is_empty());
        let points: Vec<DVec2> = used.map(|(_, &p)| p).collect();
        fans.retain(|fan| !fan.is_empty());
        Self {
            locator: Locator::new(&sheet.rest, &sheet.tris, 1e-9),
            tree: KdTree::new(&points),
            fans,
        }
    }

    /// A place as shares of the corners of the triangle it lies in, or of the
    /// nearest one past the outline.
    fn shares(&self, sheet: &Sheet, p: DVec2) -> Option<(Triangle, [f64; 3])> {
        if let Some((t, w)) = self.locator.find(p) {
            return Some((sheet.tris[t], w));
        }
        let fan = self.fans.get(self.tree.nearest(p).1)?;
        let on = fan.iter().map(|&t| {
            let at = sheet.tris[t].map(|i| sheet.rest[i]);
            (sheet.tris[t], shares(at, area(at), p))
        });
        on.max_by(|a, b| least(a.1).total_cmp(&least(b.1)))
            .filter(|(_, w)| w.iter().all(|w| w.abs() <= REACH))
    }
}

/// The smallest angle of a triangle in degrees, below zero for one that is
/// turned over.
fn sharpest(at: [DVec2; 3]) -> f64 {
    let size = area(at);
    if size <= 0.0 {
        return -1.0;
    }
    let [a, b, c] = at;
    let mut sides = [(a, b), (b, c), (c, a)].map(|(p, q)| p.distance_squared(q));
    sides.sort_unstable_by(f64::total_cmp);
    let along = (sides[1] + sides[2] - sides[0]) / 2.0;
    size.atan2(along).to_degrees()
}

/// The triangles over a ring of corners whose smallest angle is largest, and
/// that angle.
fn over(ring: &[DVec2]) -> (f64, Vec<Triangle>) {
    let n = ring.len();
    let mut best = [[180.0_f64; MOST]; MOST];
    let mut apex = [[0_usize; MOST]; MOST];
    for gap in 2..n {
        for i in 0..n - gap {
            let k = i + gap;
            best[i][k] = f64::NEG_INFINITY;
            for j in i + 1..k {
                let angle = sharpest([ring[i], ring[j], ring[k]]);
                let angle = angle.min(best[i][j]).min(best[j][k]);
                if angle > best[i][k] {
                    best[i][k] = angle;
                    apex[i][k] = j;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(n);
    let mut open = vec![(0, n - 1)];
    while let Some((i, k)) = open.pop() {
        if k - i > 1 {
            let j = apex[i][k];
            out.push([i, j, k]);
            open.extend([(i, j), (j, k)]);
        }
    }
    (best[0][n - 1], out)
}

/// The vertices around one, in turn.
struct Ring {
    around: Vec<usize>,
    /// The first and the last, for a vertex of the outline.
    ends: Option<[usize; 2]>,
}

impl<S: Surface> Work<'_, S> {
    pub(super) fn tidy(&mut self) {
        self.centred = vec![0; self.verts.len()];
        let all: Vec<usize> = (0..self.verts.len()).collect();
        self.changed(&all);
        self.even(2);
        for _ in 0..ROUNDS {
            let dropped = self.drop_spare();
            self.even(2);
            if !dropped {
                break;
            }
        }
        self.even(4);
    }

    fn even(&mut self, rounds: usize) {
        for _ in 0..rounds {
            let mut changed = false;
            for v in 0..self.verts.len() {
                if self.verts[v].stamp > self.centred[v] {
                    self.centred[v] = self.clock;
                    changed |= self.centre(v).is_some();
                }
            }
            for t in 0..self.tris.len() {
                let around = self.corners(t).map(|v| self.verts[v].stamp);
                if around.into_iter().max() > Some(self.flipped[t]) {
                    self.flipped[t] = self.clock;
                    changed |= (0..3).any(|side| self.flip(t, side).is_some());
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Drops the vertices that nothing needs, the ones closest to their
    /// neighbours first.
    fn drop_spare(&mut self) -> bool {
        let there = (0..self.verts.len()).filter(|&v| !self.verts[v].fan.is_empty());
        let mut order: Vec<(f64, usize)> = there
            .map(|v| (self.reach(v, &self.neighbours(v)), v))
            .collect();
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut dropped = false;
        for (_, v) in order {
            dropped |= self.drop_one(v).is_some();
        }
        dropped
    }

    /// How far a vertex is from those around it.
    fn reach(&self, v: usize, around: &[usize]) -> f64 {
        let far = |&i: &usize| self.verts[i].at.distance(self.verts[v].at);
        around.iter().map(far).sum::<f64>() / around.len() as f64
    }

    /// None for a vertex that stays where it is, or where two outlines touch.
    fn ring(&self, v: usize) -> Option<Ring> {
        let vertex = &self.verts[v];
        if vertex.held {
            return None;
        }
        let mut pairs: Vec<[usize; 2]> = vertex.fan.iter().map(|&t| self.others(t, v)).collect();
        let first = pairs
            .iter()
            .position(|p| pairs.iter().all(|q| q[1] != p[0]));
        let inside = first.is_none();
        let mut last = *pairs.get(first.unwrap_or(0))?;
        let mut around = vec![last[0]];
        while let Some(at) = pairs.iter().position(|p| *p == last) {
            pairs.swap_remove(at);
            around.push(last[1]);
            last = pairs
                .iter()
                .copied()
                .find(|p| p[0] == last[1])
                .unwrap_or(last);
        }
        let ends = [around[0], around[around.len() - 1]];
        if !pairs.is_empty() || inside != (ends[0] == ends[1]) {
            return None;
        }
        if inside {
            around.pop();
        }
        Some(Ring {
            around,
            ends: (!inside).then_some(ends),
        })
    }

    fn sharpest(&self, tris: &[usize]) -> f64 {
        let angle = |&t: &usize| sharpest(self.corners(t).map(|i| self.verts[i].at));
        tris.iter().map(angle).fold(180.0, f64::min)
    }

    fn vertex(&self, at: DVec2) -> Option<Vertex> {
        let (corners, w) = self.ground.shares(self.sheet, at)?;
        let source: Vec<_> = corners.into_iter().zip(w).collect();
        let spot = source.iter().map(|&(i, w)| self.sheet.spots[i] * w).sum();
        Some(Vertex {
            row: packed(&self.surface.carry(at, spot, &source)?),
            at,
            spot,
            source,
            held: false,
            gone: false,
            fan: Vec::new(),
            stamp: 0,
        })
    }

    /// Whether an edge from `p` to `q` would run into the sheet elsewhere than
    /// at the vertices `near`.
    pub(super) fn crosses(&self, p: DVec2, q: DVec2, near: [usize; 3]) -> bool {
        self.tris.iter().flatten().any(|t| {
            [[0, 1], [1, 2], [2, 0]].iter().any(|side| {
                let edge = side.map(|k| t[k]);
                let [r, s] = edge.map(|i| self.verts[i].at);
                area([p, q, r]) * area([p, q, s]) < 0.0
                    && area([r, s, p]) * area([r, s, q]) < 0.0
                    && !edge.iter().any(|i| near.contains(i))
            })
        })
    }

    /// Whether the outline can run from `a` to `b` through `to` in place of
    /// `v`.
    fn reroutes(&self, v: usize, [a, b]: [usize; 2], to: &Vertex) -> bool {
        let near = [v, a, b];
        let [v, a, b] = near.map(|i| &self.verts[i]);
        [[a, v, to], [v, b, to]].into_iter().all(|swept| {
            let spots = swept.map(|p| p.spot);
            if area(swept.map(|p| p.at)) > 0.0 {
                !self.surface.gains(spots)
            } else {
                !self.surface.loses(spots)
            }
        }) && ![a, b].iter().any(|end| self.crosses(end.at, to.at, near))
    }

    /// Which of `new` holds each probe of the triangles `old`. None if the
    /// sheet strays or folds with `new` in their place and `moved` there, or
    /// uses more than this `share` of the allowed error and more than it did.
    fn holds(
        &self,
        old: &[usize],
        new: &[Triangle],
        moved: Option<(usize, &Vertex)>,
        share: f64,
    ) -> Option<Vec<usize>> {
        let own = |i: usize| &self.verts[i];
        let place = |i: usize| match moved {
            Some((v, to)) if v == i => to,
            _ => own(i),
        };
        let now = new.iter().map(|t| least_kept(t.map(place)));
        let now = now.fold(1.0, f32::min);
        if now < NARROW {
            let was = old.iter().map(|&t| least_kept(self.corners(t).map(own)));
            if folds(now, was.fold(1.0, f32::min)) {
                return None;
            }
        }
        let faces: Vec<Face> = new.iter().map(|&t| Face::new(t, place)).collect();
        let probes = || old.iter().flat_map(|&t| self.probes[t].iter().copied());
        let mut held = Vec::new();
        let worst = self.misses(probes(), &faces, place, 1.0, |face| held.push(face))?;
        if worst > share {
            let faces = old.iter().map(|&t| Face::new(self.corners(t), own));
            let faces: Vec<_> = faces.collect();
            let was = self.misses(probes(), &faces, own, 1.0, |_| ());
            if was.is_some_and(|was| worst > was) {
                return None;
            }
        }
        Some(held)
    }

    /// The share of the allowed error that evening out these triangles may
    /// use.
    fn leeway(&self, tris: &[usize]) -> f64 {
        if self.sharpest(tris) < SHARP {
            1.0
        } else {
            EVEN
        }
    }

    /// Puts `new` in place of the triangles `old`.
    fn lay(&mut self, old: &[usize], new: &[Triangle], held: &[usize]) {
        let mut probes = Vec::with_capacity(held.len());
        let around = old.iter().flat_map(|&t| self.corners(t));
        self.changed(&around.collect::<Vec<_>>());
        for &t in old {
            for v in self.corners(t) {
                self.verts[v].fan.retain(|&other| other != t);
            }
            probes.append(&mut self.probes[t]);
            self.tris[t] = None;
        }
        for (&t, &corners) in old.iter().zip(new) {
            for v in corners {
                self.verts[v].fan.push(t);
            }
            self.tris[t] = Some(corners);
        }
        for (probe, &face) in probes.into_iter().zip(held) {
            self.probes[old[face]].push(probe);
        }
    }

    /// Moves `v` if the sheet holds and has no angle around it sharper than
    /// `floor`.
    fn shift(&mut self, v: usize, ends: Option<[usize; 2]>, at: DVec2, floor: f64) -> Option<()> {
        let fan = self.verts[v].fan.clone();
        let tris: Vec<Triangle> = fan.iter().map(|&t| self.corners(t)).collect();
        let place = |i: usize| if i == v { at } else { self.verts[i].at };
        if tris.iter().any(|t| sharpest(t.map(place)) < floor) {
            return None;
        }
        let to = self.vertex(at)?;
        if ends.is_some_and(|ends| !self.reroutes(v, ends, &to)) {
            return None;
        }
        let held = self.holds(&fan, &tris, Some((v, &to)), self.leeway(&fan))?;
        self.lay(&fan, &tris, &held);
        let stamp = self.clock;
        self.verts[v] = Vertex { fan, stamp, ..to };
        Some(())
    }

    /// Takes a vertex towards the middle of those around it.
    fn centre(&mut self, v: usize) -> Option<()> {
        /// The height of an even triangle.
        const HEIGHT: f64 = 0.866;
        let Ring { around, ends } = self.ring(v)?;
        let at = self.verts[v].at;
        let to = if let Some(ends) = ends {
            let [a, b] = ends.map(|i| self.verts[i].at);
            let along = (b - a).try_normalize()?;
            along * (a.midpoint(b) - at).dot(along)
        } else {
            let next = around.iter().cycle().skip(1);
            let tips = around.iter().zip(next).map(|(&p, &q)| {
                let [p, q] = [p, q].map(|i| self.verts[i].at);
                p.midpoint(q) + (q - p).perp() * HEIGHT
            });
            tips.sum::<DVec2>() / around.len() as f64 - at
        };
        let least = 0.01 * self.reach(v, &around);
        let floor = self.sharpest(&self.verts[v].fan) + 0.3;
        [1.0, 0.5, 0.25]
            .into_iter()
            .take_while(|step| to.length() * step > least)
            .find_map(|step| self.shift(v, ends, at + to * step, floor))
    }

    /// Turns the edge between two triangles if that evens them out.
    fn flip(&mut self, t: usize, side: usize) -> Option<()> {
        let mut corners = self.tris[t]?;
        corners.rotate_left(side);
        let [a, b, c] = corners;
        let both = |u: &&usize| **u != t && self.corners(**u).contains(&c);
        let mut beside = self.verts[b].fan.iter().filter(both);
        let (Some(&u), None) = (beside.next(), beside.next()) else {
            return None;
        };
        let d = self.corners(u).into_iter().find(|i| ![b, c].contains(i))?;
        let (old, new) = ([t, u], [[a, b, d], [a, d, c]]);
        let angles = new.map(|t| sharpest(t.map(|i| self.verts[i].at)));
        if angles[0].min(angles[1]) <= self.sharpest(&old) + 0.5 {
            return None;
        }
        let held = self.holds(&old, &new, None, self.leeway(&old))?;
        self.lay(&old, &new, &held);
        Some(())
    }

    fn drop_one(&mut self, v: usize) -> Option<()> {
        let Ring { around, ends } = self.ring(v)?;
        if around.len() > MOST {
            return None;
        }
        if let Some([a, b]) = ends {
            let corner = [v, a, b].map(|i| &self.verts[i]);
            let (at, spots) = (corner.map(|p| p.at), corner.map(|p| p.spot));
            // A corner that sticks out goes, and a dent fills.
            let kept = if area(at) > 0.0 {
                !self.surface.loses(spots)
            } else {
                !self.surface.gains(spots) && !self.crosses(at[1], at[2], [v, a, b])
            };
            if !kept {
                return None;
            }
        }
        let fan = self.verts[v].fan.clone();
        let at: Vec<DVec2> = around.iter().map(|&i| self.verts[i].at).collect();
        let (angle, tris) = over(&at);
        // The last triangle of a vertex that has to stay does, too.
        let last = |&i: &usize| self.verts[i].held && self.verts[i].fan.len() == 1;
        if tris.is_empty() && around.iter().any(last) {
            return None;
        }
        if angle < self.sharpest(&fan).min(SHARP) {
            return None;
        }
        let new: Vec<Triangle> = tris.into_iter().map(|t| t.map(|i| around[i])).collect();
        let held = self.holds(&fan, &new, None, 1.0)?;
        self.lay(&fan, &new, &held);
        self.verts[v].gone = true;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use glam::{Vec2, dvec2};

    use super::super::{Source, Thinned, tests, thinned};
    use super::*;

    /// A round drawing of some radius, on a sheet that moves in some way.
    struct Round<F>(f64, F);

    impl<F> Round<F> {
        fn touches(&self, spots: [DVec2; 3]) -> bool {
            let [a, b, c] = spots;
            let inside = [[a, b, c], [c, b, a]].iter().any(|&[a, b, c]| {
                [[a, b], [b, c], [c, a]]
                    .iter()
                    .all(|&[p, q]| area([p, q, DVec2::ZERO]) >= 0.0)
            });
            let nearest = |p: DVec2, q: DVec2| {
                let along = (-p).dot(q - p) / p.distance_squared(q).max(1e-12);
                p.lerp(q, along.clamp(0.0, 1.0)).length()
            };
            inside || nearest(a, b).min(nearest(b, c)).min(nearest(c, a)) < self.0
        }
    }

    impl<F: Fn(DVec2) -> DVec2> Surface for Round<F> {
        fn loses(&self, spots: [DVec2; 3]) -> bool {
            self.touches(spots)
        }

        fn gains(&self, _: [DVec2; 3]) -> bool {
            false
        }

        fn carry(&self, at: DVec2, _: DVec2, _: &Source) -> Option<Vec<Vec2>> {
            Some(vec![(self.1(at) - at).as_vec2()])
        }
    }

    fn bend(p: DVec2) -> DVec2 {
        dvec2(p.x, p.y + 0.004 * p.length_squared())
    }

    fn angles(places: &[DVec2], thin: &Thinned) -> Vec<f64> {
        let at = |t: &Triangle| sharpest(t.map(|i| places[i]));
        thin.tris.iter().map(at).collect()
    }

    #[test]
    fn a_ring_is_filled_without_the_sliver_it_could_have() {
        let ring = [(0.0, 0.0), (2.0, 0.0), (4.0, 0.2), (4.0, 2.0), (0.0, 2.0)];
        let (angle, tris) = over(&ring.map(DVec2::from));
        assert_eq!(tris.len(), 3);
        assert!(angle > 35.0, "{angle}");
    }

    /// Points strewn over a disc, with a ragged outline around it.
    fn strewn() -> Vec<DVec2> {
        let around = (0..60_i32).map(|i| {
            let out = 53.0 + f64::from(i * 7 % 5);
            DVec2::from_angle(f64::from(i) / 60.0 * TAU) * out
        });
        let turn = DVec2::from_angle(TAU * 0.381_966);
        let mut way = DVec2::X;
        let within = (1..400_i32).map(|i| {
            way = way.rotate(turn);
            way * (2.6 * f64::from(i).sqrt() + f64::from(i % 3)).min(51.0)
        });
        around.chain(within).collect()
    }

    #[test]
    fn a_strewn_sheet_becomes_even_and_runs_as_it_did() {
        let sheet = tests::sheet(strewn(), bend, 0.5);
        let slivers = |thin: &Thinned, turn: f64| {
            let angles = angles(&tests::places(&sheet, thin), thin);
            let sharp = |angle: &&f64| **angle * turn < SHARP;
            angles.iter().filter(sharp).count()
        };
        let thin = thinned(&sheet, Round(50.0, bend));
        assert_eq!(slivers(&thin, 1.0), 0);

        let turn = |[a, b, c]: Triangle| [a, c, b];
        let turned = Sheet {
            tris: sheet.tris.iter().copied().map(turn).collect(),
            ..tests::sheet(strewn(), bend, 0.5)
        };
        let mut other = thinned(&turned, Round(50.0, bend));
        other.tris = other.tris.into_iter().map(turn).collect();
        assert_eq!(slivers(&other, 1.0), 0);
        assert_eq!(other.sources.len(), thin.sources.len());
    }

    #[test]
    fn a_held_vertex_keeps_a_triangle_where_nothing_is_painted() {
        let mut rest = strewn();
        let at = rest.len();
        rest.extend([(90.0, 0.0), (96.0, 0.0), (90.0, 6.0)].map(DVec2::from));
        let mut sheet = tests::sheet(rest, bend, 0.5);
        let apart = |t: &Triangle| t.iter().all(|&i| i >= at) || t.iter().all(|&i| i < at);
        sheet.tris.retain(apart);
        sheet.probes.clear();
        sheet.held[at] = true;
        let thin = thinned(&sheet, Round(50.0, bend));
        let named = thin.sources.iter().position(|s| s[..] == [(at, 1.0)]);
        assert!(named.is_some_and(|v| thin.tris.iter().flatten().any(|&i| i == v)));
    }
}
