//! The cloth of a sleeve as its arm swings.
//!
//! The seam keeps its place on the body and the arm turns as one piece. The
//! cloth between them keeps its shape as well as it can: every bit of it may
//! shift and turn but resists being stretched, so the bend spreads over the
//! upper arm instead of folding in one place.

use glam::{DVec2, dvec2};

use crate::grid::{Grid, Mask};
use crate::ops::math::smoothstep;

/// Where the arm turns, on the way from the shoulder to the elbow. The seam
/// holds the cloth down to the armpit. An arm that turned about the shoulder
/// would have to step aside before it could leave there, and the sleeve would
/// bend out and back in again.
const HINGE: f64 = 0.35;
/// From where on the sleeve turns with the arm, on the same way.
const ARM: f64 = 0.7;
/// The distance between two knots of the cloth, in upper-arm lengths.
const STEP: f64 = 0.06;
/// How firmly knots hold together where nothing is painted, next to 1 on
/// paint. Without it a knot beside the paint would hang from nothing.
const GAP: f64 = 0.01;
/// How often the cloth settles, and the passes over its knots each time.
const ROUNDS: usize = 20;
const PASSES: usize = 8;
/// How far a pass moves a knot, next to 1 for all the way to its balance.
/// Going past it settles the cloth sooner.
const PUSH: f64 = 1.5;

/// A net of knots over a sleeve.
#[derive(Debug, Clone, PartialEq)]
pub struct Sleeve {
    shoulder: DVec2,
    /// From the shoulder to the elbow.
    bone: DVec2,
    corner: DVec2,
    step: f64,
    /// How much of the surroundings of each knot is painted.
    paint: Grid<f64>,
    /// The knots around the seam.
    sewn: Mask,
}

impl Sleeve {
    /// The sleeve painted at `paint` and sewn to the body at `sewn`. Both have
    /// a cell per canvas unit from `corner` on.
    pub fn new(shoulder: DVec2, bone: DVec2, corner: DVec2, paint: &Mask, sewn: &Mask) -> Self {
        let step = STEP * bone.length();
        let (h, w) = paint.shape();
        let near = |knot: usize, most: usize| {
            let [low, high] = [-1.0, 1.0].map(|by| ((knot as f64 + by) * step).max(0.0) as usize);
            low.min(most)..high.min(most)
        };
        let share = |mask: &Mask, y: usize, x: usize| {
            let cells = near(y, h).flat_map(|y| near(x, w).map(move |x| (y, x)));
            cells.filter(|&cell| mask[cell]).count() as f64 / (2.0 * step).powi(2)
        };
        let [rows, columns] = [h, w].map(|size| (size as f64 / step).ceil() as usize + 1);
        let knots = |mask| Grid::from_fn(rows, columns, |y, x| share(mask, y, x));
        Self {
            shoulder,
            bone,
            corner,
            step,
            paint: knots(paint),
            sewn: knots(sewn).map(|&share| share > 0.0),
        }
    }

    /// The point the arm turns about.
    pub fn hinge(&self) -> DVec2 {
        self.shoulder + HINGE * self.bone
    }

    fn along(&self, p: DVec2) -> f64 {
        (p - self.shoulder).dot(self.bone) / self.bone.length_squared()
    }

    fn knot(&self, (y, x): (usize, usize)) -> DVec2 {
        self.corner + self.step * dvec2(x as f64, y as f64)
    }

    /// Where `points` of the sleeve go as the arm turns by `angle` radians.
    pub fn swung(&self, points: &[DVec2], angle: f64) -> Vec<DVec2> {
        let knots = self.settled(angle);
        let (h, w) = knots.shape();
        let most = dvec2(w as f64 - 1.0, h as f64 - 1.0);
        let on_cloth = |p: DVec2| {
            let cell = (p - self.corner) / self.step;
            let held = cell.clamp(DVec2::ZERO, most);
            let (x, y) = ((held.x as usize).min(w - 2), (held.y as usize).min(h - 2));
            let f = held - dvec2(x as f64, y as f64);
            let row = |y: usize| knots[(y, x)].lerp(knots[(y, x + 1)], f.x);
            row(y).lerp(row(y + 1), f.y) + self.step * (cell - held)
        };
        let place = |&p: &DVec2| {
            if self.along(p) < ARM {
                on_cloth(p)
            } else {
                turn(p, self.hinge(), angle)
            }
        };
        points.iter().map(place).collect()
    }

