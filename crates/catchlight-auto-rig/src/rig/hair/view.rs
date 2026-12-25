//! What shows of the hair, on a coarse grid over all of it.

use glam::{DVec2, dvec2};

use super::Strand;
use super::draft::Draft;
use super::sheet::opacity;
use crate::grid::{Gray, Grid, Mask};
use crate::layers::Blend;
use crate::ops::cv::{self, Border};
use crate::ops::math::smoothstep;
use crate::ops::{par, sample};
use crate::rig::layers::{HairPiece, Layer, Rect, Stack};

/// Cells across a face.
pub const CELLS: f64 = 100.0;
/// The width over which the motion of one strand gives way to the next.
pub const BLEND: f64 = 0.06;
/// How far inside the figure's outline the sheet behind the strands stays.
pub const MARGIN: f64 = 0.08;
/// How much of the way a drawn line parts two strands.
pub const LINED: f64 = 0.5;
/// How far from a border its line may run, and how strong a line parts hair.
const REACH: f64 = 0.012;
const LINE: [f64; 2] = [0.1, 0.4];
/// The cells around a place that tell which way a border runs.
const SQUARE: usize = 3;

/// The layer, the strand and the colour that show at a place.
type Found = Option<(usize, Option<usize>, [f32; 3])>;

pub struct View {
    pub origin: DVec2,
    /// The side of a cell in pixels of the canvas.
    pub step: f64,
    pub found: Grid<Found>,
    /// The nearest cell that shows hair.
    pub nearest: Grid<(usize, usize)>,
    /// The strand, also of the nearest hair beside it.
    pub owner: Grid<Option<usize>>,
    /// How much the hair hides of what lies there, and how much all else does.
    pub own: Gray,
    pub other: Gray,
    /// How many cells inside the figure's outline it is.
    pub inside: Grid<f64>,
    /// How far it turns with the hair behind the head.
    pub rear: Gray,
    /// Whether only the background lies behind the hair there.
    pub bare: Mask,
    /// How far the strands around it part. A gap parts them, a drawn line does
    /// so in part, and with neither between them they move as one.
    pub parted: Gray,
}

impl View {
    /// `hair` are its layers from back to front. `shows` tells the strand and
    /// the colour of the hair that one of them has at a place, and `parts` how
    /// far a border there parts it from what lies that way.
    pub fn of(
        stack: &Stack,
        hair: &[&Layer],
        strands: &[Strand],
        face: f64,
        shows: impl Fn(usize, DVec2) -> Option<(Option<usize>, [f32; 3])> + Sync,
        parts: impl Fn(usize, DVec2, DVec2) -> f64 + Sync,
    ) -> Option<Self> {
        let bounds = hair.iter().map(|layer| {
            let [x, y, w, h] = layer.place;
            Rect::new(x, y, x + w, y + h)
        });
        let bounds = bounds.reduce(|a, b| {
            Rect::new(
                a.x0.min(b.x0),
                a.y0.min(b.y0),
                a.x1.max(b.x1),
                a.y1.max(b.y1),
            )
        })?;
        let step = face / CELLS;
        let origin = dvec2(bounds.x0, bounds.y0);
        let shape = (
            (bounds.h() / step).ceil() as usize,
            (bounds.w() / step).ceil() as usize,
        );
        let place = |y: usize, x: usize| origin + dvec2(x as f64 + 0.5, y as f64 + 0.5) * step;

        let plain = |l: &&Layer| l.opacity >= 1.0 && l.blend == Blend::Normal && l.masks.is_empty();
        let on = |layers: Vec<&Layer>| opacity(layers, origin, DVec2::splat(step), shape);
        let (own, other) = par::join(
            || on(hair.to_vec()),
            || {
                let layers = stack.layers.iter().filter(plain);
                on(layers.filter(|l| HairPiece::of(l).is_none()).collect())
            },
        );
        let inside = sample::inset(&own.zip(&other, |&own, &other| own.max(other) > 0.95));

        let found: Grid<Found> = Grid::par_from_fn(shape.0, shape.1, |y, x| {
            (0..hair.len()).rev().find_map(|at| {
                let (strand, rgb) = shows(at, place(y, x))?;
                Some((at, strand, rgb))
            })
        });
        let (_, nearest) = sample::nearest(&found.map(Option::is_none));
        let owner = nearest.map(|&at| found[at]?.1);
        let rear = Grid::par_from_fn(shape.0, shape.1, |y, x| {
            let Some((at, ..)) = found[nearest[(y, x)]] else {
                return 0.0;
            };
            let front = HairPiece::of(hair[at]).is_some_and(HairPiece::front);
            let rests = f64::from(u8::from(!front));
            owner[(y, x)].map_or(rests, |i| strands[i].rear(place(y, x))) as f32
        });
        let bare = Mask::par_from_fn(shape.0, shape.1, |y, x| {
            let at = (y, x);
            let mut lower = 0..found[at].map_or(0, |(layer, ..)| layer);
            let under = |at| shows(at, place(y, x)).is_some();
            other[at] < 0.5 && inside[at] < MARGIN * CELLS && !lower.any(under)
        });
        let parts = |edge: &Edge| {
            let (y, x) = edge.at;
            let Some((layer, ..)) = found[edge.at] else {
                return 1.0;
            };
            // What would lay the background open stays closed.
            if bare[edge.at] {
                return 0.0;
            }
            let p = origin + dvec2(x as f64 + 1.0, y as f64 + 1.0) * step;
            parts(layer, p, edge.out)
        };
        let parted = parting(&owner, parts);
        Some(Self {
            origin,
            step,
            found,
            nearest,
            owner,
            own,
            other,
            inside,
            rear: cv::gaussian_blur(&rear, BLEND * CELLS, Border::Reflect101),
            bare,
            parted,
        })
    }
}

