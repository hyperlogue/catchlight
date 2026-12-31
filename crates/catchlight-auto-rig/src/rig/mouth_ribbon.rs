use std::f64::consts::{PI, TAU};

use glam::{DVec2, dvec2};

use super::expr::{Hole, Lip};
use super::frame::Roll;
use super::layers::Layer;
use super::mouth::RIM_ROOM;
use super::mouth_art::DENSITY;
use super::parts::PartMesh;
use crate::ops::mesh::{KdTree, Triangle};

const TURN: f64 = PI / 512.0;
const FAN: usize = 4;
const LOOP: usize = 48;

// A turn round a mouth's outline starts at its left corner, passes over the
// upper lip to the right corner at half a turn, and comes back under the
// lower lip.
#[must_use]
pub fn turn(u: f64, lip: Lip) -> f64 {
    let over = (1.0 - 2.0 * u).clamp(-1.0, 1.0).acos();
    match lip {
        Lip::Upper => over,
        Lip::Lower => TAU - over,
    }
}

#[must_use]
pub fn lip_at(turn: f64) -> (Lip, f64) {
    let turn = turn.rem_euclid(TAU);
    let (lip, over) = if turn > PI {
        (Lip::Lower, TAU - turn)
    } else {
        (Lip::Upper, turn)
    };
    (lip, 0.5 - 0.5 * over.cos())
}

fn corner(turn: f64) -> bool {
    let past = turn.rem_euclid(PI);
    past.min(PI - past) < 1e-9
}

// Which way is out of the mouth at a point of its outline. Where the outline
// turns a corner, `lean` picks a way between its two sides' own, so that a
// fan of them takes the paint round the corner.
fn outward(before: DVec2, at: DVec2, after: DVec2, lean: f64) -> DVec2 {
    let side = |from: DVec2, to: DVec2| dvec2(to.y - from.y, from.x - to.x).normalize_or_zero();
    let (from, to) = (side(before, at), side(at, after));
    if from == DVec2::ZERO || to == DVec2::ZERO {
        return from + to;
    }
    let bend = from.perp_dot(to).atan2(from.dot(to));
    let bend = (bend + PI / 2.0).rem_euclid(TAU) - PI / 2.0;
    DVec2::from_angle(lean * bend).rotate(from)
}

// The paint along a drawn mouth's outline, meshed as rows that follow it. A
// vertex's place is its turn round the mouth, how far out from the outline it
// is shown, and its lean.
#[derive(Debug, Clone)]
pub struct Ribbon {
    across: usize,
    filled: bool,
    grid: Vec<usize>,
    verts: Vec<DVec2>,
    places: Vec<[f64; 3]>,
}

impl Ribbon {
    // `outline` is where the paint has the mouth's outline, and `out` how far
    // out from it a row is painted and shown at a turn.
    pub fn new(
        turns: &[f64],
        rows: usize,
        outline: impl Fn(f64) -> DVec2,
        out: impl Fn(usize, f64) -> [f64; 2],
    ) -> Self {
        let fan = |&turn: &f64| {
            let leans = if corner(turn) {
                0..=FAN
            } else {
                FAN / 2..=FAN / 2
            };
            leans.map(move |lean| (turn, lean as f64 / FAN as f64))
        };
        let stations: Vec<(f64, f64)> = turns.iter().flat_map(fan).collect();
        let (mut grid, mut verts, mut places) = (Vec::new(), Vec::new(), Vec::new());
        for row in 0..rows {
            for (station, &(turn, lean)) in stations.iter().enumerate() {
                let [painted, shown] = out(row, turn);
                let lean = if painted > 0.0 { lean } else { 0.5 };
                let at = outline(turn);
                let way = outward(outline(turn - TURN), at, outline(turn + TURN), lean);
                let vert = at + painted * way;
                if station == 0 || verts.last() != Some(&vert) {
                    verts.push(vert);
                    places.push([turn, shown, lean]);
                }
                grid.push(verts.len() - 1);
            }
        }
        Self {
            across: stations.len(),
            filled: false,
            grid,
            verts,
            places,
        }
    }

    // A ribbon all the way round the mouth, with its last row's inside
    // meshed too.
    #[must_use]
    pub fn filled(self) -> Self {
        Self {
            filled: true,
            ..self
        }
    }

