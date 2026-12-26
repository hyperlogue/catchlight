//! How a sheet goes with the hair beside it: the shade that a lock casts moves
//! as that lock does, and so does the gloss on it. Lengths are in face widths.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DVec2, dvec2};

use super::layers::{Layer, Rect, opacity, span};
use super::parts::{PartMesh, draped, lattice};
use super::tree::{Axis, Deform};
use crate::grid::Grid;
use crate::ops::{par, sample};

/// Cells of the map of the hair along a face width.
const CELLS: f64 = 100.0;
/// How far around the sheet the map reaches. Hair that casts a shade lies
/// closer to it.
const AROUND: f64 = 0.4;
/// How much farther off than the nearest hair other hair still counts, so that
/// places side by side do not go with different locks at once. In cells.
const BLEND: f64 = 2.5;
/// The least share of a lock that counts, of the greatest at a place.
const LEAST: f64 = 0.03;
/// The sides of the triangles of a sheet.
const SIDE: f64 = 0.12;

/// How far a sheet slides over the hair that carries it, by the axes and the
/// values of a pose, at a place.
pub type Slide<'a> = Arc<dyn Fn(&[Axis], &[f64], DVec2) -> DVec2 + Send + Sync + 'a>;

/// The place on a lock that a point of a sheet goes with, and how far.
struct Hold {
    point: usize,
    lock: usize,
    at: DVec2,
    share: f64,
}

/// The hair that takes a sheet along.
pub struct Ride<'a> {
    origin: DVec2,
    cell: f64,
    /// The pieces and, for each cell of the map, the nearest where one shows.
    locks: Vec<(&'a Layer, Grid<(usize, usize)>)>,
}

impl<'a> Ride<'a> {
    /// `hair` runs from back to front. Only what shows of it counts.
    pub fn of(hair: &[&'a Layer], sheet: &Layer, face: f64) -> Self {
        let cell = face / CELLS;
        let [x, y, w, h] = sheet.place;
        let origin = dvec2(x, y) - AROUND * face;
        let [w, h] = [w, h].map(|side| ((side / face + 2.0 * AROUND) * CELLS).ceil() as usize);
        let place = span(origin, DVec2::splat(cell), (h, w));
        let paint = par::map(hair, |layer| opacity([*layer], place, (h, w)));
        let mut top = Grid::new(h, w, hair.len());
        for (at, paint) in paint.iter().enumerate() {
            top.fill_where(&paint.map(|&alpha| alpha > 0.5), at);
        }
        let hair: Vec<_> = hair.iter().copied().enumerate().collect();
        let locks = par::map(&hair, |&(at, layer)| {
            let hidden = top.map(|&top| top != at);
            let shows = hidden.not().any();
            shows.then(|| (layer, sample::nearest_cell(&hidden)))
        });
        let locks = locks.into_iter().flatten().collect();
        Self {
            origin,
            cell,
            locks,
        }
    }

    /// The place nearest to `p` where a lock shows.
    fn nearest(&self, shows: &Grid<(usize, usize)>, p: DVec2) -> DVec2 {
        let last = dvec2(shows.w() as f64, shows.h() as f64) - 1.0;
        let cell = (p - self.origin) / self.cell;
        let cell = cell.floor().clamp(DVec2::ZERO, last);
        let cell = (cell.y as usize, cell.x as usize);
        let (y, x) = shows[cell];
        if (y, x) == cell {
            return p;
        }
        self.origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) * self.cell
    }

    /// What each of `points` goes with.
    fn holds(&self, points: &[DVec2]) -> Vec<Hold> {
        let mut holds = Vec::new();
        for (point, &p) in points.iter().enumerate() {
            let hold = |(lock, (_, shows)): (usize, &(_, _))| {
                let at = self.nearest(shows, p);
                let share = (-p.distance(at) / (BLEND * self.cell)).exp();
                Hold {
                    point,
                    lock,
                    at,
                    share,
                }
            };
            let mut near: Vec<_> = self.locks.iter().enumerate().map(hold).collect();
            let most = near.iter().map(|hold| hold.share).fold(0.0, f64::max);
            near.retain(|hold| hold.share >= LEAST * most);
            let all: f64 = near.iter().map(|hold| hold.share).sum();
            near.iter_mut().for_each(|hold| hold.share /= all);
            holds.extend(near);
        }
        holds
    }