    /// The knots once the cloth has come to rest. Each round first reads how
    /// far the cloth has turned around every knot, then moves the loose ones
    /// to where their neighbours, turned that far, would have them.
    fn settled(&self, angle: f64) -> Grid<DVec2> {
        let mut knots = self.paint.like(|at| {
            let p = self.knot(at);
            let share = smoothstep(self.along(p) / ARM);
            let turned = if self.sewn[at] { 0.0 } else { angle * share };
            turn(p, self.hinge(), turned)
        });
        if angle == 0.0 {
            return knots;
        }
        let ties = self.ties();
        let loose = |at: (usize, usize)| !self.sewn[at] && self.along(self.knot(at)) < ARM;
        for _ in 0..ROUNDS {
            let spins = ties.like(|at| {
                let pull = |tie: &Tie| {
                    let now = knots[tie.to] - knots[at];
                    tie.firm * dvec2(tie.rest.dot(now), tie.rest.perp_dot(now))
                };
                ties[at]
                    .iter()
                    .map(pull)
                    .sum::<DVec2>()
                    .normalize_or(DVec2::X)
            });
            for _ in 0..PASSES {
                for (y, x, ties) in ties.cells().filter(|&(y, x, _)| loose((y, x))) {
                    let spin = spins[(y, x)];
                    let wanted = |tie: &Tie| {
                        let turned = (0.5 * (spin + spins[tie.to])).rotate(tie.rest);
                        tie.firm * (knots[tie.to] - turned)
                    };
                    let firm: f64 = ties.iter().map(|tie| tie.firm).sum();
                    let balance = ties.iter().map(wanted).sum::<DVec2>() / firm;
                    knots[(y, x)] = knots[(y, x)].lerp(balance, PUSH);
                }
            }
        }
        knots
    }

    /// What ties each knot to those around it.
    fn ties(&self) -> Grid<Vec<Tie>> {
        let (h, w) = self.paint.shape();
        self.paint.like(|(y, x)| {
            let rows = y.saturating_sub(1)..(y + 2).min(h);
            let around =
                rows.flat_map(|v| (x.saturating_sub(1)..(x + 2).min(w)).map(move |u| (v, u)));
            let tie = |to| Tie {
                to,
                rest: self.knot(to) - self.knot((y, x)),
                firm: GAP + self.paint[(y, x)].min(self.paint[to]),
            };
            around.filter(|&to| to != (y, x)).map(tie).collect()
        })
    }
}

struct Tie {
    to: (usize, usize),
    /// The way to the other knot in the drawing.
    rest: DVec2,
    firm: f64,
}

fn turn(p: DVec2, about: DVec2, radians: f64) -> DVec2 {
    about + DVec2::from_angle(radians).rotate(p - about)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SWING: f64 = -0.35;

    /// A sleeve 60 wide that hangs down 240 from the shoulder and is sewn to
    /// the body along its left edge for the upper 60.
    fn sleeve() -> Sleeve {
        let paint = Mask::new(240, 60, true);
        let sewn = Mask::from_fn(240, 60, |y, x| x < 4 && y < 60);
        Sleeve::new(
            dvec2(30.0, 0.0),
            dvec2(0.0, 200.0),
            DVec2::ZERO,
            &paint,
            &sewn,
        )
    }

    #[test]
    fn a_sleeve_stays_on_its_seam_and_ends_on_the_turned_arm() {
        let sleeve = sleeve();
        let seam = [dvec2(1.0, 5.0), dvec2(2.0, 30.0), dvec2(3.0, 58.0)];
        for (p, q) in seam.iter().zip(sleeve.swung(&seam, SWING)) {
            assert!(p.distance(q) < 1e-9, "{p} {q}");
        }
        let arm = [dvec2(5.0, 145.0), dvec2(55.0, 230.0)];
        for (&p, q) in arm.iter().zip(sleeve.swung(&arm, SWING)) {
            assert!(turn(p, sleeve.hinge(), SWING).distance(q) < 1e-9, "{p} {q}");
        }
        assert_eq!(sleeve.swung(&arm, 0.0), arm);
    }

    #[test]
    fn a_swung_sleeve_bends_one_way_and_spreads_the_bend() {
        let sleeve = sleeve();
        let edge: Vec<DVec2> = (0..=22).map(|i| dvec2(59.0, 10.0 * f64::from(i))).collect();
        let swung = sleeve.swung(&edge, SWING);
        let ways: Vec<f64> = swung.windows(2).map(|p| (p[1] - p[0]).to_angle()).collect();
        let bends: Vec<f64> = ways
            .windows(2)
            .map(|way| (way[1] - way[0]) / SWING)
            .collect();
        assert!(
            bends.iter().all(|bend| (-0.1..0.2).contains(bend)),
            "{bends:?}"
        );
        assert!(bends.iter().sum::<f64>() > 0.8, "{bends:?}");
    }
}
