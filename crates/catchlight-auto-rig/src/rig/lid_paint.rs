//! The lines of the lids that show once an eye shuts or smiles, drawn clean: the
//! crease of the upper lid, and the edge of the lower one.

use super::expr;
use super::frame::{Anchors, Roll, SIDES};
use super::ink;
use super::lash::{Closure, Smiling};
use super::lash_paint::{SHUT, shutting};
use super::layers::{Layer, Stack};
use crate::ops::math::{Polynomial, median, median_rgb, percentile_f32};

/// The kinds of the pieces.
pub const CREASE: &str = "eyelid-crease-shut";
pub const UNDER: &str = "eyelid-smile";

/// How many times as fine as the drawing they are painted, and at least how many
/// texels go across them.
const FINER: [f64; 2] = [2.0, 6.0];
/// How soft their edges are, in pixels of the drawing.
const SOFT: f64 = 1.5;
/// Between which shares of the lash, from its outer end, a crease shows at least,
/// and over how much of it one is drawn that is more than a scrap.
const SHOWS: [f64; 2] = [0.33, 0.9];
const DRAWN: f64 = 0.15;
/// How thick the edge of the lower lid is and how far it runs on past the eye, in
/// widths of the lash.
const EDGE: [f64; 2] = [0.02, 0.05];
/// Over which share of a line it runs out at each end.
const ENDS: f64 = 0.3;

/// Lays each over the piece that it goes with.
pub fn add(stack: &mut Stack, a: &Anchors) {
    for side in SIDES {
        let Some(eye) = a.eyes.get(side) else {
            continue;
        };
        let (closure, stroke) = shutting(stack, eye, side, &a.roll);
        let place = |kind: &str| stack.position(&format!("{kind}-{side}"));
        let crease = place("eyelid-crease").and_then(|at| {
            let name = format!("{CREASE}-{side}");
            let fold = Fold::of(&stack.layers[at], &closure, &a.roll)?;
            Some((at, fold.painted(&name, &a.roll)?))
        });
        let under = place(SHUT).zip(stroke).and_then(|(at, stroke)| {
            let smiling = Smiling::of(|x| stroke.at(x)[2], &eye.opening);
            let name = format!("{UNDER}-{side}");
            Some((
                at,
                edge(&name, &smiling, &closure, &stack.layers[at], &a.roll)?,
            ))
        });
        let mut lines: Vec<(usize, Layer)> = crease.into_iter().chain(under).collect();
        lines.sort_by_key(|(at, _)| *at);
        for (at, layer) in lines.into_iter().rev() {
            if stack.get(&layer.name).is_none() {
                stack.edit(|layers| layers.insert(at + 1, layer));
            }
        }
    }
}

/// How thick a line is there, as a share of the most.
fn taper(along: f64) -> f64 {
    let end = (along.min(1.0 - along) / ENDS).clamp(0.0, 1.0);
    (end * (2.0 - end)).powf(0.8)
}

/// The edge of the lower lid as it lies in a smile, in the colour of the shut
/// `lash`.
fn edge(
    name: &str,
    smiling: &Smiling,
    closure: &Closure,
    lash: &Layer,
    roll: &Roll,
) -> Option<Layer> {
    let [thick, past] = EDGE.map(|share| share * closure.width());
    let [from, to] = smiling.shown()?;
    let [from, to] = [from - past, to + past];
    let course = |x: f64| {
        let half = 0.5 * thick * taper((x - from) / (to - from));
        [smiling.y(x) + 0.2 * thick, half]
    };
    let solid = lash.image.data().iter().filter(|pixel| pixel[3] > 230);
    let solid: Vec<[f32; 3]> = solid
        .map(|&[r, g, b, _]| [r, g, b].map(|v| f32::from(v) / 255.0))
        .collect();
    if solid.is_empty() {
        return None;
    }
    let [r, g, b] = median_rgb(&solid).map(f64::from);
    let density = (0.5 * FINER[0] * lash.texels_per_unit().max_element()).max(FINER[1] / thick);
    let soft = SOFT / lash.texels_per_unit().max_element();
    let paint = |_| [r, g, b, 1.0];
    ink::line(name, [from, to], course, soft, roll, density, paint)
}