    /// How much of `points` each piece of hair carries.
    pub fn shares(&self, points: &[DVec2]) -> Vec<(&'a Layer, f64)> {
        let mut shares: Vec<_> = self.locks.iter().map(|lock| (lock.0, 0.0)).collect();
        for hold in self.holds(points) {
            shares[hold.lock].1 += hold.share / points.len() as f64;
        }
        shares
    }

    /// The deforms of a sheet with its vertices at `points`. `turn` gives how a
    /// piece of hair turns, with a name that it shares with all that turn alike,
    /// and `swings` what else moves places on it.
    pub fn deforms(
        self: &Arc<Self>,
        points: &[DVec2],
        turn: impl Fn(&'a Layer) -> (&'a str, Deform<'a>),
        swings: impl Fn(&'a Layer, &[DVec2]) -> Vec<Deform<'a>>,
        slide: &Slide<'a>,
    ) -> Vec<Deform<'a>> {
        let mut on = vec![Vec::new(); self.locks.len()];
        for hold in self.holds(points) {
            on[hold.lock].push(hold.at);
        }
        let mut turns = BTreeMap::<&str, (Vec<usize>, Deform<'a>)>::new();
        // A node takes one deform for each param.
        let mut found = BTreeMap::<String, Vec<_>>::new();
        for (lock, on) in on.iter().enumerate().filter(|(_, on)| !on.is_empty()) {
            let layer = self.locks[lock].0;
            let (alike, turn) = turn(layer);
            let (locks, _) = turns.entry(alike).or_insert((Vec::new(), turn));
            locks.push(lock);
            for swing in swings(layer, on) {
                let id = swing.axes[0].param.id.to_string();
                found.entry(id).or_default().push((vec![lock], swing));
            }
        }
        if !turns.is_empty() {
            found.insert(String::new(), turns.into_values().collect());
        }
        let found = found.into_values();
        let one = |moves| Arc::clone(self).together(moves, Arc::clone(slide));
        found.map(one).collect()
    }

    /// One deform that takes each place as far as those of the locks it goes
    /// with take them.
    fn together(
        self: Arc<Self>,
        moves: Vec<(Vec<usize>, Deform<'a>)>,
        slide: Slide<'a>,
    ) -> Deform<'a> {
        let axes = moves[0].1.axes.clone();
        Deform::new(axes.clone(), move |points, v| {
            let holds = self.holds(points);
            let mut out = points.to_vec();
            for (locks, deform) in &moves {
                let own = holds.iter().filter(|hold| locks.contains(&hold.lock));
                let at: Vec<_> = own.clone().map(|hold| hold.at).collect();
                for (hold, to) in own.zip((deform.field)(&at, v)) {
                    let slid = slide(&axes, v, points[hold.point]);
                    out[hold.point] += hold.share * (to - hold.at + slid);
                }
            }
            out
        })
    }
}

/// Even triangles over what `sheet` paints.
pub fn mesh(sheet: &Layer, face: f64) -> PartMesh {
    let [x, y, w, h] = sheet.place;
    let (side, height) = (SIDE * face, 0.75_f64.sqrt());
    let rows = (h / (side * height)).ceil();
    // Each row lies half a side behind the one above it.
    let columns = (w / side + 0.5 * rows).ceil();
    let bounds = Rect::new(0.0, 0.0, columns, rows);
    let (verts, _, tris) = lattice(&bounds, columns as usize, rows as usize, &[]);
    let verts = verts
        .iter()
        .map(|v| dvec2(x, y) + dvec2(v.x - 0.5 * v.y, height * v.y) * side);
    draped(sheet, &verts.collect::<Vec<_>>(), &tris)
}