    #[must_use]
    pub fn mesh(&self, layer: &Layer, roll: &Roll) -> PartMesh {
        let across = self.across;
        let rows = self.grid.len() / across;
        let at = |row: usize, station: usize| self.grid[row * across + station % across];
        let mut tris: Vec<Triangle> = Vec::new();
        for row in 0..rows - 1 {
            for station in 0..across - usize::from(!self.filled) {
                let (a, b) = (at(row, station), at(row, station + 1));
                let (c, d) = (at(row + 1, station + 1), at(row + 1, station));
                tris.extend([[a, b, c], [a, c, d]]);
            }
        }
        if self.filled {
            let upper = |step: usize| at(rows - 1, FAN + step);
            let lower = |step: usize| at(rows - 1, across - step);
            for step in 0..across / 2 - FAN {
                let (a, b) = (upper(step), upper(step + 1));
                let (c, d) = (lower(step + 1), lower(step));
                tris.extend([[a, b, c], [a, c, d]]);
            }
        }
        let flat = |&[a, b, c]: &Triangle| {
            let [a, b, c] = [a, b, c].map(|vert| self.verts[vert]);
            a == b || b == c || a == c
        };
        tris.retain(|tri| !flat(tri));
        let verts: Vec<DVec2> = self.verts.iter().map(|&p| roll.to_canvas(p)).collect();
        PartMesh {
            uvs: verts.iter().map(|&p| layer.uv(p)).collect(),
            verts,
            tris,
        }
    }

    // Where the paint at `points` is shown once `posed_edges` has moved the
    // hole's edges.
    pub fn posed(
        &self,
        points: &[DVec2],
        hole: &Hole,
        posed_edges: impl Fn(&[DVec2]) -> Vec<DVec2>,
    ) -> Vec<DVec2> {
        let edge = |turn: f64| {
            let (lip, u) = lip_at(turn);
            let x = hole.x0 + u * hole.span();
            dvec2(x, hole.edge(x, lip))
        };
        let probe = |&[turn, out, _]: &[f64; 3]| {
            // Paint inside a corner lies beside it, where a round mouth has
            // room for it and a pointed one has not.
            let beside = ((-out).max(0.0) / hole.span()).min(0.5);
            let u = lip_at(turn).1.clamp(beside, 1.0 - beside);
            let [over, under] = [Lip::Upper, Lip::Lower].map(|lip| self::turn(u, lip));
            [turn, turn - TURN, turn + TURN, over, under].map(edge)
        };
        let probes: Vec<[DVec2; 5]> = self.places.iter().map(probe).collect();
        let posed = posed_edges(probes.as_flattened());
        let place = |(&[_, out, lean], posed): (&[f64; 3], &[DVec2; 5])| {
            let [edge, before, after, over, under] = *posed;
            let room = over.distance(under) * RIM_ROOM;
            let inside = room * ((-out).max(0.0) / room.max(1e-9)).tanh();
            let shown = out.max(0.0) - inside + 1.0 / DENSITY;
            edge + shown * outward(before, edge, after, lean)
        };
        let chunks = posed.as_chunks::<5>().0;
        let mut shown: Vec<DVec2> = self.places.iter().zip(chunks).map(place).collect();
        for row in self.grid.chunks(self.across) {
            let mut row = row.to_vec();
            row.dedup();
            unloop(&mut shown, &row);
        }
        let verts = KdTree::new(&self.verts);
        let moved = |p: &DVec2| {
            let vert = verts.nearest(*p).1;
            *p - self.verts[vert] + shown[vert]
        };
        points.iter().map(moved).collect()
    }
}

fn crossing([p, q]: [DVec2; 2], [from, to]: [DVec2; 2]) -> Option<DVec2> {
    let (along, other) = (q - p, to - from);
    let turn = along.perp_dot(other);
    let [t, u] = [other, along].map(|way| (from - p).perp_dot(way) / turn);
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then(|| p + t * along)
}

// Where an outline bends in on itself, a row set out from it crosses itself.
// The vertices of each such loop are gathered where it closes, so that the
// paint from both sides of the bend meets there instead of overlapping.
fn unloop(points: &mut [DVec2], row: &[usize]) {
    let side = |at: usize, points: &[DVec2]| [row[at], row[at + 1]].map(|vert| points[vert]);
    let mut at = 0;
    while at + 3 < row.len() {
        let ahead = (at + 2..(at + LOOP).min(row.len() - 1)).rev();
        let closed = ahead
            .filter_map(|other| Some((other, crossing(side(at, points), side(other, points))?)))
            .next();
        let Some((other, closes)) = closed else {
            at += 1;
            continue;
        };
        for &vert in &row[at + 1..=other] {
            points[vert] = closes;
        }
        at = other;
    }
}

#[cfg(test)]
mod tests {
    use super::super::expression_guides::tests::hole;
    use super::*;
    use crate::grid::Rgba8;

    const ROLL: Roll = Roll {
        angle: 0.0,
        pivot: DVec2::ZERO,
    };