/// The crease that a layer shows, without the scraps beside it.
pub struct Fold {
    line: Polynomial,
    drawn: [f64; 2],
    /// How it bends as a whole, by which it goes on past what is drawn.
    bend: f64,
    /// From where to where it is painted.
    pub ends: [f64; 2],
    thick: f64,
    colour: [f64; 4],
    /// Texels of the drawing for each of its pixels.
    density: f64,
}

impl Fold {
    pub fn of(layer: &Layer, closure: &Closure, roll: &Roll) -> Option<Self> {
        let density = layer.texels_per_unit().max_element();
        let bounds = roll.box_to_aligned(&layer.bbox(0.05)?);
        let step = 0.5 / density;
        let (xs, ys, alpha) = expr::grid(layer, roll, &bounds, step);
        // What is within `reach` of a line in each column: the middle of its paint,
        // how much there is of it and how solid it is.
        let near = |line: Option<&Polynomial>, reach: f64| {
            let column = |(i, &x): (usize, &f64)| {
                let (mut weight, mut middle, mut paint, mut most) = (0.0, 0.0, 0.0, 0.0);
                for (j, &y) in ys.iter().enumerate() {
                    if line.is_none_or(|line| (y - line.at(x)).abs() <= reach) {
                        let a = alpha[(j, i)];
                        weight += a * a;
                        middle += a * a * y;
                        paint += a * a * step;
                        most = f64::max(most, a);
                    }
                }
                (weight > 0.0).then(|| (x, middle / weight, paint, most))
            };
            let columns = xs.iter().enumerate().filter_map(column);
            columns.collect::<Vec<_>>()
        };
        let solid = |columns: &[(f64, f64, f64, f64)]| {
            let most: Vec<f32> = columns.iter().map(|column| column.3 as f32).collect();
            f64::from(percentile_f32(&most, 75.0))
        };
        let mut line = None;
        let mut reach = f64::INFINITY;
        for (round, degree) in [2, 2, 2, 3, 3].into_iter().enumerate() {
            let columns = near(line.as_ref(), reach);
            let least = 0.4 * solid(&columns);
            let columns: Vec<_> = columns.into_iter().filter(|c| c.3 >= least).collect();
            if columns.len() < 8 {
                return None;
            }
            let [at, middle] = [0, 1].map(|i| {
                let place = |c: &(f64, f64, f64, f64)| [c.0, c.1][i];
                columns.iter().map(place).collect::<Vec<_>>()
            });
            line = Some(Polynomial::fit(&at, &middle, degree));
            reach = closure.width() * [0.12, 0.07, 0.05, 0.04, 0.03][round];
        }
        let line = line?;
        let columns = near(Some(&line), reach);
        let most = solid(&columns);
        let columns: Vec<_> = columns.into_iter().filter(|c| c.3 >= 0.4 * most).collect();
        let drawn = [columns.first()?.0, columns.last()?.0];
        if drawn[1] - drawn[0] < DRAWN * closure.width() {
            return None;
        }
        let paint: Vec<f64> = columns.iter().map(|column| column.2).collect();
        let at: Vec<f64> = columns.iter().map(|column| column.0).collect();
        let on: Vec<f64> = at.iter().map(|&x| line.at(x)).collect();
        let whole = Polynomial::fit(&at, &on, 2);
        let [a, b, c] = [0.0, 0.5, 1.0].map(|share| drawn[0] + share * (drawn[1] - drawn[0]));
        let bend = (whole.at(a) + whole.at(c) - 2.0 * whole.at(b)) / (b - a).powi(2);

        let inked = layer.image.cells().filter_map(|(y, x, &[r, g, b, a])| {
            let p = roll.to_aligned(layer.centre(y, x));
            let own = f64::from(a) >= 0.85 * 255.0 * most && (p.y - line.at(p.x)).abs() <= reach;
            own.then(|| [r, g, b].map(|v| f32::from(v) / 255.0))
        });
        let inked: Vec<[f32; 3]> = inked.collect();
        if inked.is_empty() {
            return None;
        }
        let [r, g, b] = median_rgb(&inked).map(f64::from);
        let shows = SHOWS.map(|inward| closure.line(false).at(inward));
        Some(Self {
            line,
            drawn,
            bend,
            ends: [
                drawn[0].min(shows[0].min(shows[1])),
                drawn[1].max(shows[0].max(shows[1])),
            ],
            thick: median(&paint) / (most * most).max(1e-6),
            colour: [r, g, b, most],
            density,
        })
    }