/// How far a line drawn at `p` parts the hair there from what lies `out` from
/// it.
pub fn lined(draft: &Draft, p: DVec2, out: DVec2) -> f64 {
    let line = f64::from(draft.line_near(p, REACH));
    // Hair that runs right through a border was cut off there.
    let through = out.dot(draft.flow_at(p)).abs();
    let whole = smoothstep((through - 0.35) / 0.4);
    LINED * smoothstep((line - LINE[0]) / (LINE[1] - LINE[0])) * (1.0 - whole)
}

/// Where a place on the canvas lies on the grid.
pub fn cell(p: DVec2, origin: DVec2, step: f64) -> DVec2 {
    (p - origin) / step - 0.5
}

/// A place where a strand borders on another, and the way out over there.
struct Edge {
    at: (usize, usize),
    out: DVec2,
}

/// How far the strands around each place part, from how far they do so at each
/// place along their borders.
fn parting(owner: &Grid<Option<usize>>, parts: impl Fn(&Edge) -> f64 + Sync) -> Gray {
    let (h, w) = owner.shape();
    let edge = |y: usize, x: usize| {
        let own = owner[(y, x)]?;
        let beside = [(y, (x + 1).min(w - 1)), ((y + 1).min(h - 1), x)];
        let mut next = beside.into_iter().filter_map(|at| owner[at]);
        next.find(|&next| next != own)?;
        let mut out = DVec2::ZERO;
        for row in y.saturating_sub(SQUARE)..(y + SQUARE + 1).min(h) {
            for column in x.saturating_sub(SQUARE)..(x + SQUARE + 1).min(w) {
                if owner[(row, column)] != Some(own) {
                    out += dvec2(column as f64 - x as f64, row as f64 - y as f64);
                }
            }
        }
        Some(Edge {
            at: (y, x),
            out: out.normalize_or_zero(),
        })
    };
    let edges = Grid::par_from_fn(h, w, |y, x| edge(y, x).map(|edge| parts(&edge) as f32));
    let blur = |of: &Gray| cv::gaussian_blur(of, 0.5 * BLEND * CELLS, Border::Reflect101);
    let (parts, near) = par::join(
        || blur(&edges.map(|part| part.unwrap_or(0.0))),
        || blur(&edges.map(|part| f32::from(u8::from(part.is_some())))),
    );
    parts.zip(&near, |&parts, &near| parts / near.max(1e-3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_border_parts_by_the_way_the_hair_runs_over_it() {
        // One border runs down the grid, one across it from there on.
        let owner = Grid::from_fn(120, 120, |y, x| match (y < 60, x < 60) {
            (_, true) => Some(0),
            (upper, _) => Some(if upper { 1 } else { 2 }),
        });
        let parted = parting(&owner, |edge| edge.out.x.abs());
        assert!(parted[(20, 60)] > 0.95 && parted[(100, 58)] > 0.95);
        assert!(parted[(60, 100)] < 0.05);
    }
}
