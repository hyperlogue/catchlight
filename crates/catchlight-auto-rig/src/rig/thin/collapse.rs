mod tidy;

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::{DVec2, Vec2};

use self::tidy::Ground;
use crate::ops::mesh::Triangle;

pub struct Sheet {
    pub rest: Vec<DVec2>,
    /// Where each vertex lies on the picture `Shown` reads.
    pub spots: Vec<DVec2>,
    pub tris: Vec<Triangle>,
    /// Where each vertex goes in each pose, from its rest place: all poses of
    /// the first vertex, then all of the second.
    pub moves: Vec<Vec2>,
    /// How much a mistake counts in each pose.
    pub weights: Vec<f32>,
    pub held: Vec<bool>,
    /// Points that show, as a triangle and the shares of its corners.
    pub probes: Vec<(usize, [f64; 3])>,
    pub error: f64,
}

/// A new vertex as shares of old ones, which can be negative.
pub type Source = Vec<(usize, f64)>;

pub trait Surface {
    /// Whether a triangle cut off the outline would take paint with it.
    fn loses(&self, spots: [DVec2; 3]) -> bool;
    /// Whether a triangle added to the outline would bring paint into view.
    fn gains(&self, spots: [DVec2; 3]) -> bool;
    /// Where a new vertex goes in each pose, or None for one that may not be
    /// made there.
    fn carry(&self, at: DVec2, spot: DVec2, source: &Source) -> Option<Vec<Vec2>>;
}

#[derive(Debug, Clone)]
pub struct Thinned {
    pub tris: Vec<Triangle>,
    pub sources: Vec<Source>,
    pub probes: Vec<Held>,
}

/// The triangle a probe lies in and the shares of its corners, on the thinned
/// sheet and on the one it came from.
#[derive(Debug, Clone)]
pub struct Held {
    pub now: (Triangle, [f64; 3]),
    pub was: (Triangle, [f64; 3]),
}

/// How many poses are worked out at once.
const LANES: usize = 8;

/// How far to the side and up something goes in each of that many poses.
type Pack = [[f32; LANES]; 2];

fn packed(moves: &[Vec2]) -> Vec<Pack> {
    let pack = |some: &[Vec2]| {
        let mut pack = Pack::default();
        for (lane, by) in some.iter().enumerate() {
            [pack[0][lane], pack[1][lane]] = by.to_array();
        }
        pack
    };
    moves.chunks(LANES).map(pack).collect()
}

/// The share of its size below which a triangle is close to turning over.
const NARROW: f32 = 0.1;

/// Whether a triangle that keeps the share `now` of its size is closer to
/// turning over than what kept the share `was`.
fn folds(now: f32, was: f32) -> bool {
    now < NARROW && now < was - 0.02
}

/// What share of its size at rest a triangle keeps in each pose.
fn kept([a, b, c]: [&Vertex; 3]) -> impl Iterator<Item = [f32; LANES]> {
    let (along, up) = (b.at - a.at, c.at - a.at);
    let share = along.perp_dot(up).recip() as f32;
    let (along, up) = (along.as_vec2(), up.as_vec2());
    let rows = a.row.iter().zip(&b.row).zip(&c.row);
    rows.map(move |((a, b), c)| {
        std::array::from_fn(|k| {
            let along = [along.x + b[0][k] - a[0][k], along.y + b[1][k] - a[1][k]];
            let up = [up.x + c[0][k] - a[0][k], up.y + c[1][k] - a[1][k]];
            (along[0] * up[1] - along[1] * up[0]) * share
        })
    })
}

/// The least share of its size at rest that a triangle keeps in any pose.
fn least_kept(corners: [&Vertex; 3]) -> f32 {
    let mut least = [f32::INFINITY; LANES];
    for kept in kept(corners) {
        for (least, kept) in least.iter_mut().zip(kept) {
            *least = if kept < *least { kept } else { *least };
        }
    }
    least.into_iter().fold(f32::INFINITY, f32::min)
}