    /// How low it lies at `x`.
    pub fn y(&self, x: f64) -> f64 {
        let [from, to] = self.drawn;
        let on = x.clamp(from, to);
        let (past, step) = (x - on, 0.02 * (to - from));
        let slope = (self.line.at(on + step) - self.line.at(on - step)) / (2.0 * step);
        self.line.at(on) + slope * past + 0.5 * self.bend * past * past
    }

    fn painted(&self, name: &str, roll: &Roll) -> Option<Layer> {
        let [from, to] = self.ends;
        let along = |x: f64| (x - from) / (to - from);
        // As much paint as before, with less of it at the ends.
        let course = |x: f64| [self.y(x), 0.55 * self.thick * taper(along(x))];
        let density = (FINER[0] * self.density).max(FINER[1] / self.thick.max(1e-6));
        let soft = SOFT / self.density;
        let [r, g, b, a] = self.colour;
        let paint = |x: f64| [r, g, b, a * (0.5 + 0.5 * taper(along(x)))];
        ink::line(name, self.ends, course, soft, roll, density, paint)
    }
}

#[cfg(test)]
mod tests {
    use glam::{DVec2, dvec2};

    use super::*;
    use crate::grid::Rgba8;
    use crate::rig::lash::Stroke;
    use crate::rig::lash::tests::{LEVEL, eye};

    fn closure() -> (Closure, Smiling) {
        let ([lash, opening], eye) = eye();
        let stroke = Stroke::of(&lash, &opening, &LEVEL).unwrap();
        let smiling = Smiling::of(|x| stroke.at(x)[2], &eye.opening);
        (Closure::of(&eye, Some(&stroke), true), smiling)
    }

    fn crease(x: f64) -> f64 {
        80.0 + 5.0 * ((x - 124.0) / 18.0).powi(2)
    }

    fn drawn(ink: impl Fn(DVec2) -> Option<[u8; 4]>) -> Layer {
        let image = Rgba8::from_fn(100, 280, |y, x| {
            let p = dvec2(95.0 + (x as f64 + 0.5) / 4.0, 75.0 + (y as f64 + 0.5) / 4.0);
            ink(p).unwrap_or([0; 4])
        });
        Layer::new("eyelid-crease-r", [95.0, 75.0, 70.0, 25.0], image)
    }

    /// The rows in which a column of `layer` is inked, as runs.
    fn runs(layer: &Layer, x: f64) -> Vec<[f64; 2]> {
        let mut runs: Vec<[f64; 2]> = Vec::new();
        for i in 0..500 {
            let y = 75.0 + 0.05 * f64::from(i);
            if layer.sample(dvec2(x, y)) > 0.3 {
                match runs.last_mut() {
                    Some(run) if y - run[1] < 0.06 => run[1] = y,
                    _ => runs.push([y, y]),
                }
            }
        }
        runs
    }

    #[test]
    fn a_crease_with_breaks_and_scraps_becomes_one_clean_line() {
        const INK: [u8; 4] = [120, 70, 60, 255];
        let layer = drawn(|p| {
            let on = (108.0..140.0).contains(&p.x) && (p.y - crease(p.x)).abs() < 0.6;
            let gap = (128.0..131.0).contains(&p.x);
            let speck = p.distance(dvec2(118.0, crease(118.0))) < 0.4;
            let scrap = p.distance(dvec2(112.0, 90.0)) < 1.2;
            let echo = (112.0..130.0).contains(&p.x) && (p.y - crease(p.x) - 3.0).abs() < 0.4;
            match () {
                () if speck => Some([240, 235, 230, 255]),
                () if on && !gap || scrap => Some(INK),
                () if echo => Some([200, 150, 140, 60]),
                () => None,
            }
        });
        let fold = Fold::of(&layer, &closure().0, &LEVEL).unwrap();
        let clean = fold.painted("clean", &LEVEL).unwrap();
        for x in (112..=136).map(f64::from) {
            let runs = runs(&clean, x);
            let [[top, bottom]] = runs[..] else {
                panic!("{x}: {runs:?}");
            };
            assert!((f64::midpoint(top, bottom) - crease(x)).abs() < 0.25, "{x}");
            assert!(
                (0.6..1.7).contains(&(bottom - top)),
                "{x}: {}",
                bottom - top
            );
        }
        // It runs out to both ends of what is drawn.
        assert!(runs(&clean, 107.0).is_empty() && runs(&clean, 143.5).is_empty());
        let inked = clean.image.data().iter().filter(|pixel| pixel[3] > 0);
        assert!(inked.clone().count() > 500);
        inked.for_each(|pixel| assert_eq!(pixel[..3], INK[..3]));
    }