    fn layer() -> Layer {
        let image = Rgba8::new(4, 4, [0; 4]);
        Layer::new("mouth-cavity", [-10.0, 0.0, 60.0, 100.0], image)
    }

    fn ring(hole: &Hole, turns: &[f64], out: [f64; 2]) -> Ribbon {
        let outline = |turn: f64| {
            let (lip, u) = lip_at(turn);
            let x = hole.x0 + u * hole.span();
            dvec2(x, hole.edge(x, lip))
        };
        Ribbon::new(turns, 2, outline, |row, _| [out[row]; 2])
    }

    #[test]
    fn a_turn_names_a_place_on_one_lip() {
        for (u, lip) in [(0.25, Lip::Upper), (0.5, Lip::Lower), (0.9, Lip::Lower)] {
            let (found, along) = lip_at(turn(u, lip));
            assert_eq!(found, lip);
            assert!((along - u).abs() < 1e-12, "{along} {u}");
        }
        assert!(turn(0.5, Lip::Upper) < PI && turn(0.5, Lip::Lower) > PI);
    }

    #[test]
    fn the_paint_keeps_its_distance_from_a_steep_outline() {
        let hole = hole();
        let turns: Vec<f64> = (0..=80).map(|i| f64::from(i) * PI / 80.0).collect();
        let ribbon = ring(&hole, &turns, [3.0, 0.0]);
        let steep = |edges: &[DVec2]| -> Vec<DVec2> {
            let tall = |p: &DVec2| dvec2(p.x, hole.seam_y(p.x) + 6.0 * (p.y - hole.seam_y(p.x)));
            edges.iter().map(tall).collect()
        };
        let moved = ribbon.posed(&ribbon.verts, &hole, steep);
        let (outer, edges) = moved.split_at(ribbon.grid[ribbon.across]);
        for (at, p) in outer.iter().enumerate() {
            let gaps = edges.iter().map(|edge| edge.distance(*p));
            let gap = gaps.fold(f64::INFINITY, f64::min);
            assert!(
                (2.95..3.0 + 1.0 / DENSITY + 0.05).contains(&gap),
                "{at}: {gap}"
            );
        }
    }

    #[test]
    fn the_paint_does_not_fold_where_the_outline_bends_in() {
        let hole = hole();
        let turns: Vec<f64> = (0..=80).map(|i| f64::from(i) * PI / 80.0).collect();
        let ribbon = ring(&hole, &turns, [3.0, 0.0]);
        let curled = |edges: &[DVec2]| -> Vec<DVec2> {
            let up = |p: &DVec2| dvec2(p.x, p.y - 0.5 * (p.x - hole.centre()).powi(2));
            edges.iter().map(up).collect()
        };
        let moved = ribbon.posed(&ribbon.verts, &hole, curled);
        let mesh = ribbon.mesh(&layer(), &ROLL);
        let area = |tri: &Triangle| {
            let [a, b, c] = tri.map(|vert| moved[vert]);
            0.5 * (b - a).perp_dot(c - a)
        };
        let least = mesh.tris.iter().map(area).fold(f64::INFINITY, f64::min);
        assert!(least > -1e-9, "{least}");
    }

    #[test]
    fn a_filled_ribbon_covers_all_that_its_outer_row_goes_round() {
        let hole = hole();
        let us: Vec<f64> = (1..20).map(|i| f64::from(i) / 20.0).collect();
        let upper = us.iter().map(|&u| turn(u, Lip::Upper));
        let lower = us.iter().rev().map(|&u| turn(u, Lip::Lower));
        let mut turns = vec![0.0];
        turns.extend(upper.chain([PI]).chain(lower));
        let ribbon = ring(&hole, &turns, [1.0, 0.0]).filled();
        let mesh = ribbon.mesh(&layer(), &ROLL);
        let area = |tri: &Triangle| {
            let [a, b, c] = tri.map(|vert| mesh.verts[vert]);
            0.5 * (b - a).perp_dot(c - a)
        };
        let areas: Vec<f64> = mesh.tris.iter().map(area).collect();
        assert!(areas.iter().all(|&area| area > 0.0), "{areas:?}");
        let outer: Vec<DVec2> = ribbon.grid[..ribbon.across]
            .iter()
            .map(|&vert| ribbon.verts[vert])
            .collect();
        let round = |at: usize| 0.5 * outer[at].perp_dot(outer[(at + 1) % outer.len()]);
        let within: f64 = (0..outer.len()).map(round).sum();
        let covered: f64 = areas.iter().sum();
        assert!((covered - within).abs() < 1e-9, "{covered} {within}");
    }
}