/// The square of how far the share `w` of three corners is from `want` in the
/// pose where that counts most.
#[inline(never)]
fn farthest([a, b, c]: [&[Pack]; 3], w: [f64; 3], want: &[Pack], weights: &[[f32; LANES]]) -> f32 {
    let w = w.map(|w| w as f32);
    let mut worst = [0.0_f32; LANES];
    for ((((a, b), c), want), weight) in a.iter().zip(b).zip(c).zip(want).zip(weights) {
        let mut miss = Pack::default();
        for i in 0..2 {
            for k in 0..LANES {
                miss[i][k] = a[i][k] * w[0] + b[i][k] * w[1] + c[i][k] * w[2] - want[i][k];
            }
        }
        for k in 0..LANES {
            let gap = (miss[0][k] * miss[0][k] + miss[1][k] * miss[1][k]) * weight[k];
            worst[k] = if gap > worst[k] { gap } else { worst[k] };
        }
    }
    worst.into_iter().fold(0.0, f32::max)
}

#[derive(Clone)]
struct Vertex {
    at: DVec2,
    spot: DVec2,
    row: Vec<Pack>,
    source: Source,
    held: bool,
    gone: bool,
    /// The triangles around it.
    fan: Vec<usize>,
    /// When something around it changed last. What was found out before that is
    /// stale.
    stamp: usize,
}

enum Target {
    Old(usize),
    New(Box<Vertex>),
}

/// What becomes of the triangles around a vertex once it is another.
struct Merge {
    /// The other end of an outline edge that goes with it.
    with: Option<usize>,
    to: Target,
    /// The triangles that this changes and, of those that are left, the corners
    /// before and what they are after.
    fan: Vec<usize>,
    was: Vec<Triangle>,
    faces: Vec<Face>,
    /// What it costs however the sheet moves, and how far that strays where the
    /// vertices were that go.
    fixed: f64,
    own: f64,
}

struct Offer {
    cost: f64,
    from: usize,
    /// The other end of an outline edge that goes with it.
    with: Option<usize>,
    to: Target,
    stamp: usize,
}

impl PartialEq for Offer {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Offer {}

impl PartialOrd for Offer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Offer {
    fn cmp(&self, other: &Self) -> Ordering {
        let cheap = other.cost.total_cmp(&self.cost);
        cheap.then(other.from.cmp(&self.from))
    }
}

#[derive(Clone, Copy)]
struct Probe {
    at: DVec2,
    /// Among the probes of the sheet.
    index: usize,
}

struct Face {
    corners: Triangle,
    at: [DVec2; 3],
    area: f64,
}

impl Face {
    fn new<'v>(corners: Triangle, place: impl Fn(usize) -> &'v Vertex) -> Self {
        let at = corners.map(|i| place(i).at);
        Self {
            corners,
            at,
            area: area(at),
        }
    }
}

fn area([a, b, c]: [DVec2; 3]) -> f64 {
    (b - a).perp_dot(c - a)
}

fn longest([a, b, c]: [DVec2; 3]) -> f64 {
    a.distance(b).max(b.distance(c)).max(c.distance(a))
}

fn shares([a, b, c]: [DVec2; 3], area_abc: f64, p: DVec2) -> [f64; 3] {
    [area([p, b, c]), area([a, p, c]), area([a, b, p])].map(|part| part / area_abc)
}

const fn least([a, b, c]: [f64; 3]) -> f64 {
    a.min(b).min(c)
}

const fn is_flat([a, b, c]: Triangle) -> bool {
    a == b || b == c || c == a
}

/// The name of a vertex that is yet to be added.
const NEW: usize = usize::MAX;
/// How many triangles around a merge are worth looking at.
const MOST: usize = 28;
/// How far a new corner may lie from the triangle that tells its motion.
const REACH: f64 = 2.5;
/// Of the whole sheet, what one new corner may add to it.
const GROWTH: f64 = 0.02;

struct Work<'a, S> {
    sheet: &'a Sheet,
    surface: S,
    size: f64,
    /// Counts the changes.
    clock: usize,
    verts: Vec<Vertex>,
    tris: Vec<Option<Triangle>>,
    probes: Vec<Vec<Probe>>,
    /// Where each probe belongs in each pose.
    wanted: Vec<Vec<Pack>>,
    /// The square of how much a mistake counts in each pose.
    weights: Vec<[f32; LANES]>,
    /// The probe on each of the vertices that were given.
    own: Vec<Option<Probe>>,
    /// When it was last tried to even out what is around each vertex, and the
    /// edges of each triangle.
    centred: Vec<usize>,
    flipped: Vec<usize>,
    ground: Ground,
    /// Whether the given triangles run the other way around than `tris`.
    turned: bool,
}