    #[test]
    fn a_line_has_soft_edges_and_no_corner_from_end_to_end() {
        // It lies aslant, and only its middle is drawn.
        let slants = |x: f64| crease(x) + 0.2 * (x - 124.0);
        let layer = drawn(|p| {
            let on = (118.0..130.0).contains(&p.x) && (p.y - slants(p.x)).abs() < 0.6;
            on.then_some([120, 70, 60, 255])
        });
        let fold = Fold::of(&layer, &closure().0, &LEVEL).unwrap();
        let clean = fold.painted("clean", &LEVEL).unwrap();
        let most = clean.alpha.data().iter().copied().fold(0.0, f32::max);
        for x in 0..clean.alpha.w() {
            let column = (1..clean.alpha.h()).map(|y| [y - 1, y].map(|y| clean.alpha[(y, x)]));
            let sharpest = column.map(|[a, b]| (a - b).abs()).fold(0.0, f32::max);
            assert!(sharpest < 0.45 * most, "{x}: {sharpest} of {most}");
        }
        let [from, to] = fold.ends;
        let slope = |x: f64| (fold.y(x + 0.05) - fold.y(x - 0.05)) / 0.1;
        for share in 0..100 {
            let x = from + (to - from) * f64::from(share) / 100.0;
            let turns = slope(x + 0.01 * (to - from)) - slope(x);
            assert!((0.0..0.04).contains(&turns), "{x}: {turns}");
        }
    }

    #[test]
    fn a_crease_that_is_hidden_in_part_goes_on_as_it_bends() {
        let layer = drawn(|p| {
            let on = (124.0..138.0).contains(&p.x) && (p.y - crease(p.x)).abs() < 0.6;
            on.then_some([120, 70, 60, 255])
        });
        let (closure, _) = closure();
        let fold = Fold::of(&layer, &closure, &LEVEL).unwrap();
        let [from, to] = SHOWS.map(|inward| closure.line(false).at(inward));
        assert!((fold.ends[0] - from).abs() < 1e-9 && fold.ends[1] >= to.min(137.5));
        for x in [118.0, 121.0, 130.0, 141.0] {
            assert!((fold.y(x) - crease(x)).abs() < 0.4, "{x}: {}", fold.y(x));
        }
        let speck = drawn(|p| (p.distance(dvec2(124.0, 80.0)) < 0.5).then_some([9, 9, 9, 255]));
        assert!(Fold::of(&speck, &closure, &LEVEL).is_none());
    }

    #[test]
    fn the_edge_of_a_smiling_lid_is_a_line_that_runs_out_past_the_eye() {
        let (closure, smiling) = closure();
        let ([lash, _], _) = eye();
        let line = edge("eyelid-smile-r", &smiling, &closure, &lash, &LEVEL).unwrap();
        assert_eq!(line.tag, "eyelid-smile-r");
        let thick = EDGE[0] * closure.width();
        for x in [120.0, 125.0, 130.0] {
            let runs = runs_below(&line, x);
            let [[top, bottom]] = runs[..] else {
                panic!("{x}: {runs:?}");
            };
            assert!(top < smiling.y(x) && bottom > smiling.y(x), "{x}");
            assert!((bottom - top - thick).abs() < 0.3, "{x}: {}", bottom - top);
        }
        let [from, to] = smiling.shown().unwrap();
        let bounds = line.bbox(0.3).unwrap();
        assert!(bounds.x0 < from && bounds.x1 > to);
    }

    fn runs_below(layer: &Layer, x: f64) -> Vec<[f64; 2]> {
        let lowered = Layer {
            place: [
                layer.place[0],
                layer.place[1] - 20.0,
                layer.place[2],
                layer.place[3],
            ],
            ..layer.clone()
        };
        let runs = runs(&lowered, x).into_iter();
        runs.map(|run| run.map(|y| y + 20.0)).collect()
    }
}