impl<S: Surface> Work<'_, S> {
    fn others(&self, t: usize, v: usize) -> [usize; 2] {
        match self.tris[t] {
            Some([a, b, c]) if a == v => [b, c],
            Some([a, b, c]) if b == v => [c, a],
            Some([a, b, _]) => [a, b],
            None => [v, v],
        }
    }

    fn corners(&self, t: usize) -> Triangle {
        self.tris[t].unwrap_or_default()
    }

    /// The neighbours of `v` along the outline, or None inside the sheet. An
    /// error where two outlines touch.
    fn rim(&self, v: usize) -> Result<Option<[usize; 2]>, ()> {
        let pairs: Vec<_> = self.verts[v]
            .fan
            .iter()
            .map(|&t| self.others(t, v))
            .collect();
        let mut next = pairs
            .iter()
            .filter(|p| pairs.iter().all(|q| q[1] != p[0]))
            .map(|p| p[0]);
        let mut last = pairs
            .iter()
            .filter(|p| pairs.iter().all(|q| q[0] != p[1]))
            .map(|p| p[1]);
        match (next.next(), next.next(), last.next(), last.next()) {
            (None, _, None, _) => Ok(None),
            (Some(next), None, Some(last), None) => Ok(Some([next, last])),
            _ => Err(()),
        }
    }

    fn neighbours(&self, v: usize) -> Vec<usize> {
        let mut out = Vec::with_capacity(8);
        for &t in &self.verts[v].fan {
            for n in self.others(t, v) {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        out
    }

    fn shared(&self, v: usize, u: usize) -> usize {
        let far = self.neighbours(u);
        let near = self.neighbours(v);
        near.iter().filter(|n| far.contains(n)).count()
    }

    /// Whether `v` can become `u` without tearing the sheet. `rim` has its
    /// neighbours along the outline.
    fn joins(&self, v: usize, u: usize, rim: Option<[usize; 2]>) -> bool {
        if let Some([next, last]) = rim {
            if u != next && u != last {
                return false;
            }
            let round = [last, v, next].map(|i| &self.verts[i]);
            let turn = area(round.map(|p| p.at));
            let spots = round.map(|p| p.spot);
            // Without a corner that sticks out the sheet loses the corner,
            // and without one that dents it the sheet gains the dent.
            if turn > 0.0 && self.surface.loses(spots)
                || turn < 0.0
                    && (self.surface.gains(spots)
                        || self.crosses(round[0].at, round[2].at, [last, v, next]))
            {
                return false;
            }
        }
        let edge = |t: &&usize| self.corners(**t).contains(&u);
        self.shared(v, u) == self.verts[v].fan.iter().filter(edge).count()
    }

    /// The vertex that a corner is.
    fn place<'v>(&'v self, to: &'v Target) -> impl Fn(usize) -> &'v Vertex {
        move |i| match to {
            Target::New(new) if i == NEW => new,
            _ => &self.verts[i],
        }
    }

    /// `v` and `with` as `to`, which costs `extra`. None if a triangle turns over
    /// or all but vanishes.
    fn merge(&self, v: usize, with: Option<usize>, to: Target, extra: f64) -> Option<Merge> {
        let name = if let Target::Old(u) = to { u } else { NEW };
        let goes = |i: usize| i == v || Some(i) == with;
        let mut fan = self.verts[v].fan.clone();
        for t in with.into_iter().flat_map(|w| &self.verts[w].fan) {
            if !fan.contains(t) {
                fan.push(*t);
            }
        }
        let place = self.place(&to);
        let mut faces: Vec<Face> = Vec::with_capacity(fan.len());
        let mut turned = Vec::with_capacity(fan.len());
        for &t in &fan {
            let was = self.corners(t);
            let now = was.map(|i| if goes(i) { name } else { i });
            if is_flat(now) {
                continue;
            }
            let before = was.map(|i| self.verts[i].at);
            let (old, face) = (area(before), Face::new(now, &place));
            // A thinner corner turns over within the error.
            let thin = (2.0 * self.sheet.error).min(0.7 * old.abs() / longest(before));
            let size = face.area;
            if size * old <= 0.0 || size.abs() < thin * longest(face.at) || faces.len() == MOST {
                return None;
            }
            faces.push(face);
            turned.push(was);
        }
        if faces.is_empty() {
            return None;
        }
        // Between equals, prefer even corners.
        let needle = |face: &Face| 1.0 - face.area.abs() / longest(face.at).powi(2);
        let needle = 0.05 * faces.iter().map(needle).fold(0.0, f64::max);
        drop(place);
        Some(Merge {
            with,
            to,
            fan,
            was: turned,
            faces,
            fixed: extra + needle,
            own: 0.0,
        })
    }

    /// The same with how far the sheet strays at `v` and what goes with it. None
    /// if that is too far.
    fn tried(&self, v: usize, merge: Merge) -> Option<Merge> {
        let own = std::iter::once(v).chain(merge.with);
        let own = own.filter_map(|v| self.own.get(v).copied().flatten());
        let own = self.misses(own, &merge.faces, self.place(&merge.to), 1.0, |_| ())?;
        Some(Merge { own, ..merge })
    }

    /// What a merge costs: how far the sheet then strays, as a share of the
    /// allowed error, and what is fixed. None if that is as much as `most`, or if
    /// a triangle turns over.
    fn cost(&self, merge: &Merge, most: f64) -> Option<f64> {
        let place = self.place(&merge.to);
        if merge.own + merge.fixed >= most {
            return None;
        }
        let probes = merge
            .fan
            .iter()
            .flat_map(|&t| self.probes[t].iter().copied());
        let most_astray = (most - merge.fixed).min(1.0);
        let astray = self.misses(probes, &merge.faces, &place, most_astray, |_| ())?;
        let turns = |(face, was): (&Face, &Triangle)| {
            let now = face.corners.map(&place);
            least_kept(now) < NARROW && {
                let was = kept(was.map(|i| &self.verts[i]));
                kept(now)
                    .zip(was)
                    .any(|(now, was)| now.iter().zip(&was).any(|(&now, &was)| folds(now, was)))
            }
        };
        let folded = merge.faces.iter().zip(&merge.was).any(turns);
        let cost = astray.max(merge.own) + merge.fixed;
        (!folded && cost < most).then_some(cost)
    }

    /// How far `probes` land from their places on `faces`, as a share of the
    /// allowed error. None if that is more than `most`. `found` gets to know
    /// the face that holds each.
    fn misses<'v>(
        &self,
        probes: impl Iterator<Item = Probe>,
        faces: &[Face],
        place: impl Fn(usize) -> &'v Vertex,
        most: f64,
        mut found: impl FnMut(usize),
    ) -> Option<f64> {
        if most < 0.0 {
            return None;
        }
        let limit = (most * self.sheet.error).powi(2) as f32;
        let mut worst = 0.0_f32;
        for probe in probes {
            let (face, w) = holder(faces, probe.at)?;
            let rows = faces[face].corners.map(|i| &place(i).row[..]);
            let miss = farthest(rows, w, &self.wanted[probe.index], &self.weights);
            worst = worst.max(miss);
            if worst > limit {
                return None;
            }
            found(face);
        }
        Some(f64::from(worst).sqrt() / self.sheet.error)
    }

    /// The corner that can stand for both ends of the outline edge `a`-`b`:
    /// where the edges before and after it meet outside.
    ///
    /// What moves it is yet to be found.
    fn outside(&self, a: usize, b: usize) -> Option<Vertex> {
        if self.verts[a].held || self.verts[b].held || self.shared(a, b) != 1 {
            return None;
        }
        let edge = |t: &&usize| self.corners(**t).contains(&b);
        let t = *self.verts[a].fan.iter().find(edge)?;
        let x = self.corners(t).into_iter().find(|&i| i != a && i != b)?;
        let beyond = |v: usize, other: usize| {
            let rim = self.rim(v).ok().flatten()?;
            rim.into_iter().find(|&i| i != other)
        };
        let (before, after) = (beyond(a, b)?, beyond(b, a)?);
        if before == after {
            return None;
        }
        let ends = [a, b, x].map(|i| &self.verts[i]);
        let (p, q) = (self.verts[before].at, self.verts[after].at);
        let (along, back) = (ends[0].at - p, ends[1].at - q);
        let cross = along.perp_dot(back);
        if cross.abs() < 1e-9 * along.length() * back.length() {
            return None;
        }
        let far = (q - p).perp_dot(back) / cross;
        if far < 1.0 || (q - p).perp_dot(along) / cross < 1.0 {
            return None;
        }
        let at = p + along * far;
        let corners = ends.map(|p| p.at);
        let w = shares(corners, area(corners), at);
        if w[2] > 1e-9 || w.iter().any(|w| w.abs() > REACH) {
            return None;
        }
        if area([corners[0], at, corners[1]]).abs() > GROWTH * self.size {
            return None;
        }
        let spot = ends.iter().zip(w).map(|(p, w)| p.spot * w).sum();
        if self.surface.gains([ends[0].spot, ends[1].spot, spot])
            || self.crosses(corners[0], at, [a, b, before])
            || self.crosses(corners[1], at, [a, b, after])
        {
            return None;
        }
        let mut source = Source::new();
        for (p, w) in ends.iter().zip(w) {
            for &(i, share) in &p.source {
                match source.iter_mut().find(|held| held.0 == i) {
                    Some(held) => held.1 += share * w,
                    None => source.push((i, share * w)),
                }
            }
        }
        Some(Vertex {
            row: Vec::new(),
            at,
            spot,
            source,
            held: false,
            gone: false,
            fan: Vec::new(),
            stamp: 0,
        })
    }

    fn offer(&self, v: usize) -> Option<Offer> {
        let vertex = &self.verts[v];
        if vertex.gone || vertex.held {
            return None;
        }
        let rim = self.rim(v).ok()?;
        let near = self.neighbours(v).into_iter();
        let merges = near.filter(|&u| self.joins(v, u, rim));
        let merges = merges.filter_map(|u| self.merge(v, None, Target::Old(u), 0.0));
        let merges = merges.filter_map(|merge| self.tried(v, merge));
        let mut merges: Vec<_> = merges.enumerate().collect();
        // The sheet strays most where a vertex goes, as a rule. So the first of
        // these is the best, and the others are soon done with.
        merges.sort_by(|(_, a), (_, b)| (a.own + a.fixed).total_cmp(&(b.own + b.fixed)));
        let mut best: Option<(usize, Offer)> = None;
        let take = |best: &mut Option<(usize, Offer)>, (at, merge): (usize, Merge)| {
            // Of two that cost the same, it is the first around the vertex.
            let most = best.as_ref().map_or(f64::INFINITY, |(held, best)| {
                if at < *held {
                    best.cost.next_up()
                } else {
                    best.cost
                }
            });
            if let Some(cost) = self.cost(&merge, most) {
                let offer = Offer {
                    cost,
                    from: v,
                    with: merge.with,
                    to: merge.to,
                    stamp: vertex.stamp,
                };
                *best = Some((at, offer));
            }
        };
        for merge in merges {
            take(&mut best, merge);
        }
        if let Some([next, _]) = rim
            && let Some(new) = self.outside(v, next)
        {
            let grown = area([vertex.at, new.at, self.verts[next].at]).abs() / self.size;
            let merge = self.merge(v, Some(next), Target::New(Box::new(new)), grown / GROWTH);
            let cheap = |merge: &Merge| {
                best.as_ref()
                    .is_none_or(|(_, best)| merge.fixed < best.cost)
            };
            if let Some(mut merge) = merge.filter(cheap)
                && let Target::New(new) = &mut merge.to
                && let Some(row) = self.surface.carry(new.at, new.spot, &new.source)
            {
                new.row = packed(&row);
                if let Some(merge) = self.tried(v, merge) {
                    take(&mut best, (usize::MAX, merge));
                }
            }
        }
        best.map(|(_, offer)| offer)
    }

    /// Whether nothing that `offer` rests on has changed since.
    fn stands(&self, offer: &Offer) -> bool {
        let (v, there) = (offer.from, |i: usize| !self.verts[i].gone);
        match (&offer.to, offer.with) {
            (Target::Old(u), _) => there(*u) && self.rim(v).is_ok_and(|rim| self.joins(v, *u, rim)),
            (Target::New(new), Some(w)) => {
                let merge =
                    || self.tried(v, self.merge(v, Some(w), Target::New(new.clone()), 0.0)?);
                there(w)
                    && self.shared(v, w) == 1
                    && self.outside(v, w).is_some_and(|now| now.at == new.at)
                    && merge().is_some_and(|merge| self.cost(&merge, f64::INFINITY).is_some())
            }
            _ => false,
        }
    }

    /// Takes an offer and gives the vertices around it.
    fn accept(&mut self, offer: Offer) -> Vec<usize> {
        let Offer { from, with, to, .. } = offer;
        let gone: Vec<usize> = std::iter::once(from).chain(with).collect();
        let mut ring: Vec<usize> = gone.iter().flat_map(|&v| self.neighbours(v)).collect();
        ring.sort_unstable();
        ring.dedup();
        ring.retain(|i| !gone.contains(i));
        let u = match to {
            Target::Old(u) => u,
            Target::New(new) => {
                self.verts.push(*new);
                ring.push(self.verts.len() - 1);
                self.verts.len() - 1
            }
        };
        let (mut loose, mut moved) = (Vec::new(), Vec::new());
        for v in gone {
            for t in std::mem::take(&mut self.verts[v].fan) {
                let Some(old) = self.tris[t] else { continue };
                loose.append(&mut self.probes[t]);
                let new = old.map(|i| if i == v { u } else { i });
                if is_flat(new) {
                    self.tris[t] = None;
                    for i in old {
                        self.verts[i].fan.retain(|&held| held != t);
                    }
                    moved.retain(|&held| held != t);
                    continue;
                }
                self.tris[t] = Some(new);
                self.verts[u].fan.push(t);
                moved.push(t);
            }
            self.verts[v].gone = true;
        }
        let place = |i: usize| &self.verts[i];
        let faces = moved.iter().map(|&t| Face::new(self.corners(t), place));
        let faces: Vec<Face> = faces.collect();
        for probe in loose {
            let near = |f: &Face| least(shares(f.at, f.area, probe.at));
            let nearest =
                (0..faces.len()).max_by(|&a, &b| near(&faces[a]).total_cmp(&near(&faces[b])));
            if let Some(face) = nearest {
                self.probes[moved[face]].push(probe);
            }
        }
        ring
    }
}

/// The face that holds `p`, and the shares of its corners there.
fn holder(faces: &[Face], p: DVec2) -> Option<(usize, [f64; 3])> {
    let mut best: Option<(usize, [f64; 3])> = None;
    for (i, face) in faces.iter().enumerate() {
        let w = shares(face.at, face.area, p);
        if best
            .as_ref()
            .is_none_or(|(_, held)| least(w) > least(*held))
        {
            best = Some((i, w));
        }
        if least(w) >= 0.0 {
            break;
        }
    }
    best.filter(|(_, w)| least(*w) > -1e-3)
}

/// The sheet without every vertex it can spare.
pub fn thinned(sheet: &Sheet, surface: impl Surface) -> Thinned {
    let poses = sheet.weights.len();
    let row = |i: usize| &sheet.moves[i * poses..(i + 1) * poses];
    let verts = (0..sheet.rest.len()).map(|i| Vertex {
        at: sheet.rest[i],
        spot: sheet.spots[i],
        row: packed(row(i)),
        source: vec![(i, 1.0)],
        held: sheet.held[i],
        gone: false,
        fan: Vec::new(),
        stamp: 0,
    });
    let corners = |t: usize| sheet.tris[t].map(|i| sheet.rest[i]);
    let size: f64 = (0..sheet.tris.len()).map(|t| area(corners(t))).sum();
    let turned = size < 0.0;
    let around = |&[a, b, c]: &Triangle| if turned { [a, c, b] } else { [a, b, c] };
    let weights = sheet.weights.chunks(LANES).map(|some| {
        let mut weights = [0.0; LANES];
        for (square, weight) in weights.iter_mut().zip(some) {
            *square = weight * weight;
        }
        weights
    });
    let mut work = Work {
        sheet,
        surface,
        size: size.abs(),
        clock: 0,
        ground: Ground::new(sheet),
        turned,
        verts: verts.collect(),
        tris: sheet.tris.iter().map(around).map(Some).collect(),
        probes: vec![Vec::new(); sheet.tris.len()],
        wanted: Vec::with_capacity(sheet.probes.len()),
        weights: weights.collect(),
        own: vec![None; sheet.rest.len()],
        centred: Vec::new(),
        flipped: vec![0; sheet.tris.len()],
    };
    for (t, tri) in sheet.tris.iter().enumerate() {
        for &v in tri {
            work.verts[v].fan.push(t);
        }
    }
    for (index, &(t, w)) in sheet.probes.iter().enumerate() {
        let [a, b, c] = sheet.tris[t].map(row);
        let at = corners(t).iter().zip(w).map(|(&p, w)| p * w).sum();
        let probe = Probe { at, index };
        for (v, _) in sheet.tris[t].iter().zip(w).filter(|(_, w)| *w == 1.0) {
            work.own[*v] = Some(probe);
        }
        let w = w.map(|w| w as f32);
        let moved = (0..poses).map(|k| a[k] * w[0] + b[k] * w[1] + c[k] * w[2]);
        work.wanted.push(packed(&moved.collect::<Vec<_>>()));
        work.probes[t].push(probe);
    }
    let mut offers: BinaryHeap<_> = (0..work.verts.len())
        .filter_map(|v| work.offer(v))
        .collect();
    while let Some(offer) = offers.pop() {
        let v = offer.from;
        if work.verts[v].gone || work.verts[v].stamp != offer.stamp {
            continue;
        }
        let around = if work.stands(&offer) {
            work.accept(offer)
        } else {
            vec![v]
        };
        work.changed(&around);
        offers.extend(around.iter().filter_map(|&i| work.offer(i)));
    }
    work.tidy();
    work.finish()
}

impl<S> Work<'_, S> {
    /// Marks what was found out about these as stale.
    fn changed(&mut self, verts: &[usize]) {
        self.clock += 1;
        for &v in verts {
            self.verts[v].stamp = self.clock;
        }
    }

    fn finish(mut self) -> Thinned {
        let mut place = vec![0; self.verts.len()];
        let mut sources = Vec::new();
        for (vertex, place) in self.verts.iter_mut().zip(&mut place) {
            if !vertex.fan.is_empty() {
                *place = sources.len();
                sources.push(std::mem::take(&mut vertex.source));
            }
        }
        let mut tris = Vec::new();
        let mut probes = Vec::with_capacity(self.sheet.probes.len());
        for (tri, held) in self.tris.iter().zip(&self.probes) {
            let Some(tri) = *tri else { continue };
            let at = tri.map(|i| self.verts[i].at);
            let [a, b, c] = tri.map(|i| place[i]);
            probes.extend(held.iter().map(|probe| {
                let (t, w) = self.sheet.probes[probe.index];
                Held {
                    now: ([a, b, c], shares(at, area(at), probe.at)),
                    was: (self.sheet.tris[t], w),
                }
            }));
            tris.push(if self.turned { [a, c, b] } else { [a, b, c] });
        }
        Thinned {
            tris,
            sources,
            probes,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use glam::dvec2;

    use super::*;
    use crate::ops::mesh::{Locator, delaunay};

    struct Disc(Option<f64>);

    impl Disc {
        fn cuts(&self, spots: [DVec2; 3]) -> bool {
            let nearest = |a: DVec2, b: DVec2| {
                let along = (-a).dot(b - a) / a.distance_squared(b).max(1e-12);
                a.lerp(b, along.clamp(0.0, 1.0)).length()
            };
            let [a, b, c] = spots;
            let edge = nearest(a, b).min(nearest(b, c)).min(nearest(c, a));
            self.0.is_some_and(|radius| edge < radius)
        }
    }

    impl Surface for Disc {
        fn loses(&self, spots: [DVec2; 3]) -> bool {
            self.cuts(spots)
        }

        fn gains(&self, spots: [DVec2; 3]) -> bool {
            self.cuts(spots)
        }

        fn carry(&self, _: DVec2, _: DVec2, _: &Source) -> Option<Vec<Vec2>> {
            Some(vec![Vec2::ZERO])
        }
    }

    pub(super) fn sheet(rest: Vec<DVec2>, motion: impl Fn(DVec2) -> DVec2, error: f64) -> Sheet {
        let tris = delaunay(&rest);
        Sheet {
            moves: rest.iter().map(|&p| (motion(p) - p).as_vec2()).collect(),
            held: vec![false; rest.len()],
            probes: (0..tris.len())
                .flat_map(|t| {
                    [0, 1, 2].map(|i| (t, [0, 1, 2].map(|j| f64::from(u8::from(i == j)))))
                })
                .collect(),
            spots: rest.clone(),
            weights: vec![1.0],
            rest,
            tris,
            error,
        }
    }

    pub(super) fn square(cells: usize) -> Vec<DVec2> {
        let at = |i: usize| i as f64 / cells as f64 * 100.0;
        let rows = 0..=cells;
        rows.flat_map(|y| (0..=cells).map(move |x| dvec2(at(x), at(y))))
            .collect()
    }

    pub(super) fn places(sheet: &Sheet, thin: &Thinned) -> Vec<DVec2> {
        let mix = |s: &Source| s.iter().map(|&(i, w)| sheet.rest[i] * w).sum();
        thin.sources.iter().map(mix).collect()
    }

    #[test]
    fn a_sheet_that_only_turns_needs_no_more_than_its_corners() {
        let turn = DVec2::from_angle(0.4);
        let sheet = sheet(square(8), |p| turn.rotate(p) * 1.2, 0.1);
        // Any cut at all shows.
        let thin = thinned(&sheet, Disc(Some(1e9)));
        assert_eq!((thin.sources.len(), thin.tris.len()), (4, 2));
    }

    #[test]
    fn a_bent_sheet_strays_no_farther_than_allowed() {
        let bend = |p: DVec2| dvec2(p.x, p.y + 0.004 * p.x * p.x);
        let error = 0.5;
        let sheet = sheet(square(20), bend, error);
        let thin = thinned(&sheet, Disc(Some(1e9)));
        assert!(thin.sources.len() < sheet.rest.len() / 2);
        let places = places(&sheet, &thin);
        let locator = Locator::new(&places, &thin.tris, 1e-6);
        for &p in &sheet.rest {
            let (t, w) = locator.find(p).unwrap();
            let corners = thin.tris[t].iter().zip(w);
            let posed: DVec2 = corners.map(|(&i, w)| bend(places[i]) * w).sum();
            assert!(posed.distance(bend(p)) < error * 1.01);
        }
    }

    #[test]
    fn an_outline_closes_around_its_paint_with_few_corners() {
        let around = |i: usize| DVec2::from_angle(i as f64 / 48.0 * TAU) * 53.0;
        let mut rest: Vec<DVec2> = (0..48).map(around).collect();
        rest.push(DVec2::ZERO);
        let sheet = sheet(rest, |p| p, 0.1);
        let thin = thinned(&sheet, Disc(Some(50.0)));
        assert!(thin.sources.len() < 20, "{}", thin.sources.len());
        let places = places(&sheet, &thin);
        let locator = Locator::new(&places, &thin.tris, 1e-6);
        for i in 0..360 {
            let p = DVec2::from_angle(f64::from(i).to_radians()) * 50.0;
            assert!(locator.find(p).is_some());
        }
    }

    #[test]
    fn a_welded_vertex_stays() {
        let mut sheet = sheet(square(4), |p| p, 0.1);
        sheet.held[12] = true;
        let thin = thinned(&sheet, Disc(None));
        assert!(thin.sources.contains(&vec![(12, 1.0)]));
    }
}
